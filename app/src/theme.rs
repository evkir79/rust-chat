//! «Terminal-noir»: fosfortekst på nesten svart, skrivemaskinfont overalt,
//! rammer med tittelen bygd inn i kanten, og svake CRT-skannlinjer.
//!
//! Fargene ligger i en [`Palette`] som kan byttes mens appen kjører
//! (rav, grønn eller is), så alle farger hentes med [`p()`].

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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
    pub dim: Color32,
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

pub const PALETTES: [Palette; 3] = [
    Palette {
        name: "rav",
        bg: rgb(0x0a0806),
        panel: rgb(0x100d09),
        line: rgb(0x3a2c1c),
        line_hi: rgb(0x8a6433),
        text: rgb(0xf2dcb0),
        dim: rgb(0xa88a60),
        faint: rgb(0x5e4c36),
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
        faint: rgb(0x3b5c43),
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
        faint: rgb(0x3e566c),
        accent: rgb(0x5fd7ff),
        hot: rgb(0xb18cff),
        ok: rgb(0x7dffd2),
        err: rgb(0xff6b7d),
        select: rgb(0x0d1f30),
    },
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static CRT: AtomicBool = AtomicBool::new(true);

/// Fargene som gjelder nå.
pub fn p() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed) % PALETTES.len()]
}

pub fn set_palette(name: &str) {
    if let Some(i) = PALETTES.iter().position(|p| p.name == name) {
        CURRENT.store(i, Ordering::Relaxed);
    }
}

pub fn crt() -> bool {
    CRT.load(Ordering::Relaxed)
}

pub fn set_crt(on: bool) {
    CRT.store(on, Ordering::Relaxed);
}

/// Fargen til et fargenavn fra serveren (`blå`, `rosa` …).
pub fn named(name: &str) -> Color32 {
    rust_chat::color_rgb(name).map_or(p().dim, |[r, g, b]| Color32::from_rgb(r, g, b))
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

/// Skrivemaskinfonten i en gitt størrelse.
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Setter egui-stilen etter gjeldende palett. Kalles på nytt når paletten byttes.
pub fn apply(ctx: &egui::Context) {
    let c = p();
    let mut v = Visuals::dark();
    v.panel_fill = c.bg;
    v.window_fill = c.panel;
    v.extreme_bg_color = c.bg;
    v.faint_bg_color = c.panel;
    v.override_text_color = Some(c.text);
    v.hyperlink_color = c.accent;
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
        painter.rect_filled(r, 0, c.bg);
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
    let line = Color32::from_black_alpha(34);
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
    let dark = Color32::from_black_alpha(90);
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
