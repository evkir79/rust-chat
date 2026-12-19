//! Det appen vet om chatten, bygd opp fra hendelsene serveren sender.
//! Ingen tegning her, så det er lett å teste.

use std::collections::{BTreeMap, HashMap, HashSet};

use rust_chat::Profile;
use rust_chat::e2e::{self, Identity};
use rust_chat::protocol::{
    Asset, Conversation, Event, Extra, Friend, RoomInfo, Sharer, Ttt, decode_image,
};

use crate::card::CardInfo;
use crate::sound::Sound;
use crate::varsel::{About, Note};

/// Så mange meldinger holdes i minnet per visning.
const KEEP: usize = 3000;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Chat,
    Action,
    System,
    Private { to: String, encrypted: bool },
}

pub struct Msg {
    pub from: Option<Profile>,
    pub text: String,
    pub ts: i64,
    pub kind: Kind,
    /// Bilde: bredde, høyde og RGB-piksler.
    pub image: Option<(usize, usize, Vec<u8>)>,
    /// Nevner meg.
    pub mention: bool,
    /// Id, svar, reaksjoner, vedlegg og lignende.
    pub extra: Extra,
    /// Når meldingen kom (sekunder), for skrivemaskineffekten. 0 for historikk.
    pub arrived: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Room,
    Dm(String),
    Friends,
}

/// Noe vinduet bør gjøre etter en hendelse.
#[derive(Default)]
pub struct Effect {
    /// Et varsel (nevning, DM, venneforespørsel).
    pub notify: bool,
    /// Teksten til et varsel fra operativsystemet. Appen avgjør om det skal vises.
    pub note: Option<Note>,
    /// Ny innloggingsnøkkel å huske (`Some(None)` = glem den).
    pub token: Option<Option<String>>,
    /// Linjer som skal sendes til serveren (krypterte meldinger som ventet på en nøkkel).
    pub send: Vec<String>,
    /// Lyder som hører til det som skjedde.
    pub sounds: Vec<Sound>,
    /// Billett til en opplasting: (merkelapp, billett).
    pub ticket: Option<(String, String)>,
    /// Lyd fra lydtavla som skal spilles (fil-id).
    pub board: Option<String>,
    /// Serveren avsluttet økten: grunnen, og om vi kan koble til igjen.
    pub kicked: Option<(String, bool)>,
    /// Enhetsnøkkel å huske for kontoen.
    pub device: Option<(String, String)>,
}

/// Treff fra et søk, eller festede meldinger.
pub struct Found {
    pub title: String,
    pub msgs: Vec<Msg>,
}

#[derive(Default)]
pub struct Chat {
    pub me: Option<Profile>,
    pub room: String,
    pub logged_in: Option<String>,
    pub rooms: Vec<RoomInfo>,
    pub users: Vec<Profile>,
    pub messages: Vec<Msg>,
    /// DM-samtaler etter navn med små bokstaver.
    pub dms: BTreeMap<String, Vec<Msg>>,
    pub conversations: Vec<Conversation>,
    pub friends: Vec<Friend>,
    pub incoming: Vec<String>,
    pub outgoing: Vec<String>,
    /// Profilkort etter navn med små bokstaver.
    pub cards: HashMap<String, CardInfo>,
    /// Navn vi har spurt serveren om kort for.
    pub asked: HashSet<String>,
    /// Hvem som skriver, og når vi sist hørte det (sekunder).
    pub typing: HashMap<String, f64>,
    pub view: View,
    /// Siste systemmelding, vises på innloggingssiden ved feil.
    pub last_system: Option<String>,
    pub identity: Option<Identity>,
    /// Offentlige nøkler for ende-til-ende-kryptering, etter navn med små bokstaver.
    pub keys: HashMap<String, (String, [u8; 32])>,
    /// Krypterte meldinger som venter på nøkkelen til mottakeren: (navn, tekst).
    pub pending: Vec<(String, String)>,
    /// Det jeg skrev i krypterte meldinger, så jeg kan lese mine egne.
    pub sealed_by_me: HashMap<String, String>,
    /// Tre på rad i rommet.
    pub game: Option<Ttt>,
    /// Hvem som er med i talekanalen i rommet.
    pub voice_members: Vec<Profile>,
    /// De som deler skjermen sin i rommet.
    pub sharers: Vec<Sharer>,
    pub assets: Vec<Asset>,
    /// Navn jeg har blokkert (små bokstaver).
    pub blocked: HashSet<String>,
    pub admin: bool,
    pub found: Option<Found>,
    /// Det kan finnes eldre meldinger i rommet enn de vi har hentet.
    pub more: bool,
    /// Vi har spurt etter eldre meldinger og venter på svar.
    pub loading_older: bool,
    /// Har vi fått vennelista siden innloggingen?
    pub friends_known: bool,
}

pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

impl Chat {
    pub fn my_name(&self) -> &str {
        self.me.as_ref().map_or("", |p| p.name.as_str())
    }

    /// Kortet til en bruker; et enkelt gjestekort hvis vi ikke har fått det ennå.
    pub fn card(&self, name: &str, color: &str) -> CardInfo {
        self.cards
            .get(&lower(name))
            .cloned()
            .unwrap_or_else(|| CardInfo::guest(name, color))
    }

    /// Navn vi trenger kort for, men ikke har spurt om. Sendes som én `/kort`-linje.
    pub fn missing_cards(&mut self) -> Option<String> {
        let mut want: Vec<String> = Vec::new();
        let names = self
            .users
            .iter()
            .map(|u| u.name.clone())
            .chain(
                self.messages
                    .iter()
                    .filter_map(|m| m.from.as_ref().map(|p| p.name.clone())),
            )
            .chain(self.friends.iter().map(|f| f.name.clone()))
            .chain(self.conversations.iter().map(|c| c.name.clone()))
            .chain(self.incoming.iter().cloned())
            .chain(self.outgoing.iter().cloned());
        for n in names {
            let l = lower(&n);
            if l == rust_chat::bot::BOT_NAME || self.asked.contains(&l) {
                continue;
            }
            self.asked.insert(l);
            want.push(n);
            if want.len() >= 40 {
                break;
            }
        }
        (!want.is_empty()).then(|| format!("/kort {}", want.join(" ")))
    }

    /// Forbindelsen falt: behold meldingene på skjermen til vi er inne igjen,
    /// men ikke vis noen som skriver, snakker eller deler.
    pub fn offline(&mut self) {
        self.typing.clear();
        self.voice_members.clear();
        self.sharers.clear();
        self.game = None;
    }

    /// Glemmer alt som hører til en tilkobling.
    pub fn reset(&mut self) {
        let identity = self.identity.take();
        let sealed_by_me = std::mem::take(&mut self.sealed_by_me);
        *self = Chat {
            identity,
            sealed_by_me,
            ..Default::default()
        };
    }

    /// En linje fra appen selv (svar på lokale kommandoer som `/hjelp`).
    pub fn system(&mut self, text: impl Into<String>) {
        let msg = Msg {
            from: None,
            text: text.into(),
            ts: chrono::Local::now().timestamp(),
            kind: Kind::System,
            image: None,
            mention: false,
            extra: Extra::default(),
            arrived: 0.0,
        };
        match &self.view {
            View::Dm(peer) => {
                let peer = peer.clone();
                self.dms.entry(peer).or_default().push(msg);
            }
            _ => self.push_room(msg),
        }
    }

    /// Krypterer `text` til `name`. Gir linjen som skal sendes, eller `None` hvis
    /// vi må hente nøkkelen først (da sendes den når nøkkelen kommer).
    pub fn seal(&mut self, name: &str, text: &str) -> Option<String> {
        let Some(id) = &self.identity else {
            return None;
        };
        match self.keys.get(&lower(name)) {
            Some((real, key)) => {
                let sealed = id.seal(key, text);
                self.sealed_by_me.insert(sealed.clone(), text.to_string());
                Some(format!("/msg {real} {sealed}"))
            }
            None => {
                self.pending.push((name.to_string(), text.to_string()));
                None
            }
        }
    }

    fn to_msg(&self, event: Event) -> Option<Msg> {
        let me = lower(self.my_name());
        let mentions = |text: &str| !me.is_empty() && lower(text).contains(&format!("@{me}"));
        Some(match event {
            Event::Chat {
                from,
                text,
                ts,
                extra,
            } => Msg {
                extra,
                mention: mentions(&text) && lower(&from.name) != me,
                from: Some(from),
                text,
                ts,
                kind: Kind::Chat,
                image: None,
                arrived: 0.0,
            },
            Event::Action { from, text, ts } => Msg {
                extra: Extra::default(),
                from: Some(from),
                text,
                ts,
                kind: Kind::Action,
                image: None,
                mention: false,
                arrived: 0.0,
            },
            Event::System { text, ts } => Msg {
                extra: Extra::default(),
                from: None,
                text,
                ts,
                kind: Kind::System,
                image: None,
                mention: false,
                arrived: 0.0,
            },
            Event::Private {
                from,
                to,
                text,
                ts,
                extra,
            } => {
                let encrypted = e2e::is_sealed(&text);
                let text = if encrypted {
                    let mine = lower(&from.name) == me;
                    match (&self.identity, mine) {
                        (Some(id), false) => id
                            .open(&text, None)
                            .unwrap_or_else(|| "🔒 kunne ikke dekryptere".into()),
                        _ => self
                            .sealed_by_me
                            .get(&text)
                            .cloned()
                            .unwrap_or_else(|| "🔒 kryptert melding".into()),
                    }
                } else {
                    text
                };
                Msg {
                    from: Some(from),
                    text,
                    ts,
                    kind: Kind::Private { to, encrypted },
                    extra,
                    image: None,
                    mention: false,
                    arrived: 0.0,
                }
            }
            Event::Image {
                from,
                w,
                h,
                data,
                ts,
            } => {
                let pixels: Vec<u8> = decode_image(w, h, &data).into_iter().flatten().collect();
                Msg {
                    from: Some(from),
                    text: String::new(),
                    ts,
                    kind: Kind::Chat,
                    image: Some((w as usize, h as usize, pixels)),
                    extra: Extra::default(),
                    mention: false,
                    arrived: 0.0,
                }
            }
            _ => return None,
        })
    }

    fn push_room(&mut self, mut msg: Msg) {
        // Serveren melder først «gjest-6 kom inn» og så «gjest-6 logget inn som
        // Kari». Én linje holder: «Kari kom inn».
        if msg.kind == Kind::System
            && let Some((guest, name)) = msg.text.split_once(" logget inn som ")
            && guest.starts_with("gjest-")
        {
            let arrived = format!("{guest} kom inn");
            let text = format!("{name} kom inn");
            let recent = self.messages.len().saturating_sub(10);
            if let Some(i) = self.messages[recent..]
                .iter()
                .position(|m| m.kind == Kind::System && m.text == arrived)
            {
                self.messages.remove(recent + i);
            }
            msg.text = text;
        }
        self.messages.push(msg);
        if self.messages.len() > KEEP {
            self.messages.drain(..self.messages.len() - KEEP);
        }
    }

    fn all_messages(&mut self) -> impl Iterator<Item = &mut Msg> {
        self.messages
            .iter_mut()
            .chain(self.dms.values_mut().flatten())
            .chain(self.found.iter_mut().flat_map(|f| f.msgs.iter_mut()))
    }

    pub fn asset(&self, kind: &str, name: &str) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.kind == kind && a.name.eq_ignore_ascii_case(name))
    }

    /// Kan jeg slette andres meldinger i rommet?
    pub fn moderates(&self) -> bool {
        self.admin
            || self.rooms.iter().any(|r| {
                r.name == self.room
                    && !r.owner.is_empty()
                    && r.owner.eq_ignore_ascii_case(self.my_name())
            })
    }

    /// Den eldste meldingen vi har med id, for å hente flere.
    pub fn oldest(&self) -> Option<u64> {
        self.messages.iter().map(|m| m.extra.id).find(|id| *id > 0)
    }

    /// Hvem en privatmelding er med, sett fra meg.
    fn peer(&self, from: &str, to: &str) -> String {
        if lower(from) == lower(self.my_name()) {
            to.to_string()
        } else {
            from.to_string()
        }
    }

    pub fn on_event(&mut self, event: Event, now: f64) -> Effect {
        let mut effect = Effect::default();
        match event {
            Event::Me { profile, room } => {
                if room != self.room {
                    self.messages.clear();
                    self.room = room;
                }
                self.me = Some(profile);
            }
            Event::Users { users } => self.users = users,
            Event::Rooms { rooms } => self.rooms = rooms,
            Event::History { events } => {
                self.more = events.len() >= 100;
                self.loading_older = false;
                self.messages = events.into_iter().filter_map(|e| self.to_msg(e)).collect();
            }
            Event::Older { events, more } => {
                self.more = more;
                self.loading_older = false;
                let older: Vec<Msg> = events.into_iter().filter_map(|e| self.to_msg(e)).collect();
                self.messages.splice(0..0, older);
            }
            Event::Found { title, events } => {
                let msgs = events.into_iter().filter_map(|e| self.to_msg(e)).collect();
                self.found = Some(Found { title, msgs });
            }
            Event::Update { event } => {
                if let Some(new) = self.to_msg(*event) {
                    for old in self.all_messages().filter(|m| m.extra.id == new.extra.id) {
                        old.text = new.text.clone();
                        old.extra = new.extra.clone();
                    }
                }
            }
            Event::Deleted { id } => {
                self.messages.retain(|m| m.extra.id != id);
                for list in self.dms.values_mut() {
                    list.retain(|m| m.extra.id != id);
                }
                if let Some(f) = &mut self.found {
                    f.msgs.retain(|m| m.extra.id != id);
                }
            }
            Event::Assets { list } => self.assets = list,
            Event::Blocked { names } => self.blocked = names.into_iter().collect(),
            Event::Ticket { ticket, tag } => effect.ticket = Some((tag, ticket)),
            Event::Board { file, .. } => effect.board = Some(file),
            Event::Kicked { reason, again } => effect.kicked = Some((reason, again)),
            Event::Typing { name } => {
                self.typing.insert(name, now);
            }
            Event::Private {
                ref from, ref to, ..
            } => {
                let peer = self.peer(&from.name, to);
                let incoming = lower(&from.name) != lower(self.my_name());
                if let Some(mut msg) = self.to_msg(event) {
                    msg.arrived = now;
                    if incoming && self.blocked.contains(&lower(&peer)) {
                        return effect;
                    }
                    let viewing = self.view == View::Dm(lower(&peer));
                    effect.notify = incoming && !viewing;
                    if incoming {
                        let sealed = matches!(
                            msg.kind,
                            Kind::Private {
                                encrypted: true,
                                ..
                            }
                        );
                        // Innholdet i en kryptert melding skal ikke ligge i varslingssenteret.
                        let body = if sealed {
                            "Kryptert melding".into()
                        } else {
                            crate::messages::plain(&msg.text, 200)
                        };
                        effect.note = Some(Note {
                            title: peer.clone(),
                            body,
                            about: About::Dm {
                                name: peer.clone(),
                                sealed,
                            },
                            personal: true,
                        });
                    }
                    effect.sounds.push(match (incoming, viewing) {
                        (false, _) => Sound::Sent,
                        (true, true) => Sound::Message,
                        (true, false) => Sound::Dm,
                    });
                    self.dms.entry(lower(&peer)).or_default().push(msg);
                }
            }
            Event::Dms { with, events } => {
                let msgs = events.into_iter().filter_map(|e| self.to_msg(e)).collect();
                self.dms.insert(lower(&with), msgs);
            }
            Event::Conversations { list } => self.conversations = list,
            Event::LoggedIn {
                name,
                token,
                device,
                admin,
            } => {
                effect.device = device.map(|d| (name.clone(), d));
                self.admin = admin;
                self.logged_in = Some(name);
                self.friends_known = false;
                if token.is_some() {
                    effect.token = Some(token);
                }
            }
            Event::LoggedOut => {
                self.logged_in = None;
                self.admin = false;
                self.blocked.clear();
                self.friends.clear();
                self.incoming.clear();
                self.outgoing.clear();
                self.conversations.clear();
                effect.token = Some(None);
            }
            Event::Card {
                name,
                color,
                card,
                registered,
                online,
            } => {
                self.asked.insert(lower(&name));
                self.cards.insert(
                    lower(&name),
                    CardInfo {
                        name,
                        color,
                        card,
                        registered,
                        online,
                    },
                );
            }
            Event::Friends {
                friends,
                incoming,
                outgoing,
            } => {
                effect.notify = incoming.iter().any(|n| !self.incoming.contains(n));
                if effect.notify {
                    let new = incoming.iter().find(|n| !self.incoming.contains(n));
                    // Den første lista etter innlogging er gamle forespørsler.
                    effect.note = new.filter(|_| self.friends_known).map(|n| Note {
                        title: n.clone(),
                        body: "vil være venn med deg".into(),
                        about: About::Friends,
                        personal: true,
                    });
                    effect.sounds.push(Sound::Request);
                } else if friends.iter().any(|f| {
                    let known = self.friends.iter().find(|old| old.name == f.name);
                    f.online && known.is_some_and(|old| !old.online)
                }) {
                    effect.sounds.push(Sound::FriendOnline);
                }
                // Vennenes status og avatar kan ha endret seg; hent kortene på nytt.
                for f in &friends {
                    if let Some(c) = self.cards.get_mut(&lower(&f.name)) {
                        c.online = f.online;
                        c.card.status = f.status.clone();
                        c.card.avatar = f.avatar.clone();
                    }
                }
                self.friends_known = true;
                self.friends = friends;
                self.incoming = incoming;
                self.outgoing = outgoing;
            }
            Event::System { ref text, .. } => {
                self.last_system = Some(text.clone());
                if let Some(mut msg) = self.to_msg(event) {
                    msg.arrived = now;
                    match &self.view {
                        View::Dm(peer) => {
                            let peer = peer.clone();
                            self.dms.entry(peer).or_default().push(msg);
                        }
                        _ => self.push_room(msg),
                    }
                }
            }
            other @ (Event::Chat { .. } | Event::Action { .. } | Event::Image { .. }) => {
                if let Event::Chat { from, .. } = &other {
                    self.typing.remove(&from.name);
                }
                if let Some(mut msg) = self.to_msg(other) {
                    if msg
                        .from
                        .as_ref()
                        .is_some_and(|f| self.blocked.contains(&lower(&f.name)))
                    {
                        return effect;
                    }
                    // Svar på en av mine meldinger teller som en nevning.
                    let me = lower(self.my_name());
                    if let (Some(q), Some(f)) = (&msg.extra.reply, &msg.from)
                        && lower(&q.name) == me
                        && lower(&f.name) != me
                    {
                        msg.mention = true;
                    }
                    msg.arrived = now;
                    effect.notify = msg.mention;
                    let mine = msg
                        .from
                        .as_ref()
                        .is_some_and(|f| lower(&f.name) == lower(self.my_name()));
                    if let (false, Some(from)) = (mine, &msg.from) {
                        let body = if msg.image.is_some() {
                            "sendte et bilde".into()
                        } else {
                            crate::messages::plain(&msg.text, 200)
                        };
                        effect.note = Some(Note {
                            title: format!("{} i #{}", from.name, self.room),
                            body,
                            about: About::Room {
                                room: self.room.clone(),
                                id: msg.extra.id,
                            },
                            personal: msg.mention,
                        });
                    }
                    effect.sounds.push(match (mine, msg.mention) {
                        (true, _) => Sound::Sent,
                        (_, true) => Sound::Mention,
                        _ => Sound::Message,
                    });
                    self.push_room(msg);
                }
            }
            Event::Game { game } => {
                let me = self.my_name();
                let is_me = |n: &str| n.eq_ignore_ascii_case(me);
                if let Some(g) = &game
                    && self.game.as_ref() != Some(g)
                    && (is_me(&g.x) || is_me(&g.o))
                {
                    if g.winner.as_deref().is_some_and(is_me) {
                        effect.sounds.push(Sound::Win);
                    } else {
                        effect.sounds.push(Sound::Move);
                    }
                }
                self.game = game;
            }
            Event::Voice { members } => {
                let me = self.my_name();
                let has =
                    |list: &[Profile], n: &str| list.iter().any(|m| m.name.eq_ignore_ascii_case(n));
                // Lyd når noen kommer eller går, men bare for dem som er med.
                if has(&members, me) || has(&self.voice_members, me) {
                    if members.iter().any(|m| !has(&self.voice_members, &m.name)) {
                        effect.sounds.push(Sound::VoiceJoin);
                    } else if self.voice_members.iter().any(|m| !has(&members, &m.name)) {
                        effect.sounds.push(Sound::VoiceLeave);
                    }
                }
                self.voice_members = members;
            }
            Event::Screens { sharers } => {
                let has = |list: &[Sharer], n: &str| list.iter().any(|s| s.name == n);
                if sharers.iter().any(|s| !has(&self.sharers, &s.name)) {
                    effect.sounds.push(Sound::ScreenStart);
                } else if self.sharers.iter().any(|s| !has(&sharers, &s.name)) {
                    effect.sounds.push(Sound::ScreenStop);
                }
                self.sharers = sharers;
            }
            // Lyd og skjermbiter håndteres i nettverkstråden og kommer aldri hit.
            Event::Audio { .. } | Event::Screen { .. } => {}
            Event::Key { name, key } => {
                if let Some(k) = e2e::parse_key(&key) {
                    self.keys.insert(lower(&name), (name.clone(), k));
                    // Send meldinger som ventet på denne nøkkelen.
                    let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
                        .into_iter()
                        .partition(|(n, _)| n.eq_ignore_ascii_case(&name));
                    self.pending = waiting;
                    for (n, text) in ready {
                        if let Some(line) = self.seal(&n, &text) {
                            effect.send.push(line);
                        }
                    }
                }
            }
            Event::Canvas { .. } | Event::Pixel { .. } => {}
        }
        effect
    }

    /// Hvem som skriver akkurat nå (siste 4 sekunder), uten meg selv.
    pub fn typing_now(&self, now: f64) -> Vec<String> {
        let me = self.my_name();
        let mut v: Vec<String> = self
            .typing
            .iter()
            .filter(|(n, t)| now - **t < 4.0 && n.as_str() != me)
            .map(|(n, _)| n.clone())
            .collect();
        v.sort();
        v
    }

    pub fn view_is_dm(&self) -> bool {
        matches!(self.view, View::Dm(_))
    }

    pub fn is_friend(&self, name: &str) -> bool {
        self.friends
            .iter()
            .any(|f| f.name.eq_ignore_ascii_case(name))
    }

    /// DM-samtalene i sidepanelet: lagrede samtaler og de vi bare har i minnet.
    pub fn dm_list(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = self
            .conversations
            .iter()
            .map(|c| (c.name.clone(), c.unread))
            .collect();
        for (key, msgs) in &self.dms {
            if out.iter().any(|(n, _)| lower(n) == *key) {
                continue;
            }
            let name = msgs
                .iter()
                .find_map(|m| {
                    let from = m.from.as_ref()?;
                    let Kind::Private { to, .. } = &m.kind else {
                        return None;
                    };
                    Some(self.peer(&from.name, to))
                })
                .unwrap_or_else(|| key.clone());
            out.push((name, 0));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_chat::protocol::Card;

    fn p(name: &str) -> Profile {
        Profile {
            name: name.into(),
            color: "blå".into(),
        }
    }

    #[test]
    fn builds_state_from_events() {
        let mut c = Chat::default();
        c.on_event(
            Event::Me {
                profile: p("even"),
                room: "lobby".into(),
            },
            0.0,
        );
        c.on_event(
            Event::Users {
                users: vec![p("even"), p("kari")],
            },
            0.0,
        );
        let e = c.on_event(
            Event::Chat {
                from: p("kari"),
                text: "hei @Even".into(),
                ts: 1,
                extra: Default::default(),
            },
            0.0,
        );
        assert!(e.notify && c.messages[0].mention);
        let note = e.note.unwrap();
        assert!(note.personal && note.title == "kari i #lobby" && note.body == "hei @Even");
        assert_eq!(c.missing_cards().as_deref(), Some("/kort even kari"));
        assert_eq!(c.missing_cards(), None);

        c.on_event(
            Event::Private {
                from: p("kari"),
                to: "even".into(),
                text: "psst".into(),
                ts: 2,
                extra: Default::default(),
            },
            0.0,
        );
        assert_eq!(c.dm_list(), [("kari".to_string(), 0)]);

        c.on_event(
            Event::Card {
                name: "Kari".into(),
                color: "rosa".into(),
                card: Card {
                    banner: "hav".into(),
                    ..Default::default()
                },
                registered: true,
                online: true,
            },
            0.0,
        );
        assert_eq!(c.card("kari", "").card.banner, "hav");

        c.on_event(
            Event::Typing {
                name: "kari".into(),
            },
            10.0,
        );
        assert_eq!(c.typing_now(12.0), ["kari"]);
        assert!(c.typing_now(15.0).is_empty());

        // Nytt rom tømmer meldingene.
        c.on_event(
            Event::Me {
                profile: p("even"),
                room: "spill".into(),
            },
            0.0,
        );
        assert!(c.messages.is_empty());
    }

    #[test]
    fn encrypted_message_waits_for_key() {
        let kari = Identity::new();
        let mut c = Chat {
            identity: Some(Identity::new()),
            ..Default::default()
        };
        // Ingen nøkkel ennå: meldingen venter.
        assert!(c.seal("kari", "hemmelig").is_none());
        let effect = c.on_event(
            Event::Key {
                name: "Kari".into(),
                key: kari.public_b64(),
            },
            0.0,
        );
        assert_eq!(effect.send.len(), 1);
        let line = &effect.send[0];
        assert!(line.starts_with("/msg Kari "));
        assert!(c.pending.is_empty());
        // Kari kan lese den, og jeg ser min egen tekst i samtalen.
        let sealed = line.trim_start_matches("/msg Kari ");
        assert_eq!(kari.open(sealed, None).as_deref(), Some("hemmelig"));
        assert_eq!(
            c.sealed_by_me.get(sealed).map(String::as_str),
            Some("hemmelig")
        );
    }

    #[test]
    fn game_events_are_kept() {
        let mut c = Chat::default();
        c.on_event(
            Event::Game {
                game: Some(Ttt::new("Even", "Kari")),
            },
            0.0,
        );
        assert!(c.game.is_some());
        c.on_event(Event::Game { game: None }, 0.0);
        assert!(c.game.is_none());
    }

    #[test]
    fn events_have_the_right_sounds() {
        let who = |n: &str| Profile {
            name: n.into(),
            color: "blå".into(),
        };
        let mut chat = Chat {
            me: Some(who("Even")),
            ..Default::default()
        };
        let say = |from: &str, text: &str| Event::Chat {
            from: who(from),
            text: text.into(),
            ts: 0,
            extra: Default::default(),
        };
        assert_eq!(
            chat.on_event(say("Kari", "hei"), 1.0).sounds,
            [Sound::Message]
        );
        assert_eq!(
            chat.on_event(say("Kari", "@even?"), 1.0).sounds,
            [Sound::Mention]
        );
        assert_eq!(chat.on_event(say("Even", "ja"), 1.0).sounds, [Sound::Sent]);
        let dm = Event::Private {
            from: who("Kari"),
            to: "Even".into(),
            text: "psst".into(),
            ts: 0,
            extra: Default::default(),
        };
        assert_eq!(chat.on_event(dm, 1.0).sounds, [Sound::Dm]);

        // Tale høres bare når jeg er med.
        let voice = |names: &[&str]| Event::Voice {
            members: names.iter().map(|n| who(n)).collect(),
        };
        assert!(chat.on_event(voice(&["Kari"]), 1.0).sounds.is_empty());
        assert_eq!(
            chat.on_event(voice(&["Kari", "Even"]), 1.0).sounds,
            [Sound::VoiceJoin]
        );
        assert_eq!(
            chat.on_event(voice(&["Even"]), 1.0).sounds,
            [Sound::VoiceLeave]
        );

        // At antall seere endrer seg, er ikke en ny deling.
        let share = |viewers| Event::Screens {
            sharers: vec![Sharer {
                name: "Kari".into(),
                color: "rosa".into(),
                viewers,
            }],
        };
        assert_eq!(chat.on_event(share(0), 1.0).sounds, [Sound::ScreenStart]);
        assert!(chat.on_event(share(1), 1.0).sounds.is_empty());
        let none = Event::Screens { sharers: vec![] };
        assert_eq!(chat.on_event(none, 1.0).sounds, [Sound::ScreenStop]);
    }

    #[test]
    fn guest_login_becomes_one_line() {
        let mut chat = Chat::default();
        for text in [
            "gjest-6 kom inn",
            "Ola gikk til #spill",
            "gjest-6 logget inn som Kari",
        ] {
            let text = text.into();
            chat.on_event(Event::System { text, ts: 0 }, 1.0);
        }
        let lines: Vec<&str> = chat.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(lines, ["Ola gikk til #spill", "Kari kom inn"]);
    }
}
