//! Meldingsloggen, satt som i en terminal-IRC-klient: klokkeslett, navnet
//! høyrejustert i en fast kolonne, en strek, og teksten. Nye meldinger
//! skrives inn tegn for tegn. Enkel markdown (**fet**, *kursiv*, `kode`),
//! nevninger i invertert farge og bilder som teksturer.

use std::collections::HashMap;

use chrono::{Datelike, Local, TimeZone};
use eframe::egui::{
    self, Color32, Sense, Shape, TextFormat, TextureHandle, TextureOptions, text::LayoutJob, vec2,
};

use crate::state::{Chat, Kind, Msg};
use crate::theme::{self, mono, p};

const SIZE: f32 = 13.5;
/// Navnekolonnen, i tegn.
const NAME_COLS: usize = 12;

pub fn clock(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn date_line(ts: i64) -> String {
    const DAYS: [&str; 7] = [
        "mandag", "tirsdag", "onsdag", "torsdag", "fredag", "lørdag", "søndag",
    ];
    const MONTHS: [&str; 12] = [
        "januar",
        "februar",
        "mars",
        "april",
        "mai",
        "juni",
        "juli",
        "august",
        "september",
        "oktober",
        "november",
        "desember",
    ];
    let Some(t) = Local.timestamp_opt(ts, 0).single() else {
        return String::new();
    };
    format!(
        "{} {}. {}",
        DAYS[t.weekday().num_days_from_monday() as usize],
        t.day(),
        MONTHS[t.month0() as usize]
    )
}

fn same_day(a: i64, b: i64) -> bool {
    let d = |ts| Local.timestamp_opt(ts, 0).single().map(|t| t.date_naive());
    d(a) == d(b)
}

/// Gjør teksten om til en `LayoutJob` med enkel markdown og nevninger.
pub fn rich(text: &str, base: Color32, me: &str) -> LayoutJob {
    let c = p();
    let mut job = LayoutJob::default();
    let normal = TextFormat {
        font_id: mono(SIZE),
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
    while let Some(ch) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("**")
            && let Some(end) = r.find("**")
            && end > 0
        {
            flush(&mut job, &mut buf);
            job.append(
                &r[..end],
                0.0,
                TextFormat {
                    color: c.accent,
                    ..normal.clone()
                },
            );
            rest = &r[end + 2..];
            continue;
        }
        if let Some(r) = rest.strip_prefix('`')
            && let Some(end) = r.find('`')
            && end > 0
        {
            flush(&mut job, &mut buf);
            job.append(
                &r[..end],
                0.0,
                TextFormat {
                    background: c.select,
                    color: c.hot,
                    ..normal.clone()
                },
            );
            rest = &r[end + 1..];
            continue;
        }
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
        if ch == '@' {
            let len = rest[1..]
                .find(|x: char| !(x.is_alphanumeric() || x == '-' || x == '_'))
                .map_or(rest.len(), |i| i + 1);
            if len > 1 {
                flush(&mut job, &mut buf);
                let is_me = rest[1..len].to_lowercase() == me_lower;
                // Nevner deg: invertert, som en markert linje i en terminal.
                let format = if is_me {
                    TextFormat {
                        color: c.bg,
                        background: c.accent,
                        ..normal.clone()
                    }
                } else {
                    TextFormat {
                        color: c.accent,
                        ..normal.clone()
                    }
                };
                job.append(&rest[..len], 0.0, format);
                rest = &rest[len..];
                continue;
            }
        }
        buf.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    flush(&mut job, &mut buf);
    job
}

/// Kutter en `LayoutJob` til de første `n` tegnene (skrivemaskineffekten).
fn truncate(job: &mut LayoutJob, n: usize) {
    let cut = job
        .text
        .char_indices()
        .nth(n)
        .map_or(job.text.len(), |(i, _)| i);
    job.text.truncate(cut);
    let cut_i = egui::text::ByteIndex(cut);
    job.sections.retain(|s| s.byte_range.start < cut_i);
    for s in &mut job.sections {
        s.byte_range.end = s.byte_range.end.min(cut_i);
    }
}

fn pad_name(name: &str) -> String {
    let n: String = name.chars().take(NAME_COLS).collect();
    format!("{n:>width$}", width = NAME_COLS)
}

/// Tegner meldingene. Returnerer navnet det ble klikket på.
pub fn list(
    ui: &mut egui::Ui,
    msgs: &[Msg],
    chat: &Chat,
    textures: &mut HashMap<u64, TextureHandle>,
) -> Option<String> {
    let c = p();
    let mut clicked = None;
    let me = chat.my_name().to_string();
    let now = ui.input(|i| i.time);
    let mut animating = false;
    let cw = ui.fonts_mut(|f| f.glyph_width(&mono(SIZE), 'M'));
    let text_x = cw * (5 + 2 + NAME_COLS + 3) as f32;
    let mut prev: Option<&Msg> = None;

    ui.add_space(8.0);
    for msg in msgs {
        if prev.is_none_or(|p| !same_day(p.ts, msg.ts)) && msg.ts > 0 {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let w = ui.available_width();
                let label = format!(" {} ", date_line(msg.ts));
                let side = ((w / cw) as usize).saturating_sub(label.chars().count()) / 2;
                let line = "─".repeat(side);
                ui.label(egui::RichText::new(format!("{line}{label}{line}")).color(c.faint));
            });
            ui.add_space(4.0);
        }
        let grouped = prev.is_some_and(|p| {
            matches!(p.kind, Kind::Chat | Kind::Private { .. })
                && matches!(msg.kind, Kind::Chat | Kind::Private { .. })
                && p.from.as_ref().map(|f| &f.name) == msg.from.as_ref().map(|f| &f.name)
                && msg.ts - p.ts < 300
        });
        prev = Some(msg);

        // Skrivemaskin: nye meldinger kommer inn over ~0,3 sekunder.
        let age = (now - msg.arrived) as f32;
        let total = msg.text.chars().count();
        let shown = if msg.arrived > 0.0 && age < 0.6 {
            let dur = (total as f32 * 0.012).clamp(0.08, 0.35);
            let n = ((age / dur).min(1.0) * total as f32) as usize;
            if n < total {
                animating = true;
            }
            n
        } else {
            total
        };

        let bg = ui.painter().add(Shape::Noop);
        let top = ui.cursor().min.y;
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

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(cw);
            let time = if grouped {
                "     ".to_string()
            } else {
                clock(msg.ts)
            };
            ui.label(egui::RichText::new(time).color(c.faint));
            ui.add_space(cw * 2.0);
            match (&msg.kind, &msg.from) {
                (Kind::System, _) | (_, None) => {
                    ui.label(
                        egui::RichText::new(format!("{:>w$}", "-!-", w = NAME_COLS)).color(c.faint),
                    );
                    ui.label(egui::RichText::new(" │ ").color(c.line));
                    let mut job = rich(&msg.text, c.dim, &me);
                    truncate(&mut job, shown);
                    job.wrap.max_width = ui.available_width();
                    ui.add(egui::Label::new(job).wrap());
                }
                (Kind::Action, Some(from)) => {
                    ui.label(
                        egui::RichText::new(format!("{:>w$}", "*", w = NAME_COLS)).color(c.accent),
                    );
                    ui.label(egui::RichText::new(" │ ").color(c.line));
                    let r = ui.add(
                        egui::Label::new(
                            egui::RichText::new(&from.name).color(theme::named(&from.color)),
                        )
                        .sense(Sense::click()),
                    );
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        clicked = Some(from.name.clone());
                    }
                    ui.label(" ");
                    let mut job = rich(&msg.text, c.dim, &me);
                    for s in &mut job.sections {
                        s.format.italics = true;
                    }
                    truncate(&mut job, shown);
                    job.wrap.max_width = ui.available_width();
                    ui.add(egui::Label::new(job).wrap());
                }
                (kind, Some(from)) => {
                    let color = theme::named(&from.color);
                    let name = if grouped {
                        " ".repeat(NAME_COLS)
                    } else {
                        pad_name(&from.name)
                    };
                    let r = ui.add(
                        egui::Label::new(egui::RichText::new(name).color(color))
                            .sense(Sense::click()),
                    );
                    if !grouped && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        clicked = Some(from.name.clone());
                    }
                    let sep = if mention { " ▌ " } else { " │ " };
                    ui.label(egui::RichText::new(sep).color(if mention {
                        c.accent
                    } else {
                        c.line
                    }));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if !grouped {
                            let mut tags = Vec::new();
                            if from.name == rust_chat::bot::BOT_NAME {
                                tags.push("[bot]".to_string());
                            }
                            if let Kind::Private { to, encrypted } = kind {
                                if *encrypted {
                                    tags.push("[e2e]".into());
                                }
                                if !to.eq_ignore_ascii_case(&me) && !chat.view_is_dm() {
                                    tags.push(format!("[→ {to}]"));
                                } else if !chat.view_is_dm() {
                                    tags.push("[privat]".into());
                                }
                            }
                            if !tags.is_empty() {
                                ui.label(egui::RichText::new(tags.join(" ")).small().color(c.hot));
                            }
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
                            let scale = (220.0 / *w.max(h) as f32).max(1.0);
                            ui.add(egui::Image::new((
                                tex.id(),
                                vec2(*w as f32 * scale, *h as f32 * scale),
                            )));
                        } else {
                            let mut job = rich(&msg.text, c.text, &me);
                            truncate(&mut job, shown);
                            if shown < total {
                                job.append(
                                    "█",
                                    0.0,
                                    TextFormat {
                                        font_id: mono(SIZE),
                                        color: c.accent,
                                        ..Default::default()
                                    },
                                );
                            }
                            job.wrap.max_width = ui.available_width();
                            ui.add(egui::Label::new(job).wrap());
                        }
                    });
                }
            }
        });

        let rect = egui::Rect::from_min_max(
            egui::pos2(ui.max_rect().left(), top - 1.0),
            egui::pos2(ui.max_rect().right(), ui.cursor().min.y + 1.0),
        );
        if mention {
            ui.painter().set(bg, Shape::rect_filled(rect, 0, c.select));
        } else if ui.rect_contains_pointer(rect) {
            ui.painter()
                .set(bg, Shape::rect_filled(rect, 0, theme::alpha(c.select, 140)));
        }
        let _ = text_x;
    }
    ui.add_space(10.0);
    if animating {
        ui.ctx().request_repaint();
    }
    clicked
}

fn image_key(msg: &Msg) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msg.ts.hash(&mut h);
    msg.from.as_ref().map(|f| &f.name).hash(&mut h);
    if let Some((w, hh, px)) = &msg.image {
        (w, hh, px.len(), px.get(..64)).hash(&mut h);
    }
    h.finish()
}
