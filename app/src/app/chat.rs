//! Chatten i midten: meldinger, inndatafelt og spill.

use super::*;

impl ChatApp {
    pub(super) fn chat_view(&mut self, ui: &mut egui::Ui, view: &View) {
        let c = p();
        self.follow_place(ui.ctx(), view);
        let full = ui.max_rect();
        let (title, right) = match view {
            View::Dm(peer) => (
                format!("@{}", self.display_name(peer)),
                "privat".to_string(),
            ),
            _ => (
                match self.chat.rooms.iter().find(|r| r.name == self.chat.room) {
                    Some(r) if !r.topic.is_empty() => {
                        // Så mye av emnet som får plass mellom navnet og antallet.
                        let room = (full.width() / 7.3) as usize;
                        let room = room.saturating_sub(self.chat.room.chars().count() + 18);
                        let mut topic: String = r.topic.chars().take(room).collect();
                        if topic.len() < r.topic.len() {
                            topic.push('…');
                        }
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
        let bar_h = if self.drafting() { 24.0 } else { 0.0 } + self.tray_height();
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
        let new_from = self.chat.new_from.get(&self.chat.place(view)).copied();
        let scroll = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .stick_to_bottom(true)
            .id_salt(("msgs", view_key(view)))
            .show(&mut log, |ui| {
                let msgs: &[crate::state::Msg] = match view {
                    View::Dm(peer) => self.chat.dms.get(peer).map_or(&[][..], |v| v.as_slice()),
                    _ => &self.chat.messages,
                };
                let place = self.chat.place(view);
                if msgs.is_empty() && !self.outbox.mine(&self.server).any(|o| o.place == place) {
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
                let log = &mut self.social.log;
                let mut clicks = messages::list(ui, msgs, &self.chat, log, new_from);
                if older {
                    clicks.push(messages::Click::Older);
                }
                self.outbox_rows(ui, view);
                if std::mem::take(&mut self.social.to_bottom) {
                    let none = egui::style::ScrollAnimation::none();
                    ui.scroll_to_cursor_animation(Some(Align::BOTTOM), none);
                }
                clicks
            });
        let at_bottom = scroll.state.clamped_offset().y + scroll.inner_rect.height() + 8.0
            >= scroll.content_size.y;
        if at_bottom {
            self.social.seen_until = self.now;
        } else {
            self.newest_button(ui, log_rect, view);
        }
        self.handle_clicks(ui.ctx(), scroll.inner, view);
        self.transfer_box(ui, log_rect);
        self.drop_hint(ui, log_rect);
        theme::frame_title(ui.painter(), log_rect, &title, &right, true);
        // Navnet øverst åpner romvinduet.
        if *view == View::Room {
            let text = format!(" {title} ");
            let galley = ui.painter().layout_no_wrap(text, mono(12.0), c.accent);
            let at = pos2(
                log_rect.left() + 12.0,
                log_rect.top() - galley.size().y / 2.0,
            );
            let name = Rect::from_min_size(at, galley.size());
            let resp = ui
                .interact(name, Id::unique("romnavn"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("om rommet");
            focus_ring(ui, &resp);
            if resp.clicked() {
                let room = self.chat.room.clone();
                self.open_room_window(&room);
            }
        }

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
        // egui har alt tatt fokuset fra feltet når vi ser Esc, så for den spør vi
        // om forrige bilde.
        let had_focus = has_focus || ui.memory(|m| m.had_focus_last_frame(input_id));
        let suggestions = if self.suggest_closed.as_deref() == Some(self.input.as_str()) {
            Vec::new()
        } else {
            self.suggestions()
        };
        self.suggest_sel = self.suggest_sel.min(suggestions.len().saturating_sub(1));
        let mut apply: Option<(String, bool)> = None;
        if had_focus
            && !suggestions.is_empty()
            && !self.modal_open()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.suggest_closed = Some(self.input.clone());
            self.focus_input = true;
        }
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
                }
            } else if !self.history.is_empty() && !self.input.contains('\n') {
                // Ctrl/Cmd+pil opp/ned blar i det du har sendt før. Mens man blar,
                // holder pilene alene.
                let browsing = self.history_pos.is_some();
                let command = |ui: &mut egui::Ui, k: Key| {
                    ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, k))
                };
                if command(ui, Key::ArrowUp) || (browsing && key(ui, Key::ArrowUp)) {
                    if !browsing {
                        self.unsent.clone_from(&self.input);
                    }
                    let pos = self
                        .history_pos
                        .map_or(self.history.len() - 1, |p| p.saturating_sub(1));
                    self.history_pos = Some(pos);
                    apply = Some((self.history[pos].clone(), false));
                } else if browsing && (command(ui, Key::ArrowDown) || key(ui, Key::ArrowDown)) {
                    let pos = self.history_pos.unwrap_or(0) + 1;
                    if pos >= self.history.len() {
                        self.history_pos = None;
                        apply = Some((std::mem::take(&mut self.unsent), false));
                    } else {
                        self.history_pos = Some(pos);
                        apply = Some((self.history[pos].clone(), false));
                    }
                }
            }
        }
        // Under opptak avslutter Enter, og Esc kaster.
        if self.recording() && !self.modal_open() {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                self.stop_recording(true);
            } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.stop_recording(false);
            }
        }
        // Pil opp i tomt felt redigerer det siste man skrev her.
        if has_focus
            && !self.modal_open()
            && suggestions.is_empty()
            && apply.is_none()
            && self.input.is_empty()
            && !self.drafting()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp))
        {
            self.edit_last(ui.ctx(), view);
        }
        // Esc avbryter svaret eller redigeringen, ellers angres det siste vedlegget.
        if had_focus
            && !self.modal_open()
            && suggestions.is_empty()
            && (self.drafting() || !self.social.attach.staged.is_empty())
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            if self.drafting() {
                self.clear_draft_target();
            } else {
                self.social.attach.staged.pop();
            }
            self.focus_input = true;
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
                self.cursor_to_end(ui.ctx());
            }
        }
        if !suggestions.is_empty() && has_focus && !self.modal_open() {
            self.suggestion_box(ui, input_rect, &suggestions);
        }

        let mut inp = ui.new_child(UiBuilder::new().max_rect(input_rect.shrink2(vec2(14.0, 14.0))));
        self.draft_bar(&mut inp);
        self.tray(&mut inp);
        let resp = inp
            .horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("›").font(mono(16.0)).color(c.accent));
                let tip = "del en fil (eller dra den inn)";
                if icon_btn(ui, "+", tip).clicked() {
                    self.attach_dialog();
                }
                if icon_btn(ui, "●", "ta opp en talemelding").clicked() {
                    self.start_recording();
                }
                if icon_btn(ui, "☺", "emojier og klistremerker").clicked() {
                    self.open_emojis();
                }
                // I smale vinduer ville den lange ledeteksten brytes i to linjer.
                let mut ghost = format!("melding til {place}, eller / for kommandoer");
                if ghost.chars().count() as f32 * 8.8 > ui.available_width() {
                    ghost = format!("melding til {place}");
                }
                ui.add(
                    egui::TextEdit::multiline(&mut self.input)
                        .desired_rows(lines)
                        .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter))
                        .hint_text(RichText::new(ghost).color(c.faint))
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

    /// Knappen nederst i loggen når man har rullet opp.
    fn newest_button(&mut self, ui: &mut egui::Ui, log: Rect, view: &View) {
        let msgs = match view {
            View::Dm(peer) => self.chat.dms.get(peer).map_or(&[][..], Vec::as_slice),
            _ => &self.chat.messages,
        };
        let new = msgs
            .iter()
            .filter(|m| m.kind != Kind::System && m.arrived > self.social.seen_until)
            .count();
        let label = match new {
            0 => "↓ hopp til nyeste".to_string(),
            1 => "↓ 1 ny melding".to_string(),
            n => format!("↓ {n} nye meldinger"),
        };
        let area = Rect::from_min_max(
            pos2(log.left(), log.bottom() - 36.0),
            pos2(log.right() - 24.0, log.bottom() - 10.0),
        );
        let mut child = ui.new_child(UiBuilder::new().max_rect(area));
        child.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if tbtn(ui, &label, true).clicked() {
                self.social.to_bottom = true;
                ui.ctx().request_repaint();
            }
        });
    }

    /// Tre på rad: et klikkbart brett i høyre panel mens et spill pågår.
    pub(super) fn game_box(&mut self, ui: &mut egui::Ui) {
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
}

pub(super) fn view_key(v: &View) -> String {
    match v {
        View::Room => "rom".into(),
        View::Dm(p) => format!("dm-{p}"),
        View::Friends => "venner".into(),
    }
}

/// Den lille animasjonen bak «Kari skriver». Den som skriver velger stilen.
pub(super) fn typing_mark(style: &str, now: f64) -> String {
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

pub(super) fn empty_state(ui: &mut egui::Ui, view: &View) {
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
