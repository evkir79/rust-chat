//! Innstillinger (Ctrl/Cmd+,) og hjelp (`/hjelp`).

use super::calls::mic_meter;
use super::*;
use crate::voice::{PttKey, threshold};

impl ChatApp {
    pub(super) fn set_icon(&mut self, ctx: &egui::Context, name: &str) {
        config::set_setting("ikon", name);
        let data = std::sync::Arc::new(crate::icon::icon_data_for(name));
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(data)));
    }

    /// Se etter ny versjon nå. Den som spør selv, får svar også om stripa er lukket før.
    pub(super) fn check_updates(&mut self) {
        config::set_setting("oppdatering-skjult", "");
        self.updates.check();
    }

    pub(super) fn settings_modal(&mut self, ctx: &egui::Context) {
        if !self.settings {
            return;
        }
        // Meldingsfeltet skal ikke holde på Tab bak vinduet.
        ctx.memory_mut(|m| m.surrender_focus(Id::unique("chat-input")));
        let c = p();
        let mut profile = false;
        let height = (ctx.content_rect().height() - 120.0).max(200.0);
        let close = window(
            ctx,
            "innstillinger",
            "innstillinger",
            "esc lukker",
            600.0,
            |ui| {
                ui.horizontal(|ui| {
                    if tbtn(ui, "generelt", !self.settings_voice).clicked() {
                        self.settings_voice = false;
                    }
                    if tbtn(ui, "tale", self.settings_voice).clicked() && !self.settings_voice {
                        self.settings_voice = true;
                        self.voice.list_devices();
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt(("settings", self.settings_voice))
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add_space(4.0);
                        if self.settings_voice {
                            self.voice_settings(ui);
                            return;
                        }
                        line(ui, "størrelse", |ui| {
                            for size in comfort::SIZES {
                                if tbtn(ui, &format!("{size}%"), self.comfort.size == size)
                                    .clicked()
                                {
                                    self.set_text_size(size);
                                }
                            }
                        });
                        let note = match self.size_capped(ui.ctx()) {
                            Some(now) => {
                                format!("Vinduet har bare plass til {now} %. Gjør det større.")
                            }
                            None => format!(
                                "Også {} {}, og {} for vanlig.",
                                keys("+"),
                                keys("−"),
                                keys("0")
                            ),
                        };
                        hint(ui, &note);
                        divider(ui);
                        line(ui, "fosfor", |ui| {
                            for pal in theme::PALETTES {
                                if swatch(ui, &pal, c.name == pal.name).clicked() {
                                    self.set_phosphor(ui.ctx(), pal.name);
                                }
                            }
                        });
                        hint(ui, "Egen farge: /fosfor #hex");
                        line(ui, "skannlinjer", |ui| {
                            for (on, text) in [(true, "på"), (false, "av")] {
                                if tbtn(ui, text, theme::crt() == on).clicked()
                                    && theme::crt() != on
                                {
                                    self.toggle_crt();
                                }
                            }
                        });
                        let icon =
                            config::setting("ikon").unwrap_or_else(|| crate::icon::ICONS[0].into());
                        line(ui, "appikon", |ui| {
                            for name in crate::icon::ICONS {
                                if tbtn(ui, name, icon == name).clicked() {
                                    self.set_icon(ui.ctx(), name);
                                }
                            }
                        });
                        if cfg!(target_os = "macos") {
                            hint(ui, "Vises i Docken neste gang du starter appen.");
                        }
                        divider(ui);
                        line(ui, "lyder", |ui| {
                            let mut vol = sound::volume();
                            ui.spacing_mut().slider_width = 220.0;
                            // Synlig spor, fylt opp til verdien.
                            ui.visuals_mut().widgets.inactive.bg_fill = c.line;
                            ui.visuals_mut().selection.bg_fill = c.accent;
                            let r = ui.add(
                                egui::Slider::new(&mut vol, 0..=100)
                                    .suffix(" %")
                                    .trailing_fill(true),
                            );
                            if r.changed() {
                                sound::set_volume(vol);
                            }
                            if r.drag_stopped() || tbtn(ui, "prøv", false).clicked() {
                                sound::play(Sound::Dm);
                            }
                        });
                        let mode = config::setting("varsler").unwrap_or_else(|| "nevninger".into());
                        line(ui, "varsler", |ui| {
                            for name in ["alle", "nevninger", "av"] {
                                if tbtn(ui, name, mode == name).clicked() {
                                    config::set_setting("varsler", name);
                                }
                            }
                        });
                        if varsel::denied() {
                            ui.label(RichText::new(varsel::DENIED_HELP).small().color(c.err));
                        } else {
                            hint(
                                ui,
                                "«nevninger» gjelder også private meldinger og venneforespørsler.",
                            );
                        }
                        divider(ui);
                        line(ui, "ny versjon", |ui| {
                            for (value, text) in [("på", "automatisk"), ("av", "av")] {
                                if tbtn(ui, text, crate::update::auto() == (value == "på"))
                                    .clicked()
                                {
                                    config::set_setting("oppdatering", value);
                                }
                            }
                            if tbtn(ui, "sjekk nå", false).clicked() {
                                self.update_note = Some("ser etter ny versjon …".into());
                                self.check_updates();
                            }
                        });
                        let note = match (&self.updates.found, &self.update_note) {
                            (Some(u), _) => format!("v{} er ute. Se stripa øverst.", u.version),
                            (None, Some(n)) => n.clone(),
                            _ => format!("Du har v{}.", env!("CARGO_PKG_VERSION")),
                        };
                        hint(ui, &note);
                        ui.add_space(12.0);
                        profile = tbtn(ui, "rediger profil", false).clicked();
                    });
            },
        );
        if profile {
            self.settings = false;
            self.open_editor();
        } else if close {
            self.settings = false;
            self.settings_voice = false;
            self.update_note = None;
            self.focus_input = true;
        }
    }

    /// Fanen «tale»: enheter, støydemping og når mikrofonen sender.
    fn voice_settings(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let devices = self.voice.devices();
        if devices.is_none() {
            // Listen hentes i lydtråden: tegn på nytt til den er her.
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let devices = devices.unwrap_or_default();
        for (input, label, list) in [
            (true, "mikrofon", &devices.inputs),
            (false, "høyttaler", &devices.outputs),
        ] {
            let chosen = self.voice.device(input);
            let mut pick = None;
            line(ui, label, |ui| {
                let name = chosen.as_ref().map_or("standard", |d| d.name.as_str());
                egui::ComboBox::from_id_salt(label)
                    .width(360.0)
                    .truncate()
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(chosen.is_none(), "standard").clicked() {
                            pick = Some(None);
                        }
                        for d in list {
                            let on = chosen.as_ref().is_some_and(|c| c.id == d.id);
                            if ui.selectable_label(on, &d.name).clicked() {
                                pick = Some(Some(d.clone()));
                            }
                        }
                    });
            });
            if let Some(device) = pick {
                self.voice.set_device(input, device);
            }
            let gone =
                chosen.is_some_and(|d| !list.is_empty() && list.iter().all(|x| x.id != d.id));
            if gone {
                hint(ui, "Ikke koblet til. Standardenheten brukes så lenge.");
            }
        }
        line(ui, "", |ui| {
            if tbtn(ui, "oppdater listen", false).clicked() {
                self.voice.list_devices();
            }
        });
        divider(ui);
        line(ui, "støydemping", |ui| {
            for (on, text) in [(true, "på"), (false, "av")] {
                if tbtn(ui, text, self.voice.denoise() == on).clicked() {
                    self.voice.set_denoise(on);
                }
            }
        });
        hint(ui, "Demper vifte, sus og annen jevn støy før lyden sendes.");
        let ptt = self.voice.push_to_talk();
        line(ui, "send når", |ui| {
            if tbtn(ui, "du snakker", !ptt).clicked() {
                self.voice.set_push_to_talk(false);
            }
            if tbtn(ui, "tasten holdes", ptt).clicked() {
                self.voice.set_push_to_talk(true);
            }
        });
        if ptt {
            line(ui, "tast", |ui| {
                for key in PttKey::ALL {
                    // Utenfor Mac er Ctrl med i hurtigtastene, og Ctrl+V ville åpnet mikrofonen.
                    if key == PttKey::Ctrl && !cfg!(target_os = "macos") {
                        continue;
                    }
                    if tbtn(ui, key.label(), self.voice.ptt_key() == key).clicked() {
                        self.voice.set_ptt_key(key);
                    }
                }
            });
            hint(ui, "Virker bare når Rust Chat-vinduet er i bruk.");
            if self.voice.ptt_key() == PttKey::F8 && cfg!(target_os = "macos") {
                hint(ui, "På Mac må du vanligvis holde fn sammen med F8.");
            }
        } else {
            line(ui, "følsomhet", |ui| {
                let mut value = self.voice.sensitivity();
                ui.spacing_mut().slider_width = 220.0;
                ui.visuals_mut().widgets.inactive.bg_fill = c.line;
                ui.visuals_mut().selection.bg_fill = c.accent;
                let r = ui.add(egui::Slider::new(&mut value, 0..=100).trailing_fill(true));
                if r.changed() || r.drag_stopped() {
                    self.voice.set_sensitivity(value, !r.dragged());
                }
            });
            hint(ui, "Høyere tall fanger opp svakere lyd.");
        }
        divider(ui);
        let live = self.voice.is_active();
        let testing = self.voice.is_monitoring();
        line(ui, "nivå", |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let lvl = if live || testing {
                self.voice.mic_level()
            } else {
                0.0
            };
            let mark = (!ptt).then(|| threshold(self.voice.sensitivity()));
            mic_meter(ui, lvl, 30, mark);
            if live || testing {
                let (text, color) = if self.voice.me_speaking() {
                    ("  åpen", c.ok)
                } else {
                    ("  stille", c.faint)
                };
                ui.label(RichText::new(text).small().color(color));
            }
        });
        if live {
            hint(ui, "Du er i tale, så måleren viser det som sendes.");
        } else {
            line(ui, "", |ui| {
                let text = if testing {
                    "stopp testen"
                } else {
                    "test mikrofonen"
                };
                if tbtn(ui, text, testing).clicked() {
                    self.voice.set_monitoring(!testing);
                }
            });
        }
        if live || testing {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
        divider(ui);
        line(ui, "ekkodemping", |ui| {
            for (on, text) in [(true, "på"), (false, "av")] {
                if tbtn(ui, text, self.voice.echo_cancel() == on).clicked() {
                    self.voice.set_echo_cancel(on);
                }
            }
        });
        hint(
            ui,
            "For deg uten hodetelefoner: trekker lyden fra de andre ut av mikrofonen,",
        );
        hint(
            ui,
            "så dere kan snakke samtidig. Ny: ikke prøvd med ekte lyd ennå.",
        );
        divider(ui);
        line(ui, "ekkosperre", |ui| {
            for (on, text) in [(true, "på"), (false, "av")] {
                if tbtn(ui, text, self.voice.echo_guard() == on).clicked() {
                    self.voice.set_echo_guard(on);
                }
            }
        });
        hint(
            ui,
            "For deg uten hodetelefoner, med «du snakker»: mikrofonen åpner",
        );
        hint(
            ui,
            "ikke for det høyttaleren spiller. Snakk tydelig over de andre.",
        );
    }

    /// Alle kommandoene, med søk. Et klikk setter kommandoen inn i feltet.
    pub(super) fn help_modal(&mut self, ctx: &egui::Context) {
        let Some(mut query) = self.help.take() else {
            return;
        };
        let c = p();
        let mut chosen = None;
        let close = window(ctx, "hjelp", "hjelp", "esc lukker", 640.0, |ui| {
            let r = search_line(ui, &mut query, "søk etter en kommando");
            r.request_focus();
            ui.add_space(6.0);
            let q = query.trim().to_lowercase();
            let height = (ui.ctx().content_rect().height() - 220.0).clamp(200.0, 520.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 16.0;
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let mut any = false;
                    let mut group = "";
                    for (title, name, usage, help) in self.help_entries() {
                        if !format!("{usage} {help}").to_lowercase().contains(&q) {
                            continue;
                        }
                        any = true;
                        if group != title {
                            group = title;
                            section(ui, title);
                        }
                        let resp = row(ui, false, |ui| {
                            let left = ui.cursor().left();
                            ui.label(RichText::new(usage).color(c.text));
                            ui.add_space((left + 270.0 - ui.cursor().left()).max(8.0));
                            ui.add(
                                egui::Label::new(RichText::new(help).small().color(c.dim))
                                    .truncate(),
                            );
                        });
                        if !name.is_empty() && resp.clicked() {
                            chosen = Some(name);
                        }
                    }
                    if !any {
                        ui.label(RichText::new("ingen treff").color(c.faint));
                    }
                });
        });
        if let Some(name) = chosen {
            self.input = format!("{name} ");
            self.focus_input = true;
        } else if close {
            self.focus_input = true;
        } else {
            self.help = Some(query);
        }
    }

    /// (gruppe, kommando, bruk, forklaring). Taster har ingen kommando.
    fn help_entries(&self) -> Vec<(&'static str, &'static str, String, &'static str)> {
        let mut out = vec![
            (
                "Taster",
                "",
                keys("K"),
                "hopp til rom, person eller handling",
            ),
            (
                "Taster",
                "",
                keys("E"),
                "emojier, klistremerker og lydtavle",
            ),
            ("Taster", "", keys("P"), "rediger profilen din"),
            ("Taster", "", keys("F"), "venner"),
            (
                "Taster",
                "",
                if cfg!(target_os = "macos") {
                    "⌥↑ ⌥↓".into()
                } else {
                    "Alt+↑ Alt+↓".into()
                },
                "forrige og neste rom eller samtale",
            ),
            ("Taster", "", keys("1–9"), "gå til rom nummer 1–9"),
            (
                "Taster",
                "",
                format!("{} {} {}", keys("+"), keys("−"), keys("0")),
                "større, mindre og vanlig tekst",
            ),
            (
                "Taster",
                "",
                "Tab".into(),
                "neste felt eller knapp i innlogging og vinduer",
            ),
            ("Taster", "", keys(","), "innstillinger"),
            ("Taster", "", keys("M"), "demp mikrofonen i talen"),
            ("Taster", "", "Shift+Enter".into(), "ny linje i meldingen"),
            (
                "Taster",
                "",
                "↑".into(),
                "i tomt felt: rediger siste melding",
            ),
            ("Taster", "", keys("↑↓"), "bla i det du har sendt"),
            (
                "Taster",
                "",
                "høyreklikk".into(),
                "flere valg på personer og rom",
            ),
        ];
        for (name, args, help) in APP_COMMANDS {
            out.push(("Appen", name, format!("{name} {args}"), help));
        }
        for group in commands::GROUPS {
            for c in commands::ALL.iter().filter(|c| c.group == group) {
                if self.offers(c) && !APP_COMMANDS.iter().any(|a| a.0 == c.name) {
                    out.push((group, c.name, c.usage(), c.help));
                }
            }
        }
        out
    }

    /// Er kommandoen til noe nytte nå? Innlogging er det ikke når man er inne.
    pub(super) fn offers(&self, c: &commands::Cmd) -> bool {
        let inside = self.chat.logged_in.is_some();
        match c.name {
            "/registrer" | "/logginn" => !inside,
            "/loggut" => inside,
            _ => c.group != "Admin" || self.chat.admin,
        }
    }
}

/// Så langt inn starter valgene.
const VALUES: f32 = 104.0;

/// En rad med navn til venstre og valg til høyre.
fn line(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(5.0);
    ui.horizontal(|ui| {
        let left = ui.cursor().left();
        ui.label(RichText::new(label).color(p().faint));
        ui.add_space(left + VALUES - ui.cursor().left());
        ui.spacing_mut().item_spacing.x = 6.0;
        add(ui);
    });
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(VALUES);
        ui.label(RichText::new(text).small().color(p().faint));
    });
}

fn divider(ui: &mut egui::Ui) {
    ui.add_space(9.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, p().line);
    ui.add_space(4.0);
}

/// En fargeprøve for et tema.
fn swatch(ui: &mut egui::Ui, pal: &theme::Palette, selected: bool) -> egui::Response {
    let c = p();
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 26.0), Sense::click());
    let inner = rect.shrink(3.0);
    ui.painter().rect_filled(inner, 2, pal.bg);
    ui.painter()
        .rect_filled(inner.shrink2(vec2(7.0, 6.0)), 1, pal.accent);
    let stroke = if selected {
        Stroke::new(2.0, c.accent)
    } else {
        Stroke::new(1.0, if resp.hovered() { c.dim } else { c.line })
    };
    ui.painter()
        .rect_stroke(rect.shrink(1.0), 3, stroke, egui::StrokeKind::Inside);
    focus_ring(ui, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(pal.name)
}
