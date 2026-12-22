//! Tilkobling og innlogging.

use super::*;

impl ChatApp {
    pub(super) fn start_connect(&mut self) {
        self.server = with_port(&self.server);
        self.connected_to = self.server.clone();
        self.connecting = true;
        self.notice = None;
        self.identity_changed = None;
        self.net.connect(&self.server);
    }

    /// Stoler på den nye identiteten og kobler til på nytt.
    pub(super) fn trust_new_identity(&mut self) {
        if let Some((addr, fingerprint)) = self.identity_changed.take() {
            rust_chat::net::trust(&addr, &fingerprint);
            self.start_connect();
        }
    }

    pub(super) fn logout(&mut self) {
        if self.chat.logged_in.is_some() {
            if self.outbox.unsent(&self.server) > 0 {
                self.confirm_logout = true;
            } else {
                self.net.send("/loggut");
            }
        } else {
            self.reconnect = false;
            self.screen = Screen::Login;
            self.net.disconnect();
        }
    }

    pub(super) fn submit_login(&mut self) {
        let verb = match self.auth {
            Auth::Login => "logginn",
            Auth::Register => "registrer",
        };
        if let Some(problem) = check_login(self.auth, self.name.trim(), &self.password) {
            self.notice = Some(problem);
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

    pub(super) fn guest(&mut self) {
        self.outbox.account = None;
        self.pending_auth = None;
        self.resume = None;
        self.screen = Screen::Main;
        self.reconnect = true;
        // Allerede koblet til riktig server: bare gå inn.
        if !(self.connected && with_port(&self.server) == self.connected_to) {
            self.start_connect();
        }
    }

    pub(super) fn login_ui(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let rect = ui.max_rect();
        let now = ui.input(|i| i.time);
        let boot = *self.boot.get_or_insert(now);
        let t = (now - boot) as f32;
        dot_grid(ui.painter(), rect);

        let width = 640.0f32.min(rect.width() - 40.0);
        let other = ![PUBLIC_SERVER, LOCAL_SERVER].contains(&with_port(&self.server).as_str());
        // Lavt vindu (eller stor tekst): mindre logo og ingen oppstartstekst.
        let compact = rect.height() < 540.0;
        let height = if compact { 300.0 } else { 424.0 }
            + if other { 30.0 } else { 0.0 }
            + if self.notice.is_some() { 40.0 } else { 0.0 };
        let top = (rect.center().y - height / 2.0).max(rect.top() + 14.0);
        let area = Rect::from_min_size(
            pos2(rect.center().x - width / 2.0, top),
            vec2(width, height),
        );
        let mut ui = ui.new_child(UiBuilder::new().max_rect(area.shrink2(vec2(28.0, 26.0))));
        logo(&mut ui, if compact { 7.0 } else { 10.5 });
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
        let lines = if compact { &lines[..0] } else { &lines[..] };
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
        ui.add_space(if compact { 2.0 } else { 14.0 });

        // Feilen står ved det den gjelder; ellers nederst.
        let from_network = self.identity_changed.is_some()
            || (self.notice.is_some()
                && self.notice == self.last_error.as_deref().map(friendly_error));
        let field = match &self.notice {
            Some(_) if from_network => Some(Field::Server),
            Some(n) => login_field(n),
            None => None,
        };
        // Serveren svarer med en kommando; her er det en knapp.
        let error = self
            .notice
            .clone()
            .unwrap_or_default()
            .replace("Logg inn med /logginn.", "Velg «logg inn» over.");
        let mut trust = false;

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
        if field == Some(Field::Server) {
            field_error(&mut ui, &error);
            trust = self.identity_changed.is_some()
                && tbtn(&mut ui, "stol på den nye serveren", false).clicked();
        }
        ui.add_space(6.0);
        let n = prompt(&mut ui, "bruker", &mut self.name, "brukernavn", false);
        if field == Some(Field::Name) {
            field_error(&mut ui, &error);
        }
        let pw = prompt(&mut ui, "passord", &mut self.password, "minst 6 tegn", true);
        if field == Some(Field::Password) {
            field_error(&mut ui, &error);
        }
        // Markøren settes én gang, så Tab kan gå videre herfra.
        if !self.comfort.login_focused {
            self.comfort.login_focused = true;
            if self.name.is_empty() {
                n.request_focus();
            } else {
                pw.request_focus();
            }
        }
        // Retter man på noe, er den gamle feilen ikke lenger sann.
        if (n.changed() || pw.changed()) && !from_network {
            self.notice = None;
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
            let guest = ui.add_enabled(
                !busy,
                egui::Button::new(RichText::new("fortsett som gjest →").color(c.dim)).frame(false),
            );
            focus_ring(ui, &guest);
            if guest.clicked() {
                self.guest();
            }
        });
        if field.is_none() && !error.is_empty() {
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("[feil]").color(c.err));
                ui.label(RichText::new(&error).color(c.err));
            });
        }
        if trust {
            self.trust_new_identity();
        }
        let bottom = area.bottom().max(ui.min_rect().bottom() + 22.0);
        theme::frame_title(
            ui.painter(),
            area.with_max_y(bottom),
            "rust-chat // innlogging",
            "tcp · quic",
            true,
        );
    }
}

/// Hvilket felt en feilmelding hører til.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Server,
    Name,
    Password,
}

/// Plasserer serverens svar ved riktig felt.
fn login_field(text: &str) -> Option<Field> {
    let has = |parts: &[&str]| parts.iter().any(|p| text.contains(p));
    if has(&["Passordet", "Feil brukernavn eller passord", "feil passord"]) {
        Some(Field::Password)
    } else if has(&[
        "allerede registrert",
        "nettopp registrert",
        "Noen bruker navnet",
        "brukernavn",
        "Navnet må",
        "utestengt",
    ]) {
        Some(Field::Name)
    } else {
        None
    }
}

/// Det vi kan si fra om uten å spørre serveren.
fn check_login(auth: Auth, name: &str, password: &str) -> Option<String> {
    let min = rust_chat::accounts::MIN_PASSWORD;
    if name.is_empty() {
        Some("Skriv et brukernavn.".into())
    } else if let Err(e) = rust_chat::validate_name(name) {
        Some(e)
    } else if password.is_empty() {
        Some("Passordet mangler.".into())
    } else if auth == Auth::Register && password.trim().chars().count() < min {
        Some(format!("Passordet må ha minst {min} tegn."))
    } else {
        None
    }
}

fn field_error(ui: &mut egui::Ui, text: &str) {
    ui.add_space(3.0);
    ui.horizontal_top(|ui| {
        ui.add_space(9.0 * 8.0);
        ui.add(egui::Label::new(RichText::new(text).small().color(p().err)).wrap());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_land_on_their_field() {
        let field = |auth, name, pw| check_login(auth, name, pw).and_then(|e| login_field(&e));
        assert_eq!(field(Auth::Register, "", "hemmelig"), Some(Field::Name));
        assert_eq!(
            field(Auth::Register, "to ord", "hemmelig"),
            Some(Field::Name)
        );
        assert_eq!(field(Auth::Register, "Kari", "kort"), Some(Field::Password));
        assert_eq!(field(Auth::Login, "Kari", ""), Some(Field::Password));
        assert_eq!(check_login(Auth::Login, "Kari", "kort"), None);
        for (text, want) in [
            (
                "Kari er allerede registrert. Logg inn med /logginn.",
                Field::Name,
            ),
            ("Noen bruker navnet Kari akkurat nå.", Field::Name),
            ("Feil brukernavn eller passord.", Field::Password),
            (
                "For mange feil passord. Koble til på nytt.",
                Field::Password,
            ),
        ] {
            assert_eq!(login_field(text), Some(want), "{text}");
        }
    }
}
