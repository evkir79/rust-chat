//! Stripene øverst og nederst.

use super::*;

impl ChatApp {
    /// Stripe øverst når en ny versjon er ute.
    pub(super) fn update_banner(&mut self, ui: &mut egui::Ui) {
        let Some(update) = self.updates.found.clone() else {
            return;
        };
        let c = p();
        let (mut get, mut news, mut later) = (false, false, false);
        egui::Panel::top("oppdatering")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme::alpha(c.accent, 34))
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show(ui, |ui| {
                let text = if !self.updates.downloading {
                    format!("[+] Rust Chat v{} er ute", update.version)
                } else if cfg!(target_os = "macos") {
                    "[+] Lastes ned i nettleseren. Avslutt med Cmd+Q, pakk ut og bytt ut den gamle appen"
                        .into()
                } else {
                    "[+] Lastes ned i nettleseren. Avslutt appen og bruk den nye filen".into()
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    later = tbtn(ui, "senere", false).clicked();
                    news = tbtn(ui, "hva er nytt", false).clicked();
                    get = tbtn(ui, "last ned", false).clicked();
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(c.accent)).wrap());
                    });
                });
            });
        if get {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&update.download));
            self.updates.downloading = true;
        }
        if news {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&update.page));
        }
        if later {
            config::set_setting("oppdatering-skjult", &update.version);
            self.updates.found = None;
        }
    }

    /// Stripe øverst mens appen ikke er koblet til: hva som er galt, når den
    /// prøver igjen, og knapper for å prøve nå eller velge en annen server.
    pub(super) fn offline_banner(&mut self, ui: &mut egui::Ui) {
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

    /// Hurtigtastene nederst, som i en terminalapp.
    pub(super) fn hint_bar(&mut self, ui: &mut egui::Ui) {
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
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let vol = sound::volume();
                        let txt = if vol > 0 { "lyder på" } else { "lyder av" };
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
                        if ui.ctx().content_rect().width() >= 820.0 {
                            ui.label(RichText::new("fosfor").small().color(c.faint));
                        }

                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let mut items = vec![
                                (keys("K"), "hopp", None),
                                (keys("P"), "profil", Some(Action::Profile)),
                                (keys("F"), "venner", Some(Action::Friends)),
                            ];
                            if self.voice.is_active() {
                                items.push((keys("M"), "demp mik", Some(Action::Mute)));
                            }
                            items.push((keys(","), "innstillinger", Some(Action::Settings)));
                            items.push(("/hjelp".into(), "kommandoer", Some(Action::Help)));
                            // Er vinduet for smalt, faller de minst viktige bort i stedet
                            // for å havne oppå valgene til høyre.
                            let cw = ui.fonts_mut(|f| f.glyph_width(&mono(11.0), 'M'));
                            let need = |key: &str, what: &str| {
                                (key.chars().count() + what.chars().count() + 4) as f32 * cw + 8.0
                            };
                            let mut room = ui.available_width();
                            let mut keep = vec![false; items.len()];
                            for what in [
                                "kommandoer",
                                "hopp",
                                "demp mik",
                                "innstillinger",
                                "profil",
                                "venner",
                            ] {
                                if let Some(i) = items.iter().position(|item| item.1 == what) {
                                    let width = need(&items[i].0, what);
                                    if width <= room {
                                        room -= width;
                                        keep[i] = true;
                                    }
                                }
                            }
                            let items = items
                                .into_iter()
                                .zip(keep)
                                .filter_map(|(i, k)| k.then_some(i));
                            for (key, what, action) in items {
                                let r = ui.add(
                                    egui::Label::new(
                                        RichText::new(format!(" {key} "))
                                            .small()
                                            .color(c.bg)
                                            .background_color(c.dim),
                                    )
                                    .sense(Sense::click()),
                                ) | ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{what}  ")).small().color(c.dim),
                                    )
                                    .sense(Sense::click()),
                                );
                                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    match action {
                                        Some(a) => self.run_action(ui.ctx(), a),
                                        None => self.palette = Some(Palette::default()),
                                    }
                                }
                            }
                        });
                    });
                });
            });
    }

    /// Statuslinja øverst. På Mac er tittellinja skjult, så den kan dras i og
    /// gir plass til trafikklysene til venstre.
    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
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
                if testing() {
                    let at = pos2(rect.left() + left + 96.0, y);
                    let tag = painter.layout_no_wrap(" TEST ".into(), font.clone(), c.bg);
                    let tag_rect =
                        egui::Align2::LEFT_CENTER.anchor_size(at, tag.size() + vec2(0.0, 2.0));
                    painter.rect_filled(tag_rect, 2, c.ok);
                    painter.galley(tag_rect.min + vec2(0.0, 1.0), tag, c.bg);
                }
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
pub(super) fn friendly_error(raw: &str) -> String {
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
