//! Chattens tilstand: brukere, rom, historikk, spill og tegnebrett.
//!
//! All tilstand ligger bak én `Mutex`, og alle hendelser går gjennom én
//! `broadcast`-kanal. Hver hendelse har et mål (alle, et rom eller én bruker),
//! og hver [`Client`] plukker ut de som gjelder den.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::broadcast;

use crate::bot::Bot;
use crate::games;
use crate::history::Store;
use crate::protocol::{
    CANVAS_H, CANVAS_W, Event, MAX_IMAGE_H, MAX_IMAGE_W, Profile, RoomInfo, Ttt, now,
};
use crate::{COLORS, color_index, color_names, color_rgb, validate_name, validate_room};

const CHANNEL_CAPACITY: usize = 1024;
/// Avsender-id for hendelser fra serveren selv. Klient-id-er starter på 1.
pub(crate) const SERVER_ID: u64 = 0;
const HISTORY_LEN: usize = 100;
pub const MAX_TEXT_LEN: usize = 1000;
pub const LOBBY: &str = "lobby";

const HELP: [&str; 9] = [
    "Kommandoer:",
    "  Chat    /msg <navn> <tekst> · /me <handling> · @claude <spørsmål>",
    "  Rom     /join <rom> · /rom · /liste",
    "  Profil  /nick <navn> · /farge <farge>",
    "  Moro    /roll [2d6] · /flip · /8ball <spørsmål> · /ttt <navn>",
    "          /ttt <1-9> · /ttt slutt · /tøm",
    "  Annet   /hjelp",
    "Terminalklienten har mer: /emsg, /tegn, /bilde, /tema og en meny når du skriver /.",
    "",
];

#[derive(Clone, Debug)]
enum Target {
    Everyone,
    Room(String),
    User(u64),
}

#[derive(Clone, Debug)]
struct Envelope {
    from_id: u64,
    target: Target,
    event: Event,
}

struct User {
    profile: Profile,
    room: String,
    /// Offentlig nøkkel for ende-til-ende-kryptering, i base64.
    key: Option<String>,
}

struct Room {
    history: VecDeque<Event>,
    game: Option<Ttt>,
    canvas: Vec<u8>,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            history: VecDeque::new(),
            game: None,
            canvas: vec![0; CANVAS_W * CANVAS_H],
        }
    }
}

#[derive(Default)]
struct State {
    users: BTreeMap<u64, User>,
    rooms: BTreeMap<String, Room>,
    /// Er Claude-boten på? Da vises den i alle rom.
    bot: bool,
}

impl State {
    fn users_in(&self, room: &str) -> Vec<Profile> {
        let mut users: Vec<Profile> = self
            .users
            .values()
            .filter(|u| u.room == room)
            .map(|u| u.profile.clone())
            .collect();
        if self.bot {
            users.push(crate::bot::profile());
        }
        users
    }

    /// Lobbyen først, deretter rom der noen er.
    fn rooms_info(&self) -> Vec<RoomInfo> {
        let count = |room: &str| self.users.values().filter(|u| u.room == room).count();
        let mut out = vec![RoomInfo {
            name: LOBBY.into(),
            users: count(LOBBY),
        }];
        for name in self.rooms.keys().filter(|n| *n != LOBBY) {
            let users = count(name);
            if users > 0 {
                out.push(RoomInfo {
                    name: name.clone(),
                    users,
                });
            }
        }
        out
    }

    fn find_user(&self, name: &str) -> Option<u64> {
        let name = name.to_lowercase();
        self.users
            .iter()
            .find(|(_, u)| u.profile.name.to_lowercase() == name)
            .map(|(id, _)| *id)
    }

    fn canvas_string(&self, room: &str) -> String {
        match self.rooms.get(room) {
            Some(r) => r.canvas.iter().map(|c| char::from(b'0' + c)).collect(),
            None => "0".repeat(CANVAS_W * CANVAS_H),
        }
    }
}

/// Midtpunktet i chatten. Billig å klone: alle kloner deler samme tilstand.
#[derive(Clone)]
pub struct Hub {
    tx: broadcast::Sender<Envelope>,
    next_id: Arc<AtomicU64>,
    state: Arc<Mutex<State>>,
    store: Option<Arc<Store>>,
    bot: Option<Arc<Bot>>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    /// En hub uten lagring på disk.
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        let mut state = State::default();
        state.rooms.insert(LOBBY.into(), Room::default());
        Self {
            tx,
            next_id: Arc::new(AtomicU64::new(1)),
            state: Arc::new(Mutex::new(state)),
            store: None,
            bot: None,
        }
    }

    /// En hub som lagrer historikken i `path` og leser den inn igjen ved start.
    pub fn with_history(path: &Path) -> anyhow::Result<Self> {
        let (store, rooms) = Store::open(path, HISTORY_LEN)?;
        let mut hub = Self::new();
        {
            let mut st = hub.lock();
            for (name, events) in rooms {
                st.rooms.entry(name).or_default().history = events;
            }
        }
        hub.store = Some(Arc::new(store));
        Ok(hub)
    }

    /// Slår på Claude-boten.
    pub fn enable_bot(&mut self, bot: Bot) {
        self.lock().bot = true;
        self.bot = Some(Arc::new(bot));
    }

    /// Lar boten svare i `room`. Den viser «skriver …» mens den tenker.
    fn ask_bot(&self, room: String) -> Option<Event> {
        let bot = self.bot.clone()?;
        if !bot.try_start() {
            return Some(system("Claude svarer noen andre. Prøv igjen om litt."));
        }
        let events: Vec<Event> = {
            let st = self.lock();
            let history = st.rooms.get(&room).map(|r| &r.history);
            history
                .map(|h| {
                    h.iter()
                        .skip(h.len().saturating_sub(crate::bot::CONTEXT_EVENTS))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        };
        let hub = self.clone();
        tokio::spawn(async move {
            let typing = {
                let hub = hub.clone();
                let room = room.clone();
                tokio::spawn(async move {
                    loop {
                        hub.to_room(
                            SERVER_ID,
                            &room,
                            Event::Typing {
                                name: crate::bot::BOT_NAME.into(),
                            },
                        );
                        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    }
                })
            };
            let answer = bot.ask(&room, &events).await;
            typing.abort();
            bot.finish();
            match answer {
                Ok(text) => {
                    let event = Event::Chat {
                        from: crate::bot::profile(),
                        text,
                        ts: now(),
                    };
                    hub.record(&room, &event);
                    hub.to_room(SERVER_ID, &room, event);
                }
                Err(e) => {
                    eprintln!("[!] claude: {e:#}");
                    hub.to_room(
                        SERVER_ID,
                        &room,
                        system("Claude fikk ikke svart akkurat nå."),
                    );
                }
            }
        });
        None
    }

    /// Låser tilstanden. En tråd som krasjet med låsen skal ikke ta ned hele chatten.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn user_count(&self) -> usize {
        self.lock().users.len()
    }

    fn send(&self, from_id: u64, target: Target, event: Event) {
        // Feiler bare hvis ingen lytter, og det er greit.
        let _ = self.tx.send(Envelope {
            from_id,
            target,
            event,
        });
    }

    fn to_room(&self, from_id: u64, room: &str, event: Event) {
        self.send(from_id, Target::Room(room.into()), event);
    }

    /// Lagrer en hendelse i rommets historikk (og på disk).
    fn record(&self, room: &str, event: &Event) {
        {
            let mut st = self.lock();
            let history = &mut st.rooms.entry(room.into()).or_default().history;
            history.push_back(event.clone());
            while history.len() > HISTORY_LEN {
                history.pop_front();
            }
        }
        if let Some(store) = &self.store {
            store.append(room, event);
        }
    }

    /// Sender brukerlista til rommet og romlista til alle.
    fn announce_room(&self, room: &str) {
        let (users, rooms) = {
            let st = self.lock();
            (st.users_in(room), st.rooms_info())
        };
        self.to_room(SERVER_ID, room, Event::Users { users });
        self.send(SERVER_ID, Target::Everyone, Event::Rooms { rooms });
    }

    /// Registrerer en ny klient i lobbyen med et gjestenavn og en farge.
    pub fn join(&self) -> Client {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let profile = Profile {
            name: format!("gjest-{id}"),
            color: COLORS[id as usize % COLORS.len()].0.to_string(),
        };
        let rx = self.tx.subscribe();
        self.lock().users.insert(
            id,
            User {
                profile: profile.clone(),
                room: LOBBY.into(),
                key: None,
            },
        );
        self.to_room(id, LOBBY, system(format!("{} kom inn", profile.name)));
        self.announce_room(LOBBY);
        Client {
            id,
            hub: self.clone(),
            rx,
            room: LOBBY.into(),
        }
    }
}

fn system(text: impl Into<String>) -> Event {
    Event::System {
        text: text.into(),
        ts: now(),
    }
}

fn reply(text: impl Into<String>) -> Vec<Event> {
    vec![system(text)]
}

/// Én tilkoblet klient, uavhengig av hvordan den er koblet til.
/// Når den droppes, fjernes den fra chatten.
pub struct Client {
    id: u64,
    hub: Hub,
    rx: broadcast::Receiver<Envelope>,
    /// Kopi av rommet klienten er i. Bare klienten selv bytter rom, så den er
    /// alltid riktig, og [`Client::recv`] slipper å låse tilstanden for hver hendelse.
    room: String,
}

impl Client {
    pub fn profile(&self) -> Profile {
        self.hub.lock().users[&self.id].profile.clone()
    }

    pub fn room(&self) -> String {
        self.room.clone()
    }

    fn me_event(&self) -> Event {
        let st = self.hub.lock();
        let u = &st.users[&self.id];
        Event::Me {
            profile: u.profile.clone(),
            room: u.room.clone(),
        }
    }

    /// Alt en klient trenger for å tegne rommet den er i: profil, brukere,
    /// rom, historikk, spill og tegnebrett.
    pub fn room_snapshot(&self) -> Vec<Event> {
        let st = self.hub.lock();
        let u = &st.users[&self.id];
        let room = st.rooms.get(&u.room);
        vec![
            Event::Me {
                profile: u.profile.clone(),
                room: u.room.clone(),
            },
            Event::Users {
                users: st.users_in(&u.room),
            },
            Event::Rooms {
                rooms: st.rooms_info(),
            },
            Event::History {
                events: room
                    .map(|r| r.history.iter().cloned().collect())
                    .unwrap_or_default(),
            },
            Event::Game {
                game: room.and_then(|r| r.game.clone()),
            },
            Event::Canvas {
                cells: st.canvas_string(&u.room),
            },
        ]
    }

    /// Behandler en linje fra brukeren: en kommando (`/…`) eller en melding.
    /// Returnerer hendelser som bare denne brukeren skal ha (svar og feilmeldinger).
    pub fn input(&mut self, line: &str) -> Vec<Event> {
        let line = line.trim();
        if line.is_empty() {
            return Vec::new();
        }
        if let Some(cmd) = line.strip_prefix('/') {
            return self.command(cmd);
        }
        let event = Event::Chat {
            from: self.profile(),
            text: line.chars().take(MAX_TEXT_LEN).collect(),
            ts: now(),
        };
        let room = self.room();
        let mentions_bot = crate::bot::is_mentioned(line);
        self.hub.record(&room, &event);
        self.hub.to_room(self.id, &room, event);
        if mentions_bot && let Some(e) = self.hub.ask_bot(room) {
            return vec![e];
        }
        Vec::new()
    }

    fn command(&mut self, cmd: &str) -> Vec<Event> {
        let (name, arg) = match cmd.split_once(' ') {
            Some((name, arg)) => (name, arg.trim()),
            None => (cmd, ""),
        };
        match name {
            "nick" | "navn" => self.set_name(arg),
            "farge" | "color" => self.set_color(arg),
            "join" => self.join_room(arg),
            "rom" | "rooms" if !arg.is_empty() => self.join_room(arg),
            "rom" | "rooms" => {
                let rooms = self.hub.lock().rooms_info();
                let list: Vec<String> = rooms
                    .iter()
                    .map(|r| format!("#{} ({})", r.name, r.users))
                    .collect();
                reply(format!("Rom: {}. Bytt med /join <rom>.", list.join(", ")))
            }
            "liste" | "list" | "hvem" => {
                let users = self.hub.lock().users_in(&self.room());
                let names: Vec<_> = users.iter().map(|p| p.name.as_str()).collect();
                reply(format!("Her ({}): {}", names.len(), names.join(", ")))
            }
            "msg" | "pm" => self.private(arg),
            "me" if arg.is_empty() => reply("Skriv /me <handling>, f.eks. /me danser"),
            "me" => self.action(arg.chars().take(MAX_TEXT_LEN).collect()),
            "roll" | "terning" => match games::roll(if arg.is_empty() { "1d6" } else { arg }) {
                Ok(text) => self.action(format!("kaster {text}")),
                Err(e) => reply(e),
            },
            "flip" | "mynt" => self.action(format!("kaster mynt: **{}**", games::flip())),
            "8ball" if arg.is_empty() => reply("Still et spørsmål: /8ball Blir det sol i morgen?"),
            "8ball" => self.action(format!(
                "spør den magiske kula «{arg}» 🎱 **{}**",
                games::eight_ball()
            )),
            "ttt" => self.ttt(arg),
            "typing" => {
                let name = self.profile().name;
                self.hub
                    .to_room(self.id, &self.room(), Event::Typing { name });
                Vec::new()
            }
            "img" => self.image(arg),
            "key" => self.set_key(arg),
            "pubkey" => self.pubkey(arg),
            "pixel" => self.pixel(arg),
            "tøm" | "clear" => self.clear_canvas(),
            "canvas" => vec![Event::Canvas {
                cells: self.hub.lock().canvas_string(&self.room()),
            }],
            "hjelp" | "help" => HELP
                .iter()
                .filter(|l| !l.is_empty())
                .map(|l| system(*l))
                .collect(),
            "" => reply("Skriv /hjelp for å se kommandoene."),
            _ => reply(format!(
                "Ukjent kommando /{name}. Skriv /hjelp for å se kommandoene."
            )),
        }
    }

    fn set_name(&mut self, new: &str) -> Vec<Event> {
        if let Err(e) = validate_name(new) {
            return reply(e);
        }
        let (old, room) = {
            let mut st = self.hub.lock();
            let lower = new.to_lowercase();
            let taken = st
                .users
                .iter()
                .any(|(id, u)| *id != self.id && u.profile.name.to_lowercase() == lower);
            if taken || lower == crate::bot::BOT_NAME {
                return reply(format!("Navnet {new} er opptatt."));
            }
            let me = st.users.get_mut(&self.id).expect("brukeren finnes");
            let old = std::mem::replace(&mut me.profile.name, new.to_string());
            (old, me.room.clone())
        }; // låsen slippes her, før vi sender
        self.hub
            .to_room(self.id, &room, system(format!("{old} heter nå {new}")));
        self.hub.announce_room(&room);
        vec![system(format!("Du heter nå {new}")), self.me_event()]
    }

    fn set_color(&mut self, color: &str) -> Vec<Event> {
        if color_rgb(color).is_none() {
            return reply(format!("Velg en farge: {}", color_names()));
        }
        let room = {
            let mut st = self.hub.lock();
            let me = st.users.get_mut(&self.id).expect("brukeren finnes");
            me.profile.color = color.to_string();
            me.room.clone()
        };
        self.hub.announce_room(&room);
        vec![system(format!("Fargen din er nå {color}")), self.me_event()]
    }

    fn join_room(&mut self, arg: &str) -> Vec<Event> {
        let new = match validate_room(arg) {
            Ok(room) => room,
            Err(e) => return reply(e),
        };
        let (old, name) = {
            let mut st = self.hub.lock();
            st.rooms.entry(new.clone()).or_default();
            let me = st.users.get_mut(&self.id).expect("brukeren finnes");
            if me.room == new {
                return reply(format!("Du er allerede i #{new}."));
            }
            let old = std::mem::replace(&mut me.room, new.clone());
            (old, me.profile.name.clone())
        };
        self.room = new.clone();
        self.hub
            .to_room(self.id, &old, system(format!("{name} gikk til #{new}")));
        self.hub
            .to_room(self.id, &new, system(format!("{name} kom inn i #{new}")));
        self.hub.announce_room(&old);
        self.hub.announce_room(&new);
        let mut out = self.room_snapshot();
        out.push(system(format!("Du er nå i #{new}")));
        out
    }

    fn private(&mut self, arg: &str) -> Vec<Event> {
        let Some((to, text)) = arg.split_once(' ') else {
            return reply("Skriv /msg <navn> <melding>");
        };
        let target = {
            let st = self.hub.lock();
            st.find_user(to)
                .map(|id| (id, st.users[&id].profile.name.clone()))
        };
        let Some((target_id, to_name)) = target else {
            return reply(format!("Fant ingen som heter {to}."));
        };
        if target_id == self.id {
            return reply("Du kan ikke sende privat melding til deg selv.");
        }
        let event = Event::Private {
            from: self.profile(),
            to: to_name,
            text: text.trim().chars().take(MAX_TEXT_LEN).collect(),
            ts: now(),
        };
        self.hub
            .send(self.id, Target::User(target_id), event.clone());
        vec![event]
    }

    fn set_key(&mut self, key: &str) -> Vec<Event> {
        if crate::e2e::parse_key(key).is_none() {
            return reply("Ugyldig nøkkel.");
        }
        if let Some(me) = self.hub.lock().users.get_mut(&self.id) {
            me.key = Some(key.to_string());
        }
        Vec::new()
    }

    fn pubkey(&mut self, name: &str) -> Vec<Event> {
        let st = self.hub.lock();
        match st.find_user(name).map(|id| &st.users[&id]) {
            Some(User {
                profile,
                key: Some(key),
                ..
            }) => vec![Event::Key {
                name: profile.name.clone(),
                key: key.clone(),
            }],
            Some(u) => reply(format!(
                "{} har ikke kryptering (gammel klient eller nc).",
                u.profile.name
            )),
            None => reply(format!("Fant ingen som heter {name}.")),
        }
    }

    fn action(&mut self, text: String) -> Vec<Event> {
        let event = Event::Action {
            from: self.profile(),
            text,
            ts: now(),
        };
        let room = self.room();
        self.hub.record(&room, &event);
        self.hub.to_room(self.id, &room, event);
        Vec::new()
    }

    fn broadcast_game(&self, room: &str) {
        let game = self.hub.lock().rooms.get(room).and_then(|r| r.game.clone());
        self.hub.to_room(SERVER_ID, room, Event::Game { game });
    }

    fn ttt(&mut self, arg: &str) -> Vec<Event> {
        let me = self.profile().name;
        let room = self.room();
        if arg.is_empty() {
            return reply(
                "Tre på rad: /ttt <navn> utfordrer, /ttt <1-9> setter merke, /ttt slutt avslutter.",
            );
        }

        // Avslutt spillet.
        if arg == "slutt" || arg == "stopp" {
            let ended = {
                let mut st = self.hub.lock();
                let r = st.rooms.entry(room.clone()).or_default();
                match &r.game {
                    Some(g) if g.is_player(&me) => {
                        r.game = None;
                        true
                    }
                    _ => false,
                }
            };
            if !ended {
                return reply("Du er ikke med i noe spill her.");
            }
            self.broadcast_game(&room);
            return self.action("avsluttet tre på rad.".into());
        }

        // Sett merke i en rute.
        if let Ok(cell) = arg.parse::<usize>() {
            let result = {
                let mut st = self.hub.lock();
                match st.rooms.entry(room.clone()).or_default().game.as_mut() {
                    Some(g) => g.play(&me, cell).map(|()| g.clone()),
                    None => Err("Det er ikke noe spill her. Start med /ttt <navn>.".into()),
                }
            };
            return match result {
                Err(e) => reply(e),
                Ok(game) => {
                    self.broadcast_game(&room);
                    if !game.over {
                        Vec::new()
                    } else if let Some(winner) = game.winner {
                        self.action(format!("🏆 **{winner}** vant tre på rad!"))
                    } else {
                        self.action("🤝 Tre på rad endte uavgjort.".into())
                    }
                }
            };
        }

        // Utfordre noen.
        let opponent = {
            let mut st = self.hub.lock();
            let target = st.find_user(arg).filter(|id| *id != self.id);
            let Some(target) = target else {
                return reply(format!("Fant ingen andre som heter {arg}."));
            };
            if st.users[&target].room != room {
                return reply(format!("{arg} er ikke i dette rommet."));
            }
            let opponent = st.users[&target].profile.name.clone();
            let r = st.rooms.entry(room.clone()).or_default();
            if r.game.as_ref().is_some_and(|g| !g.over) {
                return reply("Det er allerede et spill i gang her. Avslutt med /ttt slutt.");
            }
            r.game = Some(Ttt::new(&me, &opponent));
            opponent
        };
        self.broadcast_game(&room);
        self.action(format!(
            "utfordrer **{opponent}** til tre på rad! {me} er ❌ og begynner. Spill med /ttt 1-9."
        ))
    }

    fn image(&mut self, arg: &str) -> Vec<Event> {
        let mut parts = arg.split_whitespace();
        let (Some(w), Some(h), Some(data)) = (parts.next(), parts.next(), parts.next()) else {
            return reply("Bruk /bilde <fil> i terminalklienten for å dele et bilde.");
        };
        let (Ok(w), Ok(h)) = (w.parse::<u16>(), h.parse::<u16>()) else {
            return reply("Ugyldig bildestørrelse.");
        };
        let valid = (1..=MAX_IMAGE_W).contains(&w)
            && (1..=MAX_IMAGE_H).contains(&h)
            && data.len() == w as usize * h as usize * 6
            && data.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid {
            return reply("Ugyldig bilde.");
        }
        let event = Event::Image {
            from: self.profile(),
            w,
            h,
            data: data.to_string(),
            ts: now(),
        };
        let room = self.room();
        self.hub.record(&room, &event);
        self.hub.to_room(self.id, &room, event);
        Vec::new()
    }

    fn pixel(&mut self, arg: &str) -> Vec<Event> {
        let nums: Vec<Option<u16>> = arg.split_whitespace().map(|n| n.parse().ok()).collect();
        let (x, y) = match nums.as_slice() {
            [Some(x), Some(y), ..] => (*x, *y),
            _ => return reply("Bruk /pixel <x> <y> [farge 0-8]"),
        };
        if x as usize >= CANVAS_W || y as usize >= CANVAS_H {
            return Vec::new();
        }
        let c = match nums.get(2) {
            Some(Some(c)) if *c <= COLORS.len() as u16 => *c as u8,
            Some(_) => return reply("Fargen må være 0–8."),
            None => color_index(&self.profile().color),
        };
        let room = self.room();
        self.hub
            .lock()
            .rooms
            .entry(room.clone())
            .or_default()
            .canvas[y as usize * CANVAS_W + x as usize] = c;
        self.hub.to_room(SERVER_ID, &room, Event::Pixel { x, y, c });
        Vec::new()
    }

    fn clear_canvas(&mut self) -> Vec<Event> {
        let room = self.room();
        let cells = {
            let mut st = self.hub.lock();
            st.rooms.entry(room.clone()).or_default().canvas.fill(0);
            st.canvas_string(&room)
        };
        self.hub.to_room(SERVER_ID, &room, Event::Canvas { cells });
        self.action("tømte tegnebrettet 🧽".into())
    }

    /// Venter på neste hendelse som gjelder denne klienten.
    /// Gir `(egen, hendelse)`, der `egen` betyr at klienten selv utløste den.
    /// `None` når chatten er stengt.
    ///
    /// Trygg å bruke i `tokio::select!`: blir den avbrutt, går ingenting tapt.
    pub async fn recv(&mut self) -> Option<(bool, Event)> {
        loop {
            match self.rx.recv().await {
                Ok(env) => {
                    if self.wants(&env.target) {
                        return Some((env.from_id == self.id, env.event));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    return Some((false, system(format!("mistet {n} hendelser"))));
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }

    /// Som [`Client::recv`], men venter ikke: `None` hvis ingenting ligger klart.
    /// Brukes til å samle opp flere hendelser og skrive dem i én operasjon.
    pub fn try_recv(&mut self) -> Option<(bool, Event)> {
        loop {
            match self.rx.try_recv() {
                Ok(env) => {
                    if self.wants(&env.target) {
                        return Some((env.from_id == self.id, env.event));
                    }
                }
                Err(broadcast::error::TryRecvError::Lagged(n)) => {
                    return Some((false, system(format!("mistet {n} hendelser"))));
                }
                Err(_) => return None,
            }
        }
    }

    fn wants(&self, target: &Target) -> bool {
        match target {
            Target::Everyone => true,
            Target::User(id) => *id == self.id,
            Target::Room(room) => *room == self.room,
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let removed = self.hub.lock().users.remove(&self.id);
        if let Some(u) = removed {
            self.hub.to_room(
                self.id,
                &u.room,
                system(format!("{} forlot chatten", u.profile.name)),
            );
            self.hub.announce_room(&u.room);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::System { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn nick_color_and_roster() {
        let hub = Hub::new();
        let mut a = hub.join();
        let mut b = hub.join();

        assert_eq!(texts(&a.input("/nick even")), ["Du heter nå even"]);
        assert_eq!(texts(&a.input("/farge blå")), ["Fargen din er nå blå"]);
        assert!(texts(&a.input("/farge regnbue"))[0].starts_with("Velg en farge"));
        assert_eq!(
            a.profile(),
            Profile {
                name: "even".into(),
                color: "blå".into()
            }
        );
        // Navn er unike, uten hensyn til store og små bokstaver.
        assert_eq!(texts(&b.input("/nick EVEN")), ["Navnet EVEN er opptatt."]);

        drop(a);
        assert_eq!(hub.user_count(), 1);
    }

    #[tokio::test]
    async fn rooms_and_history() {
        let hub = Hub::new();
        let mut a = hub.join();
        let mut b = hub.join();
        a.input("hei lobby");

        let snapshot = a.input("/join spill");
        assert!(snapshot.contains(&Event::Me {
            profile: a.profile(),
            room: "spill".into()
        }));
        a.input("hei spill");

        // b er fortsatt i lobbyen og ser lobby-historikken, ikke spill-rommet.
        let lobby = b.room_snapshot();
        let Some(Event::History { events }) =
            lobby.iter().find(|e| matches!(e, Event::History { .. }))
        else {
            panic!("mangler historikk")
        };
        assert_eq!(events.len(), 1);

        let joined = b.input("/join #Spill");
        let Some(Event::History { events }) =
            joined.iter().find(|e| matches!(e, Event::History { .. }))
        else {
            panic!("mangler historikk")
        };
        assert!(matches!(&events[0], Event::Chat { text, .. } if text == "hei spill"));
    }

    #[tokio::test]
    async fn private_messages_reach_only_the_target() {
        let hub = Hub::new();
        let mut a = hub.join();
        let mut b = hub.join();
        let _c = hub.join();
        a.input("/nick a");
        b.input("/nick b");

        let echo = a.input("/msg B hemmelig");
        assert!(matches!(&echo[0], Event::Private { to, .. } if to == "b"));

        // b får den privat, blant annet støy fra navnebytter osv.
        loop {
            let (_, event) = b.recv().await.unwrap();
            if let Event::Private { text, .. } = event {
                assert_eq!(text, "hemmelig");
                break;
            }
        }
    }
}
