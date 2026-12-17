//! Meldingslista: grupperer meldinger fra samme person, tegner avatar, navn,
//! tid, enkel markdown (**fet**, *kursiv*, `kode`), nevninger og bilder.

use std::collections::HashMap;

use chrono::{Local, TimeZone};
use eframe::egui::{
    self, Color32, FontId, Sense, Shape, TextFormat, TextureHandle, TextureOptions, text::LayoutJob,
};

use crate::card;
use crate::state::{Chat, Kind, Msg};
use crate::theme;

pub fn clock(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn day(ts: i64) -> String {
    let Some(t) = Local.timestamp_opt(ts, 0).single() else {
        return String::new();
    };
    let today = Local::now().date_naive();
    match (today - t.date_naive()).num_days() {
        0 => format!("i dag {}", t.format("%H:%M")),
        1 => format!("i går {}", t.format("%H:%M")),
        _ => t.format("%d.%m.%Y %H:%M").to_string(),
    }
}

/// Gjør teksten om til en `LayoutJob` med enkel markdown og nevninger.
pub fn rich(text: &str, base: Color32, size: f32, me: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    let normal = TextFormat {
        font_id: FontId::proportional(size),
        color: base,
        ..Default::default()
    };
    let me_lower = me.to_lowercase();
    let mut rest = text;
    let mut buf = String::new();
    let flush = |job: &mut LayoutJob, buf: &mut String| {
        if !buf.is_empty() {
            job.append(buf, 0.0, normal.clone());
            buf.clear();
        }
    };
    while let Some(c) = rest.chars().next() {
        // **fet**
        if let Some(r) = rest.strip_prefix("**")
            && let Some(end) = r.find("**")
            && end > 0
        {
            flush(&mut job, &mut buf);
            job.append(
                &r[..end],
                0.0,
                TextFormat {
                    color: Color32::WHITE,
                    font_id: FontId::proportional(size + 0.5),
                    ..normal.clone()
                },
            );
            rest = &r[end + 2..];
            continue;
        }
        // `kode`
        if let Some(r) = rest.strip_prefix('`')
            && let Some(end) = r.find('`')
            && end > 0
        {
            flush(&mut job, &mut buf);
            job.append(
                &r[..end],
                0.0,
                TextFormat {
                    font_id: FontId::monospace(size - 1.5),
                    background: theme::FIELD,
                    color: Color32::from_rgb(0xff, 0xc2, 0x9e),
                    ..normal.clone()
                },
            );
            rest = &r[end + 1..];
            continue;
        }
        // *kursiv*
        if let Some(r) = rest.strip_prefix('*')
            && let Some(end) = r.find('*')
            && end > 0
            && !r.starts_with(' ')
        {
            flush(&mut job, &mut buf);
            job.append(
                &r[..end],
                0.0,
                TextFormat {
                    italics: true,
                    ..normal.clone()
                },
            );
            rest = &r[end + 1..];
            continue;
        }
        // @nevning
        if c == '@' {
            let len = rest[1..]
                .find(|ch: char| !(ch.is_alphanumeric() || ch == '-' || ch == '_'))
                .map_or(rest.len(), |i| i + 1);
            if len > 1 {
                flush(&mut job, &mut buf);
                let is_me = rest[1..len].to_lowercase() == me_lower;
                job.append(
                    &rest[..len],
                    0.0,
                    TextFormat {
                        color: if is_me { Color32::WHITE } else { theme::ACCENT },
                        background: if is_me {
                            theme::ACCENT_DARK
                        } else {
                            Color32::from_rgba_unmultiplied(0xf7, 0x76, 0x48, 30)
                        },
                        ..normal.clone()
                    },
                );
                rest = &rest[len..];
                continue;
            }
        }
        buf.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut job, &mut buf);
    job
}

/// Tegner meldingene. Returnerer navnet det ble klikket på (avatar eller navn).
pub fn list(
    ui: &mut egui::Ui,
    msgs: &[Msg],
    chat: &Chat,
    textures: &mut HashMap<u64, TextureHandle>,
) -> Option<String> {
    let mut clicked = None;
    let me = chat.my_name().to_string();
    let width = ui.available_width();
    let mut prev: Option<&Msg> = None;
    for msg in msgs {
        let grouped = prev.is_some_and(|p| {
            p.kind != Kind::System
                && p.kind != Kind::Action
                && msg.kind != Kind::System
                && msg.kind != Kind::Action
                && p.from.as_ref().map(|f| &f.name) == msg.from.as_ref().map(|f| &f.name)
                && msg.ts - p.ts < 300
        });
        prev = Some(msg);
        if !grouped {
            ui.add_space(10.0);
        }

        // Plass til bakgrunnen (nevning/hover), som tegnes når vi vet høyden.
        let bg = ui.painter().add(Shape::Noop);
        let top = ui.cursor().min.y;

        match (&msg.kind, &msg.from) {
            (Kind::System, _) | (_, None) => {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(22.0);
                    ui.label(egui::RichText::new("→").color(theme::FAINT));
                    ui.add_space(14.0);
                    ui.label(rich(&msg.text, theme::MUTED, 14.0, &me));
                });
            }
            (Kind::Action, Some(from)) => {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(22.0);
                    ui.label(egui::RichText::new("★").color(theme::named(&from.color)));
                    ui.add_space(12.0);
                    let r = ui.add(
                        egui::Label::new(
                            egui::RichText::new(&from.name)
                                .color(theme::named(&from.color))
                                .strong(),
                        )
                        .sense(Sense::click()),
                    );
                    if r.clicked() {
                        clicked = Some(from.name.clone());
                    }
                    let mut job = rich(&msg.text, theme::MUTED, 15.0, &me);
                    for s in &mut job.sections {
                        s.format.italics = true;
                    }
                    ui.label(job);
                });
            }
            (_, Some(from)) => {
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    // Avatarkolonnen.
                    let (col, _) = ui.allocate_exact_size(egui::vec2(40.0, 20.0), Sense::hover());
                    ui.add_space(14.0);
                    if !grouped {
                        let info = chat.card(&from.name, &from.color);
                        let center = egui::pos2(col.center().x, col.top() + 20.0);
                        let rect = egui::Rect::from_center_size(center, egui::vec2(40.0, 40.0));
                        let r = ui.interact(
                            rect,
                            ui.scope_id().with(("av", msg.ts, &from.name)),
                            Sense::click(),
                        );
                        card::draw_avatar(ui.painter(), center, 20.0, &info, None, theme::MAIN);
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            clicked = Some(from.name.clone());
                        }
                    }
                    ui.vertical(|ui| {
                        ui.set_width(width - 90.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if !grouped {
                            ui.horizontal(|ui| {
                                let color = theme::named(&from.color);
                                let r = ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&from.name)
                                            .color(color)
                                            .size(15.5)
                                            .strong(),
                                    )
                                    .sense(Sense::click()),
                                );
                                if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                    clicked = Some(from.name.clone());
                                }
                                if from.name == rust_chat::bot::BOT_NAME {
                                    badge(ui, "BOT", theme::ACCENT);
                                }
                                if let Kind::Private { to, encrypted } = &msg.kind {
                                    if *encrypted {
                                        badge(ui, "🔒 E2E", theme::ONLINE);
                                    }
                                    if !to.eq_ignore_ascii_case(&me) && !chat.view_is_dm() {
                                        ui.label(
                                            egui::RichText::new(format!("→ {to}"))
                                                .color(theme::MUTED),
                                        );
                                    }
                                }
                                ui.label(
                                    egui::RichText::new(day(msg.ts)).small().color(theme::FAINT),
                                );
                            });
                        }
                        if let Some((w, h, pixels)) = &msg.image {
                            let key = image_key(msg);
                            let tex = textures.entry(key).or_insert_with(|| {
                                let img = egui::ColorImage::from_rgb([*w, *h], pixels);
                                ui.ctx().load_texture(
                                    format!("bilde-{key}"),
                                    img,
                                    TextureOptions::NEAREST,
                                )
                            });
                            let scale = (240.0 / *w.max(h) as f32).max(1.0);
                            let size = egui::vec2(*w as f32 * scale, *h as f32 * scale);
                            ui.add(egui::Image::new((tex.id(), size)).corner_radius(8));
                        } else {
                            ui.label(rich(&msg.text, theme::TEXT, 15.0, &me));
                        }
                    });
                });
            }
        }

        let rect = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().left(), top - 2.0),
            egui::pos2(ui.max_rect().right(), ui.cursor().min.y + 2.0),
        );
        let hovered = ui.rect_contains_pointer(rect);
        // Historikken kan ha kommet før vi logget inn, så sjekk nevninger på nytt.
        let mention = msg.mention
            || (!me.is_empty()
                && msg.kind == Kind::Chat
                && msg
                    .from
                    .as_ref()
                    .is_some_and(|f| !f.name.eq_ignore_ascii_case(&me))
                && msg
                    .text
                    .to_lowercase()
                    .contains(&format!("@{}", me.to_lowercase())));
        if mention {
            ui.painter()
                .set(bg, Shape::rect_filled(rect, 0, theme::MENTION));
            ui.painter().rect_filled(
                egui::Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
                0,
                theme::ACCENT,
            );
        } else if hovered {
            ui.painter().set(
                bg,
                Shape::rect_filled(rect, 0, Color32::from_rgb(0x22, 0x23, 0x28)),
            );
        }
        if hovered && grouped {
            ui.painter().text(
                egui::pos2(rect.left() + 36.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                clock(msg.ts),
                FontId::proportional(10.5),
                theme::FAINT,
            );
        }
    }
    ui.add_space(14.0);
    clicked
}

fn image_key(msg: &Msg) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msg.ts.hash(&mut h);
    msg.from.as_ref().map(|f| &f.name).hash(&mut h);
    if let Some((w, hh, p)) = &msg.image {
        (w, hh, p.len(), p.get(..64)).hash(&mut h);
    }
    h.finish()
}

/// Lite merke, f.eks. «BOT».
pub fn badge(ui: &mut egui::Ui, text: &str, color: Color32) {
    egui::Frame::NONE
        .fill(color)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(10.5)
                    .strong()
                    .color(Color32::WHITE),
            );
        });
}
