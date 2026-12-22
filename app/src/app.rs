//! Vinduet, i «terminal-noir»: statuslinje øverst, hurtigtaster nederst, og
//! paneler med rammer der tittelen står i kanten. Ctrl+K åpner en
//! kommandopalett som hopper til rom, samtaler og handlinger.
//!
//! egui tegner hele vinduet på nytt hver gang noe skjer (immediate mode), men
//! bare da: uten input eller nye meldinger står appen stille og bruker ~0 % CPU.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use eframe::egui::{
    self, Align, Color32, Id, Key, KeyboardShortcut, Layout, Margin, Modifiers, Rect, RichText,
    Sense, Stroke, TextureHandle, UiBuilder, pos2, vec2,
};
use rust_chat::net::{DEFAULT_ADDR, LOCAL_SERVER, PUBLIC_SERVER, with_port};
use rust_chat::protocol::{BANNERS, Card, EFFECTS, FRAMES, NAME_STYLES, TYPING_STYLES};
use rust_chat::{commands, config};

use crate::card::{self, CardInfo};
use crate::messages;
use crate::net::{Net, NetMsg};
use crate::screen::{self, Picker, Share, Viewer};
use crate::sound::{self, Sound};
use crate::state::{Chat, Kind, View, lower};
use crate::theme::{self, mono, p};
use crate::update::Updates;
use crate::varsel;
use crate::voice::Voice;

mod attach;
mod bars;
mod calls;
mod chat;
mod comfort;
mod editor;
#[cfg(test)]
mod forlop;
mod friends;
mod gallery;
mod input;
mod login;
mod notes;
pub(crate) mod outbox;
mod palette;
mod rooms;
mod settings;
mod shot;
mod sidebar;
mod social;
mod widgets;
#[cfg(test)]
mod ytelse;

use bars::friendly_error;
use chat::typing_mark;
use comfort::Comfort;
pub use comfort::{MIN_WINDOW, size_from};
use notes::in_use;
use rooms::too_old;
use widgets::*;
pub use widgets::{remembers_window, testing};

#[derive(PartialEq, Eq, Clone, Copy)]
enum Screen {
    Login,
    Main,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Auth {
    Login,
    Register,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum FriendsTab {
    Online,
    All,
    Pending,
    Add,
}

/// Utkast i profilredigeringen.
struct Editor {
    card: Card,
    color: String,
    original: Card,
    original_color: String,
    /// Valgt fane: 0 utseende, 1 farger, 2 banner, 3 tekst.
    tab: usize,
}

/// Et forslag over inndatafeltet.
struct Suggestion {
    /// Hele teksten feltet får når forslaget velges.
    insert: String,
    label: String,
    hint: String,
    /// Kjøres med en gang når det velges med Enter.
    run: bool,
}

/// Kommandoer som bare finnes i appen.
const APP_COMMANDS: [(&str, &str, &str); 10] = [
    ("/innstillinger", "", "tema, lyd, varsler og oppdateringer"),
    ("/oppdatering", "[av|på]", "se etter ny versjon av appen"),
    (
        "/varsler",
        "<alle|nevninger|av>",
        "når du får varsel fra systemet",
    ),
    ("/fil", "", "del en fil (eller dra den inn i vinduet)"),
    ("/emojier", "", "emojier, klistremerker og lydtavle"),
    ("/ikon", "<farge>", "bytt appikon"),
    ("/lyd", "<0-100|av|på>", "volumet på varsler og lyder"),
    ("/crt", "", "slå skannlinjene av eller på"),
    ("/demp", "", "demp eller slå på mikrofonen i talen"),
    ("/fosfor", "<farge>", "bytt fosforfarge (navn eller #hex)"),
];

/// Kommandopaletten (Ctrl+K).
#[derive(Default)]
struct Palette {
    query: String,
    selected: usize,
}

/// Et valg i kommandopaletten.
struct Item {
    /// `#`, `@` eller `>`.
    kind: char,
    label: String,
    hint: String,
    action: Action,
}

#[derive(Clone)]
enum Action {
    Room(String),
    Dm(String),
    Friends,
    Profile,
    Phosphor(&'static str),
    Crt,
    Settings,
    Help,
    Mute,
    Share,
    Logout,
}

/// Så lenge venter vi på et rom. Et nei kommer bare som tekst.
const JOIN_WAIT: Duration = Duration::from_secs(3);

/// Serverens hilsen til en bruker som nettopp er laget.
fn greeting(text: &str) -> bool {
    text.starts_with("Velkommen, ")
}

/// En delt skjerm vi har åpnet.
struct Watching {
    name: String,
    /// Fyller hele midten i stedet for å dele plassen med chatten.
    big: bool,
    /// Fyller hele skjermen.
    full: bool,
    /// 1 er tilpasset flaten, større er forstørret.
    zoom: f32,
    /// Punktet i bildet (0–1) som vises midt på flaten.
    center: egui::Vec2,
    since: f64,
    version: u64,
    texture: Option<TextureHandle>,
}

pub struct ChatApp {
    net: Net,
    voice: Voice,
    /// Venter på at lydkortet starter før vi sier fra til serveren.
    voice_starting: bool,
    /// Når vi ble med i talekanalen (sekunder).
    voice_joined: Option<f64>,
    viewer: Viewer,
    /// Skjermen vi ser på: hvem, og bildet slik det sist ble tegnet.
    watching: Option<Watching>,
    /// Vi deler skjermen: fangsten, og når den startet (sekunder).
    share: Option<(Share, f64)>,
    /// Velg skjerm og bekreft før delingen starter.
    share_picker: Option<(Picker, HashMap<screen::Target, TextureHandle>)>,
    /// Vinduet skal inn i eller ut av fullskjerm (settes der vi ikke har `ctx`).
    fullscreen: Option<bool>,
    /// Rommet og visningen vi skal tilbake til etter et brudd.
    resume: Option<(String, View)>,
    chat: Chat,
    screen: Screen,
    server: String,
    connected: bool,
    connecting: bool,
    /// Serveren den åpne (eller pågående) tilkoblingen går til.
    connected_to: String,
    label: String,
    /// Feil eller info på innloggingssiden.
    notice: Option<String>,
    /// Serveren har fått ny identitet (adresse, fingeravtrykk). Ingen automatisk ny tilkobling.
    identity_changed: Option<(String, String)>,
    /// Linje som sendes når tilkoblingen er oppe (`/token`, `/logginn` …).
    pending_auth: Option<String>,
    /// Enhetsnøkkelen som sendes før innloggingen.
    device: Option<String>,
    quality: screen::Quality,
    waiting_login: bool,
    /// Serveren er eldre enn v0.4.0 og har ikke venner og profilkort.
    old_server: bool,
    updates: Updates,
    /// Svaret på «sjekk nå» i innstillingene.
    update_note: Option<String>,
    settings: bool,
    /// Står innstillingene på fanen «tale»?
    settings_voice: bool,
    /// Hjelpevinduet er åpent, med dette søket.
    help: Option<String>,
    /// Koble til igjen automatisk hvis forbindelsen faller.
    reconnect: bool,
    /// Hvorfor siste tilkobling feilet. Står til vi er koblet til igjen,
    /// så hovedvinduet kan si hva som er galt mens det prøver på nytt.
    last_error: Option<String>,
    last_attempt: f64,

    auth: Auth,
    name: String,
    password: String,
    /// Når innloggingsskjermen ble vist første gang (for oppstartsteksten).
    boot: Option<f64>,

    input: String,
    last_typing: f64,
    outbox: outbox::Outbox,
    /// Spør hva som skal skje med det usendte før man logges ut.
    confirm_logout: bool,
    social: social::Social,
    /// Tiden i dette bildet (sekunder).
    now: f64,
    /// Når `now` ble lest. Skjult vindu har ingen egen klokke, så da regner vi videre herfra.
    now_at: std::time::Instant,
    /// Skal appen avsluttes på ordentlig når vinduet lukkes?
    quitting: bool,
    was_focused: bool,
    /// Profilredigeringen vil ha et bilde: `true` er banner, `false` avatar.
    editor_pick: Option<bool>,
    show_card: Option<String>,
    room_window: Option<rooms::RoomWindow>,
    code_window: Option<rooms::CodeWindow>,
    editor: Option<Editor>,
    palette: Option<Palette>,
    /// Valgt linje i forslagslista over inndatafeltet.
    suggest_sel: usize,
    /// Forslagslista er lukket med Esc for akkurat denne teksten.
    suggest_closed: Option<String>,
    /// Det du har sendt, for pil opp/ned.
    history: Vec<String>,
    history_pos: Option<usize>,
    /// Det man har sendt i de andre rommene og samtalene, så en privat
    /// melding aldri kan blas fram et annet sted.
    histories: HashMap<String, Vec<String>>,
    /// Det som sto i feltet da man begynte å bla i `history`.
    unsent: String,
    friends_tab: FriendsTab,
    add_friend: String,
    focus_input: bool,
    /// Testpekeren: hendelser som legges inn i neste bilde.
    fake_input: Vec<egui::Event>,
    comfort: Comfort,
    /// Utviklerhjelp: `RUST_CHAT_SHOT=fil.png` tar et skjermbilde og avslutter.
    /// `RUST_CHAT_SHOT_VIEW` velger hva som vises (se [`ChatApp::screenshot`]).
    shot: Option<(String, String, f64)>,
}

impl ChatApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        if let Some(name) = config::setting("fosfor") {
            theme::set_palette(&name);
        }
        theme::set_crt(config::setting("crt").as_deref() != Some("av"));
        theme::fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx);
        // egui sin egen forstørrelse lagres ikke, så vi styrer den selv.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        varsel::start(&cc.egui_ctx);
        let voice = Voice::new();
        let viewer = Viewer::default();
        let net = Net::start(cc.egui_ctx.clone(), voice.clone(), viewer.clone());
        voice.set_net(net.sender());
        let gains: HashMap<String, f32> = config::setting("stemmer")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        for (name, gain) in &gains {
            voice.set_gain(name, *gain);
        }
        voice.load_settings();
        let server = config::last_server().unwrap_or_else(|| DEFAULT_ADDR.to_string());
        let mut app = Self {
            net,
            voice,
            voice_starting: false,
            voice_joined: None,
            viewer,
            watching: None,
            share: None,
            share_picker: None,
            fullscreen: None,
            resume: None,
            chat: Chat {
                identity: Some(config::identity()),
                ..Default::default()
            },
            screen: Screen::Login,
            server,
            connected: false,
            connecting: false,
            connected_to: String::new(),
            label: String::new(),
            notice: None,
            identity_changed: None,
            pending_auth: None,
            device: None,
            quality: screen::Quality::Sharp,
            waiting_login: false,
            old_server: false,
            updates: Updates::start(&cc.egui_ctx),
            update_note: None,
            settings: false,
            settings_voice: false,
            help: None,
            reconnect: false,
            last_error: None,
            last_attempt: 0.0,
            auth: Auth::Login,
            name: String::new(),
            password: String::new(),
            boot: None,
            input: String::new(),
            last_typing: 0.0,
            outbox: outbox::Outbox::open(config::file("utboks.json")),
            confirm_logout: false,
            social: Default::default(),
            now: 0.0,
            now_at: std::time::Instant::now(),
            quitting: false,
            was_focused: true,
            editor_pick: None,
            show_card: None,
            room_window: None,
            code_window: None,
            editor: None,
            palette: None,
            suggest_sel: 0,
            suggest_closed: None,
            history: Vec::new(),
            history_pos: None,
            histories: HashMap::new(),
            unsent: String::new(),
            friends_tab: FriendsTab::Online,
            add_friend: String::new(),
            focus_input: true,
            fake_input: Vec::new(),
            comfort: Comfort::load(),
            shot: std::env::var("RUST_CHAT_SHOT").ok().map(|p| {
                (
                    p,
                    std::env::var("RUST_CHAT_SHOT_VIEW").unwrap_or_default(),
                    2.5,
                )
            }),
        };
        // Husker vi en innlogging for serveren, går vi rett inn. Ellers kobler vi
        // ikke til før man logger inn: serveren viser hver tilkobling som en gjest.
        if let Some(token) = config::token(&app.server) {
            app.pending_auth = Some(format!("/token {token}"));
            app.screen = Screen::Main;
            app.reconnect = true;
            app.start_connect();
        }
        app
    }

    /// Leser alt nettverkstråden har sendt siden sist.
    fn poll(&mut self, ctx: &egui::Context) {
        let away = !in_use(ctx);
        if away && !self.chat.away {
            // Det forrige er sett; neste strek går der man slipper nå.
            let place = self.chat.place(&self.chat.view);
            self.chat.new_from.remove(&place);
        }
        self.chat.away = away;
        let now = self.now + self.now_at.elapsed().as_secs_f64();
        let mut notify = false;
        self.answer_notes(ctx);
        if let Some(line) = self.updates.poll() {
            if self.settings {
                self.update_note = Some(line);
            } else {
                self.chat.system(line);
            }
        }
        while let Ok(msg) = self.net.rx.try_recv() {
            match msg {
                NetMsg::Connected(label) => {
                    self.old_server = false;
                    self.last_error = None;
                    // Det man valgte å se på mens man var frakoblet, gjelder.
                    if let Some((_, view)) = &mut self.resume {
                        view.clone_from(&self.chat.view);
                    }
                    // Nytt øyeblikksbilde er på vei; det gamle stod bare til nå.
                    self.chat.reset();
                    self.chat.muted = muted_rooms(&self.server);
                    self.chat.pinned_rooms = rooms::pinned_rooms(&self.server);
                    if self.resume.is_some() {
                        sound::play(Sound::Online);
                    }
                    self.connected = true;
                    self.connecting = false;
                    crate::media::set_server(&label);
                    self.label = label;
                    config::set_last_server(&self.server);
                    if let Some(id) = &self.chat.identity {
                        self.net.send(format!("/key {}", id.public_b64()));
                    }
                    // Bli i talen når vi bytter rom.
                    self.net.send("/talefast");
                    if let Some(auth) = self.pending_auth.take() {
                        if let Some(d) = self.device.take() {
                            self.net.send(format!("/enhet {d}"));
                        }
                        self.net.send(auth);
                    } else if self.screen == Screen::Main {
                        self.resume_room(); // gjest
                    }
                    // Etter innloggingen, så en eldre server også har fått den.
                    self.net.send("/kvittering");
                }
                NetMsg::Disconnected(reason) => {
                    if self.voice.is_active() {
                        self.voice.stop();
                    }
                    self.voice_joined = None;
                    self.stop_share(false);
                    self.close_screen(false);
                    self.outbox.disconnected();
                    let was_connected = self.connected;
                    self.connected = false;
                    self.connecting = false;
                    self.last_attempt = now;
                    if !reason.is_empty() {
                        self.notice = Some(friendly_error(&reason));
                        self.last_error = Some(reason.clone());
                    }
                    if self.screen == Screen::Main && self.reconnect {
                        if was_connected && self.resume.is_none() {
                            sound::play(Sound::Offline);
                            self.resume = Some((self.chat.room.clone(), self.chat.view.clone()));
                        }
                        self.chat.offline();
                        if let Some(t) = config::token(&self.server) {
                            self.pending_auth = Some(format!("/token {t}"));
                        }
                    } else {
                        self.chat.reset();
                        self.screen = Screen::Login;
                        // Tom grunn betyr at vi koblet fra med vilje for å koble til på nytt.
                        if !reason.is_empty() {
                            self.waiting_login = false;
                        }
                    }
                }
                NetMsg::IdentityChanged {
                    addr,
                    fingerprint,
                    text,
                } => {
                    self.connected = false;
                    self.connecting = false;
                    self.last_attempt = now;
                    self.notice = Some(text.clone());
                    self.last_error = Some(text);
                    if self.screen == Screen::Main && self.reconnect {
                        self.chat.offline();
                        if let Some(t) = config::token(&self.server) {
                            self.pending_auth = Some(format!("/token {t}"));
                        }
                    } else {
                        self.chat.reset();
                        self.screen = Screen::Login;
                        self.waiting_login = false;
                    }
                    self.identity_changed = Some((addr, fingerprint));
                }
                NetMsg::Event(ev) => {
                    let ev = *ev;
                    // En eldre server kjenner ikke `/kort`: slutt å spørre og si fra.
                    if let rust_chat::Event::System { text, .. } = &ev
                        && text.starts_with("Ukjent kommando /kort")
                    {
                        self.old_server = true;
                        continue;
                    }
                    // Nei til en opplasting hører til filen, ikke til chatten.
                    if let rust_chat::Event::System { text, .. } = &ev
                        && self.upload_refused(text)
                    {
                        continue;
                    }
                    if self.take_receipt(&ev) {
                        continue;
                    }
                    // Kommandoer en eldre server ikke har: si hva som er galt.
                    let ev = match ev {
                        rust_chat::Event::System { text, ts } => rust_chat::Event::System {
                            text: too_old(&text).unwrap_or(text),
                            ts,
                        },
                        ev => ev,
                    };
                    // Romvinduet sier det selv, så det trengs ikke i chatten også.
                    if let rust_chat::Event::System { text, .. } = &ev
                        && self.room_window.is_some()
                        && *text == rooms::old_server()
                    {
                        self.chat.last_system = Some(text.clone());
                        continue;
                    }
                    // En server uten uleste per rom eller tale på tvers svarer slik;
                    // det går fint uten.
                    if let rust_chat::Event::System { text, .. } = &ev
                        && (text.starts_with("Ukjent kommando /uleste")
                            || text.starts_with("Ukjent kommando /talefast"))
                    {
                        continue;
                    }
                    let logged_in = matches!(ev, rust_chat::Event::LoggedIn { .. });
                    let is_system = matches!(ev, rust_chat::Event::System { .. });
                    let effect = self.chat.on_event(ev, now);
                    notify |= effect.notify;
                    if let Some((tag, ticket)) = effect.ticket {
                        self.on_ticket(ctx, &tag, ticket);
                    }
                    if let Some(file) = effect.board
                        && !self.voice.is_deafened()
                    {
                        crate::media::play(&file);
                    }
                    if let Some((account, device)) = effect.device {
                        config::set_device(&self.server, &account, &device);
                    }
                    if let Some((reason, again)) = effect.kicked {
                        sound::play(Sound::Error);
                        if self.outbox.fail_room(&self.chat.room, &reason) {
                            self.chat.system(format!(
                                "Ikke sendt: {reason} Det du skrev er tatt vare på."
                            ));
                        }
                        self.resume = None;
                        if again {
                            // Bare ut av rommet: koble til igjen, men i lobbyen.
                            self.chat.room.clear();
                            self.chat.view = View::Room;
                        } else {
                            self.reconnect = false;
                            self.screen = Screen::Login;
                            self.net.disconnect();
                        }
                        self.notice = Some(reason.clone());
                        self.last_error = Some(reason);
                        continue;
                    }
                    let focused = in_use(ctx);
                    if let Some(note) = effect.note
                        && !focused
                        && self.screen == Screen::Main
                    {
                        self.show_note(&note);
                    }
                    for s in effect.sounds {
                        // Vanlige meldinger er stille når du allerede ser på dem.
                        if s != Sound::Message || !focused || self.chat.view != View::Room {
                            sound::play(s);
                        }
                    }
                    if logged_in && self.screen == Screen::Main {
                        self.resume_room();
                    }
                    // Etter at vi er tilbake i rommet, så det er der streken går.
                    if logged_in {
                        self.net.send("/uleste");
                    }
                    if let Some(token) = effect.token {
                        config::set_token(&self.server, token.as_deref());
                        if token.is_none() && self.chat.logged_in.is_none() {
                            // Utlogget eller utløpt nøkkel: tilbake til innloggingen.
                            self.reconnect = false;
                            self.resume = None;
                            self.screen = Screen::Login;
                            self.net.disconnect();
                        }
                    }
                    if self.chat.logged_in.is_some() && self.screen == Screen::Login {
                        // Ny bruker (ikke bare innlogging): vis velkomsten én gang.
                        self.comfort.welcome = self.auth == Auth::Register;
                        self.auth = Auth::Login;
                        self.waiting_login = false;
                        self.screen = Screen::Main;
                        self.reconnect = true;
                        sound::play(Sound::Login);
                        self.password.clear();
                        self.notice = None;
                        // Feilmeldinger fra innloggingsforsøkene hører ikke hjemme i chatten.
                        self.chat.messages.retain(|m| m.kind != Kind::System);
                    } else if self.waiting_login
                        && is_system
                        // Hilsenen til en ny bruker kommer før innloggingen, og er ingen feil.
                        && !self.chat.last_system.as_deref().is_some_and(greeting)
                    {
                        // Feil passord, opptatt navn osv.: vis feilen og slipp knappen.
                        self.notice = self.chat.last_system.clone();
                        sound::play(Sound::Error);
                        self.waiting_login = false;
                    }
                    // Etter opprydningen over, så linjen blir stående. Også når appen
                    // gikk rett inn med lagret nøkkel.
                    if logged_in && let Some(line) = self.outbox.restored_notice(&self.server) {
                        self.chat.system(line);
                    }
                }
            }
        }
        self.poll_media(ctx);
        self.flush_outbox();
        if self.outbox.busy() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        self.poll_voice(ctx, now);
        self.poll_screen(ctx, now);
        // Profilkort hentes først når vi er inne i chatten, og aldri fra en eldre server.
        if self.connected
            && self.screen == Screen::Main
            && !self.old_server
            && let Some(cmd) = self.chat.missing_cards()
        {
            self.net.send(cmd);
        }
        // Sies én gang; etterpå bare når man skriver /varsler.
        if varsel::denied()
            && self.screen == Screen::Main
            && !self.chat.messages.is_empty()
            && config::setting("varsler-tips").is_none()
        {
            config::set_setting("varsler-tips", "vist");
            self.chat.system(varsel::DENIED_HELP);
        }
        if notify && !in_use(ctx) {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
        if self.screen == Screen::Main
            && self.reconnect
            && !self.connected
            && !self.connecting
            && self.identity_changed.is_none()
        {
            if now - self.last_attempt > 3.0 {
                self.start_connect();
            } else {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        if !self.chat.typing_now(now).is_empty() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    /// Navnet slik brukeren skrev det, ut fra navn med små bokstaver.
    fn display_name(&self, key: &str) -> String {
        if let Some(c) = self.chat.cards.get(key) {
            return c.name.clone();
        }
        self.chat
            .dm_list()
            .into_iter()
            .find(|(n, _)| lower(n) == key)
            .map_or_else(|| key.to_string(), |(n, _)| n)
    }

    fn open_dm(&mut self, name: &str) {
        self.chat.view = View::Dm(lower(name));
        self.show_card = None;
        self.focus_input = true;
        if self.chat.logged_in.is_some() {
            self.net.send(format!("/dm {name}"));
        }
    }

    /// Tilbake til rommet og samtalen vi var i før forbindelsen falt.
    fn resume_room(&mut self) {
        let Some((room, view)) = self.resume.take() else {
            return;
        };
        if !room.is_empty() && room != rust_chat::hub::LOBBY {
            self.join_room(&room);
        }
        if let View::Dm(peer) = &view
            && self.chat.logged_in.is_some()
        {
            self.net.send(format!("/dm {peer}"));
        }
        self.chat.view = view;
    }

    /// Ber om å få komme til et rom.
    fn join_room(&mut self, room: &str) {
        let name = room.trim().trim_start_matches('#').to_lowercase();
        let going = self.chat.joining.as_ref().map(|(r, _)| r);
        if *going.unwrap_or(&self.chat.room) == name {
            return;
        }
        self.net.send(format!("/join {room}"));
        if self.connected {
            self.chat.joining = Some((name, std::time::Instant::now()));
        }
    }

    /// Kan det man sender til rommet, bare havne i det man ser? Nei mens vi er
    /// på vei til et annet, og etter et brudd til vi er tilbake der vi var.
    fn room_ready(&self) -> bool {
        !self.chat.room.is_empty()
            && !(self.connected && self.resume.is_some())
            && self
                .chat
                .joining
                .as_ref()
                .is_none_or(|(_, since)| since.elapsed() > JOIN_WAIT)
    }

    fn set_phosphor(&mut self, ctx: &egui::Context, name: &str) {
        if theme::set_palette(name) {
            theme::apply(ctx);
            config::set_setting("fosfor", &theme::setting_value());
        }
    }

    fn toggle_crt(&mut self) {
        theme::set_crt(!theme::crt());
        config::set_setting("crt", if theme::crt() { "på" } else { "av" });
    }

    fn main_ui(&mut self, ui: &mut egui::Ui) {
        let c = p();
        if self.old_server {
            egui::Panel::top("old-server")
                .show_separator_line(false)
                .frame(
                    egui::Frame::NONE
                        .fill(theme::alpha(c.hot, 40))
                        .inner_margin(Margin::symmetric(14, 5)),
                )
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(
                            "[!] serveren kjører en eldre versjon: venner og profilkort virker \
                             først når den startes på nytt (Start chat-server.command)",
                        )
                        .color(c.hot),
                    );
                });
        }
        if self.reconnect && !self.connected {
            self.offline_banner(ui);
        }
        // Fullskjerm: bare bildet, over alt annet.
        if self.watching.as_ref().is_some_and(|w| w.full) && self.chat.view == View::Room {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(c.bg))
                .show(ui, |ui| {
                    let rect = ui.max_rect();
                    self.screen_view(ui, rect);
                });
            return;
        }
        if self.share.is_some() {
            self.sharing_banner(ui);
        }
        self.hint_bar(ui);
        let big = self.watching.as_ref().is_some_and(|w| w.big) && self.chat.view == View::Room;
        if big {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(c.bg)
                        .inner_margin(Margin::symmetric(10, 12)),
                )
                .show(ui, |ui| {
                    let rect = ui.max_rect();
                    self.screen_view(ui, rect);
                });
            return;
        }
        self.sidebar(ui);
        // I små vinduer får chatten plassen til kolonnen på høyre side.
        let width = ui.ctx().content_rect().width();
        let game = self.chat.game.is_some();
        match self.chat.view.clone() {
            View::Room if comfort::members_width(width, game).is_some() => self.members(ui),
            View::Dm(peer) if comfort::profile_width(width).is_some() => self.dm_profile(ui, &peer),
            _ => {}
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(c.bg).inner_margin(Margin {
                left: 4,
                right: 4,
                top: 12,
                bottom: 8,
            }))
            .show(ui, |ui| match self.chat.view.clone() {
                View::Friends => {
                    // Et opptak vises ikke her, så det avsluttes og legges klart.
                    self.stop_recording(true);
                    self.friends_view(ui);
                }
                view => self.chat_view(ui, &view),
            });
    }

    fn modal_open(&self) -> bool {
        self.show_card.is_some()
            || self.room_window.is_some()
            || self.code_window.is_some()
            || self.confirm_logout
            || self.editor.is_some()
            || self.palette.is_some()
            || self.settings
            || self.help.is_some()
            || self.comfort.welcome
            || self.share_picker.is_some()
            || self.social_open()
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        self.comfort_keys(ctx);
        if self.screen != Screen::Main {
            return;
        }
        let k = |key| KeyboardShortcut::new(Modifiers::COMMAND, key);
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::K))) {
            self.palette = match self.palette {
                Some(_) => None,
                None => Some(Palette::default()),
            };
        }
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::Comma))) {
            self.settings = !self.settings;
        }
        if self.modal_open() {
            return;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::E))) {
            self.open_emojis();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::P))) {
            self.open_editor();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::F))) {
            self.chat.view = View::Friends;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::M))) && self.voice.is_active() {
            self.toggle_mute();
        }
    }

    fn modals(&mut self, ctx: &egui::Context) {
        if let Some(name) = self.show_card.clone() {
            let info = self.chat.card(&name, "");
            let info = if info.name.is_empty() {
                CardInfo {
                    name: name.clone(),
                    ..info
                }
            } else {
                info
            };
            let mine = name.eq_ignore_ascii_case(self.chat.my_name());
            let resp = egui::Modal::new(Id::unique("card"))
                .frame(egui::Frame::NONE.inner_margin(10))
                .backdrop_color(theme::backdrop())
                .show(ctx, |ui| {
                    ui.set_width(380.0);
                    if card::draw_card(ui, &info, 380.0) {
                        ui.ctx().request_repaint_after(Duration::from_millis(50));
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if mine {
                            if tbtn(ui, "rediger profil", true).clicked() {
                                self.show_card = None;
                                self.open_editor();
                            }
                        } else if tbtn(ui, "send melding", true).clicked() {
                            self.open_dm(&info.name);
                        }
                        self.friend_button(ui, &info.name);
                        if !mine && info.registered && self.chat.logged_in.is_some() {
                            let blocked = self.chat.blocked.contains(&lower(&info.name));
                            let (text, cmd) = if blocked {
                                ("opphev blokkering", "opphevblokk")
                            } else {
                                ("blokker", "blokker")
                            };
                            if tbtn(ui, text, false).clicked() {
                                self.net.send(format!("/{cmd} {}", info.name));
                            }
                        }
                    });
                });
            if resp.should_close() {
                self.show_card = None;
                self.focus_input = true;
            }
        }
        if self.editor.is_some() {
            self.editor_modal(ctx);
        }
        if self.palette.is_some() {
            self.palette_modal(ctx);
        }
        self.settings_modal(ctx);
        self.help_modal(ctx);
        self.share_modal(ctx);
        self.welcome_modal(ctx);
        self.social_modals(ctx);
        self.room_modals(ctx);
        self.logout_modal(ctx);
        if let Some(banner) = self.editor_pick.take() {
            self.pick_card_image(banner);
        }
    }
}

/// Dempede rom på denne serveren.
fn muted_rooms(server: &str) -> HashSet<String> {
    muted_all().remove(server).unwrap_or_default()
}

fn muted_all() -> HashMap<String, HashSet<String>> {
    config::setting("dempet")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

const AVATARS: [&str; 20] = [
    "😀", "😎", "🤖", "👾", "🦊", "🐱", "🐸", "🐼", "🦄", "🔥", "⚡", "🌙", "⭐", "🍕", "🎮", "🎧",
    "🚀", "💀", "👑", "🌈",
];

impl eframe::App for ChatApp {
    /// Kjører også når vinduet er skjult, så meldinger og varsler kommer fram.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().visible() != Some(false)) {
            let time = ctx.input(|i| i.time);
            // Ny tid bare når vinduet faktisk tegnes; ellers står den stille.
            if time > self.now {
                self.now = time;
                self.now_at = std::time::Instant::now();
            }
        }
        self.keep_running(ctx);
        self.push_to_talk(ctx);
        self.poll(ctx);
    }

    /// Forstørrelsen må lagres sammen med vinduet, ellers kommer det tilbake
    /// i feil størrelse.
    fn persist_egui_memory(&self) -> bool {
        remembers_window()
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        raw.events.append(&mut self.fake_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused {
            varsel::clear();
        }
        self.was_focused = focused;
        self.apply_text_size(&ctx);
        self.screenshot(&ctx);
        self.shortcuts(&ctx);
        self.status_bar(ui);
        self.update_banner(ui);
        if self.screen != Screen::Login {
            self.comfort.login_focused = false;
        }
        match self.screen {
            Screen::Login => {
                self.forget_drafts();
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(p().bg))
                    .show(ui, |ui| self.login_ui(ui));
            }
            Screen::Main => {
                // Bilder som dras inn i vinduet deles i chatten.
                let dropped: Vec<_> = ctx.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .map(|f| f.path().to_path_buf())
                        .collect()
                });
                if !dropped.is_empty() {
                    self.share_files(dropped);
                }
                let pasted = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::PasteImage(img) => Some(img.clone()),
                        _ => None,
                    })
                });
                if let Some(img) = pasted
                    && !self.modal_open()
                {
                    self.paste_image(&ctx, img);
                }
                self.main_ui(ui);
                self.modals(&ctx);
            }
        }
        // Skannlinjer gjør tekst på en delt skjerm og bilder uklare, så stor visning er ren.
        if !self.watching.as_ref().is_some_and(|w| w.big) && !self.social.viewing_image() {
            theme::crt_overlay(&ctx);
        }
    }
}
