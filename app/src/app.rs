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
use rust_chat::config;
use rust_chat::net::{DEFAULT_ADDR, with_port};
use rust_chat::protocol::{BANNERS, Card, EFFECTS};

use crate::card::{self, CardInfo};
use crate::messages;
use crate::net::{Net, NetMsg};
use crate::state::{Chat, Kind, View, lower};
use crate::theme::{self, mono, p};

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
}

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
    Logout,
}

pub struct ChatApp {
    net: Net,
    chat: Chat,
    screen: Screen,
    server: String,
    connected: bool,
    connecting: bool,
    label: String,
    /// Feil eller info på innloggingssiden.
    notice: Option<String>,
    /// Linje som sendes når tilkoblingen er oppe (`/token`, `/logginn` …).
    pending_auth: Option<String>,
    waiting_login: bool,
    /// Serveren er eldre enn v0.4.0 og har ikke venner og profilkort.
    old_server: bool,
    /// Koble til igjen automatisk hvis forbindelsen faller.
    reconnect: bool,
    last_attempt: f64,

    auth: Auth,
    name: String,
    password: String,
    /// Når innloggingsskjermen ble vist første gang (for oppstartsteksten).
    boot: Option<f64>,

    input: String,
    last_typing: f64,
    textures: HashMap<u64, TextureHandle>,
    show_card: Option<String>,
    editor: Option<Editor>,
    palette: Option<Palette>,
    friends_tab: FriendsTab,
    add_friend: String,
    focus_input: bool,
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
        let net = Net::start(cc.egui_ctx.clone());
        let server = config::last_server().unwrap_or_else(|| DEFAULT_ADDR.to_string());
        let mut app = Self {
            net,
            chat: Chat {
                identity: Some(config::identity()),
                ..Default::default()
            },
            screen: Screen::Login,
            server,
            connected: false,
            connecting: false,
            label: String::new(),
            notice: None,
            pending_auth: None,
            waiting_login: false,
            old_server: false,
            reconnect: false,
            last_attempt: 0.0,
            auth: Auth::Login,
            name: String::new(),
            password: String::new(),
            boot: None,
            input: String::new(),
            last_typing: 0.0,
            textures: HashMap::new(),
            show_card: None,
            editor: None,
            palette: None,
            friends_tab: FriendsTab::Online,
            add_friend: String::new(),
            focus_input: true,
            shot: std::env::var("RUST_CHAT_SHOT").ok().map(|p| {
                (
                    p,
                    std::env::var("RUST_CHAT_SHOT_VIEW").unwrap_or_default(),
                    2.5,
                )
            }),
        };
        // Husker vi en innlogging for serveren, går vi rett inn.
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
        self.connecting = true;
        self.notice = None;
        self.net.connect(&self.server);
    }

    /// Leser alt nettverkstråden har sendt siden sist.
    fn poll(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let mut notify = false;
        while let Ok(msg) = self.net.rx.try_recv() {
            match msg {
                NetMsg::Connected(label) => {
                    self.old_server = false;
                    self.connected = true;
                    self.connecting = false;
                    self.label = label;
                    config::set_last_server(&self.server);
                    if let Some(id) = &self.chat.identity {
                        self.net.send(format!("/key {}", id.public_b64()));
                    }
                    if let Some(auth) = self.pending_auth.take() {
                        self.net.send(auth);
                    }
                }
                NetMsg::Disconnected(reason) => {
                    self.connected = false;
                    self.connecting = false;
                    self.last_attempt = now;
                    self.chat.reset();
                    if !reason.is_empty() {
                        self.notice = Some(reason.clone());
                    }
                    if self.screen == Screen::Main && self.reconnect {
                        if let Some(t) = config::token(&self.server) {
                            self.pending_auth = Some(format!("/token {t}"));
                        }
                    } else {
                        self.screen = Screen::Login;
                        // Tom grunn betyr at vi koblet fra med vilje for å koble til på nytt.
                        if !reason.is_empty() {
                            self.waiting_login = false;
                        }
                    }
                }
                NetMsg::Event(ev) => {
                    // En eldre server kjenner ikke `/kort`: slutt å spørre og si fra.
                    if let rust_chat::Event::System { text, .. } = &ev
                        && text.starts_with("Ukjent kommando /kort")
                    {
                        self.old_server = true;
                        continue;
                    }
                    let is_system = matches!(ev, rust_chat::Event::System { .. });
                    let effect = self.chat.on_event(ev, now);
                    notify |= effect.notify;
                    if let Some(token) = effect.token {
                        config::set_token(&self.server, token.as_deref());
                        if token.is_none() && self.chat.logged_in.is_none() {
                            // Utlogget eller utløpt nøkkel: tilbake til innloggingen.
                            self.reconnect = false;
                            self.screen = Screen::Login;
                            self.net.disconnect();
                        }
                    }
                    if self.chat.logged_in.is_some() && self.screen == Screen::Login {
                        self.waiting_login = false;
                        self.screen = Screen::Main;
                        self.reconnect = true;
                        self.password.clear();
                        self.notice = None;
                        // Feilmeldinger fra innloggingsforsøkene hører ikke hjemme i chatten.
                        self.chat.messages.retain(|m| m.kind != Kind::System);
                    } else if self.waiting_login && is_system {
                        // Feil passord, opptatt navn osv.: vis feilen og slipp knappen.
                        self.notice = self.chat.last_system.clone();
                        self.waiting_login = false;
                    }
                }
            }
        }
        // Profilkort hentes først når vi er inne i chatten, og aldri fra en eldre server.
        if self.connected
            && self.screen == Screen::Main
            && !self.old_server
            && let Some(cmd) = self.chat.missing_cards()
        {
            self.net.send(cmd);
        }
        if notify && !ctx.input(|i| i.focused) {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
        if self.screen == Screen::Main && self.reconnect && !self.connected && !self.connecting {
            if now - self.last_attempt > 3.0 {
                self.start_connect();
            } else {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        if !self.chat.typing_now(now).is_empty() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn send_input(&mut self) {
        let text = self.input.trim().to_string();
        self.input.clear();
        self.focus_input = true;
        if text.is_empty() {
            return;
        }
        match (&self.chat.view, text.starts_with('/')) {
            (View::Dm(peer), false) => {
                let name = self.display_name(peer);
                self.net.send(format!("/msg {name} {text}"));
            }
            _ => self.net.send(text),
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

    fn open_editor(&mut self) {
        let Some(me) = &self.chat.me else { return };
        let info = self.chat.card(&me.name, &me.color);
        self.editor = Some(Editor {
            card: info.card.clone(),
            color: me.color.clone(),
            original: info.card,
            original_color: me.color.clone(),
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
        theme::set_palette(name);
        theme::apply(ctx);
        config::set_setting("fosfor", name);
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
        self.waiting_login = true;
        self.chat.last_system = None;
        self.notice = None;
        // Allerede koblet til samme server (f.eks. etter feil passord):
        // prøv igjen på samme tilkobling.
        if self.connected && with_port(&self.server) == self.server {
            self.net.send(auth);
        } else {
            self.pending_auth = Some(auth);
            self.start_connect();
        }
    }

    fn guest(&mut self) {
        self.pending_auth = None;
        self.screen = Screen::Main;
        self.reconnect = true;
        self.start_connect();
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
        let area = Rect::from_center_size(rect.center(), vec2(width, 470.0));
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
        prompt(
            &mut ui,
            "server",
            &mut self.server,
            "127.0.0.1:8080 eller udp://…",
            false,
        );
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
        if let Some(n) = &self.notice {
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("[feil]").color(c.err));
                ui.label(RichText::new(n).color(c.err));
            });
        }
        theme::frame_title(
            ui.painter(),
            area,
            "rust-chat // innlogging",
            "ctrl+q avslutt",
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
        self.hint_bar(ui);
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
                    for (key, what) in [
                        ("^K", "hopp"),
                        ("^P", "profil"),
                        ("^F", "venner"),
                        ("esc", "lukk"),
                        ("/hjelp", "kommandoer"),
                    ] {
                        ui.label(
                            RichText::new(format!(" {key} "))
                                .small()
                                .color(c.bg)
                                .background_color(c.dim),
                        );
                        ui.label(RichText::new(format!("{what}  ")).small().color(c.dim));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
                        let names: Vec<&str> = theme::PALETTES.iter().map(|p| p.name).collect();
                        for name in names.into_iter().rev() {
                            let sel = c.name == name;
                            let col = theme::PALETTES
                                .iter()
                                .find(|p| p.name == name)
                                .map_or(c.dim, |p| p.accent);
                            let txt = if sel {
                                format!("[{name}]")
                            } else {
                                name.to_string()
                            };
                            if ui
                                .add(
                                    egui::Button::new(RichText::new(txt).small().color(if sel {
                                        col
                                    } else {
                                        c.faint
                                    }))
                                    .frame(false),
                                )
                                .on_hover_text("fosforfarge")
                                .clicked()
                            {
                                self.set_phosphor(ui.ctx(), name);
                            }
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
                        self.dms_box(ui);
                    });
            });
    }

    fn rooms_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let rooms = self.chat.rooms.clone();
        let mut join = None;
        let mut plus = false;
        boxed(ui, "kanaler", "^K +", self.chat.view == View::Room, |ui| {
            for r in &rooms {
                let selected = self.chat.view == View::Room && r.name == self.chat.room;
                let resp = row(ui, selected, |ui| {
                    ui.label(RichText::new(if selected { "▶" } else { " " }).color(c.accent));
                    ui.label(RichText::new(format!("#{}", r.name)).color(if selected {
                        c.accent
                    } else {
                        c.text
                    }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if r.users > 0 {
                            ui.label(RichText::new(r.users.to_string()).color(c.faint));
                        }
                    });
                });
                if resp.clicked() {
                    join = Some(r.name.clone());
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
                boxed(ui, "her nå", &n, false, |ui| {
                    for u in &users {
                        let info = self.chat.card(&u.name, &u.color);
                        let friend = self.chat.is_friend(&u.name);
                        let resp = row(ui, false, |ui| {
                            card::avatar(ui, 26.0, &info, Some(true));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&u.name).color(theme::named(&u.color)));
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
                    }
                });
                if let Some(n) = open {
                    self.show_card = Some(n);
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
        let full = ui.max_rect();
        let (title, right) = match view {
            View::Dm(peer) => (
                format!("@{}", self.display_name(peer)),
                "privat".to_string(),
            ),
            _ => (
                format!("#{}", self.chat.room),
                format!("{} her", {
                    let unique: std::collections::HashSet<_> =
                        self.chat.users.iter().map(|u| lower(&u.name)).collect();
                    unique.len()
                }),
            ),
        };
        let input_h = 64.0;
        let log_rect = Rect::from_min_max(
            full.min + vec2(0.0, 6.0),
            pos2(full.right(), full.bottom() - input_h - 8.0),
        );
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
                messages::list(ui, msgs, &self.chat, &mut self.textures)
            })
            .inner;
        if let Some(name) = clicked {
            self.show_card = Some(name);
        }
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
        let mut inp = ui.new_child(UiBuilder::new().max_rect(input_rect.shrink2(vec2(14.0, 14.0))));
        let resp = inp
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("›").font(mono(16.0)).color(c.accent));
                ui.add(
                    egui::TextEdit::singleline(&mut self.input)
                        .hint_text(
                            RichText::new(format!("melding til {place}, eller /kommando"))
                                .color(c.faint),
                        )
                        .frame(egui::Frame::NONE)
                        .font(mono(14.5))
                        .desired_width(f32::INFINITY)
                        .char_limit(1000)
                        .id(Id::unique("chat-input")),
                )
            })
            .inner;
        let focused = resp.has_focus();
        let dots = ".".repeat(((now * 3.0) as usize) % 4);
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
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            self.send_input();
        }
        if self.focus_input && !self.modal_open() {
            resp.request_focus();
            self.focus_input = false;
        }
    }

    fn modal_open(&self) -> bool {
        self.show_card.is_some() || self.editor.is_some() || self.palette.is_some()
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
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::P))) {
            self.open_editor();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&k(Key::F))) {
            self.chat.view = View::Friends;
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
                .backdrop_color(Color32::from_black_alpha(170))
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
            .backdrop_color(Color32::from_black_alpha(150))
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
            .backdrop_color(Color32::from_black_alpha(170))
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
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(400.0);
                        prompt(
                            ui,
                            "status",
                            &mut ed.card.status,
                            "hva driver du med?",
                            false,
                        );
                        ui.horizontal_top(|ui| {
                            ui.label(RichText::new("om meg  ›").color(c.faint));
                            ui.add(
                                egui::TextEdit::multiline(&mut ed.card.bio)
                                    .frame(egui::Frame::NONE)
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY)
                                    .char_limit(rust_chat::protocol::MAX_BIO),
                            );
                        });
                        ui.add_space(6.0);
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
                        section(ui, "banner");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            let accent = theme::hex(&ed.card.accent)
                                .unwrap_or_else(|| theme::named(&ed.color));
                            for b in BANNERS {
                                let (rect, r) =
                                    ui.allocate_exact_size(vec2(72.0, 30.0), Sense::click());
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
                        section(ui, "farge og aksent");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                            for (name, [r, g, b]) in rust_chat::COLORS {
                                let col = Color32::from_rgb(r, g, b);
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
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
                            ui.add_space(10.0);
                            let mut accent = theme::hex(&ed.card.accent)
                                .unwrap_or_else(|| theme::named(&ed.color));
                            ui.label(RichText::new("aksent").color(c.faint));
                            if egui::color_picker::color_edit_button_srgba(
                                ui,
                                &mut accent,
                                egui::color_picker::Alpha::Opaque,
                            )
                            .changed()
                            {
                                ed.card.accent = theme::to_hex(accent);
                            }
                            if !ed.card.accent.is_empty() && tbtn(ui, "nullstill", false).clicked()
                            {
                                ed.card.accent.clear();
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
                        if card::draw_card(ui, &preview, 340.0) {
                            ui.ctx().request_repaint_after(Duration::from_millis(50));
                        }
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
        if save && let Some(ed) = &self.editor {
            let (cd, o) = (&ed.card, &ed.original);
            for (cmd, new, old) in [
                ("status", &cd.status, &o.status),
                ("bio", &cd.bio, &o.bio),
                ("avatar", &cd.avatar, &o.avatar),
                ("banner", &cd.banner, &o.banner),
                ("aksent", &cd.accent, &o.accent),
                ("effekt", &cd.effect, &o.effect),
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
        } else if view == "palette" {
            self.palette = Some(Palette::default());
        } else if let Some(n) = view.strip_prefix("fosfor:") {
            self.set_phosphor(ctx, n);
        }
    }
}

impl eframe::App for ChatApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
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
                self.main_ui(ui);
                self.modals(&ctx);
            }
        }
        theme::crt_overlay(&ctx);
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
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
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
