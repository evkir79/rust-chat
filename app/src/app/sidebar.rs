//! Kolonnene på sidene: rom, samtaler, deg selv og hvem som er her.

use super::*;

impl ChatApp {
    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let width = comfort::sidebar_width(ui.ctx().content_rect().width());
        egui::Panel::left("sidebar")
            .exact_size(width)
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
                        self.voice_box(ui);
                        ui.add_space(8.0);
                        self.screen_box(ui);
                        ui.add_space(8.0);
                        self.dms_box(ui);
                    });
            });
    }

    pub(super) fn rooms_box(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let rooms = self.chat.ordered_rooms();
        let mut join = None;
        let mut plus = false;
        let mut act: Option<String> = None;
        let mut mute: Option<String> = None;
        let mut pin: Option<String> = None;
        let mut about: Option<String> = None;
        let mut code = false;
        boxed(
            ui,
            "kanaler",
            &format!("{} +", keys("K")),
            self.chat.view == View::Room,
            |ui| {
                for r in &rooms {
                    let selected = self.chat.view == View::Room && r.name == self.chat.room;
                    let muted = self.chat.muted.contains(&r.name);
                    let news = self.chat.news.get(&r.name).filter(|_| !selected);
                    let mentions = news.map_or(0, |n| n.mentions);
                    let unread = news.is_some() && !muted;
                    let resp = row(ui, selected, |ui| {
                        let lead = match (selected, unread) {
                            (true, _) => "▶",
                            (false, true) => "●",
                            _ => " ",
                        };
                        ui.label(RichText::new(lead).color(c.accent));
                        let mark = if r.private { "◆" } else { "#" };
                        let color = if selected {
                            c.accent
                        } else if unread {
                            c.text
                        } else if muted {
                            c.faint
                        } else {
                            c.dim
                        };
                        ui.label(RichText::new(format!("{mark}{}", r.name)).color(color));
                        if self.chat.pinned_rooms.contains(&r.name) {
                            ui.label(RichText::new("▲").small().color(c.faint));
                        }
                        if muted {
                            ui.label(RichText::new("dempet").small().color(c.faint));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if mentions > 0 {
                                badge(ui, mentions as usize, c.hot);
                            } else if r.users > 0 {
                                ui.label(RichText::new(r.users.to_string()).color(c.faint));
                            }
                        });
                    });
                    if resp.clicked() {
                        join = Some(r.name.clone());
                    }
                    resp.context_menu(|ui| {
                        if ui.button("om rommet …").clicked() {
                            about = Some(r.name.clone());
                            ui.close();
                        }
                        let text = if self.chat.pinned_rooms.contains(&r.name) {
                            "løsne fra toppen"
                        } else {
                            "fest øverst"
                        };
                        if ui.button(text).clicked() {
                            pin = Some(r.name.clone());
                            ui.close();
                        }
                        let text = if muted {
                            "slå på varsler fra rommet"
                        } else {
                            "demp varsler fra rommet"
                        };
                        if ui.button(text).clicked() {
                            mute = Some(r.name.clone());
                            ui.close();
                        }
                        if !selected {
                            return;
                        }
                        ui.separator();
                        let mut item = |ui: &mut egui::Ui, text: &str, cmd: &str| {
                            if ui.button(text).clicked() {
                                act = Some(cmd.to_string());
                                ui.close();
                            }
                        };
                        item(ui, "søk i rommet", "/søk ");
                        item(ui, "festede meldinger", "/festet");
                    });
                }
                if row(ui, false, |ui| {
                    ui.label(RichText::new(" +").color(c.faint));
                    ui.label(RichText::new("bli med i rom").color(c.faint));
                })
                .clicked()
                {
                    plus = true;
                }
                if self.chat.logged_in.is_some()
                    && row(ui, false, |ui| {
                        ui.label(RichText::new(" +").color(c.faint));
                        ui.label(RichText::new("invitasjonskode").color(c.faint));
                    })
                    .clicked()
                {
                    code = true;
                }
            },
        );
        if let Some(room) = pin {
            self.toggle_room_pin(&room);
        }
        if let Some(room) = about {
            self.open_room_window(&room);
        }
        if code {
            self.open_code_window();
        }
        if let Some(room) = mute {
            self.toggle_room_mute(&room);
        }
        if let Some(cmd) = act {
            if cmd.ends_with(' ') {
                // Trenger mer tekst: la brukeren skrive ferdig.
                self.input = cmd;
                self.chat.view = View::Room;
                self.focus_input = true;
            } else {
                self.net.send(cmd);
            }
        }
        if let Some(r) = join {
            self.join_room(&r);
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

    fn toggle_room_mute(&mut self, room: &str) {
        if !self.chat.muted.remove(room) {
            self.chat.muted.insert(room.to_string());
        }
        let mut all = muted_all();
        all.insert(self.server.clone(), self.chat.muted.clone());
        if let Ok(json) = serde_json::to_string(&all) {
            config::set_setting("dempet", &json);
        }
    }

    pub(super) fn dms_box(&mut self, ui: &mut egui::Ui) {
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
                        badge(ui, pending, c.hot);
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
                            badge(ui, *unread, c.accent);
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

    pub(super) fn me_box(&mut self, ui: &mut egui::Ui) {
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

    pub(super) fn members(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let width = ui.ctx().content_rect().width();
        let width = comfort::members_width(width, self.chat.game.is_some()).unwrap_or(180.0);
        egui::Panel::right("members")
            .exact_size(width)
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
                let mut act: Option<(String, String)> = None;
                boxed(ui, "her nå", &n, false, |ui| {
                    for u in &users {
                        let info = self.chat.card(&u.name, &u.color);
                        let friend = self.chat.is_friend(&u.name);
                        let resp = row(ui, false, |ui| {
                            card::avatar(ui, 26.0, &info, Some(true));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.horizontal(|ui| {
                                    ui.label(card::name_job(
                                        &u.name,
                                        &info.card.name_style,
                                        theme::named(&u.color),
                                        info.accent2(),
                                        13.5,
                                        None,
                                    ));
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
                        let me = u.name.eq_ignore_ascii_case(self.chat.my_name());
                        if me || u.name == rust_chat::bot::BOT_NAME {
                            continue;
                        }
                        // Høyreklikk: det som gjelder denne personen.
                        resp.context_menu(|ui| {
                            let mut item = |ui: &mut egui::Ui, text: &str, cmd: &str| {
                                if ui.button(text).clicked() {
                                    act = Some((cmd.to_string(), u.name.clone()));
                                    ui.close();
                                }
                            };
                            item(ui, "send melding", "");
                            item(ui, "nevn", "@");
                            if !friend {
                                item(ui, "legg til venn", "/venn");
                            }
                            if self.chat.logged_in.is_some() {
                                let blocked = self.chat.blocked.contains(&lower(&u.name));
                                if blocked {
                                    item(ui, "opphev blokkering", "/opphevblokk");
                                } else {
                                    item(ui, "blokker", "/blokker");
                                }
                            }
                            if self.chat.moderates() {
                                ui.separator();
                                item(ui, "demp i rommet i 10 min", "/romstum");
                                item(ui, "ta ut av rommet", "/fjern");
                            }
                            if self.chat.admin {
                                item(ui, "demp på hele serveren i 10 min", "/stum");
                                item(ui, "kast ut fra serveren", "/kast");
                                item(ui, "utesteng fra serveren", "/utesteng");
                            }
                        });
                    }
                });
                if let Some(n) = open {
                    self.show_card = Some(n);
                }
                match act {
                    Some((cmd, name)) if cmd.is_empty() => self.open_dm(&name),
                    Some((cmd, name)) if cmd == "@" => {
                        self.input.push_str(&format!("@{name} "));
                        self.focus_input = true;
                    }
                    // Utestenging er alvorlig: skriv linjen, men la mennesket trykke Enter.
                    Some((cmd, name)) if cmd == "/utesteng" => {
                        self.input = format!("{cmd} {name}");
                        self.focus_input = true;
                    }
                    Some((cmd, name)) if cmd == "/stum" || cmd == "/romstum" => {
                        self.net.send(format!("{cmd} {name} 10"));
                    }
                    Some((cmd, name)) => self.net.send(format!("{cmd} {name}")),
                    None => {}
                }
                if self.chat.game.is_some() {
                    ui.add_space(8.0);
                    self.game_box(ui);
                }
            });
    }

    /// I en DM vises profilkortet til den andre på høyre side.
    pub(super) fn dm_profile(&mut self, ui: &mut egui::Ui, peer: &str) {
        let c = p();
        let width = comfort::profile_width(ui.ctx().content_rect().width()).unwrap_or(250.0);
        egui::Panel::right("dm-profile")
            .exact_size(width)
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
    pub(super) fn friend_button(&mut self, ui: &mut egui::Ui, name: &str) {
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
            if self.chat.is_friend(name) {
                self.social.confirm = Some(super::social::Confirm::unfriend(name));
            } else {
                self.net.send(cmd);
            }
        }
    }
}
