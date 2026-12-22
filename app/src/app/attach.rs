//! Vedlegg: køen av opplastinger, det som ligger klart over feltet (innlimte
//! bilder og talemeldinger), opptaket og avspillingen.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use super::outbox::{Shown, Wire};
use super::social::Reply;
use super::*;
use crate::media::{self, Done, Source};
use crate::memo::{self, Clip, Recorder};
use rust_chat::protocol::{Attachment, NEWLINE};

/// Så mange filer kan deles i ett slipp.
const MAX_DROP: usize = 20;
/// Så mye kan ligge klart over feltet.
const MAX_STAGED: usize = 10;
/// Så mange sendes samtidig.
const MAX_ACTIVE: usize = 2;
/// Hver fil koster to linjer, og serveren tar høyst 15 på 5 sekunder.
const ASK_GAP: Duration = Duration::from_millis(900);
/// Så lenge venter vi på at serveren skal svare.
const ASK_TIMEOUT: Duration = Duration::from_secs(15);

/// Hva en opplastet fil skal brukes til.
pub(super) enum Purpose {
    Room {
        room: String,
        reply: Option<Reply>,
        text: String,
    },
    Dm {
        name: String,
        reply: Option<Reply>,
        text: String,
    },
    Asset {
        kind: &'static str,
        name: String,
    },
    Card {
        banner: bool,
    },
}

enum Stage {
    /// Venter på tur, tidligst da.
    Queued(Instant),
    /// Serveren er spurt om plass.
    Asked(Instant),
    Sending,
    /// Lastet opp, men meldingen må vente til vi er tilbake i rommet.
    Ready(String),
}

struct Pending {
    tag: String,
    name: String,
    size: u64,
    source: Option<Source>,
    purpose: Purpose,
    stage: Stage,
    /// Avbrutt mens vi ventet på billetten.
    cancelled: bool,
    /// Vedlegget slik det lå over feltet, så det kan legges tilbake.
    staged: Option<Staged>,
}

enum Preview {
    Image(TextureHandle),
    Voice(Box<Clip>),
}

/// Noe som ligger klart over feltet og ikke er sendt.
pub(super) struct Staged {
    id: u64,
    name: String,
    data: Vec<u8>,
    preview: Preview,
}

#[derive(Default)]
pub(super) struct Attach {
    /// Opplastingene i den rekkefølgen de ble bedt om.
    queue: Vec<Pending>,
    next: u64,
    last_ask: Option<Instant>,
    pub staged: Vec<Staged>,
    /// Opptaket, og om vi dempet mikrofonen i talen for det.
    recorder: Option<(Recorder, bool)>,
}

/// Svar fra serveren på `/fil` som betyr at det ikke kommer noen billett.
fn refusal(text: &str) -> bool {
    [
        "Filen er ",
        "Du har for mange opplastinger",
        "Du har brukt opp lagringsplassen",
        "Serveren har ikke plass",
        "Denne serveren tar ikke imot filer",
        "Logg inn for å dele filer",
        "Du kan ikke skrive",
        "Ukjent kommando /fil",
    ]
    .iter()
    .any(|start| text.starts_with(start))
}

impl ChatApp {
    pub(super) fn attach_dialog(&mut self) {
        let paths = rfd::FileDialog::new().pick_files().unwrap_or_default();
        self.share_files(paths);
    }

    pub(super) fn share_files(&mut self, mut paths: Vec<PathBuf>) {
        if paths.len() > MAX_DROP {
            self.chat.system(format!(
                "Høyst {MAX_DROP} filer om gangen. Resten ble ikke delt."
            ));
            paths.truncate(MAX_DROP);
        }
        for path in paths {
            self.share_file(&path);
        }
    }

    /// Deler en fil der vi er nå: i rommet eller i samtalen.
    pub(super) fn share_file(&mut self, path: &Path) {
        // Ellers ville filen, og det som står i feltet, havnet i rommet.
        let nowhere = match self.chat.view {
            View::Friends => true,
            View::Dm(_) => self.chat.logged_in.is_none(),
            View::Room => !self.room_ready(),
        };
        if nowhere {
            sound::play(Sound::Error);
            self.chat
                .system("Ikke delt. Åpne rommet eller samtalen filen skal til, og prøv igjen.");
            return;
        }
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

    /// Hit en fil skal nå. Feltets tekst og svar følger med, og brukes dermed
    /// bare på den første.
    fn here(&mut self) -> Purpose {
        let text = if self.input.starts_with('/') || self.social.editing() {
            String::new()
        } else {
            commands::emojify(std::mem::take(&mut self.input).trim())
                .replace('\n', &NEWLINE.to_string())
        };
        let reply = self.social.take_reply();
        match &self.chat.view {
            View::Dm(peer) => Purpose::Dm {
                name: self.display_name(peer),
                reply,
                text,
            },
            _ => Purpose::Room {
                room: self.chat.room.clone(),
                reply,
                text,
            },
        }
    }

    pub(super) fn start_upload(
        &mut self,
        name: String,
        size: u64,
        source: Source,
        purpose: Purpose,
    ) {
        let a = &mut self.social.attach;
        a.next += 1;
        a.queue.push(Pending {
            tag: format!("f{}", a.next),
            name: rust_chat::files::sanitize_name(&name),
            size,
            source: Some(source),
            purpose,
            stage: Stage::Queued(Instant::now()),
            cancelled: false,
            staged: None,
        });
        self.pump_uploads();
    }

    /// Ber om plass til neste fil, og sender meldingene som har ventet.
    fn pump_uploads(&mut self) {
        let online = self.connected && self.chat.logged_in.is_some();
        let now = Instant::now();
        let mut late = Vec::new();
        let mut back = Vec::new();
        self.social.attach.queue.retain_mut(|p| {
            let Stage::Asked(since) = p.stage else {
                return true;
            };
            if !online {
                // Billetten kommer aldri nå: spør på nytt når vi er inne igjen.
                p.stage = Stage::Queued(now);
                return !p.cancelled;
            }
            if now.duration_since(since) < ASK_TIMEOUT {
                return true;
            }
            if !p.cancelled {
                late.push(p.name.clone());
                back.push(take_back(p));
            }
            false
        });
        for unsent in back {
            self.give_back(unsent);
        }
        for name in late {
            self.chat
                .system(format!("Fikk ikke delt {name}: serveren svarte ikke."));
        }
        if !online {
            return;
        }
        let ready = self.room_ready();
        let room = &self.chat.room;
        let mut done = Vec::new();
        self.social.attach.queue.retain(|p| match &p.stage {
            Stage::Ready(id) if !matches!(&p.purpose, Purpose::Room { room: r, .. } if r != room || !ready) =>
            {
                done.push((message_line(&p.purpose, id), message_shown(p)));
                false
            }
            _ => true,
        });
        for (line, shown) in done {
            match shown {
                Some((place, shown)) => self.post(place, Wire::Line(line), shown),
                None => self.net.send(line),
            }
        }
        let a = &mut self.social.attach;
        let asking = a.queue.iter().any(|p| matches!(p.stage, Stage::Asked(_)));
        let active = a
            .queue
            .iter()
            .filter(|p| matches!(p.stage, Stage::Sending))
            .count();
        if asking || active >= MAX_ACTIVE || a.last_ask.is_some_and(|t| t.elapsed() < ASK_GAP) {
            return;
        }
        if let Some(p) = a
            .queue
            .iter_mut()
            .find(|p| matches!(p.stage, Stage::Queued(at) if at <= now))
        {
            p.stage = Stage::Asked(now);
            a.last_ask = Some(now);
            self.net
                .send(format!("/fil {} {} {}", p.tag, p.size, p.name));
        }
    }

    /// Serveren ga en billett: send filen på sin egen tilkobling.
    pub(super) fn on_ticket(&mut self, ctx: &egui::Context, tag: &str, ticket: String) {
        let queue = &mut self.social.attach.queue;
        let Some(i) = queue.iter().position(|p| p.tag == tag) else {
            media::discard(ticket);
            return;
        };
        if queue[i].cancelled {
            queue.remove(i);
            media::discard(ticket);
            return;
        }
        let p = &mut queue[i];
        if let Some(source) = p.source.take() {
            p.stage = Stage::Sending;
            media::upload(ctx, tag, &p.name, ticket, p.size, source);
        }
    }

    /// Kalles for hver beskjed fra serveren. Sann hvis den var svaret på en
    /// opplasting og er tatt hånd om her.
    pub(super) fn upload_refused(&mut self, text: &str) -> bool {
        let queue = &mut self.social.attach.queue;
        let Some(i) = queue
            .iter()
            .position(|p| matches!(p.stage, Stage::Asked(_)))
        else {
            return false;
        };
        if text.starts_with("Rolig nå") || text.starts_with("Du har for mange opplastinger") {
            queue[i].stage = Stage::Queued(Instant::now() + Duration::from_secs(5));
            return !text.starts_with("Rolig nå");
        }
        if !refusal(text) {
            return false;
        }
        let mut p = queue.remove(i);
        if !p.cancelled {
            self.give_back(take_back(&mut p));
            sound::play(Sound::Error);
            self.chat.system(format!(
                "Fikk ikke delt {} ({}): {text}",
                p.name,
                media::human(p.size)
            ));
        }
        true
    }

    fn cancel_upload(&mut self, tag: &str) {
        let queue = &mut self.social.attach.queue;
        let Some(i) = queue.iter().position(|p| p.tag == tag) else {
            return;
        };
        let unsent = take_back(&mut queue[i]);
        match queue[i].stage {
            Stage::Asked(_) => queue[i].cancelled = true,
            Stage::Sending => {
                media::cancel(tag);
                queue.remove(i);
            }
            _ => {
                queue.remove(i);
            }
        }
        self.give_back(unsent);
    }

    /// Ble ikke noe av sendingen: teksten og vedlegget legges tilbake der de
    /// ble skrevet, så de ikke går tapt.
    fn give_back(&mut self, (place, text, staged, reply): Unsent) {
        let Some(place) = place else { return };
        if let Some(r) = reply {
            self.social.reply_back(&place, r);
        }
        if let Some(s) = staged {
            self.social.staged_at(&place).push(s);
        }
        if !text.is_empty() {
            let field = self.social.input_at(&place, &mut self.input);
            if !field.is_empty() {
                field.insert(0, '\n');
            }
            field.insert_str(0, &text.replace(NEWLINE, "\n"));
        }
    }

    pub(super) fn poll_media(&mut self, ctx: &egui::Context) {
        for done in media::poll() {
            match done {
                Done::Uploaded { tag, id } => self.uploaded(&tag, id),
                Done::UploadFailed { tag, error } => {
                    let queue = &mut self.social.attach.queue;
                    if let Some(i) = queue.iter().position(|p| p.tag == tag) {
                        let mut p = queue.remove(i);
                        self.give_back(take_back(&mut p));
                        sound::play(Sound::Error);
                        self.chat
                            .system(format!("Fikk ikke lastet opp {}: {error}", p.name));
                    }
                }
                Done::Saved { path } => {
                    let text = format!("Lagret i {}", path.display());
                    self.social.viewer_note(&text);
                    self.chat.system(text);
                }
                Done::SaveFailed { name, error } => {
                    sound::play(Sound::Error);
                    let text = format!("Fikk ikke lastet ned {name}: {error}");
                    self.social.viewer_note(&text);
                    self.chat.system(text);
                }
                Done::Pasted { place, png, thumb } => {
                    let name = format!("utklipp-{}.png", chrono::Local::now().format("%H%M%S"));
                    let texture = ctx.load_texture("innlimt", thumb, egui::TextureOptions::LINEAR);
                    self.stage(&place, name, png, Preview::Image(texture));
                }
                Done::Copy(image) => {
                    ctx.copy_image(image);
                    self.social.viewer_note("kopiert til utklippstavla");
                }
                Done::CopyFailed => self.social.viewer_note("kunne ikke kopiere bildet"),
            }
        }
        if let Some((recorder, _)) = &self.social.attach.recorder {
            if let Some(e) = recorder.error() {
                self.stop_recording(false);
                sound::play(Sound::Error);
                self.chat.system(e);
            } else if recorder.full() {
                self.stop_recording(true);
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if !self.social.attach.queue.is_empty() {
            self.pump_uploads();
            ctx.request_repaint_after(Duration::from_millis(300));
        }
    }

    fn uploaded(&mut self, tag: &str, id: String) {
        let queue = &mut self.social.attach.queue;
        let Some(i) = queue.iter().position(|p| p.tag == tag) else {
            return;
        };
        // Vis bildet i redigeringen med en gang. Det er alt lagret på serveren.
        if let (Purpose::Card { banner }, Some(ed)) = (&queue[i].purpose, &mut self.editor) {
            for card in [&mut ed.card, &mut ed.original] {
                let slot = if *banner {
                    &mut card.banner_file
                } else {
                    &mut card.avatar_file
                };
                slot.clone_from(&id);
            }
        }
        queue[i].stage = Stage::Ready(id);
        self.pump_uploads();
    }

    /// Ved utlogging: stopp alt, så neste bruker ikke får det med seg.
    pub(super) fn reset_attachments(&mut self) {
        self.stop_recording(false);
        for p in std::mem::take(&mut self.social.attach.queue) {
            media::cancel(&p.tag);
        }
        self.social.attach.staged.clear();
    }

    // ── Klart til sending ──────────────────────────────────────────

    /// Et bilde fra utklippstavla legges over feltet til man sender det.
    pub(super) fn paste_image(&mut self, ctx: &egui::Context, image: Arc<egui::ColorImage>) {
        if self.chat.view == View::Friends {
            return;
        }
        if self.chat.logged_in.is_none() {
            self.chat
                .system("Logg inn for å dele bilder fra utklippstavla.");
            return;
        }
        let place = self.chat.place(&self.chat.view);
        media::paste(ctx, place, image);
        self.focus_input = true;
    }

    fn stage(&mut self, place: &str, name: String, data: Vec<u8>, preview: Preview) {
        self.social.attach.next += 1;
        let item = Staged {
            id: self.social.attach.next,
            name,
            data,
            preview,
        };
        let list = self.social.staged_at(place);
        if list.len() >= MAX_STAGED {
            self.chat.system(format!(
                "Høyst {MAX_STAGED} vedlegg kan ligge klare. Send eller fjern noen først."
            ));
            return;
        }
        list.push(item);
    }

    /// Sender det som ligger over feltet. Teksten følger med det første.
    pub(super) fn send_staged(&mut self) {
        for s in std::mem::take(&mut self.social.attach.staged) {
            let purpose = self.here();
            let data = Source::Bytes(s.data.clone());
            self.start_upload(s.name.clone(), s.data.len() as u64, data, purpose);
            if let Some(p) = self.social.attach.queue.last_mut() {
                p.staged = Some(s);
            }
        }
        self.social.log.playing = None;
        self.social.to_bottom = true;
    }

    // ── Talemeldinger ──────────────────────────────────────────────

    /// Så mange sekunder lyd det pågående opptaket har fått med seg.
    #[cfg(test)]
    pub(super) fn recorded_secs(&self) -> f32 {
        let recorder = self.social.attach.recorder.as_ref();
        recorder.map_or(0.0, |(r, _)| r.recorded())
    }

    pub(super) fn recording(&self) -> bool {
        self.social.attach.recorder.is_some()
    }

    pub(super) fn start_recording(&mut self) {
        if self.recording() {
            return;
        }
        if self.chat.logged_in.is_none() {
            self.chat.system("Logg inn for å sende talemeldinger.");
            return;
        }
        // Ellers ville de i talekanalen hørt meldingen mens den spilles inn.
        let muted = self.voice.is_active() && !self.voice.is_muted();
        if muted {
            self.voice.set_muted(true);
        }
        sound::stop_files();
        let device = self.voice.device(true).map(|d| d.id);
        self.social.attach.recorder = Some((Recorder::start(device), muted));
    }

    /// `keep`: legg opptaket klart over feltet. Ellers kastes det.
    pub(super) fn stop_recording(&mut self, keep: bool) {
        let Some((recorder, muted)) = self.social.attach.recorder.take() else {
            return;
        };
        if muted {
            self.voice.set_muted(false);
        }
        self.focus_input = true;
        if !keep {
            return;
        }
        match recorder.finish() {
            Ok(clip) => {
                let place = self.social.place().to_string();
                let preview = Preview::Voice(Box::new(Clip {
                    wav: Vec::new(),
                    ..clip
                }));
                self.stage(&place, memo::file_name(), clip.wav, preview);
            }
            Err(e) => self.chat.system(e),
        }
    }

    pub(super) fn play_memo(&mut self, key: &str, wav: Vec<u8>) {
        let log = &mut self.social.log;
        let same = log.playing.as_ref().is_some_and(|(k, _)| k == key);
        sound::stop_files();
        log.playing = None;
        if same {
            return;
        }
        match sound::play_tracked(wav) {
            Some(progress) => log.playing = Some((key.to_string(), progress)),
            None => self
                .chat
                .system("Lyden er slått av. Skriv /lyd på for å høre den."),
        }
    }

    // ── Tegning ────────────────────────────────────────────────────

    /// Høyden stripen over feltet trenger.
    pub(super) fn tray_height(&self) -> f32 {
        let a = &self.social.attach;
        let recording = if a.recorder.is_some() { 26.0 } else { 0.0 };
        let staged = if a.staged.is_empty() { 0.0 } else { 74.0 };
        recording + staged
    }

    /// Opptaket som pågår, og det som ligger klart til sending.
    pub(super) fn tray(&mut self, ui: &mut egui::Ui) {
        let c = p();
        let mut stop = None;
        if let Some((recorder, muted)) = &self.social.attach.recorder {
            ui.horizontal(|ui| {
                ui.set_height(22.0);
                let text = format!(
                    "● {} / {}",
                    memo::time(recorder.secs()),
                    memo::time(memo::MAX_SECS as f32)
                );
                ui.label(RichText::new(text).color(c.hot));
                let (meter, _) = ui.allocate_exact_size(vec2(48.0, 8.0), Sense::hover());
                ui.painter().rect_filled(meter, 1, c.select);
                let mut fill = meter;
                fill.set_width(meter.width() * recorder.level().sqrt().clamp(0.0, 1.0));
                ui.painter().rect_filled(fill, 1, c.accent);
                if tbtn(ui, "ferdig", true).clicked() {
                    stop = Some(true);
                }
                if tbtn(ui, "avbryt", false).clicked() {
                    stop = Some(false);
                }
                if *muted {
                    ui.label(RichText::new("talen er dempet").small().color(c.faint));
                }
            });
        }
        if let Some(keep) = stop {
            self.stop_recording(keep);
        }
        if self.social.attach.staged.is_empty() {
            return;
        }
        let (mut remove, mut play, mut send) = (None, None, false);
        // «send» får plassen sin først, så den ikke skyves ut av et smalt vindu.
        let size = vec2(ui.available_width(), 70.0);
        ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
            send = tbtn(ui, "send", true)
                .on_hover_text("eller trykk Enter")
                .clicked();
            // Vedleggene fyller resten, i vanlig rekkefølge fra venstre.
            ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("vedlegg-klare")
                    .max_height(70.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for s in &self.social.attach.staged {
                                egui::Frame::NONE
                                    .fill(c.panel)
                                    .stroke(Stroke::new(1.0, c.line))
                                    .inner_margin(6)
                                    .show(ui, |ui| {
                                        ui.set_height(52.0);
                                        match &s.preview {
                                            Preview::Image(texture) => {
                                                let size = texture.resolution_vec2();
                                                let k = (90.0 / size.x).min(52.0 / size.y).min(1.0);
                                                ui.add(egui::Image::new((texture.id(), size * k)));
                                                ui.label(
                                                    RichText::new(
                                                        media::human(s.data.len() as u64),
                                                    )
                                                    .small()
                                                    .color(c.dim),
                                                );
                                            }
                                            Preview::Voice(clip) => {
                                                let key = format!("ny-{}", s.id);
                                                let part = self.social.log.part(&key);
                                                let r = messages::memo_player(
                                                    ui,
                                                    clip.secs,
                                                    Some(&clip.bars),
                                                    part,
                                                );
                                                focus_ring(ui, &r);
                                                if r.clicked() {
                                                    play = Some((key, s.data.clone()));
                                                }
                                            }
                                        }
                                        if tbtn(ui, "×", false).on_hover_text("fjern").clicked() {
                                            remove = Some(s.id);
                                        }
                                    });
                            }
                        });
                    });
            });
        });
        if let Some((key, wav)) = play {
            self.play_memo(&key, wav);
        }
        if let Some(id) = remove {
            self.social.attach.staged.retain(|s| s.id != id);
            self.focus_input = true;
        }
        if send {
            self.send_input(ui.ctx());
        }
        if self.social.log.playing.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }

    /// Det som er på vei opp og ned, nederst til høyre i loggen.
    pub(super) fn transfer_box(&mut self, ui: &mut egui::Ui, log: Rect) {
        let mut rows: Vec<(Option<String>, String, String, f32)> = Vec::new();
        for p in &self.social.attach.queue {
            if p.cancelled {
                continue;
            }
            let (state, part) = match &p.stage {
                Stage::Sending => {
                    let part = media::sent(&p.tag) as f32 / p.size.max(1) as f32;
                    (format!("{:.0} %", part * 100.0), part)
                }
                Stage::Queued(_) | Stage::Asked(_) => ("venter".into(), 0.0),
                Stage::Ready(_) => match &p.purpose {
                    Purpose::Room { room, .. } if *room != self.chat.room => {
                        (format!("venter på #{room}"), 1.0)
                    }
                    _ => ("sender".into(), 1.0),
                },
            };
            rows.push((Some(p.tag.clone()), format!("↑ {}", p.name), state, part));
        }
        for (name, done, total) in media::downloading() {
            let part = done as f32 / total.max(1) as f32;
            rows.push((None, name, format!("{:.0} %", part * 100.0), part));
        }
        let c = p();
        // Det er ikke plass til alt i et lavt vindu; resten telles opp.
        let fit = (((log.height() - 60.0) / 30.0) as usize).clamp(1, 8);
        let hidden = rows.len().saturating_sub(fit);
        let mut cancel = None;
        let w = 360.0_f32.min(log.width() - 24.0);
        for (i, (tag, name, state, part)) in rows.iter().take(fit).enumerate().rev() {
            // Den som står først i køen ligger øverst.
            let slot = (rows.len().min(fit) - 1 - i) as f32 + f32::from(u8::from(hidden > 0));
            let min = pos2(log.right() - w - 12.0, log.bottom() - 38.0 - 30.0 * slot);
            let r = Rect::from_min_size(min, vec2(w, 26.0));
            let painter = ui.painter();
            painter.rect_filled(r, 2, c.panel);
            let fill = Rect::from_min_size(r.min, vec2(w * part.clamp(0.0, 1.0), r.height()));
            painter.rect_filled(fill, 2, c.select);
            painter.rect_stroke(r, 2, Stroke::new(1.0, c.line_hi), egui::StrokeKind::Inside);
            let room = ((w - 40.0) / 7.3) as usize;
            let room = room.saturating_sub(state.chars().count() + 1).max(6);
            let short: String = name.chars().take(room).collect();
            painter.text(
                r.left_center() + vec2(8.0, 0.0),
                egui::Align2::LEFT_CENTER,
                short,
                mono(12.0),
                c.text,
            );
            painter.text(
                r.right_center() - vec2(28.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                state,
                mono(12.0),
                c.accent,
            );
            let Some(tag) = tag else {
                continue;
            };
            let button =
                Rect::from_center_size(r.right_center() - vec2(13.0, 0.0), vec2(20.0, 22.0));
            let resp = ui.interact(button, Id::unique(("avbryt-opp", tag)), Sense::click());
            let color = if resp.hovered() { c.hot } else { c.dim };
            ui.painter().text(
                button.center(),
                egui::Align2::CENTER_CENTER,
                "×",
                mono(15.0),
                color,
            );
            focus_ring(ui, &resp);
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("avbryt")
                .clicked()
            {
                cancel = Some(tag.clone());
            }
        }
        if hidden > 0 {
            ui.painter().text(
                pos2(log.right() - 16.0, log.bottom() - 24.0),
                egui::Align2::RIGHT_CENTER,
                format!("+ {hidden} til"),
                mono(12.0),
                c.dim,
            );
        }
        if let Some(tag) = cancel {
            self.cancel_upload(&tag);
        }
    }

    /// Vises mens filer holdes over vinduet.
    pub(super) fn drop_hint(&self, ui: &egui::Ui, log: Rect) {
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering || self.chat.logged_in.is_none() {
            return;
        }
        let c = p();
        let place = match &self.chat.view {
            View::Dm(peer) => format!("@{}", self.display_name(peer)),
            _ => format!("#{}", self.chat.room),
        };
        let r = log.shrink(10.0);
        ui.painter().rect_filled(r, 2, theme::alpha(c.bg, 225));
        ui.painter()
            .rect_stroke(r, 2, Stroke::new(2.0, c.accent), egui::StrokeKind::Inside);
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            format!("slipp for å dele i {place}"),
            mono(15.0),
            c.accent,
        );
    }

    /// Spiller en talemelding fra loggen.
    pub(super) fn play_attachment_memo(&mut self, ctx: &egui::Context, f: &Attachment) {
        if let Ok(Some(clip)) = media::memo(ctx, &f.id) {
            self.play_memo(&f.id, clip.wav.clone());
        }
    }
}

/// Stedet noe ble skrevet, teksten, vedlegget og det man svarte på.
type Unsent = (Option<String>, String, Option<Staged>, Option<Reply>);

/// Tar ut det brukeren selv har laget av en opplasting som ikke blir noe av.
fn take_back(p: &mut Pending) -> Unsent {
    let (place, text, reply) = match &mut p.purpose {
        Purpose::Room { room, text, reply } => {
            (Some(format!("#{room}")), std::mem::take(text), reply.take())
        }
        Purpose::Dm { name, text, reply } => (
            Some(format!("@{}", lower(name))),
            std::mem::take(text),
            reply.take(),
        ),
        _ => (None, String::new(), None),
    };
    (place, text, p.staged.take(), reply)
}

/// Meldingen som sendes når filen er lastet opp.
fn message_line(purpose: &Purpose, id: &str) -> String {
    match purpose {
        Purpose::Room {
            reply: None, text, ..
        } => format!("/vedlegg {id} {text}"),
        Purpose::Room {
            reply: Some(r),
            text,
            ..
        }
        | Purpose::Dm {
            reply: Some(r),
            text,
            ..
        } => format!("/vedlegg svar:{} {id} {text}", r.0),
        Purpose::Dm { name, text, .. } => format!("/dmvedlegg {name} {id} {text}"),
        Purpose::Asset { kind, name } => {
            let cmd = if *kind == "lyd" { "lydtavle" } else { kind };
            format!("/{cmd} ny {name} {id}")
        }
        Purpose::Card { banner: false } => format!("/avatarbilde {id}"),
        Purpose::Card { banner: true } => format!("/bannerbilde {id}"),
    }
}

/// Det som vises mens meldingen med filen er på vei. `None` for emojier og kort.
fn message_shown(p: &Pending) -> Option<(String, Shown)> {
    let (place, text, reply) = match &p.purpose {
        Purpose::Room { room, text, reply } => (format!("#{room}"), text, reply),
        Purpose::Dm { name, text, reply } => (format!("@{}", lower(name)), text, reply),
        _ => return None,
    };
    let shown = Shown {
        text: text.clone(),
        reply: reply.as_ref().map(|r| (r.1.clone(), r.2.clone())),
        file: Some(p.name.clone()),
    };
    Some((place, shown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_message_and_knows_a_refusal() {
        let room = |reply| Purpose::Room {
            room: "lobby".into(),
            reply,
            text: "hei".into(),
        };
        let quoted = || Some((7, "kari".to_string(), "hallo".to_string()));
        let dm = Purpose::Dm {
            name: "Kari".into(),
            reply: quoted(),
            text: "hei".into(),
        };
        assert_eq!(message_line(&dm, "ab"), "/vedlegg svar:7 ab hei");
        assert_eq!(message_line(&room(None), "ab"), "/vedlegg ab hei");
        assert_eq!(
            message_line(&room(quoted()), "ab"),
            "/vedlegg svar:7 ab hei"
        );
        // Må holde følge med svarene på `/fil` fra serveren.
        assert!(refusal("Filen er for stor (maks 200 MB per fil)."));
        assert!(refusal("Du kan ikke skrive på 3 min til."));
        assert!(!refusal("Kari ble med i #lobby"));
    }
}
