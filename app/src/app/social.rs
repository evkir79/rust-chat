//! Svar, redigering, reaksjoner, filer, emojivelger, lydtavle, søk og bildevisning.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::attach::{Attach, Purpose, Staged};
use super::gallery::Viewing;
use super::outbox::{Shown, Wire};

use super::*;
use crate::media::{self, Source};
use crate::messages::Click;
use rust_chat::protocol::NEWLINE;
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

/// Meldingen det svares på: id, navn og tekst.
pub(super) type Reply = (u64, String, String);

/// Et slettevalg som venter på ja.
pub(super) struct Confirm {
    title: &'static str,
    question: String,
    /// Teksten på ja-knappen.
    yes: &'static str,
    /// Linjen som sendes til serveren.
    line: String,
}

impl Confirm {
    pub(super) fn unfriend(name: &str) -> Self {
        Self {
            title: "fjern venn",
            question: format!(
                "Fjerne {name} fra vennene dine? Du kan sende en ny forespørsel senere."
            ),
            yes: "fjern vennen",
            line: format!("/uvenn {name}"),
        }
    }
}

/// Det man har skrevet et sted, men ikke sendt.
struct Draft {
    input: String,
    reply: Option<Reply>,
    staged: Vec<Staged>,
}

/// Hvor mange ganger vi henter eldre meldinger på jakt etter et sitat. Nye
/// servere svarer med alt på én gang; eldre gir én side om gangen.
const SEEK_TRIES: u8 = 5;

#[derive(Default)]
pub struct Social {
    pub log: messages::Log,
    /// Svarer på: id, navn og tekst.
    reply: Option<(u64, String, String)>,
    edit: Option<u64>,
    picker: Option<Picker>,
    pub(super) confirm: Option<Confirm>,
    pub(super) viewing: Option<Viewing>,
    pub(super) attach: Attach,
    /// Meldingen som var øverst da eldre ble hentet. Den skal bli stående på skjermen.
    keep: Option<u64>,
    /// Rommet eller samtalen svaret og redigeringen hører til.
    place: String,
    /// Utkast per sted (`#rom` eller `@navn`).
    drafts: HashMap<String, Draft>,
    /// Det som sto i feltet da en redigering begynte.
    before_edit: String,
    /// Meldingen vi henter eldre for å finne, og hvor mange ganger.
    seek: Option<(u64, u8)>,
    /// Rull til bunnen neste gang loggen tegnes.
    pub to_bottom: bool,
    /// Sist loggen sto helt nede (sekunder). Det som kom senere, er ikke sett.
    pub seen_until: f64,
}

impl Social {
    pub(super) fn viewing_image(&self) -> bool {
        self.viewing.is_some()
    }

    pub(super) fn viewer_note(&mut self, text: &str) {
        if let Some(v) = &mut self.viewing {
            v.note = text.to_string();
        }
    }

    pub(super) fn editing(&self) -> bool {
        self.edit.is_some()
    }

    /// Stedet utkastet hører til.
    pub(super) fn place(&self) -> &str {
        &self.place
    }

    /// Det man svarer på: id, navn og tekst.
    pub(super) fn take_reply(&mut self) -> Option<Reply> {
        self.reply.take()
    }

    /// Legger svaret tilbake der det ble skrevet, etter en sending som ikke ble noe av.
    pub(super) fn reply_back(&mut self, place: &str, reply: Reply) {
        let slot = if self.place == place {
            &mut self.reply
        } else {
            &mut self.draft_at(place).reply
        };
        slot.get_or_insert(reply);
    }

    /// Teksten i feltet på et sted. `here` er feltet slik det står nå.
    pub(super) fn input_at<'a>(&'a mut self, place: &str, here: &'a mut String) -> &'a mut String {
        if self.place == place {
            return here;
        }
        &mut self.draft_at(place).input
    }

    fn draft_at(&mut self, place: &str) -> &mut Draft {
        self.drafts.entry(place.to_string()).or_insert(Draft {
            input: String::new(),
            reply: None,
            staged: Vec::new(),
        })
    }

    /// Vedleggene som ligger klare på et sted, enten vi er der eller ikke.
    pub(super) fn staged_at(&mut self, place: &str) -> &mut Vec<Staged> {
        if self.place == place {
            return &mut self.attach.staged;
        }
        &mut self.draft_at(place).staged
    }
}

impl ChatApp {
    pub(super) fn social_open(&self) -> bool {
        let s = &self.social;
        s.picker.is_some()
            || s.confirm.is_some()
            || s.viewing.is_some()
            || self.chat.found.is_some()
    }

    /// Avbryter svar og redigering. Det man skrev før redigeringen, kommer tilbake.
    pub(super) fn clear_draft_target(&mut self) {
        if self.social.edit.take().is_some() {
            self.input = std::mem::take(&mut self.social.before_edit);
        }
        self.social.reply = None;
    }

    /// Ved utlogging: neste bruker skal ikke se det forrige skrev.
    pub(super) fn forget_drafts(&mut self) {
        self.reset_attachments();
        self.social.viewing = None;
        self.social.picker = None;
        self.social.confirm = None;
        self.editor = None;
        self.show_card = None;
        self.palette = None;
        self.share_picker = None;
        self.settings = false;
        self.help = None;
        self.add_friend.clear();
        if self.social.place.is_empty() {
            return;
        }
        self.social.place.clear();
        self.social.drafts.clear();
        self.clear_draft_target();
        self.input.clear();
        self.history.clear();
        self.histories.clear();
        self.history_pos = None;
        self.unsent.clear();
        // Et svar skrevet i et gammelt varsel skal ikke sendes som den neste.
        varsel::clear();
    }

    /// Kalles for hvert bilde av chatten.
    pub(super) fn follow_place(&mut self, ctx: &egui::Context, view: &View) {
        // Mellom to tilkoblinger vet vi ikke hvilket rom vi er i.
        let returning = self.connected && self.resume.is_some();
        if *view == View::Room && (self.chat.room.is_empty() || returning) {
            return;
        }
        let place = self.chat.place(view);
        if self.social.place != place {
            // Blar man i gamle meldinger, er det utkastet som blir liggende her.
            if self.history_pos.is_some() {
                self.input = std::mem::take(&mut self.unsent);
            }
            // Et opptak hører til stedet det ble startet, så det avsluttes før vi bytter.
            self.stop_recording(true);
            let old = std::mem::replace(&mut self.social.place, place.clone());
            let other = self.histories.remove(&place).unwrap_or_default();
            let sent = std::mem::replace(&mut self.history, other);
            if !old.is_empty() {
                self.histories.insert(old.clone(), sent);
                self.swap_drafts(ctx, old.clone(), &place);
                self.chat.new_from.remove(&old);
            }
            self.social.keep = None;
            self.social.seek = None;
            self.social.seen_until = self.now;
            self.history_pos = None;
            self.suggest_closed = None;
            // Til streken om det er nytt her, ellers til bunnen.
            self.social.log.to_new = self.chat.new_from.contains_key(&place);
            self.social.to_bottom = !self.social.log.to_new;
        }
        self.social.log.to_new |= std::mem::take(&mut self.chat.jump_new);
        if *view == View::Room {
            self.chat.seen_room();
        }
        if !self.chat.loading_older {
            if let Some(id) = self.social.keep.take() {
                self.social.log.jump = Some(id);
            }
            if let Some((id, tries)) = self.social.seek.take() {
                self.seek(id, tries);
            }
        }
    }

    /// Legger bort det man har skrevet, og henter fram utkastet for det nye stedet.
    fn swap_drafts(&mut self, ctx: &egui::Context, old: String, new: &str) {
        // En halvferdig redigering avbrytes.
        if self.social.edit.is_some() {
            self.clear_draft_target();
        }
        let draft = Draft {
            input: std::mem::take(&mut self.input),
            reply: self.social.reply.take(),
            staged: std::mem::take(&mut self.social.attach.staged),
        };
        if draft.input.is_empty() && draft.reply.is_none() && draft.staged.is_empty() {
            self.social.drafts.remove(&old);
        } else {
            self.social.drafts.insert(old, draft);
        }
        if let Some(d) = self.social.drafts.remove(new) {
            self.input = d.input;
            self.social.reply = d.reply;
            self.social.attach.staged = d.staged;
        }
        self.cursor_to_end(ctx);
    }

    /// Markøren til slutten av det som står i feltet.
    pub(super) fn cursor_to_end(&self, ctx: &egui::Context) {
        let id = Id::unique("chat-input");
        if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
            let end = egui::text::CCursor::new(self.input.chars().count());
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ctx, id);
        }
    }

    /// Pil opp i tomt felt: rediger det siste man skrev her.
    pub(super) fn edit_last(&mut self, ctx: &egui::Context, view: &View) {
        let list = match view {
            View::Dm(peer) => self.chat.dms.get(peer).map_or(&[][..], Vec::as_slice),
            _ => &self.chat.messages,
        };
        let me = self.chat.my_name();
        let account = self.chat.logged_in.is_some();
        let found = list.iter().rev().find(|m| {
            m.extra.id > 0
                && m.extra.account == account
                && m.image.is_none()
                && matches!(
                    m.kind,
                    Kind::Chat
                        | Kind::Private {
                            encrypted: false,
                            ..
                        }
                )
                && m.from
                    .as_ref()
                    .is_some_and(|f| f.name.eq_ignore_ascii_case(me))
        });
        if let Some(id) = found.map(|m| m.extra.id) {
            self.handle_clicks(ctx, vec![Click::Edit(id)], view);
            self.social.log.jump = Some(id);
            self.cursor_to_end(ctx);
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
                        if self.social.edit.is_none() {
                            self.social.before_edit = std::mem::take(&mut self.input);
                        }
                        self.social.edit = Some(id);
                        self.input = text.replace(NEWLINE, "\n");
                    }
                    self.focus_input = true;
                }
                Click::Delete(id) if ctx.input(|i| i.modifiers.shift) => {
                    self.net.send(format!("/slett {id}"));
                }
                Click::Delete(id) => {
                    self.social.confirm = Some(Confirm {
                        title: "slett melding",
                        question: "Slette meldingen for alle? Det kan ikke angres.\n\n\
                                   Shift+klikk på ✖ sletter uten å spørre."
                            .into(),
                        yes: "slett meldingen",
                        line: format!("/slett {id}"),
                    });
                }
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
                Click::View(f) => {
                    // Piltastene skal bla i bildene, ikke flytte markøren.
                    ctx.memory_mut(|m| m.surrender_focus(Id::unique("chat-input")));
                    self.social.viewing = Some(Viewing::new(f));
                }
                Click::Save(f) => media::save(ctx, &f.id, &f.name, f.size),
                Click::Play(f) => media::play(&f.id),
                Click::PlayMemo(f) => self.play_attachment_memo(ctx, &f),
                Click::StopSound => {
                    sound::stop_files();
                    self.social.log.playing = None;
                }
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

    /// Til meldingen det svares på. Er den ikke hentet ennå, hentes det bakover.
    fn jump(&mut self, id: u64) {
        match &self.chat.view {
            View::Dm(peer) => {
                let here = self.chat.dms.get(peer);
                if here.is_some_and(|l| l.iter().any(|m| m.extra.id == id)) {
                    self.social.log.jump = Some(id);
                } else {
                    self.chat
                        .system("Meldingen er slettet eller eldre enn det samtalen viser.");
                }
            }
            _ => self.seek(id, 0),
        }
    }

    fn seek(&mut self, id: u64, tries: u8) {
        if self.chat.messages.iter().any(|m| m.extra.id == id) {
            self.social.log.jump = Some(id);
            return;
        }
        // Er den eldste vi har eldre enn den vi leter etter, finnes den ikke.
        let older = self.chat.oldest().filter(|o| *o > id && self.chat.more);
        match older {
            Some(oldest) if tries < SEEK_TRIES => {
                self.social.seek = Some((id, tries + 1));
                if !self.chat.loading_older {
                    self.chat.loading_older = true;
                    self.net.send(format!("/eldre {oldest} {id}"));
                }
            }
            _ => self
                .chat
                .system("Meldingen er slettet eller for gammel til å hentes."),
        }
    }

    /// Linjen som skal sendes for det som står i feltet, når noe redigeres.
    pub(super) fn edit_line(&mut self, text: &str) -> Option<String> {
        let id = self.social.edit.take()?;
        self.input = std::mem::take(&mut self.social.before_edit);
        Some(format!("/rediger {id} {text}"))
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
        self.confirm_modal(ctx);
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
        let title = if pick.react.is_some() {
            "reager"
        } else {
            "velg"
        };
        let shut = window(ctx, "emojivelger", title, "esc lukker", 470.0, |ui| {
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
                .max_height((ui.ctx().content_rect().height() - 240.0).clamp(120.0, 320.0))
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
                            let mine =
                                self.chat.admin || a.by.eq_ignore_ascii_case(self.chat.my_name());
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
                (None, Tab::Sound) => "spilles for alle i talen",
                _ => "egne emojier virker i alle rom og samtaler",
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(hint).small().color(c.faint));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = tbtn(ui, "lukk", false).clicked();
                });
            });
        });
        if let Some(name) = remove {
            let kind = if pick.tab == Tab::Sound {
                "lydtavle"
            } else {
                pick.tab.kind()
            };
            self.social.confirm = Some(Confirm {
                title: "slett for alle",
                question: format!("Slette «{name}» for alle på serveren? Det kan ikke angres."),
                yes: "slett",
                line: format!("/{kind} slett {name}"),
            });
            close = true;
        }
        if add {
            self.add_asset(pick.tab);
        }
        let mut keep = !(close || shut);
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
                        // Utenfor talen: hør selv hvordan den låter.
                        if let Some(a) = self.chat.asset("lyd", &what) {
                            media::play(&a.file);
                        }
                    }
                }
                (None, Tab::Sticker) => {
                    let line = match &self.chat.view {
                        View::Dm(peer) => Some(format!("/msg {} {what}", self.display_name(peer))),
                        View::Room => Some(what.clone()),
                        // Vennesiden er ikke noe sted å sende til.
                        View::Friends => None,
                    };
                    if let Some(line) = line {
                        let shown = Shown {
                            text: what,
                            ..Default::default()
                        };
                        self.post(self.chat.place(&self.chat.view), Wire::Line(line), shown);
                    } else {
                        self.chat
                            .system("Åpne et rom eller en samtale for å sende klistremerker.");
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
        let width = 640.0_f32.min(ctx.content_rect().width() - 80.0);
        let height = (ctx.content_rect().height() - 180.0).clamp(120.0, 420.0);
        let right = format!("{} treff", found.msgs.len());
        let shut = window(ctx, "funnet", &found.title, &right, width, |ui| {
            if found.msgs.is_empty() {
                ui.label(RichText::new("Ingen meldinger.").color(c.dim));
            }
            egui::ScrollArea::vertical()
                .max_height(height)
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
                            ui.label(RichText::new(&from.name).color(theme::named(&from.color)));
                            let text = messages::plain(&m.text, 200);
                            ui.add(egui::Label::new(RichText::new(text).color(c.text)).truncate());
                        });
                        if r.clicked() {
                            go = Some(m.extra.id);
                        }
                    }
                });
            ui.add_space(8.0);
            close = tbtn(ui, "lukk", false).clicked();
        });
        if go.is_some() || close || shut {
            self.chat.found = None;
            self.focus_input = true;
        }
        if let Some(id) = go {
            self.jump(id);
        }
    }

    fn confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(ask) = &self.social.confirm else {
            return;
        };
        let mut answer = None;
        let close = window(ctx, "bekreft", ask.title, "esc lukker", 420.0, |ui| {
            answer = confirm(ui, &ask.question, ask.yes);
        });
        if answer == Some(true) {
            self.net.send(ask.line.clone());
        }
        if close || answer.is_some() {
            self.social.confirm = None;
            self.focus_input = true;
        }
    }
}
