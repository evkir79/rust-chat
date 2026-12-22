//! Skjermbilder til testing (`RUST_CHAT_SHOT`).

use super::*;

impl ChatApp {
    /// Utviklerhjelp for skjermbilder uten å klikke. `RUST_CHAT_SHOT_VIEW` kan være
    /// `friends`, `card:navn`, `dm:navn`, `editor`, `palette`, `fosfor:navn`, `tale`,
    /// `input:tekst` (skriv i feltet), `send:tekst` (send det), `pilopp`,
    /// `rull:punkter`, `login:navn:passord` eller `login:navn:feil:riktig`,
    /// `lagbruker:navn:passord`, `vindu:900x560`, `zoom:150`, `velkomst`, `tab`
    /// (ett trykk på Tab), `altned` (Alt+pil ned), `lim` (lim inn et bilde),
    /// `opptak`, `ferdig` (talemelding), `visbilde`, `rom` (romvinduet), `kode`,
    /// `festrom:navn`, `ikkesendt`, `nytt` (strek for nye meldinger) og `slett`.
    pub(super) fn screenshot(&mut self, ctx: &egui::Context) {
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
        if let Some(rest) = view.strip_prefix("lagbruker:") {
            then("shot");
            let (name, pw) = rest.split_once(':').unwrap_or((rest, ""));
            self.auth = Auth::Register;
            self.name = name.to_string();
            self.password = pw.to_string();
            self.submit_login();
            return;
        }
        then("shot");
        self.shot_step(ctx, &view);
    }

    pub(super) fn shot_step(&mut self, ctx: &egui::Context, view: &str) {
        if let Some(size) = view.strip_prefix("vindu:") {
            let (w, h) = size.split_once('x').unwrap_or((size, "560"));
            let size = vec2(w.parse().unwrap_or(900.0), h.parse().unwrap_or(560.0));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size / ctx.zoom_factor()));
        } else if let Some(size) = view.strip_prefix("zoom:") {
            self.set_text_size(comfort::size_from(Some(size)));
        } else if view == "velkomst" {
            self.comfort.welcome = true;
        } else if view == "tab" || view == "altned" {
            let (key, modifiers) = if view == "tab" {
                (Key::Tab, Modifiers::NONE)
            } else {
                (Key::ArrowDown, Modifiers::ALT)
            };
            for pressed in [true, false] {
                self.fake_input.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                });
            }
        } else if view == "friends" {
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
        } else if let Some(n) = view.strip_prefix("rull:") {
            // `rull:400` ruller 400 punkter opp i loggen, negativt tall ned.
            self.fake_input
                .push(egui::Event::PointerMoved(pos2(600.0, 300.0)));
            self.fake_input.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, n.parse().unwrap_or(0.0)),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            });
        } else if view == "pilopp" {
            self.fake_input.push(egui::Event::Key {
                key: Key::ArrowUp,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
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
        } else if view == "lim" {
            // Som Ctrl/Cmd+V med et bilde på utklippstavla.
            let mut img = egui::ColorImage::filled([640, 400], Color32::from_rgb(40, 60, 90));
            for y in 100..300 {
                for x in 160..480 {
                    img[(x, y)] = Color32::from_rgb(247, 119, 72);
                }
            }
            let img = std::sync::Arc::new(img);
            self.fake_input.push(egui::Event::PasteImage(img));
        } else if view == "opptak" {
            self.start_recording();
        } else if view == "ferdig" {
            self.stop_recording(true);
        } else if view == "visbilde" {
            // Åpner det nyeste bildet stort.
            let at = self.chat.view.clone();
            let last = self.chat.messages.iter().rev().find_map(|m| {
                let f = m.extra.file.as_ref()?;
                crate::media::is_image(&f.name).then(|| f.clone())
            });
            if let Some(f) = last {
                self.handle_clicks(ctx, vec![messages::Click::View(f)], &at);
            }
        } else if view == "innstillinger" {
            self.settings = true;
        } else if view == "ikkesendt" {
            // Én melding på vei og én som ikke kom fram.
            for (text, state) in [
                (
                    "denne kom ikke fram",
                    outbox::State::Failed("Fikk ikke svar fra serveren.".into()),
                ),
                (
                    "og denne er på vei",
                    outbox::State::Sent(std::time::Instant::now()),
                ),
            ] {
                let shown = outbox::Shown {
                    text: text.into(),
                    ..Default::default()
                };
                let place = self.chat.place(&self.chat.view);
                self.outbox
                    .stage(&self.server, place, shown, &self.chat.rooms, state);
            }
        } else if view == "nytt" {
            // «Nye meldinger»-streken før de tre siste.
            let n = self.chat.messages.len();
            if let Some(m) = self.chat.messages.get(n.saturating_sub(3)) {
                let place = self.chat.place(&self.chat.view);
                self.chat
                    .new_from
                    .insert(place, m.extra.id.saturating_sub(1));
                self.chat.jump_new = true;
            }
        } else if view == "slett" {
            let id = self.chat.messages.iter().rev().find_map(|m| {
                m.from
                    .as_ref()
                    .is_some_and(|f| f.name.eq_ignore_ascii_case(self.chat.my_name()))
                    .then_some(m.extra.id)
            });
            if let Some(id) = id {
                let at = self.chat.view.clone();
                self.handle_clicks(ctx, vec![messages::Click::Delete(id)], &at);
            }
        } else if view == "rom" {
            let room = self.chat.room.clone();
            self.open_room_window(&room);
        } else if view == "kode" {
            self.open_code_window();
        } else if let Some(room) = view.strip_prefix("festrom:") {
            self.toggle_room_pin(room);
        } else if view == "tale" {
            self.settings = true;
            self.settings_voice = true;
            self.voice.list_devices();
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
            if let Some(d) = screen::targets().first() {
                self.start_share(d.target, ctx.input(|i| i.time));
            }
        } else if view == "velgdeling" {
            self.ask_share();
        } else if view == "stor" {
            if let Some(w) = &mut self.watching {
                w.big = true;
            }
        } else if view == "forstørr" {
            if let Some(w) = &mut self.watching {
                w.zoom = 2.0;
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
