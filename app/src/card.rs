//! Profilkort i terminalstil: banneret tegnes med skyggetegn (░▒▓█) i
//! fargeovergang, effektene er ASCII-partikler, og avatarene er små
//! kvadratiske «sigiler» med emoji, initialer eller et opplastet bilde.
//!
//! Rammer rundt avataren og navnestiler kan animeres, men bare når musa er
//! over dem eller de ligger i et profilkort. Ellers tegnes ett stille bilde,
//! så appen bruker ingenting når det ikke skjer noe. Animasjon ber om
//! maks 20 bilder i sekundet.

use std::time::Duration;

use eframe::egui::{
    self, Color32, CornerRadius, Mesh, Pos2, Rect, Sense, Stroke, Vec2, pos2, text::LayoutJob, vec2,
};
use rust_chat::protocol::Card;

use crate::media;
use crate::theme::{self, alpha, mix, mono, p};

/// Lengste pause mellom bildene i en animasjon (20 bilder i sekundet).
const FRAME_GAP: Duration = Duration::from_millis(50);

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
        let raw = theme::hex(&self.card.accent).unwrap_or_else(|| theme::named(&self.color));
        // For mørke farger på mørkt (og lyse på lyst) løftes den til den er synlig.
        theme::readable_on(raw, p().panel, 3.0)
    }

    /// Den andre aksentfargen, hvis den er valgt.
    pub fn accent2(&self) -> Option<Color32> {
        theme::hex(&self.card.accent2)
    }
}

// ── Tegnehjelpere ──────────────────────────────────────────────────

/// Hvilken del av et bilde (`uv`) som fyller `dst` uten å strekke det: «cover».
fn cover_uv(src: Vec2, dst: Vec2) -> Rect {
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    if src.x <= 0.0 || src.y <= 0.0 || dst.x <= 0.0 || dst.y <= 0.0 {
        return full;
    }
    let (sa, da) = (src.x / src.y, dst.x / dst.y);
    if sa > da {
        let w = da / sa;
        Rect::from_min_max(pos2((1.0 - w) / 2.0, 0.0), pos2((1.0 + w) / 2.0, 1.0))
    } else {
        let h = sa / da;
        Rect::from_min_max(pos2(0.0, (1.0 - h) / 2.0), pos2(1.0, (1.0 + h) / 2.0))
    }
}

/// Tegner et bilde beskåret til `rect`.
fn draw_cover(painter: &egui::Painter, rect: Rect, img: &media::Frame) {
    painter.image(
        img.id,
        rect,
        cover_uv(img.size, rect.size()),
        Color32::WHITE,
    );
}

/// Punkter langs kanten av en avrundet firkant, med klokka fra øverst til venstre.
fn perimeter(rect: Rect, r: f32, step: f32) -> Vec<Pos2> {
    let r = r.min(rect.width() / 2.0).min(rect.height() / 2.0).max(0.5);
    let (l, t, rr, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut v = Vec::new();
    let edge = |v: &mut Vec<Pos2>, a: Pos2, b: Pos2| {
        let n = ((b - a).length() / step).ceil().max(1.0) as u32;
        for i in 0..n {
            v.push(a + (b - a) * (i as f32 / n as f32));
        }
    };
    let arc = |v: &mut Vec<Pos2>, c: Pos2, deg: f32| {
        for i in 0..4 {
            let a = (deg + i as f32 * 22.5).to_radians();
            v.push(c + vec2(a.cos(), a.sin()) * r);
        }
    };
    edge(&mut v, pos2(l + r, t), pos2(rr - r, t));
    arc(&mut v, pos2(rr - r, t + r), -90.0);
    edge(&mut v, pos2(rr, t + r), pos2(rr, b - r));
    arc(&mut v, pos2(rr - r, b - r), 0.0);
    edge(&mut v, pos2(rr - r, b), pos2(l + r, b));
    arc(&mut v, pos2(l + r, b - r), 90.0);
    edge(&mut v, pos2(l, b - r), pos2(l, t + r));
    arc(&mut v, pos2(l + r, t + r), 180.0);
    v
}

/// Et bånd langs en lukket sti, `inner` px innover og `outer` px utover, med
/// farge per punkt (får posisjonen og hvor langt rundt vi har kommet, 0..1).
fn ring(
    painter: &egui::Painter,
    pts: &[Pos2],
    inner: f32,
    outer: f32,
    color: impl Fn(Pos2, f32) -> Color32,
) {
    let n = pts.len();
    if n < 3 {
        return;
    }
    let mut cum = vec![0.0f32; n + 1];
    for i in 0..n {
        cum[i + 1] = cum[i] + (pts[(i + 1) % n] - pts[i]).length();
    }
    let total = cum[n].max(1.0);
    let mut m = Mesh::default();
    for i in 0..n {
        let tan = (pts[(i + 1) % n] - pts[(i + n - 1) % n]).normalized();
        let out = vec2(tan.y, -tan.x);
        let col = color(pts[i], cum[i] / total);
        m.colored_vertex(pts[i] - out * inner, col);
        m.colored_vertex(pts[i] + out * outer, col);
    }
    for i in 0..n {
        let j = (i + 1) % n;
        let (a, b, c, d) = (
            (2 * i) as u32,
            (2 * i + 1) as u32,
            (2 * j) as u32,
            (2 * j + 1) as u32,
        );
        m.add_triangle(a, b, c);
        m.add_triangle(b, d, c);
    }
    painter.add(m);
}

/// Ett strøk med skyggetegn i fargeovergang, til `LayoutJob`.
fn gradient_job(text: &str, from: Color32, to: Color32, size: f32) -> LayoutJob {
    let n = text.chars().count().max(2) - 1;
    let mut job = LayoutJob::default();
    for (i, ch) in text.chars().enumerate() {
        job.append(
            &ch.to_string(),
            0.0,
            egui::TextFormat {
                font_id: mono(size),
                color: mix(from, to, i as f32 / n as f32),
                ..Default::default()
            },
        );
    }
    job
}

// ── Navnestiler ────────────────────────────────────────────────────

/// Beveger navnestilen seg?
pub fn name_animates(style: &str) -> bool {
    matches!(style, "regnbue" | "bølge" | "glød")
}

/// Navnet som tekst med farge per bokstav. `t = None` gir et stille bilde.
/// Teksten er alltid uendret. Fargene løftes om nødvendig til de er lesbare
/// mot bakgrunnen, så de ikke forsvinner (eller lyser opp i det lyse temaet).
pub fn name_job(
    name: &str,
    style: &str,
    color: Color32,
    accent2: Option<Color32>,
    size: f32,
    t: Option<f32>,
) -> LayoutJob {
    let bg = p().panel;
    let n = name.chars().count().max(2) - 1;
    let second = accent2.unwrap_or_else(|| mix(color, Color32::WHITE, 0.55));
    let time = t.unwrap_or(0.0);
    let mut job = LayoutJob::default();
    for (i, ch) in name.chars().enumerate() {
        let f = i as f32 / n as f32;
        let col = match style {
            "overgang" => mix(color, second, f),
            "regnbue" => theme::hsv(f * 0.85 + time * 0.15, 0.6, 1.0),
            "glød" => mix(color, Color32::WHITE, 0.3),
            "bølge" => {
                let w = 0.5 + 0.5 * (i as f32 * 0.7 - time * 3.0).sin();
                mix(color, second, w)
            }
            _ => color,
        };
        job.append(
            &ch.to_string(),
            0.0,
            egui::TextFormat {
                font_id: mono(size),
                color: theme::readable_on(col, bg, 4.5),
                ..Default::default()
            },
        );
    }
    job
}

/// Tegner navnet med stil (og glød for «glød») ved `pos`. Gir plassen det tok.
#[allow(clippy::too_many_arguments)]
pub fn paint_name(
    painter: &egui::Painter,
    pos: Pos2,
    name: &str,
    style: &str,
    color: Color32,
    accent2: Option<Color32>,
    size: f32,
    t: Option<f32>,
) -> Rect {
    let galley = painter.layout_job(name_job(name, style, color, accent2, size, t));
    let rect = Rect::from_min_size(pos, galley.size());
    if style == "glød" {
        let pulse = 0.75 + 0.25 * (t.unwrap_or(0.0) * 2.2).sin();
        let glow = theme::readable_on(color, p().panel, 3.0);
        for (r, a) in [(2.4f32, 14.0f32), (1.3, 30.0)] {
            for k in 0..8 {
                let ang = k as f32 * std::f32::consts::FRAC_PI_4;
                painter.add(
                    egui::epaint::TextShape::new(
                        pos + vec2(ang.cos(), ang.sin()) * r,
                        galley.clone(),
                        glow,
                    )
                    .with_override_text_color(alpha(glow, (a * pulse) as u8)),
                );
            }
        }
    }
    painter.galley(pos, galley, color);
    rect
}

/// Navnet som en vanlig widget i en `Ui`.
pub fn name_label(
    ui: &mut egui::Ui,
    name: &str,
    style: &str,
    color: Color32,
    accent2: Option<Color32>,
    size: f32,
    t: Option<f32>,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_job(name_job(name, style, color, accent2, size, t));
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::hover());
    if ui.is_rect_visible(rect.expand(4.0)) {
        paint_name(ui.painter(), rect.min, name, style, color, accent2, size, t);
    }
    resp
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

/// Banneret fra kortet: bildet beskåret til rektangelet hvis det er lastet,
/// ellers skyggetegnene.
pub fn draw_banner_for(painter: &egui::Painter, rect: Rect, info: &CardInfo) {
    let img = (!info.card.banner_file.is_empty())
        .then(|| media::image(painter.ctx(), &info.card.banner_file))
        .flatten();
    match img {
        Some(img) => draw_cover(&painter.with_clip_rect(rect), rect, &img),
        None => draw_banner(painter, rect, &info.card.banner, info.accent()),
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

// ── Avatarrammer ───────────────────────────────────────────────────

/// Beveger rammen seg?
pub fn frame_animates(frame: &str) -> bool {
    matches!(frame, "puls" | "flamme" | "glitch" | "regnbue" | "radar")
}

/// Tegner en ramme rundt `rect`. Alt holder seg innenfor ca. 4 px utenfor.
/// `t = None` gir et stille bilde.
fn draw_frame(painter: &egui::Painter, rect: Rect, frame: &str, accent: Color32, t: Option<f32>) {
    let time = t.unwrap_or(0.0);
    let live = t.is_some();
    let size = rect.height();
    match frame {
        "puls" => {
            let ph = if live {
                0.5 + 0.5 * (time * 2.4).sin()
            } else {
                0.9
            };
            let a = |v: f32| (v * 255.0) as u8;
            let st = |w: f32, v: f32| Stroke::new(w, alpha(accent, a(v)));
            painter.rect_stroke(
                rect.expand(3.4),
                5,
                st(1.6, 0.14 * ph),
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                rect.expand(2.2),
                4,
                st(1.8, 0.28 * ph),
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                rect.expand(1.0),
                3,
                st(1.5, 0.5 + 0.5 * ph),
                egui::StrokeKind::Middle,
            );
        }
        "regnbue" => {
            let pts = perimeter(rect.expand(1.0), 3.0, 3.0);
            ring(painter, &pts, 1.0, 1.4, |_, f| {
                theme::hsv(f + time * 0.35, 0.85, 1.0)
            });
        }
        "radar" => {
            let ang = if live { time * 2.6 } else { 0.9 };
            let c = rect.center();
            let pts = perimeter(rect.expand(1.0), 3.0, 2.0);
            let bright = mix(accent, Color32::WHITE, 0.5);
            ring(painter, &pts, 0.8, 1.6, |pt, _| {
                let th = (pt.y - c.y).atan2(pt.x - c.x);
                let lag = (ang - th).rem_euclid(std::f32::consts::TAU);
                let k = (1.0 - lag / (std::f32::consts::TAU * 0.4))
                    .clamp(0.0, 1.0)
                    .powf(1.6);
                alpha(accent, 70).lerp_to_gamma(alpha(bright, 255), k)
            });
            // Selve streken: fra kanten og et stykke innover, med en prikk i enden.
            let dir = vec2(ang.cos(), ang.sin());
            let hit = size * 0.5 / dir.x.abs().max(dir.y.abs()).max(1e-3);
            painter.line_segment(
                [c + dir * hit * 0.55, c + dir * (hit + 2.0)],
                Stroke::new(1.2, alpha(bright, 220)),
            );
        }
        "glitch" => {
            let cyc = time % 1.7;
            let burst = live && cyc < 0.18;
            let seed = (time * 24.0) as u32;
            let d = if burst { 2.4 } else { 1.3 };
            let sign = if burst && rand01(seed, 1) > 0.5 {
                -1.0
            } else {
                1.0
            };
            let red = Color32::from_rgb(255, 40, 90);
            let cyan = Color32::from_rgb(0, 230, 255);
            let r = rect.expand(0.6);
            let sa = if live { 190 } else { 150 };
            painter.rect_stroke(
                r.translate(vec2(-d * sign, 0.0)),
                1,
                Stroke::new(1.5, alpha(red, sa)),
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                r.translate(vec2(d * sign, 0.0)),
                1,
                Stroke::new(1.5, alpha(cyan, sa)),
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                rect.expand(0.5),
                1,
                Stroke::new(1.0, Color32::from_white_alpha(210)),
                egui::StrokeKind::Middle,
            );
            // Hakk i bildet: små stenger som hopper ut til siden.
            let slices = if burst { 3 } else { 1 };
            for k in 0..slices {
                let y = rect.top() + rand01(if live { seed } else { 5 }, 10 + k) * (size - 3.0);
                let w = 2.0 + rand01(seed, 20 + k) * 2.0;
                let (x, col) = if (k + seed).is_multiple_of(2) {
                    (rect.right() + 0.5, cyan)
                } else {
                    (rect.left() - 0.5 - w, red)
                };
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, y), vec2(w, 2.0)),
                    0,
                    alpha(col, 230),
                );
            }
        }
        "flamme" => {
            let base = rect.expand(0.0);
            let pts = perimeter(base, 2.0, 1.0);
            let n = pts.len();
            ring(painter, &pts[..], 1.0, 0.4, |_, _| {
                Color32::from_rgb(255, 110, 20)
            });
            let count = ((n as f32 / 4.0).round() as usize).max(8);
            let mut m = Mesh::default();
            for i in 0..count {
                let idx = (i * n / count) % n;
                let (pa, pb) = (pts[idx], pts[(idx + 6) % n]);
                let tan = (pts[(idx + 7) % n] - pts[(idx + n - 1) % n]).normalized();
                let nrm = vec2(tan.y, -tan.x);
                // Flammene lener oppover; på undersiden blir de korte.
                let dir = (nrm * 0.75 + vec2(0.0, -0.65)).normalized();
                let side = 0.4 + 0.6 * (0.5 - nrm.y * 0.5);
                let fl = if live {
                    0.5 + 0.5 * (time * 9.0 + rand01(i as u32, 3) * 6.3 + i as f32 * 1.7).sin()
                } else {
                    0.3 + 0.7 * rand01(i as u32, 3)
                };
                let h = (2.4 + 1.8 * fl) * side;
                let mid = (pa + pb.to_vec2()) / 2.0;
                // Ytre flamme i rødoransje, indre i gult.
                for (w, hh, base, tip) in [
                    (
                        1.0,
                        1.0,
                        (255u8, 90u8, 10u8, 235u8),
                        (255u8, 140u8, 30u8, 110u8),
                    ),
                    (0.5, 0.62, (255, 210, 70, 240), (255, 250, 170, 170)),
                ]
                .into_iter()
                {
                    let v0 = m.vertices.len() as u32;
                    let c0 = Color32::from_rgba_unmultiplied(base.0, base.1, base.2, base.3);
                    let c1 = Color32::from_rgba_unmultiplied(tip.0, tip.1, tip.2, tip.3);
                    m.colored_vertex(mid + (pa - mid) * w, c0);
                    m.colored_vertex(mid + (pb - mid) * w, c0);
                    m.colored_vertex(mid + dir * h * hh, c1);
                    m.add_triangle(v0, v0 + 1, v0 + 2);
                }
            }
            painter.add(m);
            if live {
                // Gnister som stiger litt og slukner.
                for i in 0..(count / 3) {
                    let idx = (rand01(i as u32, 8) * n as f32) as usize % n;
                    let ph = (time * (0.9 + rand01(i as u32, 9)) + rand01(i as u32, 11)) % 1.0;
                    let tan = (pts[(idx + 1) % n] - pts[(idx + n - 1) % n]).normalized();
                    let nrm = vec2(tan.y, -tan.x);
                    let dir = (nrm * 0.5 + vec2(0.0, -0.9)).normalized();
                    let pos = pts[idx] + dir * (0.5 + ph * 3.2);
                    painter.circle_filled(
                        pos,
                        0.7,
                        Color32::from_rgba_unmultiplied(255, 200, 80, ((1.0 - ph) * 230.0) as u8),
                    );
                }
            }
        }
        "krone" => {
            let gold = Color32::from_rgb(255, 200, 40);
            let dark = Color32::from_rgb(150, 100, 0);
            painter.rect_stroke(
                rect.expand(0.5),
                2,
                Stroke::new(1.0, alpha(gold, 200)),
                egui::StrokeKind::Middle,
            );
            let cx = rect.center().x;
            let w = (size * 0.56).max(12.0);
            let yb = rect.top() + 2.5;
            let band = 1.0;
            let top = rect.top() - 4.5;
            let pts = [
                pos2(cx - w / 2.0, yb),
                pos2(cx - w / 2.0, top),
                pos2(cx - w / 4.0, yb - band - 0.5),
                pos2(cx, top - 0.0),
                pos2(cx + w / 4.0, yb - band - 0.5),
                pos2(cx + w / 2.0, top),
                pos2(cx + w / 2.0, yb),
            ];
            let mut m = Mesh::default();
            let mid = pos2(cx, yb);
            m.colored_vertex(mid, gold);
            for pt in pts {
                m.colored_vertex(pt, gold);
            }
            for i in 0..pts.len() as u32 - 1 {
                m.add_triangle(0, i + 1, i + 2);
            }
            painter.add(m);
            let mut outline = pts.to_vec();
            outline.push(pts[0]);
            painter.add(egui::Shape::line(outline, Stroke::new(0.8, dark)));
            if size >= 40.0 {
                for (x, col) in [
                    (cx - w / 2.0, Color32::from_rgb(255, 80, 90)),
                    (cx, Color32::from_rgb(90, 200, 255)),
                    (cx + w / 2.0, Color32::from_rgb(255, 80, 90)),
                ] {
                    painter.circle_filled(pos2(x, top + 1.5), 1.2, col);
                }
            }
        }
        _ => {}
    }
}

/// En kvadratisk «sigil»: tynn ramme i brukerens farge, emoji, initialer eller
/// bilde inni, og en liten firkant i hjørnet for pålogget. Med `animate` beveger rammen seg (maks 20 bilder i
/// sekundet). Gir `true` når den ber om nye bilder.
pub fn draw_avatar_with(
    painter: &egui::Painter,
    rect: Rect,
    info: &CardInfo,
    online: Option<bool>,
    animate: bool,
) -> bool {
    let accent = info.accent();
    let c = p();
    let frame = info.card.frame.as_str();
    let img = (!info.card.avatar_file.is_empty())
        .then(|| media::image(painter.ctx(), &info.card.avatar_file))
        .flatten();
    painter.rect_filled(rect, CornerRadius::same(2), theme::mix(c.bg, accent, 0.16));
    if let Some(img) = &img {
        draw_cover(painter, rect, img);
    } else {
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
    }
    if frame.is_empty() || frame == "ingen" {
        painter.rect_stroke(
            rect,
            CornerRadius::same(2),
            Stroke::new(1.0, theme::mix(c.bg, accent, 0.8)),
            egui::StrokeKind::Inside,
        );
    }
    let moving = animate && frame_animates(frame);
    let t = moving.then(|| (painter.ctx().input(|i| i.time) % 3600.0) as f32);
    draw_frame(painter, rect, frame, accent, t);
    let moving = moving && focused(painter.ctx());
    if moving {
        painter.ctx().request_repaint_after(FRAME_GAP);
    }
    if let Some(online) = online {
        let s = (rect.height() * 0.28).max(6.0);
        let dot = Rect::from_min_size(rect.right_bottom() - vec2(s * 0.7, s * 0.7), Vec2::splat(s));
        painter.rect_filled(dot.expand(1.5), 1, c.bg);
        painter.rect_filled(dot, 1, if online { c.ok } else { c.faint });
    }
    moving
}

/// Står vinduet i bakgrunnen, hviler animasjonene (som animerte bilder), så
/// appen ikke bruker strøm: de flytter seg bare når noe annet tegner på nytt.
fn focused(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused)
}

/// Avatar som klikkbar widget. Rammen beveger seg mens musa er over.
pub fn avatar(
    ui: &mut egui::Ui,
    size: f32,
    info: &CardInfo,
    online: Option<bool>,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect.expand(4.0)) {
        draw_avatar_with(ui.painter(), rect, info, online, response.hovered());
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// En rute i redigeringen som viser en avatarramme. Rammen beveger seg mens
/// musa er over eller ruten er valgt. Rommet rundt gir plass til rammen.
pub fn frame_tile(
    ui: &mut egui::Ui,
    info: &CardInfo,
    label: &str,
    selected: bool,
) -> egui::Response {
    let c = p();
    let (rect, resp) = ui.allocate_exact_size(vec2(54.0, 66.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 2, c.select);
        ui.painter().rect_stroke(
            rect,
            2,
            Stroke::new(1.0, c.accent),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter().rect_stroke(
            rect,
            2,
            Stroke::new(1.0, c.line_hi),
            egui::StrokeKind::Inside,
        );
    }
    let av = Rect::from_center_size(rect.center_top() + vec2(0.0, 28.0), Vec2::splat(34.0));
    draw_avatar_with(ui.painter(), av, info, None, selected || resp.hovered());
    ui.painter().text(
        pos2(rect.center().x, rect.bottom() - 8.0),
        egui::Align2::CENTER_CENTER,
        label,
        mono(11.0),
        if selected { c.accent } else { c.dim },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// En rute i redigeringen som viser en navnestil på `name`.
pub fn name_tile(
    ui: &mut egui::Ui,
    name: &str,
    style: &str,
    info: &CardInfo,
    selected: bool,
) -> egui::Response {
    let c = p();
    let (rect, resp) = ui.allocate_exact_size(vec2(77.0, 44.0), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 2, c.select);
        ui.painter().rect_stroke(
            rect,
            2,
            Stroke::new(1.0, c.accent),
            egui::StrokeKind::Inside,
        );
    } else if resp.hovered() {
        ui.painter().rect_stroke(
            rect,
            2,
            Stroke::new(1.0, c.line_hi),
            egui::StrokeKind::Inside,
        );
    }
    let moving = (selected || resp.hovered()) && name_animates(style);
    let t = moving.then(|| (ui.input(|i| i.time) % 3600.0) as f32);
    let galley = ui.painter().layout_job(name_job(
        name,
        style,
        info.accent(),
        info.accent2(),
        15.0,
        t,
    ));
    let pos = pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 6.0);
    paint_name(
        ui.painter(),
        pos,
        name,
        style,
        info.accent(),
        info.accent2(),
        15.0,
        t,
    );
    if moving && focused(ui.ctx()) {
        ui.ctx().request_repaint_after(FRAME_GAP);
    }
    ui.painter().text(
        pos2(rect.center().x, rect.bottom() - 9.0),
        egui::Align2::CENTER_CENTER,
        if style.is_empty() { "ingen" } else { style },
        mono(11.0),
        if selected { c.accent } else { c.dim },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Hele profilkortet, som en «mappe» i terminalen. Returnerer `true` hvis det
/// trenger nye bilder.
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
    draw_banner_for(ui.painter(), banner, info);
    let mut animating = draw_effect(ui.painter(), banner, &info.card.effect, t);
    let accent2 = info.accent2();
    let edge = accent2.map_or(accent, |a2| mix(accent, a2, 0.5));

    // Avataren henger over kanten av banneret.
    let av = Rect::from_min_size(
        pos2(top.x + pad, top.y + banner_h - 30.0),
        Vec2::splat(64.0),
    );
    ui.painter().rect_filled(av.expand(4.0), 3, c.panel);
    animating |= draw_avatar_with(ui.painter(), av, info, Some(info.online), true);

    let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
        pos2(top.x + pad, top.y + banner_h + 40.0),
        vec2(width - pad * 2.0, 1000.0),
    )));
    inner.spacing_mut().item_spacing.y = 3.0;
    let style = info.card.name_style.as_str();
    animating |= name_animates(style);
    name_label(
        &mut inner,
        &info.name.to_uppercase(),
        style,
        accent,
        accent2,
        20.0,
        Some(t),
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
    match accent2 {
        Some(a2) => {
            // Kanten går over fra aksent til aksent 2, på skrå over kortet.
            let pts = perimeter(rect, 4.0, 6.0);
            ring(ui.painter(), &pts, 1.0, 0.0, |pt, _| {
                let f = ((pt.x - rect.left()) / rect.width() + (pt.y - rect.top()) / rect.height())
                    / 2.0;
                mix(c.bg, mix(accent, a2, f), 0.7)
            });
        }
        None => {
            ui.painter().rect_stroke(
                rect,
                4,
                Stroke::new(1.0, theme::mix(c.bg, accent, 0.7)),
                egui::StrokeKind::Inside,
            );
        }
    }
    theme::glow(ui.painter(), rect, edge);
    // Tittel i rammen.
    let title = format!(" PROFIL // {} ", info.name.to_lowercase());
    let galley = ui.painter().layout_job(gradient_job(
        &title,
        accent,
        accent2.unwrap_or(accent),
        11.0,
    ));
    let tr = Rect::from_min_size(
        pos2(rect.left() + 12.0, rect.top() - galley.size().y / 2.0),
        galley.size(),
    );
    ui.painter().rect_filled(tr, 0, c.bg);
    ui.painter().galley(tr.min, galley, accent);
    ui.allocate_rect(rect, Sense::hover());
    animating && focused(ui.ctx())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animations_rest_in_the_background() {
        let ctx = egui::Context::default();
        theme::fonts(&ctx);
        let info = CardInfo {
            card: Card {
                effect: "snø".into(),
                frame: "ild".into(),
                ..Default::default()
            },
            ..CardInfo::guest("Kari", "cyan")
        };
        for focused in [true, false] {
            let mut asks = false;
            for _ in 0..3 {
                let raw = egui::RawInput {
                    focused,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| asks = draw_card(ui, &info, 300.0));
                out.textures_delta.clear();
            }
            assert_eq!(asks, focused);
        }
    }
}
