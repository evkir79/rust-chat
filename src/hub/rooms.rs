//! Det en vennegjeng trenger for å styre rommet sitt: moderatorer, demping i
//! ett rom, invitasjonskoder og oversikten appen viser i romvinduet.

use sha2::{Digest, Sha256};

use super::*;
use crate::protocol::{InviteInfo, RoomDetails, RoomMute};
use crate::shared::{Invite, MAX_INVITES};

/// Tegnene i en kode. 32 stykker, uten `0`, `O`, `1` og `I` som er lette å blande.
const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
/// 16 tegn à 5 biter: 80 tilfeldige biter.
const CODE_LEN: usize = 16;
/// Så mange feil koder tåles per konto før man må vente.
const MAX_WRONG_CODES: u32 = 8;
const MAX_HOURS: i64 = 30 * 24;
const MAX_USES: u32 = 100;
const MAX_MUTE: i64 = 40_320;
/// Sies om alle koder som ikke virker, så svaret ikke røper noe.
const BAD_CODE: &str = "Koden virker ikke. Be om en ny.";

/// En ny kode, delt i firergrupper.
fn new_code() -> String {
    // 256 går opp i 32, så alle tegnene er like sannsynlige.
    let chars: Vec<char> = rand::random::<[u8; CODE_LEN]>()
        .iter()
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect();
    let groups: Vec<String> = chars.chunks(4).map(|c| c.iter().collect()).collect();
    groups.join("-")
}

/// Avtrykket som lagres. Bindestreker, mellomrom og små bokstaver gjør ingenting.
fn fingerprint(code: &str) -> Option<String> {
    let clean: String = code
        .chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .take(CODE_LEN + 1)
        .collect();
    (clean.len() == CODE_LEN && clean.bytes().all(|b| ALPHABET.contains(&b))).then(|| {
        Sha256::digest(clean.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    })
}

impl State {
    /// Grunnen til at kontoen ikke får la høre fra seg i rommet: dempet der
    /// eller av en administrator. Demping gjelder alt andre ser eller hører:
    /// meldinger, tale, skjermdeling, tegnebrettet, spill og «skriver …».
    pub(super) fn mute_reason(&self, account: Option<&str>, room: &str) -> Option<String> {
        let account = account?;
        let now = now();
        let admin = self.accounts.get(account).map_or(0, |a| a.muted_until);
        let here = self
            .shared
            .rooms
            .get(room)
            .and_then(|r| r.muted.get(account))
            .copied()
            .unwrap_or(0);
        let (until, place) = if admin > now {
            (admin, String::new())
        } else if here > now {
            (here, format!(" i #{room}"))
        } else {
            return None;
        };
        Some(format!(
            "Du kan ikke skrive, snakke eller dele noe{place} på {} min til.",
            (until - now + 59) / 60
        ))
    }

    /// Er navnet (små bokstaver) eieren av rommet eller en administrator?
    fn outranks(&self, room: &str, name: &str) -> bool {
        self.is_admin(name) || self.shared.rooms.get(room).is_some_and(|r| r.owner == name)
    }
}

impl Client {
    /// Får jeg ikke gjøre noe mot denne personen? Ingen kan ta seg selv eller en
    /// administrator. Moderatorer kan heller ikke ta eieren eller hverandre.
    pub(super) fn protected(&self, st: &State, name: &str) -> bool {
        if self.account.as_deref() == Some(name) || st.is_admin(name) {
            return true;
        }
        !self.owns(st)
            && st
                .shared
                .rooms
                .get(&self.room)
                .is_some_and(|r| r.owner == name || r.moderators.contains(name))
    }

    /// Er meldingen skrevet av en moderator ikke kan røre?
    pub(super) fn above_me(&self, st: &State, event: &Event) -> bool {
        let (Some(x), Some((from, _))) = (event.extra(), event.message()) else {
            return false;
        };
        x.account && !self.owns(st) && st.outranks(&self.room, &from.name.to_lowercase())
    }

    /// Grunnen til at jeg ikke får la høre fra meg i rommet jeg står i.
    pub(super) fn muted_here(&self, st: &State) -> Option<String> {
        st.mute_reason(self.last_account.as_deref(), &self.room)
    }

    /// Som [`Client::muted_here`], for kall uten lås.
    pub(super) fn silenced_here(&self) -> Option<String> {
        self.muted_here(&self.hub.lock())
    }

    /// Dempingen virker straks: en deling stoppes, og den det gjelder får vite
    /// hvorfor. `room` er `None` når en administrator har dempet overalt.
    /// Tale trenger ingenting her, for hver lydbit sjekkes.
    pub(super) fn apply_mute(&self, account: &str, room: Option<&str>) {
        let (stopped, why) = {
            let mut st = self.hub.lock();
            let sharing: Vec<(u64, String)> = st
                .users
                .iter()
                .filter(|(_, u)| {
                    u.sharing
                        && u.account.as_deref() == Some(account)
                        && room.is_none_or(|r| u.room == r)
                })
                .map(|(id, u)| (*id, u.room.clone()))
                .collect();
            for (id, _) in &sharing {
                if let Some(u) = st.users.get_mut(id) {
                    u.sharing = false;
                }
                st.drop_viewers(*id);
            }
            // Den som ikke slipper inn i et privat rom, får ikke navnet på det.
            let why = room
                .is_none_or(|r| st.shared.may_enter(r, Some(account)))
                .then(|| st.mute_reason(Some(account), room.unwrap_or_default()))
                .flatten();
            (sharing, why)
        };
        for (_, room) in stopped {
            self.hub.announce_screens(&room);
        }
        if let Some(why) = why {
            let target = Target::Account(account.into());
            self.hub.send(SERVER_ID, target, system(why));
        }
    }

    fn details(&self, st: &State, new_code: Option<String>) -> Event {
        let room = self.room.clone();
        let mut d = RoomDetails {
            room: room.clone(),
            new_code,
            ..Default::default()
        };
        if let Some(r) = st.rooms.get(&room) {
            d.pinned = r
                .history
                .iter()
                .filter(|e| e.extra().is_some_and(|x| x.pinned))
                .cloned()
                .collect();
        }
        let Some(meta) = st.shared.rooms.get(&room) else {
            return Event::RoomDetails(Box::new(d));
        };
        let shown = |a: &String| st.accounts.display(a);
        d.topic = meta.topic.clone();
        d.owner = shown(&meta.owner);
        d.private = meta.private;
        d.moderators = meta.moderators.iter().map(shown).collect();
        if meta.private {
            let mut members = meta.members.clone();
            members.insert(meta.owner.clone());
            d.members = members.iter().map(shown).collect();
        }
        let now = now();
        let minutes = |until: i64| ((until - now).max(0) as u64).div_ceil(60) as u32;
        if self.moderates(st) {
            d.muted = meta
                .muted
                .iter()
                .filter(|(_, until)| **until > now)
                .map(|(name, until)| RoomMute {
                    name: shown(name),
                    minutes: minutes(*until),
                })
                .collect();
        }
        if self.owns(st) {
            d.invites = meta
                .invites
                .iter()
                .filter(|i| i.alive(now))
                .map(|i| InviteInfo {
                    id: i.id,
                    uses_left: i.uses_left,
                    minutes_left: minutes(i.expires),
                })
                .collect();
        }
        Event::RoomDetails(Box::new(d))
    }

    /// `/rominfo`. Gjelder rommet man er i, så den som ikke slipper inn, får ikke vite noe.
    pub(super) fn room_details(&self) -> Vec<Event> {
        let st = self.hub.lock();
        vec![self.details(&st, None)]
    }

    /// `/moderator <navn>` eller `/moderator <navn> av`. Bare for eieren.
    pub(super) fn set_moderator(&mut self, arg: &str) -> Vec<Event> {
        let (name, how) = arg.split_once(' ').unwrap_or((arg, ""));
        let name = name.trim_start_matches('@').to_lowercase();
        let on = !matches!(how.trim(), "av" | "nei" | "off");
        if name.is_empty() {
            return reply("Skriv /moderator <navn>, eller /moderator <navn> av.");
        }
        let room = self.room.clone();
        let shown = {
            let mut st = self.hub.lock();
            if !self.owns(&st) || !st.shared.rooms.contains_key(&room) {
                return reply("Bare den som laget rommet kan velge moderatorer.");
            }
            if !st.accounts.exists(&name) {
                return reply(format!("{name} har ingen konto."));
            }
            if on && st.outranks(&room, &name) {
                return reply(format!("{name} styrer rommet fra før."));
            }
            let shown = st.accounts.display(&name);
            let Some(meta) = st.shared.rooms.get_mut(&room) else {
                return Vec::new();
            };
            if on {
                if meta.private && !meta.members.contains(&name) {
                    return reply(format!("Inviter {shown} til rommet først."));
                }
                meta.moderators.insert(name.clone());
            } else if !meta.moderators.remove(&name) {
                return reply(format!("{shown} er ikke moderator her."));
            }
            st.shared.save();
            shown
        };
        let what = if on {
            format!("Du er nå moderator i #{room}.")
        } else {
            format!("Du er ikke lenger moderator i #{room}.")
        };
        self.hub
            .send(SERVER_ID, Target::Account(name), system(what));
        self.hub.announce_room(&room);
        reply(if on {
            format!("{shown} er nå moderator.")
        } else {
            format!("{shown} er ikke moderator lenger.")
        })
    }

    /// `/romstum <navn> [minutter]`: kan ikke skrive i dette rommet. 0 opphever.
    pub(super) fn room_mute(&mut self, arg: &str) -> Vec<Event> {
        let (name, rest) = arg.split_once(' ').unwrap_or((arg, ""));
        let name = name.trim_start_matches('@').to_lowercase();
        if name.is_empty() {
            return reply("Skriv /romstum <navn> <minutter>.");
        }
        let minutes = rest.trim().parse::<i64>().unwrap_or(10).clamp(0, MAX_MUTE);
        let room = self.room.clone();
        let mut st = self.hub.lock();
        if !self.moderates(&st) || !st.shared.rooms.contains_key(&room) {
            return reply("Bare eieren og moderatorene kan gjøre dette.");
        }
        if !st.accounts.exists(&name) {
            return reply(format!(
                "{name} har ingen konto. Gjester kan tas ut med /fjern {name}."
            ));
        }
        if self.protected(&st, &name) {
            return reply("Du kan ikke dempe denne brukeren.");
        }
        let now = now();
        let Some(meta) = st.shared.rooms.get_mut(&room) else {
            return Vec::new();
        };
        meta.muted.retain(|_, until| *until > now);
        let was = if minutes == 0 {
            meta.muted.remove(&name).is_some()
        } else {
            meta.muted.insert(name.clone(), now + minutes * 60);
            false
        };
        let member = st.shared.may_enter(&room, Some(&name));
        st.shared.save();
        drop(st);
        if minutes > 0 {
            self.apply_mute(&name, Some(&room));
        } else if was && member {
            let text = format!("Du er ikke dempet i #{room} lenger.");
            let target = Target::Account(name.clone());
            self.hub.send(SERVER_ID, target, system(text));
        }
        reply(if minutes == 0 {
            format!("{name} kan skrive her igjen.")
        } else {
            format!("{name} kan ikke skrive i #{room} på {minutes} min.")
        })
    }

    /// `/invitasjon`, `/invitasjon ny [timer] [bruk]` og `/invitasjon trekk <nr>`.
    pub(super) fn invitation(&mut self, arg: &str) -> Vec<Event> {
        let parts: Vec<&str> = arg.split_whitespace().collect();
        let room = self.room.clone();
        let mut st = self.hub.lock();
        if !self.owns(&st) {
            return reply("Bare den som laget rommet kan lage invitasjonskoder.");
        }
        let now = now();
        let Some(meta) = st.shared.rooms.get_mut(&room) else {
            return reply("Dette rommet har ingen eier.");
        };
        meta.invites.retain(|i| i.alive(now));
        match parts.as_slice() {
            [] => vec![self.details(&st, None)],
            ["ny", rest @ ..] if rest.len() <= 2 => {
                if !meta.private {
                    return reply("Rommet er åpent: alle kan bli med uten kode.");
                }
                if meta.invites.len() >= MAX_INVITES {
                    return reply(format!(
                        "Rommet har alt {MAX_INVITES} koder ute. Trekk tilbake en først."
                    ));
                }
                let hours = rest.first().and_then(|s| s.parse::<i64>().ok());
                let uses = rest.get(1).and_then(|s| s.parse::<u32>().ok());
                let code = new_code();
                let Some(hash) = fingerprint(&code) else {
                    return Vec::new();
                };
                let highest = meta.invites.iter().map(|i| i.id).max().unwrap_or(0);
                let id = highest.max(meta.last_invite) + 1;
                meta.last_invite = id;
                meta.invites.push(Invite {
                    id,
                    hash,
                    expires: now + hours.unwrap_or(24).clamp(1, MAX_HOURS) * 3600,
                    uses_left: uses.unwrap_or(10).clamp(1, MAX_USES),
                });
                st.shared.save();
                vec![self.details(&st, Some(code))]
            }
            ["trekk", nr] => {
                let before = meta.invites.len();
                let nr = nr.parse::<u32>().ok();
                meta.invites.retain(|i| Some(i.id) != nr);
                if meta.invites.len() == before {
                    return reply("Fant ikke koden. Se numrene med /invitasjon.");
                }
                st.shared.save();
                let mut out = reply("Koden er trukket tilbake.");
                out.push(self.details(&st, None));
                out
            }
            _ => reply("Skriv /invitasjon ny [timer] [bruk] eller /invitasjon trekk <nr>."),
        }
    }

    /// `/kode <kode>`: inn i det private rommet koden gjelder.
    pub(super) fn redeem(&mut self, arg: &str) -> Vec<Event> {
        let Some(me) = self.account.clone() else {
            return reply("Logg inn for å bruke en invitasjonskode.");
        };
        if arg.is_empty() {
            return reply("Skriv /kode <kode>.");
        }
        let room = {
            let mut st = self.hub.lock();
            st.code_failures
                .retain(|_, (_, t)| t.elapsed() < FORGET_FAILED);
            if st
                .code_failures
                .get(&me)
                .is_some_and(|(n, _)| *n >= MAX_WRONG_CODES)
            {
                return reply("For mange feil koder. Vent et kvarter og prøv igjen.");
            }
            let now = now();
            let found = fingerprint(arg).and_then(|hash| {
                st.shared.rooms.iter_mut().find_map(|(name, meta)| {
                    let i = meta
                        .invites
                        .iter()
                        .position(|i| i.hash == hash && i.alive(now))?;
                    // Den som er tatt ut, må inviteres på nytt av eieren.
                    if meta.removed.contains(&me) {
                        return None;
                    }
                    // Er man med fra før, går det ikke av kvoten.
                    if meta.owner != me && meta.members.insert(me.clone()) {
                        meta.invites[i].uses_left -= 1;
                    }
                    Some(name.clone())
                })
            });
            let Some(room) = found else {
                let f = st.code_failures.entry(me).or_insert((0, Instant::now()));
                *f = (f.0 + 1, Instant::now());
                return reply(BAD_CODE);
            };
            st.shared.save();
            room
        };
        self.join_room(&room)
    }
}

#[cfg(test)]
mod tests;
