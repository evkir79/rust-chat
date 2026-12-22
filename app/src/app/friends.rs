//! Vennesiden.

use super::social::Confirm;
use super::*;

impl ChatApp {
    pub(super) fn friends_view(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let full = ui.max_rect().shrink2(vec2(0.0, 0.0));
        let frame = Rect::from_min_max(full.min + vec2(0.0, 6.0), full.max);
        let mut ui = ui.new_child(UiBuilder::new().max_rect(frame.shrink2(vec2(18.0, 18.0))));
        let pending = self.chat.incoming.len() + self.chat.outgoing.len();
        ui.horizontal(|ui| {
            for (t, label) in [
                (FriendsTab::Online, "pålogget".to_string()),
                (FriendsTab::All, "alle".to_string()),
                (
                    FriendsTab::Pending,
                    if pending > 0 {
                        format!("ventende {pending}")
                    } else {
                        "ventende".into()
                    },
                ),
                (FriendsTab::Add, "+ legg til".to_string()),
            ] {
                if tbtn(ui, &label, self.friends_tab == t).clicked() {
                    self.friends_tab = t;
                }
            }
        });
        ui.add_space(12.0);
        let total = self.chat.friends.len();
        let online = self.chat.friends.iter().filter(|f| f.online).count();
        theme::frame_title(
            ui.painter(),
            frame,
            "venner",
            &format!("{online}/{total} pålogget"),
            true,
        );

        if self.chat.logged_in.is_none() {
            ui.label(RichText::new("[!] venner krever en bruker").color(c.hot));
            ui.label(RichText::new("logg ut og lag en bruker for å legge til venner, få lagrede meldinger og et eget profilkort.").color(c.dim));
            return;
        }
        match self.friends_tab {
            FriendsTab::Add => {
                ui.label(
                    RichText::new("skriv brukernavnet til en registrert bruker:").color(c.dim),
                );
                ui.add_space(6.0);
                let r = prompt(&mut ui, "venn", &mut self.add_friend, "brukernavn", false);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(8.0);
                let send = ui
                    .horizontal(|ui| {
                        ui.add_space(9.0 * 8.0);
                        big_button(ui, "send forespørsel ↵", !self.add_friend.trim().is_empty())
                    })
                    .inner;
                if (send || enter) && !self.add_friend.trim().is_empty() {
                    self.net.send(format!("/venn {}", self.add_friend.trim()));
                    self.add_friend.clear();
                }
                if let Some(s) = &self.chat.last_system {
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("-!- {s}")).color(c.dim));
                }
            }
            FriendsTab::Pending => {
                let incoming = self.chat.incoming.clone();
                let outgoing = self.chat.outgoing.clone();
                if incoming.is_empty() && outgoing.is_empty() {
                    ui.label(RichText::new("ingen ventende forespørsler.").color(c.faint));
                }
                for n in incoming {
                    let actions = [
                        ("godta", format!("/venn {n}")),
                        ("avslå", format!("/uvenn {n}")),
                    ];
                    self.friend_row(&mut ui, &n, "vil bli venn med deg", &actions);
                }
                for n in outgoing {
                    self.friend_row(
                        &mut ui,
                        &n,
                        "forespørsel sendt",
                        &[("angre", format!("/uvenn {n}"))],
                    );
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
                if friends.is_empty() {
                    let t = if tab == FriendsTab::All {
                        "ingen venner ennå. trykk «+ legg til»."
                    } else {
                        "ingen venner er pålogget akkurat nå."
                    };
                    ui.label(RichText::new(t).color(c.faint));
                }
                for f in friends {
                    let sub = if !f.status.is_empty() {
                        f.status.clone()
                    } else if f.online {
                        "pålogget".into()
                    } else {
                        "frakoblet".into()
                    };
                    let n = f.name.clone();
                    self.friend_row(
                        &mut ui,
                        &f.name,
                        &sub,
                        &[
                            ("melding", format!("dm:{n}")),
                            ("fjern", format!("/uvenn {n}")),
                        ],
                    );
                }
            }
        }
    }

    pub(super) fn friend_row(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        sub: &str,
        actions: &[(&str, String)],
    ) {
        let c = p();
        let info = self.chat.card(name, "");
        let online = self.chat.cards.get(&lower(name)).map(|c| c.online);
        let mut action = None;
        let resp = row(ui, false, |ui| {
            card::avatar(ui, 34.0, &info, online);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(name).color(theme::named(&info.color)));
                ui.label(RichText::new(sub).small().color(c.dim));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                for (label, cmd) in actions.iter().rev() {
                    if tbtn(ui, label, false).clicked() {
                        action = Some(cmd.clone());
                    }
                }
            });
        });
        // Å fjerne en venn spørres det om; å avslå eller angre går rett.
        let removing = action.as_ref().is_some_and(|a| {
            actions
                .iter()
                .any(|(label, cmd)| *label == "fjern" && cmd == a)
        });
        if removing {
            self.social.confirm = Some(Confirm::unfriend(name));
            return;
        }
        match action {
            Some(cmd) => match cmd.strip_prefix("dm:") {
                Some(n) => self.open_dm(n),
                None => self.net.send(cmd),
            },
            None if resp.clicked() => self.show_card = Some(name.to_string()),
            None => {}
        }
    }
}
