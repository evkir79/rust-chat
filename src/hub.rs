//! Chattens tilstand: brukere, rom, historikk, spill og tegnebrett.
//!
//! All tilstand ligger bak én `Mutex`, og alle hendelser går gjennom én
//! `broadcast`-kanal. Hver hendelse har et mål (alle, et rom eller én bruker),
//! og hver [`Client`] plukker ut de som gjelder den.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

mod community;
#[cfg(test)]
mod invariants;
mod messages;
mod receipts;
mod rooms;
mod server;
mod unread;

pub(crate) use server::RESTARTING;

use community::valid_asset_name;

use crate::accounts::{Accounts, Befriend, StoredDm};
use crate::bot::Bot;
use crate::files::Files;
use crate::games;
use crate::history::{Store, trim};
use crate::protocol::{
    Attachment, BANNERS, CANVAS_H, CANVAS_W, Card, EFFECTS, Event, Extra, FRAMES, Friend, MAX_BIO,
    MAX_IMAGE_H, MAX_IMAGE_W, MAX_STATUS, NAME_STYLES, Profile, Quote, RoomInfo, Sharer,
    TYPING_STYLES, Ttt, now, parse_accent,
};
use crate::shared::Shared;
use crate::{COLORS, color_index, color_names, color_rgb, validate_name, validate_room};

const CHANNEL_CAPACITY: usize = 1024;
/// Lyd går i en egen kanal: henger en klient etter, mister den bare lyd, aldri chat.
const VOICE_CAPACITY: usize = 256;
/// Skjermbilder har også sin egen kanal. Liten, for bitene er store.
const SCREEN_CAPACITY: usize = 384;
/// Så mange lydbiter (à 20 ms) en klient kan sende per sekund. 50 er sanntid.
const MAX_VOICE_FRAMES_PER_SEC: u32 = 75;
/// Avsender-id for hendelser fra serveren selv. Klient-id-er starter på 1.
pub(crate) const SERVER_ID: u64 = 0;
/// Så mye historikk lagres per rom. Klienten får den i sider, se `/eldre`.
const HISTORY_LEN: usize = 2000;
pub const MAX_TEXT_LEN: usize = 4000;
pub const LOBBY: &str = "lobby";
/// Så mange rom kan finnes samtidig; hvert har historikk og tegnebrett i minnet.
const MAX_ROOMS: usize = 2000;
/// Så mange kontoer kan lages per tilkobling, og i alt per time.
const MAX_REGISTRATIONS_EACH: u32 = 3;
const MAX_REGISTRATIONS_PER_HOUR: usize = 100;
/// Så mange ganger kan en økt bytte nøkkel; hvert bytte skriver kontofilen.
const MAX_KEY_CHANGES: u32 = 10;

const HELP: [&str; 18] = [
    "Kommandoer:",
    "  Chat    /msg <navn> <tekst> · /me <handling> · @claude <spørsmål>",
    "  Rom     /join <rom> · /rom · /liste · /tale [av] · /skjerm [av] (i appen)",
    "          /søk <tekst> · /festet · /avstemning Spørsmål | valg | valg",
    "  Eier    /emne <tekst> · /privat · /inviter <navn> · /fjern <navn> · /slettrom",
    "  Konto   /registrer <navn> <passord> · /logginn · /loggut · /dm [navn]",
    "  Venner  /venn [navn] legger til eller godtar · /uvenn <navn> fjerner",
    "  Profil  /nick <navn> · /farge <farge> · /profil [navn] · /status <tekst>",
    "          /bio <tekst> · /avatar <emoji> · /banner <design> · /aksent <#hex>",
    "          /effekt · /ramme · /navnestil <stil> · /aksent2 <#hex>",
    "  Trygt   /blokker <navn> · /opphevblokk <navn>",
    "  Styre   /rominfo · /moderator <navn> [av] · /romstum <navn> <min> · /invitasjon [ny] · /kode <kode>",
    "  Admin   /kast · /utesteng · /opphev <navn> · /stum <navn> <minutter> · /serverinfo",
    "  Moro    /roll [2d6] · /flip · /8ball <spørsmål> · /ttt <navn>",
    "          /ttt <1-9> · /ttt slutt · /tøm",
    "  Annet   /hjelp",
    "Terminalklienten har mer: /emsg, /tegn, /bilde, /tema og en meny når du skriver /.",
    "",
];

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Everyone,
    Room(String),
    User(u64),
    /// Alle økter som er logget inn på kontoen (navn med små bokstaver).
    Account(String),
    /// De som er med i talekanalen i rommet.
    Voice(String),
    /// De som skal vite hvem som snakker i rommet: de som står der, og de som
    /// er med i talekanalen derfra uten å stå der.
    VoiceState(String),
    /// De som ser på skjermen til denne klienten.
    Screen(u64),
}

#[derive(Clone, Debug)]
struct Envelope {
    from_id: u64,
    target: Target,
    event: Event,
    /// Satt på meldinger i rom: det de i andre rom får vite (se [`unread`]).
    notice: Option<Arc<unread::Notice>>,
}

struct User {
    profile: Profile,
    room: String,
    /// Offentlig nøkkel for ende-til-ende-kryptering, i base64.
    key: Option<String>,
    /// Kontoen økten er logget inn på (navn med små bokstaver).
    account: Option<String>,
    /// Talekanalen klienten er med i.
    voice: Option<Seat>,
    /// Klienten har bedt om å bli i talen ved rombytte (`/talefast`).
    stays: bool,
    /// Deler skjermen sin i rommet.
    sharing: bool,
    /// Ser på skjermen til denne klienten.
    watching: Option<u64>,
    /// Kastet ut. Står her også, så beskjeden ikke kan drukne hos en som henger etter.
    kicked: Option<Event>,
}

/// Plassen i en talekanal. `live` deles med lytteren og klienten, så lyden
/// stopper i samme øyeblikk som serveren tar noen ut.
#[derive(Clone)]
struct Seat {
    room: String,
    live: Arc<AtomicBool>,
}

impl Seat {
    fn new(room: &str) -> Self {
        Self {
            room: room.into(),
            live: Arc::new(AtomicBool::new(true)),
        }
    }

    fn live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
    }
}

impl User {
    /// Er med i talekanalen i `room`.
    fn talks_in(&self, room: &str) -> bool {
        self.voice.as_ref().is_some_and(|s| s.room == room)
    }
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
    /// Når ubrukte filer sist ble ryddet.
    pruned: Option<std::time::Instant>,
    users: BTreeMap<u64, User>,
    rooms: BTreeMap<String, Room>,
    /// Er Claude-boten på? Da vises den i alle rom.
    bot: bool,
    accounts: Accounts,
    /// Feil passord per konto (små bokstaver): antall, og når det siste kom.
    /// Gjelder på tvers av tilkoblinger, så man ikke kan gjette videre ved å
    /// koble til på nytt.
    failed: HashMap<String, (u32, Instant)>,
    /// Når de siste kontoene ble laget.
    registrations: VecDeque<Instant>,
    shared: Shared,
    /// Feil invitasjonskoder per konto, som `failed`.
    code_failures: HashMap<String, (u32, Instant)>,
    /// Kontoer som kan moderere hele serveren (små bokstaver).
    admins: HashSet<String>,
    /// Id-ene på de siste meldingene hver konto har sendt med kvittering.
    received: HashMap<String, VecDeque<u64>>,
}

/// Så mange feil passord tåles per konto før hvert forsøk må vente.
const FREE_ATTEMPTS: u32 = 5;
/// Ventetiden dobles for hvert feil forsøk, men aldri mer enn dette.
const MAX_WAIT: u64 = 60;
/// Så lenge huskes feil passord.
const FORGET_FAILED: Duration = Duration::from_secs(15 * 60);

impl State {
    /// Sekunder til det er lov å prøve et passord på kontoen igjen. 0 = nå.
    fn login_wait(&self, account: &str) -> u64 {
        let Some((n, last)) = self.failed.get(account) else {
            return 0;
        };
        let Some(over) = n.checked_sub(FREE_ATTEMPTS) else {
            return 0;
        };
        let wait = (1u64 << over.min(6)).min(MAX_WAIT);
        wait.saturating_sub(last.elapsed().as_secs())
    }

    fn login_failed(&mut self, account: String) {
        self.failed.retain(|_, (_, t)| t.elapsed() < FORGET_FAILED);
        let f = self.failed.entry(account).or_insert((0, Instant::now()));
        *f = (f.0 + 1, Instant::now());
    }

    /// Fjerner et rom ingen eier og ingen er i, hvis det ikke er noe å ta vare på.
    fn sweep_room(&mut self, name: &str) {
        let empty = name != LOBBY
            && !self.shared.rooms.contains_key(name)
            && !self
                .users
                .values()
                .any(|u| u.room == name || u.talks_in(name))
            && self.rooms.get(name).is_some_and(|r| {
                r.history.is_empty() && r.game.is_none() && r.canvas.iter().all(|c| *c == 0)
            });
        if empty {
            self.rooms.remove(name);
        }
    }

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
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for u in self.users.values() {
            *count.entry(&u.room).or_default() += 1;
        }
        let mut out = vec![RoomInfo {
            name: LOBBY.into(),
            users: count.remove(LOBBY).unwrap_or(0),
            ..Default::default()
        }];
        // Rom med eier vises også når de er tomme.
        for name in self.shared.rooms.keys() {
            count.entry(name).or_default();
        }
        for (name, users) in count {
            let mut info = RoomInfo {
                name: name.into(),
                users,
                ..Default::default()
            };
            if let Some(m) = self.shared.rooms.get(name) {
                info.topic = m.topic.clone();
                info.owner = self.accounts.display(&m.owner);
                info.private = m.private;
                info.moderators = m
                    .moderators
                    .iter()
                    .map(|a| self.accounts.display(a))
                    .collect();
                if m.private {
                    info.members = m.members.clone();
                    info.members.insert(m.owner.clone());
                }
            }
            out.push(info);
        }
        out
    }

    /// Navnet på rommet slik andre får se det.
    fn public_name(&self, room: &str) -> String {
        if self.shared.rooms.get(room).is_some_and(|r| r.private) {
            "et privat rom".into()
        } else {
            format!("#{room}")
        }
    }

    /// Hvem som er med i talekanalen i rommet.
    fn voice_in(&self, room: &str) -> Vec<Profile> {
        self.users
            .values()
            .filter(|u| u.talks_in(room))
            .map(|u| u.profile.clone())
            .collect()
    }

    /// Hvem som deler skjerm i rommet, med antall seere.
    fn sharers_in(&self, room: &str) -> Vec<Sharer> {
        self.users
            .iter()
            .filter(|(_, u)| u.sharing && u.room == room)
            .map(|(id, u)| Sharer {
                name: u.profile.name.clone(),
                color: u.profile.color.clone(),
                viewers: self
                    .users
                    .values()
                    .filter(|v| v.watching == Some(*id))
                    .count(),
            })
            .collect()
    }

    /// Tar klienten ut av talekanalen. Gir rommet, og om klienten har bedt om
    /// beskjed (se [`Hub::voice_ended`]).
    fn end_voice(&mut self, id: u64) -> Option<(String, bool)> {
        let me = self.users.get_mut(&id)?;
        let seat = me.voice.take()?;
        let stays = me.stays;
        seat.live.store(false, Ordering::Relaxed);
        self.sweep_room(&seat.room);
        Some((seat.room, stays))
    }

    /// Klienten slutter å dele og å se på. Sann hvis noe endret seg.
    fn stop_screen(&mut self, id: u64) -> bool {
        let Some(me) = self.users.get_mut(&id) else {
            return false;
        };
        let shared = std::mem::take(&mut me.sharing);
        let watched = me.watching.take().is_some();
        if shared {
            self.drop_viewers(id);
        }
        shared || watched
    }

    fn drop_viewers(&mut self, id: u64) {
        for u in self.users.values_mut() {
            if u.watching == Some(id) {
                u.watching = None;
            }
        }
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
    screen_tx: broadcast::Sender<Envelope>,
    next_id: Arc<AtomicU64>,
    state: Arc<Mutex<State>>,
    store: Option<Arc<Store>>,
    bot: Option<Arc<Bot>>,
    last_message: Arc<AtomicU64>,
    files: Option<Files>,
    gate: crate::limits::Gate,
    closing: tokio::sync::watch::Sender<bool>,
    started: Instant,
    backup_dir: Option<std::path::PathBuf>,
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
        let (screen_tx, _) = broadcast::channel(SCREEN_CAPACITY);
        let mut state = State::default();
        state.rooms.insert(LOBBY.into(), Room::default());
        Self {
            tx,
            voice_tx,
            screen_tx,
            next_id: Arc::new(AtomicU64::new(1)),
            state: Arc::new(Mutex::new(state)),
            store: None,
            bot: None,
            last_message: Arc::new(AtomicU64::new(0)),
            files: None,
            gate: Default::default(),
            closing: tokio::sync::watch::Sender::new(false),
            started: Instant::now(),
            backup_dir: None,
        }
    }

    /// Lagrer romeiere, emojier og lyder i `path`.
    pub fn with_shared(self, path: &Path) -> anyhow::Result<Self> {
        let shared = Shared::open(path)?;
        self.lock().shared = shared;
        Ok(self)
    }

    /// Slår på fildeling.
    pub fn with_files(mut self, files: Files) -> Self {
        self.files = Some(files);
        self
    }

    pub fn files(&self) -> Option<&Files> {
        self.files.as_ref()
    }

    pub fn account_exists(&self, name: &str) -> bool {
        self.lock().accounts.exists(name)
    }

    /// Kontoene som kan moderere.
    pub fn with_admins(self, names: &[String]) -> Self {
        self.lock().admins = names.iter().map(|n| n.to_lowercase()).collect();
        self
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
                        extra: Extra {
                            id: hub.message_id(),
                            ..Default::default()
                        },
                    };
                    if hub.record(&room, &event) {
                        hub.post(SERVER_ID, &room, event);
                    }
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
            notice: None,
        });
    }

    fn to_room(&self, from_id: u64, room: &str, event: Event) {
        self.send(from_id, Target::Room(room.into()), event);
    }

    /// Lagrer en hendelse i rommets historikk (og på disk). Usant hvis rommet
    /// er slettet: en melding som kommer for sent (fra en som ikke har fått
    /// med seg det, eller fra boten) skal ikke gjenopplive det som et åpent rom.
    #[must_use]
    fn record(&self, room: &str, event: &Event) -> bool {
        // Skrives til disk under låsen, så en rask endring aldri havner foran meldingen.
        let mut st = self.lock();
        let Some(found) = st.rooms.get_mut(room) else {
            return false;
        };
        let history = &mut found.history;
        history.push_back(event.clone());
        trim(history, HISTORY_LEN);
        if let Some(store) = &self.store {
            store.append(room, event);
        }
        true
    }

    // Listene sendes mens låsen holdes. Ellers kan to tråder sende dem i feil
    // rekkefølge, så klientene blir sittende med en gammel liste. Sendingen
    // venter aldri på noen, og tar ikke låsen.

    /// Sender brukerlista til rommet og romlista til alle.
    fn announce_room(&self, room: &str) {
        let st = self.lock();
        let users = st.users_in(room);
        let rooms = st.rooms_info();
        self.to_room(SERVER_ID, room, Event::Users { users });
        self.send(SERVER_ID, Target::Everyone, Event::Rooms { rooms });
    }

    /// Sender lista over hvem som er i talekanalen til rommet.
    fn announce_voice(&self, room: &str) {
        let st = self.lock();
        let event = Event::Voice {
            room: room.into(),
            members: st.voice_in(room),
        };
        self.send(SERVER_ID, Target::VoiceState(room.into()), event);
    }

    /// Etter [`State::end_voice`]: si fra til den det gjelder og til de andre.
    fn voice_ended(&self, id: u64, room: &str, stays: bool) {
        if stays {
            let event = Event::VoiceEnded { room: room.into() };
            self.send(SERVER_ID, Target::User(id), event);
        }
        self.announce_voice(room);
    }

    /// Tar en klient ut av talekanalen, hvis den er med i en.
    fn end_voice(&self, id: u64) {
        let ended = self.lock().end_voice(id);
        if let Some((room, stays)) = ended {
            self.voice_ended(id, &room, stays);
        }
    }

    /// Sender lista over hvem som deler skjerm til rommet.
    fn announce_screens(&self, room: &str) {
        let st = self.lock();
        let sharers = st.sharers_in(room);
        self.to_room(SERVER_ID, room, Event::Screens { sharers });
    }

    /// Sender vennelista på nytt til alle øktene på kontoen.
    fn push_friends(&self, account: &str) {
        let st = self.lock();
        let event = st.friends_event(account);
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
                voice: None,
                stays: false,
                sharing: false,
                watching: None,
                kicked: None,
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
            last_account: None,
            token: None,
            failed_logins: 0,
            voice: None,
            voice_window: (std::time::Instant::now(), 0),
            screen_window: (std::time::Instant::now(), 0),
            my_messages: Vec::new(),
            registrations: 0,
            key_changes: 0,
            device: None,
            last_sound: None,
            mute_told: None,
            activity: false,
            sending: None,
            receipts: VecDeque::new(),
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
    /// Kontoen økten sist var innlogget på. Å logge ut fjerner ikke demping og blokkering.
    last_account: Option<String>,
    /// Innloggingsnøkkelen økten brukte, så `/loggut` kan slette den.
    token: Option<String>,
    failed_logins: u32,
    /// Kopi av plassen i talekanalen. Serveren kan ta den fra oss: se
    /// [`Client::in_voice`].
    voice: Option<Seat>,
    /// Start på inneværende sekund og hvor mange lydbiter som er sendt i det.
    voice_window: (std::time::Instant, u32),
    /// Som `voice_window`, men antall byte skjermbilde.
    screen_window: (std::time::Instant, usize),
    /// Meldingene en gjest har skrevet, så de kan redigeres.
    my_messages: Vec<u64>,
    /// Kontoer laget og nøkkelbytter gjort på denne tilkoblingen.
    registrations: u32,
    key_changes: u32,
    /// Enhetsnøkkelen klienten viste fram med `/enhet`.
    device: Option<String>,
    last_sound: Option<Instant>,
    /// Sist vi forklarte en demping til en som tegner.
    mute_told: Option<Instant>,
    /// Har bedt om beskjed om meldinger i andre rom (`/uleste`).
    activity: bool,
    /// Meldingen som sendes med kvittering akkurat nå.
    sending: Option<receipts::Sending>,
    /// Kvitterte id-er for en gjest.
    receipts: VecDeque<u64>,
}

/// Lytter på lyden i én talekanal eller på én delt skjerm. Lages når klienten
/// blir med (eller begynner å se på), og kastes når den slutter.
pub struct MediaListener {
    rx: broadcast::Receiver<Envelope>,
    id: u64,
    target: Target,
    /// Plassen i talekanalen lytteren hører til (`None` for skjerm).
    live: Option<Arc<AtomicBool>>,
}

impl MediaListener {
    /// Det som allerede venter, uten å vente på mer.
    pub fn try_recv(&mut self) -> Option<Event> {
        loop {
            match self.rx.try_recv() {
                Ok(env) if env.target == self.target && env.from_id != self.id => {
                    return Some(env.event);
                }
                Ok(_) | Err(broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(_) => return None,
            }
        }
    }

    /// Neste bit fra noen andre. Henger vi etter, hoppes gamle biter over:
    /// det er bedre enn forsinkelse.
    pub async fn recv(&mut self) -> Option<Event> {
        loop {
            match self.rx.recv().await {
                Ok(env) => {
                    // Tatt ut av kanalen: også det som ligger i kø, forkastes.
                    if self
                        .live
                        .as_ref()
                        .is_some_and(|l| !l.load(Ordering::Relaxed))
                    {
                        return None;
                    }
                    if env.target == self.target && env.from_id != self.id {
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
                rooms: self.visible(st.rooms_info()),
            },
            Event::Assets {
                list: st.shared.assets.clone(),
            },
            Event::History {
                events: room
                    .map(|r| {
                        let skip = r.history.len().saturating_sub(messages::PAGE);
                        r.history.range(skip..).cloned().collect()
                    })
                    .unwrap_or_default(),
            },
            Event::Game {
                game: room.and_then(|r| r.game.clone()),
            },
            Event::Canvas {
                cells: st.canvas_string(&u.room),
            },
            Event::Voice {
                room: u.room.clone(),
                members: st.voice_in(&u.room),
            },
            Event::Screens {
                sharers: st.sharers_in(&u.room),
            },
        ]
    }

    pub fn in_voice(&self) -> bool {
        self.seat().is_some()
    }

    /// Plassen i talekanalen, så lenge serveren lar oss beholde den.
    fn seat(&self) -> Option<&Seat> {
        self.voice.as_ref().filter(|s| s.live())
    }

    /// En lytter for talekanalen klienten er med i.
    pub fn voice_listener(&self) -> Option<MediaListener> {
        self.seat().map(|seat| MediaListener {
            rx: self.hub.voice_tx.subscribe(),
            id: self.id,
            target: Target::Voice(seat.room.clone()),
            live: Some(seat.live.clone()),
        })
    }

    /// Lytter på riktig talekanal etter at klienten har gjort noe: ble med,
    /// forlot eller byttet.
    pub(crate) fn sync_voice(&self, listener: &mut Option<MediaListener>) {
        let have = listener.as_ref().and_then(|l| l.live.as_ref());
        match (self.seat(), have) {
            (Some(seat), Some(live)) if Arc::ptr_eq(&seat.live, live) => {}
            (None, None) => {}
            _ => *listener = self.voice_listener(),
        }
    }

    /// Hvem klienten ser på skjermen til nå.
    pub fn watching(&self) -> Option<u64> {
        self.hub.lock().users.get(&self.id)?.watching
    }

    /// En lytter for den delte skjermen `sharer`.
    pub fn screen_listener(&self, sharer: u64) -> MediaListener {
        MediaListener {
            rx: self.hub.screen_tx.subscribe(),
            id: self.id,
            target: Target::Screen(sharer),
            live: None,
        }
    }

    /// `/skjerm`: del skjermen, se på en annens, eller slutt.
    fn screen(&mut self, arg: &str) -> Vec<Event> {
        let (what, name) = arg.split_once(' ').unwrap_or((arg, ""));
        match what {
            "" | "del" | "på" => {
                if self.account.is_none() {
                    return reply("Logg inn for å dele skjermen: /registrer <navn> <passord>");
                }
                {
                    let mut st = self.hub.lock();
                    // Kastet ut mens vi var på vei hit.
                    if st.users[&self.id].kicked.is_some() {
                        return Vec::new();
                    }
                    if let Some(why) = self.muted_here(&st) {
                        return reply(why);
                    }
                    if st.users[&self.id].sharing {
                        return reply("Du deler allerede skjermen.");
                    }
                    if st.sharers_in(&self.room).len() >= crate::screen::MAX_SHARERS {
                        return reply(format!(
                            "Høyst {} kan dele skjerm samtidig i et rom.",
                            crate::screen::MAX_SHARERS
                        ));
                    }
                    if let Some(me) = st.users.get_mut(&self.id) {
                        me.sharing = true;
                    }
                }
                self.hub.announce_screens(&self.room);
                let me = self.profile().name;
                let text = format!("{me} deler skjermen sin i #{}", self.room);
                self.hub.to_room(self.id, &self.room, system(text));
                reply(format!(
                    "Du deler skjermen med #{}. Alle i rommet kan se den. Stopp med /skjerm av.",
                    self.room
                ))
            }
            "av" | "stopp" | "slutt" | "off" | "stop" => {
                let shared = {
                    let mut st = self.hub.lock();
                    let shared = st
                        .users
                        .get_mut(&self.id)
                        .is_some_and(|me| std::mem::take(&mut me.sharing));
                    if shared {
                        st.drop_viewers(self.id);
                    }
                    shared
                };
                if !shared {
                    return reply("Du deler ikke skjermen.");
                }
                self.hub.announce_screens(&self.room);
                reply("Du sluttet å dele skjermen.")
            }
            "se" | "watch" => {
                let name = name.trim().trim_start_matches('@');
                {
                    let mut st = self.hub.lock();
                    let sharer = st
                        .users
                        .iter()
                        .find(|(id, u)| {
                            **id != self.id
                                && u.sharing
                                && u.room == self.room
                                && u.profile.name.to_lowercase() == name.to_lowercase()
                        })
                        .map(|(id, _)| *id);
                    let Some(sharer) = sharer else {
                        return reply(format!("{name} deler ikke skjermen her."));
                    };
                    if let Some(me) = st.users.get_mut(&self.id) {
                        me.watching = Some(sharer);
                    }
                }
                self.hub.announce_screens(&self.room);
                Vec::new()
            }
            "lukk" | "close" => {
                let was = self
                    .hub
                    .lock()
                    .users
                    .get_mut(&self.id)
                    .is_some_and(|me| me.watching.take().is_some());
                if was {
                    self.hub.announce_screens(&self.room);
                }
                Vec::new()
            }
            _ => reply(
                "Skriv /skjerm for å dele skjermen, /skjerm av for å stoppe, eller /skjerm se <navn>.",
            ),
        }
    }

    /// Videresender en bit av skjermen (`/s …`) til dem som ser på.
    /// Ugyldige eller for mange biter forkastes stille, som lyd.
    pub fn screen_tile(&mut self, arg: &str) {
        let Some(tile) = crate::screen::parse(arg) else {
            return;
        };
        let (start, bytes) = &mut self.screen_window;
        if start.elapsed() >= std::time::Duration::from_secs(1) {
            *start = std::time::Instant::now();
            *bytes = 0;
        }
        *bytes += tile.data.len() + crate::screen::TILE_COST;
        if *bytes > crate::screen::MAX_BYTES_PER_SEC {
            return;
        }
        let from = {
            let st = self.hub.lock();
            match st.users.get(&self.id) {
                Some(me) if me.sharing && self.muted_here(&st).is_none() => me.profile.name.clone(),
                _ => return,
            }
        };
        let _ = self.hub.screen_tx.send(Envelope {
            from_id: self.id,
            notice: None,
            target: Target::Screen(self.id),
            event: Event::Screen {
                from,
                w: tile.w,
                h: tile.h,
                x: tile.x,
                y: tile.y,
                data: tile.data.to_string(),
            },
        });
    }

    /// `/tale`: blir med i talekanalen i rommet du står i, eller forlater den du er i.
    fn voice(&mut self, arg: &str) -> Vec<Event> {
        let leave = matches!(arg, "av" | "slutt" | "forlat" | "off" | "leave");
        let now = self.seat().map(|s| s.room.clone());
        if leave {
            let Some(room) = now else {
                return reply("Du er ikke i talen.");
            };
            // Du ba om det selv, så ingen `VoiceEnded`: den kunne kommet etter
            // at appen har bedt om å bli med igjen.
            self.voice = None;
            if let Some((old, _)) = { self.hub.lock().end_voice(self.id) } {
                self.hub.announce_voice(&old);
            }
            return reply(format!("Du forlot talen i #{room}."));
        }
        if now.as_deref() == Some(self.room.as_str()) {
            return reply(format!("Du er allerede i talen i #{}.", self.room));
        }
        // Var du i en annen kanal, flytter du hit. Det er ikke å bli kastet ut,
        // så ingen `VoiceEnded` til deg selv.
        let seat = Seat::new(&self.room);
        let old = {
            let mut st = self.hub.lock();
            // Kastet ut mens vi var på vei hit (se `Hub::evict`).
            if st.users.get(&self.id).is_none_or(|u| u.kicked.is_some()) {
                return Vec::new();
            }
            let old = st.end_voice(self.id);
            if let Some(u) = st.users.get_mut(&self.id) {
                u.voice = Some(seat.clone());
            }
            old
        };
        self.voice = Some(seat);
        if let Some((old, _)) = old {
            self.hub.announce_voice(&old);
        }
        self.hub.announce_voice(&self.room);
        // Inngangslyden din, hvis du har valgt en og den fortsatt finnes.
        let sound = self.account.as_ref().and_then(|name| {
            let st = self.hub.lock();
            let sound = &st.accounts.get(name)?.card.entry_sound;
            st.shared.asset("lyd", sound).map(|a| a.name.clone())
        });
        if let Some(sound) = sound {
            self.play_sound(&sound);
        }
        let mut out = reply(format!(
            "Du er med i talen i #{}. Bruk gjerne hodetelefoner, så unngår du ekko.",
            self.room
        ));
        // Dempet kan man lytte, men ingen hører deg. Si det med en gang.
        out.extend(self.silenced_here().map(system));
        out
    }

    /// `/talefast`: klienten blir i talen når den bytter rom. Uten dette går man
    /// ut, slik eldre klienter venter.
    fn stay_in_voice(&mut self) -> Vec<Event> {
        if let Some(u) = self.hub.lock().users.get_mut(&self.id) {
            u.stays = true;
        }
        Vec::new()
    }

    /// Navnet eller fargen er endret: oppdater lista i talekanalen.
    fn refresh_voice(&self) {
        if let Some(seat) = self.seat() {
            self.hub.announce_voice(&seat.room);
        }
    }

    /// Videresender en lydbit (`/v <base64>`) til de andre i talekanalen.
    /// Ugyldige eller for mange biter forkastes stille: lyd skal aldri gi feilmeldinger.
    pub fn voice_frame(&mut self, data: &str) {
        let data = data.trim();
        if !self.in_voice() || data.is_empty() || data.len() > crate::voice::MAX_FRAME_B64 {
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
        // Serveren sin liste gjelder, og tilgangen sjekkes for hver bit.
        let (from, room) = {
            let st = self.hub.lock();
            let Some(me) = st.users.get(&self.id).filter(|u| u.kicked.is_none()) else {
                return;
            };
            match &me.voice {
                Some(s)
                    if st.shared.may_enter(&s.room, me.account.as_deref())
                        && st
                            .mute_reason(self.last_account.as_deref(), &s.room)
                            .is_none() =>
                {
                    (me.profile.name.clone(), s.room.clone())
                }
                _ => return,
            }
        };
        let _ = self.hub.voice_tx.send(Envelope {
            from_id: self.id,
            notice: None,
            target: Target::Voice(room),
            event: Event::Audio {
                from,
                data: data.to_string(),
            },
        });
    }

    /// Behandler en linje fra brukeren: en kommando (`/…`) eller en melding.
    /// Returnerer hendelser som bare denne brukeren skal ha (svar og feilmeldinger).
    pub fn input(&mut self, line: &str) -> Vec<Event> {
        // Styretegn (ANSI-koder, \r) skal ikke nå andres terminaler.
        let line: String = line
            .chars()
            .filter(|c| !c.is_control() || *c == '\t')
            .collect();
        let line = line.trim();
        // En utkastet økt får ikke gjøre noe mer i påvente av at den lukkes.
        if line.is_empty() || self.kicked().is_some() {
            return Vec::new();
        }
        if let Some(cmd) = line.strip_prefix('/') {
            return self.command(cmd);
        }
        self.say(line, None, None, 0)
    }

    /// Rommene denne klienten får se.
    fn visible(&self, mut rooms: Vec<RoomInfo>) -> Vec<RoomInfo> {
        rooms
            .retain(|r| !r.private || self.account.as_ref().is_some_and(|a| r.members.contains(a)));
        rooms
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
            "talefast" => self.stay_in_voice(),
            "skjerm" | "screen" => self.screen(arg),
            "rom" | "rooms" if !arg.is_empty() => self.join_room(arg),
            "rom" | "rooms" => {
                let rooms = self.visible(self.hub.lock().rooms_info());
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
            "svar" | "reply" => self.answer(arg),
            "rediger" | "edit" => self.edit_message(arg),
            "slett" | "delete" => self.delete_message(arg),
            "reager" | "react" => self.react(arg),
            "fest" | "pin" => self.pin(arg),
            "festet" | "pins" => self.pins(),
            "søk" | "search" => self.search(None, arg),
            "søkdm" => match arg.split_once(' ') {
                Some((with, text)) => self.search(Some(with.trim_start_matches('@')), text),
                None => reply("Skriv /søkdm <navn> <tekst>."),
            },
            "eldre" => self.older(arg),
            "uleste" => self.unread(),
            "kvittering" => self.receipt(arg),
            "avstemning" | "poll" => self.poll(arg),
            "fil" => self.reserve_file(arg),
            "vedlegg" => self.attach(arg),
            "dmvedlegg" => self.attach_dm(arg),
            "emne" | "topic" => self.set_topic(arg),
            "privat" => self.toggle_private(),
            "inviter" | "invite" => self.invite(arg),
            "fjern" => self.remove_from_room(arg),
            "slettrom" => self.delete_room(),
            "rominfo" => self.room_details(),
            "moderator" => self.set_moderator(arg),
            "romstum" => self.room_mute(arg),
            "invitasjon" => self.invitation(arg),
            "kode" => self.redeem(arg),
            "kast" | "utesteng" | "opphev" | "stum" => self.moderate(name, arg),
            "serverinfo" => self.server_info(),
            "blokker" | "block" => self.block(arg, true),
            "opphevblokk" | "unblock" => self.block(arg, false),
            "emoji" => self.asset("emoji", arg),
            "klistremerke" => self.asset("klistremerke", arg),
            "lydtavle" => self.asset("lyd", arg),
            "avatarbilde" => self.card_image(false, arg),
            "bannerbilde" => self.card_image(true, arg),
            "enhet" => {
                self.device = Some(arg.chars().take(100).collect());
                Vec::new()
            }
            "ramme" => {
                if !arg.is_empty() && !FRAMES.contains(&arg) {
                    return reply(format!("Velg en ramme: {}", FRAMES.join(", ")));
                }
                self.edit_card(arg, 20, "Ramme", |c, v| c.frame = v)
            }
            "navnestil" => {
                if !arg.is_empty() && !NAME_STYLES.contains(&arg) {
                    return reply(format!("Velg en navnestil: {}", NAME_STYLES.join(", ")));
                }
                self.edit_card(arg, 20, "Navnestil", |c, v| c.name_style = v)
            }
            "skrivestil" => {
                if !arg.is_empty() && !TYPING_STYLES.contains(&arg) {
                    return reply(format!("Velg en skrivestil: {}", TYPING_STYLES.join(", ")));
                }
                self.edit_card(arg, 20, "Skrivestil", |c, v| c.typing_style = v)
            }
            "inngangslyd" => {
                if !arg.is_empty() && self.hub.lock().shared.asset("lyd", arg).is_none() {
                    return reply(format!("Fant ikke lyden «{arg}»."));
                }
                self.edit_card(arg, 32, "Inngangslyd", |c, v| c.entry_sound = v)
            }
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
            "aksent" | "accent" | "aksent2" => {
                let accent = if arg.is_empty() {
                    Some(String::new())
                } else {
                    parse_accent(arg)
                };
                match accent {
                    Some(a) => self.edit_card(&a, 7, "Aksentfarge", |c, v| {
                        if name == "aksent2" {
                            c.accent2 = v;
                        } else {
                            c.accent = v;
                        }
                    }),
                    None => reply("Skriv en farge som #ff8800 eller et fargenavn."),
                }
            }
            "me" if arg.is_empty() => reply("Skriv /me <handling>, f.eks. /me danser"),
            "me" => self.action(arg.into()),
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
            "typing" if self.silenced_here().is_some() => Vec::new(),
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
        self.refresh_voice();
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
        self.refresh_voice();
        vec![system(format!("Fargen din er nå {color}")), self.me_event()]
    }

    fn join_room(&mut self, arg: &str) -> Vec<Event> {
        let new = match validate_room(arg) {
            Ok(room) => room,
            Err(e) => return reply(e),
        };
        self.mark_room_read();
        let (old, name, screen, to_name) = {
            let mut st = self.hub.lock();
            if st.users[&self.id].room == new {
                return reply(format!("Du er allerede i #{new}."));
            }
            if !st.shared.may_enter(&new, self.account.as_deref()) {
                return reply(format!("#{new} er privat. Be eieren om en invitasjon."));
            }
            if !st.rooms.contains_key(&new)
                && !st.shared.rooms.contains_key(&new)
                && st.rooms.len() >= MAX_ROOMS
            {
                return reply("Det er for mange rom på serveren. Bruk et som finnes.");
            }
            self.claim_room(&mut st, &new);
            st.rooms.entry(new.clone()).or_default();
            // Skjermdeling hører til rommet. Det gjør tale også, for klienter
            // som ikke har bedt om å bli (`/talefast`).
            let screen = st.stop_screen(self.id);
            let me = st.users.get_mut(&self.id).expect("brukeren finnes");
            let old = std::mem::replace(&mut me.room, new.clone());
            let stays = me.stays;
            let name = me.profile.name.clone();
            let to_name = st.public_name(&new);
            if !stays {
                st.end_voice(self.id);
            }
            st.sweep_room(&old);
            (old, name, screen, to_name)
        };
        self.room = new.clone();
        if self.voice.as_ref().is_some_and(|s| !s.live()) {
            self.voice = None;
            self.hub.announce_voice(&old);
        }
        if screen {
            self.hub.announce_screens(&old);
        }
        self.hub
            .to_room(self.id, &old, system(format!("{name} gikk til {to_name}")));
        self.hub
            .to_room(self.id, &new, system(format!("{name} kom inn i #{new}")));
        self.hub.announce_room(&old);
        self.hub.announce_room(&new);
        let mut out = self.room_snapshot();
        out.push(system(format!("Du er nå i #{new}")));
        out
    }

    fn private(&mut self, arg: &str) -> Vec<Event> {
        match arg.split_once(' ') {
            Some((to, text)) => self.send_dm(to, text, None, None),
            None => reply("Skriv /msg <navn> <melding>"),
        }
    }

    fn send_dm(
        &mut self,
        to: &str,
        text: &str,
        quote: Option<Quote>,
        file: Option<Attachment>,
    ) -> Vec<Event> {
        let text = messages::cut(text);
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
        {
            let st = self.hub.lock();
            let before = self.last_account.as_deref().unwrap_or(&me.name);
            if st.accounts.blocks(&to_name, before)
                || st.accounts.blocks(&to_name, &me.name)
                || st.accounts.blocks(&me.name, &to_name)
            {
                return reply(format!("Du kan ikke sende meldinger til {to_name}."));
            }
        }
        if let Some(why) = self.misplaced(&format!("@{to_name}")) {
            return reply(why);
        }
        let ts = now();
        // DM-er lagres når både avsender og mottaker har konto.
        let stored = self.account.is_some() && account.is_some();
        let extra = messages::dm_extra(self, stored, quote, file);
        let event = Event::Private {
            from: me.clone(),
            to: to_name.clone(),
            text: text.clone(),
            ts,
            extra: extra.clone(),
        };
        let mut out = vec![event.clone()];

        if stored {
            let mut st = self.hub.lock();
            st.accounts.add_dm(StoredDm {
                from: me.name.clone(),
                from_color: me.color.clone(),
                to: to_name.clone(),
                text,
                ts,
                extra,
                deleted: false,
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
        self.accepted();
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
        if self.registrations >= MAX_REGISTRATIONS_EACH {
            return reply("Du har laget nok kontoer for nå.");
        }
        {
            let mut st = self.hub.lock();
            while st
                .registrations
                .front()
                .is_some_and(|t| t.elapsed() > Duration::from_secs(3600))
            {
                st.registrations.pop_front();
            }
            if st.registrations.len() >= MAX_REGISTRATIONS_PER_HOUR {
                return reply("Det er laget veldig mange kontoer i det siste. Prøv igjen senere.");
            }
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
            st.registrations.push_back(Instant::now());
            st.accounts.register(name, hash, &color)
        };
        self.registrations += 1;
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
        // En enhet som har logget inn før, har sin egen teller. Da kan ikke andre
        // stenge deg ute ved å taste feil passord på kontoen din.
        let device = self.device.clone();
        let (hash, counter) = {
            let mut st = self.hub.lock();
            let counter = match &device {
                Some(d) if st.accounts.knows_device(name, d) => {
                    format!("{} {d}", name.to_lowercase())
                }
                _ => name.to_lowercase(),
            };
            let wait = st.login_wait(&counter);
            if wait > 0 {
                return reply(format!(
                    "For mange feil passord på denne brukeren. Prøv igjen om {wait} s."
                ));
            }
            let hash = st.accounts.get(name).map(|a| a.hash.clone());
            // Forsøket telles før passordet sjekkes (og strykes om det stemmer), så
            // mange samtidige tilkoblinger ikke kan gjette forbi ventetiden.
            // Bare kontoer som finnes, så lista ikke kan fylles med tull.
            if hash.is_some() {
                st.login_failed(counter.clone());
            }
            (hash, counter)
        };
        // Sjekk passordet selv om kontoen ikke finnes, så svartiden ikke avslører det.
        let dummy = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ$RdescudvJCsgt3ub+b+dWRWJTmaaJObG";
        let ok =
            crate::accounts::verify_password(password.trim(), hash.as_deref().unwrap_or(dummy))
                && hash.is_some();
        if !ok {
            self.failed_logins += 1;
            return reply("Feil brukernavn eller passord.");
        }
        let token = {
            let mut st = self.hub.lock();
            st.failed.remove(&counter);
            if st.accounts.get(name).is_some_and(|a| a.banned) {
                return reply("Kontoen er utestengt.");
            }
            st.accounts.new_token(name)
        };
        self.become_account(name, Some(token))
    }

    fn login_token(&mut self, token: &str) -> Vec<Event> {
        let name = self
            .hub
            .lock()
            .accounts
            .by_token(token)
            .filter(|a| !a.banned)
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
        // Bytter man konto midt i en deling, skal den ikke fortsette i nytt navn.
        let shared = self.hub.lock().stop_screen(self.id);
        if shared {
            self.hub.announce_screens(&self.room);
        }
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
        self.last_account = self.account.clone();
        if let Some(t) = &token {
            self.token = Some(t.clone());
        }
        // Snakker man fra et annet rom den nye kontoen ikke slipper inn i, er
        // det slutt: ellers hørte man videre på et privat rom.
        let shut_out = {
            let st = self.hub.lock();
            self.seat()
                .map(|s| s.room.clone())
                .filter(|r| !st.shared.may_enter(r, self.account.as_deref()))
        };
        if let Some(room) = shut_out {
            let ended = self.hub.lock().end_voice(self.id);
            self.dropped_from_voice(self.id, ended, &format!("#{room} er privat."));
        }
        if !old.eq_ignore_ascii_case(&new) {
            self.hub.to_room(
                self.id,
                &room,
                system(format!("{old} logget inn som {new}")),
            );
        }
        self.hub.announce_room(&room);
        self.refresh_voice();
        let lower = new.to_lowercase();
        self.hub.presence_changed(&lower);
        // Ny innlogging med passord: gi enheten en nøkkel hvis den ikke har en.
        let device = {
            let mut st = self.hub.lock();
            let known = self
                .device
                .as_ref()
                .is_some_and(|d| st.accounts.knows_device(&new, d));
            (token.is_some() && !known).then(|| st.accounts.new_device(&new))
        };
        let mut out = vec![
            Event::LoggedIn {
                name: new.clone(),
                token,
                device,
                admin: self.is_admin(),
            },
            self.me_event(),
        ];
        {
            let st = self.hub.lock();
            out.push(st.blocked_event(&lower));
            out.push(Event::Rooms {
                rooms: self.visible(st.rooms_info()),
            });
            out.extend(st.card_event(&new));
            out.push(st.friends_event(&lower));
        }
        out.extend(self.leave_if_private());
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
        self.mark_room_read();
        let Some(acc) = self.account.take() else {
            return reply("Du er ikke logget inn.");
        };
        let guest = format!("gjest-{}", self.id);
        // Utlogget: ut av talen, uansett hvor man står.
        self.voice = None;
        self.hub.end_voice(self.id);
        let room = {
            let mut st = self.hub.lock();
            let shared = st.stop_screen(self.id);
            if shared {
                drop(st);
                self.hub.announce_screens(&self.room);
                st = self.hub.lock();
            }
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
        let mut out = vec![
            Event::LoggedOut,
            system(format!("Logget ut. Du er nå {guest}.")),
            self.me_event(),
            Event::Conversations { list: Vec::new() },
            Event::Friends {
                friends: Vec::new(),
                incoming: Vec::new(),
                outgoing: Vec::new(),
            },
        ];
        out.extend(self.leave_if_private());
        out
    }

    /// Byttet man konto eller logget ut i et privat rom man ikke slipper inn i
    /// som den man nå er, går man til lobbyen.
    fn leave_if_private(&mut self) -> Vec<Event> {
        let allowed = self
            .hub
            .lock()
            .shared
            .may_enter(&self.room, self.account.as_deref());
        if allowed {
            Vec::new()
        } else {
            self.join_room(LOBBY)
        }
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
            let events = dms.into_iter().map(StoredDm::event).collect();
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
            if st.accounts.blocks(&other, &me) || st.accounts.blocks(&me, &other) {
                return reply(format!("Du kan ikke legge til {other}."));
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
        if st.users.get(&self.id).and_then(|u| u.key.as_deref()) == Some(key) {
            return Vec::new();
        }
        if self.key_changes >= MAX_KEY_CHANGES {
            return Vec::new();
        }
        self.key_changes += 1;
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
        if let Some(why) = self.silenced_here() {
            return reply(why);
        }
        let text: String = text.chars().take(MAX_TEXT_LEN).collect();
        let event = Event::Action {
            from: self.profile(),
            text,
            ts: now(),
        };
        let room = self.room();
        if let Some(why) = self.misplaced(&format!("#{room}")) {
            return reply(why);
        }
        if self.hub.record(&room, &event) {
            self.hub.post(self.id, &room, event);
            self.accepted();
        }
        Vec::new()
    }

    fn broadcast_game(&self, room: &str) {
        let st = self.hub.lock();
        let game = st.rooms.get(room).and_then(|r| r.game.clone());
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
        if let Some(why) = self.silenced_here() {
            return reply(why);
        }

        // Avslutt spillet.
        if arg == "slutt" || arg == "stopp" {
            let ended = {
                let mut st = self.hub.lock();
                match st.rooms.get_mut(&room) {
                    Some(r) if r.game.as_ref().is_some_and(|g| g.is_player(&me)) => {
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
                match st.rooms.get_mut(&room).and_then(|r| r.game.as_mut()) {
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
            let Some(r) = st.rooms.get_mut(&room) else {
                return Vec::new();
            };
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
        if let Some(why) = self.silenced_here() {
            return reply(why);
        }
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
        if self.hub.record(&room, &event) {
            self.hub.post(self.id, &room, event);
        }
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
        if let Some(why) = self.silenced_here() {
            // Når man tegner med musa kommer det mange: svar bare av og til.
            if self
                .mute_told
                .is_some_and(|t| t.elapsed() < Duration::from_secs(5))
            {
                return Vec::new();
            }
            self.mute_told = Some(Instant::now());
            return reply(why);
        }
        let room = self.room();
        // `get_mut`, ikke `entry`: et rom som nettopp ble slettet skal ikke
        // oppstå igjen. Sendes under låsen, så alle får strekene i samme rekkefølge.
        let mut st = self.hub.lock();
        if let Some(r) = st.rooms.get_mut(&room) {
            r.canvas[y as usize * CANVAS_W + x as usize] = c;
            self.hub.to_room(SERVER_ID, &room, Event::Pixel { x, y, c });
        }
        Vec::new()
    }

    fn clear_canvas(&mut self) -> Vec<Event> {
        if let Some(why) = self.silenced_here() {
            return reply(why);
        }
        let room = self.room();
        {
            let mut st = self.hub.lock();
            let Some(r) = st.rooms.get_mut(&room) else {
                return Vec::new();
            };
            r.canvas.fill(0);
            let cells = st.canvas_string(&room);
            self.hub.to_room(SERVER_ID, &room, Event::Canvas { cells });
        }
        self.action("tømte tegnebrettet 🧽".into())
    }

    fn kicked(&self) -> Option<Event> {
        self.hub.lock().users.get(&self.id)?.kicked.clone()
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
                    if let Some(out) = self.deliver(env) {
                        return Some(out);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    let lost = || system(format!("mistet {n} hendelser"));
                    return Some((false, self.kicked().unwrap_or_else(lost)));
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
                    if let Some(out) = self.deliver(env) {
                        return Some(out);
                    }
                }
                Err(broadcast::error::TryRecvError::Lagged(n)) => {
                    let lost = || system(format!("mistet {n} hendelser"));
                    return Some((false, self.kicked().unwrap_or_else(lost)));
                }
                Err(_) => return None,
            }
        }
    }

    /// Det klienten skal ha ut av en konvolutt: hendelsen selv, eller bare et
    /// varsel om at det skjedde noe i et annet rom.
    fn deliver(&self, env: Envelope) -> Option<(bool, Event)> {
        if self.wants(&env.target) {
            return Some((env.from_id == self.id, self.seen(env.event)));
        }
        Some((false, self.activity_from(&env)?))
    }

    /// Hendelsen slik denne klienten får se den.
    fn seen(&self, event: Event) -> Event {
        match event {
            Event::Rooms { rooms } => Event::Rooms {
                rooms: self.visible(rooms),
            },
            e => e,
        }
    }

    fn wants(&self, target: &Target) -> bool {
        match target {
            Target::Everyone => true,
            Target::User(id) => *id == self.id,
            Target::Room(room) => *room == self.room,
            Target::Account(name) => self.account.as_deref() == Some(name.as_str()),
            Target::Voice(room) => self.seat().is_some_and(|s| s.room == *room),
            Target::VoiceState(room) => {
                *room == self.room || self.seat().is_some_and(|s| s.room == *room)
            }
            // Går bare i skjermkanalen, se [`MediaListener`].
            Target::Screen(_) => false,
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.mark_room_read();
        let (removed, screen) = {
            let mut st = self.hub.lock();
            let screen = st.stop_screen(self.id);
            let user = st.users.remove(&self.id);
            if let Some(u) = &user {
                st.sweep_room(&u.room);
                if let Some(seat) = &u.voice {
                    seat.live.store(false, Ordering::Relaxed);
                    st.sweep_room(&seat.room);
                }
            }
            (user, screen)
        };
        if let Some(u) = removed {
            self.hub.to_room(
                self.id,
                &u.room,
                system(format!("{} forlot chatten", u.profile.name)),
            );
            self.hub.announce_room(&u.room);
            if let Some(seat) = &u.voice {
                self.hub.announce_voice(&seat.room);
            }
            if screen {
                self.hub.announce_screens(&u.room);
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
        assert!(texts(&even.input("/tale"))[0].contains("talen"));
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
            if let Event::Voice { members: m, .. } = e {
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

    /// Hører `ears` noe akkurat nå?
    async fn hears(ears: &mut MediaListener) -> bool {
        let wait = std::time::Duration::from_millis(100);
        matches!(
            tokio::time::timeout(wait, ears.recv()).await,
            Ok(Some(Event::Audio { .. }))
        )
    }

    /// Alle talelistene og -beskjedene klienten har fått siden sist.
    fn voice_news(client: &mut Client) -> (Vec<(String, usize)>, Vec<String>) {
        let (mut lists, mut ended) = (Vec::new(), Vec::new());
        while let Some((_, e)) = client.try_recv() {
            match e {
                Event::Voice { room, members } => lists.push((room, members.len())),
                Event::VoiceEnded { room } => ended.push(room),
                _ => {}
            }
        }
        (lists, ended)
    }

    #[tokio::test]
    async fn staying_in_voice_across_rooms() {
        let hub = Hub::new();
        let (mut even, mut kari, mut ola) = (hub.join(), hub.join(), hub.join());
        even.input("/talefast");
        even.input("/tale");
        kari.input("/tale");
        let mut even_ears = even.voice_listener().unwrap();
        let mut kari_ears = kari.voice_listener().unwrap();
        let frame = crate::voice::encode_b64(&[100; crate::voice::FRAME]);

        even.input("/join spill");
        assert!(even.in_voice());
        voice_news(&mut even);
        even.voice_frame(&frame);
        assert!(
            hears(&mut kari_ears).await,
            "praten går fortsatt til lobbyen"
        );
        kari.voice_frame(&frame);
        assert!(hears(&mut even_ears).await);
        // Ola i lobbyen ser begge; Even får vite om endringer der praten er.
        assert!(voice_news(&mut ola).0.contains(&(LOBBY.to_string(), 2)));
        ola.input("/tale");
        assert!(voice_news(&mut even).0.contains(&(LOBBY.to_string(), 3)));
        // Den som står i spill og ikke snakker i lobbyen, får ikke vite noe om den.
        let mut nils = hub.join();
        nils.input("/join spill");
        voice_news(&mut nils);
        ola.input("/tale av");
        assert!(voice_news(&mut nils).0.is_empty());

        // Et nytt `/tale` flytter praten hit.
        even.input("/tale");
        kari.voice_frame(&frame);
        assert!(!hears(&mut even_ears).await, "den gamle lytteren er stengt");
        assert_eq!(hub.lock().voice_in(LOBBY).len(), 1);
        assert_eq!(hub.lock().voice_in("spill").len(), 1);
        even.input("/join lobby");
        even.input("/tale av");
        assert!(!even.in_voice());
        assert!(hub.lock().voice_in("spill").is_empty());

        // Uten `/talefast` går man ut ved rombytte, som før.
        kari.input("/join spill");
        assert!(!kari.in_voice());
        assert!(hub.lock().voice_in(LOBBY).is_empty());
    }

    /// Even lager et rom, Kari blir med i talen der og går tilbake til lobbyen.
    fn talking_from_outside(hub: &Hub) -> (Client, Client, MediaListener) {
        let (mut even, mut kari) = (hub.join(), hub.join());
        even.input("/registrer even hemmelig1");
        kari.input("/registrer kari hemmelig1");
        even.input("/join hytta");
        kari.input("/talefast");
        kari.input("/join hytta");
        kari.input("/tale");
        even.input("/tale");
        let ears = kari.voice_listener().unwrap();
        kari.input("/join lobby");
        assert!(kari.in_voice());
        voice_news(&mut kari);
        (even, kari, ears)
    }

    /// Kari skal verken høre, snakke eller få vite hvem som er der.
    async fn assert_shut_out(even: &mut Client, kari: &mut Client, mut ears: MediaListener) {
        assert!(!kari.in_voice());
        assert_eq!(voice_news(kari).1, ["hytta".to_string()]);
        let frame = crate::voice::encode_b64(&[100; crate::voice::FRAME]);
        even.voice_frame(&frame);
        assert!(!hears(&mut ears).await);
        assert!(kari.voice_listener().is_none());
        let mut even_ears = even.voice_listener().unwrap();
        kari.voice_frame(&frame);
        assert!(!hears(&mut even_ears).await);
        assert_eq!(hub_voice(even), 1);
        even.input("/tale av");
        even.input("/tale");
        assert!(voice_news(kari).0.is_empty(), "ingen lister etterpå");
    }

    fn hub_voice(c: &Client) -> usize {
        c.hub.lock().voice_in("hytta").len()
    }

    #[tokio::test]
    async fn voice_from_outside_stops_when_access_does() {
        // Tatt ut av rommet.
        let hub = Hub::new();
        let (mut even, mut kari, ears) = talking_from_outside(&hub);
        even.input("/fjern kari");
        assert_shut_out(&mut even, &mut kari, ears).await;

        // Rommet ble privat: medlemmene får bli, gjester ikke.
        let hub = Hub::new();
        let (mut even, mut kari, mut ears) = talking_from_outside(&hub);
        let mut gjest = hub.join();
        gjest.input("/talefast");
        gjest.input("/join hytta");
        gjest.input("/tale");
        let mut guest_ears = gjest.voice_listener().unwrap();
        gjest.input("/join lobby");
        even.input("/privat");
        assert!(kari.in_voice(), "Kari var i talen og blir medlem");
        assert!(!gjest.in_voice());
        even.voice_frame(&crate::voice::encode_b64(&[100; crate::voice::FRAME]));
        assert!(hears(&mut ears).await);
        assert!(!hears(&mut guest_ears).await);
        // Og mister hun medlemskapet, er det slutt.
        voice_news(&mut kari);
        even.input("/fjern kari");
        assert_shut_out(&mut even, &mut kari, ears).await;

        // Rommet slettes.
        let hub = Hub::new();
        let (mut even, mut kari, mut ears) = talking_from_outside(&hub);
        even.input("/slettrom");
        assert!(!kari.in_voice() && !even.in_voice());
        assert_eq!(voice_news(&mut kari).1, ["hytta".to_string()]);
        kari.voice_frame("AAAA");
        assert!(!hears(&mut ears).await);
        assert!(hub.lock().voice_in("hytta").is_empty());

        // Utlogging.
        let hub = Hub::new();
        let (mut even, mut kari, ears) = talking_from_outside(&hub);
        kari.input("/loggut");
        assert_shut_out(&mut even, &mut kari, ears).await;

        // Koblet fra.
        let hub = Hub::new();
        let (even, kari, _ears) = talking_from_outside(&hub);
        assert_eq!(hub_voice(&even), 2);
        drop(kari);
        assert_eq!(hub_voice(&even), 1);
    }

    #[tokio::test]
    async fn removed_sessions_stop_sharing_and_watching_at_once() {
        let hub = Hub::new();
        let (mut even, mut kari, mut ola) = (hub.join(), hub.join(), hub.join());
        even.input("/registrer even hemmelig1");
        kari.input("/registrer kari hemmelig1");
        ola.input("/registrer ola hemmelig1");
        for c in [&mut even, &mut kari, &mut ola] {
            c.input("/join hytta");
        }
        kari.input("/skjerm");
        ola.input("/skjerm se kari");
        ola.input("/skjerm");
        even.input("/skjerm se ola");
        let sharer = even.watching().unwrap();
        let mut eyes = even.screen_listener(sharer);
        // Ola tas ut, men økta har ikke rukket å lukke seg ennå.
        even.input("/fjern ola");
        ola.screen_tile("100 100 0 0 AAAA");
        assert!(eyes.try_recv().is_none(), "bildet kommer fortsatt fram");
        assert!(ola.watching().is_none() && even.watching().is_none());
        let sharers = hub.lock().sharers_in("hytta");
        assert_eq!(sharers.len(), 1);
        assert_eq!(sharers[0].viewers, 0);
    }

    #[tokio::test]
    async fn switching_account_leaves_a_voice_channel_it_may_not_hear() {
        let hub = Hub::new();
        let (mut even, mut kari, ears) = talking_from_outside(&hub);
        hub.join().input("/registrer ola hemmelig1");
        even.input("/privat");
        assert!(kari.in_voice(), "Kari ble medlem");
        voice_news(&mut kari);
        // Samme økt logger inn på en konto som ikke slipper inn i hytta.
        kari.input("/logginn ola hemmelig1");
        assert_shut_out(&mut even, &mut kari, ears).await;
    }

    #[tokio::test]
    async fn screen_goes_only_to_those_who_watch() {
        let hub = Hub::new();
        let (mut even, mut kari, mut ola) = (hub.join(), hub.join(), hub.join());
        // Gjester kan ikke dele.
        assert!(texts(&even.input("/skjerm"))[0].contains("Logg inn"));
        even.input("/registrer even hemmelig1");
        assert!(texts(&even.input("/skjerm"))[0].contains("Du deler skjermen"));
        assert_eq!(hub.lock().sharers_in(LOBBY)[0].viewers, 0);

        assert!(texts(&ola.input("/skjerm se kari"))[0].contains("deler ikke"));
        assert!(kari.input("/skjerm se Even").is_empty());
        assert_eq!(hub.lock().sharers_in(LOBBY)[0].viewers, 1);
        assert!(ola.watching().is_none());

        let sharer = kari.watching().unwrap();
        let mut listener = kari.screen_listener(sharer);
        kari.screen_tile("100 100 0 0 BBBB"); // deler ikke: forkastes
        even.screen_tile("100 100 200 0 CCCC"); // utenfor skjermen: forkastes
        even.screen_tile("100 100 0 0 AAAA");
        match listener.recv().await {
            Some(Event::Screen { from, data, .. }) => {
                assert_eq!((from.as_str(), data.as_str()), ("even", "AAAA"));
            }
            e => panic!("{e:?}"),
        }

        // Bytter den som deler rom, slutter delingen og seerne slippes.
        even.input("/join spill");
        assert!(hub.lock().sharers_in(LOBBY).is_empty());
        assert!(hub.lock().sharers_in("spill").is_empty());
        assert!(kari.watching().is_none());

        // Bytter hen konto, stopper delingen og kan startes på nytt.
        ola.input("/registrer mia hemmelig4");
        let mut mia = hub.join();
        mia.input("/registrer per hemmelig5");
        mia.input("/skjerm");
        assert_eq!(hub.lock().sharers_in(LOBBY).len(), 1);
        mia.input("/logginn mia hemmelig4");
        assert!(hub.lock().sharers_in(LOBBY).is_empty());
        assert!(texts(&mia.input("/skjerm"))[0].contains("Du deler skjermen"));

        // En flom av bittesmå biter stoppes av grensen.
        let mut rx = hub.screen_tx.subscribe();
        for _ in 0..5000 {
            mia.screen_tile("100 100 0 0 AAAA");
        }
        let mut got = 0;
        loop {
            match rx.try_recv() {
                Ok(_) => got += 1,
                Err(broadcast::error::TryRecvError::Lagged(n)) => got += n,
                Err(_) => break,
            }
        }
        assert!(got < 2200, "{got} biter slapp gjennom");

        // Kobler den som deler fra, forsvinner den også.
        even.input("/skjerm");
        kari.input("/join spill");
        kari.input("/skjerm se even");
        drop(even);
        assert!(kari.watching().is_none());
        assert!(hub.lock().sharers_in("spill").is_empty());
    }

    #[test]
    fn wrong_passwords_slow_down_across_connections() {
        let hub = Hub::new();
        hub.join().input("/registrer even hemmelig1");
        // Ny tilkobling for hvert forsøk hjelper ikke.
        for _ in 0..=FREE_ATTEMPTS {
            assert_eq!(hub.lock().login_wait("even"), 0);
            hub.join().input("/logginn even feil123");
            hub.lock().failed.get_mut("even").unwrap().1 -= Duration::from_secs(1);
        }
        hub.lock().login_failed("even".into());
        assert!(hub.lock().login_wait("even") > 0);
        assert!(texts(&hub.join().input("/logginn Even hemmelig1"))[0].contains("Prøv igjen om"));
        // Andre kontoer merker ingenting, og etter ventetiden slipper eieren inn.
        assert_eq!(hub.lock().login_wait("kari"), 0);
        hub.lock().failed.get_mut("even").unwrap().1 -= Duration::from_secs(MAX_WAIT);
        let mut me = hub.join();
        me.input("/logginn even hemmelig1");
        assert_eq!(me.profile().name, "even");
        assert!(hub.lock().failed.is_empty());
    }
}
