//! Tilstanden til klienten, og tolking av hendelsene serveren sender.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use ratatui::style::Color;
use rust_chat::e2e::{self, Identity};
use rust_chat::protocol::{
    CANVAS_H, CANVAS_W, Conversation, Event, Extra, Friend, RoomInfo, Ttt, decode_image,
};
use rust_chat::{Profile, color_rgb};

use crate::markup;
use crate::select::{Draft, Selection};
use crate::theme::Theme;
use crate::transfer::Transfers;

/// Hvor lenge «skriver …» vises etter siste tastetrykk hos den andre.
pub const TYPING_SHOWN: Duration = Duration::from_secs(4);
/// Hvor lenge oppstartsanimasjonen varer.
pub const INTRO: Duration = Duration::from_millis(1800);
const MAX_ENTRIES: usize = 500;
/// Så langt kan loggen vokse når man blar bakover.
const MAX_OLDER: usize = 3000;
/// Så mange meldinger sender serveren når man kommer inn i et rom.
const PAGE: usize = 100;

/// Én ting i chatloggen.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Chat {
        time: String,
        from: Profile,
        text: String,
        mine: bool,
        mention: bool,
        extra: Box<Extra>,
    },
    Action {
        time: String,
        from: Profile,
        text: String,
    },
    Private {
        time: String,
        from: Profile,
        to: String,
        text: String,
        mine: bool,
        encrypted: bool,
        extra: Box<Extra>,
    },
    System {
        time: String,
        text: String,
    },
    Image {
        time: String,
        from: Profile,
        w: u16,
        h: u16,
        pixels: Vec<[u8; 3]>,
    },
}

impl Entry {
    /// Det meldingen har utenom teksten, hvis det er en melding man kan gjøre noe med.
    pub fn extra(&self) -> Option<&Extra> {
        match self {
            Entry::Chat { extra, .. } | Entry::Private { extra, .. } => Some(extra),
            _ => None,
        }
    }

    pub fn id(&self) -> u64 {
        self.extra().map_or(0, |x| x.id)
    }
}

/// Svaret på `/søk` og `/festet`.
pub struct Found {
    pub title: String,
    pub entries: Vec<Entry>,
    /// Linjer rullet ned fra toppen.
    pub scroll: usize,
}

/// All tilstand klienten tegner fra.
pub struct App {
    pub server: String,
    /// Kontoen du er logget inn på.
    pub logged_in: Option<String>,
    /// DM-samtalene dine, nyeste først.
    pub conversations: Vec<Conversation>,
    pub friends: Vec<Friend>,
    /// Hvem som vil bli venn med deg.
    pub incoming: Vec<String>,
    /// Satt når brukeren ba om et profilkort eller vennelista, så bare svaret
    /// vises og ikke oppdateringene serveren sender uoppfordret.
    pub want_card: Option<String>,
    pub want_friends: bool,
    /// `Some(navn)` når en DM-samtale er åpen i stedet for rommet.
    pub view: Option<String>,
    /// Meldingene i den åpne DM-samtalen.
    pub dm_entries: Vec<Entry>,
    pub me: Option<Profile>,
    pub room: String,
    pub connected: bool,
    pub entries: Vec<Entry>,
    pub users: Vec<Profile>,
    pub rooms: Vec<RoomInfo>,
    pub typing: HashMap<String, Instant>,
    pub game: Option<Ttt>,
    /// Ruten (0–8) som er valgt med piltastene.
    pub game_cursor: usize,
    pub canvas: Vec<u8>,
    pub canvas_open: bool,
    pub theme: Theme,
    pub started: Instant,
    pub intro_done: bool,
    pub input: String,
    pub history: Vec<String>,
    pub history_pos: Option<usize>,
    /// Hvor mange linjer opp fra bunnen loggen er rullet.
    pub scroll: usize,
    /// Hvor langt det går an å rulle, satt av tegnekoden.
    pub max_scroll: std::cell::Cell<usize>,
    /// Nevninger og privatmeldinger siden du sist skrev noe.
    pub unseen: usize,
    tab: Option<TabState>,
    /// Valgt linje i kommandomenyen.
    pub menu_index: usize,
    /// Menyen er lukket med Esc og vises ikke før du skriver igjen.
    pub menu_closed: bool,
    pub last_typing_sent: Option<Instant>,
    /// Nøkkelparet for ende-til-ende-krypterte private meldinger.
    pub identity: Identity,
    /// Offentlige nøkler vi har fått fra serveren, per navn.
    pub keys: HashMap<String, [u8; 32]>,
    /// Krypterte meldinger som venter på mottakerens nøkkel: (navn, tekst).
    pub pending: Vec<(String, String)>,
    /// Meldingen som er valgt med tastaturet eller musa.
    pub selected: Option<Selection>,
    /// Svar, redigering eller egen reaksjon som skrives i feltet.
    pub draft: Option<Draft>,
    pub found: Option<Found>,
    /// Finnes det eldre meldinger i rommet å hente?
    pub more: bool,
    pub loading_older: bool,
    limit: usize,
    /// Rull slik at den valgte meldingen synes ved neste tegning.
    pub follow: Cell<bool>,
    /// Rullingen tegningen endte på.
    pub shown_scroll: Cell<usize>,
    /// Meldings-id per synlige linje i loggen (0 = ingen), til museklikk.
    pub rows: RefCell<Vec<u64>>,
    pub transfers: Transfers,
}

struct TabState {
    before: String,
    matches: Vec<String>,
    index: usize,
}

/// Gjør et fargenavn fra serveren om til en terminalfarge.
pub fn color(name: &str) -> Color {
    color_rgb(name)
        .map(|[r, g, b]| Color::Rgb(r, g, b))
        .unwrap_or(Color::White)
}

/// Farge nummer `c` på tegnebrettet (1–8), eller `None` for tom rute.
pub fn canvas_color(c: u8) -> Option<Color> {
    rust_chat::COLORS
        .get((c as usize).checked_sub(1)?)
        .map(|(_, [r, g, b])| Color::Rgb(*r, *g, *b))
}

fn clock(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .unwrap_or_else(Local::now)
        .format("%H:%M")
        .to_string()
}

fn now() -> String {
    Local::now().format("%H:%M").to_string()
}

/// Det som skal skje etter en hendelse fra serveren.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effect {
    /// Noen nevnte deg eller sendte deg en privat melding: pip!
    pub notify: bool,
    /// Vi fikk nøkkelen til denne brukeren, så ventende `/emsg` kan sendes.
    pub key_for: Option<String>,
    /// `Some(Some(nøkkel))`: husk innloggingen. `Some(None)`: glem den.
    pub login: Option<Option<String>>,
    /// Enhetsnøkkel som skal huskes: konto og nøkkel.
    pub device: Option<(String, String)>,
    /// Billett til en opplasting: merkelapp og billett.
    pub ticket: Option<(String, String)>,
}

impl App {
    pub fn new(server: String) -> Self {
        Self {
            server,
            me: None,
            room: "lobby".into(),
            connected: true,
            entries: Vec::new(),
            users: Vec::new(),
            rooms: Vec::new(),
            typing: HashMap::new(),
            game: None,
            game_cursor: 4,
            canvas: vec![0; CANVAS_W * CANVAS_H],
            canvas_open: false,
            theme: Theme::default(),
            started: Instant::now(),
            intro_done: false,
            input: String::new(),
            history: Vec::new(),
            history_pos: None,
            scroll: 0,
            max_scroll: std::cell::Cell::new(0),
            unseen: 0,
            tab: None,
            menu_index: 0,
            menu_closed: false,
            last_typing_sent: None,
            logged_in: None,
            conversations: Vec::new(),
            friends: Vec::new(),
            incoming: Vec::new(),
            want_card: None,
            want_friends: false,
            view: None,
            dm_entries: Vec::new(),
            identity: Identity::new(),
            keys: HashMap::new(),
            pending: Vec::new(),
            selected: None,
            draft: None,
            found: None,
            more: false,
            loading_older: false,
            limit: MAX_ENTRIES,
            follow: Cell::new(false),
            shown_scroll: Cell::new(0),
            rows: RefCell::new(Vec::new()),
            transfers: Transfers::default(),
        }
    }

    pub fn my_name(&self) -> Option<&str> {
        self.me.as_ref().map(|p| p.name.as_str())
    }

    pub fn my_color(&self) -> Color {
        self.me.as_ref().map_or(Color::White, |p| color(&p.color))
    }

    /// Hvor langt oppstartsanimasjonen har kommet, 0.0–1.0.
    pub fn intro_progress(&self) -> f32 {
        if self.intro_done {
            return 1.0;
        }
        (self.started.elapsed().as_secs_f32() / INTRO.as_secs_f32()).min(1.0)
    }

    pub fn in_intro(&self) -> bool {
        self.intro_progress() < 1.0
    }

    pub fn system(&mut self, text: impl Into<String>) {
        self.push(Entry::System {
            time: now(),
            // Kan inneholde navn og feilmeldinger utenfra.
            text: markup::clean(&text.into()),
        });
    }

    /// Meldingene som vises: samtalen hvis en er åpen, ellers rommet.
    pub fn shown(&self) -> &[Entry] {
        if self.view.is_some() {
            &self.dm_entries
        } else {
            &self.entries
        }
    }

    /// Kalles etter hver tegning.
    pub fn after_draw(&mut self) {
        if self.follow.replace(false) {
            self.scroll = self.shown_scroll.get();
        }
    }

    /// Glemmer valg og utkast, f.eks. når man går til et annet rom.
    pub fn reset_selection(&mut self) {
        self.selected = None;
        if matches!(self.draft, Some(Draft::Edit { .. })) {
            self.input.clear();
        }
        self.draft = None;
    }

    pub fn close_view(&mut self) {
        self.view = None;
        self.scroll = 0;
        self.reset_selection();
    }

    /// Linja som ber om eldre meldinger, når man har rullet til toppen.
    pub fn want_older(&mut self) -> Option<String> {
        if self.view.is_some()
            || self.found.is_some()
            || !self.more
            || self.loading_older
            || self.scroll < self.max_scroll.get()
        {
            return None;
        }
        let id = self.entries.iter().map(Entry::id).find(|id| *id > 0)?;
        self.loading_older = true;
        Some(format!("/eldre {id}"))
    }

    fn push(&mut self, entry: Entry) {
        self.entries.push(entry);
        if self.entries.len() > self.limit {
            self.entries.drain(..self.entries.len() - self.limit);
        }
        self.follow.set(self.selected.is_some());
        // Står du og leser eldre meldinger, blir du stående der.
        if self.scroll > 0 {
            self.scroll += 1;
        }
    }

    /// Navn på de som skriver akkurat nå, unntatt deg selv.
    pub fn typing_now(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .typing
            .iter()
            .filter(|(name, t)| t.elapsed() < TYPING_SHOWN && Some(name.as_str()) != self.my_name())
            .map(|(name, _)| name.as_str())
            .collect();
        names.sort();
        names
    }

    /// Er det din tur i et spill her, så piltastene styrer brettet?
    pub fn my_turn(&self) -> bool {
        matches!((&self.game, self.my_name()), (Some(g), Some(me)) if !g.over && g.turn == me)
    }

    /// Tolker én linje fra serveren. Linjer som ikke er JSON (velkomsten) ignoreres.
    pub fn on_server_line(&mut self, line: &str) -> Effect {
        // Styretegn fra andre skal aldri nå terminalen, så alle tekster renses her.
        let event = serde_json::from_str::<serde_json::Value>(line).and_then(|mut v| {
            markup::clean_value(&mut v);
            serde_json::from_value::<Event>(v)
        });
        match event {
            Ok(event) => self.on_event(event, true),
            Err(_) => {
                // En server eldre enn v0.3 forstår ikke /json og svarer med ren tekst.
                if line.contains("Ukjent kommando /json") {
                    self.system(
                        "Serveren kjører en eldre versjon og forstår ikke denne klienten. \
                         Start serveren på nytt med den nye versjonen.",
                    );
                }
                Effect::default()
            }
        }
    }

    /// Gjør en melding om til en linje i loggen.
    fn to_entry(&self, event: &Event) -> Option<Entry> {
        let me = self.my_name();
        match event {
            Event::Chat {
                from,
                text,
                ts,
                extra,
            } => {
                let mine = me == Some(from.name.as_str());
                let answered = extra.reply.as_ref().map(|q| q.name.as_str());
                let mention =
                    !mine && me.is_some_and(|m| markup::mentions(text, m) || answered == Some(m));
                Some(Entry::Chat {
                    time: clock(*ts),
                    from: from.clone(),
                    text: text.clone(),
                    mine,
                    mention,
                    extra: Box::new(extra.clone()),
                })
            }
            Event::Private {
                from,
                to,
                text,
                ts,
                extra,
            } => {
                let mine = me == Some(from.name.as_str());
                let encrypted = e2e::is_sealed(text);
                let text = if encrypted {
                    let peer = if mine { self.keys.get(to) } else { None };
                    self.identity
                        .open(text, peer)
                        .map(|t| markup::clean(&t))
                        .unwrap_or_else(|| "🔒 (kunne ikke dekryptere)".into())
                } else {
                    text.clone()
                };
                Some(Entry::Private {
                    time: clock(*ts),
                    from: from.clone(),
                    to: to.clone(),
                    text,
                    mine,
                    encrypted,
                    extra: Box::new(extra.clone()),
                })
            }
            Event::Action { from, text, ts } => Some(Entry::Action {
                time: clock(*ts),
                from: from.clone(),
                text: text.clone(),
            }),
            Event::System { text, ts } => Some(Entry::System {
                time: clock(*ts),
                text: text.clone(),
            }),
            Event::Image {
                from,
                w,
                h,
                data,
                ts,
            } => {
                // Et bilde større enn det vi selv sender, tegnes ikke.
                let max = rust_chat::protocol::MAX_IMAGE_W;
                (*w <= max && *h <= rust_chat::protocol::MAX_IMAGE_H).then(|| Entry::Image {
                    time: clock(*ts),
                    pixels: decode_image(*w, *h, data),
                    from: from.clone(),
                    w: *w,
                    h: *h,
                })
            }
            _ => None,
        }
    }

    /// Setter den endrede meldingen inn der den gamle står.
    fn update(&mut self, event: &Event) {
        let Some(new) = self.to_entry(event).filter(|e| e.id() > 0) else {
            return;
        };
        let id = new.id();
        let found = self.found.as_mut().map(|f| f.entries.iter_mut());
        for old in self
            .entries
            .iter_mut()
            .chain(self.dm_entries.iter_mut())
            .chain(found.into_iter().flatten())
            .filter(|e| e.id() == id)
        {
            let mut new = new.clone();
            // Kan vi ikke dekryptere på nytt, beholder vi teksten vi hadde.
            if let (
                Entry::Private {
                    text,
                    encrypted: true,
                    ..
                },
                Entry::Private {
                    text: had,
                    extra: was,
                    ..
                },
            ) = (&mut new, &*old)
                && text.starts_with("🔒 (")
                && !was.edited
            {
                text.clone_from(had);
            }
            *old = new;
        }
        self.follow.set(self.selected.is_some());
    }

    fn delete(&mut self, id: u64) {
        if id == 0 {
            return;
        }
        self.entries.retain(|e| e.id() != id);
        self.dm_entries.retain(|e| e.id() != id);
        if let Some(f) = &mut self.found {
            f.entries.retain(|e| e.id() != id);
        }
        if self.selected.as_ref().is_some_and(|s| s.id == id) {
            self.selected = None;
        }
        if self.draft.as_ref().is_some_and(|d| d.id() == id) {
            self.reset_selection();
            self.system("Meldingen du holdt på med, ble slettet.");
        }
    }

    /// `live` er `false` for historikk: den skal ikke pipe.
    pub fn on_event(&mut self, event: Event, live: bool) -> Effect {
        let mut effect = Effect::default();
        let me = self.my_name().map(str::to_owned);
        match event {
            Event::Me { profile, room } => {
                let first = self.me.is_none();
                self.me = Some(profile);
                if room != self.room {
                    self.room = room;
                    self.reset_selection();
                    self.found = None;
                    self.more = false;
                    self.game_cursor = 4;
                }
                if first {
                    self.system("Skriv /hjelp for kommandoer. Tab fullfører, /tema bytter farger.");
                }
            }
            event @ (Event::Chat { .. }
            | Event::Action { .. }
            | Event::System { .. }
            | Event::Image { .. }) => {
                if let Event::Chat { from, .. } = &event {
                    self.typing.remove(&from.name);
                }
                if let Some(entry) = self.to_entry(&event) {
                    effect.notify = live && matches!(entry, Entry::Chat { mention: true, .. });
                    self.push(entry);
                }
            }
            Event::Private {
                ref from, ref to, ..
            } => {
                let mine = me.as_deref() == Some(from.name.as_str());
                effect.notify = live && !mine;
                let peer = if mine { to.clone() } else { from.name.clone() };
                if let Some(entry) = self.to_entry(&event) {
                    // I en åpen samtale havner meldingen der; ellers i rommet som et varsel.
                    if self
                        .view
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(&peer))
                    {
                        self.dm_entries.push(entry);
                        self.follow.set(self.selected.is_some());
                        effect.notify = false;
                    } else {
                        self.push(entry);
                    }
                }
            }
            Event::Update { event } => self.update(&event),
            Event::Deleted { id } => self.delete(id),
            Event::Older { events, more } => {
                self.loading_older = false;
                self.limit = (self.limit + events.len()).min(MAX_OLDER);
                self.more = more && self.limit < MAX_OLDER;
                let older: Vec<Entry> = events.iter().filter_map(|e| self.to_entry(e)).collect();
                self.entries.splice(0..0, older);
                if self.entries.len() > self.limit {
                    self.entries.drain(..self.entries.len() - self.limit);
                }
                self.follow.set(self.selected.is_some());
            }
            Event::RoomDetails(d) => {
                for text in d.lines() {
                    let ts = rust_chat::protocol::now();
                    self.on_event(Event::System { text, ts }, live);
                }
            }
            Event::Found { title, events } => {
                let entries = events.iter().filter_map(|e| self.to_entry(e)).collect();
                self.selected = None;
                self.found = Some(Found {
                    title,
                    entries,
                    scroll: 0,
                });
            }
            Event::Ticket { ticket, tag } => effect.ticket = Some((tag, ticket)),
            Event::Users { users } => self.users = users,
            Event::Rooms { rooms } => self.rooms = rooms,
            Event::History { events } => {
                self.entries.clear();
                self.scroll = 0;
                self.reset_selection();
                self.found = None;
                self.limit = MAX_ENTRIES;
                self.loading_older = false;
                self.more = events.len() >= PAGE;
                let had_history = !events.is_empty();
                for e in events {
                    self.on_event(e, false);
                }
                if had_history {
                    self.system(format!("── tidligere i #{} ──", self.room));
                }
            }
            Event::Typing { name } => {
                self.typing.insert(name, Instant::now());
            }
            Event::Game { game } => self.game = game,
            Event::Kicked { reason, .. } => self.system(&reason),
            // Dette finnes bare i appen.
            Event::Assets { .. }
            | Event::Board { .. }
            | Event::Blocked { .. }
            | Event::Voice { .. }
            | Event::VoiceEnded { .. }
            | Event::Audio { .. }
            | Event::Activity { .. }
            | Event::Unread { .. }
            | Event::Screens { .. }
            | Event::Screen { .. } => {}
            Event::Canvas { cells } => {
                self.canvas = cells.bytes().map(|b| b.saturating_sub(b'0')).collect();
                self.canvas.resize(CANVAS_W * CANVAS_H, 0);
            }
            Event::Key { name, key } => {
                if let Some(key) = e2e::parse_key(&key) {
                    self.keys.insert(name.clone(), key);
                    effect.key_for = Some(name);
                }
            }
            Event::LoggedIn {
                name,
                token,
                device,
                ..
            } => {
                effect.device = device.map(|d| (name.clone(), d));
                self.logged_in = Some(name);
                if token.is_some() {
                    effect.login = Some(token);
                }
            }
            Event::LoggedOut => {
                self.logged_in = None;
                self.conversations.clear();
                self.close_view();
                effect.login = Some(None);
            }
            Event::Conversations { list } => self.conversations = list,
            Event::Dms { with, events } => {
                self.view = Some(with.clone());
                self.reset_selection();
                self.found = None;
                self.dm_entries.clear();
                self.scroll = 0;
                for e in events {
                    self.on_event(e, false);
                }
                if self.dm_entries.is_empty() {
                    self.dm_entries.push(Entry::System {
                        time: now(),
                        text: format!(
                            "Dette er starten på samtalen med {with}. Bare dere to ser den."
                        ),
                    });
                }
            }
            Event::Card {
                name,
                card,
                registered,
                online,
                ..
            } => {
                if self
                    .want_card
                    .as_deref()
                    .is_some_and(|w| w.eq_ignore_ascii_case(&name))
                {
                    self.want_card = None;
                    let avatar = if card.avatar.is_empty() {
                        String::new()
                    } else {
                        format!("{} ", card.avatar)
                    };
                    let dot = if online { " ● pålogget" } else { "" };
                    self.system(format!("── {avatar}{name}{dot} ──"));
                    if !card.status.is_empty() {
                        self.system(format!("Status: {}", card.status));
                    }
                    if !card.bio.is_empty() {
                        self.system(card.bio);
                    }
                    if !card.banner.is_empty() || !card.effect.is_empty() {
                        self.system(format!(
                            "Banner: {} · effekt: {} (se det i skrivebordsappen)",
                            or_dash(&card.banner),
                            or_dash(&card.effect)
                        ));
                    }
                    if !registered {
                        self.system("Gjest uten konto.");
                    }
                }
            }
            Event::Friends {
                friends,
                incoming,
                outgoing,
            } => {
                // En ny venneforespørsel piper.
                effect.notify = live && incoming.iter().any(|n| !self.incoming.contains(n));
                if std::mem::take(&mut self.want_friends) {
                    let list: Vec<String> = friends
                        .iter()
                        .map(|f| format!("{}{}", f.name, if f.online { " ●" } else { "" }))
                        .collect();
                    if list.is_empty() {
                        self.system("Ingen venner ennå. Legg til med /venn <navn>.");
                    } else {
                        self.system(format!("Venner: {}", list.join(", ")));
                    }
                    if !incoming.is_empty() {
                        self.system(format!(
                            "Vil bli venn med deg: {} (godta med /venn <navn>)",
                            incoming.join(", ")
                        ));
                    }
                    if !outgoing.is_empty() {
                        self.system(format!("Venter på svar fra: {}", outgoing.join(", ")));
                    }
                }
                self.friends = friends;
                self.incoming = incoming;
            }
            Event::Pixel { x, y, c } => {
                if let Some(cell) = self.canvas.get_mut(y as usize * CANVAS_W + x as usize) {
                    *cell = c;
                }
            }
            // Terminalklienten ber ikke om kvitteringer.
            Event::Receipts | Event::Receipt { .. } => {}
        }
        if effect.notify {
            self.unseen += 1;
        }
        effect
    }

    /// Flytter markøren på brettet med piltastene.
    pub fn move_game_cursor(&mut self, dx: i32, dy: i32) {
        let x = (self.game_cursor % 3) as i32 + dx;
        let y = (self.game_cursor / 3) as i32 + dy;
        self.game_cursor = (y.clamp(0, 2) * 3 + x.clamp(0, 2)) as usize;
    }

    // ── Inndatafeltet ──────────────────────────────────────────────

    /// Tar ut linjen som skal sendes og husker den i historikken.
    pub fn take_input(&mut self) -> String {
        let text = std::mem::take(&mut self.input).trim().to_string();
        self.tab = None;
        self.history_pos = None;
        // Passord skal aldri ligge i historikken.
        let secret = text.starts_with("/logginn ") || text.starts_with("/registrer ");
        if !text.is_empty() && !secret && self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        self.unseen = 0;
        text
    }

    /// Kommandoene som vises i menyen akkurat nå.
    pub fn menu(&self) -> Vec<&'static rust_chat::commands::Cmd> {
        if self.menu_closed {
            return Vec::new();
        }
        rust_chat::commands::matching(&self.input)
    }

    pub fn menu_step(&mut self, down: bool) {
        let n = self.menu().len();
        if n > 0 {
            self.menu_index = if down {
                (self.menu_index + 1) % n
            } else {
                (self.menu_index + n - 1) % n
            };
        }
    }

    /// Den valgte kommandoen i menyen, hvis menyen er åpen.
    pub fn menu_choice(&self) -> Option<&'static rust_chat::commands::Cmd> {
        let menu = self.menu();
        menu.get(self.menu_index.min(menu.len().saturating_sub(1)))
            .copied()
    }

    pub fn type_char(&mut self, c: char) {
        self.tab = None;
        self.menu_index = 0;
        self.menu_closed = false;
        self.input.push(c);
    }

    pub fn backspace(&mut self) {
        self.tab = None;
        self.menu_index = 0;
        self.menu_closed = false;
        self.input.pop();
    }

    /// Pil opp og ned blar i det du har skrevet før.
    pub fn history_step(&mut self, up: bool) {
        if self.history.is_empty() {
            return;
        }
        let pos = match (self.history_pos, up) {
            (None, true) => Some(self.history.len() - 1),
            (None, false) => None,
            (Some(p), true) => Some(p.saturating_sub(1)),
            (Some(p), false) if p + 1 < self.history.len() => Some(p + 1),
            (Some(_), false) => None,
        };
        self.history_pos = pos;
        self.input = pos.map_or_else(String::new, |p| self.history[p].clone());
    }

    /// Tab fullfører kommandoer, navn, `@navn` og `#rom`. Trykk igjen for neste treff.
    pub fn complete(&mut self) {
        if let Some(tab) = &mut self.tab {
            tab.index = (tab.index + 1) % tab.matches.len();
            self.input = format!("{}{}", tab.before, tab.matches[tab.index]);
            return;
        }
        let split = self.input.rfind(' ').map_or(0, |i| i + 1);
        let (before, word) = self.input.split_at(split);
        let word_lower = word.to_lowercase();
        let candidates: Vec<String> = if before.is_empty() && word.starts_with('/') {
            rust_chat::commands::ALL
                .iter()
                .map(|c| format!("{} ", c.name))
                .collect()
        } else if word.starts_with('@') {
            self.users.iter().map(|u| format!("@{} ", u.name)).collect()
        } else if word.starts_with('#') {
            self.rooms.iter().map(|r| format!("#{} ", r.name)).collect()
        } else {
            self.users.iter().map(|u| format!("{} ", u.name)).collect()
        };
        let me = self.my_name().unwrap_or_default();
        let matches: Vec<String> = candidates
            .into_iter()
            .filter(|c| {
                c.to_lowercase().starts_with(&word_lower) && c.trim().trim_start_matches('@') != me
            })
            .collect();
        if matches.is_empty() {
            return;
        }
        let before = before.to_string();
        self.input = format!("{before}{}", matches[0]);
        if matches.len() > 1 {
            self.tab = Some(TabState {
                before,
                matches,
                index: 0,
            });
        }
    }
}

fn or_dash(s: &str) -> &str {
    if s.is_empty() { "–" } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_chat::protocol::now as ts;

    fn p(name: &str) -> Profile {
        Profile {
            name: name.into(),
            color: "blå".into(),
        }
    }

    fn app() -> App {
        let mut app = App::new("test".into());
        app.on_event(
            Event::Me {
                profile: p("even"),
                room: "lobby".into(),
            },
            true,
        );
        app.on_event(
            Event::Users {
                users: vec![p("even"), p("kari"), p("karl")],
            },
            true,
        );
        app
    }

    #[test]
    fn mention_notifies_but_history_does_not() {
        let mut app = app();
        let hi = Event::Chat {
            from: p("kari"),
            text: "hei @even".into(),
            ts: ts(),
            extra: Default::default(),
        };
        assert!(app.on_event(hi.clone(), true).notify);
        assert!(
            !app.on_event(Event::History { events: vec![hi] }, true)
                .notify
        );
        assert!(matches!(app.entries[0], Entry::Chat { mention: true, .. }));
    }

    #[test]
    fn tab_completes_commands_and_names() {
        let mut app = app();
        app.input = "/ni".into();
        app.complete();
        assert_eq!(app.input, "/nick ");
        app.input = "hei @ka".into();
        app.complete();
        assert_eq!(app.input, "hei @kari ");
        app.complete();
        assert_eq!(app.input, "hei @karl ");
    }

    #[test]
    fn input_history() {
        let mut app = app();
        for t in ["en", "to"] {
            app.input = t.into();
            app.take_input();
        }
        app.history_step(true);
        assert_eq!(app.input, "to");
        app.history_step(true);
        assert_eq!(app.input, "en");
        app.history_step(false);
        app.history_step(false);
        assert_eq!(app.input, "");
    }

    #[test]
    fn warns_about_old_server() {
        let mut app = App::new("test".into());
        app.on_server_line("\x1b[2m* Ukjent kommando /json. Skriv /hjelp.\x1b[0m");
        assert!(
            matches!(&app.entries[0], Entry::System { text, .. } if text.contains("eldre versjon"))
        );
    }

    #[test]
    fn pixels_and_typing() {
        let mut app = app();
        app.on_event(Event::Pixel { x: 2, y: 1, c: 5 }, true);
        assert_eq!(app.canvas[CANVAS_W + 2], 5);
        app.on_event(
            Event::Typing {
                name: "kari".into(),
            },
            true,
        );
        app.on_event(
            Event::Typing {
                name: "even".into(),
            },
            true,
        );
        assert_eq!(app.typing_now(), ["kari"]);
    }
}
