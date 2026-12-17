//! Vinduet: innlogging, sidepaneler, chat, venner og profilredigering.
//!
//! egui tegner hele vinduet på nytt hver gang noe skjer (immediate mode), men
//! bare da: uten input eller nye meldinger står appen stille og bruker ~0 % CPU.

use std::collections::HashMap;
use std::time::Duration;

use eframe::egui::{
    self, Color32, CornerRadius, Id, Margin, RichText, Sense, Stroke, TextureHandle, vec2,
};
use rust_chat::config;
use rust_chat::net::{DEFAULT_ADDR, with_port};
use rust_chat::protocol::{BANNERS, Card, EFFECTS};

use crate::card::{self, CardInfo};
use crate::messages;
use crate::net::{Net, NetMsg};
use crate::state::{Chat, View, lower};
use crate::theme;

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

    input: String,
    last_typing: f64,
    textures: HashMap<u64, TextureHandle>,
    show_card: Option<String>,
    editor: Option<Editor>,
    join_room: Option<String>,
    friends_tab: FriendsTab,
    add_friend: String,
    focus_input: bool,
    /// Utviklerhjelp: `RUST_CHAT_SHOT=fil.png` tar et skjermbilde og avslutter.
    /// `RUST_CHAT_SHOT_VIEW` velger hva som vises (`friends`, `card:navn`, `editor`, `dm:navn`).
    shot: Option<(String, String, f64)>,
}

impl ChatApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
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
            input: String::new(),
            last_typing: 0.0,
            textures: HashMap::new(),
            show_card: None,
            editor: None,
            join_room: None,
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
                        match token {
                            Some(_) => {}
                            None if self.chat.logged_in.is_none() => {
                                // Utlogget eller utløpt nøkkel: tilbake til innloggingen.
                                self.reconnect = false;
                                self.screen = Screen::Login;
                                self.net.disconnect();
                            }
                            None => {}
                        }
                    }
                    if self.chat.logged_in.is_some() && self.screen == Screen::Login {
                        self.waiting_login = false;
                        self.screen = Screen::Main;
                        self.reconnect = true;
                        self.password.clear();
                        self.notice = None;
                        // Feilmeldinger fra innloggingsforsøkene hører ikke hjemme i chatten.
                        self.chat
                            .messages
                            .retain(|m| m.kind != crate::state::Kind::System);
                    } else if self.waiting_login && is_system {
                        // Feil passord, opptatt navn osv.: vis feilen og slipp knappen,
                        // så man kan prøve igjen.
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
        // Koble til igjen etter et par sekunder.
        if self.screen == Screen::Main && self.reconnect && !self.connected && !self.connecting {
            if now - self.last_attempt > 3.0 {
                self.start_connect();
            } else {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
        // Skriver-indikatoren forsvinner av seg selv.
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
                let name = self
                    .chat
                    .dm_list()
                    .into_iter()
                    .find(|(n, _)| lower(n) == *peer)
                    .map_or(peer.clone(), |(n, _)| n);
                self.net.send(format!("/msg {name} {text}"));
            }
            _ => self.net.send(text),
        }
    }

    fn open_dm(&mut self, name: &str) {
        self.chat.view = View::Dm(lower(name));
        self.show_card = None;
        self.focus_input = true;
        if self.chat.logged_in.is_some() {
            self.net.send(format!("/dm {name}"));
        }
    }

    // ── Innlogging ─────────────────────────────────────────────────

    fn login_ui(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        let painter = ui.painter().clone();
        let t = ui.input(|i| i.time) as f32;
        // Bakgrunn: sakte skiftende galakse med stjerner.
        let shift = (t * 0.15).sin() * 0.5 + 0.5;
        let base = card::banner_colors("galakse", theme::ACCENT);
        let warm = card::banner_colors("solnedgang", theme::ACCENT);
        let colors = [
            theme::mix(base[0], theme::RAIL, 0.3),
            theme::mix(base[1], warm[1], shift * 0.35),
            theme::mix(base[2], theme::RAIL, 0.2),
            theme::mix(base[3], warm[2], (1.0 - shift) * 0.3),
        ];
        card::gradient_rect(&painter, rect, 0.0, 0.0, colors);
        card::draw_effect(&painter, rect, "stjerner", t);
        ui.ctx().request_repaint_after(Duration::from_millis(50));

        let width = 560.0;
        let area = egui::Rect::from_center_size(rect.center(), vec2(width, 560.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(0x17, 0x18, 0x1b, 235))
                .corner_radius(18)
                .stroke(Stroke::new(1.0, Color32::from_white_alpha(18)))
                .inner_margin(32)
                .show(ui, |ui| {
                    ui.set_width(width - 64.0);
                    logo(ui);
                    ui.add_space(4.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "v{} · raskt, lett og laget i Rust",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .color(theme::MUTED),
                        );
                    });
                    ui.add_space(18.0);

                    ui.horizontal(|ui| {
                        tab(ui, &mut self.auth, Auth::Login, "Logg inn");
                        tab(ui, &mut self.auth, Auth::Register, "Lag bruker");
                    });
                    ui.add_space(12.0);

                    field_label(ui, "SERVER");
                    input(ui, &mut self.server, "127.0.0.1:8080 eller udp://…", false);
                    field_label(ui, "BRUKERNAVN");
                    let name_resp = input(ui, &mut self.name, "f.eks. even", false);
                    field_label(ui, "PASSORD");
                    let pw = input(ui, &mut self.password, "minst 6 tegn", true);
                    let enter = (pw.lost_focus() || name_resp.lost_focus())
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(14.0);

                    let busy = self.connecting || self.waiting_login;
                    let label = match (busy, self.auth) {
                        (true, _) => "Kobler til …",
                        (false, Auth::Login) => "Logg inn",
                        (false, Auth::Register) => "Lag bruker og logg inn",
                    };
                    let go = ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(
                                RichText::new(label)
                                    .size(16.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(theme::ACCENT)
                            .corner_radius(8)
                            .min_size(vec2(ui.available_width(), 44.0)),
                        )
                        .clicked();
                    if (go || enter) && !busy {
                        self.submit_login();
                    }
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        let guest = ui.add_enabled(
                            !busy,
                            egui::Button::new(
                                RichText::new("Fortsett som gjest").color(theme::MUTED),
                            )
                            .frame(false),
                        );
                        if guest.clicked() {
                            self.pending_auth = None;
                            self.screen = Screen::Main;
                            self.reconnect = true;
                            self.start_connect();
                        }
                    });
                    if let Some(n) = &self.notice {
                        ui.add_space(8.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(n).color(theme::DANGER));
                        });
                    }
                });
        });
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

    // ── Hovedvinduet ───────────────────────────────────────────────

    fn main_ui(&mut self, ui: &mut egui::Ui) {
        if self.old_server {
            egui::Panel::top("old-server")
                .show_separator_line(false)
                .frame(
                    egui::Frame::NONE
                        .fill(theme::ACCENT_DARK)
                        .inner_margin(Margin::symmetric(16, 7)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("⚠").color(Color32::WHITE));
                        ui.label(
                            RichText::new(
                                "Serveren kjører en eldre versjon. Venner og profilkort virker \
                                 først når den startes på nytt (Start chat-server.command).",
                            )
                            .color(Color32::WHITE),
                        );
                    });
                });
        }
        self.rail(ui);
        self.sidebar(ui);
        match self.chat.view.clone() {
            View::Room => self.members(ui),
            View::Dm(peer) => self.dm_profile(ui, &peer),
            View::Friends => {}
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme::MAIN))
            .show(ui, |ui| match self.chat.view.clone() {
                View::Friends => self.friends_view(ui),
                view => self.chat_view(ui, &view),
            });
        self.modals(ui.ctx());
    }

    /// Smal stripe helt til venstre: hjem (venner og DM-er), chatten og «bli med i rom».
    fn rail(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("rail")
            .exact_size(72.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(theme::RAIL))
            .show(ui, |ui| {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    let home = matches!(self.chat.view, View::Friends | View::Dm(_));
                    let unread: usize = self
                        .chat
                        .conversations
                        .iter()
                        .map(|c| c.unread)
                        .sum::<usize>()
                        + self.chat.incoming.len();
                    if rail_button(ui, home, "💬", "Venner og meldinger", unread).clicked() {
                        self.chat.view = View::Friends;
                    }
                    let sep = ui.allocate_exact_size(vec2(32.0, 10.0), Sense::hover()).0;
                    ui.painter().line_segment(
                        [sep.left_center(), sep.right_center()],
                        Stroke::new(2.0, theme::LINE),
                    );
                    if rail_button(ui, self.chat.view == View::Room, "RC", "rust-chat", 0).clicked()
                    {
                        self.chat.view = View::Room;
                        self.focus_input = true;
                    }
                    if rail_button(ui, false, "+", "Bli med i eller lag et rom", 0).clicked() {
                        self.join_room = Some(String::new());
                    }
                });
            });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("sidebar")
            .exact_size(244.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(theme::SIDE))
            .show(ui, |ui| {
                egui::Panel::bottom("me")
                    .exact_size(60.0)
                    .show_separator_line(false)
                    .frame(
                        egui::Frame::NONE
                            .fill(theme::mix(theme::SIDE, theme::RAIL, 0.6))
                            .inner_margin(Margin::symmetric(10, 0)),
                    )
                    .show(ui, |ui| self.me_panel(ui));
                header(ui, |ui| {
                    let title = if self.chat.view == View::Room {
                        "rust-chat"
                    } else {
                        "Hjem"
                    };
                    ui.label(RichText::new(title).size(16.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (dot, tip) = if self.connected {
                            (theme::ONLINE, format!("Tilkoblet {}", self.label))
                        } else {
                            (theme::DANGER, "Kobler til …".to_string())
                        };
                        let (r, resp) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, dot);
                        resp.on_hover_text(tip);
                    });
                });
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add_space(8.0);
                        if self.chat.view == View::Room {
                            self.room_list(ui);
                        } else {
                            self.dm_list(ui);
                        }
                    });
            });
    }

    fn room_list(&mut self, ui: &mut egui::Ui) {
        section(ui, "TEKSTKANALER", Some(&mut self.join_room));
        let rooms = self.chat.rooms.clone();
        for r in rooms {
            let selected = r.name == self.chat.room;
            let resp = row(ui, selected, |ui| {
                ui.label(RichText::new("#").size(18.0).color(theme::FAINT));
                ui.label(RichText::new(&r.name).color(if selected {
                    theme::TEXT
                } else {
                    theme::MUTED
                }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if r.users > 0 {
                        ui.label(
                            RichText::new(r.users.to_string())
                                .small()
                                .color(theme::FAINT),
                        );
                    }
                });
            });
            if resp.clicked() && !selected {
                self.net.send(format!("/join {}", r.name));
            }
        }
    }

    fn dm_list(&mut self, ui: &mut egui::Ui) {
        let pending = self.chat.incoming.len();
        let resp = row(ui, self.chat.view == View::Friends, |ui| {
            ui.label(RichText::new("👥").size(17.0));
            ui.label(RichText::new("Venner").strong());
            if pending > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    count_badge(ui, pending);
                });
            }
        });
        if resp.clicked() {
            self.chat.view = View::Friends;
        }
        ui.add_space(8.0);
        section(ui, "DIREKTEMELDINGER", None);
        let list = self.chat.dm_list();
        if list.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(14.0);
                ui.label(
                    RichText::new("Ingen samtaler ennå.")
                        .small()
                        .color(theme::FAINT),
                );
            });
        }
        for (name, unread) in list {
            let selected = self.chat.view == View::Dm(lower(&name));
            let info = self.chat.card(&name, "");
            let online = self.chat.cards.get(&lower(&name)).map(|c| c.online);
            let resp = row(ui, selected, |ui| {
                card::avatar(ui, 15.0, &info, online, theme::SIDE);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(&name).color(if unread > 0 {
                        theme::TEXT
                    } else {
                        theme::MUTED
                    }));
                    if !info.card.status.is_empty() {
                        ui.label(RichText::new(&info.card.status).small().color(theme::FAINT));
                    }
                });
                if unread > 0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        count_badge(ui, unread);
                    });
                }
            });
            if resp.clicked() {
                self.open_dm(&name);
            }
        }
    }

    fn me_panel(&mut self, ui: &mut egui::Ui) {
        let Some(me) = self.chat.me.clone() else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Kobler til …").color(theme::MUTED));
            });
            return;
        };
        ui.horizontal_centered(|ui| {
            let info = self.chat.card(&me.name, &me.color);
            if card::avatar(
                ui,
                17.0,
                &info,
                Some(self.connected),
                theme::mix(theme::SIDE, theme::RAIL, 0.6),
            )
            .clicked()
            {
                self.show_card = Some(me.name.clone());
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(2.0);
                ui.label(RichText::new(&me.name).strong());
                let sub = if self.chat.logged_in.is_none() {
                    "Gjest".to_string()
                } else if info.card.status.is_empty() {
                    "Pålogget".to_string()
                } else {
                    info.card.status.clone()
                };
                ui.label(RichText::new(sub).small().color(theme::MUTED));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let logout = ui
                    .add(egui::Button::new(RichText::new("⏻").size(16.0)).frame(false))
                    .on_hover_text(if self.chat.logged_in.is_some() {
                        "Logg ut"
                    } else {
                        "Koble fra"
                    });
                if logout.clicked() {
                    if self.chat.logged_in.is_some() {
                        self.net.send("/loggut");
                    } else {
                        self.reconnect = false;
                        self.screen = Screen::Login;
                        self.net.disconnect();
                    }
                }
                let edit = ui
                    .add(egui::Button::new(RichText::new("⚙").size(16.0)).frame(false))
                    .on_hover_text("Rediger profil");
                if edit.clicked() {
                    self.open_editor();
                }
            });
        });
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

    fn members(&mut self, ui: &mut egui::Ui) {
        egui::Panel::right("members")
            .exact_size(244.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(theme::SIDE))
            .show(ui, |ui| {
                header(ui, |ui| {
                    ui.label(
                        RichText::new(format!("Her nå — {}", self.chat.users.len()))
                            .small()
                            .strong()
                            .color(theme::MUTED),
                    );
                });
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        let users = self.chat.users.clone();
                        for u in users {
                            let info = self.chat.card(&u.name, &u.color);
                            let friend = self.chat.is_friend(&u.name);
                            let resp = row(ui, false, |ui| {
                                card::avatar(ui, 16.0, &info, Some(true), theme::SIDE);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&u.name)
                                                .color(theme::named(&u.color))
                                                .strong(),
                                        );
                                        if u.name == rust_chat::bot::BOT_NAME {
                                            messages::badge(ui, "BOT", theme::ACCENT);
                                        } else if friend {
                                            ui.label(
                                                RichText::new("★").small().color(theme::ACCENT),
                                            );
                                        }
                                    });
                                    if !info.card.status.is_empty() {
                                        ui.label(
                                            RichText::new(&info.card.status)
                                                .small()
                                                .color(theme::MUTED),
                                        );
                                    }
                                });
                            });
                            if resp.clicked() {
                                self.show_card = Some(u.name.clone());
                            }
                        }
                    });
            });
    }

    /// I en DM vises profilkortet til den andre på høyre side.
    fn dm_profile(&mut self, ui: &mut egui::Ui, peer: &str) {
        egui::Panel::right("dm-profile")
            .exact_size(300.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(theme::SIDE).inner_margin(14))
            .show(ui, |ui| {
                let info = self.chat.card(peer, "");
                let name = if info.name.is_empty() {
                    peer.to_string()
                } else {
                    info.name.clone()
                };
                let info = CardInfo { name, ..info };
                if card::draw_card(ui, &info, 268.0) {
                    ui.ctx().request_repaint_after(Duration::from_millis(33));
                }
                ui.add_space(10.0);
                self.friend_button(ui, &info.name, 272.0);
            });
    }

    /// «Legg til venn», «Godta» eller «Venner ✓», alt etter hvor dere står.
    fn friend_button(&mut self, ui: &mut egui::Ui, name: &str, width: f32) {
        if self.chat.logged_in.is_none() || name.eq_ignore_ascii_case(self.chat.my_name()) {
            return;
        }
        let registered = self
            .chat
            .cards
            .get(&lower(name))
            .is_some_and(|c| c.registered);
        if !registered {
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
        let (text, fill, cmd) = if self.chat.is_friend(name) {
            ("Venner ✓ (fjern)", theme::FIELD, format!("/uvenn {name}"))
        } else if incoming {
            (
                "Godta venneforespørsel",
                theme::ONLINE,
                format!("/venn {name}"),
            )
        } else if outgoing {
            (
                "Forespørsel sendt (angre)",
                theme::FIELD,
                format!("/uvenn {name}"),
            )
        } else {
            ("Legg til venn", theme::ONLINE, format!("/venn {name}"))
        };
        if wide_button(ui, text, fill, width).clicked() {
            self.net.send(cmd);
        }
    }

    fn chat_view(&mut self, ui: &mut egui::Ui, view: &View) {
        let title = match view {
            View::Dm(peer) => {
                let info = self.chat.card(peer, "");
                format!(
                    "@ {}",
                    if info.name.is_empty() {
                        peer.clone()
                    } else {
                        info.name
                    }
                )
            }
            _ => format!("# {}", self.chat.room),
        };
        header(ui, |ui| {
            ui.label(RichText::new(title).size(16.0).strong());
            if let View::Room = view {
                ui.label(RichText::new("·").color(theme::FAINT));
                ui.label(
                    RichText::new("Skriv /hjelp for kommandoer")
                        .small()
                        .color(theme::MUTED),
                );
            }
        });

        // Inndatafeltet nederst.
        egui::Panel::bottom("input")
            .frame(egui::Frame::NONE.fill(theme::MAIN).inner_margin(Margin {
                left: 16,
                right: 16,
                top: 0,
                bottom: 18,
            }))
            .show_separator_line(false)
            .show(ui, |ui| {
                let now = ui.input(|i| i.time);
                let typing = self.chat.typing_now(now);
                let line = match typing.len() {
                    0 => String::new(),
                    1 => format!("{} skriver …", typing[0]),
                    2 => format!("{} og {} skriver …", typing[0], typing[1]),
                    n => format!("{n} personer skriver …"),
                };
                ui.label(RichText::new(line).small().color(theme::MUTED));
                let hint = match view {
                    View::Dm(peer) => {
                        let info = self.chat.card(peer, "");
                        format!(
                            "Melding til @{}",
                            if info.name.is_empty() {
                                peer
                            } else {
                                &info.name
                            }
                        )
                    }
                    _ => format!("Melding i #{}", self.chat.room),
                };
                let resp = egui::Frame::NONE
                    .fill(theme::FIELD)
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(14, 11))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.input)
                                .hint_text(RichText::new(hint).color(theme::FAINT))
                                .frame(egui::Frame::NONE)
                                .font(egui::FontId::proportional(15.5))
                                .desired_width(f32::INFINITY)
                                .char_limit(1000)
                                .id(Id::unique("chat-input")),
                        )
                    })
                    .inner;
                if resp.changed()
                    && !self.input.is_empty()
                    && !self.input.starts_with('/')
                    && *view == View::Room
                    && now - self.last_typing > 3.0
                {
                    self.last_typing = now;
                    self.net.send("/typing");
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.send_input();
                }
                if self.focus_input
                    && self.show_card.is_none()
                    && self.editor.is_none()
                    && self.join_room.is_none()
                {
                    resp.request_focus();
                    self.focus_input = false;
                }
            });

        // Meldingene.
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(theme::MAIN))
            .show(ui, |ui| {
                let clicked = egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .stick_to_bottom(true)
                    .id_salt(("msgs", view_key(view)))
                    .show(ui, |ui| {
                        let msgs: &[crate::state::Msg] = match view {
                            View::Dm(peer) => {
                                self.chat.dms.get(peer).map_or(&[][..], |v| v.as_slice())
                            }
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
            });
    }

    fn friends_view(&mut self, ui: &mut egui::Ui) {
        header(ui, |ui| {
            ui.label(RichText::new("👥 Venner").size(16.0).strong());
            ui.add_space(10.0);
            let pending = self.chat.incoming.len() + self.chat.outgoing.len();
            for (t, label) in [
                (FriendsTab::Online, "Pålogget".to_string()),
                (FriendsTab::All, "Alle".to_string()),
                (
                    FriendsTab::Pending,
                    if pending > 0 {
                        format!("Ventende ({pending})")
                    } else {
                        "Ventende".into()
                    },
                ),
            ] {
                let sel = self.friends_tab == t;
                let b = egui::Button::new(RichText::new(label).color(if sel {
                    theme::TEXT
                } else {
                    theme::MUTED
                }))
                .fill(if sel {
                    theme::SELECTED
                } else {
                    Color32::TRANSPARENT
                })
                .corner_radius(6);
                if ui.add(b).clicked() {
                    self.friends_tab = t;
                }
            }
            let add = self.friends_tab == FriendsTab::Add;
            let b = egui::Button::new(RichText::new("Legg til venn").strong().color(if add {
                theme::ONLINE
            } else {
                Color32::WHITE
            }))
            .fill(if add {
                Color32::TRANSPARENT
            } else {
                theme::ONLINE
            })
            .corner_radius(6);
            if ui.add(b).clicked() {
                self.friends_tab = FriendsTab::Add;
            }
        });
        egui::Frame::NONE.inner_margin(Margin::symmetric(24, 16)).show(ui, |ui| {
            if self.chat.logged_in.is_none() {
                ui.label(RichText::new("Venner krever en bruker.").size(18.0).strong());
                ui.label(RichText::new("Logg ut og lag en bruker for å legge til venner, få lagrede meldinger og et eget profilkort.").color(theme::MUTED));
                return;
            }
            match self.friends_tab {
                FriendsTab::Add => {
                    ui.label(RichText::new("LEGG TIL VENN").strong());
                    ui.label(RichText::new("Skriv brukernavnet til en registrert bruker.").color(theme::MUTED));
                    ui.add_space(8.0);
                    let send = egui::Frame::NONE
                        .fill(theme::RAIL)
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut self.add_friend)
                                        .hint_text("brukernavn")
                                        .frame(egui::Frame::NONE)
                                        .desired_width(ui.available_width() - 190.0),
                                );
                                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                let b = ui.add_enabled(
                                    !self.add_friend.trim().is_empty(),
                                    egui::Button::new(RichText::new("Send forespørsel").strong().color(Color32::WHITE))
                                        .fill(theme::ACCENT)
                                        .corner_radius(6),
                                );
                                enter || b.clicked()
                            })
                            .inner
                        })
                        .inner;
                    if send && !self.add_friend.trim().is_empty() {
                        self.net.send(format!("/venn {}", self.add_friend.trim()));
                        self.add_friend.clear();
                    }
                    if let Some(s) = &self.chat.last_system {
                        ui.add_space(6.0);
                        ui.label(RichText::new(s).color(theme::MUTED));
                    }
                }
                FriendsTab::Pending => {
                    let incoming = self.chat.incoming.clone();
                    let outgoing = self.chat.outgoing.clone();
                    if incoming.is_empty() && outgoing.is_empty() {
                        empty(ui, "Ingen ventende forespørsler.");
                    }
                    for n in incoming {
                        self.friend_row(ui, &n, "Vil bli venn med deg", &[("✓", "Godta", format!("/venn {n}")), ("×", "Avslå", format!("/uvenn {n}"))]);
                    }
                    for n in outgoing {
                        self.friend_row(ui, &n, "Forespørsel sendt", &[("×", "Angre", format!("/uvenn {n}"))]);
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
                    ui.label(
                        RichText::new(format!(
                            "{} — {}",
                            if tab == FriendsTab::All { "ALLE VENNER" } else { "PÅLOGGET" },
                            friends.len()
                        ))
                        .small()
                        .strong()
                        .color(theme::MUTED),
                    );
                    ui.add_space(6.0);
                    if friends.is_empty() {
                        empty(ui, if tab == FriendsTab::All { "Ingen venner ennå. Trykk «Legg til venn»." } else { "Ingen venner er pålogget akkurat nå." });
                    }
                    for f in friends {
                        let sub = if !f.status.is_empty() {
                            f.status.clone()
                        } else if f.online {
                            "Pålogget".into()
                        } else {
                            "Frakoblet".into()
                        };
                        let n = f.name.clone();
                        self.friend_row(ui, &f.name, &sub, &[("💬", "Send melding", format!("dm:{n}")), ("×", "Fjern venn", format!("/uvenn {n}"))]);
                    }
                }
            }
        });
    }

    fn friend_row(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        sub: &str,
        actions: &[(&str, &str, String)],
    ) {
        let info = self.chat.card(name, "");
        let online = self.chat.cards.get(&lower(name)).map(|c| c.online);
        let mut action = None;
        let resp = row(ui, false, |ui| {
            card::avatar(ui, 18.0, &info, online, theme::MAIN);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(name).strong());
                ui.label(RichText::new(sub).small().color(theme::MUTED));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                for (icon, tip, cmd) in actions.iter().rev() {
                    let b = egui::Button::new(RichText::new(*icon).size(15.0))
                        .fill(theme::RAIL)
                        .corner_radius(18)
                        .min_size(vec2(36.0, 36.0));
                    if ui.add(b).on_hover_text(*tip).clicked() {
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
                .frame(egui::Frame::NONE)
                .backdrop_color(Color32::from_black_alpha(150))
                .show(ctx, |ui| {
                    if card::draw_card(ui, &info, 340.0) {
                        ui.ctx().request_repaint_after(Duration::from_millis(33));
                    }
                    ui.add_space(8.0);
                    if mine {
                        let b = egui::Button::new(
                            RichText::new("Rediger profil")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(theme::ACCENT)
                        .corner_radius(8)
                        .min_size(vec2(340.0, 36.0));
                        if ui.add(b).clicked() {
                            self.show_card = None;
                            self.open_editor();
                        }
                    } else {
                        ui.horizontal(|ui| {
                            let b = egui::Button::new(
                                RichText::new("💬 Send melding")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(theme::ACCENT)
                            .corner_radius(8)
                            .min_size(vec2(340.0, 36.0));
                            if ui.add(b).clicked() {
                                self.open_dm(&info.name);
                            }
                        });
                        ui.add_space(4.0);
                        self.friend_button(ui, &info.name, 340.0);
                    }
                });
            if resp.should_close() {
                self.show_card = None;
                self.focus_input = true;
            }
        }

        if self.editor.is_some() {
            self.editor_modal(ctx);
        }

        if let Some(mut room) = self.join_room.take() {
            let mut keep = true;
            let resp = egui::Modal::new(Id::unique("join"))
                .frame(
                    egui::Frame::window(&ctx.global_style())
                        .fill(theme::SIDE)
                        .inner_margin(24),
                )
                .show(ctx, |ui| {
                    ui.set_width(380.0);
                    ui.label(RichText::new("Bli med i et rom").size(20.0).strong());
                    ui.label(RichText::new("Finnes ikke rommet, lages det.").color(theme::MUTED));
                    ui.add_space(10.0);
                    field_label(ui, "ROMNAVN");
                    let r = input(ui, &mut room, "f.eks. spill", false);
                    r.request_focus();
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Avbryt").clicked() {
                            keep = false;
                        }
                        let go = ui.add(
                            egui::Button::new(
                                RichText::new("Bli med").strong().color(Color32::WHITE),
                            )
                            .fill(theme::ACCENT),
                        );
                        if (go.clicked()
                            || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                            && !room.trim().is_empty()
                        {
                            self.net
                                .send(format!("/join {}", room.trim().trim_start_matches('#')));
                            self.chat.view = View::Room;
                            keep = false;
                        }
                    });
                });
            if keep && !resp.should_close() {
                self.join_room = Some(room);
            } else {
                self.focus_input = true;
            }
        }
    }

    fn editor_modal(&mut self, ctx: &egui::Context) {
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
            .frame(egui::Frame::window(&ctx.global_style()).fill(theme::SIDE).inner_margin(24))
            .show(ctx, |ui| {
                ui.label(RichText::new("Profil").size(22.0).strong());
                if guest {
                    ui.label(RichText::new("Profilen lagres på brukeren din. Lag en bruker for å designe et eget profilkort.").color(theme::MUTED));
                    ui.add_space(8.0);
                    if ui.button("Lukk").clicked() {
                        close = true;
                    }
                    return;
                }
                ui.add_space(8.0);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(360.0);
                        field_label(ui, "STATUS");
                        input(ui, &mut ed.card.status, "Hva driver du med?", false);
                        field_label(ui, "OM MEG");
                        egui::Frame::NONE.fill(theme::FIELD).corner_radius(8).inner_margin(10).show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut ed.card.bio)
                                    .frame(egui::Frame::NONE)
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY)
                                    .char_limit(rust_chat::protocol::MAX_BIO),
                            );
                        });
                        field_label(ui, "AVATAR");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                            let sel = ed.card.avatar.is_empty();
                            if pick(ui, sel, RichText::new("Aa").size(15.0)).on_hover_text("Forbokstaven").clicked() {
                                ed.card.avatar.clear();
                            }
                            for e in AVATARS {
                                if pick(ui, ed.card.avatar == e, RichText::new(e).size(18.0)).clicked() {
                                    ed.card.avatar = e.to_string();
                                }
                            }
                        });
                        field_label(ui, "BANNER");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            let accent = theme::hex(&ed.card.accent).unwrap_or_else(|| theme::named(&ed.color));
                            for b in BANNERS {
                                let (rect, r) = ui.allocate_exact_size(vec2(62.0, 34.0), Sense::click());
                                card::gradient_rect(ui.painter(), rect, 6.0, 6.0, card::banner_colors(b, accent));
                                let selected = ed.card.banner == b || (ed.card.banner.is_empty() && b == "ren");
                                if selected {
                                    ui.painter().rect_stroke(rect, 6, Stroke::new(2.0, Color32::WHITE), egui::StrokeKind::Outside);
                                }
                                if r.on_hover_text(b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    ed.card.banner = b.to_string();
                                }
                            }
                        });
                        field_label(ui, "EFFEKT");
                        ui.horizontal_wrapped(|ui| {
                            for e in EFFECTS {
                                let sel = ed.card.effect == e || (ed.card.effect.is_empty() && e == "ingen");
                                if pick(ui, sel, RichText::new(e)).clicked() {
                                    ed.card.effect = if e == "ingen" { String::new() } else { e.to_string() };
                                }
                            }
                        });
                        field_label(ui, "NAVNEFARGE OG AKSENT");
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            for (name, [r, g, b]) in rust_chat::COLORS {
                                let c = Color32::from_rgb(r, g, b);
                                let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                                ui.painter().circle_filled(rect.center(), 11.0, c);
                                if ed.color == name {
                                    ui.painter().circle_stroke(rect.center(), 12.5, Stroke::new(2.0, Color32::WHITE));
                                }
                                if resp.on_hover_text(name).clicked() {
                                    ed.color = name.to_string();
                                }
                            }
                            ui.add_space(8.0);
                            let mut accent = theme::hex(&ed.card.accent).unwrap_or_else(|| theme::named(&ed.color));
                            ui.label(RichText::new("Aksent").color(theme::MUTED));
                            if egui::color_picker::color_edit_button_srgba(ui, &mut accent, egui::color_picker::Alpha::Opaque).changed() {
                                ed.card.accent = theme::to_hex(accent);
                            }
                            if !ed.card.accent.is_empty() && ui.small_button("Nullstill").clicked() {
                                ed.card.accent.clear();
                            }
                        });
                    });
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        field_label(ui, "FORHÅNDSVISNING");
                        let preview = CardInfo {
                            name: me.name.clone(),
                            color: ed.color.clone(),
                            card: ed.card.clone(),
                            registered: true,
                            online: true,
                        };
                        if card::draw_card(ui, &preview, 320.0) {
                            ui.ctx().request_repaint_after(Duration::from_millis(33));
                        }
                    });
                });
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    let s = ui.add(
                        egui::Button::new(RichText::new("Lagre").strong().color(Color32::WHITE))
                            .fill(theme::ACCENT)
                            .min_size(vec2(120.0, 36.0)),
                    );
                    if s.clicked() {
                        save = true;
                    }
                    if ui.add(egui::Button::new("Avbryt").min_size(vec2(90.0, 36.0))).clicked() {
                        close = true;
                    }
                });
            });
        if save && let Some(ed) = &self.editor {
            let (c, o) = (&ed.card, &ed.original);
            let changes = [
                ("status", &c.status, &o.status),
                ("bio", &c.bio, &o.bio),
                ("avatar", &c.avatar, &o.avatar),
                ("banner", &c.banner, &o.banner),
                ("aksent", &c.accent, &o.accent),
                ("effekt", &c.effect, &o.effect),
            ];
            for (cmd, new, old) in changes {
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
    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, view, next)) = self.shot.clone() else {
            return;
        };
        let t = ctx.input(|i| i.time);
        ctx.request_repaint_after(Duration::from_millis(100));
        if t < next {
            return;
        }
        // Neste steg om to sekunder, så serveren rekker å svare.
        let mut then = |view: &str| self.shot = Some((path.clone(), view.to_string(), t + 2.0));
        if view == "friends" {
            self.chat.view = View::Friends;
            then("shot");
        } else if let Some(n) = view.strip_prefix("card:") {
            self.show_card = Some(n.to_string());
            then("shot");
        } else if let Some(n) = view.strip_prefix("dm:") {
            let n = n.to_string();
            then("shot");
            self.open_dm(&n);
        } else if view == "editor" {
            then("shot");
            self.open_editor();
        } else if let Some(rest) = view.strip_prefix("login:") {
            // `login:navn:passord`, eller `login:navn:feil:riktig` for å prøve feil
            // passord først og så riktig på samme tilkobling.
            let parts: Vec<String> = rest.split(':').map(str::to_string).collect();
            match parts.get(2) {
                Some(right) => then(&format!("retry:{right}")),
                None => then("shot"),
            }
            self.name = parts[0].clone();
            self.password = parts.get(1).cloned().unwrap_or_default();
            self.submit_login();
        } else if let Some(pw) = view.strip_prefix("retry:") {
            then("shot");
            self.password = pw.to_string();
            self.submit_login();
        } else if view == "shot" {
            self.shot = Some((path.clone(), "venter".into(), f64::INFINITY));
            ctx.request_screenshot(move |img| {
                let [w, h] = img.resolution();
                let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                let _ =
                    image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8);
                std::process::exit(0);
            });
        } else {
            then("shot");
        }
    }
}

impl eframe::App for ChatApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.screenshot(&ctx);
        if cfg!(target_os = "macos") {
            title_bar(ui);
        }
        match self.screen {
            Screen::Login => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(theme::RAIL))
                    .show(ui, |ui| self.login_ui(ui));
            }
            Screen::Main => self.main_ui(ui),
        }
    }
}

// ── Små byggeklosser ───────────────────────────────────────────────

/// På Mac er tittellinja skjult; denne stripa kan dras i og gir plass til
/// trafikklysene øverst til venstre.
fn title_bar(ui: &mut egui::Ui) {
    egui::Panel::top("titlebar")
        .exact_size(30.0)
        .show_separator_line(false)
        .frame(egui::Frame::NONE.fill(theme::RAIL))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let resp = ui.interact(rect, Id::unique("titlebar-drag"), Sense::click_and_drag());
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "RUST CHAT",
                egui::FontId::proportional(12.0),
                theme::FAINT,
            );
            if resp.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if resp.double_clicked() {
                let max = ui.input(|i| i.viewport().maximized.unwrap_or(false));
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
            }
        });
}

/// «ANSI Shadow»-logoen fra terminalen, i oransje med mørkere skygge.
fn logo(ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for line in rust_chat::LOGO {
            let mut job = egui::text::LayoutJob::default();
            for ch in line.chars() {
                let color = if ch == '█' {
                    theme::ACCENT
                } else {
                    theme::ACCENT_DARK
                };
                job.append(
                    &ch.to_string(),
                    0.0,
                    egui::TextFormat {
                        font_id: egui::FontId::monospace(9.2),
                        color,
                        line_height: Some(10.0),
                        ..Default::default()
                    },
                );
            }
            ui.label(job);
        }
    });
}

fn header(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0, theme::RAIL),
    );
    let inner = rect.shrink2(vec2(16.0, 0.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        add,
    );
}

fn section(ui: &mut egui::Ui, title: &str, plus: Option<&mut Option<String>>) {
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.label(RichText::new(title).small().strong().color(theme::FAINT));
        if let Some(plus) = plus {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                if ui
                    .add(
                        egui::Button::new(RichText::new("+").size(16.0).color(theme::MUTED))
                            .frame(false),
                    )
                    .on_hover_text("Bli med i et rom")
                    .clicked()
                {
                    *plus = Some(String::new());
                }
            });
        }
    });
}

/// En klikkbar rad i en liste, med hover og valgt-farge.
fn row(ui: &mut egui::Ui, selected: bool, add: impl FnOnce(&mut egui::Ui)) -> egui::Response {
    let bg = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::NONE
        .inner_margin(Margin::symmetric(10, 6))
        .outer_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(add);
        });
    let rect = inner.response.rect.shrink2(vec2(8.0, 1.0));
    let resp = ui.interact(rect, inner.response.id.with("row"), Sense::click());
    let fill = if selected {
        theme::SELECTED
    } else if resp.hovered() {
        theme::HOVER
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .set(bg, egui::Shape::rect_filled(rect, 6, fill));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Rundt ikon i venstre stripe; blir en avrundet firkant når den er valgt eller hovres.
fn rail_button(
    ui: &mut egui::Ui,
    selected: bool,
    text: &str,
    tip: &str,
    badge: usize,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(72.0, 56.0), Sense::click());
    let center = rect.center();
    let hovered = resp.hovered();
    let t = ui.ctx().animate_bool(resp.id, selected || hovered);
    let radius = 24.0 - t * 8.0;
    let fill = if selected || hovered {
        if text == "+" {
            theme::ONLINE
        } else {
            theme::ACCENT
        }
    } else {
        theme::FIELD
    };
    let sq = egui::Rect::from_center_size(center, vec2(48.0, 48.0));
    ui.painter()
        .rect_filled(sq, CornerRadius::same(radius as u8), fill);
    let color = if selected || hovered {
        Color32::WHITE
    } else if text == "+" {
        theme::ONLINE
    } else {
        theme::TEXT
    };
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::proportional(if text.len() > 2 { 18.0 } else { 20.0 }),
        color,
    );
    // Pillen til venstre viser hvor du er.
    if selected || hovered {
        let h = if selected { 36.0 } else { 18.0 };
        let pill =
            egui::Rect::from_min_size(egui::pos2(rect.left(), center.y - h / 2.0), vec2(4.0, h));
        ui.painter().rect_filled(
            pill,
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: 4,
                se: 4,
            },
            Color32::WHITE,
        );
    }
    if badge > 0 {
        let p = sq.right_bottom() - vec2(4.0, 4.0);
        ui.painter().circle_filled(p, 10.0, theme::RAIL);
        ui.painter().circle_filled(p, 8.0, theme::DANGER);
        ui.painter().text(
            p,
            egui::Align2::CENTER_CENTER,
            badge.min(99).to_string(),
            egui::FontId::proportional(10.5),
            Color32::WHITE,
        );
    }
    resp.on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Bred knapp med sentrert tekst.
fn wide_button(ui: &mut egui::Ui, text: &str, fill: Color32, width: f32) -> egui::Response {
    ui.horizontal(|ui| {
        ui.add(
            egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
                .fill(fill)
                .corner_radius(8)
                .min_size(vec2(width, 36.0)),
        )
    })
    .inner
}

fn count_badge(ui: &mut egui::Ui, n: usize) {
    egui::Frame::NONE
        .fill(theme::DANGER)
        .corner_radius(9)
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(n.min(99).to_string())
                    .size(11.0)
                    .strong()
                    .color(Color32::WHITE),
            );
        });
}

fn tab(ui: &mut egui::Ui, value: &mut Auth, this: Auth, label: &str) {
    let sel = *value == this;
    let b = egui::Button::new(RichText::new(label).strong().color(if sel {
        theme::TEXT
    } else {
        theme::MUTED
    }))
    .fill(if sel {
        theme::SELECTED
    } else {
        Color32::TRANSPARENT
    })
    .corner_radius(6);
    if ui.add(b).clicked() {
        *value = this;
    }
}

fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).small().strong().color(theme::MUTED));
}

fn input(ui: &mut egui::Ui, text: &mut String, hint: &str, password: bool) -> egui::Response {
    egui::Frame::NONE
        .fill(theme::RAIL)
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(text)
                    .hint_text(RichText::new(hint).color(theme::FAINT))
                    .password(password)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            )
        })
        .inner
}

fn pick(ui: &mut egui::Ui, selected: bool, text: RichText) -> egui::Response {
    ui.add(
        egui::Button::new(text)
            .fill(if selected {
                theme::ACCENT_DARK
            } else {
                theme::FIELD
            })
            .stroke(if selected {
                Stroke::new(1.5, theme::ACCENT)
            } else {
                Stroke::NONE
            })
            .corner_radius(8)
            .min_size(vec2(36.0, 34.0)),
    )
}

fn empty(ui: &mut egui::Ui, text: &str) {
    ui.add_space(30.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(text).color(theme::FAINT));
    });
}

fn empty_state(ui: &mut egui::Ui, view: &View) {
    ui.add_space(40.0);
    ui.vertical_centered(|ui| {
        let (title, sub) = match view {
            View::Dm(p) => (
                format!("Dette er starten på samtalen med {p}"),
                "Bare dere to ser den.",
            ),
            _ => (
                "Velkommen!".to_string(),
                "Si hei, eller skriv /hjelp for å se hva du kan gjøre.",
            ),
        };
        ui.label(RichText::new(title).size(22.0).strong());
        ui.label(RichText::new(sub).color(theme::MUTED));
    });
}
