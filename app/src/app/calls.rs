//! Tale og skjermdeling.

use super::*;
use crate::screen::{Choice, Picker};
use crate::voice::PttKey;

impl ChatApp {
    /// Starter lydkortet; serveren får beskjed når det kjører (se `poll_voice`).
    pub(super) fn join_voice(&mut self) {
        if self.voice_starting {
            return;
        }
        if self.voice.is_active() {
            // Allerede i en samtale i et annet rom: flytt den hit.
            let elsewhere = self
                .chat
                .call
                .as_ref()
                .is_some_and(|c| c.room != self.chat.room);
            if elsewhere && self.voice_joined.is_some() {
                self.chat.join_call();
                // Ny frist før serveren må ha meldt oss inn.
                self.voice_joined = None;
                self.voice_starting = true;
            }
            return;
        }
        if !self.connected {
            self.chat.system("Koble til en server først.");
            return;
        }
        self.voice_starting = true;
        self.voice.start();
    }

    pub(super) fn leave_voice(&mut self) {
        self.voice_starting = false;
        if self.voice.is_active() {
            self.voice.stop();
            self.net.send("/tale av");
        }
        self.voice_joined = None;
        self.chat.call = None;
    }

    pub(super) fn toggle_mute(&mut self) {
        let muted = !self.voice.is_muted();
        self.voice.set_muted(muted);
        sound::play(if muted { Sound::Mute } else { Sound::Unmute });
    }

    /// Åpner valget av skjerm. Delingen starter først når man bekrefter.
    pub(super) fn ask_share(&mut self) {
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
            let list = screen::targets();
            if list.is_empty() {
                self.chat.system("Fant ingen skjerm å dele.");
            } else {
                self.share_picker = Some((Picker::open(list), HashMap::new()));
            }
        }
    }

    pub(super) fn start_share(&mut self, target: screen::Target, now: f64) {
        self.share_picker = None;
        self.share = Some((Share::start(target, self.quality, self.net.sender()), now));
        self.net.send("/skjerm");
    }

    pub(super) fn stop_share(&mut self, tell: bool) {
        if self.share.take().is_some() && tell {
            self.net.send("/skjerm av");
        }
    }

    pub(super) fn watch_screen(&mut self, name: &str, now: f64) {
        self.viewer.open(name);
        self.watching = Some(Watching {
            name: name.to_string(),
            big: false,
            full: false,
            zoom: 1.0,
            center: vec2(0.5, 0.5),
            since: now,
            version: 0,
            texture: None,
        });
        self.chat.view = View::Room;
        self.net.send(format!("/skjerm se {name}"));
    }

    pub(super) fn close_screen(&mut self, tell: bool) {
        if let Some(w) = self.watching.take() {
            if w.full {
                self.fullscreen = Some(false);
            }
            self.viewer.close();
            if tell {
                self.net.send("/skjerm lukk");
            }
        }
    }

    pub(super) fn poll_screen(&mut self, ctx: &egui::Context, now: f64) {
        // Bytter man sted mens bildet fyller skjermen, går vinduet tilbake.
        if let Some(w) = &mut self.watching
            && w.full
            && self.chat.view != View::Room
        {
            w.full = false;
            self.fullscreen = Some(false);
        }
        if let Some(on) = self.fullscreen.take() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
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

    /// Står jeg i lista for talekanalen jeg tror jeg er i?
    fn in_voice_list(&self) -> bool {
        let me = self.chat.my_name();
        self.chat
            .call
            .iter()
            .flat_map(|c| &c.members)
            .any(|m| m.name.eq_ignore_ascii_case(me))
    }

    /// Holder mikrofonen rede på om tasten for «trykk for å snakke» er nede.
    pub(super) fn push_to_talk(&mut self, ctx: &egui::Context) {
        let key = self.voice.ptt_key();
        // Alt+pil bytter rom; det trykket skal ikke åpne mikrofonen.
        let (alt, arrow) = ctx.input(|i| {
            let arrow = i.key_down(Key::ArrowUp) || i.key_down(Key::ArrowDown);
            (i.modifiers.alt, arrow)
        });
        let chord = self.comfort.alt_chord(alt, arrow) && key == PttKey::Alt;
        let down = self.voice.push_to_talk()
            && !chord
            && ctx.input(|i| {
                // Et skjult eller inaktivt vindu får aldri med seg at tasten slippes.
                let focused = i.focused && i.raw.focused && i.viewport().visible() != Some(false);
                key.is_down(
                    focused,
                    i.modifiers.alt,
                    i.modifiers.ctrl,
                    i.key_down(Key::F8),
                )
            });
        self.voice.set_key_down(down);
    }

    pub(super) fn poll_voice(&mut self, ctx: &egui::Context, now: f64) {
        if let Some(note) = self.voice.take_notice() {
            self.chat.system(format!("Tale: {note}"));
        }
        // Mikrofontesten slutter når man går ut av fanen.
        if self.voice.is_monitoring() && !(self.settings && self.settings_voice) {
            self.voice.set_monitoring(false);
        }
        if let Some(err) = self.voice.take_error() {
            self.voice_starting = false;
            self.chat.system(format!("Tale: {err}"));
        }
        if self.voice_starting {
            if self.voice.is_active() {
                self.voice_starting = false;
                self.voice_joined = Some(now);
                self.chat.join_call();
                self.net.send("/tale");
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
        if let Some(joined) = self.voice_joined {
            // Serveren tok oss ut (kastet ut, eldre server ved rombytte), eller
            // forbindelsen falt: slå av lyden.
            if self.connected && !self.voice.is_active() {
                // Lyden kunne ikke åpnes igjen etter et bytte.
                self.net.send("/tale av");
                self.voice_joined = None;
                self.chat.call = None;
            } else if !self.connected
                || self.chat.call.is_none()
                || (now - joined > 2.0 && !self.in_voice_list())
            {
                self.voice.stop();
                self.voice_joined = None;
                self.chat.call = None;
            } else {
                // Snakker-markørene og mikrofonmåleren oppdateres jevnlig.
                ctx.request_repaint_after(Duration::from_millis(120));
            }
        }
    }

    /// Stripe øverst så lenge skjermen din deles: hvem ser på, og stopp.
    pub(super) fn sharing_banner(&mut self, ui: &mut egui::Ui) {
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

    /// Skjermen vi ser på, tegnet i `rect` med riktig sideforhold. Rulling og
    /// klyping forstørrer, dra flytter, dobbeltklikk bytter fullskjerm.
    pub(super) fn screen_view(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let c = p();
        let now = ui.input(|i| i.time);
        let Some(w) = &mut self.watching else { return };
        // Teksturen oppdateres bare når det har kommet noe nytt.
        let (size, rate, image) = self
            .viewer
            .with(&w.name, |cv| {
                let fresh = cv.version != w.version && cv.w > 0;
                w.version = cv.version;
                let img =
                    fresh.then(|| egui::ColorImage::from_rgba_unmultiplied([cv.w, cv.h], &cv.rgba));
                ((cv.w, cv.h), cv.rate(std::time::Instant::now()), img)
            })
            .unwrap_or(((0, 0), 0.0, None));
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
        let top = if w.full { 4.0 } else { 14.0 };
        let area = Rect::from_min_max(
            rect.min + vec2(8.0, top),
            pos2(rect.right() - 8.0, rect.bottom() - bar),
        );
        let mut toggle_full = false;
        if let Some(t) = &w.texture {
            let [tw, th] = t.resolution();
            let k = (area.width() / tw as f32).min(area.height() / th as f32);
            let fit = vec2(tw as f32, th as f32) * k;
            let resp = ui.interact(area, Id::unique("delt-skjerm"), Sense::click_and_drag());
            toggle_full = resp.double_clicked();
            if let Some(at) = resp.hover_pos() {
                let (pinch, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta().y));
                let factor = pinch * (scroll / 200.0).exp();
                (w.zoom, w.center) = zoom_at(
                    w.zoom,
                    w.center,
                    factor,
                    at - area.center(),
                    fit,
                    area.size(),
                );
            }
            if w.zoom > 1.0 {
                w.center -= resp.drag_delta() / (fit * w.zoom);
                resp.on_hover_cursor(egui::CursorIcon::Grab);
            }
            let shown = fit * w.zoom;
            w.center = clamp_center(w.center, shown, area.size());
            let full = Rect::from_min_size(area.center() - w.center * shown, shown);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter()
                .with_clip_rect(area)
                .image(t.id(), full, uv, Color32::WHITE);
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
        let (big, full, zoom) = (w.big, w.full, w.zoom);
        let (mut close, mut toggle, mut reset) = (false, false, false);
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
        toggle_full |= tbtn(&mut row, "fullskjerm", full).clicked();
        if !full {
            toggle |= tbtn(&mut row, if big { "mindre" } else { "større" }, big).clicked();
        }
        if zoom > 1.0 {
            reset = tbtn(&mut row, &format!("{:.0} % ×", zoom * 100.0), false)
                .on_hover_text("vis hele bildet")
                .clicked();
        }
        if size.0 > 0 {
            let info = format!("{}×{} · {rate:.0} b/s", size.0, size.1);
            row.label(RichText::new(info).small().color(c.faint))
                .on_hover_text("bilder i sekundet; rull for å forstørre, dra for å flytte");
            // Tallet skal synke til null også når ingenting kommer.
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if !full {
            theme::frame_title(
                ui.painter(),
                rect,
                &format!("skjerm // {name}"),
                if big { "esc gjør mindre" } else { "" },
                true,
            );
        }
        if (big || full) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if full {
                toggle_full = true;
            } else {
                toggle = true;
            }
        }
        if let Some(w) = &mut self.watching {
            if toggle {
                w.big = !big;
            }
            if toggle_full {
                w.full = !full;
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
                ui.ctx().request_repaint();
            }
            if reset {
                w.zoom = 1.0;
                w.center = vec2(0.5, 0.5);
            }
        }
        if close {
            self.close_screen(true);
        }
    }

    /// Skjermdeling i rommet: hvem som deler, og knappen for å dele selv.
    pub(super) fn screen_box(&mut self, ui: &mut egui::Ui) {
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

    /// Velg skjerm eller vindu. Sier tydelig hvem som får se.
    pub(super) fn share_modal(&mut self, ctx: &egui::Context) {
        let Some((picker, thumbs)) = &mut self.share_picker else {
            return;
        };
        for (target, img) in picker.new_thumbs() {
            let size = [img.width() as usize, img.height() as usize];
            let img = egui::ColorImage::from_rgb(size, img.as_raw());
            let name = format!("forhåndsbilde-{}", target.id());
            let texture = ctx.load_texture(name, img, egui::TextureOptions::LINEAR);
            thumbs.insert(target, texture);
        }
        // Forhåndsbildene kommer fra en annen tråd etter hvert.
        if thumbs.len() < picker.choices.len() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        let c = p();
        let now = ctx.input(|i| i.time);
        let screen = ctx.content_rect();
        let width = (screen.width() - 80.0).clamp(280.0, 624.0);
        let (mut pick, mut cancel) = (None, false);
        let mut quality = self.quality;
        let shut = window(
            ctx,
            "share",
            "del skjermen",
            "klikk for å dele",
            width,
            |ui| {
                ui.label(
                    RichText::new(format!(
                        "Alle i #{} kan se det du deler, også varsler og passord som vises. \
                         Du ser hele tiden hvor mange som ser på.",
                        self.chat.room
                    ))
                    .color(c.text),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    for (q, name, _) in screen::Quality::ALL {
                        if tbtn(ui, name, quality == q).clicked() {
                            quality = q;
                        }
                    }
                });
                let hint = screen::Quality::ALL.iter().find(|q| q.0 == quality);
                ui.label(
                    RichText::new(hint.map_or("", |q| q.2))
                        .small()
                        .color(c.faint),
                );
                ui.add_space(10.0);
                egui::ScrollArea::vertical()
                    .max_height((screen.height() - 260.0).max(140.0))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for d in &picker.choices {
                                if share_choice(ui, d, thumbs.get(&d.target)).clicked() {
                                    pick = Some(d.target);
                                }
                            }
                        });
                    });
                ui.add_space(12.0);
                cancel = tbtn(ui, "avbryt", false).clicked();
            },
        );
        self.quality = quality;
        if let Some(target) = pick {
            self.start_share(target, now);
        } else if cancel || shut {
            self.share_picker = None;
        }
    }

    /// Talen i rommet: hvem som er med, hvem som snakker, og knappene.
    pub(super) fn voice_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let active = self.voice.is_active();
        // I en samtale viser boksen rommet du snakker i, ellers det du ser på.
        let call = self.chat.call.as_ref().filter(|_| active);
        let (room, members) = match call {
            Some(call) => (call.room.clone(), call.members.clone()),
            None => (self.chat.room.clone(), self.chat.voice_members.clone()),
        };
        let elsewhere = room != self.chat.room;
        // Vis «gå til» også fra en privat samtale eller vennelista.
        let away = active && (elsewhere || self.chat.view != View::Room);
        // De som snakker i rommet du ser på, når du selv er i et annet.
        let here: Vec<String> = if elsewhere {
            let names = self.chat.voice_members.iter();
            names.map(|m| m.name.clone()).collect()
        } else {
            Vec::new()
        };
        let me = self.chat.my_name().to_string();
        let title = format!("tale · #{room}");
        let right = if members.is_empty() {
            String::new()
        } else {
            members.len().to_string()
        };
        let (mut join, mut leave, mut mute, mut deaf) = (false, false, false, false);
        let (mut board, mut go) = (false, false);
        boxed(ui, &title, &right, active, |ui| {
            if members.is_empty() {
                ui.label(RichText::new("ingen snakker her").color(c.faint));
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
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new("mik ").small().color(c.faint));
                    let muted = self.voice.is_muted();
                    let lvl = if muted { 0.0 } else { self.voice.mic_level() };
                    mic_meter(ui, lvl, 10, None);
                });
                if self.voice.push_to_talk() && !self.voice.is_muted() {
                    let key = self.voice.ptt_key().label();
                    let (text, color) = if self.voice.key_down() {
                        ("mikrofonen er åpen".to_string(), c.ok)
                    } else {
                        (format!("hold {key} for å snakke"), c.faint)
                    };
                    ui.label(RichText::new(text).small().color(color));
                }
                ui.horizontal_wrapped(|ui| {
                    let muted = self.voice.is_muted();
                    mute = tbtn(ui, if muted { "slå på mik" } else { "demp mik" }, muted)
                        .on_hover_text("Ctrl+M")
                        .clicked();
                    let deafened = self.voice.is_deafened();
                    deaf = tbtn(ui, if deafened { "lyd på" } else { "lyd av" }, deafened).clicked();
                    board = tbtn(ui, "lydtavle", false)
                        .on_hover_text("alle i talen hører lydene")
                        .clicked();
                    if away {
                        go = tbtn(ui, "gå til", false)
                            .on_hover_text(format!("tilbake til #{room}"))
                            .clicked();
                    }
                    leave = tbtn(ui, "forlat", false).clicked();
                });
                if !here.is_empty() {
                    ui.add_space(6.0);
                    let text = format!("her snakker {}", here.join(", "));
                    ui.label(RichText::new(text).small().color(c.faint));
                    join = tbtn(ui, "bytt hit", false)
                        .on_hover_text("flytt talen til rommet du ser på")
                        .clicked();
                }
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
        if go {
            if elsewhere {
                self.net.send(format!("/join {room}"));
            }
            self.chat.view = View::Room;
            self.focus_input = true;
        }
        if mute {
            self.toggle_mute();
        }
        if deaf {
            self.voice.set_deafened(!self.voice.is_deafened());
        }
    }
}

/// Mikrofonmåler i blokker, logaritmisk som et VU-meter (−60 til 0 dB).
/// `mark` er nivået der stemmesperren åpner.
pub(super) fn mic_meter(ui: &mut egui::Ui, level: f32, blocks: usize, mark: Option<f32>) {
    let c = p();
    let place = |l: f32| {
        let db = (20.0 * l.max(1e-5).log10()).clamp(-60.0, 0.0);
        (db + 60.0) / 60.0 * blocks as f32
    };
    let filled = place(level).round() as usize;
    let mark = mark.map(|m| (place(m) as usize).min(blocks - 1));
    for i in 0..blocks {
        let color = if mark == Some(i) {
            c.text
        } else if i >= filled {
            c.line
        } else if i * 5 >= blocks * 4 {
            c.err
        } else if i * 5 >= blocks * 3 {
            c.accent
        } else {
            c.ok
        };
        ui.label(RichText::new("▮").color(color));
    }
}

/// Et valg i delevinduet: forhåndsbilde med navnet under.
fn share_choice(
    ui: &mut egui::Ui,
    choice: &Choice,
    thumb: Option<&TextureHandle>,
) -> egui::Response {
    let c = p();
    let picture = vec2(screen::THUMB.0 as f32, screen::THUMB.1 as f32);
    let (rect, resp) = ui.allocate_exact_size(picture + vec2(8.0, 28.0), Sense::click());
    let lit = resp.hovered() || resp.has_focus();
    let fill = if lit { c.select } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, 2, fill);
    let area = Rect::from_min_size(rect.min + vec2(4.0, 4.0), picture);
    ui.painter().rect_filled(area, 2, c.bg);
    if let Some(t) = thumb {
        let [w, h] = t.resolution();
        let fit = Rect::from_center_size(area.center(), vec2(w as f32, h as f32));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(t.id(), fit, uv, Color32::WHITE);
    }
    let kind = match choice.target {
        screen::Target::Screen(_) => "▣",
        screen::Target::Window(_) => "□",
    };
    let text = if lit { c.accent } else { c.text };
    let mut job = egui::text::LayoutJob::simple_singleline(
        format!("{kind} {}", choice.label),
        mono(12.0),
        text,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(picture.x);
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .galley(pos2(area.left(), area.bottom() + 4.0), galley, text);
    focus_ring(ui, &resp);
    if resp.clicked() {
        sound::play(Sound::Click);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&choice.label)
}

/// Holder midtpunktet slik at et forstørret bilde alltid fyller flaten, og et
/// bilde som er mindre enn den står midt på.
fn clamp_center(center: egui::Vec2, shown: egui::Vec2, area: egui::Vec2) -> egui::Vec2 {
    let axis = |at: f32, shown: f32, area: f32| {
        let half = area / shown.max(1.0) / 2.0;
        if half >= 0.5 {
            0.5
        } else {
            at.clamp(half, 1.0 - half)
        }
    };
    vec2(
        axis(center.x, shown.x, area.x),
        axis(center.y, shown.y, area.y),
    )
}

/// Forstørrer med `factor` slik at punktet under pekeren (`at`, målt fra midten
/// av flaten) blir liggende.
fn zoom_at(
    zoom: f32,
    center: egui::Vec2,
    factor: f32,
    at: egui::Vec2,
    fit: egui::Vec2,
    area: egui::Vec2,
) -> (f32, egui::Vec2) {
    let new = (zoom * factor).clamp(1.0, 8.0);
    let point = center + at / (fit * zoom);
    (new, clamp_center(point - at / (fit * new), fit * new, area))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let (fit, area) = (vec2(800.0, 500.0), vec2(800.0, 500.0));
        let middle = vec2(0.5, 0.5);
        let at = vec2(200.0, -100.0);
        let (zoom, center) = zoom_at(1.0, middle, 2.0, at, fit, area);
        assert_eq!(zoom, 2.0);
        let before = middle + at / fit;
        let after = center + at / (fit * zoom);
        assert!((before - after).length() < 1e-5);
        // Helt ute igjen står bildet midt på, og det går ikke mindre enn det.
        assert_eq!(zoom_at(zoom, center, 0.01, at, fit, area), (1.0, middle));
        // Kanten av bildet kan ikke dras inn på flaten.
        assert_eq!(
            clamp_center(vec2(0.0, 1.0), fit * 2.0, area),
            vec2(0.25, 0.75)
        );
    }
}
