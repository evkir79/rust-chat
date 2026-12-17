//! rust-chat: en asynkron chat-server bygget på tokio.
//!
//! Alle klienter, både `nc` og terminalklienten, kobler seg til
//! den samme [`Hub`]-en og deler ett felles rom. Hver klient har en
//! [`Profile`] (navn og farge) som kan endres med `/nick` og `/farge`.

pub mod quic;
mod session;
pub mod tcp;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::broadcast;

/// Hvor mange hendelser en treg klient kan ligge bak før den mister noen.
const CHANNEL_CAPACITY: usize = 256;

/// Avsender-id for hendelser fra serveren selv. Klient-id-er starter på 1.
const SERVER_ID: u64 = 0;

pub const MAX_NAME_LEN: usize = 16;

/// Fargene man kan velge med `/farge`.
pub const COLORS: [(&str, [u8; 3]); 8] = [
    ("rød", [239, 83, 80]),
    ("oransje", [247, 118, 72]),
    ("gul", [255, 213, 79]),
    ("grønn", [129, 199, 132]),
    ("cyan", [77, 208, 225]),
    ("blå", [100, 149, 247]),
    ("lilla", [170, 130, 230]),
    ("rosa", [240, 98, 146]),
];

/// Logoen i «ANSI Shadow»-stil: fylte blokker med strekskygge.
pub const LOGO: [&str; 6] = [
    "██████╗ ██╗   ██╗███████╗████████╗     ██████╗██╗  ██╗ █████╗ ████████╗",
    "██╔══██╗██║   ██║██╔════╝╚══██╔══╝    ██╔════╝██║  ██║██╔══██╗╚══██╔══╝",
    "██████╔╝██║   ██║███████╗   ██║       ██║     ███████║███████║   ██║   ",
    "██╔══██╗██║   ██║╚════██║   ██║       ██║     ██╔══██║██╔══██║   ██║   ",
    "██║  ██║╚██████╔╝███████║   ██║       ╚██████╗██║  ██║██║  ██║   ██║   ",
    "╚═╝  ╚═╝ ╚═════╝ ╚══════╝   ╚═╝        ╚═════╝╚═╝  ╚═╝╚═╝  ╚═╝   ╚═╝   ",
];

const HELP: &str = "Kommandoer: /nick <navn>, /farge <farge>, /liste, /hjelp";

/// RGB-verdien til en farge fra [`COLORS`], hvis navnet finnes.
pub fn color_rgb(name: &str) -> Option<[u8; 3]> {
    COLORS.iter().find(|(n, _)| *n == name).map(|(_, rgb)| *rgb)
}

fn color_names() -> String {
    COLORS.map(|(n, _)| n).join(", ")
}

/// Sjekker at et brukernavn er lovlig: 1–16 tegn, bokstaver, tall, `-` og `_`.
pub fn validate_name(name: &str) -> Result<(), String> {
    let len = name.chars().count();
    let ok_chars = name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    if (1..=MAX_NAME_LEN).contains(&len) && ok_chars {
        Ok(())
    } else {
        Err(format!(
            "Navnet må være 1–{MAX_NAME_LEN} tegn: bokstaver, tall, - og _."
        ))
    }
}

/// Hvem en bruker er.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub color: String,
}

/// Noe som skjer i chatten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Chat {
        from: Profile,
        text: String,
    },
    System(String),
    /// Hele lista over påloggede, sendt hver gang den endres.
    Roster(Vec<Profile>),
}

#[derive(Clone, Debug)]
struct Envelope {
    from_id: u64,
    event: Event,
}

/// Midtpunktet i chatten. Billig å klone: alle kloner deler samme tilstand.
#[derive(Clone)]
pub struct Hub {
    tx: broadcast::Sender<Envelope>,
    next_id: Arc<AtomicU64>,
    users: Arc<Mutex<BTreeMap<u64, Profile>>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self {
            tx,
            next_id: Arc::new(AtomicU64::new(1)),
            users: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    /// Registrerer en ny klient med et gjestenavn og en farge.
    pub fn join(&self) -> Client {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let profile = Profile {
            name: format!("gjest-{id}"),
            color: COLORS[id as usize % COLORS.len()].0.to_string(),
        };
        let rx = self.tx.subscribe();
        self.users.lock().unwrap().insert(id, profile.clone());
        self.send(id, Event::System(format!("{} kom inn", profile.name)));
        self.send_roster();
        Client {
            id,
            hub: self.clone(),
            rx,
        }
    }

    /// Alle påloggede, i rekkefølgen de kom inn.
    pub fn roster(&self) -> Vec<Profile> {
        self.users.lock().unwrap().values().cloned().collect()
    }

    fn send(&self, from_id: u64, event: Event) {
        // Feiler bare hvis ingen lytter, og det er greit.
        let _ = self.tx.send(Envelope { from_id, event });
    }

    fn send_roster(&self) {
        self.send(SERVER_ID, Event::Roster(self.roster()));
    }
}

/// Én tilkoblet klient, uavhengig av hvordan den er koblet til.
/// Når den droppes, fjernes den fra chatten.
pub struct Client {
    id: u64,
    hub: Hub,
    rx: broadcast::Receiver<Envelope>,
}

impl Client {
    pub fn profile(&self) -> Profile {
        self.hub.users.lock().unwrap()[&self.id].clone()
    }

    pub fn roster(&self) -> Vec<Profile> {
        self.hub.roster()
    }

    /// Behandler en linje fra brukeren: en kommando (`/…`) eller en melding.
    /// Returnerer et privat svar som bare denne brukeren skal se.
    pub fn input(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        if let Some(cmd) = line.strip_prefix('/') {
            return Some(self.command(cmd));
        }
        let from = self.profile();
        self.hub.send(
            self.id,
            Event::Chat {
                from,
                text: line.to_string(),
            },
        );
        None
    }

    fn command(&mut self, cmd: &str) -> String {
        let (name, arg) = match cmd.split_once(' ') {
            Some((name, arg)) => (name, arg.trim()),
            None => (cmd, ""),
        };
        match name {
            "nick" | "navn" => self.set_name(arg),
            "farge" | "color" => self.set_color(arg),
            "liste" | "list" | "hvem" => {
                let roster = self.roster();
                let names: Vec<_> = roster.iter().map(|p| p.name.as_str()).collect();
                format!("Pålogget ({}): {}", names.len(), names.join(", "))
            }
            "hjelp" | "help" => HELP.to_string(),
            _ => format!("Ukjent kommando /{name}. Skriv /hjelp."),
        }
    }

    fn set_name(&mut self, new: &str) -> String {
        if let Err(e) = validate_name(new) {
            return e;
        }
        let old = {
            let mut users = self.hub.users.lock().unwrap();
            let taken = users
                .iter()
                .any(|(id, p)| *id != self.id && p.name.to_lowercase() == new.to_lowercase());
            if taken {
                return format!("Navnet {new} er opptatt.");
            }
            let me = users.get_mut(&self.id).unwrap();
            std::mem::replace(&mut me.name, new.to_string())
        }; // låsen slippes her, før vi sender
        self.hub
            .send(self.id, Event::System(format!("{old} heter nå {new}")));
        self.hub.send_roster();
        format!("Du heter nå {new}")
    }

    fn set_color(&mut self, color: &str) -> String {
        if color_rgb(color).is_none() {
            return format!("Velg en farge: {}", color_names());
        }
        self.hub
            .users
            .lock()
            .unwrap()
            .get_mut(&self.id)
            .unwrap()
            .color = color.to_string();
        self.hub.send_roster();
        format!("Fargen din er nå {color}")
    }

    /// Venter på neste hendelse fra andre (egne meldinger hoppes over).
    /// Gir `None` når chatten er stengt.
    ///
    /// Trygg å bruke i `tokio::select!`: blir den avbrutt, går ingenting tapt.
    pub async fn recv(&mut self) -> Option<Event> {
        loop {
            match self.rx.recv().await {
                Ok(env) if env.from_id != self.id => return Some(env.event),
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    return Some(Event::System(format!("mistet {n} meldinger")));
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let removed = match self.hub.users.lock() {
            Ok(mut users) => users.remove(&self.id),
            Err(_) => None,
        };
        if let Some(p) = removed {
            self.hub
                .send(self.id, Event::System(format!("{} forlot chatten", p.name)));
            self.hub.send_roster();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_rules() {
        assert!(validate_name("even").is_ok());
        assert!(validate_name("Bjørn_2").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("har mellomrom").is_err());
        assert!(validate_name("a:b").is_err());
        assert!(validate_name("x".repeat(17).as_str()).is_err());
    }

    #[test]
    fn logo_lines_have_equal_width() {
        let w = LOGO[0].chars().count();
        assert!(LOGO.iter().all(|l| l.chars().count() == w));
    }

    #[tokio::test]
    async fn nick_color_and_roster() {
        let hub = Hub::new();
        let mut a = hub.join();
        let mut b = hub.join();

        assert_eq!(a.input("/nick even").unwrap(), "Du heter nå even");
        assert_eq!(a.input("/farge blå").unwrap(), "Fargen din er nå blå");
        assert!(
            a.input("/farge regnbue")
                .unwrap()
                .starts_with("Velg en farge")
        );
        assert_eq!(
            a.profile(),
            Profile {
                name: "even".into(),
                color: "blå".into()
            }
        );

        // Navn er unike, uten hensyn til store og små bokstaver.
        assert_eq!(b.input("/nick EVEN").unwrap(), "Navnet EVEN er opptatt.");

        drop(a);
        assert_eq!(hub.roster().len(), 1);
    }
}
