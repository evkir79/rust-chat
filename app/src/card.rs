//! Profilkort i terminalstil: banneret tegnes med skyggetegn (░▒▓█) i
//! fargeovergang, effektene er ASCII-partikler, og avatarene er små
//! kvadratiske «sigiler» med emoji eller initialer.

use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Vec2, pos2, text::LayoutJob, vec2,
};
use rust_chat::protocol::Card;

use crate::theme::{self, mono, p};

/// Alt som trengs for å tegne et kort.
#[derive(Clone, Debug, Default)]
pub struct CardInfo {
    pub name: String,
    pub color: String,
    pub card: Card,
    pub registered: bool,
    pub online: bool,
}

impl CardInfo {
    pub fn guest(name: &str, color: &str) -> Self {
        Self {
            name: name.into(),
            color: color.into(),
            ..Default::default()
        }
    }

    /// Aksentfargen: valgt farge, ellers navnefargen.
    pub fn accent(&self) -> Color32 {
        theme::hex(&self.card.accent).unwrap_or_else(|| theme::named(&self.color))
    }
}

/// Fire hjørnefarger (øverst til venstre, øverst til høyre, nederst til venstre,
/// nederst til høyre) for hvert banner.
pub fn banner_colors(banner: &str, accent: Color32) -> [Color32; 4] {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    match banner {
        "solnedgang" => [
            c(255, 94, 98),
            c(255, 170, 90),
            c(150, 40, 130),
            c(255, 120, 80),
        ],
        "hav" => [
            c(0, 120, 190),
            c(70, 70, 200),
            c(0, 200, 210),
            c(20, 130, 190),
        ],
        "skog" => [
            c(40, 120, 70),
            c(90, 160, 70),
            c(20, 80, 45),
            c(150, 200, 90),
        ],
        "neon" => [
            c(255, 0, 170),
            c(0, 255, 240),
            c(130, 0, 255),
            c(255, 70, 210),
        ],
        "galakse" => [
            c(70, 30, 140),
            c(160, 60, 220),
            c(40, 20, 110),
            c(90, 40, 170),
        ],
        "lava" => [c(255, 90, 0), c(190, 0, 30), c(255, 190, 0), c(230, 40, 0)],
        "is" => [
            c(230, 248, 255),
            c(140, 200, 245),
            c(180, 225, 255),
            c(90, 160, 230),
        ],
        "natt" => [
            c(40, 55, 110),
            c(70, 90, 150),
            c(20, 30, 70),
            c(55, 70, 130),
        ],
        "fersken" => [
            c(255, 205, 175),
            c(255, 150, 175),
            c(255, 225, 195),
            c(250, 170, 140),
        ],
        _ => {
            let dark = theme::mix(accent, Color32::BLACK, 0.45);
            [
                accent,
                theme::mix(accent, Color32::WHITE, 0.2),
                dark,
                accent,
            ]
        }
    }
}

/// Farge på et punkt (0..1, 0..1), blandet mellom de fire hjørnene.
fn bilinear(colors: &[Color32; 4], tx: f32, ty: f32) -> Color32 {
    let top = theme::mix(colors[0], colors[1], tx.clamp(0.0, 1.0));
    let bottom = theme::mix(colors[2], colors[3], tx.clamp(0.0, 1.0));
    theme::mix(top, bottom, ty.clamp(0.0, 1.0))
}

/// Et fast pseudotilfeldig tall i 0..1, så mønstre og partikler ser
/// tilfeldige ut, men er like fra bilde til bilde.
fn rand01(i: u32, salt: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

const SHADES: [char; 5] = [' ', '░', '▒', '▓', '█'];

/// Banneret som skyggetegn i fargeovergang. Én tekstlinje per rad, så egui
/// kan gjenbruke ferdig utlagt tekst så lenge banneret ikke endres.
pub fn draw_banner(painter: &egui::Painter, rect: Rect, banner: &str, accent: Color32) {
    let colors = banner_colors(banner, accent);
    let size = 12.0;
    let cw = painter.fonts_mut(|f| f.glyph_width(&mono(size), '█'));
    let ch = size * 1.17;
    let cols = (rect.width() / cw).floor().max(1.0) as u32;
    let rows = (rect.height() / ch).floor().max(1.0) as u32;
    let x0 = rect.left() + (rect.width() - cols as f32 * cw) / 2.0;
    let y0 = rect.top() + (rect.height() - rows as f32 * ch) / 2.0;
    painter.rect_filled(rect, 0, theme::mix(p().bg, colors[2], 0.10));
    for r in 0..rows {
        let mut job = LayoutJob::default();
        for c in 0..cols {
            let (tx, ty) = (c as f32 / cols as f32, r as f32 / rows as f32);
            // Tettere mot venstre og bunnen, med litt støy, som en dithret flate.
            let v = (0.95 - tx * 0.55 + ty * 0.35 + (rand01(c * 131 + r, 7) - 0.5) * 0.55)
                .clamp(0.0, 0.999);
            let shade = SHADES[(v * SHADES.len() as f32) as usize];
            job.append(
                &shade.to_string(),
                0.0,
                egui::TextFormat {
                    font_id: mono(size),
                    color: bilinear(&colors, tx, ty),
                    line_height: Some(ch),
                    ..Default::default()
                },
            );
        }
        let galley = painter.layout_job(job);
        painter.galley(pos2(x0, y0 + r as f32 * ch), galley, Color32::WHITE);
    }
}

/// ASCII-effekter oppå banneret. Returnerer `true` hvis den trenger nye bilder.
pub fn draw_effect(painter: &egui::Painter, rect: Rect, effect: &str, t: f32) -> bool {
    let p = painter.with_clip_rect(rect);
    let at = |fx: f32, fy: f32| {
        pos2(
            rect.left() + fx * rect.width(),
            rect.top() + fy * rect.height(),
        )
    };
    let put = |pos: Pos2, ch: &str, color: Color32, size: f32| {
        p.text(pos, egui::Align2::CENTER_CENTER, ch, mono(size), color);
    };
    match effect {
        "stjerner" => {
            for i in 0..26 {
                let tw = 0.5 + 0.5 * (t * (1.0 + rand01(i, 3) * 2.5) + rand01(i, 4) * 6.3).sin();
                let ch = if tw > 0.85 {
                    "*"
                } else if tw > 0.5 {
                    "+"
                } else {
                    "·"
                };
                put(
                    at(rand01(i, 1), rand01(i, 2)),
                    ch,
                    Color32::from_white_alpha((80.0 + tw * 175.0) as u8),
                    13.0,
                );
            }
        }
        "bobler" => {
            for i in 0..14 {
                let speed = 0.08 + rand01(i, 1) * 0.12;
                let fy = 1.15 - ((t * speed + rand01(i, 2)) % 1.0) * 1.3;
                let fx = rand01(i, 3) + 0.03 * (t * 1.5 + i as f32).sin();
                let ch = if rand01(i, 4) > 0.6 {
                    "O"
                } else if rand01(i, 4) > 0.3 {
                    "o"
                } else {
                    "°"
                };
                put(
                    at(fx, fy),
                    ch,
                    Color32::from_white_alpha((fy.clamp(0.0, 1.0) * 210.0) as u8),
                    14.0,
                );
            }
        }
        "snø" => {
            for i in 0..34 {
                let speed = 0.10 + rand01(i, 1) * 0.15;
                let fy = ((t * speed + rand01(i, 2)) % 1.0) * 1.1 - 0.05;
                let fx = rand01(i, 3) + 0.04 * (t * 0.8 + rand01(i, 4) * 6.3).sin();
                let ch = if rand01(i, 5) > 0.7 { "*" } else { "·" };
                put(at(fx, fy), ch, Color32::from_white_alpha(225), 13.0);
            }
        }
        "konfetti" => {
            let colors = [
                Color32::from_rgb(255, 89, 94),
                Color32::from_rgb(255, 202, 58),
                Color32::from_rgb(138, 201, 38),
                Color32::from_rgb(25, 170, 236),
                Color32::from_rgb(190, 120, 255),
                Color32::WHITE,
            ];
            let glyphs = ["#", "%", "&", "x", "=", "~"];
            for i in 0..30 {
                let speed = 0.12 + rand01(i, 1) * 0.18;
                let fy = ((t * speed + rand01(i, 2)) % 1.0) * 1.2 - 0.1;
                let fx = rand01(i, 3) + 0.05 * (t * 2.0 + i as f32).sin();
                let g = glyphs[((t * 3.0 + i as f32) as usize) % glyphs.len()];
                put(at(fx, fy), g, colors[i as usize % colors.len()], 13.0);
            }
        }
        _ => return false,
    }
    true
}

/// Teksten i en avatar: valgt emoji, ellers opptil to forbokstaver.
pub fn avatar_text(info: &CardInfo) -> String {
    if !info.card.avatar.is_empty() {
        return info.card.avatar.clone();
    }
    info.name
        .chars()
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// En kvadratisk «sigil»: tynn ramme i brukerens farge, emoji eller initialer
/// inni, og en liten firkant i hjørnet for pålogget.
pub fn draw_avatar(painter: &egui::Painter, rect: Rect, info: &CardInfo, online: Option<bool>) {
    let accent = info.accent();
    let c = p();
    painter.rect_filled(rect, CornerRadius::same(2), theme::mix(c.bg, accent, 0.16));
    painter.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0, theme::mix(c.bg, accent, 0.8)),
        egui::StrokeKind::Inside,
    );
    let text = avatar_text(info);
    let size = rect.height()
        * if info.card.avatar.is_empty() {
            0.42
        } else {
            0.55
        };
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        mono(size),
        accent,
    );
    if let Some(online) = online {
        let s = (rect.height() * 0.28).max(6.0);
        let dot = Rect::from_min_size(rect.right_bottom() - vec2(s * 0.7, s * 0.7), Vec2::splat(s));
        painter.rect_filled(dot.expand(1.5), 1, c.bg);
        painter.rect_filled(dot, 1, if online { c.ok } else { c.faint });
    }
}

/// Avatar som klikkbar widget.
pub fn avatar(
    ui: &mut egui::Ui,
    size: f32,
    info: &CardInfo,
    online: Option<bool>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        draw_avatar(ui.painter(), rect, info, online);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Hele profilkortet, som en «mappe» i terminalen. Returnerer `true` hvis det animeres.
pub fn draw_card(ui: &mut egui::Ui, info: &CardInfo, width: f32) -> bool {
    let c = p();
    let accent = info.accent();
    let t = ui.input(|i| i.time) as f32;
    let top = ui.cursor().min;
    let banner_h = 96.0;
    let pad = 16.0;

    // Plass til innholdet regnes ut mens vi tegner, så rammen tegnes til slutt.
    let frame_idx = ui.painter().add(egui::Shape::Noop);
    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let banner = Rect::from_min_size(top + vec2(1.0, 1.0), vec2(width - 2.0, banner_h));
    draw_banner(ui.painter(), banner, &info.card.banner, accent);
    let animating = draw_effect(ui.painter(), banner, &info.card.effect, t);

    // Avataren henger over kanten av banneret.
    let av = Rect::from_min_size(
        pos2(top.x + pad, top.y + banner_h - 30.0),
        Vec2::splat(64.0),
    );
    ui.painter().rect_filled(av.expand(4.0), 3, c.panel);
    draw_avatar(ui.painter(), av, info, Some(info.online));

    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
        pos2(top.x + pad, top.y + banner_h + 40.0),
        vec2(width - pad * 2.0, 1000.0),
    )));
    inner.spacing_mut().item_spacing.y = 3.0;
    inner.label(
        egui::RichText::new(info.name.to_uppercase())
            .font(mono(20.0))
            .color(accent)
            .strong(),
    );
    if !info.card.status.is_empty() {
        inner.label(egui::RichText::new(format!("» {}", info.card.status)).color(c.dim));
    }
    inner.add_space(8.0);
    let field = |ui: &mut egui::Ui, key: &str, value: &str, color: Color32| {
        ui.horizontal_top(|ui| {
            ui.label(egui::RichText::new(format!("{key:<7}")).color(c.faint));
            ui.add(egui::Label::new(egui::RichText::new(value).color(color)).wrap());
        });
    };
    let bio = if info.card.bio.is_empty() {
        "–"
    } else {
        &info.card.bio
    };
    field(&mut inner, "om meg", bio, c.text);
    let konto = match (info.registered, info.online) {
        (true, true) => "registrert · pålogget",
        (true, false) => "registrert · frakoblet",
        (false, _) => "gjest",
    };
    field(
        &mut inner,
        "konto",
        konto,
        if info.online { c.ok } else { c.dim },
    );
    if !info.card.banner.is_empty() || !info.card.effect.is_empty() {
        let design = format!(
            "{} · {}",
            if info.card.banner.is_empty() {
                "ren"
            } else {
                &info.card.banner
            },
            if info.card.effect.is_empty() {
                "ingen effekt"
            } else {
                &info.card.effect
            }
        );
        field(&mut inner, "design", &design, c.dim);
    }
    let bottom = inner.min_rect().bottom() + pad;
    let rect = Rect::from_min_max(top, pos2(top.x + width, bottom));
    ui.painter()
        .set(bg_idx, egui::Shape::rect_filled(rect, 4, c.panel));
    ui.painter().set(
        frame_idx,
        egui::Shape::rect_filled(rect.expand(0.0), 4, c.panel),
    );
    ui.painter().rect_stroke(
        rect,
        4,
        Stroke::new(1.0, theme::mix(c.bg, accent, 0.7)),
        egui::StrokeKind::Inside,
    );
    theme::glow(ui.painter(), rect, accent);
    // Tittel i rammen.
    let title = format!(" PROFIL // {} ", info.name.to_lowercase());
    let galley = ui.painter().layout_no_wrap(title, mono(11.0), accent);
    let tr = Rect::from_min_size(
        pos2(rect.left() + 12.0, rect.top() - galley.size().y / 2.0),
        galley.size(),
    );
    ui.painter().rect_filled(tr, 0, c.bg);
    ui.painter().galley(tr.min, galley, accent);
    ui.allocate_rect(rect, Sense::hover());
    animating
}
