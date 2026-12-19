//! Svar, redigering, reaksjoner, filer, emojivelger, lydtavle, søk og bildevisning.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::*;
use crate::media::{self, Done, Source};
use crate::messages::Click;
use rust_chat::protocol::{Attachment, NEWLINE};
use rust_chat::shared::max_size;

/// Vanlige emojier i velgeren.
const COMMON: &str = "👍 👎 ❤ 😂 😊 😍 😎 🤔 😅 😭 😢 😡 😱 😴 🙄 😉 😘 🤣 🥳 🤯 🤗 🤫 🤡 👀 👋 👏 🙏 💪 👌 ✌ \
🤞 🤝 👻 💀 🤖 👽 💩 🔥 ✨ ⭐ 🌙 ☀ 🌈 ⚡ ❄ 💧 🎉 🎂 🎁 🎮 🎧 🎵 🎸 🏆 ⚽ 🏀 🎲 🎯 🚀 🚗 ✈ 🏠 💻 📱 🔔 📌 \
📎 📷 🔒 🔑 💡 ✅ ❌ ❓ ❗ 💯 💤 💬 🐶 🐱 🦊 🐻 🐼 🐸 🐵 🦀 🐙 🐧 🦄 🐝 🌸 🌲 🍕 🍔 🌮 🍣 🍩 🍪 🍎 🍌 🍺 ☕ 🍷";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Emoji,
    Sticker,
    Sound,
}

impl Tab {
    fn kind(self) -> &'static str {
        match self {
            Tab::Emoji => "emoji",
            Tab::Sticker => "klistremerke",
            Tab::Sound => "lyd",
        }
    }
}

struct Picker {
    /// Meldingen det reageres på. `None`: emojien settes inn i feltet.
    react: Option<u64>,
    tab: Tab,
    query: String,
}

/// Hva en opplastet fil skal brukes til.
enum Purpose {
    Room { reply: Option<u64>, text: String },
    Dm { name: String, text: String },
    Asset { kind: &'static str, name: String },
    Card { banner: bool },
}

struct Pending {
    name: String,
    size: u64,
    source: Option<Source>,
    purpose: Purpose,
    started: f64,
}

#[derive(Default)]
pub struct Social {
    pub log: messages::Log,
    /// Svarer på: id, navn og tekst.
    reply: Option<(u64, String, String)>,
    edit: Option<u64>,
    picker: Option<Picker>,
    confirm_delete: Option<u64>,
    viewing: Option<Attachment>,
    /// Opplastinger som venter på billett eller er i gang, etter merkelapp.
    pending: HashMap<String, Pending>,
    next_tag: u64,
    /// Meldingen som var øverst da eldre ble hentet. Den skal bli stående på skjermen.
    keep: Option<u64>,
    /// Rommet eller samtalen svaret og redigeringen hører til.
    place: String,
}

impl Social {
    pub(super) fn viewing_image(&self) -> bool {
        self.viewing.is_some()
    }
}

impl ChatApp {
    pub(super) fn social_open(&self) -> bool {
        let s = &self.social;
        s.picker.is_some()
            || s.confirm_delete.is_some()
            || s.viewing.is_some()
            || self.chat.found.is_some()
    }

    /// Feltet skal tømmes for svar og redigering, f.eks. når man bytter rom.
    pub(super) fn clear_draft_target(&mut self) {
        if self.social.edit.take().is_some() {
            self.input.clear();
        }
        self.social.reply = None;
    }

    /// Kalles for hvert bilde av chatten.
    pub(super) fn follow_place(&mut self, view: &View) {
        let place = match view {
            View::Dm(peer) => format!("@{peer}"),
            _ => format!("#{}", self.chat.room),
        };
        if self.social.place != place {
            self.clear_draft_target();
            self.social.place = place;
            self.social.keep = None;
        }
        if !self.chat.loading_older
            && let Some(id) = self.social.keep.take()
        {
            self.social.log.jump = Some(id);
        }
    }

    pub(super) fn handle_clicks(&mut self, ctx: &egui::Context, clicks: Vec<Click>, view: &View) {
        for click in clicks {
            match click {
                Click::Profile(name) => self.show_card = Some(name),
                Click::Reply(id) => {
                    self.clear_draft_target();
                    if let Some(m) = self.find(id, view) {
                        self.social.reply = Some(m);
                    }
                    self.focus_input = true;
                }
                Click::Edit(id) => {
                    if let Some((_, _, text)) = self.find(id, view) {
                        self.social.reply = None;
                        self.social.edit = Some(id);
                        self.input = text.replace(NEWLINE, "\n");
                    }
                    self.focus_input = true;
                }
                Click::Delete(id) if ctx.input(|i| i.modifiers.shift) => {
                    self.net.send(format!("/slett {id}"));
                }
                Click::Delete(id) => self.social.confirm_delete = Some(id),
                Click::Pin(id) => self.net.send(format!("/fest {id}")),
                Click::React(id, emoji, big) => self.react(id, &emoji, big),
                Click::Picker(id) => self.open_picker(Some(id), Tab::Emoji),
                Click::Copy(text) => ctx.copy_text(text.replace(NEWLINE, "\n")),
                Click::Jump(id) => self.jump(id),
                // Bare nettlenker, så en melding aldri kan åpne filer eller programmer.
                Click::Link(url) => {
                    if url.starts_with("https://") || url.starts_with("http://") {
                        ctx.open_url(egui::OpenUrl::new_tab(url));
                    }
                }
                Click::View(f) => self.social.viewing = Some(f),
                Click::Save(f) => media::save(ctx, &f.id, &f.name, f.size),
                Click::Play(f) => media::play(&f.id),
                Click::StopSound => sound::stop_files(),
                Click::Older => {
                    if let Some(id) = self.chat.oldest()
                        && !self.chat.loading_older
                    {
                        self.chat.loading_older = true;
                        self.social.keep = Some(id);
                        self.net.send(format!("/eldre {id}"));
                    }
                }
            }
        }
    }

    fn react(&mut self, id: u64, emoji: &str, big: bool) {
        let how = if big { " super" } else { "" };
        self.net.send(format!("/reager {id} {emoji}{how}"));
    }

    fn find(&self, id: u64, view: &View) -> Option<(u64, String, String)> {
        let list = match view {
            View::Dm(peer) => self.chat.dms.get(peer)?,
            _ => &self.chat.messages,
        };
        let m = list.iter().find(|m| m.extra.id == id)?;
        Some((id, m.from.as_ref()?.name.clone(), m.text.clone()))
    }

    fn jump(&mut self, id: u64) {
        let has = |l: &[crate::state::Msg]| l.iter().any(|m| m.extra.id == id);
        let here = match &self.chat.view {
            View::Dm(peer) => self.chat.dms.get(peer).is_some_and(|l| has(l)),
            _ => has(&self.chat.messages),
        };
        if here {
            self.social.log.jump = Some(id);
        } else {
            self.chat
                .system("Meldingen er eldre enn det som er hentet. Rull opp og hent flere.");
        }
    }

    /// Linjen som skal sendes for det som står i feltet, når det svares eller redigeres.
    pub(super) fn draft_line(&mut self, text: &str) -> Option<String> {
        if let Some(id) = self.social.edit.take() {
            return Some(format!("/rediger {id} {text}"));
        }
        let (id, ..) = self.social.reply.take()?;
        Some(format!("/svar {id} {text}"))
    }

    /// Stripen over feltet: hvem det svares til, eller at noe redigeres.
    pub(super) fn draft_bar(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let text = match (&self.social.edit, &self.social.reply) {
            (Some(_), _) => "redigerer meldingen".to_string(),
            (None, Some((_, name, text))) => {
                let text = messages::plain(text, 70);
                format!("svarer {name}: {text}")
            }
            _ => return,
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new("┌").color(c.accent));
            ui.add(egui::Label::new(RichText::new(text).small().color(c.dim)).truncate());
            if tbtn(ui, "avbryt", false).clicked() {
                self.clear_draft_target();
                self.focus_input = true;
            }
        });
    }

    pub(super) fn drafting(&self) -> bool {
        self.social.edit.is_some() || self.social.reply.is_some()
    }

    // ── Filer ──────────────────────────────────────────────────────

    /// Åpner systemets filvelger.
    fn pick_files(filter: Option<(&str, &[&str])>, many: bool) -> Vec<PathBuf> {
        let mut d = rfd::FileDialog::new();
        if let Some((name, ext)) = filter {
            d = d.add_filter(name, ext);
        }
        if many {
            d.pick_files().unwrap_or_default()
        } else {
            d.pick_file().into_iter().collect()
        }
    }

    pub(super) fn attach_dialog(&mut self) {
        for path in Self::pick_files(None, true) {
            self.share_file(&path);
        }
    }

    /// Deler en fil der vi er nå: i rommet eller i samtalen.
    pub(super) fn share_file(&mut self, path: &Path) {
        if self.chat.logged_in.is_none() {
            // Gjester kan ikke laste opp, men får sende et lite bilde som før.
            let path = path.to_string_lossy().into_owned();
            if media::is_image(&path) {
                self.send_image(&path);
            } else {
                self.chat.system("Logg inn for å dele filer.");
            }
            return;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match std::fs::metadata(path) {
            Ok(m) if m.is_file() && m.len() > 0 => {
                let purpose = self.here();
                self.start_upload(name, m.len(), Source::Path(path.into()), purpose);
            }
            Ok(m) if m.is_file() => self.chat.system(format!("{name} er tom.")),
            Ok(_) => self
                .chat
                .system("Mapper kan ikke deles. Pakk den som zip først."),
            Err(e) => self.chat.system(format!("Kunne ikke lese {name}: {e}")),
        }
    }

    /// Feltets tekst og svar følger med den første filen.
    fn here(&mut self) -> Purpose {
        let text = if self.input.starts_with('/') || self.social.edit.is_some() {
            String::new()
        } else {
            std::mem::take(&mut self.input)
                .trim()
                .replace('\n', &NEWLINE.to_string())
        };
        match &self.chat.view {
            View::Dm(peer) => Purpose::Dm {
                name: self.display_name(peer),
                text,
            },
            _ => Purpose::Room {
                reply: self.social.reply.take().map(|r| r.0),
                text,
            },
        }
    }

    pub(super) fn paste_image(&mut self, img: &egui::ColorImage) {
        let rgba: Vec<u8> = img
            .pixels()
            .iter()
            .flat_map(|p| p.to_srgba_unmultiplied())
            .collect();
        let size = (img.resolution()[0] as u32, img.resolution()[1] as u32);
        let mut out = std::io::Cursor::new(Vec::new());
        let ok = image::RgbaImage::from_raw(size.0, size.1, rgba)
            .is_some_and(|i| i.write_to(&mut out, image::ImageFormat::Png).is_ok());
        if !ok {
            return;
        }
        if self.chat.logged_in.is_none() {
            self.chat
                .system("Logg inn for å dele bilder fra utklippstavla.");
            return;
        }
        let data = out.into_inner();
        let purpose = self.here();
        let name = format!("utklipp-{}.png", chrono::Local::now().format("%H%M%S"));
        self.start_upload(name, data.len() as u64, Source::Bytes(data), purpose);
    }

    fn start_upload(&mut self, name: String, size: u64, source: Source, purpose: Purpose) {
        self.social.next_tag += 1;
        let tag = format!("f{}", self.social.next_tag);
        let name = rust_chat::files::sanitize_name(&name);
        self.net.send(format!("/fil {tag} {size} {name}"));
        self.social.pending.insert(
            tag,
            Pending {
                name,
                size,
                source: Some(source),
                purpose,
                started: self.now,
            },
        );
    }

    /// Serveren ga en billett: send filen på sin egen tilkobling.
    pub(super) fn on_ticket(&mut self, ctx: &egui::Context, tag: &str, ticket: String) {
        if let Some(p) = self.social.pending.get_mut(tag)
            && let Some(source) = p.source.take()
        {
            media::upload(ctx, tag, &p.name, ticket, p.size, source);
        }
    }

    pub(super) fn poll_media(&mut self) {
        for done in media::poll() {
            match done {
                Done::Uploaded { tag, id } => {
                    let Some(p) = self.social.pending.remove(&tag) else {
                        continue;
                    };
                    // Vis bildet i redigeringen med en gang. Det er alt lagret på serveren.
                    if let (Purpose::Card { banner }, Some(ed)) = (&p.purpose, &mut self.editor) {
                        for card in [&mut ed.card, &mut ed.original] {
                            let slot = if *banner {
                                &mut card.banner_file
                            } else {
                                &mut card.avatar_file
                            };
                            slot.clone_from(&id);
                        }
                    }
                    let line = match p.purpose {
                        Purpose::Room { reply: None, text } => format!("/vedlegg {id} {text}"),
                        Purpose::Room {
                            reply: Some(r),
                            text,
                        } => format!("/vedlegg svar:{r} {id} {text}"),
                        Purpose::Dm { name, text } => format!("/dmvedlegg {name} {id} {text}"),
                        Purpose::Asset { kind, name } => {
                            let cmd = if kind == "lyd" { "lydtavle" } else { kind };
                            format!("/{cmd} ny {name} {id}")
                        }
                        Purpose::Card { banner: false } => format!("/avatarbilde {id}"),
                        Purpose::Card { banner: true } => format!("/bannerbilde {id}"),
                    };
                    self.net.send(line);
                }
                Done::UploadFailed { tag, error } => {
                    if let Some(p) = self.social.pending.remove(&tag) {
                        sound::play(Sound::Error);
                        self.chat
                            .system(format!("Fikk ikke lastet opp {}: {error}", p.name));
                    }
                }
                Done::Saved { path } => {
                    self.chat.system(format!("Lagret i {}", path.display()));
                }
                Done::SaveFailed { name, error } => {
                    sound::play(Sound::Error);
                    self.chat
                        .system(format!("Fikk ikke lastet ned {name}: {error}"));
                }
            }
        }
        // Serveren sa nei (da kom det en melding om hvorfor), eller forbindelsen falt.
        let now = self.now;
        self.social
            .pending
            .retain(|_, p| p.source.is_none() || now - p.started < 30.0);
    }

    /// Velger bilde til avatar eller banner i profilredigeringen.
    pub(super) fn pick_card_image(&mut self, banner: bool) {
        let filter = ("bilder", &["png", "jpg", "jpeg", "gif", "webp"][..]);
        let Some(path) = Self::pick_files(Some(filter), false).pop() else {
            return;
        };
        let side = if banner { 1200 } else { 384 };
        match Self::read_image(&path, side, 8 * 1024 * 1024) {
            Ok((data, ext)) => {
                let name = format!("{}.{ext}", if banner { "banner" } else { "avatar" });
                let size = data.len() as u64;
                self.start_upload(name, size, Source::Bytes(data), Purpose::Card { banner });
            }
            Err(e) => self.chat.system(e),
        }
    }

    fn read_image(path: &Path, side: u32, max: u64) -> Result<(Vec<u8>, &'static str), String> {
        let data = match std::fs::metadata(path) {
            Ok(m) if m.len() <= media::MAX_AUTO => std::fs::read(path),
            Ok(_) => return Err("Bildet er for stort.".into()),
            Err(e) => Err(e),
        }
        .map_err(|e| format!("Kunne ikke lese bildet: {e}"))?;
        let (data, ext) =
            media::prepare(data, side).ok_or("Filen er ikke et bilde appen kan lese.")?;
        if data.len() as u64 > max {
            return Err(format!("Bildet er for stort. Høyst {}.", media::human(max)));
        }
        Ok((data, ext))
    }

    /// Legger til en emoji, et klistremerke eller en lyd for alle på serveren.
    fn add_asset(&mut self, tab: Tab) {
        let filter = match tab {
            Tab::Sound => ("lyder", &["mp3", "ogg", "wav", "m4a", "flac"][..]),
            _ => ("bilder", &["png", "jpg", "jpeg", "gif", "webp"][..]),
        };
        for path in Self::pick_files(Some(filter), true) {
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let mut name: String = stem
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == '-' {
                        c
                    } else {
                        '_'
                    }
                })
                .take(32)
                .collect();
            if name.chars().count() < 2 {
                name.push_str("_1");
            }
            let max = max_size(tab.kind());
            let data = match tab {
                Tab::Sound => match std::fs::metadata(&path) {
                    Ok(m) if m.len() > max => {
                        Err(format!("Lyden er for stor. Høyst {}.", media::human(max)))
                    }
                    _ => std::fs::read(&path)
                        .map(|d| (d, ""))
                        .map_err(|e| format!("Kunne ikke lese lyden: {e}")),
                },
                Tab::Emoji => Self::read_image(&path, 128, max),
                Tab::Sticker => Self::read_image(&path, 320, max),
            };
            match data {
                Ok((data, _)) => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    let purpose = Purpose::Asset {
                        kind: tab.kind(),
                        name,
                    };
                    let size = data.len() as u64;
                    self.start_upload(file.into_owned(), size, Source::Bytes(data), purpose);
                }
                Err(e) => self.chat.system(e),
            }
        }
    }

    /// Fremdriften til filene, nederst til høyre i loggen.
    pub(super) fn transfer_box(&mut self, ui: &mut egui::Ui, log: Rect) {
        let c = p();
        let list = media::progress();
        for (i, (name, done, total)) in list.iter().rev().enumerate() {
            let w = 300.0_f32.min(log.width() - 24.0);
            let min = pos2(
                log.right() - w - 12.0,
                log.bottom() - 38.0 - 34.0 * i as f32,
            );
            let r = Rect::from_min_size(min, vec2(w, 28.0));
            let part = (*done as f32 / (*total).max(1) as f32).clamp(0.0, 1.0);
            let painter = ui.painter();
            painter.rect_filled(r, 2, c.panel);
            let fill = Rect::from_min_size(r.min, vec2(w * part, r.height()));
            painter.rect_filled(fill, 2, c.select);
            painter.rect_stroke(r, 2, Stroke::new(1.0, c.line_hi), egui::StrokeKind::Inside);
            let short: String = name.chars().take(26).collect();
            painter.text(
                r.left_center() + vec2(8.0, 0.0),
                egui::Align2::LEFT_CENTER,
                short,
                mono(12.0),
                c.text,
            );
            painter.text(
                r.right_center() - vec2(8.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                format!("{:.0} %", part * 100.0),
                mono(12.0),
                c.accent,
            );
        }
    }

    // ── Vinduer over chatten ───────────────────────────────────────

    fn open_picker(&mut self, react: Option<u64>, tab: Tab) {
        self.social.picker = Some(Picker {
            react,
            tab,
            query: String::new(),
        });
    }

    pub(super) fn open_emojis(&mut self) {
        self.open_picker(None, Tab::Emoji);
    }

    pub(super) fn open_soundboard(&mut self) {
        self.open_picker(None, Tab::Sound);
    }

    pub(super) fn social_modals(&mut self, ctx: &egui::Context) {
        self.picker_modal(ctx);
        self.found_modal(ctx);
        self.delete_modal(ctx);
        self.image_modal(ctx);
    }

    fn picker_modal(&mut self, ctx: &egui::Context) {
        let Some(mut pick) = self.social.picker.take() else {
            return;
        };
        let c = p();
        let member = self.chat.logged_in.is_some();
        let (mut chosen, mut remove, mut add, mut close) = (None, None, false, false);
        let big = ctx.input(|i| i.modifiers.shift);
        let resp = egui::Modal::new(Id::unique("emojivelger"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(22))
            .backdrop_color(theme::backdrop())
            .show(ctx, |ui| {
                ui.set_width(470.0);
                ui.horizontal(|ui| {
                    let tabs = [
                        (Tab::Emoji, "emoji"),
                        (Tab::Sticker, "klistremerker"),
                        (Tab::Sound, "lydtavle"),
                    ];
                    for (t, name) in tabs {
                        if (pick.react.is_none() || t == Tab::Emoji)
                            && tbtn(ui, name, pick.tab == t).clicked()
                        {
                            pick.tab = t;
                        }
                    }
                    if member && tbtn(ui, "+ legg til", false).clicked() {
                        add = true;
                    }
                });
                ui.add_space(6.0);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut pick.query)
                        .hint_text(RichText::new("søk etter navn").color(c.faint))
                        .desired_width(f32::INFINITY)
                        .font(mono(13.5)),
                );
                if ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                ui.add_space(8.0);
                let q = pick.query.trim().to_lowercase();
                let side = match pick.tab {
                    Tab::Emoji => 38.0,
                    _ => 104.0,
                };
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                            let list = self
                                .chat
                                .assets
                                .iter()
                                .filter(|a| a.kind == pick.tab.kind())
                                .filter(|a| a.name.to_lowercase().contains(&q));
                            let mut any = false;
                            for a in list {
                                any = true;
                                let size = match pick.tab {
                                    Tab::Sound => vec2(146.0, 30.0),
                                    _ => egui::Vec2::splat(side),
                                };
                                let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                                if r.hovered() {
                                    ui.painter().rect_filled(rect, 2, c.select);
                                }
                                if pick.tab == Tab::Sound {
                                    let short: String = a.name.chars().take(15).collect();
                                    ui.painter().rect_stroke(
                                        rect,
                                        2,
                                        Stroke::new(1.0, c.line),
                                        egui::StrokeKind::Inside,
                                    );
                                    ui.painter().text(
                                        rect.left_center() + vec2(8.0, 0.0),
                                        egui::Align2::LEFT_CENTER,
                                        format!("♪ {short}"),
                                        mono(12.0),
                                        c.text,
                                    );
                                } else if ui.is_rect_visible(rect) {
                                    let inner = rect.shrink(4.0);
                                    messages::draw_asset(ui, &self.chat, &a.kind, &a.name, inner);
                                }
                                let mine = self.chat.admin
                                    || a.by.eq_ignore_ascii_case(self.chat.my_name());
                                let tip = if mine {
                                    format!("{} (høyreklikk sletter)", a.name)
                                } else {
                                    format!("{} · fra {}", a.name, a.by)
                                };
                                let r = r
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(tip);
                                if r.clicked() {
                                    chosen = Some(match pick.tab {
                                        Tab::Sound => a.name.clone(),
                                        _ => format!(":{}:", a.name),
                                    });
                                }
                                if mine && r.secondary_clicked() {
                                    remove = Some(a.name.clone());
                                }
                            }
                            if pick.tab == Tab::Emoji {
                                let named = |e: &str| {
                                    commands::EMOJI
                                        .iter()
                                        .any(|(code, x)| *x == e && code.contains(&q))
                                };
                                for e in COMMON.split_whitespace() {
                                    if !q.is_empty() && !named(e) {
                                        continue;
                                    }
                                    any = true;
                                    let size = egui::Vec2::splat(side);
                                    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                                    if r.hovered() {
                                        ui.painter().rect_filled(rect, 2, c.select);
                                    }
                                    messages::draw_emoji(ui, &self.chat, e, rect.shrink(8.0));
                                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                        chosen = Some(e.to_string());
                                    }
                                }
                            }
                            if !any {
                                let text = if q.is_empty() && member {
                                    "Ingen ennå. Trykk «+ legg til»; alle på serveren kan bruke dem."
                                } else if q.is_empty() {
                                    "Ingen ennå. Logg inn for å legge til."
                                } else {
                                    "Ingen treff."
                                };
                                ui.label(RichText::new(text).color(c.dim));
                            }
                        });
                    });
                ui.add_space(8.0);
                let hint = match (pick.react, pick.tab) {
                    (Some(_), _) => "hold shift for superreaksjon",
                    (None, Tab::Sound) => "spilles for alle i talekanalen",
                    _ => "egne emojier virker i alle rom og samtaler",
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(hint).small().color(c.faint));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = tbtn(ui, "lukk", false).clicked();
                    });
                });
                let rect = ui.min_rect().expand(14.0);
                let title = if pick.react.is_some() { "reager" } else { "velg" };
                theme::frame_title(ui.painter(), rect, title, "", true);
            });
        if let Some(name) = remove {
            let cmd = if pick.tab == Tab::Sound {
                "lydtavle"
            } else {
                pick.tab.kind()
            };
            self.net.send(format!("/{cmd} slett {name}"));
        }
        if add {
            self.add_asset(pick.tab);
        }
        let mut keep = !(close || resp.should_close());
        if let Some(what) = chosen {
            match (pick.react, pick.tab) {
                (Some(id), _) => {
                    self.react(id, &what, big);
                    keep = false;
                }
                (None, Tab::Sound) => {
                    if self.voice.is_active() {
                        self.net.send(format!("/lydtavle {what}"));
                    } else {
                        // Utenfor talekanalen: hør selv hvordan den låter.
                        if let Some(a) = self.chat.asset("lyd", &what) {
                            media::play(&a.file);
                        }
                    }
                }
                (None, Tab::Sticker) => {
                    match &self.chat.view {
                        View::Dm(peer) => {
                            let name = self.display_name(peer);
                            self.net.send(format!("/msg {name} {what}"));
                        }
                        _ => self.net.send(what),
                    }
                    keep = false;
                }
                (None, Tab::Emoji) => {
                    self.input.push_str(&what);
                    self.input.push(' ');
                    keep = big;
                }
            }
        }
        if keep {
            self.social.picker = Some(pick);
        } else {
            self.focus_input = true;
        }
    }

    /// Treff fra søk, eller festede meldinger.
    fn found_modal(&mut self, ctx: &egui::Context) {
        let Some(found) = &self.chat.found else {
            return;
        };
        let c = p();
        let (mut go, mut close) = (None, false);
        let resp = egui::Modal::new(Id::unique("funnet"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(22))
            .backdrop_color(theme::backdrop())
            .show(ctx, |ui| {
                ui.set_width(640.0_f32.min(ctx.content_rect().width() - 80.0));
                if found.msgs.is_empty() {
                    ui.label(RichText::new("Ingen meldinger.").color(c.dim));
                }
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for m in &found.msgs {
                            let Some(from) = &m.from else { continue };
                            if self.chat.blocked.contains(&lower(&from.name)) {
                                continue;
                            }
                            let r = row(ui, false, |ui| {
                                let when = messages::stamp(m.ts);
                                ui.label(RichText::new(when).small().color(c.faint));
                                ui.label(
                                    RichText::new(&from.name).color(theme::named(&from.color)),
                                );
                                let text = messages::plain(&m.text, 200);
                                ui.add(
                                    egui::Label::new(RichText::new(text).color(c.text)).truncate(),
                                );
                            });
                            if r.clicked() {
                                go = Some(m.extra.id);
                            }
                        }
                    });
                ui.add_space(8.0);
                close = tbtn(ui, "lukk", false).clicked();
                let rect = ui.min_rect().expand(14.0);
                let right = format!("{} treff", found.msgs.len());
                theme::frame_title(ui.painter(), rect, &found.title, &right, true);
            });
        if go.is_some() || close || resp.should_close() {
            self.chat.found = None;
            self.focus_input = true;
        }
        if let Some(id) = go {
            self.jump(id);
        }
    }

    fn delete_modal(&mut self, ctx: &egui::Context) {
        let Some(id) = self.social.confirm_delete else {
            return;
        };
        let c = p();
        let (mut yes, mut no) = (false, false);
        let resp = egui::Modal::new(Id::unique("slett"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(24))
            .backdrop_color(theme::backdrop())
            .show(ctx, |ui| {
                ui.set_width(360.0);
                ui.label(
                    RichText::new("Slette meldingen for alle? Det kan ikke angres.").color(c.text),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    yes = tbtn(ui, "slett", true).clicked();
                    no = tbtn(ui, "avbryt", false).clicked();
                });
                let rect = ui.min_rect().expand(16.0);
                theme::frame_title(ui.painter(), rect, "slett melding", "", true);
            });
        if yes {
            self.net.send(format!("/slett {id}"));
        }
        if yes || no || resp.should_close() {
            self.social.confirm_delete = None;
            self.focus_input = true;
        }
    }

    /// Bildet i full størrelse.
    fn image_modal(&mut self, ctx: &egui::Context) {
        let Some(f) = self.social.viewing.clone() else {
            return;
        };
        let c = p();
        let (mut save, mut close) = (false, false);
        let resp = egui::Modal::new(Id::unique("bilde"))
            .frame(egui::Frame::NONE.fill(c.panel).inner_margin(12))
            .backdrop_color(Color32::from_black_alpha(220))
            .show(ctx, |ui| {
                let max = ctx.content_rect().size() - vec2(80.0, 110.0);
                if let Some(frame) = media::image(ctx, &f.id) {
                    let k = (max.x / frame.size.x).min(max.y / frame.size.y).min(1.0);
                    ui.add(egui::Image::new((frame.id, frame.size * k)));
                } else {
                    ui.label(RichText::new("henter bildet …").color(c.dim));
                }
                ui.horizontal(|ui| {
                    let text = format!("{} · {}", f.name, media::human(f.size));
                    ui.label(RichText::new(text).small().color(c.dim));
                    save = tbtn(ui, "last ned", false).clicked();
                    close = tbtn(ui, "lukk", false).clicked();
                });
            });
        if save {
            media::save(ctx, &f.id, &f.name, f.size);
        }
        if close || resp.should_close() {
            self.social.viewing = None;
        }
    }
}
