//! Kvitteringer: klienten merker en melding med sin egen id, og serveren sier
//! om den kom fram. Kommer svaret bort, sender klienten den på nytt, og siden
//! serveren husker de siste id-ene, blir den ikke dobbelt.
//!
//! `/kvittering` spør om serveren kan dette. `/kvittering <id> <sted> <linje>`
//! sender `linje`, men bare til `sted` (`#rom` eller `@navn`): har klienten
//! blitt flyttet imens, sendes den ikke et annet sted.

use super::*;

/// Så mange id-er huskes per konto (og per tilkobling for gjester).
pub(super) const KEPT: usize = 500;
/// Så langt bakover i historikken letes det etter en melding sendt før en omstart.
const LOOK_BACK: usize = 2000;
/// Linjene som lager en melding.
const COMMANDS: [&str; 9] = [
    "msg",
    "pm",
    "svar",
    "reply",
    "me",
    "avstemning",
    "poll",
    "vedlegg",
    "dmvedlegg",
];

/// Meldingen som sendes akkurat nå.
pub(super) struct Sending {
    pub nonce: u64,
    /// `#rom` eller `@navn`.
    place: String,
    pub accepted: bool,
}

fn remember(list: &mut VecDeque<u64>, id: u64) {
    list.push_back(id);
    if list.len() > KEPT {
        list.pop_front();
    }
}

impl Client {
    pub(super) fn receipt(&mut self, arg: &str) -> Vec<Event> {
        if arg.is_empty() {
            return vec![Event::Receipts];
        }
        let mut parts = arg.splitn(3, ' ');
        let id = parts.next().and_then(|p| p.parse::<u64>().ok());
        let (Some(id), Some(place), Some(line)) =
            (id.filter(|id| *id > 0), parts.next(), parts.next())
        else {
            return reply("Skriv /kvittering <id> <#rom|@navn> <melding>.");
        };
        let line = line.trim();
        let allowed = match line.strip_prefix('/') {
            Some(cmd) => COMMANDS.contains(&cmd.split(' ').next().unwrap_or_default()),
            None => !line.is_empty(),
        };
        if !allowed {
            let error = Some("Det kan ikke sendes som en melding.".to_string());
            return vec![Event::Receipt { id, error }];
        }
        if !self.reserve(id, place) {
            return vec![Event::Receipt { id, error: None }];
        }
        self.sending = Some(Sending {
            nonce: id,
            place: place.to_lowercase(),
            accepted: false,
        });
        let mut out = self.input(line);
        if self.sending.take().is_some_and(|s| s.accepted) {
            out.push(Event::Receipt { id, error: None });
            return out;
        }
        self.forget(id);
        // Grunnen følger med kvitteringen i stedet for som en egen linje.
        let mut reasons = Vec::new();
        out.retain(|e| match e {
            Event::System { text, .. } => {
                reasons.push(text.clone());
                false
            }
            _ => true,
        });
        if reasons.is_empty() {
            reasons.push("Serveren tok ikke imot meldingen.".into());
        }
        let error = Some(reasons.join(" "));
        out.push(Event::Receipt { id, error });
        out
    }

    /// Setter av id-en. Usant hvis meldingen er tatt imot før.
    fn reserve(&mut self, id: u64, place: &str) -> bool {
        let Some(account) = self.account.clone() else {
            // En gjest er en ny bruker etter hver tilkobling.
            if self.receipts.contains(&id) {
                return false;
            }
            remember(&mut self.receipts, id);
            return true;
        };
        let mut st = self.hub.lock();
        if st.received.get(&account).is_some_and(|l| l.contains(&id)) {
            return false;
        }
        // Etter en omstart husker vi ikke id-ene, men meldingen ligger lagret.
        let stored = match place.split_at_checked(1) {
            Some(("#", room)) => st.rooms.get(&room.to_lowercase()).is_some_and(|r| {
                r.history.iter().rev().take(LOOK_BACK).any(|e| {
                    e.extra().is_some_and(|x| x.account && x.nonce == id)
                        && e.message()
                            .is_some_and(|(from, _)| from.name.to_lowercase() == account)
                })
            }),
            Some(("@", peer)) => st.accounts.has_sent(&account, peer, id, LOOK_BACK),
            _ => false,
        };
        if !stored {
            remember(st.received.entry(account).or_default(), id);
        }
        !stored
    }

    fn forget(&mut self, id: u64) {
        match &self.account {
            Some(account) => {
                if let Some(l) = self.hub.lock().received.get_mut(account) {
                    l.retain(|x| *x != id);
                }
            }
            None => self.receipts.retain(|x| *x != id),
        }
    }

    /// Grunnen til at meldingen ikke skal til `place`, hvis klienten mente et
    /// annet sted.
    pub(super) fn misplaced(&self, place: &str) -> Option<String> {
        let want = &self.sending.as_ref()?.place;
        (*want != place.to_lowercase()).then(|| match want.strip_prefix('#') {
            Some(room) => format!("Du er ikke i #{room} lenger."),
            None => "Meldingen hørte til en annen samtale.".into(),
        })
    }

    /// Meldingen er lagret eller levert.
    pub(super) fn accepted(&mut self) {
        if let Some(s) = &mut self.sending {
            s.accepted = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(hub: &Hub, name: &str) -> Client {
        let mut c = hub.join();
        c.input(&format!("/registrer {name} hemmelig1"));
        c
    }

    fn outcome(out: &[Event]) -> Option<String> {
        out.iter()
            .find_map(|e| match e {
                Event::Receipt { error, .. } => Some(error.clone()),
                _ => None,
            })
            .expect("ingen kvittering")
    }

    fn count(c: &mut Client, text: &str) -> usize {
        std::iter::from_fn(|| c.try_recv())
            .filter(|(_, e)| e.message().is_some_and(|(_, t)| t == text))
            .count()
    }

    #[test]
    fn the_same_id_is_delivered_once() {
        let hub = Hub::new();
        let mut even = account(&hub, "Even");
        let mut kari = account(&hub, "Kari");
        assert_eq!(even.input("/kvittering"), [Event::Receipts]);
        assert_eq!(outcome(&even.input("/kvittering 7 #lobby hei")), None);
        assert_eq!(outcome(&even.input("/kvittering 7 #lobby hei")), None);
        assert_eq!(count(&mut kari, "hei"), 1);
        assert_eq!(
            outcome(&even.input("/kvittering 8 @kari /msg Kari psst")),
            None
        );
        // Ny tilkobling på samme konto: id-ene huskes.
        drop(even);
        let mut even = hub.join();
        even.input("/logginn Even hemmelig1");
        assert_eq!(
            outcome(&even.input("/kvittering 8 @kari /msg Kari psst")),
            None
        );
        assert_eq!(count(&mut kari, "psst"), 1);
        // Også uten minnet, som etter en omstart.
        hub.lock().received.clear();
        assert_eq!(outcome(&even.input("/kvittering 7 #lobby hei")), None);
        assert_eq!(
            outcome(&even.input("/kvittering 8 @kari /msg Kari psst")),
            None
        );
        assert_eq!(count(&mut kari, "hei") + count(&mut kari, "psst"), 0);
        // En annen konto har sine egne.
        assert_eq!(outcome(&kari.input("/kvittering 7 #lobby hallo")), None);
        assert_eq!(count(&mut even, "hallo"), 1);
        for id in 100..100 + KEPT as u64 + 50 {
            even.input(&format!("/kvittering {id} #lobby x"));
        }
        assert_eq!(hub.lock().received["even"].len(), KEPT);
    }

    #[test]
    fn never_sends_somewhere_else_and_says_why() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        let mut even = account(&hub, "Even");
        let why = outcome(&even.input("/kvittering 1 #spill hei")).unwrap();
        assert_eq!(why, "Du er ikke i #spill lenger.");
        assert!(outcome(&even.input("/kvittering 2 @ola /msg Kari hei")).is_some());
        assert!(outcome(&even.input("/kvittering 3 #lobby /slettrom")).is_some());
        assert!(outcome(&even.input("/kvittering 4 @ola /msg Ola hei")).is_some());
        assert_eq!(count(&mut kari, "hei"), 0);
        // Et nei huskes ikke: samme id kan prøves igjen.
        even.input("/join spill");
        assert_eq!(outcome(&even.input("/kvittering 1 #spill hei")), None);
        kari.input("/join spill");
        assert!(kari.room_snapshot().iter().any(|e| matches!(
            e,
            Event::History { events } if events.iter().any(|e| e.extra().is_some_and(|x| x.nonce == 1))
        )));
    }
}
