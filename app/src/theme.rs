//! Farger og stil for appen. Mørkt, med oransje aksent som terminalklienten.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

/// Helt til venstre (romikonene).
pub const RAIL: Color32 = Color32::from_rgb(0x0f, 0x10, 0x12);
/// Sidepanelene.
pub const SIDE: Color32 = Color32::from_rgb(0x17, 0x18, 0x1b);
/// Chatten i midten.
pub const MAIN: Color32 = Color32::from_rgb(0x1e, 0x1f, 0x23);
/// Inndatafelt og kort.
pub const FIELD: Color32 = Color32::from_rgb(0x2a, 0x2b, 0x31);
pub const HOVER: Color32 = Color32::from_rgb(0x2c, 0x2e, 0x34);
pub const SELECTED: Color32 = Color32::from_rgb(0x35, 0x37, 0x3e);
pub const LINE: Color32 = Color32::from_rgb(0x2a, 0x2b, 0x30);

pub const TEXT: Color32 = Color32::from_rgb(0xe8, 0xe8, 0xea);
pub const MUTED: Color32 = Color32::from_rgb(0x94, 0x98, 0xa3);
pub const FAINT: Color32 = Color32::from_rgb(0x5f, 0x63, 0x6d);

pub const ACCENT: Color32 = Color32::from_rgb(0xf7, 0x76, 0x48);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(0x96, 0x46, 0x2d);
pub const ONLINE: Color32 = Color32::from_rgb(0x3b, 0xa5, 0x5d);
pub const DANGER: Color32 = Color32::from_rgb(0xed, 0x42, 0x45);
pub const MENTION: Color32 = Color32::from_rgba_premultiplied(0x3a, 0x22, 0x15, 0xff);

/// Fargen til et fargenavn fra serveren (`blå`, `rosa` …).
pub fn named(name: &str) -> Color32 {
    rust_chat::color_rgb(name).map_or(MUTED, |[r, g, b]| Color32::from_rgb(r, g, b))
}

/// `#rrggbb` til farge.
pub fn hex(s: &str) -> Option<Color32> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// Blander to farger: `t = 0` gir `a`, `t = 1` gir `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn apply(ctx: &egui::Context) {
    let mut v = Visuals::dark();
    v.panel_fill = MAIN;
    v.window_fill = SIDE;
    v.extreme_bg_color = FIELD;
    v.faint_bg_color = SIDE;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = ACCENT_DARK;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.window_corner_radius = CornerRadius::same(12);
    v.window_stroke = Stroke::new(1.0, LINE);
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT);
    let r = CornerRadius::same(6);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
        w.bg_stroke = Stroke::NONE;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.inactive.weak_bg_fill = FIELD;
    v.widgets.inactive.bg_fill = FIELD;
    v.widgets.hovered.weak_bg_fill = HOVER;
    v.widgets.hovered.bg_fill = HOVER;
    v.widgets.active.weak_bg_fill = SELECTED;
    v.widgets.active.bg_fill = SELECTED;
    ctx.set_visuals(v);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.floating = true;
        use egui::{FontFamily::Proportional, FontId, TextStyle};
        s.text_styles = [
            (TextStyle::Small, FontId::new(11.5, Proportional)),
            (TextStyle::Body, FontId::new(15.0, Proportional)),
            (TextStyle::Button, FontId::new(14.5, Proportional)),
            (TextStyle::Heading, FontId::new(20.0, Proportional)),
            (
                TextStyle::Monospace,
                FontId::new(13.5, egui::FontFamily::Monospace),
            ),
        ]
        .into();
    });
}

/// Bruker en penere systemskrift hvis den finnes (Helvetica Neue på Mac,
/// Segoe UI på Windows). egui sine innebygde skrifter står igjen som reserve,
/// så emoji og symboler fortsatt virker.
pub fn fonts(ctx: &egui::Context) {
    let candidates: &[(&str, u32)] = &[
        ("/System/Library/Fonts/HelveticaNeue.ttc", 0),
        ("C:\\Windows\\Fonts\\segoeui.ttf", 0),
        ("/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", 0),
        ("/usr/share/fonts/noto/NotoSans-Regular.ttf", 0),
    ];
    let Some((bytes, index)) = candidates
        .iter()
        .find_map(|(p, i)| std::fs::read(p).ok().map(|b| (b, *i)))
    else {
        return;
    };
    let mut data = egui::FontData::from_owned(bytes);
    data.index = index;
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("system".into(), data.into());
    if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        list.insert(0, "system".into());
    }
    ctx.set_fonts(fonts);
}
