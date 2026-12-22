//! Vinduet for å redigere profilen.

use super::*;

impl ChatApp {
    pub(super) fn open_editor(&mut self) {
        let Some(me) = &self.chat.me else { return };
        let info = self.chat.card(&me.name, &me.color);
        self.editor = Some(Editor {
            card: info.card.clone(),
            color: me.color.clone(),
            original: info.card,
            original_color: me.color.clone(),
            // `RUST_CHAT_EDITOR_TAB=2` åpner en bestemt fane (til skjermbilder).
            tab: std::env::var("RUST_CHAT_EDITOR_TAB")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        });
    }

    pub(super) fn editor_modal(&mut self, ctx: &egui::Context) {
        let c = p();
        let Some(me) = self.chat.me.clone() else {
            return;
        };
        let guest = self.chat.logged_in.is_none();
        let mut close = false;
        let mut save = false;
        let mut pick_req: Option<bool> = None;
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        let resp = egui::Modal::new(Id::unique("editor"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(Margin {
                left: 22,
                right: 22,
                top: 24,
                bottom: 18,
            }))
            .backdrop_color(theme::backdrop())
            .show(ctx, |ui| {
                if guest {
                    ui.set_width(420.0);
                    ui.label(RichText::new("[!] profilen lagres på brukeren din").color(c.hot));
                    ui.label(
                        RichText::new("lag en bruker for å designe et eget profilkort.")
                            .color(c.dim),
                    );
                    ui.add_space(10.0);
                    if tbtn(ui, "lukk", false).clicked() {
                        close = true;
                    }
                    let rect = ui.min_rect().expand2(vec2(22.0, 20.0));
                    theme::frame_title(ui.painter(), rect, "rediger profil", "", true);
                    return;
                }
                let body_h = (ctx.content_rect().height() - 210.0).clamp(200.0, 420.0);
                // Forhåndsvisningen trenger plass ved siden av valgene.
                let preview_fits = ctx.content_rect().width() >= 850.0;
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(420.0);
                        ui.horizontal(|ui| {
                            for (i, name) in ["utseende", "farger", "banner", "tekst"]
                                .into_iter()
                                .enumerate()
                            {
                                if tbtn(ui, name, ed.tab == i).clicked() {
                                    ed.tab = i;
                                }
                            }
                        });
                        ui.add_space(2.0);
                        let accent =
                            theme::hex(&ed.card.accent).unwrap_or_else(|| theme::named(&ed.color));
                        let sample = CardInfo {
                            name: me.name.clone(),
                            color: ed.color.clone(),
                            card: ed.card.clone(),
                            registered: true,
                            online: true,
                        };
                        egui::ScrollArea::vertical()
                            .id_salt(("editor-tab", ed.tab))
                            .max_height(body_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_width(410.0);
                                ui.set_min_height(body_h);
                                match ed.tab {
                                    0 => {
                                        section(ui, "avatar");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                            if pick(ui, ed.card.avatar.is_empty(), "Aa")
                                                .on_hover_text("initialer")
                                                .clicked()
                                            {
                                                ed.card.avatar.clear();
                                            }
                                            for e in AVATARS {
                                                if pick(ui, ed.card.avatar == e, e).clicked() {
                                                    ed.card.avatar = e.to_string();
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            if tbtn(ui, "velg bilde …", false).clicked() {
                                                pick_req = Some(false);
                                            }
                                            if !ed.card.avatar_file.is_empty()
                                                && tbtn(ui, "fjern", false).clicked()
                                            {
                                                ed.card.avatar_file.clear();
                                            }
                                            if !ed.card.avatar_file.is_empty() {
                                                ui.label(
                                                    RichText::new("bilde valgt").small().color(c.ok),
                                                );
                                            }
                                        });
                                        section(ui, "ramme");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                            for f in FRAMES {
                                                let value = if f == "ingen" { "" } else { f };
                                                let tile = CardInfo {
                                                    card: Card {
                                                        frame: value.to_string(),
                                                        ..sample.card.clone()
                                                    },
                                                    ..sample.clone()
                                                };
                                                let sel = ed.card.frame == value;
                                                if card::frame_tile(ui, &tile, f, sel).clicked() {
                                                    ed.card.frame = value.to_string();
                                                }
                                            }
                                        });
                                        section(ui, "navnestil");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                                            for st in NAME_STYLES {
                                                let value = if st == "ingen" { "" } else { st };
                                                let sel = ed.card.name_style == value;
                                                if card::name_tile(ui, &me.name, value, &sample, sel)
                                                    .clicked()
                                                {
                                                    ed.card.name_style = value.to_string();
                                                }
                                            }
                                        });
                                    }
                                    1 => {
                                        section(ui, "navnefarge");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                                            for (name, [r, g, b]) in rust_chat::COLORS {
                                                let col = Color32::from_rgb(r, g, b);
                                                let (rect, resp) = ui
                                                    .allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                                                ui.painter().rect_filled(rect.shrink(3.0), 1, col);
                                                if ed.color == name {
                                                    ui.painter().rect_stroke(
                                                        rect,
                                                        2,
                                                        Stroke::new(1.5, c.text),
                                                        egui::StrokeKind::Inside,
                                                    );
                                                }
                                                if resp.on_hover_text(name).clicked() {
                                                    ed.color = name.to_string();
                                                }
                                            }
                                        });
                                        section(ui, "aksent");
                                        ui.horizontal(|ui| {
                                            let mut a = accent;
                                            ui.label(RichText::new("aksent  ").color(c.faint));
                                            if egui::color_picker::color_edit_button_srgba(
                                                ui,
                                                &mut a,
                                                egui::color_picker::Alpha::Opaque,
                                            )
                                            .changed()
                                            {
                                                ed.card.accent = theme::to_hex(a);
                                            }
                                            if !ed.card.accent.is_empty()
                                                && tbtn(ui, "nullstill", false).clicked()
                                            {
                                                ed.card.accent.clear();
                                            }
                                        });
                                        ui.horizontal(|ui| {
                                            let mut a2 = theme::hex(&ed.card.accent2).unwrap_or(accent);
                                            ui.label(RichText::new("aksent 2").color(c.faint));
                                            if egui::color_picker::color_edit_button_srgba(
                                                ui,
                                                &mut a2,
                                                egui::color_picker::Alpha::Opaque,
                                            )
                                            .changed()
                                            {
                                                ed.card.accent2 = theme::to_hex(a2);
                                            }
                                            if !ed.card.accent2.is_empty()
                                                && tbtn(ui, "fjern", false).clicked()
                                            {
                                                ed.card.accent2.clear();
                                            }
                                        });
                                        ui.add_space(6.0);
                                        ui.label(
                                            RichText::new(
                                                "aksent 2 gir en fargeovergang i kanten og tittelen på kortet.",
                                            )
                                            .small()
                                            .color(c.faint),
                                        );
                                    }
                                    2 => {
                                        section(ui, "banner");
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                            for b in BANNERS {
                                                let (rect, r) = ui
                                                    .allocate_exact_size(vec2(72.0, 30.0), Sense::click());
                                                card::draw_banner(ui.painter(), rect, b, accent);
                                                let selected = ed.card.banner == b
                                                    || (ed.card.banner.is_empty() && b == "ren");
                                                let stroke = if selected {
                                                    Stroke::new(1.5, c.accent)
                                                } else {
                                                    Stroke::new(1.0, c.line)
                                                };
                                                ui.painter().rect_stroke(
                                                    rect,
                                                    2,
                                                    stroke,
                                                    egui::StrokeKind::Outside,
                                                );
                                                if r.on_hover_text(b)
                                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                    .clicked()
                                                {
                                                    ed.card.banner = b.to_string();
                                                }
                                            }
                                        });
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            if tbtn(ui, "velg bilde …", false).clicked() {
                                                pick_req = Some(true);
                                            }
                                            if !ed.card.banner_file.is_empty()
                                                && tbtn(ui, "fjern", false).clicked()
                                            {
                                                ed.card.banner_file.clear();
                                            }
                                            if !ed.card.banner_file.is_empty() {
                                                ui.label(
                                                    RichText::new("bilde valgt").small().color(c.ok),
                                                );
                                            }
                                        });
                                        section(ui, "effekt");
                                        ui.horizontal_wrapped(|ui| {
                                            for e in EFFECTS {
                                                let sel = ed.card.effect == e
                                                    || (ed.card.effect.is_empty() && e == "ingen");
                                                if tbtn(ui, e, sel).clicked() {
                                                    ed.card.effect = if e == "ingen" {
                                                        String::new()
                                                    } else {
                                                        e.to_string()
                                                    };
                                                }
                                            }
                                        });
                                    }
                                    _ => {
                                        section(ui, "status");
                                        prompt(
                                            ui,
                                            "status",
                                            &mut ed.card.status,
                                            "hva driver du med?",
                                            false,
                                        );
                                        section(ui, "når du skriver");
                                        let now = ui.input(|i| i.time);
                                        ui.horizontal_wrapped(|ui| {
                                            for st in TYPING_STYLES {
                                                let sel = ed.card.typing_style == st
                                                    || (ed.card.typing_style.is_empty()
                                                        && st == "ingen");
                                                let mark = if sel {
                                                    typing_mark(st, now)
                                                } else {
                                                    String::new()
                                                };
                                                let name = if st == "ingen" { "prikker" } else { st };
                                                if tbtn(ui, &format!("{name}{mark}"), sel).clicked() {
                                                    ed.card.typing_style = st.to_string();
                                                }
                                            }
                                        });
                                        ui.ctx().request_repaint_after(Duration::from_millis(200));
                                        section(ui, "inngangslyd i tale");
                                        ui.horizontal_wrapped(|ui| {
                                            let none = ed.card.entry_sound.is_empty();
                                            if tbtn(ui, "ingen", none).clicked() {
                                                ed.card.entry_sound.clear();
                                            }
                                            for a in self.chat.assets.iter().filter(|a| a.kind == "lyd") {
                                                let sel = ed.card.entry_sound == a.name;
                                                if tbtn(ui, &a.name, sel).clicked() {
                                                    ed.card.entry_sound = a.name.clone();
                                                    crate::media::play(&a.file);
                                                }
                                            }
                                        });
                                        section(ui, "om meg");
                                        ui.add(
                                            egui::TextEdit::multiline(&mut ed.card.bio)
                                                .hint_text(RichText::new("fortell litt om deg selv").color(c.faint))
                                                .desired_rows(7)
                                                .desired_width(f32::INFINITY)
                                                .char_limit(rust_chat::protocol::MAX_BIO),
                                        );
                                        let n = ed.card.bio.chars().count();
                                        let max = rust_chat::protocol::MAX_BIO;
                                        ui.with_layout(
                                            Layout::top_down(Align::Max),
                                            |ui| {
                                                ui.label(
                                                    RichText::new(format!("{n}/{max}"))
                                                        .small()
                                                        .color(if n + 20 >= max {
                                                            c.hot
                                                        } else {
                                                            c.faint
                                                        }),
                                                );
                                            },
                                        );
                                    }
                                }
                            });
                    });
                    if !preview_fits {
                        return;
                    }
                    ui.add_space(22.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new("forhåndsvisning").small().color(c.faint));
                        ui.add_space(10.0);
                        let preview = CardInfo {
                            name: me.name.clone(),
                            color: ed.color.clone(),
                            card: ed.card.clone(),
                            registered: true,
                            online: true,
                        };
                        egui::ScrollArea::vertical()
                            .id_salt("editor-preview")
                            .max_height(body_h)
                            .auto_shrink([true, true])
                            .show(ui, |ui| {
                                ui.set_width(340.0);
                                ui.set_min_height(body_h);
                                // Litt luft så glød og avatarramme ikke klippes.
                                ui.add_space(6.0);
                                if card::draw_card(ui, &preview, 332.0) {
                                    ui.ctx().request_repaint_after(Duration::from_millis(50));
                                }
                                ui.add_space(6.0);
                            });
                    });
                });
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if big_button(ui, "lagre ↵", true) {
                        save = true;
                    }
                    ui.add_space(8.0);
                    if tbtn(ui, "avbryt", false).clicked() {
                        close = true;
                    }
                });
                let rect = ui.min_rect().expand2(vec2(22.0, 22.0));
                theme::frame_title(ui.painter(), rect, "rediger profil", "esc lukker", true);
            });
        if pick_req.is_some() {
            self.editor_pick = pick_req;
        }
        if save && let Some(ed) = &self.editor {
            let (cd, o) = (&ed.card, &ed.original);
            for (cmd, new, old) in [
                ("status", &cd.status, &o.status),
                ("bio", &cd.bio, &o.bio),
                ("avatar", &cd.avatar, &o.avatar),
                ("banner", &cd.banner, &o.banner),
                ("aksent", &cd.accent, &o.accent),
                ("effekt", &cd.effect, &o.effect),
                ("ramme", &cd.frame, &o.frame),
                ("navnestil", &cd.name_style, &o.name_style),
                ("aksent2", &cd.accent2, &o.accent2),
                ("skrivestil", &cd.typing_style, &o.typing_style),
                ("inngangslyd", &cd.entry_sound, &o.entry_sound),
                ("avatarbilde", &cd.avatar_file, &o.avatar_file),
                ("bannerbilde", &cd.banner_file, &o.banner_file),
            ] {
                if new != old {
                    self.net.send(format!("/{cmd} {}", new.trim()));
                }
            }
            if ed.color != ed.original_color {
                self.net.send(format!("/farge {}", ed.color));
            }
            close = true;
        }
        if close || resp.should_close() {
            self.editor = None;
            self.focus_input = true;
        }
    }
}
