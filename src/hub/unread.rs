//! Uleste per rom: et lite varsel til dem som er i andre rom, og hvor langt
//! hver konto har lest.
//!
//! Varselet lages én gang, når meldingen sendes, og rir med den samme
//! konvolutten. Da koster det ingen ekstra plass i kanalen, og mottakerne
//! trenger ikke låse tilstanden for å vite om de får se det.

use std::collections::BTreeSet;

use super::*;
use crate::protocol::RoomUnread;

/// Det andre rom får vite om en melding. Aldri noe av innholdet.
#[derive(Debug)]
pub(super) struct Notice {
    id: u64,
    /// Navnet til avsenderen (små bokstaver).
    author: String,
    /// Kontoene som har lov til å vite om det. `None`: rommet er åpent.
    allowed: Option<BTreeSet<String>>,
    mentioned: BTreeSet<String>,
    /// Påloggede som har blokkert avsenderen.
    blockers: BTreeSet<String>,
}

/// Hvor meldingen ligger i tid, i mikrosekunder. `None` for det som ikke er en melding.
fn stamp(event: &Event) -> Option<u64> {
    let at = |ts: i64| ts.max(0) as u64 * 1_000_000;
    match event {
        Event::Chat { ts, extra, .. } => Some(if extra.id > 0 { extra.id } else { at(*ts) }),
        Event::Action { ts, .. } | Event::Image { ts, .. } => Some(at(*ts)),
        _ => None,
    }
}

/// Det seneste meldingen kan ha kommet. `/me` og bilder lagres bare med hele
/// sekunder, så de kan være nesten ett sekund nyere enn [`stamp`] sier.
fn latest_stamp(event: &Event) -> Option<u64> {
    match event {
        Event::Action { .. } | Event::Image { .. } => Some(stamp(event)? + 999_999),
        _ => stamp(event),
    }
}

/// Avsenderen av en melding (små bokstaver).
fn author(event: &Event) -> Option<String> {
    match event {
        Event::Chat { from, .. } | Event::Action { from, .. } | Event::Image { from, .. } => {
            Some(from.name.to_lowercase())
        }
        _ => None,
    }
}

/// Alle meldingen nevner: `@navn` i teksten, og den det svares på.
fn mentioned(event: &Event) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let text = match event {
        Event::Chat { text, extra, .. } => {
            names.extend(extra.reply.as_ref().map(|q| q.name.to_lowercase()));
            text
        }
        Event::Action { text, .. } => text,
        _ => return names,
    };
    for part in text.split('@').skip(1) {
        let name: String = part
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !name.is_empty() {
            names.insert(name.to_lowercase());
        }
    }
    names
}

impl Hub {
    /// Sender en melding til rommet, med varsel til dem som er andre steder.
    pub(super) fn post(&self, from_id: u64, room: &str, event: Event) {
        let notice = self.notice(room, &event).map(Arc::new);
        // Feiler bare hvis ingen lytter, og det er greit.
        let _ = self.tx.send(Envelope {
            from_id,
            target: Target::Room(room.into()),
            event,
            notice,
        });
    }

    fn notice(&self, room: &str, event: &Event) -> Option<Notice> {
        let author = author(event)?;
        // Samme tid som i historikken, så appen setter streken foran meldingen.
        let id = stamp(event)?;
        let st = self.lock();
        let private = st.shared.rooms.get(room).filter(|r| r.private);
        let allowed = private.map(|r| {
            let mut members = r.members.clone();
            members.insert(r.owner.clone());
            members
        });
        let blockers = st
            .users
            .values()
            .filter_map(|u| u.account.as_ref())
            .filter(|a| st.accounts.blocks(a, &author))
            .cloned()
            .collect();
        Some(Notice {
            id,
            mentioned: mentioned(event),
            author,
            allowed,
            blockers,
        })
    }
}

impl Client {
    /// Varselet denne klienten skal ha om en melding i et annet rom, om noe.
    pub(super) fn activity_from(&self, env: &Envelope) -> Option<Event> {
        let notice = env.notice.as_deref()?;
        let me = self.account.as_ref().filter(|_| self.activity)?;
        let Target::Room(room) = &env.target else {
            return None;
        };
        if notice.author == *me
            || notice.blockers.contains(me)
            || notice.allowed.as_ref().is_some_and(|a| !a.contains(me))
        {
            return None;
        }
        Some(Event::Activity {
            room: room.clone(),
            id: notice.id,
            mention: notice.mentioned.contains(me),
        })
    }

    /// `/uleste`: slår på varsler fra andre rom, og forteller hva som er nytt.
    /// Eldre klienter spør aldri, og får derfor ingenting de ikke kjenner.
    pub(super) fn unread(&mut self) -> Vec<Event> {
        let Some(me) = self.account.clone() else {
            return Vec::new();
        };
        self.activity = true;
        let now = self.hub.message_id();
        let mut st = self.hub.lock();
        st.accounts.start_room_reads(&me, now);
        let mut rooms = Vec::new();
        for info in self.visible(st.rooms_info()) {
            let Some(room) = st.rooms.get(&info.name) else {
                continue;
            };
            let since = st.accounts.room_read(&me, &info.name).unwrap_or(now);
            let mut new = room
                .history
                .iter()
                .rev()
                .filter_map(|e| Some((latest_stamp(e)?, stamp(e)?, author(e)?, e)))
                // Et `/me` med avrundet tid skal ikke skjule det som kom før det.
                .take_while(|(latest, ..)| *latest > since)
                .filter(|(_, at, from, _)| {
                    *at > since && *from != me && !st.accounts.blocks(&me, from)
                })
                .peekable();
            if new.peek().is_none() {
                continue;
            }
            let mentions = new.filter(|(.., e)| mentioned(e).contains(&me)).count();
            rooms.push(RoomUnread {
                room: info.name,
                since,
                mentions: mentions as u32,
            });
        }
        vec![Event::Unread { rooms }]
    }

    /// Alt i rommet man går fra, er lest. Skriver bare når det har skjedd noe der,
    /// og bare for klienter som viser uleste.
    pub(super) fn mark_room_read(&self) {
        let Some(me) = self.account.as_ref().filter(|_| self.activity) else {
            return;
        };
        let now = self.hub.message_id();
        let mut st = self.hub.lock();
        let latest = st
            .rooms
            .get(&self.room)
            .and_then(|r| r.history.iter().rev().find_map(latest_stamp));
        let read = st.accounts.room_read(me, &self.room);
        if let (Some(latest), Some(read)) = (latest, read)
            && latest > read
        {
            st.accounts.mark_room_read(me, &self.room, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Alt som venter på klienten.
    fn drain(c: &mut Client) -> Vec<Event> {
        std::iter::from_fn(|| c.try_recv().map(|(_, e)| e)).collect()
    }

    fn account(hub: &Hub, name: &str) -> Client {
        let mut c = hub.join();
        c.input(&format!("/registrer {name} hemmelig1"));
        c
    }

    /// Varslene om andre rom: (rom, nevnt).
    fn activity(events: &[Event]) -> Vec<(String, bool)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Activity { room, mention, .. } => Some((room.clone(), *mention)),
                _ => None,
            })
            .collect()
    }

    fn unread(c: &mut Client) -> Vec<(String, u32)> {
        match c.input("/uleste").pop() {
            Some(Event::Unread { rooms }) => {
                rooms.into_iter().map(|r| (r.room, r.mentions)).collect()
            }
            other => panic!("ventet uleste, fikk {other:?}"),
        }
    }

    #[test]
    fn other_rooms_give_metadata_only_to_those_who_ask() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        let mut even = account(&hub, "Even");
        let mut old = account(&hub, "Ola");
        kari.input("/join spill");
        assert!(unread(&mut even).is_empty());
        drain(&mut even);
        drain(&mut old);

        kari.input("noen som vil spille?");
        kari.input("hei @EVEN, du da?");
        kari.input("/me venter");
        let got = drain(&mut even);
        assert_eq!(
            activity(&got),
            [
                ("spill".into(), false),
                ("spill".into(), true),
                ("spill".into(), false)
            ]
        );
        // Ingenting av innholdet følger med.
        assert!(!format!("{got:?}").contains("spille"));
        // Klienter som ikke har spurt, får ingenting.
        assert!(drain(&mut old).is_empty());
        // Svar teller som nevning.
        even.input("/join spill");
        even.input("jeg er med");
        let id = drain(&mut kari)
            .iter()
            .find_map(|e| match e {
                Event::Chat { text, extra, .. } if text == "jeg er med" => Some(extra.id),
                _ => None,
            })
            .unwrap();
        even.input("/join lobby");
        drain(&mut even);
        kari.input(&format!("/svar {id} fint"));
        assert_eq!(activity(&drain(&mut even)), [("spill".into(), true)]);
        // Blokkerte høres ikke.
        even.input("/blokker kari");
        drain(&mut even);
        kari.input("@even");
        assert!(activity(&drain(&mut even)).is_empty());
    }

    #[test]
    fn private_rooms_never_leak_to_outsiders() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        let mut even = account(&hub, "Even");
        kari.input("/join hemmelig");
        kari.input("/privat");
        kari.input("@even du får ikke se dette");
        assert!(unread(&mut even).is_empty());
        drain(&mut even);
        kari.input("@even og ikke dette heller");
        let got = drain(&mut even);
        assert!(activity(&got).is_empty());
        assert!(!format!("{got:?}").contains("hemmelig\""));
        assert!(unread(&mut even).is_empty());

        // Invitert får man vite om det, fjernet igjen ikke.
        kari.input("/inviter even");
        drain(&mut even);
        kari.input("velkommen @even");
        assert_eq!(activity(&drain(&mut even)), [("hemmelig".into(), true)]);
        kari.input("/fjern even");
        drain(&mut even);
        kari.input("@even nå ikke");
        assert!(activity(&drain(&mut even)).is_empty());
    }

    #[test]
    fn unread_rooms_are_remembered_for_the_account() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        kari.input("/join spill");
        kari.input("før Even fantes");
        let mut even = account(&hub, "Even");
        // Første gang er ingenting ulest.
        assert!(unread(&mut even).is_empty());
        even.input("/join spill");
        kari.input("mens du er her");
        even.input("/join lobby");
        assert!(unread(&mut even).is_empty());
        drop(even);

        kari.input("mens du var borte");
        kari.input("@even kom tilbake");
        let mut again = hub.join();
        again.input("/logginn Even hemmelig1");
        assert_eq!(unread(&mut again), [("spill".to_string(), 1)]);
        // Lest når man har vært innom.
        again.input("/join spill");
        again.input("/join lobby");
        assert!(unread(&mut again).is_empty());
        // Gjester får verken varsler eller liste.
        assert!(hub.join().input("/uleste").is_empty());
    }

    #[test]
    fn a_deleted_room_is_not_brought_back_by_a_late_message() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        let mut even = account(&hub, "Even");
        let mut ola = account(&hub, "Ola");
        kari.input("/join hemmelig");
        kari.input("/privat");
        kari.input("/inviter even");
        even.input("/join hemmelig");
        unread(&mut ola);
        drain(&mut ola);
        kari.input("/slettrom");
        // Even har ikke rukket å få med seg at rommet er borte.
        even.input("@ola dette var privat");
        assert!(activity(&drain(&mut ola)).is_empty());
        let seen = format!("{:?}", ola.input("/join hemmelig"));
        assert!(!seen.contains("dette var privat"));
    }

    #[test]
    fn a_me_line_in_the_same_second_does_not_hide_what_is_unread() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        let mut even = account(&hub, "Even");
        unread(&mut even);
        kari.input("/join spill");
        even.input("/join spill");
        kari.input("før du gikk");
        // Start rett etter et sekundskift, så alt skjer i samme sekund.
        let start = now();
        while now() == start {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        even.input("/join lobby");
        kari.input("@even hei");
        kari.input("/me vinker");
        assert_eq!(unread(&mut even), [("spill".to_string(), 1)]);
    }

    #[test]
    fn activity_for_a_me_line_counts_as_new_in_the_history() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        let mut even = account(&hub, "Even");
        unread(&mut even);
        kari.input("/join spill");
        drain(&mut even);
        kari.input("/me vinker");
        let id = drain(&mut even)
            .iter()
            .find_map(|e| match e {
                Event::Activity { id, .. } => Some(*id),
                _ => None,
            })
            .unwrap();
        even.input("/join spill");
        let ts = even
            .room_snapshot()
            .iter()
            .find_map(|e| match e {
                Event::History { events } => events.iter().find_map(|e| match e {
                    Event::Action { ts, .. } => Some(*ts),
                    _ => None,
                }),
                _ => None,
            })
            .unwrap();
        // Appen setter streken foran det som er nyere enn id - 1.
        assert!(ts as u64 * 1_000_000 > id - 1);
    }

    #[test]
    fn older_can_reach_back_to_a_quoted_message() {
        let hub = Hub::new();
        let mut kari = account(&hub, "Kari");
        let ids: Vec<u64> = (0..250)
            .map(|i| {
                kari.input(&format!("nummer {i}"));
                match drain(&mut kari).pop() {
                    Some(Event::Chat { extra, .. }) => extra.id,
                    other => panic!("ventet meldingen, fikk {other:?}"),
                }
            })
            .collect();
        let older = |c: &mut Client, arg: String| match c.input(&arg).pop() {
            Some(Event::Older { events, more }) => (events.len(), more),
            other => panic!("ventet eldre, fikk {other:?}"),
        };
        let oldest = ids[150];
        assert_eq!(older(&mut kari, format!("/eldre {oldest}")), (100, true));
        // Målet ligger lenger tilbake enn én side: alt hentes, med litt før.
        assert_eq!(
            older(&mut kari, format!("/eldre {oldest} {}", ids[30])),
            (140, true)
        );
        assert_eq!(
            older(&mut kari, format!("/eldre {oldest} {}", ids[2])),
            (150, false)
        );
    }
}
