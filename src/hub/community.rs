//! Rom med eier, invitasjoner, egne emojier og lyder, blokkering og moderering.

use super::*;
use crate::files::Info;
use crate::protocol::{ASSET_KINDS, Asset};
use crate::shared::{MAX_ASSETS, MAX_ASSETS_EACH, MAX_ROOMS_EACH, MAX_TOPIC, max_size};

pub(super) fn valid_asset_name(name: &str) -> bool {
    (2..=32).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

impl State {
    /// Alle filer som er i bruk: i meldinger, som emojier og lyder, og på profiler.
    pub(super) fn used_files(&self) -> HashSet<String> {
        let in_message = |x: &Extra| x.file.as_ref().map(|f| f.id.clone());
        let mut used: HashSet<String> = self.accounts.card_files().map(String::from).collect();
        used.extend(self.shared.assets.iter().map(|a| a.file.clone()));
        used.extend(
            self.accounts
                .dms()
                .iter()
                .filter_map(|d| in_message(&d.extra)),
        );
        for room in self.rooms.values() {
            used.extend(room.history.iter().filter_map(|e| in_message(e.extra()?)));
        }
        used
    }

    pub(super) fn is_admin(&self, account: &str) -> bool {
        self.admins.contains(account)
    }
}

impl Client {
    pub(super) fn is_admin(&self) -> bool {
        let Some(me) = &self.account else {
            return false;
        };
        self.hub.lock().is_admin(me)
    }

    /// Kan styre rommet (emne, privat, medlemmer, moderatorer, sletting):
    /// eieren og administratorer.
    pub(super) fn owns(&self, st: &State) -> bool {
        let Some(me) = &self.account else {
            return false;
        };
        st.is_admin(me)
            || st
                .shared
                .rooms
                .get(&self.room)
                .is_some_and(|r| r.owner == *me)
    }

    /// Kan slette andres meldinger, dempe og ta folk ut av rommet: de som eier
    /// det, og moderatorene de har valgt.
    pub(super) fn moderates(&self, st: &State) -> bool {
        self.owns(st)
            || self.account.as_ref().is_some_and(|me| {
                st.shared
                    .rooms
                    .get(&self.room)
                    .is_some_and(|r| r.moderators.contains(me))
            })
    }

    /// Rommet får en eier når en innlogget bruker lager det. Kalles før man går inn.
    pub(super) fn claim_room(&self, st: &mut State, room: &str) {
        let Some(me) = &self.account else { return };
        if room == LOBBY || st.rooms.contains_key(room) || st.shared.rooms.contains_key(room) {
            return;
        }
        if st.shared.rooms.values().filter(|r| r.owner == *me).count() >= MAX_ROOMS_EACH {
            return;
        }
        st.shared.rooms.insert(
            room.into(),
            crate::shared::RoomMeta {
                owner: me.clone(),
                ..Default::default()
            },
        );
        st.shared.save();
    }

    /// Endrer rommet du er i, hvis du eier det (eller er administrator).
    fn edit_room(
        &mut self,
        edit: impl FnOnce(&mut State, &str) -> Result<String, String>,
    ) -> Vec<Event> {
        let room = self.room.clone();
        let done = {
            let mut st = self.hub.lock();
            if !self.owns(&st) || !st.shared.rooms.contains_key(&room) {
                return reply("Bare den som laget rommet kan gjøre dette.");
            }
            let r = edit(&mut st, &room);
            st.shared.save();
            r
        };
        match done {
            Ok(text) => {
                self.hub.announce_room(&room);
                reply(text)
            }
            Err(e) => reply(e),
        }
    }

    pub(super) fn set_topic(&mut self, arg: &str) -> Vec<Event> {
        if let Some(why) = self.silenced_here() {
            return reply(why);
        }
        let topic: String = arg.chars().take(MAX_TOPIC).collect();
        self.edit_room(|st, room| {
            st.shared.rooms.entry(room.into()).or_default().topic = topic;
            Ok("Emnet er oppdatert.".into())
        })
    }

    /// Slår «bare for inviterte» av og på. De som er i rommet og har konto, får bli.
    pub(super) fn toggle_private(&mut self) -> Vec<Event> {
        let mut gone = Vec::new();
        let mut dropped = Vec::new();
        let hub = self.hub.clone();
        let events = self.edit_room(|st, room| {
            // De som står i rommet, og de som snakker der fra et annet rom.
            let here: Vec<(u64, Option<String>, bool)> = st
                .users
                .iter()
                .filter(|(_, u)| u.room == room || u.talks_in(room))
                .map(|(id, u)| (*id, u.account.clone(), u.room == room))
                .collect();
            let r = st.shared.rooms.entry(room.into()).or_default();
            r.private = !r.private;
            if !r.private {
                return Ok("Rommet er åpent for alle igjen.".into());
            }
            let mut guests = Vec::new();
            for (id, account, standing) in here {
                match account {
                    Some(a) => {
                        r.removed.remove(&a);
                        r.members.insert(a);
                    }
                    None => guests.push((id, standing)),
                }
            }
            for (id, standing) in guests {
                if standing {
                    gone.extend(hub.evict(st, &Target::User(id), "Rommet ble privat.", true));
                } else {
                    dropped.push((id, st.end_voice(id)));
                }
            }
            Ok("Rommet er nå privat. Slipp inn flere med /inviter <navn>.".into())
        });
        self.hub.after_evict(gone);
        let room = self.room.clone();
        for (id, ended) in dropped {
            self.dropped_from_voice(id, ended, &format!("#{room} ble privat."));
        }
        events
    }

    fn remove_session(&self, target: Target, reason: &str, again: bool) {
        let gone = self.hub.evict(&mut self.hub.lock(), &target, reason, again);
        self.hub.after_evict(gone);
    }

    /// Sier fra til en som er tatt ut av talen fra et annet rom, og til de
    /// andre. Selve plassen er alt tatt (se [`State::end_voice`]).
    pub(super) fn dropped_from_voice(&self, id: u64, ended: Option<(String, bool)>, why: &str) {
        let Some((room, stays)) = ended else { return };
        self.hub.voice_ended(id, &room, stays);
        let text = format!("Du er ute av talen: {why}");
        self.hub.send(SERVER_ID, Target::User(id), system(text));
    }

    pub(super) fn invite(&mut self, name: &str) -> Vec<Event> {
        let name = name.trim_start_matches('@').to_lowercase();
        if name.is_empty() {
            return reply("Skriv /inviter <navn>.");
        }
        let room = self.room.clone();
        let target = name.clone();
        let mut ok = false;
        let out = self.edit_room(|st, room| {
            let Some(real) = st.accounts.get(&name).map(|a| a.name.clone()) else {
                return Err(format!("{name} har ingen konto."));
            };
            let r = st.shared.rooms.entry(room.into()).or_default();
            r.removed.remove(&name);
            r.members.insert(name);
            ok = true;
            Ok(format!("{real} er invitert til #{room}."))
        });
        if ok {
            let me = self.profile().name;
            self.hub.send(
                SERVER_ID,
                Target::Account(target),
                system(format!(
                    "{me} inviterte deg til #{room}. Gå dit med /join {room}"
                )),
            );
        }
        out
    }

    /// `/fjern <navn>`: ut av rommet. I private rom mister man også invitasjonen.
    pub(super) fn remove_from_room(&mut self, name: &str) -> Vec<Event> {
        let name = name.trim_start_matches('@').to_lowercase();
        let room = self.room.clone();
        let mut sessions = Vec::new();
        let mut talking = Vec::new();
        let mut gone = Vec::new();
        let mut dropped = Vec::new();
        {
            let mut st = self.hub.lock();
            if !self.moderates(&st) {
                return reply("Bare eieren og moderatorene kan gjøre dette.");
            }
            if self.protected(&st, &name) {
                return reply("Du kan ikke fjerne denne brukeren.");
            }
            sessions.extend(
                st.users
                    .iter()
                    .filter(|(_, u)| u.room == room && u.profile.name.to_lowercase() == name)
                    .map(|(id, _)| *id),
            );
            talking.extend(
                st.users
                    .iter()
                    .filter(|(_, u)| {
                        u.room != room
                            && u.talks_in(&room)
                            && (u.profile.name.to_lowercase() == name
                                || u.account.as_deref() == Some(name.as_str()))
                    })
                    .map(|(id, _)| *id),
            );
            let account = st.accounts.exists(&name);
            let meta = st.shared.rooms.get_mut(&room);
            let member = meta
                .as_ref()
                .is_some_and(|r| r.members.contains(&name) || r.moderators.contains(&name));
            if sessions.is_empty() && talking.is_empty() && !member {
                return reply(format!("{name} er ikke i dette rommet."));
            }
            if let Some(r) = meta {
                r.members.remove(&name);
                r.moderators.remove(&name);
                if account {
                    r.removed.insert(name.clone());
                }
            }
            st.shared.save();
            let why = format!("Du ble tatt ut av #{room}.");
            for id in sessions {
                gone.extend(self.hub.evict(&mut st, &Target::User(id), &why, true));
            }
            for id in talking {
                dropped.push((id, st.end_voice(id)));
            }
        }
        self.hub.after_evict(gone);
        for (id, ended) in dropped {
            self.dropped_from_voice(id, ended, &format!("Du ble tatt ut av #{room}."));
        }
        self.hub.announce_room(&room);
        reply(format!("{name} er fjernet fra #{room}."))
    }

    pub(super) fn delete_room(&mut self) -> Vec<Event> {
        let room = self.room.clone();
        let mut gone = Vec::new();
        let mut dropped = Vec::new();
        let mut quiet = Vec::new();
        {
            let mut st = self.hub.lock();
            if !self.owns(&st) || !st.shared.rooms.contains_key(&room) {
                return reply("Bare den som laget rommet kan slette det.");
            }
            let others: Vec<u64> = st
                .users
                .iter()
                .filter(|(id, u)| u.room == room && **id != self.id)
                .map(|(id, _)| *id)
                .collect();
            st.shared.rooms.remove(&room);
            st.shared.save();
            st.rooms.remove(&room);
            if let Some(store) = &self.hub.store {
                store.append(&room, &Event::Deleted { id: 0 });
            }
            let why = format!("#{room} ble slettet.");
            for id in others {
                gone.extend(self.hub.evict(&mut st, &Target::User(id), &why, true));
            }
            // Plassene som er igjen i talekanalen, også din egen.
            let talking: Vec<(u64, bool)> = st
                .users
                .iter()
                .filter(|(_, u)| u.talks_in(&room))
                .map(|(id, u)| (*id, u.room != room && *id != self.id))
                .collect();
            for (id, elsewhere) in talking {
                if elsewhere {
                    dropped.push((id, st.end_voice(id)));
                } else {
                    quiet.push((id, st.end_voice(id)));
                }
            }
        }
        self.hub.after_evict(gone);
        for (id, ended) in dropped {
            self.dropped_from_voice(id, ended, &format!("#{room} ble slettet."));
        }
        for (id, ended) in quiet {
            if let Some((old, stays)) = ended {
                self.hub.voice_ended(id, &old, stays);
            }
        }
        let mut out = self.join_room(LOBBY);
        out.push(system(format!("#{room} er slettet.")));
        out
    }

    // ── Moderering ─────────────────────────────────────────────────

    /// `/kast`, `/utesteng`, `/opphev` og `/stum`. Bare for administratorer.
    pub(super) fn moderate(&mut self, what: &str, arg: &str) -> Vec<Event> {
        if !self.is_admin() {
            return reply("Bare administratorer kan gjøre dette.");
        }
        let (name, rest) = arg.split_once(' ').unwrap_or((arg, ""));
        let name = name.trim_start_matches('@').to_lowercase();
        if name.is_empty() {
            return reply(format!("Skriv /{what} <navn>."));
        }
        let (exists, online) = {
            let st = self.hub.lock();
            if st.is_admin(&name) {
                return reply("Administratorer kan ikke modereres.");
            }
            (st.accounts.exists(&name), st.find_user(&name))
        };
        let account = Target::Account(name.clone());
        match what {
            "kast" => {
                let Some(id) = online else {
                    return reply(format!("{name} er ikke pålogget."));
                };
                let target = if exists { account } else { Target::User(id) };
                self.remove_session(target, "Du ble kastet ut av en administrator.", false);
                reply(format!("{name} er kastet ut."))
            }
            _ if !exists => reply(format!("{name} har ingen konto. Bruk /kast for gjester.")),
            "utesteng" => {
                self.hub.lock().accounts.edit(&name, |a| a.banned = true);
                self.remove_session(account, "Kontoen din er utestengt.", false);
                reply(format!("{name} er utestengt. Angre med /opphev {name}."))
            }
            "stum" => {
                let min: i64 = rest.trim().parse().unwrap_or(10).clamp(1, 40_320);
                let until = now() + min * 60;
                self.hub
                    .lock()
                    .accounts
                    .edit(&name, |a| a.muted_until = until);
                self.apply_mute(&name, None);
                reply(format!("{name} kan ikke skrive på {min} min."))
            }
            _ => {
                self.hub.lock().accounts.edit(&name, |a| {
                    a.banned = false;
                    a.muted_until = 0;
                });
                reply(format!("{name} er sluppet inn igjen."))
            }
        }
    }

    pub(super) fn block(&mut self, name: &str, on: bool) -> Vec<Event> {
        let Some(me) = self.account.clone() else {
            return reply("Logg inn for å blokkere noen.");
        };
        let name = name.trim_start_matches('@').to_lowercase();
        if name.is_empty() {
            return vec![self.hub.lock().blocked_event(&me)];
        }
        let event = {
            let mut st = self.hub.lock();
            if name == me || !st.accounts.exists(&name) {
                return reply(format!("Fant ingen konto som heter {name}."));
            }
            if on {
                st.accounts.unfriend(&me, &name);
            }
            st.accounts.edit(&me, |a| {
                if on {
                    a.blocked.insert(name.clone());
                } else {
                    a.blocked.remove(&name);
                }
            });
            st.blocked_event(&me)
        };
        self.hub.push_friends(&me);
        self.hub.push_friends(&name);
        self.hub.send(SERVER_ID, Target::Account(me), event);
        reply(if on {
            format!("{name} er blokkert. Angre med /opphevblokk {name}.")
        } else {
            format!("{name} er ikke blokkert lenger.")
        })
    }

    // ── Filer, emojier, klistremerker og lyder ─────────────────────

    /// `/fil <merkelapp> <størrelse> <navn>`: gir en billett til opplastingen.
    pub(super) fn reserve_file(&mut self, arg: &str) -> Vec<Event> {
        let Some(me) = self.account.clone() else {
            return reply("Logg inn for å dele filer.");
        };
        if let Some(why) = self.silenced() {
            return reply(why);
        }
        let mut parts = arg.splitn(3, ' ');
        let (Some(tag), Some(size), Some(name)) = (
            parts.next(),
            parts.next().and_then(|s| s.parse::<u64>().ok()),
            parts.next(),
        ) else {
            return reply("Dra en fil inn i appen for å dele den.");
        };
        let Some(files) = self.hub.files() else {
            return reply("Denne serveren tar ikke imot filer.");
        };
        let mut got = files.reserve(&me, name, size);
        // Fullt? Rydd bort filer ingen bruker lenger (høyst én gang i minuttet), og prøv igjen.
        if got.is_err() && size <= files.max_file() {
            let used = {
                let mut st = self.hub.lock();
                let due = st
                    .pruned
                    .is_none_or(|t| t.elapsed() > Duration::from_secs(60));
                due.then(|| {
                    st.pruned = Some(Instant::now());
                    st.used_files()
                })
            };
            if let Some(used) = used {
                files.prune(&used);
                got = files.reserve(&me, name, size);
            }
        }
        match got {
            Ok(ticket) => vec![Event::Ticket {
                ticket,
                tag: tag.chars().take(40).collect(),
            }],
            Err(e) => reply(e),
        }
    }

    /// En fil brukeren selv har lastet opp.
    pub(super) fn my_file(&self, id: &str) -> Result<Info, String> {
        let me = self
            .account
            .as_deref()
            .ok_or("Logg inn for å dele filer.")?;
        self.hub
            .files()
            .and_then(|f| f.get(id))
            .filter(|i| i.owner == me)
            .ok_or_else(|| "Fant ikke filen.".into())
    }

    /// Sletter en fil hvis den ikke lenger er i bruk noe sted.
    pub(super) fn drop_file(&self, id: &str) {
        let used = {
            let st = self.hub.lock();
            st.used_files().contains(id)
        };
        if !used && let Some(files) = self.hub.files() {
            files.delete(id);
        }
    }

    /// `/emoji`, `/klistremerke` og `/lydtavle`: `ny <navn> <fil-id>` eller `slett <navn>`.
    pub(super) fn asset(&mut self, kind: &str, arg: &str) -> Vec<Event> {
        debug_assert!(ASSET_KINDS.contains(&kind));
        let parts: Vec<&str> = arg.split_whitespace().collect();
        match parts.as_slice() {
            ["ny", name, file] => {
                if !valid_asset_name(name) {
                    return reply("Navnet må ha 2–32 bokstaver, tall, - eller _.");
                }
                let info = match self.my_file(file) {
                    Ok(i) => i,
                    Err(e) => return reply(e),
                };
                let refuse = {
                    let mut st = self.hub.lock();
                    let mine = st.shared.assets.iter().filter(|a| a.by == info.owner);
                    if info.size > max_size(kind) {
                        Some(format!(
                            "Filen er for stor. Høyst {} kB.",
                            max_size(kind) / 1024
                        ))
                    } else if mine.count() >= MAX_ASSETS_EACH {
                        Some(format!(
                            "Du kan ha høyst {MAX_ASSETS_EACH}. Slett en først."
                        ))
                    } else if st.shared.assets.len() >= MAX_ASSETS {
                        Some("Serveren har ikke plass til flere.".into())
                    } else if st.shared.asset(kind, name).is_some() {
                        Some(format!("«{name}» finnes allerede."))
                    } else {
                        st.shared.assets.push(Asset {
                            kind: kind.into(),
                            name: (*name).into(),
                            file: info.id.clone(),
                            by: info.owner.clone(),
                        });
                        st.shared.save();
                        None
                    }
                };
                if let Some(why) = refuse {
                    self.drop_file(&info.id);
                    return reply(why);
                }
                self.hub.announce_assets();
                reply(format!("«{name}» er lagt til. Alle kan bruke den."))
            }
            ["slett", name] => {
                let admin = self.is_admin();
                let file = {
                    let mut st = self.hub.lock();
                    let Some(a) = st.shared.asset(kind, name).cloned() else {
                        return reply(format!("Fant ikke «{name}»."));
                    };
                    if !admin && self.account.as_deref() != Some(a.by.as_str()) {
                        return reply("Du kan bare slette dine egne.");
                    }
                    st.shared.assets.retain(|x| *x != a);
                    st.shared.save();
                    a.file
                };
                self.drop_file(&file);
                self.hub.announce_assets();
                reply(format!("«{name}» er slettet."))
            }
            [name] if kind == "lyd" => self.play_sound(name),
            _ => {
                let st = self.hub.lock();
                let names: Vec<&str> = st
                    .shared
                    .assets
                    .iter()
                    .filter(|a| a.kind == kind)
                    .map(|a| a.name.as_str())
                    .collect();
                reply(if names.is_empty() {
                    format!("Ingen av typen {kind} ennå. Legg til i appen (Ctrl+E).")
                } else {
                    format!("{kind}: {}", names.join(", "))
                })
            }
        }
    }

    /// Spiller en lyd fra lydtavla for alle i talekanalen.
    pub(super) fn play_sound(&mut self, name: &str) -> Vec<Event> {
        let Some(room) = self.seat().map(|s| s.room.clone()) else {
            return reply("Bli med i talen først (/tale).");
        };
        if self
            .last_sound
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
        {
            return Vec::new();
        }
        // Lyden går til samtalen, som kan være i et annet rom enn du står i.
        let muted = self
            .hub
            .lock()
            .mute_reason(self.last_account.as_deref(), &room);
        if let Some(why) = muted {
            return reply(why);
        }
        let Some(a) = self.hub.lock().shared.asset("lyd", name).cloned() else {
            return reply(format!("Fant ikke lyden «{name}»."));
        };
        self.last_sound = Some(Instant::now());
        self.hub.send(
            SERVER_ID,
            Target::Voice(room),
            Event::Board {
                from: self.profile().name,
                name: a.name,
                file: a.file,
            },
        );
        Vec::new()
    }

    /// `/avatarbilde` og `/bannerbilde`: en opplastet fil, eller tomt for å fjerne.
    pub(super) fn card_image(&mut self, banner: bool, id: &str) -> Vec<Event> {
        if !id.is_empty() {
            match self.my_file(id) {
                Err(e) => return reply(e),
                Ok(i) if i.size > 8 * 1024 * 1024 => {
                    self.drop_file(id);
                    return reply("Bildet er for stort. Høyst 8 MB.");
                }
                Ok(_) => {}
            }
        }
        let mut old = String::new();
        let what = if banner {
            "Bannerbildet"
        } else {
            "Profilbildet"
        };
        let out = self.edit_card(id, 32, what, |c, v| {
            let slot = if banner {
                &mut c.banner_file
            } else {
                &mut c.avatar_file
            };
            old = std::mem::replace(slot, v);
        });
        if !old.is_empty() && old != id {
            self.drop_file(&old);
        }
        out
    }
}

impl State {
    pub(super) fn blocked_event(&self, account: &str) -> Event {
        Event::Blocked {
            names: self
                .accounts
                .get(account)
                .map(|a| a.blocked.iter().cloned().collect())
                .unwrap_or_default(),
        }
    }
}

impl Hub {
    pub(super) fn assets_event(&self) -> Event {
        Event::Assets {
            list: self.lock().shared.assets.clone(),
        }
    }

    fn announce_assets(&self) {
        self.send(SERVER_ID, Target::Everyone, self.assets_event());
    }
}

/// Det som må sies videre etter at en økt er kastet ut, når låsen er sluppet.
pub(super) struct Evicted {
    voice: Option<String>,
    screen: Option<String>,
}

impl Hub {
    /// Kaster ut øktene `target` peker på. Kalles med låsen holdt av den som
    /// endret tilgangen, så ingenting som sies etterpå rekker fram foran beskjeden.
    pub(super) fn evict(
        &self,
        st: &mut State,
        target: &Target,
        reason: &str,
        again: bool,
    ) -> Vec<Evicted> {
        let kicked = Event::Kicked {
            reason: reason.into(),
            again,
        };
        let hit: Vec<u64> = st
            .users
            .iter()
            .filter(|(id, user)| match target {
                Target::User(t) => t == *id,
                Target::Account(a) => user.account.as_ref() == Some(a),
                _ => false,
            })
            .map(|(id, _)| *id)
            .collect();
        let mut gone = Vec::new();
        for id in hit {
            let Some(user) = st.users.get_mut(&id) else {
                continue;
            };
            user.kicked = Some(kicked.clone());
            let room = user.room.clone();
            // Ut av talen og skjermdelingen straks, ikke først når økta har lukket.
            let voice = st.end_voice(id).map(|(room, stays)| {
                if stays {
                    let event = Event::VoiceEnded { room: room.clone() };
                    self.send(SERVER_ID, Target::User(id), event);
                }
                room
            });
            let screen = st.stop_screen(id).then_some(room);
            gone.push(Evicted { voice, screen });
        }
        self.send(SERVER_ID, target.clone(), kicked);
        gone
    }

    pub(super) fn after_evict(&self, gone: Vec<Evicted>) {
        for e in gone {
            if let Some(room) = e.voice {
                self.announce_voice(&room);
            }
            if let Some(room) = e.screen {
                self.announce_screens(&room);
            }
        }
    }
}
