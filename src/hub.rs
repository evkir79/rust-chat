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

use crate::accounts::{Accounts, Befriend, StoredDm};
use crate::bot::Bot;
use crate::games;
use crate::history::Store;
use crate::protocol::{
    BANNERS, CANVAS_H, CANVAS_W, Card, EFFECTS, Event, Friend, MAX_BIO, MAX_IMAGE_H, MAX_IMAGE_W,
    MAX_STATUS, Profile, RoomInfo, Ttt, now, parse_accent,
};
use crate::{COLORS, color_index, color_names, color_rgb, validate_name, validate_room};

const CHANNEL_CAPACITY: usize = 1024;
/// Lyd går i en egen kanal: henger en klient etter, mister den bare lyd, aldri chat.
const VOICE_CAPACITY: usize = 256;
/// Så mange lydbiter (à 20 ms) en klient kan sende per sekund. 50 er sanntid.
const MAX_VOICE_FRAMES_PER_SEC: u32 = 75;
/// Avsender-id for hendelser fra serveren selv. Klient-id-er starter på 1.
pub(crate) const SERVER_ID: u64 = 0;
const HISTORY_LEN: usize = 100;
pub const MAX_TEXT_LEN: usize = 1000;
pub const LOBBY: &str = "lobby";

const HELP: [&str; 13] = [
    "Kommandoer:",
    "  Chat    /msg <navn> <tekst> · /me <handling> · @claude <spørsmål>",
    "  Rom     /join <rom> · /rom · /liste · /tale [av] (talechat i appen)",
    "  Konto   /registrer <navn> <passord> · /logginn · /loggut · /dm [navn]",
    "  Venner  /venn [navn] legger til eller godtar · /uvenn <navn> fjerner",
    "  Profil  /nick <navn> · /farge <farge> · /profil [navn] · /status <tekst>",
    "          /bio <tekst> · /avatar <emoji> · /banner <design> · /aksent <#hex>",
    "          /effekt <effekt>",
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
    /// Alle økter som er logget inn på kontoen (navn med små bokstaver).
    Account(String),
    /// De som er med i talekanalen i rommet.
    Voice(String),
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
    /// Kontoen økten er logget inn på (navn med små bokstaver).
    account: Option<String>,
    /// Med i talekanalen i rommet sitt.
    voice: bool,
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
    accounts: Accounts,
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

    /// Hvem som er med i talekanalen i rommet.
    fn voice_in(&self, room: &str) -> Vec<Profile> {
        self.users
            .values()
            .filter(|u| u.voice && u.room == room)
            .map(|u| u.profile.clone())
            .collect()
    }

    fn find_user(&self, name: &str) -> Option<u64> {
        let name = name.to_lowercase();
        self.users
            .iter()
            .find(|(_, u)| u.profile.name.to_lowercase() == name)
            .map(|(id, _)| *id)
    }

    /// Er noen pålogget kontoen (små bokstaver)?
    fn online(&self, account: &str) -> bool {
        self.users
            .values()
            .any(|u| u.account.as_deref() == Some(account))
    }

    fn friends_event(&self, account: &str) -> Event {
        let friends = self
            .accounts
            .friends(account)
            .iter()
            .filter_map(|f| self.accounts.get(f))
            .map(|a| Friend {
                name: a.name.clone(),
                color: a.color.clone(),
                online: self.online(&a.name.to_lowercase()),
                status: a.card.status.clone(),
                avatar: a.card.avatar.clone(),
            })
            .collect();
        Event::Friends {
            friends,
            incoming: self.accounts.incoming(account),
            outgoing: self.accounts.outgoing(account),
        }
    }

    /// Profilkortet til en pålogget bruker eller en konto.
    fn card_event(&self, name: &str) -> Option<Event> {
        let user = self.find_user(name).map(|id| &self.users[&id]);
        let account = match user {
            Some(u) => u.account.as_deref().and_then(|a| self.accounts.get(a)),
            None => self.accounts.get(name),
        };
        let (name, color) = match (user, account) {
            (Some(u), _) => (u.profile.name.clone(), u.profile.color.clone()),
            (None, Some(a)) => (a.name.clone(), a.color.clone()),
            (None, None) => return None,
        };
        Some(Event::Card {
            online: user.is_some(),
            registered: account.is_some(),
            card: account.map(|a| a.card.clone()).unwrap_or_default(),
            name,
            color,
        })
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
    voice_tx: broadcast::Sender<Envelope>,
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
        let (voice_tx, _) = broadcast::channel(VOICE_CAPACITY);
        let mut state = State::default();
        state.rooms.insert(LOBBY.into(), Room::default());
        Self {
            tx,
            voice_tx,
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

    /// Lagrer kontoer og DM-er på disk (uten dette finnes de bare i minnet).
    pub fn with_accounts(self, users: &Path, dms: &Path) -> anyhow::Result<Self> {
        let accounts = Accounts::open(users, dms)?;
        self.lock().accounts = accounts;
        Ok(self)
    }

    pub fn account_count(&self) -> usize {
        self.lock().accounts.len()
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

    /// Sender lista over hvem som er i talekanalen til rommet.
    fn announce_voice(&self, room: &str) {
        let members = self.lock().voice_in(room);
        self.to_room(SERVER_ID, room, Event::Voice { members });
    }

    /// Sender vennelista på nytt til alle øktene på kontoen.
    fn push_friends(&self, account: &str) {
        let event = self.lock().friends_event(account);
        self.send(SERVER_ID, Target::Account(account.into()), event);
    }

    /// Kontoen kom eller gikk (eller endret profil): vennene får oppdatert liste.
    fn presence_changed(&self, account: &str) {
        let friends = self.lock().accounts.friends(account);
        for f in friends {
            self.push_friends(&f);
        }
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
                account: None,
                voice: false,
            },
        );
        self.to_room(id, LOBBY, system(format!("{} kom inn", profile.name)));
        self.announce_room(LOBBY);
        Client {
            id,
            hub: self.clone(),
            rx,
            room: LOBBY.into(),
            account: None,
            token: None,
            failed_logins: 0,
            in_voice: false,
            voice_window: (std::time::Instant::now(), 0),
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
    /// Kopi av kontoen økten er logget inn på (små bokstaver), som `room`.
    account: Option<String>,
    /// Innloggingsnøkkelen økten brukte, så `/loggut` kan slette den.
    token: Option<String>,
    failed_logins: u32,
    /// Kopi av om klienten er med i talekanalen, som `room`.
    in_voice: bool,
    /// Start på inneværende sekund og hvor mange lydbiter som er sendt i det.
    voice_window: (std::time::Instant, u32),
}

/// Lytter på lyd fra talekanalen i ett rom. Lages med [`Client::voice_listener`]
/// når klienten blir med, og kastes når den går.
pub struct VoiceListener {
    rx: broadcast::Receiver<Envelope>,
    id: u64,
    room: String,
}

impl VoiceListener {
    /// Neste lydbit fra noen andre i talekanalen. Henger vi etter, hoppes
    /// gammel lyd over: det er bedre enn forsinkelse.
    pub async fn recv(&mut self) -> Option<Event> {
        loop {
            match self.rx.recv().await {
                Ok(env) => {
                    let ours = matches!(&env.target, Target::Voice(r) if *r == self.room);
                    if ours && env.from_id != self.id {
                        return Some(env.event);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// Så mange feil passord tåles per tilkobling.
const MAX_FAILED_LOGINS: u32 = 5;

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
            Event::Voice {
                members: st.voice_in(&u.room),
            },
        ]
    }

    pub fn in_voice(&self) -> bool {
        self.in_voice
    }

    /// En lytter for talekanalen i rommet klienten er i nå, hvis den er med i den.
    pub fn voice_listener(&self) -> Option<VoiceListener> {
        self.in_voice.then(|| VoiceListener {
            rx: self.hub.voice_tx.subscribe(),
            id: self.id,
            room: self.room.clone(),
        })
    }

    /// `/tale`: blir med i (eller forlater) talekanalen i rommet.
    fn voice(&mut self, arg: &str) -> Vec<Event> {
        let leave = matches!(arg, "av" | "slutt" | "forlat" | "off" | "leave");
        if leave {
            if !self.in_voice {
                return reply("Du er ikke i talekanalen.");
            }
            self.set_voice(false);
            return reply(format!("Du forlot talekanalen i #{}.", self.room));
        }
        if self.in_voice {
            return reply(format!("Du er allerede i talekanalen i #{}.", self.room));
        }
        self.set_voice(true);
        reply(format!(
            "Du er med i talekanalen i #{}. Bruk gjerne hodetelefoner, så unngår du ekko.",
            self.room
        ))
    }

    fn set_voice(&mut self, on: bool) {
        if let Some(u) = self.hub.lock().users.get_mut(&self.id) {
            u.voice = on;
        }
        self.in_voice = on;
        self.hub.announce_voice(&self.room);
    }

    /// Videresender en lydbit (`/v <base64>`) til de andre i talekanalen.
    /// Ugyldige eller for mange biter forkastes stille: lyd skal aldri gi feilmeldinger.
    pub fn voice_frame(&mut self, data: &str) {
        let data = data.trim();
        if !self.in_voice || data.is_empty() || data.len() > crate::voice::MAX_FRAME_B64 {
            return;
        }
        let (start, count) = &mut self.voice_window;
        if start.elapsed() >= std::time::Duration::from_secs(1) {
            *start = std::time::Instant::now();
            *count = 0;
        }
        *count += 1;
        if *count > MAX_VOICE_FRAMES_PER_SEC {
            return;
        }
        let from = self.profile().name;
        let _ = self.hub.voice_tx.send(Envelope {
            from_id: self.id,
            target: Target::Voice(self.room.clone()),
            event: Event::Audio {
                from,
                data: data.to_string(),
            },
        });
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
            "tale" | "voice" => self.voice(arg),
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
            "registrer" | "register" => self.register(arg),
            "logginn" | "login" => self.login_password(arg),
            "token" => self.login_token(arg),
            "loggut" | "logout" => self.logout(),
            "dm" if arg.is_empty() => self.conversations(),
            "dm" => self.open_dm(arg),
            "venn" | "venner" | "friend" | "friends" if arg.is_empty() => self.friends(),
            "venn" | "friend" => self.befriend(arg),
            "uvenn" | "unfriend" => self.unfriend(arg),
            "profil" | "profile" => self.show_card(arg),
            "kort" => {
                let st = self.hub.lock();
                arg.split_whitespace()
                    .take(50)
                    .filter_map(|n| st.card_event(n))
                    .collect()
            }
            "bio" => self.edit_card(arg, MAX_BIO, "Bio", |c, v| c.bio = v),
            "status" => self.edit_card(arg, MAX_STATUS, "Status", |c, v| c.status = v),
            "avatar" => {
                if arg.chars().count() > 4 {
                    return reply("Avataren må være én emoji eller opptil to bokstaver.");
                }
                self.edit_card(arg, 4, "Avatar", |c, v| c.avatar = v)
            }
            "banner" => {
                if !arg.is_empty() && !BANNERS.contains(&arg) {
                    return reply(format!("Velg et banner: {}", BANNERS.join(", ")));
                }
                self.edit_card(arg, 20, "Banner", |c, v| c.banner = v)
            }
            "effekt" | "effect" => {
                if !arg.is_empty() && !EFFECTS.contains(&arg) {
                    return reply(format!("Velg en effekt: {}", EFFECTS.join(", ")));
                }
                self.edit_card(arg, 20, "Effekt", |c, v| c.effect = v)
            }
            "aksent" | "accent" => {
                let accent = if arg.is_empty() {
                    Some(String::new())
                } else {
                    parse_accent(arg)
                };
                match accent {
                    Some(a) => self.edit_card(&a, 7, "Aksentfarge", |c, v| c.accent = v),
                    None => reply("Skriv en farge som #ff8800 eller et fargenavn."),
                }
            }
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
        if let Some(acc) = &self.account {
            return reply(format!(
                "Du er logget inn som {acc}. Logg ut med /loggut for å bytte navn."
            ));
        }
        if self.hub.lock().accounts.exists(new) {
            return reply(format!(
                "{new} er en registrert bruker. Er det deg? Logg inn med /logginn {new} <passord>"
            ));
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
            let room = me.room.clone();
            if let Some(acc) = &self.account {
                st.accounts.set_color(acc, color);
            }
            room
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
            // Talekanalen hører til rommet: bytter man rom, går man ut av den.
            me.voice = false;
            (old, me.profile.name.clone())
        };
        self.room = new.clone();
        if std::mem::take(&mut self.in_voice) {
            self.hub.announce_voice(&old);
        }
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
        let text: String = text.trim().chars().take(MAX_TEXT_LEN).collect();
        let me = self.profile();
        // Mottakeren kan være pålogget, eller en konto som ikke er pålogget nå.
        let (online, account) = {
            let st = self.hub.lock();
            let online = st.find_user(to).map(|id| {
                let u = &st.users[&id];
                (id, u.profile.name.clone(), u.account.clone())
            });
            let account = st.accounts.get(to).map(|a| a.name.clone());
            (online, account)
        };
        let to_name = match (&online, &account) {
            (Some((_, name, _)), _) => name.clone(),
            (None, Some(name)) => name.clone(),
            (None, None) => return reply(format!("Fant ingen som heter {to}.")),
        };
        if online.as_ref().is_some_and(|(id, ..)| *id == self.id)
            || to_name.eq_ignore_ascii_case(&me.name)
        {
            return reply("Du kan ikke sende privat melding til deg selv.");
        }
        let ts = now();
        let event = Event::Private {
            from: me.clone(),
            to: to_name.clone(),
            text: text.clone(),
            ts,
        };
        let mut out = vec![event.clone()];

        // DM-er lagres når både avsender og mottaker har konto.
        let stored = self.account.is_some() && account.is_some();
        if stored {
            let mut st = self.hub.lock();
            st.accounts.add_dm(StoredDm {
                from: me.name.clone(),
                from_color: me.color.clone(),
                to: to_name.clone(),
                text,
                ts,
            });
            // Du har lest din egen samtale.
            st.accounts.mark_read(&me.name, &to_name, ts);
        }

        match (online, stored) {
            (Some((_, _, Some(acc))), _) => {
                self.hub.send(self.id, Target::Account(acc.clone()), event);
            }
            (Some((id, _, None)), _) => self.hub.send(self.id, Target::User(id), event),
            (None, true) => out.push(system(format!(
                "{to_name} er ikke pålogget, men får meldingen ved neste innlogging."
            ))),
            (None, false) => {
                return reply(format!(
                    "{to_name} er ikke pålogget. Logg inn (/registrer eller /logginn) for å sende meldinger som lagres."
                ));
            }
        }
        if stored {
            let lower = to_name.to_lowercase();
            let list = self.hub.lock().accounts.conversations(&to_name);
            self.hub.send(
                SERVER_ID,
                Target::Account(lower),
                Event::Conversations { list },
            );
            out.extend(self.conversations());
        }
        out
    }

    // ── Kontoer ────────────────────────────────────────────────────

    fn register(&mut self, arg: &str) -> Vec<Event> {
        let Some((name, password)) = arg.split_once(' ') else {
            return reply("Skriv /registrer <navn> <passord>");
        };
        let password = password.trim();
        if self.account.is_some() {
            return reply("Du er allerede logget inn. Logg ut først med /loggut.");
        }
        if let Err(e) = validate_name(name) {
            return reply(e);
        }
        let lower = name.to_lowercase();
        if lower.starts_with("gjest-") || lower == crate::bot::BOT_NAME {
            return reply(format!("{name} kan ikke brukes som brukernavn."));
        }
        if !(crate::accounts::MIN_PASSWORD..=crate::accounts::MAX_PASSWORD)
            .contains(&password.chars().count())
        {
            return reply(format!(
                "Passordet må ha minst {} tegn.",
                crate::accounts::MIN_PASSWORD
            ));
        }
        {
            let st = self.hub.lock();
            if st.accounts.exists(name) {
                return reply(format!(
                    "{name} er allerede registrert. Logg inn med /logginn."
                ));
            }
            if st
                .find_user(name)
                .is_some_and(|id| id != self.id && st.users[&id].account.is_none())
            {
                return reply(format!("Noen bruker navnet {name} akkurat nå."));
            }
        }
        // Hashingen tar litt tid, så den gjøres uten lås.
        let hash = match crate::accounts::hash_password(password) {
            Ok(h) => h,
            Err(e) => return reply(e.to_string()),
        };
        let color = self.profile().color;
        let token = {
            let mut st = self.hub.lock();
            if st.accounts.exists(name) {
                return reply(format!("{name} ble nettopp registrert av noen andre."));
            }
            st.accounts.register(name, hash, &color)
        };
        let mut out = vec![system(format!(
            "Velkommen, {name}! Kontoen er laget, og du blir logget inn automatisk neste gang."
        ))];
        out.extend(self.become_account(name, Some(token)));
        out
    }

    fn login_password(&mut self, arg: &str) -> Vec<Event> {
        let Some((name, password)) = arg.split_once(' ') else {
            return reply("Skriv /logginn <navn> <passord>");
        };
        if self.failed_logins >= MAX_FAILED_LOGINS {
            return reply("For mange feil passord. Koble til på nytt for å prøve igjen.");
        }
        let hash = self.hub.lock().accounts.get(name).map(|a| a.hash.clone());
        // Sjekk passordet selv om kontoen ikke finnes, så svartiden ikke avslører det.
        let dummy = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$RdescudvJCsgt3ub+b+dWRWJTmaaJObG";
        let ok =
            crate::accounts::verify_password(password.trim(), hash.as_deref().unwrap_or(dummy))
                && hash.is_some();
        if !ok {
            self.failed_logins += 1;
            return reply("Feil brukernavn eller passord.");
        }
        let token = self.hub.lock().accounts.new_token(name);
        self.become_account(name, Some(token))
    }

    fn login_token(&mut self, token: &str) -> Vec<Event> {
        let name = self
            .hub
            .lock()
            .accounts
            .by_token(token)
            .map(|a| a.name.clone());
        match name {
            Some(name) => {
                let mut out = self.become_account(&name, None);
                self.token = Some(token.to_string());
                out.insert(0, system(format!("Logget inn som {name}.")));
                out
            }
            None => vec![
                system("Innloggingen er utløpt. Logg inn på nytt med /logginn."),
                Event::LoggedOut,
            ],
        }
    }

    /// Gjør økten om til kontoen `name`: navn, farge og krypteringsnøkkel.
    fn become_account(&mut self, name: &str, token: Option<String>) -> Vec<Event> {
        let (old, new, room, unread) = {
            let mut st = self.hub.lock();
            let Some(acc) = st.accounts.get(name).cloned() else {
                return reply("Fant ikke kontoen.");
            };
            let lower = acc.name.to_lowercase();
            // En gjest som bruker navnet, får et gjestenavn.
            let squatter = st.users.iter().find_map(|(id, u)| {
                (*id != self.id && u.account.is_none() && u.profile.name.to_lowercase() == lower)
                    .then_some(*id)
            });
            if let Some(id) = squatter
                && let Some(u) = st.users.get_mut(&id)
            {
                u.profile.name = format!("gjest-{id}");
            }
            let me = st.users.get_mut(&self.id).expect("brukeren finnes");
            let old = std::mem::replace(&mut me.profile.name, acc.name.clone());
            me.profile.color = acc.color.clone();
            me.account = Some(lower.clone());
            let my_key = me.key.clone();
            let room = me.room.clone();
            if let Some(k) = my_key {
                st.accounts.set_key(&lower, &k);
            }
            let unread: usize = st
                .accounts
                .conversations(&lower)
                .iter()
                .map(|c| c.unread)
                .sum();
            (old, acc.name, room, unread)
        };
        self.account = Some(new.to_lowercase());
        if let Some(t) = &token {
            self.token = Some(t.clone());
        }
        if !old.eq_ignore_ascii_case(&new) {
            self.hub.to_room(
                self.id,
                &room,
                system(format!("{old} logget inn som {new}")),
            );
        }
        self.hub.announce_room(&room);
        let lower = new.to_lowercase();
        self.hub.presence_changed(&lower);
        let mut out = vec![
            Event::LoggedIn {
                name: new.clone(),
                token,
            },
            self.me_event(),
        ];
        {
            let st = self.hub.lock();
            out.extend(st.card_event(&new));
            out.push(st.friends_event(&lower));
        }
        out.extend(self.conversations());
        if unread > 0 {
            out.push(system(format!(
                "Du har {unread} uleste {}. Åpne med /dm <navn>.",
                if unread == 1 { "melding" } else { "meldinger" }
            )));
        }
        out
    }

    fn logout(&mut self) -> Vec<Event> {
        let Some(acc) = self.account.take() else {
            return reply("Du er ikke logget inn.");
        };
        let guest = format!("gjest-{}", self.id);
        let room = {
            let mut st = self.hub.lock();
            if let Some(t) = self.token.take() {
                st.accounts.remove_token(&acc, &t);
            }
            let me = st.users.get_mut(&self.id).expect("brukeren finnes");
            me.account = None;
            me.profile.name = guest.clone();
            me.room.clone()
        };
        self.hub.announce_room(&room);
        self.hub.presence_changed(&acc);
        vec![
            Event::LoggedOut,
            system(format!("Logget ut. Du er nå {guest}.")),
            self.me_event(),
            Event::Conversations { list: Vec::new() },
            Event::Friends {
                friends: Vec::new(),
                incoming: Vec::new(),
                outgoing: Vec::new(),
            },
        ]
    }

    fn conversations(&mut self) -> Vec<Event> {
        let Some(acc) = &self.account else {
            return reply("Logg inn for å ha lagrede samtaler: /registrer <navn> <passord>");
        };
        let list = self.hub.lock().accounts.conversations(acc);
        vec![Event::Conversations { list }]
    }

    fn open_dm(&mut self, name: &str) -> Vec<Event> {
        let Some(acc) = self.account.clone() else {
            return reply("Logg inn for å ha lagrede samtaler: /registrer <navn> <passord>");
        };
        let name = name.trim().trim_start_matches('@');
        let (with, events) = {
            let mut st = self.hub.lock();
            let Some(peer) = st.accounts.get(name).map(|a| a.name.clone()) else {
                drop(st);
                return reply(format!(
                    "{name} har ingen konto. Bruk /msg {name} <tekst> for vanlige private meldinger."
                ));
            };
            let dms = st.accounts.conversation(&acc, &peer);
            if let Some(last) = dms.last() {
                st.accounts.mark_read(&acc, &peer, last.ts);
            }
            let events = dms
                .into_iter()
                .map(|d| Event::Private {
                    from: Profile {
                        name: d.from,
                        color: d.from_color,
                    },
                    to: d.to,
                    text: d.text,
                    ts: d.ts,
                })
                .collect();
            (peer, events)
        };
        let mut out = vec![Event::Dms { with, events }];
        out.extend(self.conversations());
        out
    }

    // ── Venner og profilkort ───────────────────────────────────────

    fn friends(&mut self) -> Vec<Event> {
        let Some(acc) = &self.account else {
            return reply("Logg inn for å ha venner: /registrer <navn> <passord>");
        };
        vec![self.hub.lock().friends_event(acc)]
    }

    fn befriend(&mut self, name: &str) -> Vec<Event> {
        let Some(me) = self.account.clone() else {
            return reply("Logg inn for å legge til venner: /registrer <navn> <passord>");
        };
        let name = name.trim().trim_start_matches('@');
        let (result, other) = {
            let mut st = self.hub.lock();
            let Some(other) = st.accounts.get(name).map(|a| a.name.clone()) else {
                drop(st);
                return reply(format!(
                    "{name} har ingen konto. Bare registrerte brukere kan bli venner."
                ));
            };
            if other.eq_ignore_ascii_case(&me) {
                return reply("Du er allerede din egen beste venn. 🙂");
            }
            (st.accounts.befriend(&me, &other), other)
        };
        let lower = other.to_lowercase();
        let my_name = self.profile().name;
        let text = match result {
            Befriend::Requested => {
                self.hub.send(
                    SERVER_ID,
                    Target::Account(lower.clone()),
                    system(format!(
                        "{my_name} vil bli venn med deg. Godta med /venn {my_name}."
                    )),
                );
                format!("Venneforespørsel sendt til {other}.")
            }
            Befriend::Accepted => {
                self.hub.send(
                    SERVER_ID,
                    Target::Account(lower.clone()),
                    system(format!("{my_name} godtok venneforespørselen din! 🎉")),
                );
                format!("Du og {other} er nå venner! 🎉")
            }
            Befriend::AlreadyFriends => return reply(format!("Du og {other} er allerede venner.")),
            Befriend::AlreadyRequested => {
                return reply(format!("Du har allerede spurt {other}."));
            }
        };
        self.hub.push_friends(&lower);
        self.hub.push_friends(&me);
        reply(text)
    }

    fn unfriend(&mut self, name: &str) -> Vec<Event> {
        let Some(me) = self.account.clone() else {
            return reply("Du er ikke logget inn.");
        };
        let name = name.trim().trim_start_matches('@');
        let (removed, other) = {
            let mut st = self.hub.lock();
            let other = st.accounts.display(name);
            (st.accounts.unfriend(&me, name), other)
        };
        if !removed {
            return reply(format!("Du og {other} er ikke venner."));
        }
        self.hub.push_friends(&other.to_lowercase());
        self.hub.push_friends(&me);
        reply(format!("{other} er fjernet fra vennelista."))
    }

    fn show_card(&mut self, name: &str) -> Vec<Event> {
        let name = name.trim().trim_start_matches('@');
        let me = self.profile().name;
        let name = if name.is_empty() { me.as_str() } else { name };
        match self.hub.lock().card_event(name) {
            Some(card) => vec![card],
            None => reply(format!("Fant ingen som heter {name}.")),
        }
    }

    /// Endrer ett felt på profilkortet. Tom verdi tilbakestiller feltet.
    fn edit_card(
        &mut self,
        value: &str,
        max: usize,
        what: &str,
        edit: impl FnOnce(&mut Card, String),
    ) -> Vec<Event> {
        let Some(acc) = self.account.clone() else {
            return reply("Logg inn for å lage en profil: /registrer <navn> <passord>");
        };
        let value: String = value.trim().chars().take(max).collect();
        let event = {
            let mut st = self.hub.lock();
            st.accounts.edit_card(&acc, |c| edit(c, value));
            st.card_event(&acc)
        };
        if let Some(event) = event {
            self.hub.send(SERVER_ID, Target::Everyone, event);
        }
        self.hub.presence_changed(&acc);
        reply(format!("{what} er oppdatert."))
    }

    fn set_key(&mut self, key: &str) -> Vec<Event> {
        if crate::e2e::parse_key(key).is_none() {
            return reply("Ugyldig nøkkel.");
        }
        let mut st = self.hub.lock();
        if let Some(me) = st.users.get_mut(&self.id) {
            me.key = Some(key.to_string());
        }
        if let Some(acc) = &self.account {
            st.accounts.set_key(acc, key);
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
            None => match st.accounts.get(name) {
                Some(a) if a.key.is_some() => vec![Event::Key {
                    name: a.name.clone(),
                    key: a.key.clone().unwrap_or_default(),
                }],
                Some(a) => reply(format!("{} har ikke kryptering ennå.", a.name)),
                None => reply(format!("Fant ingen som heter {name}.")),
            },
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
            Target::Account(name) => self.account.as_deref() == Some(name.as_str()),
            Target::Voice(room) => self.in_voice && *room == self.room,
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
            if u.voice {
                self.hub.announce_voice(&u.room);
            }
            if let Some(acc) = u.account {
                self.hub.presence_changed(&acc);
            }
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

    #[tokio::test]
    async fn friends_and_profile_cards() {
        let hub = Hub::new();
        let mut even = hub.join();
        let mut kari = hub.join();
        even.input("/registrer Even hemmelig1");
        kari.input("/registrer Kari hemmelig2");
        let mut gjest = hub.join();
        assert!(texts(&gjest.input("/venn even"))[0].contains("Logg inn"));

        // Forespørsel, så godkjenning fra andre siden.
        assert!(texts(&even.input("/venn kari"))[0].contains("sendt"));
        while let Some((_, e)) = kari.try_recv() {
            if let Event::Friends { incoming, .. } = e {
                assert_eq!(incoming, ["Even"]);
            }
        }
        assert!(texts(&kari.input("/venn @Even"))[0].contains("venner"));
        let Some(Event::Friends { friends, .. }) = even.input("/venn").pop() else {
            panic!()
        };
        assert_eq!(friends[0].name, "Kari");
        assert!(friends[0].online);

        // Profilkortet endres og sendes til alle.
        even.input("/banner galakse");
        even.input("/aksent oransje");
        assert!(texts(&even.input("/banner tull"))[0].contains("Velg"));
        let mut got = None;
        while let Some((_, e)) = gjest.try_recv() {
            if let Event::Card { card, .. } = e {
                got = Some(card);
            }
        }
        let card = got.expect("gjesten fikk ikke kortet");
        assert_eq!(
            (card.banner.as_str(), card.accent.as_str()),
            ("galakse", "#f77648")
        );
        let cards = gjest.input("/kort even kari ingen");
        assert_eq!(cards.len(), 2);

        // Når Kari går, ser Even at hun er frakoblet.
        drop(kari);
        let mut offline = false;
        while let Some((_, e)) = even.try_recv() {
            if let Event::Friends { friends, .. } = e {
                offline = friends.first().is_some_and(|f| !f.online);
            }
        }
        assert!(offline);
        assert!(texts(&even.input("/uvenn kari"))[0].contains("fjernet"));
    }

    #[tokio::test]
    async fn accounts_and_stored_dms() {
        let dir = std::env::temp_dir().join(format!("rust-chat-test-{}", rand::random::<u32>()));
        std::fs::create_dir_all(&dir).unwrap();
        let (users, dms) = (dir.join("brukere.json"), dir.join("dm.jsonl"));
        let hub = Hub::new().with_accounts(&users, &dms).unwrap();

        // Even registrerer seg og logger ut; Kari registrerer seg.
        let mut even = hub.join();
        let out = even.input("/registrer Even hemmelig1");
        let Some(Event::LoggedIn {
            token: Some(token), ..
        }) = out.get(1)
        else {
            panic!("ingen innlogging: {out:?}");
        };
        let token = token.clone();
        assert_eq!(even.profile().name, "Even");
        drop(even);
        let mut kari = hub.join();
        assert!(
            texts(&kari.input("/registrer kari kort"))
                .iter()
                .any(|t| t.contains("minst"))
        );
        kari.input("/registrer kari hemmelig2");

        // Navnet er reservert for gjester.
        let mut gjest = hub.join();
        assert!(texts(&gjest.input("/nick even"))[0].contains("registrert bruker"));

        // Kari sender DM til Even som ikke er pålogget.
        let out = kari.input("/msg even hei, er du der?");
        assert!(texts(&out).iter().any(|t| t.contains("neste innlogging")));

        // Even logger inn med nøkkelen og ser en ulest melding.
        let mut even = hub.join();
        let out = even.input(&format!("/token {token}"));
        assert!(texts(&out).iter().any(|t| t.contains("1 uleste melding")));
        let out = even.input("/dm kari");
        let Some(Event::Dms { with, events }) = out.first() else {
            panic!("ingen samtale: {out:?}");
        };
        assert_eq!((with.as_str(), events.len()), ("kari", 1));
        let Some(Event::Conversations { list }) = out.get(1) else {
            panic!()
        };
        assert_eq!(list[0].unread, 0);

        // Feil passord og utlogging.
        assert_eq!(
            texts(&gjest.input("/logginn even feil")),
            ["Feil brukernavn eller passord."]
        );
        even.input("/loggut");
        assert!(matches!(
            even.input(&format!("/token {token}"))[1],
            Event::LoggedOut
        ));
        drop((even, kari, gjest));

        // Alt overlever en omstart.
        let hub = Hub::new().with_accounts(&users, &dms).unwrap();
        let mut even = hub.join();
        let out = even.input("/logginn EVEN hemmelig1");
        assert!(matches!(out[0], Event::LoggedIn { .. }));
        assert_eq!(hub.lock().accounts.conversation("even", "kari").len(), 1);
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn voice_reaches_only_the_voice_channel() {
        use std::time::Duration;
        let hub = Hub::new();
        let mut even = hub.join();
        let mut kari = hub.join();
        let mut ola = hub.join(); // i rommet, men ikke i talekanalen
        assert!(texts(&even.input("/tale"))[0].contains("talekanalen"));
        kari.input("/tale");
        let mut kari_ears = kari.voice_listener().expect("Kari er med");
        let mut even_ears = even.voice_listener().expect("Even er med");
        assert!(
            ola.voice_listener().is_none(),
            "Ola kan ikke lytte uten å bli med"
        );

        let frame = crate::voice::encode_b64(&[100; crate::voice::FRAME]);
        even.voice_frame(&frame);
        let heard = tokio::time::timeout(Duration::from_secs(1), kari_ears.recv())
            .await
            .expect("Kari skal høre Even");
        assert!(matches!(heard, Some(Event::Audio { ref from, .. }) if from.starts_with("gjest-")));
        // Ola er ikke med, og Even hører ikke seg selv.
        let quiet = Duration::from_millis(100);
        assert!(tokio::time::timeout(quiet, even_ears.recv()).await.is_err());

        // Ola får vite hvem som er i talekanalen.
        let mut members = None;
        while let Some((_, e)) = ola.try_recv() {
            if let Event::Voice { members: m } = e {
                members = Some(m.len());
            }
        }
        assert_eq!(members, Some(2));

        // Bytter Kari rom, er hun ute av talekanalen, og lyd uten kanal forkastes.
        kari.input("/join spill");
        assert!(!kari.in_voice());
        ola.voice_frame(&frame);
        assert!(texts(&ola.input("/tale av"))[0].contains("ikke"));
        assert_eq!(hub.lock().voice_in(LOBBY).len(), 1);
    }
}
