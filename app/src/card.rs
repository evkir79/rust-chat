//! Profilkort og avatarer: bannere med fargeovergang, animerte effekter og
//! en avatar med pålogget-prikk. Alt tegnes direkte med egui sin `Painter`.

use std::f32::consts::TAU;

use eframe::egui::{self, Align2, Color32, FontId, Mesh, Pos2, Rect, Stroke, Vec2, pos2, vec2};
use rust_chat::protocol::Card;

use crate::theme;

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
            c(255, 153, 102),
            c(120, 40, 120),
            c(255, 120, 80),
        ],
        "hav" => [
            c(0, 92, 151),
            c(54, 55, 149),
            c(0, 180, 200),
            c(20, 110, 170),
        ],
        "skog" => [
            c(19, 78, 52),
            c(52, 120, 60),
            c(10, 50, 30),
            c(120, 170, 80),
        ],
        "neon" => [
            c(255, 0, 153),
            c(0, 255, 240),
            c(120, 0, 255),
            c(255, 60, 200),
        ],
        "galakse" => [c(20, 10, 50), c(90, 30, 140), c(40, 20, 90), c(10, 5, 30)],
        "lava" => [c(255, 70, 0), c(140, 0, 20), c(255, 170, 0), c(200, 30, 0)],
        "is" => [
            c(225, 245, 255),
            c(140, 200, 240),
            c(170, 220, 255),
            c(90, 150, 220),
        ],
        "natt" => [c(15, 20, 40), c(35, 45, 80), c(5, 8, 20), c(25, 30, 60)],
        "fersken" => [
            c(255, 200, 170),
            c(255, 150, 170),
            c(255, 220, 190),
            c(250, 170, 140),
        ],
        _ => {
            // «ren» og standard: aksentfargen med litt dybde.
            let dark = theme::mix(accent, Color32::BLACK, 0.35);
            [
                accent,
                theme::mix(accent, Color32::WHITE, 0.12),
                dark,
                accent,
            ]
        }
    }
}

/// Farge på et punkt i rektangelet, blandet mellom de fire hjørnene.
fn bilinear(rect: Rect, colors: &[Color32; 4], p: Pos2) -> Color32 {
    let tx = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    let ty = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
    let top = theme::mix(colors[0], colors[1], tx);
    let bottom = theme::mix(colors[2], colors[3], tx);
    theme::mix(top, bottom, ty)
}

/// Et rektangel med fargeovergang og avrundede hjørner (`top` øverst, `bottom` nederst).
/// Formen er konveks, så den kan fylles som en vifte av trekanter fra midten.
pub fn gradient_rect(
    painter: &egui::Painter,
    rect: Rect,
    top: f32,
    bottom: f32,
    colors: [Color32; 4],
) {
    let mut points = Vec::new();
    let corner = |points: &mut Vec<Pos2>, center: Pos2, r: f32, start: f32| {
        if r <= 0.0 {
            points.push(center);
            return;
        }
        for i in 0..=8 {
            let a = start + i as f32 / 8.0 * TAU / 4.0;
            points.push(center + vec2(a.cos(), a.sin()) * r);
        }
    };
    let (l, r, t, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
    // Med klokka fra øverst til venstre (y peker nedover i egui).
    corner(&mut points, pos2(l + top, t + top), top, TAU / 2.0);
    corner(&mut points, pos2(r - top, t + top), top, TAU * 3.0 / 4.0);
    corner(&mut points, pos2(r - bottom, b - bottom), bottom, 0.0);
    corner(&mut points, pos2(l + bottom, b - bottom), bottom, TAU / 4.0);

    let mut mesh = Mesh::default();
    let center = rect.center();
    mesh.colored_vertex(center, bilinear(rect, &colors, center));
    for p in &points {
        mesh.colored_vertex(*p, bilinear(rect, &colors, *p));
    }
    let n = points.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(mesh);
}

/// Et fast pseudotilfeldig tall i 0..1 for partikkel `i`, så effektene ser
/// tilfeldige ut, men er like fra bilde til bilde.
fn rand01(i: u32, salt: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

/// Tegner en animert effekt inni `rect`. Returnerer `true` hvis den trenger nye bilder.
pub fn draw_effect(painter: &egui::Painter, rect: Rect, effect: &str, t: f32) -> bool {
    let p = painter.with_clip_rect(rect);
    let at = |fx: f32, fy: f32| {
        pos2(
            rect.left() + fx * rect.width(),
            rect.top() + fy * rect.height(),
        )
    };
    match effect {
        "stjerner" => {
            for i in 0..34 {
                let pos = at(rand01(i, 1), rand01(i, 2));
                let tw = 0.5 + 0.5 * (t * (1.0 + rand01(i, 3) * 2.5) + rand01(i, 4) * TAU).sin();
                let size = 0.6 + rand01(i, 5) * 1.6;
                let c = Color32::from_white_alpha((tw * 230.0) as u8);
                p.circle_filled(pos, size, c);
                if size > 1.7 && tw > 0.8 {
                    let s = Stroke::new(1.0, Color32::from_white_alpha(((tw - 0.8) * 600.0) as u8));
                    p.line_segment([pos - vec2(4.0, 0.0), pos + vec2(4.0, 0.0)], s);
                    p.line_segment([pos - vec2(0.0, 4.0), pos + vec2(0.0, 4.0)], s);
                }
            }
        }
        "bobler" => {
            for i in 0..16 {
                let speed = 0.08 + rand01(i, 1) * 0.12;
                let fy = 1.15 - ((t * speed + rand01(i, 2)) % 1.0) * 1.3;
                let fx = rand01(i, 3) + 0.03 * (t * 1.5 + i as f32).sin();
                let r = 3.0 + rand01(i, 4) * 7.0;
                let alpha = (fy.clamp(0.0, 1.0) * 160.0) as u8;
                let pos = at(fx, fy);
                p.circle_stroke(pos, r, Stroke::new(1.2, Color32::from_white_alpha(alpha)));
                p.circle_filled(
                    pos - vec2(r * 0.35, r * 0.35),
                    r * 0.22,
                    Color32::from_white_alpha(alpha),
                );
            }
        }
        "snø" => {
            for i in 0..45 {
                let speed = 0.10 + rand01(i, 1) * 0.15;
                let fy = ((t * speed + rand01(i, 2)) % 1.0) * 1.1 - 0.05;
                let fx = rand01(i, 3) + 0.04 * (t * 0.8 + rand01(i, 4) * TAU).sin();
                let r = 0.8 + rand01(i, 5) * 1.8;
                p.circle_filled(at(fx, fy), r, Color32::from_white_alpha(210));
            }
        }
        "konfetti" => {
            let colors = [
                Color32::from_rgb(255, 89, 94),
                Color32::from_rgb(255, 202, 58),
                Color32::from_rgb(138, 201, 38),
                Color32::from_rgb(25, 130, 196),
                Color32::from_rgb(106, 76, 147),
                Color32::WHITE,
            ];
            for i in 0..40 {
                let speed = 0.12 + rand01(i, 1) * 0.18;
                let fy = ((t * speed + rand01(i, 2)) % 1.0) * 1.2 - 0.1;
                let fx = rand01(i, 3) + 0.05 * (t * 2.0 + i as f32).sin();
                let spin = (t * (2.0 + rand01(i, 4) * 4.0) + i as f32).sin();
                let size = vec2(5.0 * spin.abs().max(0.15), 3.0);
                let c = colors[i as usize % colors.len()];
                p.rect_filled(Rect::from_center_size(at(fx, fy), size), 1, c);
            }
        }
        _ => return false,
    }
    true
}

/// Teksten i en avatar: valgt emoji, ellers forbokstaven.
pub fn avatar_text(info: &CardInfo) -> String {
    if !info.card.avatar.is_empty() {
        return info.card.avatar.clone();
    }
    info.name
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// Tegner en rund avatar. `ring` er fargen bak (for kant og pålogget-prikk).
pub fn draw_avatar(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    info: &CardInfo,
    online: Option<bool>,
    ring: Color32,
) {
    let accent = info.accent();
    if !info.card.banner.is_empty() {
        let colors = banner_colors(&info.card.banner, accent);
        let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
        gradient_rect(painter, rect, radius, radius, colors);
    } else {
        painter.circle_filled(center, radius, theme::mix(accent, theme::MAIN, 0.15));
    }
    let text = avatar_text(info);
    let emoji =
        !info.card.avatar.is_empty() && !info.card.avatar.chars().all(char::is_alphanumeric);
    let size = if emoji { radius * 1.05 } else { radius * 0.95 };
    painter.text(
        center,
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(size),
        Color32::WHITE,
    );
    if let Some(online) = online {
        let r = (radius * 0.32).max(4.5);
        let dot = center + vec2(radius * 0.72, radius * 0.72);
        painter.circle_filled(dot, r + 2.5, ring);
        if online {
            painter.circle_filled(dot, r, theme::ONLINE);
        } else {
            painter.circle_filled(dot, r, theme::FAINT);
            painter.circle_filled(dot, r * 0.45, ring);
        }
    }
}

/// Avatar som widget, klikkbar.
pub fn avatar(
    ui: &mut egui::Ui,
    radius: f32,
    info: &CardInfo,
    online: Option<bool>,
    ring: Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(radius * 2.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        draw_avatar(ui.painter(), rect.center(), radius, info, online, ring);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Det fulle profilkortet. Returnerer `true` hvis det animeres.
pub fn draw_card(ui: &mut egui::Ui, info: &CardInfo, width: f32) -> bool {
    let accent = info.accent();
    let bg = theme::mix(theme::RAIL, accent, 0.10);
    let t = ui.input(|i| i.time) as f32;
    let banner_h = 110.0;
    let radius = 40.0;
    let mut animating = false;

    egui::Frame::NONE
        .fill(bg)
        .corner_radius(14)
        .stroke(Stroke::new(1.5, theme::mix(accent, bg, 0.55)))
        .show(ui, |ui| {
            ui.set_width(width);
            let top = ui.max_rect().min;
            let banner = Rect::from_min_size(top, vec2(width, banner_h));
            let painter = ui.painter().clone();
            gradient_rect(
                &painter,
                banner,
                14.0,
                0.0,
                banner_colors(&info.card.banner, accent),
            );
            animating = draw_effect(&painter, banner, &info.card.effect, t);
            // Avataren stikker ned fra banneret.
            let center = pos2(top.x + 22.0 + radius, top.y + banner_h);
            painter.circle_filled(center, radius + 6.0, bg);
            draw_avatar(&painter, center, radius, info, Some(info.online), bg);
            ui.add_space(banner_h + radius + 10.0);

            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: 18,
                    right: 18,
                    top: 0,
                    bottom: 16,
                })
                .show(ui, |ui| {
                    ui.set_width(width - 36.0);
                    ui.label(
                        egui::RichText::new(&info.name)
                            .size(22.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    if !info.card.status.is_empty() {
                        ui.label(egui::RichText::new(&info.card.status).color(theme::MUTED));
                    }
                    ui.add_space(6.0);
                    egui::Frame::NONE
                        .fill(theme::mix(bg, Color32::BLACK, 0.35))
                        .corner_radius(10)
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(width - 60.0);
                            ui.label(
                                egui::RichText::new("OM MEG")
                                    .small()
                                    .strong()
                                    .color(theme::MUTED),
                            );
                            if info.card.bio.is_empty() {
                                ui.label(
                                    egui::RichText::new("Ingen bio ennå.")
                                        .italics()
                                        .color(theme::FAINT),
                                );
                            } else {
                                ui.label(&info.card.bio);
                            }
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("KONTO")
                                    .small()
                                    .strong()
                                    .color(theme::MUTED),
                            );
                            let (text, color) = match (info.registered, info.online) {
                                (true, true) => ("Registrert · pålogget", theme::ONLINE),
                                (true, false) => ("Registrert · frakoblet", theme::MUTED),
                                (false, _) => ("Gjest", theme::MUTED),
                            };
                            ui.label(egui::RichText::new(text).color(color));
                        });
                });
        });
    animating
}
