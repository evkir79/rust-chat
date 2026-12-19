//! Vinduet, i «terminal-noir»: statuslinje øverst, hurtigtaster nederst, og
//! paneler med rammer der tittelen står i kanten. Ctrl+K åpner en
//! kommandopalett som hopper til rom, samtaler og handlinger.
//!
//! egui tegner hele vinduet på nytt hver gang noe skjer (immediate mode), men
//! bare da: uten input eller nye meldinger står appen stille og bruker ~0 % CPU.

use std::collections::HashMap;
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
use crate::screen::{self, Display, Share, Viewer};
use crate::sound::{self, Sound};
use crate::state::{Chat, Kind, View, lower};
use crate::theme::{self, mono, p};
use crate::varsel;
use crate::voice::Voice;

mod social;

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
const APP_COMMANDS: [(&str, &str, &str); 8] = [
    (
        "/varsler",
        "<alle|nevninger|av>",
        "når du får varsel fra systemet",
    ),
    ("/fil", "", "del en fil (eller dra den inn i vinduet)"),
    (
        "/emojier",
        "",
        "emojier, klistremerker og lydtavle (Ctrl+E)",
    ),
    ("/ikon", "<farge>", "bytt appikon"),
    ("/lyd", "<0-100|av|på>", "volumet på varsler og lyder"),
    ("/crt", "", "slå skannlinjene av eller på"),
    (
        "/demp",
        "",
        "demp eller slå på mikrofonen i talechatten (Ctrl+M)",
    ),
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
    Share,
    Logout,
}

/// En delt skjerm vi har åpnet.
struct Watching {
    name: String,
    /// Fyller hele midten i stedet for å dele plassen med chatten.
    big: bool,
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
    share_picker: Option<Vec<Display>>,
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
    editor: Option<Editor>,
    palette: Option<Palette>,
    /// Valgt linje i forslagslista over inndatafeltet.
    suggest_sel: usize,
    /// Forslagslista er lukket med Esc for akkurat denne teksten.
    suggest_closed: Option<String>,
    /// Det du har sendt, for pil opp/ned.
    history: Vec<String>,
    history_pos: Option<usize>,
    friends_tab: FriendsTab,
    add_friend: String,
    focus_input: bool,
    /// Utviklerhjelp: `RUST_CHAT_SHOT=fil.png` tar et skjermbilde og avslutter.
    /// `RUST_CHAT_SHOT_VIEW` velger hva som vises (se [`ChatApp::screenshot`]).
    /// Testpekeren: hendelser som legges inn i neste bilde.
    fake_input: Vec<egui::Event>,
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
            quality: screen::Quality::Balanced,
            waiting_login: false,
            old_server: false,
            reconnect: false,
            last_error: None,
            last_attempt: 0.0,
            auth: Auth::Login,
            name: String::new(),
            password: String::new(),
            boot: None,
            input: String::new(),
            last_typing: 0.0,
            social: Default::default(),
            now: 0.0,
            now_at: std::time::Instant::now(),
            quitting: false,
            was_focused: true,
            editor_pick: None,
            show_card: None,
            editor: None,
            palette: None,
            suggest_sel: 0,
            suggest_closed: None,
            history: Vec::new(),
            history_pos: None,
            friends_tab: FriendsTab::Online,
            add_friend: String::new(),
            focus_input: true,
            fake_input: Vec::new(),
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

    fn start_connect(&mut self) {
        self.server = with_port(&self.server);
        self.connected_to = self.server.clone();
        self.connecting = true;
        self.notice = None;
        self.identity_changed = None;
        self.net.connect(&self.server);
    }

    /// Stoler på den nye identiteten og kobler til på nytt.
    fn trust_new_identity(&mut self) {
        if let Some((addr, fingerprint)) = self.identity_changed.take() {
            rust_chat::net::trust(&addr, &fingerprint);
            self.start_connect();
        }
    }

    /// Leser alt nettverkstråden har sendt siden sist.
    fn poll(&mut self, ctx: &egui::Context) {
        let now = self.now + self.now_at.elapsed().as_secs_f64();
        let mut notify = false;
        self.answer_notes(ctx);
        while let Ok(msg) = self.net.rx.try_recv() {
            match msg {
                NetMsg::Connected(label) => {
                    self.old_server = false;
                    self.last_error = None;
                    // Nytt øyeblikksbilde er på vei; det gamle stod bare til nå.
                    self.chat.reset();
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
                    if let Some(auth) = self.pending_auth.take() {
                        if let Some(d) = self.device.take() {
                            self.net.send(format!("/enhet {d}"));
                        }
                        self.net.send(auth);
                    } else if self.screen == Screen::Main {
                        self.resume_room(); // gjest
                    }
                }
                NetMsg::Disconnected(reason) => {
                    if self.voice.is_active() {
                        self.voice.stop();
                    }
                    self.voice_joined = None;
                    self.stop_share(false);
                    self.close_screen(false);
                    let was_connected = self.connected;
                    self.connected = false;
                    self.connecting = false;
                    self.last_attempt = now;
                    if !reason.is_empty() {
                        self.notice = Some(friendly_error(&reason));
                        self.last_error = Some(reason.clone());
                    }
                    if self.screen == Screen::Main && self.reconnect {
                        if was_connected {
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
                    let logged_in = matches!(ev, rust_chat::Event::LoggedIn { .. });
                    let is_system = matches!(ev, rust_chat::Event::System { .. });
                    let effect = self.chat.on_event(ev, now);
                    notify |= effect.notify;
                    for line in effect.send {
                        self.net.send(line);
                    }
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
                        self.waiting_login = false;
                        self.screen = Screen::Main;
                        self.reconnect = true;
                        sound::play(Sound::Login);
                        self.password.clear();
                        self.notice = None;
                        // Feilmeldinger fra innloggingsforsøkene hører ikke hjemme i chatten.
                        self.chat.messages.retain(|m| m.kind != Kind::System);
                    } else if self.waiting_login && is_system {
                        // Feil passord, opptatt navn osv.: vis feilen og slipp knappen.
                        self.notice = self.chat.last_system.clone();
                        sound::play(Sound::Error);
                        self.waiting_login = false;
                    }
                }
            }
        }
        self.poll_media();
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

    fn send_input(&mut self, ctx: &egui::Context) {
        let text = self.input.trim().to_string();
        self.focus_input = true;
        self.history_pos = None;
        if !text.starts_with('/') && !text.is_empty() && !self.connected {
            // Behold teksten i feltet, så den kan sendes når vi er inne igjen.
            sound::play(Sound::Error);
            self.chat
                .system("Ikke koblet til. Meldingen står i feltet til forbindelsen er tilbake.");
            return;
        }
        self.input.clear();
        if text.is_empty() {
            return;
        }
        if self.history.last() != Some(&text) {
            self.history.push(text.clone());
            if self.history.len() > 100 {
                self.history.remove(0);
            }
        }
        let text = commands::emojify(&text);
        if text.starts_with('/') {
            self.run_command(ctx, &text.replace('\n', " "));
            return;
        }
        let text = text.replace('\n', &rust_chat::protocol::NEWLINE.to_string());
        if let Some(line) = self.draft_line(&text) {
            self.net.send(line);
            return;
        }
        match &self.chat.view {
            View::Dm(peer) => {
                let name = self.display_name(peer);
                self.net.send(format!("/msg {name} {text}"));
            }
            _ => self.net.send(text),
        }
    }

    /// Kommandoer appen tar seg av selv. Resten går til serveren.
    fn run_command(&mut self, ctx: &egui::Context, text: &str) {
        let (cmd, arg) = text.split_once(' ').unwrap_or((text, ""));
        let arg = arg.trim();
        match cmd.to_lowercase().as_str() {
            "/avslutt" | "/quit" | "/exit" => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            "/varsler" => match arg {
                "alle" | "nevninger" | "av" => {
                    config::set_setting("varsler", arg);
                    self.chat.system(format!("Varsler: {arg}."));
                    if arg != "av" && varsel::denied() {
                        self.chat.system(varsel::DENIED_HELP);
                    }
                }
                _ => self.chat.system(
                    "Skriv /varsler alle, nevninger (nevninger, private meldinger og venneforespørsler) eller av.",
                ),
            },
            "/hjelp" | "/help" => {
                for line in commands::help_lines() {
                    self.chat.system(line);
                }
                self.chat.system("I appen: Ctrl+K hopper hvor som helst, Ctrl+E åpner emojier, klistremerker og lydtavla. \
                     Dra filer inn i vinduet for å dele dem, hold pekeren over en melding for å svare \
                     eller reagere, og høyreklikk på personer og rom for flere valg. \
                     Shift+Enter gir ny linje.");
            }
            "/tema" | "/theme" | "/fosfor" => {
                let names: Vec<&str> = theme::PALETTES.iter().map(|p| p.name).collect();
                // Et navn, eller en hex-farge som gir en egen palett.
                if theme::hex(arg).is_some() || names.iter().any(|n| n.eq_ignore_ascii_case(arg)) {
                    self.set_phosphor(ctx, &arg.to_lowercase());
                    self.chat.system(format!("Tema: {}", theme::p().name));
                } else {
                    self.chat.system(format!("Velg et tema: /tema <{}|#hex>", names.join(", ")));
                }
            }
            "/tale" | "/voice" => match arg {
                "av" | "slutt" | "forlat" | "off" | "leave" => self.leave_voice(),
                _ => self.join_voice(),
            },
            "/skjerm" | "/screen" => match arg.split_once(' ').unwrap_or((arg, "")) {
                ("av" | "stopp" | "slutt" | "off" | "stop", _) => self.stop_share(true),
                ("se" | "watch", name) if !name.trim().is_empty() => {
                    let now = ctx.input(|i| i.time);
                    self.watch_screen(name.trim().trim_start_matches('@'), now);
                }
                ("lukk" | "close", _) => self.close_screen(true),
                _ => self.ask_share(),
            },
            "/lyd" | "/sound" => {
                let v = match arg {
                    "av" | "off" => Some(0),
                    "på" | "on" => Some(sound::DEFAULT_VOLUME),
                    _ => arg.trim_end_matches('%').parse::<u8>().ok().filter(|v| *v <= 100),
                };
                match v {
                    Some(v) => {
                        sound::set_volume(v);
                        sound::play(Sound::Dm);
                        self.chat.system(if v == 0 {
                            "Lydene er av.".to_string()
                        } else {
                            format!("Lydene er på, volum {v} %.")
                        });
                    }
                    None => self.chat.system(format!(
                        "Volumet er {} %. Skriv /lyd <0-100>, /lyd av eller /lyd på.",
                        sound::volume()
                    )),
                }
            }
            "/demp" | "/mute" => {
                self.toggle_mute();
                let state = if self.voice.is_muted() { "dempet" } else { "på" };
                self.chat.system(format!("Mikrofonen er {state}."));
            }
            "/ikon" => {
                if crate::icon::ICONS.contains(&arg) {
                    config::set_setting("ikon", arg);
                    let data = std::sync::Arc::new(crate::icon::icon_data_for(arg));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(data)));
                    self.chat.system(if cfg!(target_os = "macos") {
                        "Nytt appikon. Det vises i Docken neste gang du starter appen."
                    } else {
                        "Nytt appikon."
                    });
                } else {
                    let list = crate::icon::ICONS.join(", ");
                    self.chat.system(format!("Velg et ikon: /ikon <{list}>"));
                }
            }
            "/crt" => {
                self.toggle_crt();
                let state = if theme::crt() { "på" } else { "av" };
                self.chat.system(format!("CRT-effekten er {state}."));
            }
            "/tegn" | "/draw" => self.chat.system(
                "Tegnebrettet finnes foreløpig bare i terminalklienten (Åpne chat i terminalen.command).",
            ),
            "/bilde" | "/image" | "/fil" | "/file" => {
                if arg.is_empty() {
                    self.attach_dialog();
                } else {
                    let path = arg.trim_matches(['\'', '"']).replace("\\ ", " ");
                    self.share_file(std::path::Path::new(&path));
                }
            }
            "/emojier" => self.open_emojis(),
            "/lydtavle" if arg.is_empty() => self.open_soundboard(),
            "/søk" | "/search" if matches!(self.chat.view, View::Dm(_)) => {
                if let View::Dm(peer) = &self.chat.view {
                    self.net.send(format!("/søkdm {peer} {arg}"));
                }
            }
            "/emsg" => {
                let Some((to, msg)) = arg.split_once(' ') else {
                    self.chat.system("Skriv /emsg <navn> <melding> for en ende-til-ende-kryptert melding.");
                    return;
                };
                let to = to.trim_start_matches('@');
                match self.chat.seal(to, msg.trim()) {
                    Some(line) => self.net.send(line),
                    // Hent nøkkelen først; meldingen sendes når den kommer.
                    None => self.net.send(format!("/pubkey {to}")),
                }
            }
            "/nøkkel" | "/key" => {
                if let Some(id) = &self.chat.identity {
                    let mine = rust_chat::e2e::fingerprint(&id.public());
                    self.chat.system(format!("Ditt fingeravtrykk: {mine}"));
                }
                let peers: Vec<String> = self
                    .chat
                    .keys
                    .values()
                    .map(|(n, k)| format!("{n}: {}", rust_chat::e2e::fingerprint(k)))
                    .collect();
                for p in peers {
                    self.chat.system(p);
                }
                self.chat.system("Sammenlign fingeravtrykkene et annet sted for å vite at ingen lytter.");
            }
            "/dm" if arg.is_empty() => {
                let list = self.chat.dm_list();
                if list.is_empty() {
                    self.chat.system("Ingen samtaler ennå. Start en med /dm <navn>.");
                }
                for (name, unread) in list {
                    let unread = if unread > 0 { format!(" ({unread} uleste)") } else { String::new() };
                    self.chat.system(format!("✉ {name}{unread}: /dm {name}"));
                }
            }
            "/dm" => {
                let name = arg.trim_start_matches('@').to_string();
                self.net.send(format!("/pubkey {name}"));
                self.open_dm(&name);
            }
            "/profil" | "/profile" => {
                let name = if arg.is_empty() {
                    self.chat.my_name().to_string()
                } else {
                    arg.trim_start_matches('@').to_string()
                };
                if !self.old_server {
                    self.net.send(format!("/kort {name}"));
                }
                self.show_card = Some(name);
            }
            "/venn" | "/venner" | "/friends" if arg.is_empty() => {
                self.chat.view = View::Friends;
                self.net.send(text.to_string());
            }
            "/join" | "/j" => {
                self.chat.view = View::Room;
                self.net.send(text.to_string());
            }
            "/msg" | "/m" if !arg.contains(' ') => {
                // `/msg navn` uten tekst: åpne samtalen i stedet.
                if arg.is_empty() {
                    self.chat.system("Skriv /msg <navn> <tekst>.");
                } else {
                    let name = arg.trim_start_matches('@').to_string();
                    self.open_dm(&name);
                }
            }
            _ => self.net.send(text.to_string()),
        }
    }

    /// Leser et bilde fra disk, skalerer det ned og sender det som `/img`.
    fn send_image(&mut self, path: &str) {
        let path = path.trim().trim_matches(['\'', '"']).replace("\\ ", " ");
        let max = rust_chat::protocol::MAX_IMAGE_W as u32;
        match image::open(&path) {
            Ok(img) => {
                let img = img.thumbnail(max, max).to_rgb8();
                let pixels: Vec<[u8; 3]> = img.pixels().map(|p| p.0).collect();
                let line = format!(
                    "/img {} {} {}",
                    img.width(),
                    img.height(),
                    rust_chat::protocol::encode_image(&pixels)
                );
                self.net.send(line);
            }
            Err(e) => self.chat.system(format!("Kunne ikke åpne {path}: {e}")),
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

    // ── Talechat ───────────────────────────────────────────────────

    /// Starter lydkortet; serveren får beskjed når det kjører (se `poll_voice`).
    fn join_voice(&mut self) {
        if self.voice.is_active() || self.voice_starting {
            return;
        }
        if !self.connected {
            self.chat.system("Koble til en server først.");
            return;
        }
        self.voice_starting = true;
        self.voice.start();
    }

    fn leave_voice(&mut self) {
        self.voice_starting = false;
        if self.voice.is_active() {
            self.voice.stop();
            self.net.send("/tale av");
        }
        self.voice_joined = None;
    }

    fn toggle_mute(&mut self) {
        let muted = !self.voice.is_muted();
        self.voice.set_muted(muted);
        sound::play(if muted { Sound::Mute } else { Sound::Unmute });
    }

    /// Tilbake til rommet og samtalen vi var i før forbindelsen falt.
    fn resume_room(&mut self) {
        let Some((room, view)) = self.resume.take() else {
            return;
        };
        if !room.is_empty() && room != rust_chat::hub::LOBBY {
            self.net.send(format!("/join {room}"));
        }
        if let View::Dm(peer) = &view
            && self.chat.logged_in.is_some()
        {
            self.net.send(format!("/dm {peer}"));
        }
        self.chat.view = view;
    }

    // ── Skjermdeling ───────────────────────────────────────────────

    /// Åpner valget av skjerm. Delingen starter først når man bekrefter.
    fn ask_share(&mut self) {
        if self.share.is_some() {
            return;
        }
        if !screen::supported() {
            self.chat.system(
                "Skjermdeling fra Linux støttes ikke ennå, men du kan se på andres skjerm.",
            );
        } else if self.chat.logged_in.is_none() {
            self.chat
                .system("Logg inn for å dele skjermen: /registrer <navn> <passord>");
        } else if !screen::ensure_access() {
            sound::play(Sound::Error);
            self.chat.system(
                "macOS slipper ikke appen til skjermen ennå. Slå på Rust Chat i \
                 Systeminnstillinger → Personvern og sikkerhet → Skjermopptak, og start appen på nytt.",
            );
        } else {
            let list = screen::displays();
            if list.is_empty() {
                self.chat.system("Fant ingen skjerm å dele.");
            } else {
                self.share_picker = Some(list);
            }
        }
    }

    fn start_share(&mut self, display: u32, now: f64) {
        self.share_picker = None;
        self.share = Some((Share::start(display, self.quality, self.net.sender()), now));
        self.net.send("/skjerm");
    }

    fn stop_share(&mut self, tell: bool) {
        if self.share.take().is_some() && tell {
            self.net.send("/skjerm av");
        }
    }

    fn watch_screen(&mut self, name: &str, now: f64) {
        self.viewer.open(name);
        self.watching = Some(Watching {
            name: name.to_string(),
            big: false,
            since: now,
            version: 0,
            texture: None,
        });
        self.chat.view = View::Room;
        self.net.send(format!("/skjerm se {name}"));
    }

    fn close_screen(&mut self, tell: bool) {
        if self.watching.take().is_some() {
            self.viewer.close();
            if tell {
                self.net.send("/skjerm lukk");
            }
        }
    }

    fn poll_screen(&mut self, ctx: &egui::Context, now: f64) {
        let me = lower(self.chat.my_name());
        let mine = self.chat.sharers.iter().find(|s| lower(&s.name) == me);
        let viewers = mine.map(|s| s.viewers);
        if let Some((share, since)) = &self.share {
            share.set_viewers(viewers.unwrap_or(0));
            if let Some(err) = share.take_error() {
                self.stop_share(true);
                sound::play(Sound::Error);
                self.chat.system(format!("Skjermdeling: {err}"));
            } else if viewers.is_none() && now - since > 3.0 {
                // Serveren tok oss ut (byttet rom) eller sa nei.
                self.stop_share(false);
            } else {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        // Delingen ble stoppet og startet igjen så fort at vi ikke merket det:
        // serveren har glemt at vi ser på, så spør på nytt.
        if let Some(w) = &mut self.watching
            && now - w.since > 1.5
            && let Some(s) = self
                .chat
                .sharers
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(&w.name))
            && s.viewers == 0
        {
            w.since = now;
            self.net.send(format!("/skjerm se {}", w.name));
        }
        // Den vi ser på sluttet å dele.
        if let Some(w) = &self.watching
            && now - w.since > 1.5
            && !self
                .chat
                .sharers
                .iter()
                .any(|s| s.name.eq_ignore_ascii_case(&w.name))
        {
            let name = w.name.clone();
            self.close_screen(false);
            self.chat.system(format!("{name} sluttet å dele skjermen."));
        }
    }

    fn in_voice_list(&self) -> bool {
        let me = self.chat.my_name();
        self.chat
            .voice_members
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(me))
    }

    fn poll_voice(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(err) = self.voice.take_error() {
            self.voice_starting = false;
            self.chat.system(format!("Talechat: {err}"));
        }
        if self.voice_starting {
            if self.voice.is_active() {
                self.voice_starting = false;
                self.voice_joined = Some(now);
                self.net.send("/tale");
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(joined) = self.voice_joined {
            // Serveren tok oss ut (byttet rom, mistet forbindelsen): slå av lyden.
            if !self.connected || (now - joined > 2.0 && !self.in_voice_list()) {
                self.voice.stop();
                self.voice_joined = None;
            } else {
                // Snakker-markørene og mikrofonmåleren oppdateres jevnlig.
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
    }

    fn open_editor(&mut self) {
        let Some(me) = &self.chat.me else { return };
        let info = self.chat.card(&me.name, &me.color);
        self.editor = Some(Editor {
            card: info.card.clone(),
            color: me.color.clone(),
            original: info.card,
            original_color: me.color.clone(),
            // `RUST_CHAT_EDITOR_TAB=2` åpner en bestemt fane (til skjermbilder).
            tab: std::env::var("RUST_CHAT_EDITOR_TAB")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        });
    }

    fn logout(&mut self) {
        if self.chat.logged_in.is_some() {
            self.net.send("/loggut");
        } else {
            self.reconnect = false;
            self.screen = Screen::Login;
            self.net.disconnect();
        }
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

    fn submit_login(&mut self) {
        let verb = match self.auth {
            Auth::Login => "logginn",
            Auth::Register => "registrer",
        };
        if self.name.trim().is_empty() || self.password.is_empty() {
            self.notice = Some("Skriv brukernavn og passord.".into());
            return;
        }
        let auth = format!("/{verb} {} {}", self.name.trim(), self.password);
        self.device = config::device(&self.server, self.name.trim());
        self.waiting_login = true;
        self.resume = None;
        self.chat.last_system = None;
        self.notice = None;
        // Allerede koblet til samme server (f.eks. etter feil passord):
        // prøv igjen på samme tilkobling.
        if (self.connected || self.connecting) && with_port(&self.server) == self.connected_to {
            if self.connected {
                if let Some(d) = self.device.take() {
                    self.net.send(format!("/enhet {d}"));
                }
                self.net.send(auth);
            } else {
                // Tilkoblingen er på vei: send når den er oppe.
                self.pending_auth = Some(auth);
            }
        } else {
            self.pending_auth = Some(auth);
            self.start_connect();
        }
    }

    fn guest(&mut self) {
        self.pending_auth = None;
        self.resume = None;
        self.screen = Screen::Main;
        self.reconnect = true;
        // Allerede koblet til riktig server: bare gå inn.
        if !(self.connected && with_port(&self.server) == self.connected_to) {
            self.start_connect();
        }
    }

    // ── Innlogging ─────────────────────────────────────────────────

    fn login_ui(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let rect = ui.max_rect();
        let now = ui.input(|i| i.time);
        let boot = *self.boot.get_or_insert(now);
        let t = (now - boot) as f32;
        dot_grid(ui.painter(), rect);

        let width = 640.0f32.min(rect.width() - 40.0);
        let other = ![PUBLIC_SERVER, LOCAL_SERVER].contains(&with_port(&self.server).as_str());
        let height =
            400.0 + if other { 26.0 } else { 0.0 } + if self.notice.is_some() { 44.0 } else { 0.0 };
        let area = Rect::from_center_size(rect.center(), vec2(width, height));
        let mut ui = ui.new_child(UiBuilder::new().max_rect(area.shrink2(vec2(28.0, 26.0))));
        logo(&mut ui, 10.5);
        ui.add_space(12.0);

        // Oppstartsteksten skrives inn linje for linje.
        let lines = [
            (
                c.ok,
                "[ ok ]",
                format!("rust-chat v{}", env!("CARGO_PKG_VERSION")),
            ),
            (
                c.ok,
                "[ ok ]",
                format!(
                    "fosfor: {} · crt: {}",
                    c.name,
                    if theme::crt() { "på" } else { "av" }
                ),
            ),
            (c.ok, "[ ok ]", "nettverk: tcp → quic (udp)".to_string()),
            (c.accent, "[ .. ]", "venter på innlogging".to_string()),
        ];
        let shown = ((t / 0.18) as usize).min(lines.len());
        for (color, tag, text) in lines.iter().take(shown) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(*tag).color(*color));
                ui.label(RichText::new(text).color(c.dim));
            });
        }
        if shown < lines.len() {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
            return;
        }
        ui.add_space(14.0);

        let busy = self.connecting || self.waiting_login;
        ui.horizontal(|ui| {
            ui.label(RichText::new("modus    ").color(c.faint));
            if tbtn(ui, "logg inn", self.auth == Auth::Login).clicked() {
                self.auth = Auth::Login;
            }
            if tbtn(ui, "lag bruker", self.auth == Auth::Register).clicked() {
                self.auth = Auth::Register;
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("server   ").color(c.faint));
            let public = with_port(&self.server) == PUBLIC_SERVER;
            let local = with_port(&self.server) == LOCAL_SERVER;
            if tbtn(ui, "offentlig", public)
                .on_hover_text("den felles serveren, alle kan koble til")
                .clicked()
            {
                self.server = PUBLIC_SERVER.to_string();
            }
            if tbtn(ui, "lokal", local)
                .on_hover_text("en server på denne maskinen (Start chat-server.command)")
                .clicked()
            {
                self.server = LOCAL_SERVER.to_string();
            }
            let other = !public && !local;
            if tbtn(ui, "annen …", other).clicked() && !other {
                self.server.clear();
            }
        });
        if with_port(&self.server) != PUBLIC_SERVER && with_port(&self.server) != LOCAL_SERVER {
            prompt(
                &mut ui,
                "adresse",
                &mut self.server,
                "ip:port, eller udp://navn:port",
                false,
            );
        }
        let n = prompt(&mut ui, "bruker", &mut self.name, "brukernavn", false);
        let pw = prompt(&mut ui, "passord", &mut self.password, "minst 6 tegn", true);
        if self.name.is_empty() && !n.has_focus() && !pw.has_focus() && self.notice.is_none() {
            n.request_focus();
        }
        let enter = (pw.lost_focus() || n.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(9.0 * 8.0);
            let label = match (busy, self.auth) {
                (true, _) => "kobler til …",
                (false, Auth::Login) => "logg inn ↵",
                (false, Auth::Register) => "lag bruker ↵",
            };
            let go = big_button(ui, label, !busy);
            if (go || enter) && !busy {
                self.submit_login();
            }
            ui.add_space(12.0);
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(RichText::new("fortsett som gjest →").color(c.dim))
                        .frame(false),
                )
                .clicked()
            {
                self.guest();
            }
        });
        let mut trust = false;
        if let Some(n) = &self.notice {
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("[feil]").color(c.err));
                ui.label(RichText::new(n).color(c.err));
            });
            trust = self.identity_changed.is_some()
                && tbtn(&mut ui, "stol på den nye serveren", false).clicked();
        }
        if trust {
            self.trust_new_identity();
        }
        theme::frame_title(
            ui.painter(),
            area,
            "rust-chat // innlogging",
            "tcp · quic",
            true,
        );
    }

    // ── Hovedvinduet ───────────────────────────────────────────────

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
        match self.chat.view.clone() {
            View::Room => self.members(ui),
            View::Dm(peer) => self.dm_profile(ui, &peer),
            View::Friends => {}
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(c.bg).inner_margin(Margin {
                left: 4,
                right: 4,
                top: 12,
                bottom: 8,
            }))
            .show(ui, |ui| match self.chat.view.clone() {
                View::Friends => self.friends_view(ui),
                view => self.chat_view(ui, &view),
            });
    }

    /// Stripe øverst mens appen ikke er koblet til: hva som er galt, når den
    /// prøver igjen, og knapper for å prøve nå eller velge en annen server.
    fn offline_banner(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let now = ui.input(|i| i.time);
        let (mut retry, mut change, mut trust) = (false, false, false);
        let changed = self.identity_changed.is_some();
        egui::Panel::top("offline")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme::alpha(c.err, 34))
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show(ui, |ui| {
                let text = match &self.last_error {
                    Some(err) if changed => format!("[!] {err}"),
                    Some(err) => {
                        let wait = (3.0 - (now - self.last_attempt)).max(0.0).ceil();
                        let when = if self.connecting {
                            "prøver igjen nå …".to_string()
                        } else {
                            format!("prøver igjen om {wait:.0} s")
                        };
                        format!("[!] {}  ·  {when}", friendly_error(err))
                    }
                    None => format!("[..] kobler til {} …", self.server),
                };
                // Knappene først (til høyre), teksten bryter i plassen som er igjen.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    change = tbtn(ui, "bytt server", false).clicked();
                    if changed {
                        trust = tbtn(ui, "stol på den nye serveren", false).clicked();
                    } else {
                        retry = tbtn(ui, "prøv nå", false).clicked();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let label =
                            ui.add(egui::Label::new(RichText::new(text).color(c.err)).wrap());
                        if let Some(err) = &self.last_error {
                            label.on_hover_text(err);
                        }
                    });
                });
            });
        if trust {
            self.trust_new_identity();
        }
        if retry && !self.connecting {
            self.start_connect();
        }
        if change {
            self.reconnect = false;
            self.screen = Screen::Login;
            self.notice = self.last_error.as_deref().map(friendly_error);
            self.net.disconnect();
        }
    }

    /// Stripe øverst så lenge skjermen din deles: hvem ser på, og stopp.
    fn sharing_banner(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let me = lower(self.chat.my_name());
        let viewers = self
            .chat
            .sharers
            .iter()
            .find(|s| lower(&s.name) == me)
            .map_or(0, |s| s.viewers);
        let mut stop = false;
        egui::Panel::top("sharing")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme::alpha(c.hot, 46))
                    .inner_margin(Margin::symmetric(14, 5)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(c.err));
                    ui.label(
                        RichText::new(format!("du deler skjermen med #{}", self.chat.room))
                            .color(c.text),
                    );
                    let who = match viewers {
                        0 => "ingen ser på ennå".to_string(),
                        1 => "1 ser på".to_string(),
                        n => format!("{n} ser på"),
                    };
                    ui.label(RichText::new(format!("· {who}")).color(c.dim));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        stop = tbtn(ui, "stopp deling", true).clicked();
                    });
                });
            });
        if stop {
            self.stop_share(true);
        }
    }

    /// Skjermen vi ser på, tegnet i `rect` med riktig sideforhold.
    fn screen_view(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let c = p();
        let now = ui.input(|i| i.time);
        let Some(w) = &mut self.watching else { return };
        // Teksturen oppdateres bare når det har kommet noe nytt.
        let (size, image) = self
            .viewer
            .with(&w.name, |cv| {
                let fresh = cv.version != w.version && cv.w > 0;
                w.version = cv.version;
                let img =
                    fresh.then(|| egui::ColorImage::from_rgba_unmultiplied([cv.w, cv.h], &cv.rgba));
                ((cv.w, cv.h), img)
            })
            .unwrap_or(((0, 0), None));
        if let Some(img) = image {
            match &mut w.texture {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => {
                    w.texture = Some(ui.ctx().load_texture(
                        "delt-skjerm",
                        img,
                        egui::TextureOptions::LINEAR,
                    ));
                }
            }
        }
        ui.painter().rect_filled(rect, 4, c.panel);
        let bar = 30.0;
        let area = Rect::from_min_max(
            rect.min + vec2(8.0, 14.0),
            pos2(rect.right() - 8.0, rect.bottom() - bar),
        );
        if let Some(t) = &w.texture {
            let [tw, th] = t.resolution();
            let k = (area.width() / tw as f32).min(area.height() / th as f32);
            let fit = Rect::from_center_size(area.center(), vec2(tw as f32 * k, th as f32 * k));
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(t.id(), fit, uv, Color32::WHITE);
        } else {
            let text = if now - w.since > 6.0 {
                "venter på bildet … den som deler har kanskje en treg linje"
            } else {
                "henter skjermen …"
            };
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                text,
                mono(13.0),
                c.dim,
            );
            ui.ctx().request_repaint_after(Duration::from_millis(300));
        }
        let name = w.name.clone();
        let big = w.big;
        let mut close = false;
        let mut toggle = false;
        let buttons = Rect::from_min_max(
            pos2(rect.left() + 10.0, rect.bottom() - bar + 3.0),
            pos2(rect.right() - 10.0, rect.bottom() - 3.0),
        );
        let mut row = ui.new_child(
            UiBuilder::new()
                .max_rect(buttons)
                .layout(Layout::right_to_left(Align::Center)),
        );
        close |= tbtn(&mut row, "lukk", false).clicked();
        toggle |= tbtn(&mut row, if big { "mindre" } else { "større" }, big).clicked();
        if size.0 > 0 {
            row.label(
                RichText::new(format!("{}×{}", size.0, size.1))
                    .small()
                    .color(c.faint),
            );
        }
        theme::frame_title(
            ui.painter(),
            rect,
            &format!("skjerm // {name}"),
            if big { "esc gjør mindre" } else { "" },
            true,
        );
        if big && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            toggle = true;
        }
        if toggle && let Some(w) = &mut self.watching {
            w.big = !big;
        }
        if close {
            self.close_screen(true);
        }
    }

    /// Skjermdeling i rommet: hvem som deler, og knappen for å dele selv.
    fn screen_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let sharers = self.chat.sharers.clone();
        let me = lower(self.chat.my_name());
        let sharing = self.share.is_some();
        let right = if sharers.is_empty() {
            String::new()
        } else {
            sharers.len().to_string()
        };
        let (mut watch, mut close, mut share, mut stop) = (None, false, false, false);
        boxed(
            ui,
            "skjerm",
            &right,
            sharing || self.watching.is_some(),
            |ui| {
                for s in &sharers {
                    let mine = lower(&s.name) == me;
                    let open = self
                        .watching
                        .as_ref()
                        .is_some_and(|w| w.name.eq_ignore_ascii_case(&s.name));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("▣").color(c.ok));
                        ui.label(RichText::new(&s.name).color(theme::named(&s.color)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if mine {
                                ui.label(
                                    RichText::new(format!("{} ser på", s.viewers))
                                        .small()
                                        .color(c.dim),
                                );
                            } else if open {
                                close = tbtn(ui, "lukk", true).clicked();
                            } else if tbtn(ui, "se på", false).clicked() {
                                watch = Some(s.name.clone());
                            }
                        });
                    });
                }
                if sharing {
                    stop = tbtn(ui, "stopp deling", true).clicked();
                } else {
                    share = tbtn(ui, "del skjermen", false).clicked();
                }
            },
        );
        if let Some(name) = watch {
            let now = ui.input(|i| i.time);
            self.watch_screen(&name, now);
        }
        if close {
            self.close_screen(true);
        }
        if share {
            self.ask_share();
        }
        if stop {
            self.stop_share(true);
        }
    }

    /// Velg skjerm og bekreft. Sier tydelig hvem som får se.
    fn share_modal(&mut self, ctx: &egui::Context) {
        let Some(list) = self.share_picker.clone() else {
            return;
        };
        let c = p();
        let now = ctx.input(|i| i.time);
        let (mut pick, mut cancel) = (None, false);
        let resp = egui::Modal::new(Id::unique("share"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(24))
            .backdrop_color(theme::backdrop())
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label(
                    RichText::new(format!(
                        "Alle i #{} kan se skjermen din, også varsler og passord som vises. \
                         Du ser hele tiden hvor mange som ser på.",
                        self.chat.room
                    ))
                    .color(c.text),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    for (q, name, _) in screen::Quality::ALL {
                        if tbtn(ui, name, self.quality == q).clicked() {
                            self.quality = q;
                        }
                    }
                });
                let hint = screen::Quality::ALL.iter().find(|q| q.0 == self.quality);
                ui.label(
                    RichText::new(hint.map_or("", |q| q.2))
                        .small()
                        .color(c.faint),
                );
                ui.add_space(10.0);
                for d in &list {
                    if row(ui, false, |ui| {
                        ui.label(RichText::new("▣").color(c.accent));
                        ui.label(RichText::new(&d.label).color(c.text));
                    })
                    .clicked()
                    {
                        pick = Some(d.id);
                    }
                }
                ui.add_space(12.0);
                cancel = tbtn(ui, "avbryt", false).clicked();
                let rect = ui.min_rect().expand(16.0);
                theme::frame_title(ui.painter(), rect, "del skjermen", "velg skjerm", true);
            });
        if let Some(id) = pick {
            self.start_share(id, now);
        } else if cancel || resp.should_close() {
            self.share_picker = None;
        }
    }

    /// Hurtigtastene nederst, som i en terminalapp.
    fn hint_bar(&mut self, ui: &mut egui::Ui) {
        let c = p();
        egui::Panel::bottom("hints")
            .exact_size(24.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(c.panel)
                    .inner_margin(Margin::symmetric(12, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let mut keys = vec![("^K", "hopp"), ("^P", "profil"), ("^F", "venner")];
                    if self.voice.is_active() {
                        keys.push(("^M", "demp"));
                    }
                    keys.extend([("esc", "lukk"), ("/hjelp", "kommandoer")]);
                    for (key, what) in keys {
                        ui.label(
                            RichText::new(format!(" {key} "))
                                .small()
                                .color(c.bg)
                                .background_color(c.dim),
                        );
                        ui.label(RichText::new(format!("{what}  ")).small().color(c.dim));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let vol = sound::volume();
                        let txt = if vol > 0 { "lyd på" } else { "lyd av" };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(txt).small().color(c.dim))
                                    .frame(false),
                            )
                            .on_hover_text(format!("varsler og lyder: {vol} % (/lyd 0-100)"))
                            .clicked()
                        {
                            sound::set_volume(if vol > 0 { 0 } else { sound::DEFAULT_VOLUME });
                            sound::play(Sound::Dm);
                        }
                        ui.label(RichText::new("·").small().color(c.faint));
                        let crt = if theme::crt() { "crt på" } else { "crt av" };
                        if ui
                            .add(
                                egui::Button::new(RichText::new(crt).small().color(c.dim))
                                    .frame(false),
                            )
                            .clicked()
                        {
                            self.toggle_crt();
                        }
                        ui.label(RichText::new("·").small().color(c.faint));
                        // Mange paletter: vis gjeldende, og et klikk går til neste.
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("[{}]", c.name))
                                        .small()
                                        .color(c.accent),
                                )
                                .frame(false),
                            )
                            .on_hover_text("fosforfarge: klikk for neste (/fosfor navn eller #hex)")
                            .clicked()
                        {
                            let next = theme::next_palette_name();
                            self.set_phosphor(ui.ctx(), &next);
                        }
                        ui.label(RichText::new("fosfor").small().color(c.faint));
                    });
                });
            });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let c = p();
        egui::Panel::left("sidebar")
            .exact_size(250.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(c.bg).inner_margin(Margin {
                left: 10,
                right: 4,
                top: 12,
                bottom: 8,
            }))
            .show(ui, |ui| {
                egui::Panel::bottom("me")
                    .show_separator_line(false)
                    .frame(egui::Frame::NONE.inner_margin(Margin {
                        left: 0,
                        right: 0,
                        top: 8,
                        bottom: 0,
                    }))
                    .show(ui, |ui| self.me_box(ui));
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        self.rooms_box(ui);
                        ui.add_space(8.0);
                        self.voice_box(ui);
                        ui.add_space(8.0);
                        self.screen_box(ui);
                        ui.add_space(8.0);
                        self.dms_box(ui);
                    });
            });
    }

    fn rooms_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let rooms = self.chat.rooms.clone();
        let mut join = None;
        let mut plus = false;
        let mut act: Option<String> = None;
        boxed(ui, "kanaler", "^K +", self.chat.view == View::Room, |ui| {
            for r in &rooms {
                let selected = self.chat.view == View::Room && r.name == self.chat.room;
                let resp = row(ui, selected, |ui| {
                    ui.label(RichText::new(if selected { "▶" } else { " " }).color(c.accent));
                    let mark = if r.private { "◆" } else { "#" };
                    ui.label(
                        RichText::new(format!("{mark}{}", r.name)).color(if selected {
                            c.accent
                        } else {
                            c.text
                        }),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if r.users > 0 {
                            ui.label(RichText::new(r.users.to_string()).color(c.faint));
                        }
                    });
                });
                if resp.clicked() {
                    join = Some(r.name.clone());
                }
                if selected {
                    resp.context_menu(|ui| {
                        let mut item = |ui: &mut egui::Ui, text: &str, cmd: &str| {
                            if ui.button(text).clicked() {
                                act = Some(cmd.to_string());
                                ui.close();
                            }
                        };
                        item(ui, "søk i rommet", "/søk ");
                        item(ui, "festede meldinger", "/festet");
                        if self.chat.moderates() {
                            ui.separator();
                            item(ui, "endre emnet", "/emne ");
                            item(ui, "gjør privat eller åpent", "/privat");
                            item(ui, "inviter noen", "/inviter ");
                        }
                    });
                }
            }
            if row(ui, false, |ui| {
                ui.label(RichText::new(" +").color(c.faint));
                ui.label(RichText::new("bli med i rom").color(c.faint));
            })
            .clicked()
            {
                plus = true;
            }
        });
        if let Some(cmd) = act {
            if cmd.ends_with(' ') {
                // Trenger mer tekst: la brukeren skrive ferdig.
                self.input = cmd;
                self.chat.view = View::Room;
                self.focus_input = true;
            } else {
                self.net.send(cmd);
            }
        }
        if let Some(r) = join {
            if r != self.chat.room {
                self.net.send(format!("/join {r}"));
            }
            self.chat.view = View::Room;
            self.focus_input = true;
        }
        if plus {
            self.palette = Some(Palette {
                query: "#".into(),
                selected: 0,
            });
        }
    }

    /// Talekanalen i rommet: hvem som er med, hvem som snakker, og knappene.
    fn voice_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let active = self.voice.is_active();
        let members = self.chat.voice_members.clone();
        let me = self.chat.my_name().to_string();
        let title = format!("tale · #{}", self.chat.room);
        let right = if members.is_empty() {
            String::new()
        } else {
            members.len().to_string()
        };
        let (mut join, mut leave, mut mute, mut deaf) = (false, false, false, false);
        let mut board = false;
        boxed(ui, &title, &right, active, |ui| {
            if members.is_empty() {
                ui.label(RichText::new("  ingen snakker her").color(c.faint));
            }
            for m in &members {
                let mine = m.name.eq_ignore_ascii_case(&me);
                let mut menu = None;
                let speaking = if mine {
                    self.voice.me_speaking()
                } else {
                    self.voice.speaking(&m.name)
                };
                let muted = mine && self.voice.is_muted();
                ui.horizontal(|ui| {
                    let (mark, color) = if muted {
                        ("×", c.err)
                    } else if speaking {
                        ("◆", c.ok)
                    } else {
                        ("◇", c.faint)
                    };
                    ui.label(RichText::new(mark).color(color));
                    let name = RichText::new(&m.name).color(theme::named(&m.color));
                    let name = if speaking { name.strong() } else { name };
                    let r = ui.add(egui::Label::new(name).sense(Sense::click()));
                    if !mine {
                        menu = Some(
                            r.on_hover_text("klikk for lydstyrke")
                                .on_hover_cursor(egui::CursorIcon::PointingHand),
                        );
                        let gain = self.voice.gain(&m.name);
                        if (gain - 1.0).abs() > 0.01 {
                            let text = format!("{:.0} %", gain * 100.0);
                            ui.label(RichText::new(text).small().color(c.dim));
                        }
                    }
                    if speaking {
                        ui.label(RichText::new("snakker").small().color(c.ok));
                    }
                });
                if let Some(r) = menu {
                    egui::Popup::menu(&r)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show(|ui| {
                            let mut v = self.voice.gain(&m.name) * 100.0;
                            ui.label(RichText::new(format!("lydstyrke for {}", m.name)).small());
                            let s = egui::Slider::new(&mut v, 0.0..=200.0)
                                .suffix(" %")
                                .fixed_decimals(0);
                            let r = ui.add(s);
                            if r.changed() {
                                self.voice.set_gain(&m.name, v / 100.0);
                            }
                            if r.drag_stopped() || r.lost_focus() {
                                let all = serde_json::to_string(&self.voice.gains());
                                config::set_setting("stemmer", &all.unwrap_or_default());
                            }
                        });
                }
            }
            ui.add_space(4.0);
            if active {
                // Mikrofonmåler: ti blokker, logaritmisk som et VU-meter.
                let lvl = self.voice.mic_level();
                let db = (20.0 * lvl.max(1e-5).log10()).clamp(-60.0, 0.0);
                let filled = (((db + 60.0) / 60.0) * 10.0).round() as usize;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new("mik ").small().color(c.faint));
                    let muted = self.voice.is_muted();
                    for i in 0..10 {
                        let on = !muted && i < filled;
                        let color = if !on {
                            c.line
                        } else if i >= 8 {
                            c.err
                        } else if i >= 6 {
                            c.accent
                        } else {
                            c.ok
                        };
                        ui.label(RichText::new("▮").color(color));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let muted = self.voice.is_muted();
                    mute = tbtn(ui, if muted { "slå på mik" } else { "demp" }, muted)
                        .on_hover_text("Ctrl+M")
                        .clicked();
                    let deafened = self.voice.is_deafened();
                    deaf = tbtn(ui, if deafened { "lyd på" } else { "lyd av" }, deafened).clicked();
                    board = tbtn(ui, "lyder", false)
                        .on_hover_text("lydtavla: alle i talekanalen hører den")
                        .clicked();
                    leave = tbtn(ui, "forlat", false).clicked();
                });
            } else if self.voice_starting {
                ui.label(RichText::new("  starter lyd …").color(c.dim));
            } else {
                join = tbtn(ui, "bli med i tale", false).clicked();
            }
        });
        if board {
            self.open_soundboard();
        }
        if join {
            self.join_voice();
        }
        if leave {
            self.leave_voice();
        }
        if mute {
            self.toggle_mute();
        }
        if deaf {
            self.voice.set_deafened(!self.voice.is_deafened());
        }
    }

    fn dms_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let list = self.chat.dm_list();
        let online = self.chat.friends.iter().filter(|f| f.online).count();
        let pending = self.chat.incoming.len();
        let mut open = None;
        let mut friends = false;
        let unread: usize = list.iter().map(|(_, u)| u).sum();
        let right = if unread > 0 {
            format!("{unread} nye")
        } else {
            String::new()
        };
        boxed(ui, "direkte", &right, self.chat.view != View::Room, |ui| {
            let sel = self.chat.view == View::Friends;
            if row(ui, sel, |ui| {
                ui.label(RichText::new(if sel { "▶" } else { " " }).color(c.accent));
                ui.label(RichText::new("venner").color(if sel { c.accent } else { c.text }));
                ui.label(RichText::new(format!("{online} på")).small().color(c.ok));
                if pending > 0 {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!(" {pending} "))
                                .color(c.bg)
                                .background_color(c.hot),
                        );
                    });
                }
            })
            .clicked()
            {
                friends = true;
            }
            if list.is_empty() {
                ui.label(RichText::new("  ingen samtaler ennå").color(c.faint));
            }
            for (name, unread) in &list {
                let selected = self.chat.view == View::Dm(lower(name));
                let is_online = self.chat.cards.get(&lower(name)).map(|c| c.online);
                let resp = row(ui, selected, |ui| {
                    ui.label(RichText::new(if selected { "▶" } else { " " }).color(c.accent));
                    let dot = match is_online {
                        Some(true) => RichText::new("●").color(c.ok),
                        _ => RichText::new("○").color(c.faint),
                    };
                    ui.label(dot);
                    ui.label(RichText::new(format!("@{name}")).color(if selected {
                        c.accent
                    } else if *unread > 0 {
                        c.text
                    } else {
                        c.dim
                    }));
                    if *unread > 0 {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(" {unread} "))
                                    .color(c.bg)
                                    .background_color(c.accent),
                            );
                        });
                    }
                });
                if resp.clicked() {
                    open = Some(name.clone());
                }
            }
        });
        if friends {
            self.chat.view = View::Friends;
        }
        if let Some(n) = open {
            self.open_dm(&n);
        }
    }

    fn me_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let Some(me) = self.chat.me.clone() else {
            boxed(ui, "deg", "", false, |ui| {
                let dots = ".".repeat(((ui.input(|i| i.time) * 3.0) as usize) % 4);
                ui.label(RichText::new(format!("kobler til{dots}")).color(c.dim));
                ui.ctx().request_repaint_after(Duration::from_millis(300));
            });
            return;
        };
        let info = self.chat.card(&me.name, &me.color);
        let mut edit = false;
        let mut out = false;
        let mut show = false;
        let right = if self.chat.logged_in.is_some() {
            "konto"
        } else {
            "gjest"
        };
        boxed(ui, "deg", right, false, |ui| {
            ui.horizontal(|ui| {
                if card::avatar(ui, 36.0, &info, Some(self.connected)).clicked() {
                    show = true;
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(&me.name).color(theme::named(&me.color)));
                    let sub = if info.card.status.is_empty() {
                        if self.connected {
                            "pålogget"
                        } else {
                            "frakoblet"
                        }
                        .to_string()
                    } else {
                        info.card.status.clone()
                    };
                    ui.label(RichText::new(sub).small().color(c.dim));
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if tbtn(ui, "profil", false).clicked() {
                    edit = true;
                }
                if tbtn(
                    ui,
                    if self.chat.logged_in.is_some() {
                        "logg ut"
                    } else {
                        "koble fra"
                    },
                    false,
                )
                .clicked()
                {
                    out = true;
                }
            });
        });
        if show {
            self.show_card = Some(me.name.clone());
        }
        if edit {
            self.open_editor();
        }
        if out {
            self.logout();
        }
    }

    fn members(&mut self, ui: &mut egui::Ui) {
        let c = p();
        egui::Panel::right("members")
            .exact_size(240.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(c.bg).inner_margin(Margin {
                left: 4,
                right: 10,
                top: 12,
                bottom: 8,
            }))
            .show(ui, |ui| {
                // Samme bruker kan være pålogget fra flere klienter: vis navnet én gang.
                let mut seen = std::collections::HashSet::new();
                let users: Vec<_> = self
                    .chat
                    .users
                    .iter()
                    .filter(|u| seen.insert(lower(&u.name)))
                    .cloned()
                    .collect();
                let mut open = None;
                let n = users.len().to_string();
                let mut act: Option<(String, String)> = None;
                boxed(ui, "her nå", &n, false, |ui| {
                    for u in &users {
                        let info = self.chat.card(&u.name, &u.color);
                        let friend = self.chat.is_friend(&u.name);
                        let resp = row(ui, false, |ui| {
                            card::avatar(ui, 26.0, &info, Some(true));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.horizontal(|ui| {
                                    ui.label(card::name_job(
                                        &u.name,
                                        &info.card.name_style,
                                        theme::named(&u.color),
                                        info.accent2(),
                                        13.5,
                                        None,
                                    ));
                                    if u.name == rust_chat::bot::BOT_NAME {
                                        ui.label(RichText::new("[bot]").small().color(c.hot));
                                    } else if friend {
                                        ui.label(RichText::new("★").small().color(c.accent));
                                    }
                                });
                                if !info.card.status.is_empty() {
                                    ui.label(RichText::new(&info.card.status).small().color(c.dim));
                                }
                            });
                        });
                        if resp.clicked() {
                            open = Some(u.name.clone());
                        }
                        let me = u.name.eq_ignore_ascii_case(self.chat.my_name());
                        if me || u.name == rust_chat::bot::BOT_NAME {
                            continue;
                        }
                        // Høyreklikk: det som gjelder denne personen.
                        resp.context_menu(|ui| {
                            let mut item = |ui: &mut egui::Ui, text: &str, cmd: &str| {
                                if ui.button(text).clicked() {
                                    act = Some((cmd.to_string(), u.name.clone()));
                                    ui.close();
                                }
                            };
                            item(ui, "send melding", "");
                            item(ui, "nevn", "@");
                            if !friend {
                                item(ui, "legg til venn", "/venn");
                            }
                            if self.chat.logged_in.is_some() {
                                let blocked = self.chat.blocked.contains(&lower(&u.name));
                                if blocked {
                                    item(ui, "opphev blokkering", "/opphevblokk");
                                } else {
                                    item(ui, "blokker", "/blokker");
                                }
                            }
                            if self.chat.moderates() {
                                ui.separator();
                                item(ui, "stum i 10 minutter", "/stum");
                                item(ui, "kast ut av rommet", "/kast");
                            }
                            if self.chat.admin {
                                item(ui, "utesteng fra serveren", "/utesteng");
                            }
                        });
                    }
                });
                if let Some(n) = open {
                    self.show_card = Some(n);
                }
                match act {
                    Some((cmd, name)) if cmd.is_empty() => self.open_dm(&name),
                    Some((cmd, name)) if cmd == "@" => {
                        self.input.push_str(&format!("@{name} "));
                        self.focus_input = true;
                    }
                    // Utestenging er alvorlig: skriv linjen, men la mennesket trykke Enter.
                    Some((cmd, name)) if cmd == "/utesteng" => {
                        self.input = format!("{cmd} {name}");
                        self.focus_input = true;
                    }
                    Some((cmd, name)) if cmd == "/stum" => {
                        self.net.send(format!("/stum {name} 10"));
                    }
                    Some((cmd, name)) => self.net.send(format!("{cmd} {name}")),
                    None => {}
                }
                if self.chat.game.is_some() {
                    ui.add_space(8.0);
                    self.game_box(ui);
                }
            });
    }

    /// I en DM vises profilkortet til den andre på høyre side.
    fn dm_profile(&mut self, ui: &mut egui::Ui, peer: &str) {
        let c = p();
        egui::Panel::right("dm-profile")
            .exact_size(310.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(c.bg).inner_margin(Margin {
                left: 6,
                right: 14,
                top: 14,
                bottom: 8,
            }))
            .show(ui, |ui| {
                let name = self.display_name(peer);
                let info = self.chat.card(&name, "");
                let info = CardInfo { name, ..info };
                let w = ui.available_width();
                if card::draw_card(ui, &info, w) {
                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                }
                ui.add_space(12.0);
                self.friend_button(ui, &info.name);
            });
    }

    /// «Legg til venn», «Godta» eller «Venner ✓», alt etter hvor dere står.
    fn friend_button(&mut self, ui: &mut egui::Ui, name: &str) {
        if self.chat.logged_in.is_none() || name.eq_ignore_ascii_case(self.chat.my_name()) {
            return;
        }
        if !self
            .chat
            .cards
            .get(&lower(name))
            .is_some_and(|c| c.registered)
        {
            return;
        }
        let incoming = self
            .chat
            .incoming
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name));
        let outgoing = self
            .chat
            .outgoing
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name));
        let (text, cmd) = if self.chat.is_friend(name) {
            ("venner ✓  ·  fjern", format!("/uvenn {name}"))
        } else if incoming {
            ("godta venneforespørsel", format!("/venn {name}"))
        } else if outgoing {
            ("forespørsel sendt  ·  angre", format!("/uvenn {name}"))
        } else {
            ("+ legg til venn", format!("/venn {name}"))
        };
        if tbtn(ui, text, incoming).clicked() {
            self.net.send(cmd);
        }
    }

    fn chat_view(&mut self, ui: &mut egui::Ui, view: &View) {
        let c = p();
        self.follow_place(view);
        let full = ui.max_rect();
        let (title, right) = match view {
            View::Dm(peer) => (
                format!("@{}", self.display_name(peer)),
                "privat".to_string(),
            ),
            _ => (
                match self.chat.rooms.iter().find(|r| r.name == self.chat.room) {
                    Some(r) if !r.topic.is_empty() => {
                        let topic: String = r.topic.chars().take(60).collect();
                        format!("#{} · {topic}", self.chat.room)
                    }
                    _ => format!("#{}", self.chat.room),
                },
                format!("{} her", {
                    let unique: std::collections::HashSet<_> =
                        self.chat.users.iter().map(|u| lower(&u.name)).collect();
                    unique.len()
                }),
            ),
        };
        let lines = self.input.split('\n').count().clamp(1, 8);
        let bar_h = if self.drafting() { 24.0 } else { 0.0 };
        let input_h = 46.0 + 18.0 * lines as f32 + bar_h;
        let mut log_rect = Rect::from_min_max(
            full.min + vec2(0.0, 6.0),
            pos2(full.right(), full.bottom() - input_h - 8.0),
        );
        // En delt skjerm tar den øverste delen, og chatten fortsetter under.
        if self.watching.is_some() && *view == View::Room {
            let split = log_rect.top() + log_rect.height() * 0.62;
            let top = Rect::from_min_max(log_rect.min, pos2(log_rect.right(), split));
            self.screen_view(ui, top);
            log_rect.min.y = split + 12.0;
        }
        let input_rect = Rect::from_min_max(pos2(full.left(), full.bottom() - input_h), full.max);

        // Loggen.
        let mut log = ui.new_child(UiBuilder::new().max_rect(log_rect.shrink2(vec2(2.0, 12.0))));
        let clicked = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .id_salt(("msgs", view_key(view)))
            .show(&mut log, |ui| {
                let msgs: &[crate::state::Msg] = match view {
                    View::Dm(peer) => self.chat.dms.get(peer).map_or(&[][..], |v| v.as_slice()),
                    _ => &self.chat.messages,
                };
                if msgs.is_empty() {
                    empty_state(ui, view);
                }
                let mut older = false;
                if *view == View::Room && self.chat.more && !msgs.is_empty() {
                    ui.vertical_centered(|ui| {
                        let text = if self.chat.loading_older {
                            "henter …"
                        } else {
                            "vis eldre meldinger"
                        };
                        older = tbtn(ui, text, false).clicked();
                    });
                }
                let mut clicks = messages::list(ui, msgs, &self.chat, &mut self.social.log);
                if older {
                    clicks.push(messages::Click::Older);
                }
                clicks
            })
            .inner;
        self.handle_clicks(ui.ctx(), clicked, view);
        self.transfer_box(ui, log_rect);
        theme::frame_title(ui.painter(), log_rect, &title, &right, true);

        // Inndatafeltet, som en ledetekst.
        let now = ui.input(|i| i.time);
        let typing = self.chat.typing_now(now);
        let typing_line = match typing.len() {
            0 => String::new(),
            1 => format!("{} skriver", typing[0]),
            2 => format!("{} og {} skriver", typing[0], typing[1]),
            n => format!("{n} skriver"),
        };
        let me = self.chat.my_name().to_string();
        let place = match view {
            View::Dm(peer) => format!("@{}", self.display_name(peer)),
            _ => format!("#{}", self.chat.room),
        };
        let prompt_title = format!(
            "{}@{}",
            if me.is_empty() { "gjest" } else { &me },
            place.trim_start_matches(['#', '@'])
        );
        // Forslagslista og tastene som styrer den, før feltet selv får tastene.
        let input_id = Id::unique("chat-input");
        let has_focus = ui.memory(|m| m.has_focus(input_id));
        let suggestions = if self.suggest_closed.as_deref() == Some(self.input.as_str()) {
            Vec::new()
        } else {
            self.suggestions()
        };
        self.suggest_sel = self.suggest_sel.min(suggestions.len().saturating_sub(1));
        let mut apply: Option<(String, bool)> = None;
        if has_focus && !self.modal_open() {
            let key =
                |ui: &mut egui::Ui, k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            // Tab skal aldri flytte fokus bort fra feltet.
            let tab = key(ui, Key::Tab);
            if !suggestions.is_empty() {
                if key(ui, Key::ArrowDown) {
                    self.suggest_sel = (self.suggest_sel + 1) % suggestions.len();
                }
                if key(ui, Key::ArrowUp) {
                    self.suggest_sel =
                        (self.suggest_sel + suggestions.len() - 1) % suggestions.len();
                }
                let chosen = &suggestions[self.suggest_sel];
                if tab {
                    apply = Some((chosen.insert.clone(), false));
                } else if key(ui, Key::Enter) {
                    apply = Some((chosen.insert.clone(), chosen.run));
                } else if key(ui, Key::Escape) {
                    self.suggest_closed = Some(self.input.clone());
                }
            } else if !self.history.is_empty() && !self.input.contains('\n') {
                // Pil opp/ned blar i det du har sendt før.
                if key(ui, Key::ArrowUp) {
                    let pos = self
                        .history_pos
                        .map_or(self.history.len() - 1, |p| p.saturating_sub(1));
                    self.history_pos = Some(pos);
                    apply = Some((self.history[pos].clone(), false));
                } else if self.history_pos.is_some() && key(ui, Key::ArrowDown) {
                    let pos = self.history_pos.unwrap_or(0) + 1;
                    if pos >= self.history.len() {
                        self.history_pos = None;
                        apply = Some((String::new(), false));
                    } else {
                        self.history_pos = Some(pos);
                        apply = Some((self.history[pos].clone(), false));
                    }
                }
            }
        }
        if has_focus && !self.modal_open() && self.drafting() && suggestions.is_empty() {
            let esc = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if esc {
                self.clear_draft_target();
            }
        }
        // Enter sender. Shift+Enter gir ny linje.
        let send = has_focus
            && apply.is_none()
            && !self.modal_open()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        if let Some((text, run)) = apply {
            self.input = text;
            self.suggest_sel = 0;
            if run {
                self.send_input(ui.ctx());
            } else {
                // Markøren til slutten av teksten.
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), input_id) {
                    let end = egui::text::CCursor::new(self.input.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ui.ctx(), input_id);
                }
            }
        }
        if !suggestions.is_empty() && has_focus && !self.modal_open() {
            self.suggestion_box(ui, input_rect, &suggestions);
        }

        let mut inp = ui.new_child(UiBuilder::new().max_rect(input_rect.shrink2(vec2(14.0, 14.0))));
        self.draft_bar(&mut inp);
        let resp = inp
            .horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("›").font(mono(16.0)).color(c.accent));
                let tip = "del en fil (eller dra den inn)";
                if icon_btn(ui, "+", tip).clicked() {
                    self.attach_dialog();
                }
                if icon_btn(ui, "☺", "emojier og klistremerker").clicked() {
                    self.open_emojis();
                }
                ui.add(
                    egui::TextEdit::multiline(&mut self.input)
                        .desired_rows(lines)
                        .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                        .hint_text(
                            RichText::new(format!("melding til {place}, eller / for kommandoer"))
                                .color(c.faint),
                        )
                        .frame(egui::Frame::NONE)
                        .font(mono(14.5))
                        .desired_width(f32::INFINITY)
                        .char_limit(4000)
                        .lock_focus(true)
                        .id(input_id),
                )
            })
            .inner;
        if resp.changed() {
            self.suggest_sel = 0;
            self.suggest_closed = None;
            self.history_pos = None;
        }
        let focused = resp.has_focus();
        let dots = match typing.as_slice() {
            [one] => typing_mark(&self.chat.card(one, "").card.typing_style, now),
            _ => typing_mark("", now),
        };
        let right = if typing_line.is_empty() {
            String::new()
        } else {
            format!("{typing_line}{dots}")
        };
        theme::frame_title(ui.painter(), input_rect, &prompt_title, &right, focused);
        if focused {
            theme::glow(ui.painter(), input_rect, theme::alpha(c.accent, 120));
        }
        if resp.changed()
            && !self.input.is_empty()
            && !self.input.starts_with('/')
            && *view == View::Room
            && now - self.last_typing > 3.0
        {
            self.last_typing = now;
            self.net.send("/typing");
        }
        if send {
            self.send_input(ui.ctx());
        }
        if self.focus_input && !self.modal_open() {
            resp.request_focus();
            self.focus_input = false;
        }
    }

    /// Tre på rad: et klikkbart brett i høyre panel mens et spill pågår.
    fn game_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let Some(game) = self.chat.game.clone() else {
            return;
        };
        let me = self.chat.my_name().to_string();
        let my_turn = !game.over && game.turn.eq_ignore_ascii_case(&me);
        let mut send = None;
        boxed(
            ui,
            "tre på rad",
            if my_turn { "din tur" } else { "" },
            my_turn,
            |ui| {
                ui.label(
                    RichText::new(format!("X {}  ·  O {}", game.x, game.o))
                        .small()
                        .color(c.dim),
                );
                ui.add_space(4.0);
                let cell = 40.0;
                let (area, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 3.0 * cell), Sense::hover());
                let x0 = area.center().x - 1.5 * cell;
                for (i, mark) in game.board.chars().enumerate() {
                    let r = Rect::from_min_size(
                        pos2(
                            x0 + (i % 3) as f32 * cell,
                            area.top() + (i / 3) as f32 * cell,
                        ),
                        vec2(cell, cell),
                    )
                    .shrink(2.0);
                    let resp = ui.interact(r, Id::unique(("ttt-cell", i)), Sense::click());
                    let free = mark == ' ';
                    let hover = free && my_turn && resp.hovered();
                    ui.painter()
                        .rect_filled(r, 2, if hover { c.select } else { c.bg });
                    ui.painter().rect_stroke(
                        r,
                        2,
                        Stroke::new(1.0, c.line),
                        egui::StrokeKind::Inside,
                    );
                    let (text, color) = match mark {
                        'X' => ("X".to_string(), c.accent),
                        'O' => ("O".to_string(), c.hot),
                        _ => ((i + 1).to_string(), c.faint),
                    };
                    let size = if free { 11.0 } else { 20.0 };
                    ui.painter().text(
                        r.center(),
                        egui::Align2::CENTER_CENTER,
                        text,
                        mono(size),
                        color,
                    );
                    if free
                        && my_turn
                        && resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                    {
                        send = Some(format!("/ttt {}", i + 1));
                    }
                }
                ui.add_space(4.0);
                let status = match (&game.winner, game.over) {
                    (Some(w), _) => format!("{w} vant!"),
                    (None, true) => "uavgjort".to_string(),
                    _ if my_turn => "din tur: klikk en rute".to_string(),
                    _ => format!("venter på {}", game.turn),
                };
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new(status).color(if my_turn { c.ok } else { c.text }));
                    if tbtn(ui, "avslutt", false).clicked() {
                        send = Some("/ttt slutt".into());
                    }
                });
            },
        );
        if let Some(cmd) = send {
            self.net.send(cmd);
        }
    }

    /// Forslag til det som står i feltet: kommandoer, navn, rom og verdier.
    fn suggestions(&self) -> Vec<Suggestion> {
        let input = self.input.as_str();
        let mut out = Vec::new();
        // `/ko` → kommandoer som passer.
        if input.starts_with('/') && !input.contains(' ') {
            let typed = input.to_lowercase();
            for c in commands::matching(input) {
                out.push(Suggestion {
                    insert: if c.instant() {
                        c.name.to_string()
                    } else {
                        format!("{} ", c.name)
                    },
                    label: c.usage(),
                    hint: c.help.to_string(),
                    run: c.instant(),
                });
            }
            for (name, args, help) in APP_COMMANDS {
                if name.starts_with(&typed) {
                    out.push(Suggestion {
                        insert: if args.is_empty() {
                            name.to_string()
                        } else {
                            format!("{name} ")
                        },
                        label: format!("{name} {args}").trim_end().to_string(),
                        hint: help.to_string(),
                        run: args.is_empty(),
                    });
                }
            }
            return out;
        }
        // `/msg ka` → navn, `/join l` → rom, `/banner h` → design …
        if let Some((cmd, rest)) = input.split_once(' ')
            && cmd.starts_with('/')
            && !rest.contains(' ')
        {
            let cmd = cmd.to_lowercase();
            let partial = rest.to_lowercase();
            let (values, run, space): (Vec<String>, bool, bool) = match cmd.as_str() {
                "/msg" | "/m" | "/emsg" => (self.known_names(), false, true),
                "/dm" | "/profil" | "/venn" | "/uvenn" | "/ttt" => {
                    (self.known_names(), true, false)
                }
                "/join" | "/j" => (
                    self.chat.rooms.iter().map(|r| r.name.clone()).collect(),
                    true,
                    false,
                ),
                "/banner" => (BANNERS.iter().map(|b| b.to_string()).collect(), true, false),
                "/effekt" => (EFFECTS.iter().map(|b| b.to_string()).collect(), true, false),
                "/ramme" => (FRAMES.iter().map(|b| b.to_string()).collect(), true, false),
                "/navnestil" => (
                    NAME_STYLES.iter().map(|b| b.to_string()).collect(),
                    true,
                    false,
                ),
                "/skrivestil" => (
                    TYPING_STYLES.iter().map(|b| b.to_string()).collect(),
                    true,
                    false,
                ),
                "/varsler" => (
                    ["alle", "nevninger", "av"].map(String::from).to_vec(),
                    true,
                    false,
                ),
                "/ikon" => (
                    crate::icon::ICONS.iter().map(|b| b.to_string()).collect(),
                    true,
                    false,
                ),
                "/lydtavle" | "/inngangslyd" => (
                    self.chat
                        .assets
                        .iter()
                        .filter(|a| a.kind == "lyd")
                        .map(|a| a.name.clone())
                        .collect(),
                    true,
                    false,
                ),
                "/kast" | "/inviter" | "/blokker" | "/utesteng" | "/fjern" => {
                    (self.known_names(), false, false)
                }
                "/stum" => (self.known_names(), false, true),
                "/farge" | "/aksent" => (
                    rust_chat::COLORS
                        .iter()
                        .map(|(n, _)| n.to_string())
                        .collect(),
                    true,
                    false,
                ),
                "/tema" | "/fosfor" => (
                    theme::PALETTES.iter().map(|p| p.name.to_string()).collect(),
                    true,
                    false,
                ),
                "/avatar" => (AVATARS.iter().map(|a| a.to_string()).collect(), true, false),
                _ => (Vec::new(), false, false),
            };
            let usage = commands::ALL
                .iter()
                .find(|c| c.name == cmd && !c.args.is_empty())
                .map(|c| format!("{} {}", c.args, c.help))
                .unwrap_or_default();
            for v in values
                .into_iter()
                .filter(|v| v.to_lowercase().starts_with(&partial))
            {
                out.push(Suggestion {
                    insert: format!("{cmd} {v}{}", if space { " " } else { "" }),
                    label: v,
                    hint: usage.clone(),
                    run,
                });
            }
            return out;
        }
        // `hei @ka` → navn å nevne.
        if let Some(word) = input.rsplit(' ').next()
            && let Some(partial) = word.strip_prefix('@')
        {
            let partial = partial.to_lowercase();
            let head = &input[..input.len() - word.len()];
            let mut names = self.known_names();
            names.push(rust_chat::bot::BOT_NAME.to_string());
            for n in names
                .into_iter()
                .filter(|n| n.to_lowercase().starts_with(&partial))
            {
                out.push(Suggestion {
                    insert: format!("{head}@{n} "),
                    label: format!("@{n}"),
                    hint: "nevn".into(),
                    run: false,
                });
            }
        }
        out
    }

    /// Navn appen kjenner: i rommet, venner, samtaler og forespørsler. Uten meg selv.
    fn known_names(&self) -> Vec<String> {
        let me = lower(self.chat.my_name());
        let mut seen = std::collections::HashSet::new();
        self.chat
            .users
            .iter()
            .map(|u| u.name.clone())
            .chain(self.chat.friends.iter().map(|f| f.name.clone()))
            .chain(self.chat.dm_list().into_iter().map(|(n, _)| n))
            .chain(self.chat.incoming.iter().cloned())
            .filter(|n| lower(n) != me && n != rust_chat::bot::BOT_NAME)
            .filter(|n| seen.insert(lower(n)))
            .collect()
    }

    /// Tegner forslagene i en ramme rett over inndatafeltet.
    fn suggestion_box(&mut self, ui: &mut egui::Ui, input_rect: Rect, items: &[Suggestion]) {
        let c = p();
        const MAX_ROWS: usize = 9;
        let row_h = 22.0;
        let first = self.suggest_sel.saturating_sub(MAX_ROWS - 1);
        let shown = items.len().min(MAX_ROWS);
        let longest = |f: fn(&Suggestion) -> &str, max: usize| {
            let n = items.iter().map(|s| f(s).chars().count()).max();
            n.unwrap_or(0).min(max) as f32
        };
        // Bred nok til den lengste kommandoen og den lengste forklaringen.
        let need = 60.0 + (longest(|s| &s.label, 28) + 3.0) * 8.1 + longest(|s| &s.hint, 60) * 7.25;
        let width = need.clamp(360.0, input_rect.width().max(360.0));
        let height = shown as f32 * row_h + 26.0;
        let rect = Rect::from_min_size(
            pos2(input_rect.left(), input_rect.top() - height - 8.0),
            vec2(width, height),
        );
        let label_w = items
            .iter()
            .map(|s| s.label.chars().count())
            .max()
            .unwrap_or(0)
            .min(28);
        let mut clicked = None;
        egui::Area::new(Id::unique("suggestions"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .show(ui.ctx(), |ui| {
                ui.painter().rect_filled(rect, 4, c.panel);
                let mut y = rect.top() + 14.0;
                for (i, item) in items.iter().enumerate().skip(first).take(MAX_ROWS) {
                    let row =
                        Rect::from_min_size(pos2(rect.left() + 6.0, y), vec2(width - 12.0, row_h));
                    let resp = ui.interact(row, Id::unique(("suggestion", i)), Sense::click());
                    let sel = i == self.suggest_sel;
                    if sel {
                        ui.painter().rect_filled(row, 2, c.select);
                    } else if resp.hovered() {
                        ui.painter()
                            .rect_filled(row, 2, theme::alpha(c.select, 140));
                    }
                    let mid = row.center().y;
                    ui.painter().text(
                        pos2(row.left() + 6.0, mid),
                        egui::Align2::LEFT_CENTER,
                        if sel { "▶" } else { " " },
                        mono(12.0),
                        c.accent,
                    );
                    let label: String = item.label.chars().take(28).collect();
                    ui.painter().text(
                        pos2(row.left() + 22.0, mid),
                        egui::Align2::LEFT_CENTER,
                        format!("{label:<label_w$}"),
                        mono(13.5),
                        if sel { c.accent } else { c.text },
                    );
                    let cw = 13.5 * 0.6;
                    // Samme forklaring på flere linjer (verdier til én kommando) vises én gang.
                    let repeated = i > first && items[i - 1].hint == item.hint;
                    ui.painter().text(
                        pos2(row.left() + 22.0 + (label_w as f32 + 3.0) * cw, mid),
                        egui::Align2::LEFT_CENTER,
                        if repeated { "" } else { item.hint.as_str() },
                        mono(12.0),
                        c.dim,
                    );
                    if resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        clicked = Some(i);
                    }
                    y += row_h;
                }
                let more = if items.len() > MAX_ROWS {
                    format!("{}/{}", self.suggest_sel + 1, items.len())
                } else {
                    String::new()
                };
                theme::frame_title(ui.painter(), rect, "forslag  tab · ↵ · esc", &more, true);
            });
        if let Some(i) = clicked {
            let item = &items[i];
            self.input = item.insert.clone();
            self.focus_input = true;
            if item.run {
                self.send_input(ui.ctx());
            }
        }
    }

    fn modal_open(&self) -> bool {
        self.show_card.is_some()
            || self.editor.is_some()
            || self.palette.is_some()
            || self.share_picker.is_some()
            || self.social_open()
    }

    fn friends_view(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let full = ui.max_rect().shrink2(vec2(0.0, 0.0));
        let frame = Rect::from_min_max(full.min + vec2(0.0, 6.0), full.max);
        let mut ui = ui.new_child(UiBuilder::new().max_rect(frame.shrink2(vec2(18.0, 18.0))));
        let pending = self.chat.incoming.len() + self.chat.outgoing.len();
        ui.horizontal(|ui| {
            for (t, label) in [
                (FriendsTab::Online, "pålogget".to_string()),
                (FriendsTab::All, "alle".to_string()),
                (
                    FriendsTab::Pending,
                    if pending > 0 {
                        format!("ventende {pending}")
                    } else {
                        "ventende".into()
                    },
                ),
                (FriendsTab::Add, "+ legg til".to_string()),
            ] {
                if tbtn(ui, &label, self.friends_tab == t).clicked() {
                    self.friends_tab = t;
                }
            }
        });
        ui.add_space(12.0);
        let total = self.chat.friends.len();
        let online = self.chat.friends.iter().filter(|f| f.online).count();
        theme::frame_title(
            ui.painter(),
            frame,
            "venner",
            &format!("{online}/{total} pålogget"),
            true,
        );

        if self.chat.logged_in.is_none() {
            ui.label(RichText::new("[!] venner krever en bruker").color(c.hot));
            ui.label(RichText::new("logg ut og lag en bruker for å legge til venner, få lagrede meldinger og et eget profilkort.").color(c.dim));
            return;
        }
        match self.friends_tab {
            FriendsTab::Add => {
                ui.label(
                    RichText::new("skriv brukernavnet til en registrert bruker:").color(c.dim),
                );
                ui.add_space(6.0);
                let r = prompt(&mut ui, "venn", &mut self.add_friend, "brukernavn", false);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(8.0);
                let send = ui
                    .horizontal(|ui| {
                        ui.add_space(9.0 * 8.0);
                        big_button(ui, "send forespørsel ↵", !self.add_friend.trim().is_empty())
                    })
                    .inner;
                if (send || enter) && !self.add_friend.trim().is_empty() {
                    self.net.send(format!("/venn {}", self.add_friend.trim()));
                    self.add_friend.clear();
                }
                if let Some(s) = &self.chat.last_system {
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("-!- {s}")).color(c.dim));
                }
            }
            FriendsTab::Pending => {
                let incoming = self.chat.incoming.clone();
                let outgoing = self.chat.outgoing.clone();
                if incoming.is_empty() && outgoing.is_empty() {
                    ui.label(RichText::new("ingen ventende forespørsler.").color(c.faint));
                }
                for n in incoming {
                    let actions = [
                        ("godta", format!("/venn {n}")),
                        ("avslå", format!("/uvenn {n}")),
                    ];
                    self.friend_row(&mut ui, &n, "vil bli venn med deg", &actions);
                }
                for n in outgoing {
                    self.friend_row(
                        &mut ui,
                        &n,
                        "forespørsel sendt",
                        &[("angre", format!("/uvenn {n}"))],
                    );
                }
            }
            tab => {
                let friends: Vec<_> = self
                    .chat
                    .friends
                    .iter()
                    .filter(|f| tab == FriendsTab::All || f.online)
                    .cloned()
                    .collect();
                if friends.is_empty() {
                    let t = if tab == FriendsTab::All {
                        "ingen venner ennå. trykk «+ legg til»."
                    } else {
                        "ingen venner er pålogget akkurat nå."
                    };
                    ui.label(RichText::new(t).color(c.faint));
                }
                for f in friends {
                    let sub = if !f.status.is_empty() {
                        f.status.clone()
                    } else if f.online {
                        "pålogget".into()
                    } else {
                        "frakoblet".into()
                    };
                    let n = f.name.clone();
                    self.friend_row(
                        &mut ui,
                        &f.name,
                        &sub,
                        &[
                            ("melding", format!("dm:{n}")),
                            ("fjern", format!("/uvenn {n}")),
                        ],
                    );
                }
            }
        }
    }

    fn friend_row(&mut self, ui: &mut egui::Ui, name: &str, sub: &str, actions: &[(&str, String)]) {
        let c = p();
        let info = self.chat.card(name, "");
        let online = self.chat.cards.get(&lower(name)).map(|c| c.online);
        let mut action = None;
        let resp = row(ui, false, |ui| {
            card::avatar(ui, 34.0, &info, online);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(name).color(theme::named(&info.color)));
                ui.label(RichText::new(sub).small().color(c.dim));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (label, cmd) in actions.iter().rev() {
                    if tbtn(ui, label, false).clicked() {
                        action = Some(cmd.clone());
                    }
                }
            });
        });
        match action {
            Some(cmd) => match cmd.strip_prefix("dm:") {
                Some(n) => self.open_dm(n),
                None => self.net.send(cmd),
            },
            None if resp.clicked() => self.show_card = Some(name.to_string()),
            None => {}
        }
    }

    // ── Vinduer oppå ───────────────────────────────────────────────

    fn shortcuts(&mut self, ctx: &egui::Context) {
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
        let c = p();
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
        self.share_modal(ctx);
        self.social_modals(ctx);
        if let Some(banner) = self.editor_pick.take() {
            self.pick_card_image(banner);
        }
        let _ = c;
    }

    fn palette_items(&self, query: &str) -> Vec<Item> {
        let q = query.trim().to_lowercase();
        let mut items = Vec::new();
        for r in &self.chat.rooms {
            items.push(Item {
                kind: '#',
                label: r.name.clone(),
                hint: format!("{} her", r.users),
                action: Action::Room(r.name.clone()),
            });
        }
        let mut people: Vec<String> = self.chat.dm_list().into_iter().map(|(n, _)| n).collect();
        for f in &self.chat.friends {
            if !people.iter().any(|p| p.eq_ignore_ascii_case(&f.name)) {
                people.push(f.name.clone());
            }
        }
        for u in &self.chat.users {
            if !people.iter().any(|p| p.eq_ignore_ascii_case(&u.name))
                && u.name != self.chat.my_name()
                && u.name != rust_chat::bot::BOT_NAME
            {
                people.push(u.name.clone());
            }
        }
        for n in people {
            let online = self.chat.cards.get(&lower(&n)).is_some_and(|c| c.online);
            items.push(Item {
                kind: '@',
                label: n.clone(),
                hint: if online {
                    "pålogget".into()
                } else {
                    "melding".into()
                },
                action: Action::Dm(n),
            });
        }
        items.push(Item {
            kind: '>',
            label: if self.share.is_some() {
                "stopp skjermdeling".into()
            } else {
                "del skjermen".into()
            },
            hint: "/skjerm".into(),
            action: Action::Share,
        });
        items.push(Item {
            kind: '>',
            label: "venner".into(),
            hint: "^F".into(),
            action: Action::Friends,
        });
        items.push(Item {
            kind: '>',
            label: "rediger profil".into(),
            hint: "^P".into(),
            action: Action::Profile,
        });
        for pal in theme::PALETTES {
            items.push(Item {
                kind: '>',
                label: format!("fosfor {}", pal.name),
                hint: "farger".into(),
                action: Action::Phosphor(pal.name),
            });
        }
        items.push(Item {
            kind: '>',
            label: if theme::crt() {
                "crt av".into()
            } else {
                "crt på".into()
            },
            hint: "skannlinjer".into(),
            action: Action::Crt,
        });
        items.push(Item {
            kind: '>',
            label: "logg ut".into(),
            hint: String::new(),
            action: Action::Logout,
        });

        // `#navn` på et rom som ikke finnes: bli med i (lag) det.
        let (prefix, rest) = match q.chars().next() {
            Some(ch @ ('#' | '@' | '>')) => (Some(ch), q[1..].trim().to_string()),
            _ => (None, q.clone()),
        };
        let mut out: Vec<Item> = items
            .into_iter()
            .filter(|i| {
                prefix.is_none_or(|p| p == i.kind) && i.label.to_lowercase().contains(&rest)
            })
            .collect();
        if prefix == Some('#') && !rest.is_empty() && !out.iter().any(|i| i.label == rest) {
            out.insert(
                0,
                Item {
                    kind: '#',
                    label: rest.clone(),
                    hint: "nytt rom".into(),
                    action: Action::Room(rest),
                },
            );
        }
        out
    }

    fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Room(r) => {
                if r != self.chat.room {
                    self.net.send(format!("/join {r}"));
                }
                self.chat.view = View::Room;
                self.focus_input = true;
            }
            Action::Dm(n) => self.open_dm(&n),
            Action::Friends => self.chat.view = View::Friends,
            Action::Profile => self.open_editor(),
            Action::Phosphor(name) => self.set_phosphor(ctx, name),
            Action::Crt => self.toggle_crt(),
            Action::Share if self.share.is_some() => self.stop_share(true),
            Action::Share => self.ask_share(),
            Action::Logout => self.logout(),
        }
    }

    fn palette_modal(&mut self, ctx: &egui::Context) {
        let c = p();
        let Some(mut pal) = self.palette.take() else {
            return;
        };
        let items = self.palette_items(&pal.query);
        pal.selected = pal.selected.min(items.len().saturating_sub(1));
        if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
            pal.selected = (pal.selected + 1).min(items.len().saturating_sub(1));
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
            pal.selected = pal.selected.saturating_sub(1);
        }
        let mut run = None;
        let mut keep = true;
        let area = egui::Area::new(Id::unique("palette-area"))
            .anchor(egui::Align2::CENTER_TOP, vec2(0.0, 110.0));
        let resp = egui::Modal::new(Id::unique("palette"))
            .area(area)
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(Margin {
                left: 16,
                right: 16,
                top: 18,
                bottom: 12,
            }))
            .backdrop_color(theme::backdrop())
            .show(ctx, |ui| {
                ui.set_width(520.0);
                let r = ui
                    .horizontal(|ui| {
                        ui.label(RichText::new("›").font(mono(16.0)).color(c.accent));
                        ui.add(
                            egui::TextEdit::singleline(&mut pal.query)
                                .hint_text(RichText::new("#rom  @person  >handling").color(c.faint))
                                .frame(egui::Frame::NONE)
                                .font(mono(15.0))
                                .desired_width(f32::INFINITY),
                        )
                    })
                    .inner;
                r.request_focus();
                if r.changed() {
                    pal.selected = 0;
                }
                ui.add_space(8.0);
                for (i, item) in items.iter().take(12).enumerate() {
                    let sel = i == pal.selected;
                    let resp = row(ui, sel, |ui| {
                        let kc = match item.kind {
                            '#' => c.accent,
                            '@' => c.ok,
                            _ => c.hot,
                        };
                        ui.label(RichText::new(item.kind.to_string()).color(kc));
                        ui.label(RichText::new(&item.label).color(if sel {
                            c.accent
                        } else {
                            c.text
                        }));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(&item.hint).small().color(c.faint));
                        });
                    });
                    if resp.clicked() {
                        run = Some(item.action.clone());
                    }
                }
                if items.is_empty() {
                    ui.label(RichText::new("  ingen treff").color(c.faint));
                }
                if ui.input(|i| i.key_pressed(Key::Enter))
                    && let Some(item) = items.get(pal.selected)
                {
                    run = Some(item.action.clone());
                }
                let rect = ui.min_rect().expand2(vec2(16.0, 14.0));
                theme::frame_title(
                    ui.painter(),
                    rect,
                    "hopp til",
                    "↑↓ velg · ↵ åpne · esc",
                    true,
                );
            });
        if resp.should_close() {
            keep = false;
        }
        if let Some(a) = run {
            keep = false;
            self.run_action(ctx, a);
        }
        if keep {
            self.palette = Some(pal);
        } else {
            self.focus_input = true;
        }
    }

    fn editor_modal(&mut self, ctx: &egui::Context) {
        let c = p();
        let Some(me) = self.chat.me.clone() else {
            return;
        };
        let guest = self.chat.logged_in.is_none();
        let mut close = false;
        let mut save = false;
        let mut pick_req: Option<bool> = None;
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        let resp = egui::Modal::new(Id::unique("editor"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(Margin {
                left: 22,
                right: 22,
                top: 24,
                bottom: 18,
            }))
            .backdrop_color(theme::backdrop())
            .show(ctx, |ui| {
                if guest {
                    ui.set_width(420.0);
                    ui.label(RichText::new("[!] profilen lagres på brukeren din").color(c.hot));
                    ui.label(
                        RichText::new("lag en bruker for å designe et eget profilkort.")
                            .color(c.dim),
                    );
                    ui.add_space(10.0);
                    if tbtn(ui, "lukk", false).clicked() {
                        close = true;
                    }
                    let rect = ui.min_rect().expand2(vec2(22.0, 20.0));
                    theme::frame_title(ui.painter(), rect, "rediger profil", "", true);
                    return;
                }
                let body_h = (ctx.content_rect().height() - 210.0).clamp(220.0, 420.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(420.0);
                        ui.horizontal(|ui| {
                            for (i, name) in ["utseende", "farger", "banner", "tekst"]
                                .into_iter()
                                .enumerate()
                            {
                                if tbtn(ui, name, ed.tab == i).clicked() {
                                    ed.tab = i;
                                }
                            }
                        });
                        ui.add_space(2.0);
                        let accent =
                            theme::hex(&ed.card.accent).unwrap_or_else(|| theme::named(&ed.color));
                        let sample = CardInfo {
                            name: me.name.clone(),
                            color: ed.color.clone(),
                            card: ed.card.clone(),
                            registered: true,
                            online: true,
                        };
                        egui::ScrollArea::vertical()
                            .id_salt(("editor-tab", ed.tab))
                            .max_height(body_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_width(410.0);
                                ui.set_min_height(body_h);
                                match ed.tab {
                                    0 => {
                                        section(ui, "avatar");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                            if pick(ui, ed.card.avatar.is_empty(), "Aa")
                                                .on_hover_text("initialer")
                                                .clicked()
                                            {
                                                ed.card.avatar.clear();
                                            }
                                            for e in AVATARS {
                                                if pick(ui, ed.card.avatar == e, e).clicked() {
                                                    ed.card.avatar = e.to_string();
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            if tbtn(ui, "velg bilde …", false).clicked() {
                                                pick_req = Some(false);
                                            }
                                            if !ed.card.avatar_file.is_empty()
                                                && tbtn(ui, "fjern", false).clicked()
                                            {
                                                ed.card.avatar_file.clear();
                                            }
                                            if !ed.card.avatar_file.is_empty() {
                                                ui.label(
                                                    RichText::new("bilde valgt").small().color(c.ok),
                                                );
                                            }
                                        });
                                        section(ui, "ramme");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                            for f in FRAMES {
                                                let value = if f == "ingen" { "" } else { f };
                                                let tile = CardInfo {
                                                    card: Card {
                                                        frame: value.to_string(),
                                                        ..sample.card.clone()
                                                    },
                                                    ..sample.clone()
                                                };
                                                let sel = ed.card.frame == value;
                                                if card::frame_tile(ui, &tile, f, sel).clicked() {
                                                    ed.card.frame = value.to_string();
                                                }
                                            }
                                        });
                                        section(ui, "navnestil");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                            for st in NAME_STYLES {
                                                let value = if st == "ingen" { "" } else { st };
                                                let sel = ed.card.name_style == value;
                                                if card::name_tile(ui, &me.name, value, &sample, sel)
                                                    .clicked()
                                                {
                                                    ed.card.name_style = value.to_string();
                                                }
                                            }
                                        });
                                    }
                                    1 => {
                                        section(ui, "navnefarge");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                                            for (name, [r, g, b]) in rust_chat::COLORS {
                                                let col = Color32::from_rgb(r, g, b);
                                                let (rect, resp) = ui
                                                    .allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                                                ui.painter().rect_filled(rect.shrink(3.0), 1, col);
                                                if ed.color == name {
                                                    ui.painter().rect_stroke(
                                                        rect,
                                                        2,
                                                        Stroke::new(1.5, c.text),
                                                        egui::StrokeKind::Inside,
                                                    );
                                                }
                                                if resp.on_hover_text(name).clicked() {
                                                    ed.color = name.to_string();
                                                }
                                            }
                                        });
                                        section(ui, "aksent");
                                        ui.horizontal(|ui| {
                                            let mut a = accent;
                                            ui.label(RichText::new("aksent  ").color(c.faint));
                                            if egui::color_picker::color_edit_button_srgba(
                                                ui,
                                                &mut a,
                                                egui::color_picker::Alpha::Opaque,
                                            )
                                            .changed()
                                            {
                                                ed.card.accent = theme::to_hex(a);
                                            }
                                            if !ed.card.accent.is_empty()
                                                && tbtn(ui, "nullstill", false).clicked()
                                            {
                                                ed.card.accent.clear();
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            let mut a2 = theme::hex(&ed.card.accent2).unwrap_or(accent);
                                            ui.label(RichText::new("aksent 2").color(c.faint));
                                            if egui::color_picker::color_edit_button_srgba(
                                                ui,
                                                &mut a2,
                                                egui::color_picker::Alpha::Opaque,
                                            )
                                            .changed()
                                            {
                                                ed.card.accent2 = theme::to_hex(a2);
                                            }
                                            if !ed.card.accent2.is_empty()
                                                && tbtn(ui, "fjern", false).clicked()
                                            {
                                                ed.card.accent2.clear();
                                            }
                                        });
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(
                                                "aksent 2 gir en fargeovergang i kanten og tittelen på kortet.",
                                            )
                                            .small()
                                            .color(c.faint),
                                        );
                                    }
                                    2 => {
                                        section(ui, "banner");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                            for b in BANNERS {
                                                let (rect, r) = ui
                                                    .allocate_exact_size(vec2(72.0, 30.0), Sense::click());
                                                card::draw_banner(ui.painter(), rect, b, accent);
                                                let selected = ed.card.banner == b
                                                    || (ed.card.banner.is_empty() && b == "ren");
                                                let stroke = if selected {
                                                    Stroke::new(1.5, c.accent)
                                                } else {
                                                    Stroke::new(1.0, c.line)
                                                };
                                                ui.painter().rect_stroke(
                                                    rect,
                                                    2,
                                                    stroke,
                                                    egui::StrokeKind::Outside,
                                                );
                                                if r.on_hover_text(b)
                                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                    .clicked()
                                                {
                                                    ed.card.banner = b.to_string();
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            if tbtn(ui, "velg bilde …", false).clicked() {
                                                pick_req = Some(true);
                                            }
                                            if !ed.card.banner_file.is_empty()
                                                && tbtn(ui, "fjern", false).clicked()
                                            {
                                                ed.card.banner_file.clear();
                                            }
                                            if !ed.card.banner_file.is_empty() {
                                                ui.label(
                                                    RichText::new("bilde valgt").small().color(c.ok),
                                                );
                                            }
                                        });
                                        section(ui, "effekt");
                                        ui.horizontal_wrapped(|ui| {
                                            for e in EFFECTS {
                                                let sel = ed.card.effect == e
                                                    || (ed.card.effect.is_empty() && e == "ingen");
                                                if tbtn(ui, e, sel).clicked() {
                                                    ed.card.effect = if e == "ingen" {
                                                        String::new()
                                                    } else {
                                                        e.to_string()
                                                    };
                                                }
                                            }
                                        });
                                    }
                                    _ => {
                                        section(ui, "status");
                                        prompt(
                                            ui,
                                            "status",
                                            &mut ed.card.status,
                                            "hva driver du med?",
                                            false,
                                        );
                                        section(ui, "når du skriver");
                                        let now = ui.input(|i| i.time);
                                        ui.horizontal_wrapped(|ui| {
                                            for st in TYPING_STYLES {
                                                let sel = ed.card.typing_style == st
                                                    || (ed.card.typing_style.is_empty()
                                                        && st == "ingen");
                                                let mark = if sel {
                                                    typing_mark(st, now)
                                                } else {
                                                    String::new()
                                                };
                                                let name = if st == "ingen" { "prikker" } else { st };
                                                if tbtn(ui, &format!("{name}{mark}"), sel).clicked() {
                                                    ed.card.typing_style = st.to_string();
                                                }
                                            }
                                        });
                                        ui.ctx().request_repaint_after(Duration::from_millis(200));
                                        section(ui, "inngangslyd i tale");
                                        ui.horizontal_wrapped(|ui| {
                                            let none = ed.card.entry_sound.is_empty();
                                            if tbtn(ui, "ingen", none).clicked() {
                                                ed.card.entry_sound.clear();
                                            }
                                            for a in self.chat.assets.iter().filter(|a| a.kind == "lyd") {
                                                let sel = ed.card.entry_sound == a.name;
                                                if tbtn(ui, &a.name, sel).clicked() {
                                                    ed.card.entry_sound = a.name.clone();
                                                    crate::media::play(&a.file);
                                                }
                                            }
                                        });
                                        section(ui, "om meg");
                                        ui.add(
                                            egui::TextEdit::multiline(&mut ed.card.bio)
                                                .hint_text(RichText::new("fortell litt om deg selv").color(c.faint))
                                                .desired_rows(7)
                                                .desired_width(f32::INFINITY)
                                                .char_limit(rust_chat::protocol::MAX_BIO),
                                        );
                                        let n = ed.card.bio.chars().count();
                                        let max = rust_chat::protocol::MAX_BIO;
                                        ui.with_layout(
                                            Layout::top_down(Align::Max),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!("{n}/{max}"))
                                                        .small()
                                                        .color(if n + 20 >= max {
                                                            c.hot
                                                        } else {
                                                            c.faint
                                                        }),
                                                );
                                            },
                                        );
                                    }
                                }
                            });
                    });
                    ui.add_space(22.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("forhåndsvisning").small().color(c.faint));
                        ui.add_space(10.0);
                        let preview = CardInfo {
                            name: me.name.clone(),
                            color: ed.color.clone(),
                            card: ed.card.clone(),
                            registered: true,
                            online: true,
                        };
                        egui::ScrollArea::vertical()
                            .id_salt("editor-preview")
                            .max_height(body_h)
                            .auto_shrink([true, true])
                            .show(ui, |ui| {
                                ui.set_width(340.0);
                                ui.set_min_height(body_h);
                                // Litt luft så glød og avatarramme ikke klippes.
                                ui.add_space(6.0);
                                if card::draw_card(ui, &preview, 332.0) {
                                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                                }
                                ui.add_space(6.0);
                            });
                    });
                });
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if big_button(ui, "lagre ↵", true) {
                        save = true;
                    }
                    ui.add_space(8.0);
                    if tbtn(ui, "avbryt", false).clicked() {
                        close = true;
                    }
                });
                let rect = ui.min_rect().expand2(vec2(22.0, 22.0));
                theme::frame_title(ui.painter(), rect, "rediger profil", "esc lukker", true);
            });
        if pick_req.is_some() {
            self.editor_pick = pick_req;
        }
        if save && let Some(ed) = &self.editor {
            let (cd, o) = (&ed.card, &ed.original);
            for (cmd, new, old) in [
                ("status", &cd.status, &o.status),
                ("bio", &cd.bio, &o.bio),
                ("avatar", &cd.avatar, &o.avatar),
                ("banner", &cd.banner, &o.banner),
                ("aksent", &cd.accent, &o.accent),
                ("effekt", &cd.effect, &o.effect),
                ("ramme", &cd.frame, &o.frame),
                ("navnestil", &cd.name_style, &o.name_style),
                ("aksent2", &cd.accent2, &o.accent2),
                ("skrivestil", &cd.typing_style, &o.typing_style),
                ("inngangslyd", &cd.entry_sound, &o.entry_sound),
                ("avatarbilde", &cd.avatar_file, &o.avatar_file),
                ("bannerbilde", &cd.banner_file, &o.banner_file),
            ] {
                if new != old {
                    self.net.send(format!("/{cmd} {}", new.trim()));
                }
            }
            if ed.color != ed.original_color {
                self.net.send(format!("/farge {}", ed.color));
            }
            close = true;
        }
        if close || resp.should_close() {
            self.editor = None;
            self.focus_input = true;
        }
    }
}

const AVATARS: [&str; 20] = [
    "😀", "😎", "🤖", "👾", "🦊", "🐱", "🐸", "🐼", "🦄", "🔥", "⚡", "🌙", "⭐", "🍕", "🎮", "🎧",
    "🚀", "💀", "👑", "🌈",
];

fn view_key(v: &View) -> String {
    match v {
        View::Room => "rom".into(),
        View::Dm(p) => format!("dm-{p}"),
        View::Friends => "venner".into(),
    }
}

impl ChatApp {
    /// Utviklerhjelp for skjermbilder uten å klikke. `RUST_CHAT_SHOT_VIEW` kan være
    /// `friends`, `card:navn`, `dm:navn`, `editor`, `palette`, `fosfor:navn`,
    /// `input:tekst` (skriv i feltet), `send:tekst` (send det),
    /// `login:navn:passord` eller `login:navn:feil:riktig`.
    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, view, next)) = self.shot.clone() else {
            return;
        };
        let t = ctx.input(|i| i.time);
        ctx.request_repaint_after(Duration::from_millis(100));
        if t < next {
            return;
        }
        let mut then = |view: &str| self.shot = Some((path.clone(), view.to_string(), t + 2.0));
        if let Some((first, rest)) = view.split_once(',') {
            // Flere steg: `fosfor:grønn,card:kari`.
            then(rest);
            let first = first.to_string();
            self.shot_step(ctx, &first);
            return;
        }
        if view == "shot" {
            self.shot = Some((path.clone(), "venter".into(), f64::INFINITY));
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                let _ =
                    image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8);
                std::process::exit(0);
            });
            return;
        }
        if let Some(rest) = view.strip_prefix("login:") {
            let parts: Vec<String> = rest.split(':').map(str::to_string).collect();
            match parts.get(2) {
                Some(right) => then(&format!("retry:{right}")),
                None => then("shot"),
            }
            self.name = parts[0].clone();
            self.password = parts.get(1).cloned().unwrap_or_default();
            self.submit_login();
            return;
        }
        if let Some(pw) = view.strip_prefix("retry:") {
            then("shot");
            self.password = pw.to_string();
            self.submit_login();
            return;
        }
        then("shot");
        self.shot_step(ctx, &view);
    }

    fn shot_step(&mut self, ctx: &egui::Context, view: &str) {
        if view == "friends" {
            self.chat.view = View::Friends;
        } else if let Some(n) = view.strip_prefix("card:") {
            self.show_card = Some(n.to_string());
        } else if let Some(n) = view.strip_prefix("dm:") {
            let n = n.to_string();
            self.open_dm(&n);
        } else if view == "editor" {
            self.open_editor();
        } else if let Some((how, at)) = view.split_once('@') {
            // `pek@400x300` flytter pekeren, `klikk@400x300` klikker.
            let (x, y) = at.split_once('x').unwrap_or((at, "0"));
            let pos = pos2(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
            self.fake_input.push(egui::Event::PointerMoved(pos));
            for pressed in [true, false] {
                if how == "klikk" {
                    self.fake_input.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
        } else if view == "eldre" {
            let at = self.chat.view.clone();
            self.handle_clicks(ctx, vec![messages::Click::Older], &at);
        } else if view == "skjul" {
            varsel::hide_app();
        } else if view == "lukk" {
            // Som den røde knappen: appen skal leve videre.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if view == "velger" {
            self.open_emojis();
        } else if view == "lydtavle" {
            self.open_soundboard();
        } else if let Some(path) = view.strip_prefix("fil:") {
            self.share_file(std::path::Path::new(path));
        } else if view == "palette" {
            self.palette = Some(Palette::default());
        } else if let Some(n) = view.strip_prefix("fosfor:") {
            self.set_phosphor(ctx, n);
        } else if let Some(rest) = view.strip_prefix("logginn:") {
            let (name, pw) = rest.split_once(':').unwrap_or((rest, ""));
            self.name = name.to_string();
            self.password = pw.to_string();
            self.submit_login();
        } else if view == "del" {
            // Deler den første skjermen uten å spørre (bare for testbildet).
            if let Some(d) = screen::displays().first() {
                self.start_share(d.id, ctx.input(|i| i.time));
            }
        } else if view == "stor" {
            if let Some(w) = &mut self.watching {
                w.big = true;
            }
        } else if let Some(text) = view.strip_prefix("input:") {
            self.input = text.to_string();
            self.focus_input = true;
        } else if let Some(text) = view.strip_prefix("send:") {
            self.input = text.to_string();
            self.send_input(ctx);
        }
    }
}

/// Ser brukeren på vinduet nå?
fn in_use(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let v = i.viewport();
        i.focused
            && v.focused != Some(false)
            && v.minimized != Some(true)
            && v.visible() != Some(false)
    })
}

impl ChatApp {
    fn show_note(&self, note: &varsel::Note) {
        let show = match config::setting("varsler").as_deref() {
            Some("av") => false,
            Some("alle") => true,
            _ => note.personal,
        };
        if show && (self.shot.is_none() || std::env::var_os("RUST_CHAT_VARSEL_TEST").is_some()) {
            varsel::show(note);
        }
    }

    /// Svar skrevet rett i et varsel, og klikk på det.
    fn answer_notes(&mut self, ctx: &egui::Context) {
        use varsel::About;
        for a in varsel::answers() {
            let Some(text) = a.reply else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                match a.about {
                    About::Dm { name, .. } => self.open_dm(&name),
                    About::Room { room, .. } => {
                        if room != self.chat.room {
                            self.net.send(format!("/join {room}"));
                        }
                        self.chat.view = View::Room;
                    }
                    About::Friends => self.chat.view = View::Friends,
                }
                continue;
            };
            let text = text
                .trim()
                .replace('\n', &rust_chat::protocol::NEWLINE.to_string());
            if text.is_empty() {
                continue;
            }
            if !self.connected || self.chat.me.is_none() {
                // Si fra der brukeren ser det, så svaret ikke bare forsvinner.
                varsel::show(&varsel::Note {
                    title: "Svaret ble ikke sendt".into(),
                    body: format!("Ingen forbindelse: {text}"),
                    about: a.about,
                    personal: true,
                });
                continue;
            }
            match a.about {
                About::Dm { name, .. } => self.net.send(format!("/msg {name} {text}")),
                About::Room { room, id } => {
                    if room != self.chat.room {
                        self.net.send(format!("/join {room}"));
                    }
                    self.net.send(format!("/svar {id} {text}"));
                }
                About::Friends => {}
            }
        }
    }

    /// Lukker man vinduet mens man er innlogget, lever appen videre og gir varsler.
    /// Cmd+Q og /avslutt avslutter den.
    fn keep_running(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.screen == Screen::Main
            && varsel::hide_app()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
    }
}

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
        self.poll(ctx);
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
        self.screenshot(&ctx);
        self.shortcuts(&ctx);
        self.status_bar(ui);
        match self.screen {
            Screen::Login => {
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
                for path in dropped {
                    self.share_file(&path);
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
                    self.paste_image(&img);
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

impl ChatApp {
    /// Statuslinja øverst. På Mac er tittellinja skjult, så den kan dras i og
    /// gir plass til trafikklysene til venstre.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let c = p();
        egui::Panel::top("status")
            .exact_size(30.0)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(c.panel))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                let drag = ui.interact(rect, Id::unique("titlebar-drag"), Sense::click_and_drag());
                if drag.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                }
                let left = if cfg!(target_os = "macos") {
                    84.0
                } else {
                    12.0
                };
                let font = mono(12.0);
                let painter = ui.painter();
                let y = rect.center().y;
                painter.text(
                    pos2(rect.left() + left, y),
                    egui::Align2::LEFT_CENTER,
                    "▙ RUST CHAT",
                    font.clone(),
                    c.hot,
                );
                let place = match (&self.screen, &self.chat.view) {
                    (Screen::Login, _) => "innlogging".to_string(),
                    (_, View::Room) => format!("#{}", self.chat.room),
                    (_, View::Dm(p)) => format!("@{}", self.display_name(p)),
                    (_, View::Friends) => "venner".to_string(),
                };
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    place,
                    font.clone(),
                    c.dim,
                );
                let now = chrono::Local::now();
                let (dot, conn) = if self.connected {
                    (c.ok, self.label.clone())
                } else if self.connecting {
                    (c.accent, "kobler til".into())
                } else {
                    (c.err, "frakoblet".into())
                };
                let right = format!("{conn}  │  {}", now.format("%H:%M"));
                let r = painter.text(
                    pos2(rect.right() - 12.0, y),
                    egui::Align2::RIGHT_CENTER,
                    right,
                    font.clone(),
                    c.dim,
                );
                painter.text(
                    pos2(r.left() - 8.0, y),
                    egui::Align2::RIGHT_CENTER,
                    "●",
                    font,
                    dot,
                );
                painter.line_segment(
                    [rect.left_bottom(), rect.right_bottom()],
                    Stroke::new(1.0, c.line),
                );
                // Klokka oppdateres når minuttet skifter.
                let secs = 60 - now.timestamp() % 60;
                ui.ctx()
                    .request_repaint_after(Duration::from_secs(secs as u64));
            });
    }
}

/// Gjør en tilkoblingsfeil om til noe man forstår, med råteksten som reserve.
fn friendly_error(raw: &str) -> String {
    let addr = raw
        .strip_prefix("Fikk ikke koblet til ")
        .and_then(|r| r.split_once(": "))
        .map(|(a, _)| a.to_string());
    let lower = raw.to_lowercase();
    let local = addr
        .as_deref()
        .is_some_and(|a| a.contains("127.0.0.1") || a.contains("localhost"));
    match addr {
        Some(a) if lower.contains("refused") && local => format!(
            "Serveren kjører ikke på denne maskinen ({a}). Start den med «Start chat-server.command»."
        ),
        Some(a) if lower.contains("refused") => {
            format!("Ingen chat-server svarer på {a}. Kjører den?")
        }
        Some(a)
            if lower.contains("fant ingen adresse")
                || lower.contains("lookup")
                || lower.contains("nodename") =>
        {
            format!("Fant ikke {a}. Sjekk adressen og internettforbindelsen.")
        }
        Some(a)
            if lower.contains("tidsavbrudd")
                || lower.contains("timed out")
                || lower.contains("ingen svar") =>
        {
            format!("{a} svarer ikke. Serveren eller tunnelen er kanskje av.")
        }
        _ => raw.to_string(),
    }
}

// ── Små byggeklosser ───────────────────────────────────────────────

/// «ANSI Shadow»-logoen fra terminalen, i fosforfarge med varm skygge.
fn logo(ui: &mut egui::Ui, size: f32) {
    let c = p();
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for line in rust_chat::LOGO {
            let mut job = egui::text::LayoutJob::default();
            for ch in line.chars() {
                let color = if ch == '█' { c.accent } else { c.hot };
                job.append(
                    &ch.to_string(),
                    0.0,
                    egui::TextFormat {
                        font_id: mono(size),
                        color,
                        line_height: Some(size * 1.08),
                        ..Default::default()
                    },
                );
            }
            ui.label(job);
        }
    });
}

/// Et svakt prikkmønster bak innloggingen, som et rutenett på en skjerm.
fn dot_grid(painter: &egui::Painter, rect: Rect) {
    let c = p();
    let step = 22.0;
    let mut y = rect.top() + step / 2.0;
    while y < rect.bottom() {
        let mut x = rect.left() + step / 2.0;
        while x < rect.right() {
            painter.rect_filled(
                Rect::from_center_size(pos2(x, y), vec2(1.0, 1.0)),
                0,
                c.line,
            );
            x += step;
        }
        y += step;
    }
}

/// En boks med tittel i rammen; høyden følger innholdet.
fn boxed<R>(
    ui: &mut egui::Ui,
    title: &str,
    right: &str,
    focused: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let outer = ui.available_rect_before_wrap();
    let top = outer.top() + 8.0;
    let inner = Rect::from_min_max(
        pos2(outer.left() + 6.0, top + 12.0),
        pos2(outer.right() - 14.0, outer.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 1.0;
    let r = add(&mut child);
    let frame = Rect::from_min_max(
        pos2(outer.left(), top),
        pos2(outer.right(), child.min_rect().bottom() + 8.0),
    );
    theme::frame_title(ui.painter(), frame, title, right, focused);
    ui.allocate_rect(Rect::from_min_max(outer.min, frame.max), Sense::hover());
    r
}

/// En klikkbar rad med markering ved hover og valg.
fn row(ui: &mut egui::Ui, selected: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let c = p();
    let bg = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::NONE
        .inner_margin(Margin::symmetric(4, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(add);
        });
    let rect = inner.response.rect;
    let resp = ui.interact(rect, inner.response.id.with("row"), Sense::click());
    let fill = if selected {
        c.select
    } else if resp.hovered() {
        theme::alpha(c.select, 150)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .set(bg, egui::Shape::rect_filled(rect, 2, fill));
    if resp.clicked() {
        sound::play(Sound::Click);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// En tekstknapp i hakeparentes: `[ logg inn ]`. `active` gir invertert farge.
fn tbtn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let c = p();
    let galley = ui
        .painter()
        .layout_no_wrap(format!("[ {label} ]"), mono(12.5), c.text);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(0.0, 6.0), Sense::click());
    let hovered = resp.hovered();
    let (fg, bg) = if active {
        (c.bg, c.accent)
    } else if hovered {
        (c.accent, c.select)
    } else {
        (c.dim, Color32::TRANSPARENT)
    };
    ui.painter().rect_filled(rect, 1, bg);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        format!("[ {label} ]"),
        mono(12.5),
        fg,
    );
    if resp.clicked() {
        sound::play(Sound::Click);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Den lille animasjonen bak «Kari skriver». Den som skriver velger stilen.
fn typing_mark(style: &str, now: f64) -> String {
    let frames: &[&str] = match style {
        "slange" => &[" ~    ", " ~~   ", " ~~~  ", "  ~~~ ", "   ~~~", "    ~~"],
        "puls" => &[" ·", " •", " ●", " •"],
        "blokk" => &[" ▏", " ▎", " ▍", " ▌", " ▋", " ▊", " ▉", " █"],
        "bølge" => &[" ▁▃▅", " ▃▅▃", " ▅▃▁", " ▃▁▃"],
        "radar" => &[" ◜", " ◝", " ◞", " ◟"],
        _ => &["", ".", "..", "..."],
    };
    frames[(now * 5.0) as usize % frames.len()].to_string()
}

/// Et lite tegn som knapp.
fn icon_btn(ui: &mut egui::Ui, icon: &str, tip: &str) -> egui::Response {
    let c = p();
    let (rect, r) = ui.allocate_exact_size(egui::Vec2::splat(20.0), Sense::click());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        mono(16.0),
        if r.hovered() { c.accent } else { c.dim },
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
}

/// Den store hovedknappen: fylt fosforfarge med glød.
fn big_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    let c = p();
    let text = format!("  {label}  ");
    let galley = ui.painter().layout_no_wrap(text.clone(), mono(14.0), c.bg);
    let (rect, resp) = ui.allocate_exact_size(
        galley.size() + vec2(8.0, 14.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if !enabled {
        c.faint
    } else if resp.hovered() {
        theme::mix(c.accent, Color32::WHITE, 0.15)
    } else {
        c.accent
    };
    if enabled {
        theme::glow(ui.painter(), rect, c.accent);
    }
    ui.painter().rect_filled(rect, 2, fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        mono(14.0),
        c.bg,
    );
    enabled
        && resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

/// Et felt som en ledetekst: `bruker   › even`.
fn prompt(
    ui: &mut egui::Ui,
    label: &str,
    text: &mut String,
    hint: &str,
    password: bool,
) -> egui::Response {
    let c = p();
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{label:<8} ›")).color(c.faint));
        let r = ui.add(
            egui::TextEdit::singleline(text)
                .hint_text(RichText::new(hint).color(c.faint))
                .password(password)
                .frame(egui::Frame::NONE)
                .font(mono(14.0))
                .desired_width(f32::INFINITY),
        );
        // Strek under feltet, lys når det har fokus.
        let y = r.rect.bottom() + 2.0;
        let color = if r.has_focus() { c.accent } else { c.line };
        ui.painter().line_segment(
            [pos2(r.rect.left(), y), pos2(r.rect.right(), y)],
            Stroke::new(1.0, color),
        );
        r
    })
    .inner
}

fn section(ui: &mut egui::Ui, title: &str) {
    let c = p();
    ui.add_space(8.0);
    ui.label(RichText::new(format!("── {title} ")).small().color(c.faint));
}

fn pick(ui: &mut egui::Ui, selected: bool, text: &str) -> egui::Response {
    let c = p();
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 30.0), Sense::click());
    let stroke = if selected {
        Stroke::new(1.5, c.accent)
    } else {
        Stroke::new(1.0, c.line)
    };
    ui.painter()
        .rect_filled(rect, 2, if selected { c.select } else { c.bg });
    ui.painter()
        .rect_stroke(rect, 2, stroke, egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        mono(15.0),
        c.text,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn empty_state(ui: &mut egui::Ui, view: &View) {
    let c = p();
    ui.add_space(30.0);
    let lines: &[&str] = match view {
        View::Dm(_) => &[
            "-!- dette er starten på samtalen.",
            "-!- bare dere to ser den.",
        ],
        _ => &[
            "-!- ingen meldinger her ennå.",
            "-!- si hei, eller skriv /hjelp. ^K hopper hvor som helst.",
        ],
    };
    for l in lines {
        ui.label(RichText::new(format!("   {l}")).color(c.dim));
    }
}
