//! Meldinger: sende, svare, redigere, slette, reagere, feste, søke og bla bakover.

use super::*;
use crate::protocol::{Attachment, Extra, NEWLINE, Quote, Reaction};

/// Så mange meldinger sendes når man kommer inn i rommet, og per side bakover.
pub(super) const PAGE: usize = 100;
const MAX_FOUND: usize = 50;
const MAX_PINS: usize = 50;
/// Så mange ulike emojier kan stå under én melding.
const MAX_REACTIONS: usize = 20;
const QUOTE_LEN: usize = 120;
/// Krypterte meldinger er lengre enn teksten i dem.
const MAX_SEALED_LEN: usize = 24_000;
/// Markerer en avstemning: valgene blir stående selv om ingen har stemt.
const POLL: char = '📊';
const NUMBERS: [&str; 9] = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣", "6️⃣", "7️⃣", "8️⃣", "9️⃣"];

pub(super) fn cut(text: &str) -> String {
    let text = text.trim();
    let max = if crate::e2e::is_sealed(text) {
        MAX_SEALED_LEN
    } else {
        MAX_TEXT_LEN
    };
    text.chars().take(max).collect()
}

fn quote(event: &Event) -> Option<Quote> {
    let (from, text) = event.message()?;
    let text = if crate::e2e::is_sealed(text) {
        "🔒 kryptert melding".into()
    } else {
        text.replace(NEWLINE, " ").chars().take(QUOTE_LEN).collect()
    };
    Some(Quote {
        id: event.extra()?.id,
        name: from.name.clone(),
        text,
    })
}

/// `<id> <resten>`
fn id_and_rest(arg: &str) -> Option<(u64, &str)> {
    let (id, rest) = arg.split_once(' ').unwrap_or((arg, ""));
    Some((id.parse().ok().filter(|id| *id > 0)?, rest.trim()))
}

/// En emoji eller `:navn:`.
fn valid_emoji(e: &str) -> bool {
    let n = e.chars().count();
    if let Some(name) = e.strip_prefix(':').and_then(|e| e.strip_suffix(':')) {
        return valid_asset_name(name);
    }
    (1..=12).contains(&n) && !e.chars().any(|c| c.is_whitespace() || c.is_control())
        // Emojier er ikke vanlige bokstaver; 1️⃣ har variantmerke etter tallet.
        && e.chars().any(|c| c as u32 >= 0x203C)
}

impl Hub {
    /// En ny, stigende meldings-id (mikrosekunder siden 1970).
    pub(super) fn message_id(&self) -> u64 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_micros() as u64);
        let next = |last: u64| now.max(last + 1);
        let last = self
            .last_message
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |l| Some(next(l)))
            .unwrap_or_else(|l| l);
        next(last)
    }
}

impl Client {
    /// Grunnen til at brukeren ikke får skrive nå, hvis det er noen.
    pub(super) fn silenced(&self) -> Option<String> {
        let st = self.hub.lock();
        let until = st.accounts.get(self.last_account.as_deref()?)?.muted_until;
        let left = until - now();
        (left > 0).then(|| format!("Du kan ikke skrive på {} min til.", (left + 59) / 60))
    }

    fn new_extra(&self, reply: Option<Quote>, file: Option<Attachment>) -> Extra {
        Extra {
            id: self.hub.message_id(),
            account: self.account.is_some(),
            reply,
            file,
            nonce: self.sending.as_ref().map_or(0, |s| s.nonce),
            ..Default::default()
        }
    }

    /// Sender en melding til rommet.
    pub(super) fn say(
        &mut self,
        text: &str,
        reply_to: Option<Quote>,
        file: Option<Attachment>,
        choices: usize,
    ) -> Vec<Event> {
        if let Some(why) = self
            .silenced_here()
            .or_else(|| self.misplaced(&format!("#{}", self.room)))
        {
            return reply(why);
        }
        let mut extra = self.new_extra(reply_to, file);
        extra.reactions = NUMBERS[..choices.min(NUMBERS.len())]
            .iter()
            .map(|n| Reaction {
                emoji: (*n).into(),
                ..Default::default()
            })
            .collect();
        self.remember_mine(extra.id);
        let text = cut(text);
        let mentions_bot = crate::bot::is_mentioned(&text);
        let event = Event::Chat {
            from: self.profile(),
            text,
            ts: now(),
            extra,
        };
        let room = self.room();
        if !self.hub.record(&room, &event) {
            // Rommet er slettet.
            return match self.sending {
                Some(_) => reply(format!("#{room} finnes ikke lenger.")),
                None => Vec::new(),
            };
        }
        self.hub.post(self.id, &room, event);
        self.accepted();
        if mentions_bot && let Some(e) = self.hub.ask_bot(room) {
            return vec![e];
        }
        Vec::new()
    }

    /// Gjester eier meldingene sine så lenge de er tilkoblet.
    fn remember_mine(&mut self, id: u64) {
        if self.account.is_none() {
            self.my_messages.push(id);
            if self.my_messages.len() > 200 {
                self.my_messages.remove(0);
            }
        }
    }

    /// En melding i rommet mitt, eller en DM jeg er med i.
    fn find_message(&self, st: &State, id: u64) -> Option<Event> {
        let in_room = st.rooms.get(&self.room).and_then(|r| {
            r.history
                .iter()
                .rev()
                .find(|e| e.extra().is_some_and(|x| x.id == id))
                .cloned()
        });
        in_room.or_else(|| {
            let me = self.account.as_deref()?;
            let dm = st.accounts.dm(id)?;
            (dm.from.to_lowercase() == me || dm.to.to_lowercase() == me).then(|| dm.clone().event())
        })
    }

    fn is_mine(&self, event: &Event) -> bool {
        let (Some(x), Some((from, _))) = (event.extra(), event.message()) else {
            return false;
        };
        match &self.account {
            Some(acc) => x.account && from.name.to_lowercase() == *acc,
            None => !x.account && self.my_messages.contains(&x.id),
        }
    }

    /// Endrer en melding, lagrer den og sender den på nytt til alle som ser den.
    fn change(
        &mut self,
        id: u64,
        edit: impl FnOnce(&Client, &mut Event) -> Result<(), String>,
    ) -> Vec<Event> {
        // Alt skjer under låsen, så to samtidige endringer ikke sendes i feil rekkefølge.
        let mut st = self.hub.lock();
        let Some(mut event) = self.find_message(&st, id) else {
            return reply("Fant ikke meldingen. Den kan være slettet.");
        };
        if let Event::Private { from, to, .. } = &event {
            let (a, b) = (&from.name, to);
            if st.accounts.blocks(a, b) || st.accounts.blocks(b, a) {
                return reply("Du kan ikke endre denne samtalen.");
            }
        }
        if !matches!(event, Event::Private { .. })
            && let Some(why) = self.muted_here(&st)
        {
            return reply(why);
        }
        if let Err(e) = edit(self, &mut event) {
            return reply(e);
        }
        match &event {
            Event::Private {
                from,
                to,
                text,
                extra,
                ..
            } => {
                let (from, to) = (from.name.to_lowercase(), to.to_lowercase());
                let (text, extra) = (text.clone(), extra.clone());
                st.accounts.edit_dm(id, |d| {
                    d.text = text;
                    d.extra = extra;
                });
                for account in [from, to] {
                    let event = Box::new(event.clone());
                    self.hub
                        .send(SERVER_ID, Target::Account(account), Event::Update { event });
                }
            }
            _ => {
                let room = self.room.clone();
                if let Some(slot) = st.rooms.get_mut(&room).and_then(|r| {
                    r.history
                        .iter_mut()
                        .rev()
                        .find(|e| e.extra().is_some_and(|x| x.id == id))
                }) {
                    *slot = event.clone();
                }
                if let Some(store) = &self.hub.store {
                    store.append(&room, &event);
                }
                let event = Box::new(event);
                self.hub.to_room(SERVER_ID, &room, Event::Update { event });
            }
        }
        Vec::new()
    }

    pub(super) fn answer(&mut self, arg: &str) -> Vec<Event> {
        let Some((id, text)) = id_and_rest(arg).filter(|(_, t)| !t.is_empty()) else {
            return reply("Skriv /svar <id> <tekst>. I appen: hold pekeren over meldingen.");
        };
        self.answer_with(id, text, None)
    }

    fn answer_with(&mut self, id: u64, text: &str, file: Option<Attachment>) -> Vec<Event> {
        let found = {
            let st = self.hub.lock();
            self.find_message(&st, id)
        };
        let Some(event) = found else {
            return reply("Fant ikke meldingen du svarer på.");
        };
        let q = quote(&event);
        match event {
            Event::Private { from, to, .. } => {
                let mine = self.account.as_deref() == Some(from.name.to_lowercase().as_str());
                self.send_dm(if mine { &to } else { &from.name }, text, q, file)
            }
            _ => self.say(text, q, file, 0),
        }
    }

    pub(super) fn edit_message(&mut self, arg: &str) -> Vec<Event> {
        let Some((id, text)) = id_and_rest(arg).filter(|(_, t)| !t.is_empty()) else {
            return reply("Skriv /rediger <id> <ny tekst>.");
        };
        if let Some(why) = self.silenced() {
            return reply(why);
        }
        let new = cut(text);
        self.change(id, |me, event| {
            if !me.is_mine(event) {
                return Err("Du kan bare redigere dine egne meldinger.".into());
            }
            if let Event::Chat { text, extra, .. } | Event::Private { text, extra, .. } = event
                && *text != new
            {
                *text = new;
                extra.edited = true;
            }
            Ok(())
        })
    }

    pub(super) fn delete_message(&mut self, arg: &str) -> Vec<Event> {
        let Some((id, _)) = id_and_rest(arg) else {
            return reply("Skriv /slett <id>.");
        };
        let file = {
            let mut st = self.hub.lock();
            let Some(event) = self.find_message(&st, id) else {
                return reply("Fant ikke meldingen. Den kan være slettet.");
            };
            let private = matches!(event, Event::Private { .. });
            if !self.is_mine(&event) && (private || !self.moderates(&st)) {
                return reply("Du kan bare slette dine egne meldinger.");
            }
            if !self.is_mine(&event) && self.above_me(&st, &event) {
                return reply("Du kan ikke slette meldingene til eieren.");
            }
            if let Event::Private { from, to, .. } = &event {
                st.accounts.delete_dm(id);
                for account in [&from.name, to] {
                    self.hub.send(
                        SERVER_ID,
                        Target::Account(account.to_lowercase()),
                        Event::Deleted { id },
                    );
                }
            } else {
                let room = self.room.clone();
                let mut quoting = Vec::new();
                if let Some(r) = st.rooms.get_mut(&room) {
                    r.history.retain(|e| e.extra().is_none_or(|x| x.id != id));
                    // Svarene siterer teksten; den skal også bort.
                    for e in &mut r.history {
                        if let Some(q) = e.extra_mut().and_then(|x| x.reply.as_mut())
                            && q.id == id
                        {
                            q.text = "(slettet melding)".into();
                            quoting.push(e.clone());
                        }
                    }
                }
                if let Some(store) = &self.hub.store {
                    store.append(&room, &Event::Deleted { id });
                    quoting.iter().for_each(|e| store.append(&room, e));
                }
                self.hub.to_room(SERVER_ID, &room, Event::Deleted { id });
                for event in quoting.into_iter().map(Box::new) {
                    self.hub.to_room(SERVER_ID, &room, Event::Update { event });
                }
            }
            event.extra().and_then(|x| x.file.clone())
        };
        if let Some(f) = file {
            self.drop_file(&f.id);
        }
        Vec::new()
    }

    pub(super) fn react(&mut self, arg: &str) -> Vec<Event> {
        let Some(name) = self.account.is_some().then(|| self.profile().name) else {
            return reply("Logg inn for å reagere på meldinger.");
        };
        if let Some(why) = self.silenced() {
            return reply(why);
        }
        let Some((id, rest)) = id_and_rest(arg) else {
            return reply("Skriv /reager <id> <emoji> [super].");
        };
        let (emoji, big) = match rest.split_once(' ') {
            Some((e, how)) => (e, how.trim() == "super"),
            None => (rest, false),
        };
        if !valid_emoji(emoji) {
            return reply("Reager med en emoji, eller :navn: på en egen.");
        }
        self.change(id, |_, event| {
            let poll = event.message().is_some_and(|(_, t)| t.starts_with(POLL));
            let Some(x) = event.extra_mut() else {
                return Err("Kan ikke reagere på denne.".into());
            };
            let at = x.reactions.iter().position(|r| r.emoji == emoji);
            let i = match at {
                Some(i) => i,
                None if x.reactions.len() >= MAX_REACTIONS => {
                    return Err("Meldingen har nok reaksjoner.".into());
                }
                None => {
                    x.reactions.push(Reaction {
                        emoji: emoji.into(),
                        ..Default::default()
                    });
                    x.reactions.len() - 1
                }
            };
            let r = &mut x.reactions[i];
            let had = r.names.contains(&name);
            let upgrade = had && big && !r.supers.contains(&name);
            r.supers.retain(|n| *n != name);
            if had && !upgrade {
                r.names.retain(|n| *n != name);
            } else {
                if !had {
                    r.names.push(name.clone());
                }
                if big {
                    r.supers.push(name.clone());
                }
            }
            if r.names.is_empty() && !poll {
                x.reactions.remove(i);
            }
            Ok(())
        })
    }

    pub(super) fn pin(&mut self, arg: &str) -> Vec<Event> {
        let Some((id, _)) = id_and_rest(arg) else {
            return self.pins();
        };
        if self.account.is_none() {
            return reply("Logg inn for å feste meldinger.");
        }
        if let Some(why) = self.silenced() {
            return reply(why);
        }
        let pins = self.pinned().len();
        let moderates = self.moderates(&self.hub.lock());
        let mut on = false;
        let mut out = self.change(id, |me, event| {
            let private = matches!(event, Event::Private { .. });
            if !private && !moderates && !me.is_mine(event) {
                return Err("Du kan bare feste dine egne meldinger her.".into());
            }
            let Some(x) = event.extra_mut() else {
                return Err("Kan ikke feste denne.".into());
            };
            if !x.pinned && pins >= MAX_PINS {
                return Err(format!("Rommet har allerede {MAX_PINS} festede meldinger."));
            }
            x.pinned = !x.pinned;
            on = x.pinned;
            Ok(())
        });
        if out.is_empty() {
            let what = if on { "festet" } else { "løsnet" };
            out = reply(format!("Meldingen er {what}."));
        }
        out
    }

    fn pinned(&self) -> Vec<Event> {
        let st = self.hub.lock();
        let Some(r) = st.rooms.get(&self.room) else {
            return Vec::new();
        };
        r.history
            .iter()
            .filter(|e| e.extra().is_some_and(|x| x.pinned))
            .cloned()
            .collect()
    }

    pub(super) fn pins(&self) -> Vec<Event> {
        vec![Event::Found {
            title: format!("festet i #{}", self.room),
            events: self.pinned(),
        }]
    }

    /// `/søk <tekst>` i rommet, `/søkdm <navn> <tekst>` i en samtale. Nyeste først.
    pub(super) fn search(&self, with: Option<&str>, text: &str) -> Vec<Event> {
        let needle = text.trim().to_lowercase();
        if needle.chars().count() < 2 {
            return reply("Søk med minst to tegn: /søk <tekst>");
        }
        let hit = |e: &Event| {
            e.message().is_some_and(|(from, t)| {
                t.to_lowercase().contains(&needle) || from.name.to_lowercase() == needle
            }) || e
                .extra()
                .and_then(|x| x.file.as_ref())
                .is_some_and(|f| f.name.to_lowercase().contains(&needle))
        };
        let st = self.hub.lock();
        let events: Vec<Event> = match (with, self.account.as_deref()) {
            (Some(peer), Some(me)) => st
                .accounts
                .whole_conversation(me, peer)
                .rev()
                .map(|d| d.clone().event())
                .filter(hit)
                .take(MAX_FOUND)
                .collect(),
            (Some(_), None) => return reply("Logg inn for å søke i samtaler."),
            (None, _) => st
                .rooms
                .get(&self.room)
                .map(|r| {
                    let found = r.history.iter().rev().filter(|e| hit(e));
                    found.take(MAX_FOUND).cloned().collect()
                })
                .unwrap_or_default(),
        };
        let place = with.map_or(format!("#{}", self.room), |p| format!("@{p}"));
        vec![Event::Found {
            title: format!("«{}» i {place}", text.trim()),
            events,
        }]
    }

    /// Meldingene før `id` i rommet. `/eldre <id> <mål>` henter helt tilbake til
    /// målet i én sending, så man kan hoppe til et gammelt sitat.
    pub(super) fn older(&self, arg: &str) -> Vec<Event> {
        let Some((id, rest)) = id_and_rest(arg) else {
            return reply("Skriv /eldre <id>.");
        };
        let st = self.hub.lock();
        let Some(h) = st.rooms.get(&self.room).map(|r| &r.history) else {
            return Vec::new();
        };
        let end = h
            .iter()
            .position(|e| e.extra().is_some_and(|x| x.id == id))
            .unwrap_or(0);
        let mut start = end.saturating_sub(PAGE);
        if let Ok(target) = rest.parse::<u64>()
            && let Some(at) = h
                .range(..end)
                .position(|e| e.extra().is_some_and(|x| x.id == target && target > 0))
        {
            // Litt sammenheng før meldingen man hopper til.
            start = start.min(at.saturating_sub(20));
        }
        vec![Event::Older {
            events: h.range(start..end).cloned().collect(),
            more: start > 0,
        }]
    }

    /// `/avstemning Spørsmål | valg | valg`
    pub(super) fn poll(&mut self, arg: &str) -> Vec<Event> {
        let parts: Vec<&str> = arg
            .split('|')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if !(3..=NUMBERS.len() + 1).contains(&parts.len()) {
            return reply("Skriv /avstemning Spørsmål | valg 1 | valg 2 (opptil 9 valg).");
        }
        let mut text = format!("{POLL} **{}**", parts[0]);
        for (n, choice) in NUMBERS.iter().zip(&parts[1..]) {
            text.push_str(&format!("{NEWLINE}{n} {choice}"));
        }
        self.say(&text, None, None, parts.len() - 1)
    }

    /// `/vedlegg <fil-id> [tekst]` i rommet, `/vedlegg svar:<id> <fil-id> [tekst]` som svar.
    pub(super) fn attach(&mut self, arg: &str) -> Vec<Event> {
        let (to, rest) = match arg.strip_prefix("svar:").and_then(id_and_rest) {
            Some((id, rest)) => (Some(id), rest),
            None => (None, arg),
        };
        let (file, text) = match self.attachment(rest) {
            Ok(x) => x,
            Err(e) => return reply(e),
        };
        match to {
            Some(id) => self.answer_with(id, &text, Some(file)),
            None => self.say(&text, None, Some(file), 0),
        }
    }

    /// `/dmvedlegg <navn> <fil-id> [tekst]`
    pub(super) fn attach_dm(&mut self, arg: &str) -> Vec<Event> {
        let Some((to, rest)) = arg.split_once(' ') else {
            return reply("Skriv /dmvedlegg <navn> <fil-id> [tekst].");
        };
        match self.attachment(rest.trim()) {
            Ok((file, text)) => self.send_dm(to, &text, None, Some(file)),
            Err(e) => reply(e),
        }
    }

    fn attachment(&self, arg: &str) -> Result<(Attachment, String), String> {
        let (id, text) = arg.split_once(' ').unwrap_or((arg, ""));
        let info = self.my_file(id)?;
        // Klienter som ikke viser filer, ser i det minste navnet.
        let text = if text.trim().is_empty() {
            format!("📎 {}", info.name)
        } else {
            text.trim().to_string()
        };
        Ok((
            Attachment {
                id: info.id,
                name: info.name,
                size: info.size,
            },
            text,
        ))
    }
}

pub(super) fn dm_extra(
    client: &mut Client,
    stored: bool,
    reply: Option<Quote>,
    file: Option<Attachment>,
) -> Extra {
    let mut x = client.new_extra(reply, file);
    if !stored {
        x.id = 0; // ikke lagret, så den kan ikke redigeres eller svares på
    }
    x
}
