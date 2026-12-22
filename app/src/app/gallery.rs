//! Bilder i stor visning: zoom, panorering, forrige og neste, lagre og kopier.

use super::*;
use crate::media;
use rust_chat::protocol::Attachment;

/// Så mange ganger kan man forstørre i forhold til hele bildet.
const MAX_ZOOM: f32 = 16.0;

/// Bildet som vises stort.
#[derive(Clone)]
pub(super) struct Viewing {
    pub file: Attachment,
    /// 1 er hele bildet i vinduet.
    zoom: f32,
    /// Hvor langt bildet er dratt fra midten.
    offset: egui::Vec2,
    /// Svaret på «kopier» eller «lagre».
    pub note: String,
}

impl Viewing {
    pub fn new(file: Attachment) -> Self {
        Self {
            file,
            zoom: 1.0,
            offset: egui::Vec2::ZERO,
            note: String::new(),
        }
    }

    /// Zoomer så punktet `at` (målt fra midten) blir stående.
    fn zoom_by(&mut self, factor: f32, at: egui::Vec2) {
        let new = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        self.offset = at + (self.offset - at) * (new / self.zoom);
        self.zoom = new;
    }
}

impl ChatApp {
    /// Bildene i det man ser på, i rekkefølge.
    fn pictures(&self) -> Vec<Attachment> {
        let list = match &self.chat.view {
            View::Dm(peer) => self.chat.dms.get(peer).map_or(&[][..], Vec::as_slice),
            _ => &self.chat.messages,
        };
        list.iter()
            .filter(|m| {
                m.from
                    .as_ref()
                    .is_none_or(|f| !self.chat.blocked.contains(&lower(&f.name)))
            })
            .filter_map(|m| m.extra.file.clone())
            .filter(|f| media::is_image(&f.name) && f.size <= media::MAX_AUTO)
            .collect()
    }

    pub(super) fn image_modal(&mut self, ctx: &egui::Context) {
        let Some(mut view) = self.social.viewing.clone() else {
            return;
        };
        let c = p();
        let list = self.pictures();
        let at = list.iter().position(|f| f.id == view.file.id);
        let (mut step, mut save, mut copy, mut close) = (0isize, false, false, false);
        let key = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if key(Key::ArrowLeft) {
            step = -1;
        }
        if key(Key::ArrowRight) {
            step = 1;
        }
        if key(Key::Plus) || key(Key::Equals) {
            view.zoom_by(1.5, egui::Vec2::ZERO);
        }
        if key(Key::Minus) {
            view.zoom_by(1.0 / 1.5, egui::Vec2::ZERO);
        }
        if key(Key::Num0) {
            view.zoom = 1.0;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            save = true;
        }
        let resp = egui::Modal::new(Id::unique("bilde"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(10))
            .backdrop_color(Color32::from_black_alpha(230))
            .show(ctx, |ui| {
                let room = ctx.content_rect().size() - vec2(48.0, 60.0);
                ui.set_width(room.x);
                let canvas = vec2(room.x, (room.y - 30.0).max(80.0));
                let (rect, r) = ui.allocate_exact_size(canvas, Sense::click_and_drag());
                let frame =
                    media::full(ctx, &view.file.id).or_else(|| media::image(ctx, &view.file.id));
                if let Some(frame) = frame {
                    let fit = (rect.width() / frame.size.x)
                        .min(rect.height() / frame.size.y)
                        .min(1.0);
                    if let Some(pos) = r.hover_pos() {
                        let factor = ctx
                            .input(|i| i.zoom_delta() * (i.smooth_scroll_delta().y * 0.005).exp());
                        if factor != 1.0 {
                            view.zoom_by(factor, pos - rect.center());
                        }
                    }
                    view.offset += r.drag_delta();
                    let size = frame.size * fit * view.zoom;
                    let free = ((size - rect.size()) / 2.0).max(egui::Vec2::ZERO);
                    view.offset = view.offset.clamp(-free, free);
                    let shown = Rect::from_center_size(rect.center() + view.offset, size);
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    ui.painter_at(rect)
                        .image(frame.id, shown, uv, Color32::WHITE);
                    let pos = r.interact_pointer_pos();
                    if r.double_clicked() {
                        let at = pos.map_or(egui::Vec2::ZERO, |p| p - rect.center());
                        if view.zoom > 1.0 {
                            view.zoom = 1.0;
                        } else {
                            view.zoom_by((1.0 / fit).max(2.0), at);
                        }
                    } else if r.clicked() && pos.is_some_and(|p| !shown.contains(p)) {
                        close = true;
                    }
                    if free != egui::Vec2::ZERO {
                        r.on_hover_cursor(egui::CursorIcon::Grab);
                    }
                } else {
                    let text = if media::failed(&view.file.id) {
                        "kunne ikke vise bildet. prøv «last ned»"
                    } else {
                        "henter bildet …"
                    };
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        text,
                        mono(13.0),
                        c.dim,
                    );
                }
                ui.horizontal(|ui| {
                    if let Some(i) = at.filter(|_| list.len() > 1) {
                        if tbtn(ui, "◂", false).on_hover_text("forrige (←)").clicked() {
                            step = -1;
                        }
                        let count = format!("{}/{}", i + 1, list.len());
                        ui.label(RichText::new(count).small().color(c.dim));
                        if tbtn(ui, "▸", false).on_hover_text("neste (→)").clicked() {
                            step = 1;
                        }
                    }
                    if tbtn(ui, "−", false).clicked() {
                        view.zoom_by(1.0 / 1.5, egui::Vec2::ZERO);
                    }
                    if tbtn(ui, "+", false).clicked() {
                        view.zoom_by(1.5, egui::Vec2::ZERO);
                    }
                    copy = tbtn(ui, "kopier", false).clicked();
                    save |= tbtn(ui, "last ned", false).clicked();
                    close |= tbtn(ui, "lukk", false).clicked();
                    let text = if view.note.is_empty() {
                        format!("{} · {}", view.file.name, media::human(view.file.size))
                    } else {
                        view.note.clone()
                    };
                    ui.add(egui::Label::new(RichText::new(text).small().color(c.dim)).truncate());
                });
            });
        if save {
            media::save(ctx, &view.file.id, &view.file.name, view.file.size);
        }
        if copy {
            view.note = "kopierer …".into();
            media::copy(ctx, &view.file.id);
        }
        if let Some(i) = at
            && step != 0
        {
            let i = (i as isize + step).rem_euclid(list.len() as isize) as usize;
            view = Viewing::new(list[i].clone());
            ctx.request_repaint();
        }
        if close || resp.should_close() {
            self.social.viewing = None;
            self.focus_input = true;
            media::close_full();
        } else {
            self.social.viewing = Some(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut v = Viewing::new(Attachment::default());
        let at = vec2(100.0, -50.0);
        v.zoom_by(2.0, at);
        // Punktet i bildet som lå under pekeren, ligger der fortsatt.
        assert_eq!(v.offset + at * v.zoom, at);
        v.zoom_by(0.01, at);
        assert_eq!(v.zoom, 1.0);
        assert_eq!(v.offset, egui::Vec2::ZERO);
    }
}
