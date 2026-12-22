//! Små byggeklosser som brukes over hele appen.

use super::*;

/// «ANSI Shadow»-logoen fra terminalen, i fosforfarge med varm skygge.
pub(super) fn logo(ui: &mut egui::Ui, size: f32) {
    let c = p();
    // Hele logoen er én blokk. Midtstilles radene hver for seg, blir den skjev,
    // for mellomrom på slutten av en rad telles ikke med.
    let mut job = egui::text::LayoutJob::default();
    for (i, line) in rust_chat::LOGO.iter().enumerate() {
        if i > 0 {
            job.append("\n", 0.0, egui::TextFormat::simple(mono(size), c.hot));
        }
        for ch in line.chars() {
            let color = if ch == '█' { c.accent } else { c.hot };
            job.append(
                &ch.to_string(),
                0.0,
                egui::TextFormat {
                    font_id: mono(size),
                    color,
                    line_height: Some(size * 1.08),
                    ..Default::default()
                },
            );
        }
    }
    ui.vertical_centered(|ui| {
        let galley = ui.painter().layout_job(job);
        let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
        ui.painter().galley(rect.min, galley, c.hot);
    });
}

/// Et svakt prikkmønster bak innloggingen, som et rutenett på en skjerm.
pub(super) fn dot_grid(painter: &egui::Painter, rect: Rect) {
    let c = p();
    let step = 22.0;
    let mut y = rect.top() + step / 2.0;
    while y < rect.bottom() {
        let mut x = rect.left() + step / 2.0;
        while x < rect.right() {
            painter.rect_filled(
                Rect::from_center_size(pos2(x, y), vec2(1.0, 1.0)),
                0,
                c.line,
            );
            x += step;
        }
        y += step;
    }
}

/// En boks med tittel i rammen; høyden følger innholdet.
pub(super) fn boxed<R>(
    ui: &mut egui::Ui,
    title: &str,
    right: &str,
    focused: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let outer = ui.available_rect_before_wrap();
    let top = outer.top() + 8.0;
    let inner = Rect::from_min_max(
        pos2(outer.left() + 6.0, top + 12.0),
        pos2(outer.right() - 14.0, outer.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 1.0;
    let r = add(&mut child);
    let frame = Rect::from_min_max(
        pos2(outer.left(), top),
        pos2(outer.right(), child.min_rect().bottom() + 8.0),
    );
    theme::frame_title(ui.painter(), frame, title, right, focused);
    ui.allocate_rect(Rect::from_min_max(outer.min, frame.max), Sense::hover());
    r
}

/// En klikkbar rad med markering ved hover og valg.
pub(super) fn row(
    ui: &mut egui::Ui,
    selected: bool,
    add: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let c = p();
    let bg = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::NONE
        .inner_margin(Margin::symmetric(4, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(add);
        });
    let rect = inner.response.rect;
    let resp = ui.interact(rect, inner.response.id.with("row"), Sense::click());
    let fill = if selected {
        c.select
    } else if resp.hovered() {
        theme::alpha(c.select, 150)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter()
        .set(bg, egui::Shape::rect_filled(rect, 2, fill));
    focus_ring(ui, &resp);
    if resp.clicked() {
        sound::play(Sound::Click);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// En tekstknapp i hakeparentes: `[ logg inn ]`. `active` gir invertert farge.
pub(super) fn tbtn(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let c = p();
    let galley = ui
        .painter()
        .layout_no_wrap(format!("[ {label} ]"), mono(12.5), c.text);
    let (rect, resp) = ui.allocate_exact_size(galley.size() + vec2(0.0, 6.0), Sense::click());
    let hovered = resp.hovered();
    let (fg, bg) = if active {
        (c.bg, c.accent)
    } else if hovered {
        (c.accent, c.select)
    } else {
        (c.dim, Color32::TRANSPARENT)
    };
    ui.painter().rect_filled(rect, 1, bg);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        format!("[ {label} ]"),
        mono(12.5),
        fg,
    );
    focus_ring(ui, &resp);
    if resp.clicked() {
        sound::play(Sound::Click);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Et lite tegn som knapp.
pub(super) fn icon_btn(ui: &mut egui::Ui, icon: &str, tip: &str) -> egui::Response {
    let c = p();
    let (rect, r) = ui.allocate_exact_size(egui::Vec2::splat(20.0), Sense::click());
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        mono(16.0),
        if r.hovered() { c.accent } else { c.dim },
    );
    focus_ring(ui, &r);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
}

/// Den store hovedknappen: fylt fosforfarge med glød.
pub(super) fn big_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> bool {
    let c = p();
    let text = format!("  {label}  ");
    let galley = ui.painter().layout_no_wrap(text.clone(), mono(14.0), c.bg);
    let (rect, resp) = ui.allocate_exact_size(
        galley.size() + vec2(8.0, 14.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if !enabled {
        c.faint
    } else if resp.hovered() {
        theme::mix(c.accent, Color32::WHITE, 0.15)
    } else {
        c.accent
    };
    if enabled {
        theme::glow(ui.painter(), rect, c.accent);
    }
    ui.painter().rect_filled(rect, 2, fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        mono(14.0),
        c.bg,
    );
    focus_ring(ui, &resp);
    enabled
        && resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

/// Et felt som en ledetekst: `bruker   › even`.
pub(super) fn prompt(
    ui: &mut egui::Ui,
    label: &str,
    text: &mut String,
    hint: &str,
    password: bool,
) -> egui::Response {
    let c = p();
    // Fast høyde, så navnet og teksten står på samme linje.
    let size = vec2(ui.available_width(), 27.0);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.label(RichText::new(format!("{label:<8} ›")).color(c.faint));
        let r = ui.add(
            egui::TextEdit::singleline(text)
                .hint_text(RichText::new(hint).color(c.faint))
                .password(password)
                .frame(egui::Frame::NONE)
                .font(mono(14.0))
                .desired_width(f32::INFINITY),
        );
        // Strek under feltet, lys når det har fokus.
        let y = r.rect.bottom() + 2.0;
        let color = if r.has_focus() { c.accent } else { c.line };
        ui.painter().line_segment(
            [pos2(r.rect.left(), y), pos2(r.rect.right(), y)],
            Stroke::new(1.0, color),
        );
        r
    })
    .inner
}

pub(super) fn section(ui: &mut egui::Ui, title: &str) {
    let c = p();
    ui.add_space(8.0);
    ui.label(RichText::new(format!("── {title} ")).small().color(c.faint));
}

pub(super) fn pick(ui: &mut egui::Ui, selected: bool, text: &str) -> egui::Response {
    let c = p();
    let (rect, resp) = ui.allocate_exact_size(vec2(32.0, 30.0), Sense::click());
    let stroke = if selected {
        Stroke::new(1.5, c.accent)
    } else {
        Stroke::new(1.0, c.line)
    };
    ui.painter()
        .rect_filled(rect, 2, if selected { c.select } else { c.bg });
    ui.painter()
        .rect_stroke(rect, 2, stroke, egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        mono(15.0),
        c.text,
    );
    focus_ring(ui, &resp);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Søkefeltet øverst i et vindu.
pub(super) fn search_line(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    let c = p();
    let size = vec2(ui.available_width(), 24.0);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.label(RichText::new("›").font(mono(16.0)).color(c.accent));
        ui.add(
            egui::TextEdit::singleline(text)
                .hint_text(RichText::new(hint).color(c.faint))
                .frame(egui::Frame::NONE)
                .font(mono(15.0))
                .desired_width(f32::INFINITY),
        )
    })
    .inner
}

/// Et tall på fylt bakgrunn, f.eks. uleste.
pub(super) fn badge(ui: &mut egui::Ui, n: usize, fill: Color32) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(n.to_string(), font, p().bg);
    let (rect, _) = ui.allocate_exact_size(galley.size() + vec2(12.0, 0.0), Sense::hover());
    ui.painter().rect_filled(rect, 2, fill);
    ui.painter()
        .galley(rect.min + vec2(6.0, 0.0), galley, p().bg);
}

/// Et vindu oppå resten, med tittel i rammen. `true` når det skal lukkes.
pub(super) fn window(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    right: &str,
    width: f32,
    add: impl FnOnce(&mut egui::Ui),
) -> bool {
    egui::Modal::new(Id::unique(id))
        .frame(
            egui::Frame::NONE
                .fill(p().panel)
                .inner_margin(Margin::symmetric(22, 20)),
        )
        .backdrop_color(theme::backdrop())
        .show(ctx, |ui| {
            ui.set_width(width);
            add(ui);
            let rect = ui.min_rect().expand2(vec2(22.0, 20.0));
            theme::frame_title_on(ui.painter(), rect, title, right, true, p().panel);
        })
        .should_close()
}

/// Ja eller nei før noe slettes. `yes` sier hva som skjer.
/// `Some(true)` er ja, `Some(false)` nei, `None` ikke svart ennå.
pub(super) fn confirm(ui: &mut egui::Ui, question: &str, yes: &str) -> Option<bool> {
    ui.label(RichText::new(question).color(p().text));
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if tbtn(ui, yes, true).clicked() {
            Some(true)
        } else if tbtn(ui, "avbryt", false).clicked() {
            Some(false)
        } else {
            None
        }
    })
    .inner
}

/// Hurtigtasten slik den heter på denne maskinen: `⌘K` eller `^K`.
pub(super) fn keys(key: &str) -> String {
    let command = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "^"
    };
    format!("{command}{key}")
}

/// Skal vindusstørrelsen huskes? Ikke for testvinduer og skjermbilder.
pub fn remembers_window() -> bool {
    !testing() && std::env::var_os("RUST_CHAT_SHOT").is_none()
}

/// Synlig ramme rundt det tastaturet står på, rullet fram hvis det er utenfor.
pub(super) fn focus_ring(ui: &egui::Ui, resp: &egui::Response) {
    if !ui.memory(|m| m.has_focus(resp.id)) {
        return;
    }
    ui.painter().rect_stroke(
        resp.rect,
        2,
        Stroke::new(1.5, p().text),
        egui::StrokeKind::Inside,
    );
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
}

/// Startet av `scripts/test.sh`, mot testserveren?
pub fn testing() -> bool {
    std::env::var_os("RUST_CHAT_TEST").is_some()
}
