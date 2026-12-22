//! «Terminal-noir»: fosfortekst på nesten svart, skrivemaskinfont overalt,
//! rammer med tittelen bygd inn i kanten, og svake CRT-skannlinjer.
//!
//! Fargene ligger i en [`Palette`] som kan byttes mens appen kjører
//! (rav, grønn, is, lilla, rosa, rød, hvit, papir eller «egen» fra en hex-farge),
//! så alle farger hentes med [`p()`]. «papir» er et lyst tema.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Stroke, Visuals, pos2, vec2,
};

#[derive(Clone, Copy)]
pub struct Palette {
    pub name: &'static str,
    /// Bakgrunnen bak alt.
    pub bg: Color32,
    /// Flaten inni panelene.
    pub panel: Color32,
    /// Rammer og skillelinjer.
    pub line: Color32,
    /// Rammen rundt det som har fokus.
    pub line_hi: Color32,
    pub text: Color32,
    /// Brødtekst som er mindre viktig: minst 4,5:1 mot bakgrunnen.
    pub dim: Color32,
    /// Hjelpetekst og klokkeslett: minst 3:1.
    pub faint: Color32,
    /// Fosforfargen: overskrifter, markør, valgt.
    pub accent: Color32,
    /// Varm kontrast (logoens oransje).
    pub hot: Color32,
    pub ok: Color32,
    pub err: Color32,
    /// Bakgrunnen bak valgte linjer og nevninger.
    pub select: Color32,
}

const fn rgb(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const PALETTES: [Palette; 8] = [
    Palette {
        name: "rav",
        bg: rgb(0x0a0806),
        panel: rgb(0x100d09),
        line: rgb(0x3a2c1c),
        line_hi: rgb(0x8a6433),
        text: rgb(0xf2dcb0),
        dim: rgb(0xa88a60),
        faint: rgb(0x7f6849),
        accent: rgb(0xffb000),
        hot: rgb(0xf77648),
        ok: rgb(0x9be37a),
        err: rgb(0xff5c4d),
        select: rgb(0x2a1e0f),
    },
    Palette {
        name: "grønn",
        bg: rgb(0x050906),
        panel: rgb(0x08100a),
        line: rgb(0x1b3321),
        line_hi: rgb(0x3e8a50),
        text: rgb(0xc6f5cf),
        dim: rgb(0x77aa82),
        faint: rgb(0x4e7457),
        accent: rgb(0x39ff6a),
        hot: rgb(0xc8ff3c),
        ok: rgb(0x39ff6a),
        err: rgb(0xff5c4d),
        select: rgb(0x0e2414),
    },
    Palette {
        name: "is",
        bg: rgb(0x05080c),
        panel: rgb(0x090e14),
        line: rgb(0x1a2b3c),
        line_hi: rgb(0x3f78a3),
        text: rgb(0xd4ecff),
        dim: rgb(0x80a0ba),
        faint: rgb(0x526c83),
        accent: rgb(0x5fd7ff),
        hot: rgb(0xb18cff),
        ok: rgb(0x7dffd2),
        err: rgb(0xff6b7d),
        select: rgb(0x0d1f30),
    },
    Palette {
        name: "lilla",
        bg: rgb(0x0a0710),
        panel: rgb(0x0f0b16),
        line: rgb(0x2e2142),
        line_hi: rgb(0x7a55a8),
        text: rgb(0xe9dcff),
        dim: rgb(0xa08cc4),
        faint: rgb(0x716091),
        accent: rgb(0xc07cff),
        hot: rgb(0xff7ac8),
        ok: rgb(0x8fe3a0),
        err: rgb(0xff5c6c),
        select: rgb(0x1e1430),
    },
    Palette {
        name: "rosa",
        bg: rgb(0x0d0609),
        panel: rgb(0x140a0f),
        line: rgb(0x3d1f2c),
        line_hi: rgb(0xa0456a),
        text: rgb(0xffdce9),
        dim: rgb(0xc48aa2),
        faint: rgb(0x8a5b70),
        accent: rgb(0xff7eb6),
        hot: rgb(0xffc27a),
        ok: rgb(0x9be3a8),
        err: rgb(0xff5c5c),
        select: rgb(0x2a1019),
    },
    Palette {
        name: "rød",
        bg: rgb(0x0b0505),
        panel: rgb(0x120808),
        line: rgb(0x3a1a1a),
        line_hi: rgb(0x9a3a3a),
        text: rgb(0xffd9d2),
        dim: rgb(0xc08880),
        faint: rgb(0x8c5c57),
        accent: rgb(0xff4d4d),
        hot: rgb(0xffa94d),
        ok: rgb(0x8fe08a),
        err: rgb(0xff8a8a),
        select: rgb(0x2a0f0f),
    },
    Palette {
        name: "hvit",
        bg: rgb(0x080808),
        panel: rgb(0x0e0e0e),
        line: rgb(0x2c2c2c),
        line_hi: rgb(0x7a7a7a),
        text: rgb(0xececec),
        dim: rgb(0x9a9a9a),
        faint: rgb(0x696969),
        accent: rgb(0xffffff),
        hot: rgb(0xffb86b),
        ok: rgb(0x9be37a),
        err: rgb(0xff5c4d),
        select: rgb(0x1c1c1c),
    },
    // Lyst tema: mørk blekkfarge på papir.
    Palette {
        name: "papir",
        bg: rgb(0xf3eddf),
        panel: rgb(0xfaf6ec),
        line: rgb(0xd6ccb4),
        line_hi: rgb(0x9a8a68),
        text: rgb(0x2b2418),
        dim: rgb(0x6a5c44),
        faint: rgb(0x877a62),
        accent: rgb(0x9a4a00),
        hot: rgb(0xb23a12),
        ok: rgb(0x2b6b2e),
        err: rgb(0xb3261e),
        select: rgb(0xe8dfc8),
    },
];

/// Gjeldende palett og den siste egenlagde («egen»). En egenlaget palett
/// lekkes (noen titalls byte) hver gang den byttes, så `p()` kan gi `'static`.
struct State {
    cur: &'static Palette,
    custom: Option<(&'static Palette, Color32)>,
}

static STATE: Mutex<State> = Mutex::new(State {
    cur: &PALETTES[0],
    custom: None,
});
static CRT: AtomicBool = AtomicBool::new(true);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Fargene som gjelder nå.
pub fn p() -> &'static Palette {
    state().cur
}

/// Velger palett etter navn (`rav`, `papir` …, `egen` for den siste egenlagde)
/// eller `#rrggbb` (lager «egen» av fargen). Gir `false` hvis det ikke passer.
pub fn set_palette(name: &str) -> bool {
    let name = name.trim();
    let mut st = state();
    if let Some(pal) = PALETTES.iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
        st.cur = pal;
        return true;
    }
    if name.eq_ignore_ascii_case("egen")
        && let Some((pal, _)) = st.custom
    {
        st.cur = pal;
        return true;
    }
    if let Some(col) = hex(name) {
        let pal: &'static Palette = Box::leak(Box::new(custom_palette(col)));
        st.custom = Some((pal, col));
        st.cur = pal;
        return true;
    }
    false
}

/// Det som lagres som innstilling for gjeldende palett: navnet, eller
/// `#rrggbb` for en egenlaget.
pub fn setting_value() -> String {
    let st = state();
    match st.custom {
        Some((pal, seed)) if std::ptr::eq(pal, st.cur) => to_hex(seed),
        _ => st.cur.name.to_string(),
    }
}

/// Neste palett i rekken (for en knapp som blar): de faste, og «egen» hvis
/// en slik er laget. Gir navnet eller `#rrggbb`.
pub fn next_palette_name() -> String {
    let st = state();
    let mut names: Vec<&str> = PALETTES.iter().map(|p| p.name).collect();
    if st.custom.is_some() {
        names.push("egen");
    }
    let i = names.iter().position(|n| *n == st.cur.name).unwrap_or(0);
    names[(i + 1) % names.len()].to_string()
}

/// Skyggen bak vinduer over chatten.
pub fn backdrop() -> Color32 {
    Color32::from_black_alpha(if is_light() { 70 } else { 160 })
}

/// Er gjeldende palett lys (papir)?
pub fn is_light() -> bool {
    luminance(p().bg) > 0.4
}

pub fn crt() -> bool {
    CRT.load(Ordering::Relaxed)
}

pub fn set_crt(on: bool) {
    CRT.store(on, Ordering::Relaxed);
}

/// Fargen til et fargenavn fra serveren (`blå`, `rosa` …).
pub fn named(name: &str) -> Color32 {
    let col = rust_chat::color_rgb(name).map_or(p().dim, |[r, g, b]| Color32::from_rgb(r, g, b));
    readable_on(col, p().bg, 4.5)
}

/// `#rrggbb` til farge.
pub fn hex(s: &str) -> Option<Color32> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(rgb(v))
}

pub fn to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// Blander to farger: `t = 0` gir `a`, `t = 1` gir `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Relativ luminans etter WCAG (0 = svart, 1 = hvitt).
pub fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// Kontrastforholdet mellom to farger etter WCAG (1..21).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Flytter `c` mot hvitt (mørk bakgrunn) eller svart (lys) til det er lesbart
/// mot `bg`, med minst `min` i kontrast.
pub fn readable_on(c: Color32, bg: Color32, min: f32) -> Color32 {
    let target = if luminance(bg) > 0.4 {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    let mut out = c;
    for i in 1..=20 {
        if contrast(out, bg) >= min {
            break;
        }
        out = mix(c, target, i as f32 * 0.05);
    }
    out
}

/// HSV (alle 0..1, `h` går rundt) til farge.
pub fn hsv(h: f32, s: f32, v: f32) -> Color32 {
    let h = h.rem_euclid(1.0) * 6.0;
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let f = h - h.floor();
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match h as u32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    Color32::from_rgb(
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    )
}

/// HSL (alle 0..1) til farge.
pub fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let v = l + s * l.min(1.0 - l);
    let sv = if v <= 0.0 { 0.0 } else { 2.0 * (1.0 - l / v) };
    hsv(h, sv, v)
}

/// Fargetone (0..1), metning og lyshet (HSL) til en farge.
pub fn to_hsl(c: Color32) -> (f32, f32, f32) {
    let (r, g, b) = (
        c.r() as f32 / 255.0,
        c.g() as f32 / 255.0,
        c.b() as f32 / 255.0,
    );
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    let l = (mx + mn) / 2.0;
    let d = mx - mn;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if mx == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

/// Lager en mørk palett ut fra én farge (`/fosfor #hex`).
fn custom_palette(seed: Color32) -> Palette {
    let (h, s, l) = to_hsl(seed);
    // Nesten grå farger gir en grå palett i stedet for et tilfeldig fargestikk.
    let tint = if s < 0.08 { 0.0 } else { s.clamp(0.35, 1.0) };
    let bg = hsl(h, tint * 0.45, 0.035);
    let accent = readable_on(hsl(h, tint, l.clamp(0.6, 0.75)), bg, 4.5);
    let select = hsl(h, tint * 0.5, 0.11);
    Palette {
        name: "egen",
        bg,
        panel: hsl(h, tint * 0.42, 0.06),
        line: hsl(h, tint * 0.4, 0.16),
        line_hi: hsl(h, tint * 0.45, 0.38),
        text: hsl(h, tint * 0.6, 0.9),
        dim: readable_on(hsl(h, tint * 0.35, 0.62), select, 4.5),
        // Hjelpetekst og klokkeslett må kunne leses.
        faint: readable_on(hsl(h, tint * 0.25, 0.36), select, 3.1),
        accent,
        hot: readable_on(hsl(h + 0.45, 0.9, 0.65), bg, 4.5),
        ok: rgb(0x8fe3a0),
        err: rgb(0xff5c5c),
        select,
    }
}

/// Skrivemaskinfonten i en gitt størrelse.
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Setter egui-stilen etter gjeldende palett. Kalles på nytt når paletten byttes.
pub fn apply(ctx: &egui::Context) {
    let c = p();
    let mut v = if is_light() {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    v.panel_fill = c.bg;
    v.window_fill = c.panel;
    v.extreme_bg_color = c.bg;
    v.faint_bg_color = c.panel;
    v.override_text_color = Some(c.text);
    v.hyperlink_color = c.accent;
    v.error_fg_color = c.err;
    v.warn_fg_color = c.hot;
    v.selection.bg_fill = alpha(c.accent, 70);
    v.selection.stroke = Stroke::new(1.0, c.accent);
    v.window_corner_radius = CornerRadius::same(3);
    v.window_stroke = Stroke::new(1.0, c.line_hi);
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    v.menu_corner_radius = CornerRadius::same(2);
    // Blokkmarkør som blinker, som i en terminal.
    v.text_cursor.stroke = Stroke::new(8.0, alpha(c.accent, 200));
    v.text_cursor.blink = true;
    let r = CornerRadius::same(2);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
        w.expansion = 0.0;
        w.fg_stroke = Stroke::new(1.0, c.text);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c.line);
    v.widgets.inactive.weak_bg_fill = c.panel;
    v.widgets.inactive.bg_fill = c.panel;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, c.line);
    v.widgets.hovered.weak_bg_fill = c.select;
    v.widgets.hovered.bg_fill = c.select;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, c.accent);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, c.accent);
    v.widgets.active.weak_bg_fill = alpha(c.accent, 60);
    v.widgets.active.bg_fill = alpha(c.accent, 60);
    v.widgets.active.bg_stroke = Stroke::new(1.0, c.accent);
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 4.0);
        s.spacing.button_padding = vec2(10.0, 4.0);
        s.spacing.scroll.bar_width = 4.0;
        s.spacing.scroll.floating = true;
        s.interaction.selectable_labels = false;
        use egui::TextStyle;
        s.text_styles = [
            (TextStyle::Small, mono(11.0)),
            (TextStyle::Body, mono(13.5)),
            (TextStyle::Button, mono(13.0)),
            (TextStyle::Heading, mono(18.0)),
            (TextStyle::Monospace, mono(13.5)),
        ]
        .into();
    });
}

/// Skrivemaskinfont overalt. egui sin innebygde Hack har strektegn og
/// skyggeblokker (░▒▓█); emoji-skriftene står igjen som reserve.
pub fn fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut prop = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    for f in fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default()
    {
        if !prop.contains(&f) {
            prop.push(f);
        }
    }
    fonts.families.insert(FontFamily::Proportional, prop);
    ctx.set_fonts(fonts);
}

// ── Tegnehjelpere ──────────────────────────────────────────────────

/// En ramme som i terminalen: tynn kant med `title` bygd inn øverst til venstre
/// og `right` øverst til høyre, f.eks. `╭─ #lobby ───── 3 her ─╮`.
pub fn frame_title(painter: &egui::Painter, rect: Rect, title: &str, right: &str, focused: bool) {
    frame_title_on(painter, rect, title, right, focused, p().bg);
}

/// Som [`frame_title`], for rammer på en annen flate enn bakgrunnen (vinduene).
pub fn frame_title_on(
    painter: &egui::Painter,
    rect: Rect,
    title: &str,
    right: &str,
    focused: bool,
    under: Color32,
) {
    let c = p();
    let stroke = Stroke::new(1.0, if focused { c.line_hi } else { c.line });
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        stroke,
        egui::StrokeKind::Inside,
    );
    let label = |text: &str, x: f32, left: bool, color: Color32| {
        if text.is_empty() {
            return;
        }
        let galley = painter.layout_no_wrap(format!(" {text} "), mono(12.0), color);
        let size = galley.size();
        let x = if left { x } else { x - size.x };
        let r = Rect::from_min_size(pos2(x, rect.top() - size.y / 2.0), size);
        painter.rect_filled(r, 0, under);
        painter.galley(r.min, galley, color);
    };
    label(
        title,
        rect.left() + 12.0,
        true,
        if focused { c.accent } else { c.dim },
    );
    label(right, rect.right() - 12.0, false, c.faint);
}

/// Svake skannlinjer og mørke hjørner over hele vinduet. Tegnes på det øverste
/// laget, men tar ikke imot klikk.
pub fn crt_overlay(ctx: &egui::Context) {
    if !crt() {
        return;
    }
    let rect = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Debug,
        egui::Id::unique("crt"),
    ));
    // På lyst papir må skannlinjene og kantene være mye svakere.
    let (line_a, edge_a) = if is_light() { (12, 26) } else { (34, 90) };
    let line = Color32::from_black_alpha(line_a);
    let mut y = rect.top();
    while y < rect.bottom() {
        painter.rect_filled(
            Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), 1.0)),
            0,
            line,
        );
        y += 3.0;
    }
    // Mørke kanter (vignett): fire fargeoverganger fra svart til gjennomsiktig.
    let edge = 90.0;
    let dark = Color32::from_black_alpha(edge_a);
    let clear = Color32::TRANSPARENT;
    let quad = |pts: [Pos2; 4]| {
        let mut m = egui::Mesh::default();
        m.colored_vertex(pts[0], dark);
        m.colored_vertex(pts[1], dark);
        m.colored_vertex(pts[2], clear);
        m.colored_vertex(pts[3], clear);
        m.add_triangle(0, 1, 2);
        m.add_triangle(0, 2, 3);
        painter.add(m);
    };
    let (l, r, t, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
    quad([pos2(l, t), pos2(r, t), pos2(r, t + edge), pos2(l, t + edge)]);
    quad([pos2(l, b), pos2(r, b), pos2(r, b - edge), pos2(l, b - edge)]);
    quad([pos2(l, t), pos2(l, b), pos2(l + edge, b), pos2(l + edge, t)]);
    quad([pos2(r, t), pos2(r, b), pos2(r - edge, b), pos2(r - edge, t)]);
}

/// Gløden rundt noe som lyser: noen få strøk utenfor med fallende styrke.
pub fn glow(painter: &egui::Painter, rect: Rect, color: Color32) {
    for (i, a) in [46u8, 24, 10].iter().enumerate() {
        let grow = (i + 1) as f32 * 2.0;
        painter.rect_stroke(
            rect.expand(grow),
            CornerRadius::same((3.0 + grow) as u8),
            Stroke::new(2.0, alpha(color, *a)),
            egui::StrokeKind::Outside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(pal: &Palette) {
        let n = pal.name;
        assert!(contrast(pal.text, pal.bg) >= 4.5, "{n}: tekst");
        assert!(contrast(pal.text, pal.panel) >= 4.5, "{n}: tekst på panel");
        for (name, under) in [("bg", pal.bg), ("panel", pal.panel), ("valgt", pal.select)] {
            assert!(contrast(pal.dim, under) >= 4.5, "{n}: dim på {name}");
            assert!(contrast(pal.faint, under) >= 3.0, "{n}: faint på {name}");
        }
        for (name, col) in [("aksent", pal.accent), ("hot", pal.hot), ("ok", pal.ok)] {
            assert!(contrast(col, pal.bg) >= 4.5, "{n}: {name}");
        }
        assert!(contrast(pal.err, pal.bg) >= 4.5, "{n}: feil");
    }

    #[test]
    fn contrast_known_values() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast(Color32::WHITE, Color32::WHITE) - 1.0).abs() < 0.01);
    }

    #[test]
    fn presets_readable() {
        for pal in &PALETTES {
            check(pal);
        }
    }

    #[test]
    fn custom_readable() {
        for h in 0..24 {
            for (s, l) in [(1.0, 0.5), (0.5, 0.3), (1.0, 0.1), (0.2, 0.9)] {
                check(&custom_palette(hsl(h as f32 / 24.0, s, l)));
            }
        }
        for c in [Color32::BLACK, Color32::WHITE, Color32::from_gray(128)] {
            check(&custom_palette(c));
        }
    }

    #[test]
    fn hsl_roundtrip() {
        let (h, s, l) = to_hsl(Color32::from_rgb(200, 80, 40));
        let c = hsl(h, s, l);
        assert!(c.r().abs_diff(200) <= 1 && c.g().abs_diff(80) <= 1 && c.b().abs_diff(40) <= 1);
    }

    #[test]
    fn set_by_name_and_hex() {
        assert!(set_palette("papir"));
        assert!(is_light());
        assert_eq!(setting_value(), "papir");
        assert!(set_palette("#33aa66"));
        assert_eq!(p().name, "egen");
        assert_eq!(setting_value(), "#33aa66");
        assert!(!set_palette("finnesikke"));
        assert!(set_palette("rav"));
        assert!(!is_light());
    }
}
