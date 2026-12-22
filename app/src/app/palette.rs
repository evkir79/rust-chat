//! Kommandopaletten (Ctrl/Cmd+K).

use super::*;

impl ChatApp {
    pub(super) fn palette_items(&self, query: &str) -> Vec<Item> {
        let q = query.trim().to_lowercase();
        let mut items = Vec::new();
        for r in &self.chat.ordered_rooms() {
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
            hint: keys("F"),
            action: Action::Friends,
        });
        items.push(Item {
            kind: '>',
            label: "rediger profil".into(),
            hint: keys("P"),
            action: Action::Profile,
        });
        items.push(Item {
            kind: '>',
            label: "innstillinger".into(),
            hint: keys(","),
            action: Action::Settings,
        });
        items.push(Item {
            kind: '>',
            label: "hjelp".into(),
            hint: "/hjelp".into(),
            action: Action::Help,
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

    pub(super) fn run_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Room(r) => {
                self.join_room(&r);
                self.chat.view = View::Room;
                self.focus_input = true;
            }
            Action::Dm(n) => self.open_dm(&n),
            Action::Friends => self.chat.view = View::Friends,
            Action::Profile => self.open_editor(),
            Action::Phosphor(name) => self.set_phosphor(ctx, name),
            Action::Settings => self.settings = true,
            Action::Help => self.help = Some(String::new()),
            Action::Mute => self.toggle_mute(),
            Action::Crt => self.toggle_crt(),
            Action::Share if self.share.is_some() => self.stop_share(true),
            Action::Share => self.ask_share(),
            Action::Logout => self.logout(),
        }
    }

    pub(super) fn palette_modal(&mut self, ctx: &egui::Context) {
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
        // Lavt vindu (eller stor tekst): færre linjer, og høyere opp.
        let height = ctx.content_rect().height();
        let shown = (((height - 190.0) / 25.0) as usize).clamp(5, 12);
        let top = (height - 190.0 - shown as f32 * 25.0).clamp(30.0, 110.0);
        let first = (pal.selected + 1).saturating_sub(shown);
        let area = egui::Area::new(Id::unique("palette-area"))
            .anchor(egui::Align2::CENTER_TOP, vec2(0.0, top));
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
                let r = search_line(ui, &mut pal.query, "#rom  @person  >handling");
                r.request_focus();
                if r.changed() {
                    pal.selected = 0;
                }
                ui.add_space(8.0);
                for (i, item) in items.iter().enumerate().skip(first).take(shown) {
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
}
