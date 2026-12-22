//! Det man skriver i feltet: sending, kommandoer og forslag.

use super::outbox::{Shown, Wire};
use super::*;

impl ChatApp {
    pub(super) fn send_input(&mut self, ctx: &egui::Context) {
        let text = self.input.trim().to_string();
        self.focus_input = true;
        self.history_pos = None;
        let attached = !self.social.attach.staged.is_empty()
            && !text.starts_with('/')
            && !self.social.editing();
        if !text.starts_with('/') && (!text.is_empty() || attached) && !self.connected {
            // Behold teksten i feltet, så den kan sendes når vi er inne igjen.
            sound::play(Sound::Error);
            self.chat
                .system("Ikke koblet til. Meldingen står i feltet til forbindelsen er tilbake.");
            return;
        }
        if let Some(why) = self.held_back(&text, attached) {
            // Teksten blir stående i feltet.
            sound::play(Sound::Error);
            self.chat.system(why);
            return;
        }
        if attached {
            self.send_staged();
            return;
        }
        self.input.clear();
        if text.is_empty() {
            return;
        }
        // Det man sender, skal man se.
        self.social.to_bottom = true;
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
        if let Some(line) = self.edit_line(&text) {
            self.net.send(line);
            return;
        }
        let place = self.chat.place(&self.chat.view);
        let mut shown = Shown {
            text: text.clone(),
            ..Default::default()
        };
        let line = if let Some((id, name, quoted)) = self.social.take_reply() {
            shown.reply = Some((name, quoted));
            format!("/svar {id} {text}")
        } else {
            match &self.chat.view {
                View::Dm(peer) => format!("/msg {} {text}", self.display_name(peer)),
                _ => text,
            }
        };
        self.post(place, Wire::Line(line), shown);
    }

    /// Hvorfor det i feltet ikke kan sendes akkurat nå, uten at det blir borte
    /// eller havner et annet sted enn man tror.
    fn held_back(&self, text: &str, attached: bool) -> Option<&'static str> {
        let command = text.split_whitespace().next().unwrap_or_default();
        let command = command.to_lowercase();
        // Disse har noe man har skrevet i seg.
        let written = matches!(
            command.as_str(),
            "/msg" | "/m" | "/pm" | "/emsg" | "/me" | "/avstemning" | "/svar" | "/rediger"
        );
        if written && !self.connected {
            return Some("Ikke koblet til. Teksten står i feltet til forbindelsen er tilbake.");
        }
        // Disse går til rommet, ikke til den man har samtalen med.
        if matches!(command.as_str(), "/me" | "/avstemning") && self.chat.view != View::Room {
            return Some("Det går til rommet. Åpne et rom og send derfra.");
        }
        let to_room = if text.starts_with('/') {
            matches!(command.as_str(), "/me" | "/avstemning")
        } else {
            (attached || !text.is_empty()) && self.chat.view == View::Room
        };
        (to_room && !self.room_ready())
            .then_some("Venter på rommet. Teksten står i feltet; trykk Enter en gang til.")
    }

    /// Kommandoer appen tar seg av selv. Resten går til serveren.
    pub(super) fn run_command(&mut self, ctx: &egui::Context, text: &str) {
        let (cmd, arg) = text.split_once(' ').unwrap_or((text, ""));
        let arg = arg.trim();
        match cmd.to_lowercase().as_str() {
            // Samme vei som knappen, så det usendte ikke glemmes.
            "/loggut" | "/logout" if self.chat.logged_in.is_some() => self.logout(),
            "/avslutt" | "/quit" | "/exit" => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            "/oppdatering" => match arg {
                "av" | "på" => {
                    config::set_setting("oppdatering", arg);
                    self.chat
                        .system(format!("Automatisk sjekk av ny versjon: {arg}."));
                }
                _ => {
                    self.chat.system("Ser etter ny versjon …");
                    self.check_updates();
                }
            },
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
            "/hjelp" | "/help" => self.help = Some(arg.to_string()),
            "/innstillinger" | "/settings" => self.settings = true,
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
                    self.set_icon(ctx, arg);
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
                // Utboksen henter nøkkelen først hvis den mangler.
                let shown = Shown {
                    text: msg.trim().to_string(),
                    ..Default::default()
                };
                let wire = Wire::Sealed {
                    to: to.to_string(),
                    text: shown.text.clone(),
                    asked: false,
                };
                self.post(format!("@{}", lower(to)), wire, shown);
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
                if arg.is_empty() {
                    self.net.send(text.to_string());
                } else {
                    self.join_room(arg);
                }
            }
            "/msg" | "/m" | "/pm" if !arg.contains(' ') => {
                // `/msg navn` uten tekst: åpne samtalen i stedet.
                if arg.is_empty() {
                    self.chat.system("Skriv /msg <navn> <tekst>.");
                } else {
                    let name = arg.trim_start_matches('@').to_string();
                    self.open_dm(&name);
                }
            }
            "/msg" | "/m" | "/pm" => {
                let (to, msg) = arg.split_once(' ').unwrap_or((arg, ""));
                let to = to.trim_start_matches('@');
                let shown = Shown {
                    text: msg.trim().to_string(),
                    ..Default::default()
                };
                let line = format!("/msg {to} {}", shown.text);
                self.post(format!("@{}", lower(to)), Wire::Line(line), shown);
            }
            "/me" | "/avstemning" | "/poll" | "/svar" | "/reply" if !arg.is_empty() => {
                let place = if matches!(cmd, "/svar" | "/reply") {
                    self.chat.place(&self.chat.view)
                } else {
                    format!("#{}", self.chat.room)
                };
                let shown = Shown {
                    text: text.to_string(),
                    ..Default::default()
                };
                self.post(place, Wire::Line(text.to_string()), shown);
            }
            _ => self.net.send(text.to_string()),
        }
    }

    /// Leser et bilde fra disk, skalerer det ned og sender det som `/img`.
    pub(super) fn send_image(&mut self, path: &str) {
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

    /// Forslag til det som står i feltet: kommandoer, navn, rom og verdier.
    pub(super) fn suggestions(&self) -> Vec<Suggestion> {
        let input = self.input.as_str();
        let mut out = Vec::new();
        // `/ko` → kommandoer som passer.
        if input.starts_with('/') && !input.contains(' ') {
            let typed = input.to_lowercase();
            for c in commands::matching(input)
                .into_iter()
                .filter(|c| self.offers(c) && !APP_COMMANDS.iter().any(|a| a.0 == c.name))
            {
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
                "/oppdatering" => (["av", "på"].map(String::from).to_vec(), true, false),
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
    pub(super) fn known_names(&self) -> Vec<String> {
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
    pub(super) fn suggestion_box(
        &mut self,
        ui: &mut egui::Ui,
        input_rect: Rect,
        items: &[Suggestion],
    ) {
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
}
