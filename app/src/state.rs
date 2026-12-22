//! Det appen vet om chatten, bygd opp fra hendelsene serveren sender.
//! Ingen tegning her, så det er lett å teste.

use std::collections::{BTreeMap, HashMap, HashSet};

use rust_chat::Profile;
use rust_chat::e2e::{self, Identity};
use rust_chat::protocol::{
    Asset, Conversation, Event, Extra, Friend, RoomDetails, RoomInfo, Sharer, Ttt, decode_image,
};

use crate::card::CardInfo;
use crate::sound::Sound;
use crate::varsel::{About, Note};

/// Så mange meldinger holdes i minnet per visning.
const KEEP: usize = 3000;

/// Talekanalen du er med i.
pub struct Call {
    pub room: String,
    pub members: Vec<Profile>,
}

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

/// Noe nytt i et rom man ikke ser på.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct News {
    /// Alt etter denne id-en er nytt.
    pub since: u64,
    /// Hvor mange som nevner meg.
    pub mentions: u32,
}

/// Når meldingen kom, i mikrosekunder (som meldings-id-ene).
fn stamp(msg: &Msg) -> u64 {
    if msg.extra.id > 0 {
        msg.extra.id
    } else {
        msg.ts.max(0) as u64 * 1_000_000
    }
}

/// Hører meldingen til under «nye meldinger»-streken?
pub fn is_new(msg: &Msg, since: u64, me: &str) -> bool {
    msg.kind != Kind::System
        && msg
            .from
            .as_ref()
            .is_some_and(|f| lower(&f.name) != lower(me))
        && stamp(msg) > since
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
    /// Rommet vi har bedt om å få komme til, og når. Til serveren svarer, står
    /// vi fortsatt i det forrige, så det man sender ville havnet i feil rom.
    pub joining: Option<(String, std::time::Instant)>,
    pub logged_in: Option<String>,
    pub rooms: Vec<RoomInfo>,
    /// Rom festet øverst i lista (lagres her på maskinen).
    pub pinned_rooms: HashSet<String>,
    /// Siste svar på `/rominfo`, til romvinduet.
    pub room_details: Option<Box<RoomDetails>>,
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
    /// Kan serveren kvittere for meldinger? `None` til den har svart.
    pub receipts: Option<bool>,
    /// Det jeg skrev i krypterte meldinger, så jeg kan lese mine egne.
    pub sealed_by_me: HashMap<String, String>,
    /// Tre på rad i rommet.
    pub game: Option<Ttt>,
    /// Hvem som er med i talekanalen i rommet du ser på.
    pub voice_members: Vec<Profile>,
    /// Talekanalen du selv er med i, som kan være i et annet rom.
    pub call: Option<Call>,
    /// Serveren sier hvilket rom talelistene gjelder, så man kan bli i talen
    /// når man bytter rom. Eldre servere gjør ikke det.
    pub(crate) keeps_call: bool,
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
    /// Rom med noe ulest.
    pub news: HashMap<String, News>,
    /// Hvor «nye meldinger»-streken går, per sted (`#rom` eller `@navn`).
    pub new_from: HashMap<String, u64>,
    /// En strek har nettopp kommet der man er: rull til den.
    pub jump_new: bool,
    /// Vinduet er ikke i bruk, så det som kommer er ikke sett.
    pub away: bool,
    /// Dempede rom: bare nevninger sier fra.
    pub muted: HashSet<String>,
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
        // Kalles for hvert bilde, så hvert navn sjekkes bare én gang og uten
        // kopier: ellers blir det tusenvis av strenger i et rom med mye historikk.
        let mut want: Vec<String> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        let names = self
            .users
            .iter()
            .map(|u| &u.name)
            .chain(
                self.messages
                    .iter()
                    .filter_map(|m| m.from.as_ref().map(|p| &p.name)),
            )
            .chain(self.friends.iter().map(|f| &f.name))
            .chain(self.conversations.iter().map(|c| &c.name))
            .chain(&self.incoming)
            .chain(&self.outgoing);
        for n in names {
            if !seen.insert(n) {
                continue;
            }
            let l = lower(n);
            if l == rust_chat::bot::BOT_NAME || self.asked.contains(&l) {
                continue;
            }
            self.asked.insert(l);
            want.push(n.clone());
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
        self.call = None;
        self.sharers.clear();
        self.game = None;
    }

    /// Du blir med i talekanalen i rommet du står i (eller flytter dit).
    pub fn join_call(&mut self) {
        self.call = Some(Call {
            room: self.room.clone(),
            members: self.voice_members.clone(),
        });
    }

    /// Glemmer alt som hører til en tilkobling.
    pub fn reset(&mut self) {
        let identity = self.identity.take();
        let sealed_by_me = std::mem::take(&mut self.sealed_by_me);
        let muted = std::mem::take(&mut self.muted);
        let away = self.away;
        *self = Chat {
            identity,
            sealed_by_me,
            muted,
            away,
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
                self.push_dm(peer, msg);
            }
            _ => self.push_room(msg),
        }
    }

    /// Krypterer `text` til `name`. Gir linjen som skal sendes, eller `None` hvis
    /// vi må hente nøkkelen først.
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
            None => None,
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

    /// Stedet en visning viser, slik `new_from` navngir det.
    pub fn place(&self, view: &View) -> String {
        match view {
            View::Dm(peer) => format!("@{peer}"),
            _ => format!("#{}", self.room),
        }
    }

    fn room_place(&self) -> String {
        self.place(&View::Room)
    }

    /// Man ser på rommet: det har ikke noe ulest lenger.
    pub fn seen_room(&mut self) {
        self.news.remove(&self.room);
    }

    /// Noen andre skrev i rommet jeg er i.
    fn room_message(&mut self, msg: &Msg) {
        let since = stamp(msg).saturating_sub(1);
        if self.away || self.view != View::Room {
            self.new_from.entry(self.room_place()).or_insert(since);
        }
        if self.view != View::Room {
            let news = self.news.entry(self.room.clone());
            let news = news.or_insert(News { since, mentions: 0 });
            news.mentions += u32::from(msg.mention);
        }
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

    /// Legger en melding i en samtale. Samme tak som i rommene.
    fn push_dm(&mut self, peer: String, msg: Msg) {
        let list = self.dms.entry(peer).or_default();
        list.push(msg);
        if list.len() > KEEP {
            list.drain(..list.len() - KEEP);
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

    /// Kan jeg slette andres meldinger i rommet? Eieren og moderatorene kan.
    pub fn moderates(&self) -> bool {
        self.admin
            || self.rooms.iter().any(|r| {
                r.name == self.room
                    && (!r.owner.is_empty() && r.owner.eq_ignore_ascii_case(self.my_name())
                        || r.moderators
                            .iter()
                            .any(|m| m.eq_ignore_ascii_case(self.my_name())))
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
                if self.joining.as_ref().is_some_and(|(r, _)| *r == room) {
                    self.joining = None;
                }
                if room != self.room {
                    self.messages.clear();
                    self.room = room;
                    // En eldre server tar deg ut av talen når du bytter rom.
                    if !self.keeps_call {
                        self.call = None;
                    }
                }
                self.me = Some(profile);
            }
            Event::Users { users } => self.users = users,
            Event::Rooms { rooms } => self.rooms = rooms,
            Event::History { events } => {
                self.more = events.len() >= 100;
                self.loading_older = false;
                self.messages = events.into_iter().filter_map(|e| self.to_msg(e)).collect();
                if let Some(news) = self.news.remove(&self.room) {
                    self.new_from.insert(self.room_place(), news.since);
                    self.jump_new = true;
                }
            }
            Event::Activity { room, id, mention } => {
                // Rommet man er i, kommer med hele meldingen.
                if room == self.room {
                    return effect;
                }
                let news = self.news.entry(room.clone()).or_insert(News {
                    since: id.saturating_sub(1),
                    mentions: 0,
                });
                if mention {
                    news.mentions += 1;
                    effect.notify = true;
                    effect.sounds.push(Sound::Mention);
                    effect.note = Some(Note {
                        title: format!("#{room}"),
                        body: "Noen nevnte deg".into(),
                        about: About::Room { room, id },
                        personal: true,
                    });
                }
            }
            Event::Unread { rooms } => {
                for r in rooms {
                    if r.room == self.room {
                        self.new_from.insert(self.room_place(), r.since);
                        self.jump_new = true;
                    } else {
                        let news = News {
                            since: r.since,
                            mentions: r.mentions,
                        };
                        self.news.insert(r.room, news);
                    }
                }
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
            Event::RoomDetails(details) => self.room_details = Some(details),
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
                    if incoming || msg.extra.nonce == 0 {
                        msg.arrived = now;
                    }
                    if incoming && self.blocked.contains(&lower(&peer)) {
                        return effect;
                    }
                    let viewing = self.view == View::Dm(lower(&peer));
                    let place = format!("@{}", lower(&peer));
                    if !incoming {
                        self.new_from.remove(&place);
                    } else if !viewing || self.away {
                        let since = stamp(&msg).saturating_sub(1);
                        self.new_from.entry(place).or_insert(since);
                    }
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
                    self.push_dm(lower(&peer), msg);
                }
            }
            Event::Dms { with, events } => {
                let msgs: Vec<Msg> = events.into_iter().filter_map(|e| self.to_msg(e)).collect();
                // Serveren sender samtalelista med nye tall etterpå, så dette er de gamle.
                let unread = self
                    .conversations
                    .iter()
                    .find(|c| lower(&c.name) == lower(&with))
                    .map_or(0, |c| c.unread);
                let me = lower(self.my_name());
                let theirs = |m: &&Msg| m.from.as_ref().is_some_and(|f| lower(&f.name) != me);
                if unread > 0
                    && let Some(first) = msgs.iter().rev().filter(theirs).take(unread).last()
                {
                    let place = format!("@{}", lower(&with));
                    let since = stamp(first).saturating_sub(1);
                    let at = self.new_from.entry(place).or_insert(since);
                    *at = (*at).min(since);
                    self.jump_new |= self.view == View::Dm(lower(&with));
                }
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
                self.news.clear();
                self.new_from.clear();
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
                            self.push_dm(peer, msg);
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
                    effect.notify = msg.mention;
                    let mine = msg
                        .from
                        .as_ref()
                        .is_some_and(|f| lower(&f.name) == lower(self.my_name()));
                    if !mine || msg.extra.nonce == 0 {
                        msg.arrived = now;
                    }
                    let quiet = !msg.mention && self.muted.contains(&self.room);
                    if mine {
                        self.new_from.remove(&self.room_place());
                    } else {
                        self.room_message(&msg);
                    }
                    if let (false, false, Some(from)) = (mine, quiet, &msg.from) {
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
                    match (mine, msg.mention) {
                        (true, _) => effect.sounds.push(Sound::Sent),
                        (_, true) => effect.sounds.push(Sound::Mention),
                        _ if quiet => {}
                        _ => effect.sounds.push(Sound::Message),
                    }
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
            Event::Voice { room, members } => {
                self.keeps_call = !room.is_empty();
                let here = room.is_empty() || room == self.room;
                let me = lower(self.my_name());
                let has = |list: &[Profile], n: &str| list.iter().any(|m| lower(&m.name) == n);
                if let Some(call) = &mut self.call
                    && (if room.is_empty() {
                        here
                    } else {
                        room == call.room
                    })
                {
                    // Lyd når noen kommer eller går, men bare for dem som er med.
                    if has(&members, &me) || has(&call.members, &me) {
                        let old = &call.members;
                        if members.iter().any(|m| !has(old, &lower(&m.name))) {
                            effect.sounds.push(Sound::VoiceJoin);
                        } else if old.iter().any(|m| !has(&members, &lower(&m.name))) {
                            effect.sounds.push(Sound::VoiceLeave);
                        }
                    }
                    call.members = members.clone();
                }
                if here {
                    self.voice_members = members;
                }
            }
            Event::VoiceEnded { room } => {
                if self.call.as_ref().is_some_and(|c| c.room == room) {
                    self.call = None;
                    effect.sounds.push(Sound::VoiceLeave);
                }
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
                }
            }
            Event::Canvas { .. } | Event::Pixel { .. } => {}
            // Utboksen tar seg av kvitteringene.
            Event::Receipts | Event::Receipt { .. } => {}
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

    fn say(from: &str, text: &str, id: u64) -> Event {
        Event::Chat {
            from: p(from),
            text: text.into(),
            ts: (id / 1_000_000) as i64,
            extra: Extra {
                id,
                ..Default::default()
            },
        }
    }

    #[test]
    fn other_rooms_are_unread_until_visited() {
        let mut c = Chat {
            me: Some(p("Even")),
            room: "lobby".into(),
            ..Default::default()
        };
        let act = |room: &str, id, mention| Event::Activity {
            room: room.into(),
            id,
            mention,
        };
        assert!(c.on_event(act("spill", 10, false), 0.0).sounds.is_empty());
        let e = c.on_event(act("spill", 11, true), 0.0);
        assert!(e.notify && e.note.unwrap().personal);
        assert_eq!(e.sounds, [Sound::Mention]);
        assert_eq!(
            c.news["spill"],
            News {
                since: 9,
                mentions: 1
            }
        );
        // Går man dit, blir det en strek foran det nye.
        c.on_event(
            Event::Me {
                profile: p("Even"),
                room: "spill".into(),
            },
            0.0,
        );
        c.on_event(
            Event::History {
                events: vec![say("kari", "gammel", 8), say("kari", "ny", 10)],
            },
            0.0,
        );
        assert!(c.news.is_empty() && c.jump_new);
        let since = c.new_from["#spill"];
        let new: Vec<bool> = c
            .messages
            .iter()
            .map(|m| is_new(m, since, "even"))
            .collect();
        assert_eq!(new, [false, true]);
        // Skriver man selv, er streken borte.
        c.on_event(say("Even", "jeg ser det", 12), 1.0);
        assert!(c.new_from.is_empty());
    }

    #[test]
    fn what_arrives_while_away_is_marked() {
        let mut c = Chat {
            me: Some(p("Even")),
            room: "lobby".into(),
            ..Default::default()
        };
        c.on_event(say("kari", "sett", 5), 0.0);
        assert!(c.new_from.is_empty() && c.news.is_empty());
        c.view = View::Dm("kari".into());
        c.on_event(say("kari", "@even hei", 7), 0.0);
        assert_eq!(c.new_from["#lobby"], 6);
        assert_eq!(c.news["lobby"].mentions, 1);
        c.seen_room();
        assert!(c.news.is_empty());

        // Uleste DM-er får strek foran de så mange siste fra den andre.
        c.conversations = vec![Conversation {
            name: "Ola".into(),
            unread: 2,
            last: 0,
        }];
        let dm = |from: &str, id| Event::Private {
            from: p(from),
            to: "x".into(),
            text: "hei".into(),
            ts: 0,
            extra: Extra {
                id,
                ..Default::default()
            },
        };
        c.on_event(
            Event::Dms {
                with: "Ola".into(),
                events: vec![dm("Ola", 1), dm("Ola", 2), dm("Even", 3), dm("Ola", 4)],
            },
            0.0,
        );
        assert_eq!(c.new_from["@ola"], 1);
    }

    #[test]
    fn muted_rooms_only_speak_up_for_mentions() {
        let mut c = Chat {
            me: Some(p("Even")),
            room: "lobby".into(),
            muted: ["lobby".to_string()].into(),
            ..Default::default()
        };
        let e = c.on_event(say("kari", "prat", 1), 0.0);
        assert!(e.sounds.is_empty() && e.note.is_none() && !e.notify);
        let e = c.on_event(say("kari", "@even", 2), 0.0);
        assert_eq!(e.sounds, [Sound::Mention]);
        assert!(e.note.is_some());
        c.reset();
        assert!(c.muted.contains("lobby"));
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
        c.on_event(
            Event::Key {
                name: "Kari".into(),
                key: kari.public_b64(),
            },
            0.0,
        );
        let line = c.seal("kari", "hemmelig").unwrap();
        assert!(line.starts_with("/msg Kari "));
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
        let voice_in = |room: &str, names: &[&str]| Event::Voice {
            room: room.into(),
            members: names.iter().map(|n| who(n)).collect(),
        };
        let voice = |names: &[&str]| voice_in("lobby", names);
        chat.room = "lobby".into();
        chat.join_call();
        assert!(chat.on_event(voice(&["Kari"]), 1.0).sounds.is_empty());
        assert_eq!(
            chat.on_event(voice(&["Kari", "Even"]), 1.0).sounds,
            [Sound::VoiceJoin]
        );
        assert_eq!(
            chat.on_event(voice(&["Even"]), 1.0).sounds,
            [Sound::VoiceLeave]
        );

        // Bytter man rom, består praten, og listene holdes fra hverandre.
        chat.on_event(
            Event::Me {
                profile: who("Even"),
                room: "spill".into(),
            },
            1.0,
        );
        chat.on_event(voice_in("spill", &["Ola"]), 1.0);
        chat.on_event(voice(&["Even", "Kari"]), 1.0);
        let call = chat.call.as_ref().expect("fortsatt i talen");
        assert_eq!((call.room.as_str(), call.members.len()), ("lobby", 2));
        assert_eq!(chat.voice_members.len(), 1);
        chat.on_event(
            Event::VoiceEnded {
                room: "lobby".into(),
            },
            1.0,
        );
        assert!(chat.call.is_none());

        // En eldre server sier ikke hvilket rom det gjelder: rombytte avslutter.
        chat.join_call();
        chat.on_event(voice_in("", &["Even"]), 1.0);
        assert_eq!(chat.call.as_ref().map(|c| c.members.len()), Some(1));
        chat.on_event(
            Event::Me {
                profile: who("Even"),
                room: "lobby".into(),
            },
            1.0,
        );
        assert!(chat.call.is_none());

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

    #[test]
    fn conversations_do_not_grow_without_limit() {
        let mut c = Chat {
            view: View::Dm("kari".into()),
            ..Default::default()
        };
        for i in 0..KEEP + 5 {
            c.system(format!("{i}"));
        }
        assert_eq!(
            (c.dms["kari"].len(), c.dms["kari"][0].text.as_str()),
            (KEEP, "5")
        );
    }
}
