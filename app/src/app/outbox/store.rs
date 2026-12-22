//! Det usendte overlever at appen lukkes: det lagres i innstillingsmappa, per
//! konto og server, med samme rettigheter som de andre private filene. Ved
//! neste start står det som «ikke sendt», og ingenting sendes før man ber om
//! det. Meldinger som skulle krypteres, lagres aldri.

use std::path::Path;

use rust_chat::config;
use serde::{Deserialize, Serialize};

use super::*;

/// Så mange beholdes på disken, de nyeste.
const KEEP: usize = 200;
const WHY: &str = "Appen ble lukket før den var bekreftet.";

#[derive(Serialize, Deserialize)]
struct Saved {
    /// Samme merkelapp som før, så serveren ikke tar imot den to ganger.
    id: u64,
    server: String,
    account: String,
    place: String,
    #[serde(default)]
    room_owner: String,
    line: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    reply: Option<(String, String)>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    ts: i64,
}

fn saved(o: &Out) -> Option<Saved> {
    let Wire::Line(line) = &o.wire else {
        return None;
    };
    // En gjest er en ny bruker neste gang, så det er ingen å sende den som.
    let account = o.account.clone()?;
    if o.secret || matches!(o.state, State::Confirmed(_)) {
        return None;
    }
    Some(Saved {
        id: o.id,
        server: o.server.clone(),
        account,
        place: o.place.clone(),
        room_owner: o.room_owner.clone(),
        line: line.clone(),
        text: o.shown.text.clone(),
        reply: o.shown.reply.clone(),
        file: o.shown.file.clone(),
        ts: o.ts,
    })
}

fn restored(s: Saved) -> Out {
    Out {
        id: s.id,
        server: s.server,
        account: Some(s.account),
        place: s.place,
        room_owner: s.room_owner,
        wire: Wire::Line(s.line),
        shown: Shown {
            text: s.text,
            reply: s.reply,
            file: s.file,
        },
        ts: s.ts,
        since: Instant::now(),
        tried: false,
        state: State::Failed(WHY.into()),
        secret: false,
    }
}

/// Meldingene i filen. En fil (eller en oppføring) som ikke kan leses, legges
/// til side i stedet for å bli skrevet over.
fn read(path: &Path) -> Vec<Out> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let entries: Option<Vec<serde_json::Value>> = serde_json::from_slice(&bytes).ok();
    let mut broken = entries.is_none();
    let mut out = Vec::new();
    for entry in entries.unwrap_or_default() {
        match serde_json::from_value::<Saved>(entry) {
            Ok(s) => out.push(restored(s)),
            Err(_) => broken = true,
        }
    }
    if broken {
        let aside = path.with_extension("odelagt");
        if let Err(e) = std::fs::rename(path, &aside) {
            eprintln!("[!] kunne ikke legge til side {}: {e}", path.display());
        }
    }
    out
}

impl Outbox {
    /// Utboksen slik den var sist, lagret i `path`.
    pub fn open(path: Option<PathBuf>) -> Self {
        let items = path.as_deref().map(read).unwrap_or_default();
        Self {
            last_id: items.iter().map(|o| o.id).max().unwrap_or(0),
            stored: items.iter().map(|o| o.id).collect(),
            restored: !items.is_empty(),
            items,
            store: path,
            ..Default::default()
        }
    }

    /// Skriver filen hvis det som skal ligge der, har endret seg.
    pub fn save(&mut self) {
        let Some(path) = &self.store else { return };
        let keep = || self.items.iter().filter_map(saved);
        let skip = keep().count().saturating_sub(KEEP);
        let ids: Vec<u64> = keep().skip(skip).map(|s| s.id).collect();
        if ids == self.stored {
            return;
        }
        let result = if ids.is_empty() {
            std::fs::remove_file(path)
        } else {
            let list: Vec<Saved> = keep().skip(skip).collect();
            let name = path.file_name().and_then(|n| n.to_str());
            serde_json::to_string(&list)
                .map_err(std::io::Error::from)
                .and_then(|json| config::save_private(name.unwrap_or("utboks.json"), &json))
        };
        match result {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("[!] kunne ikke lagre {}: {e}", path.display());
            }
            _ => self.stored = ids,
        }
    }

    /// Hvor mange av mine meldinger på serveren som ikke er bekreftet.
    pub fn unsent(&self, server: &str) -> usize {
        self.mine(server)
            .filter(|o| !matches!(o.state, State::Confirmed(_)))
            .count()
    }

    /// Glemmer alt denne brukeren har liggende på serveren.
    pub fn forget(&mut self, server: &str) {
        let account = &self.account;
        self.items
            .retain(|o| o.server != server || o.account != *account);
    }

    /// Sier fra én gang om det som ligger igjen fra forrige gang.
    pub fn restored_notice(&mut self, server: &str) -> Option<String> {
        let mut places: Vec<&str> = self.mine(server).map(|o| &*o.place).collect();
        let count = places.len();
        if !self.restored || count == 0 {
            return None;
        }
        places.sort_unstable();
        places.dedup();
        let what = if count == 1 { "melding" } else { "meldinger" };
        let line = format!(
            "Du har {count} {what} som ikke ble sendt, i {}. Gå dit for å sende eller fjerne.",
            places.join(", ")
        );
        self.restored = false;
        Some(line)
    }
}

impl ChatApp {
    /// Logger ut, og sletter det usendte hvis man valgte det.
    pub(in crate::app) fn finish_logout(&mut self, delete: bool) {
        if delete {
            self.outbox.forget(&self.server);
            self.outbox.save();
        }
        self.net.send("/loggut");
        self.confirm_logout = false;
        self.focus_input = true;
    }

    /// Spørsmålet ved utlogging når noe ikke er sendt.
    pub(in crate::app) fn logout_modal(&mut self, ctx: &egui::Context) {
        if !self.confirm_logout {
            return;
        }
        let count = self.outbox.unsent(&self.server);
        let secret = self.outbox.mine(&self.server).any(|o| o.secret);
        let c = p();
        let (mut keep, mut delete) = (false, false);
        let shut = window(ctx, "loggut", "logg ut", "esc avbryter", 420.0, |ui| {
            let what = if count == 1 { "melding" } else { "meldinger" };
            ui.label(format!("Du har {count} {what} som ikke er sendt."));
            let note = "Beholder du dem, ligger de på denne maskinen til du logger inn igjen.";
            ui.label(RichText::new(note).color(c.dim));
            if secret {
                let note = "Krypterte meldinger lagres ikke, og forsvinner når appen lukkes.";
                ui.label(RichText::new(note).color(c.dim));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                keep = tbtn(ui, "behold og logg ut", false).clicked();
                delete = tbtn(ui, "slett og logg ut", false).clicked();
            });
        });
        if keep || delete {
            self.finish_logout(delete);
        } else if shut {
            self.confirm_logout = false;
            self.focus_input = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rc-utboks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("utboks.json")
    }

    #[test]
    fn encrypted_guest_and_confirmed_messages_never_reach_the_disk() {
        let mut b = Outbox::default();
        let push = |b: &mut Outbox, wire| {
            let shown = Shown {
                text: "hemmelig".into(),
                ..Default::default()
            };
            b.push("s", "@kari".into(), wire, shown, &[]);
        };
        push(&mut b, Wire::Line("/msg kari gjest".into()));
        b.account = Some("even".into());
        let sealed = Wire::Sealed {
            to: "kari".into(),
            text: "hemmelig".into(),
            asked: false,
        };
        push(&mut b, sealed);
        assert!(b.items.iter().all(|o| saved(o).is_none()));
        // Også etter at den er kryptert, for klarteksten står i `shown`.
        b.items[1].wire = Wire::Line("/msg kari e2e:abc".into());
        assert!(saved(&b.items[1]).is_none());
        push(&mut b, Wire::Line("/msg kari ok".into()));
        assert!(saved(&b.items[2]).is_some());
        b.items[2].state = State::Confirmed(Instant::now());
        assert!(saved(&b.items[2]).is_none());
    }

    #[test]
    fn a_broken_file_is_set_aside_and_good_entries_survive() {
        let path = file("odelagt");
        let aside = path.with_extension("odelagt");
        std::fs::write(&path, b"\xff{halv").unwrap();
        assert!(Outbox::open(Some(path.clone())).items.is_empty());
        assert!(!path.exists() && aside.exists());

        let good = r##"{"id":7,"server":"s","account":"even","place":"#lobby","line":"hei"}"##;
        std::fs::write(&path, format!("[{good},{{\"id\":\"feil\"}},3]")).unwrap();
        let b = Outbox::open(Some(path.clone()));
        assert_eq!(b.items.len(), 1);
        assert_eq!((b.items[0].id, b.last_id), (7, 7));
        assert!(matches!(b.items[0].state, State::Failed(_)));
        assert!(!b.busy(), "ingenting sendes av seg selv");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
