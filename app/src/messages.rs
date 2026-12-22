//! Meldingsloggen, satt som i en terminal-IRC-klient: klokkeslett, navnet
//! høyrejustert i en fast kolonne, en strek, og teksten. Nye meldinger
//! skrives inn tegn for tegn. Enkel markdown (**fet**, *kursiv*, `kode`),
//! nevninger i invertert farge og bilder som teksturer.

use std::collections::HashMap;

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use eframe::egui::{
    self, Color32, Rect, Sense, Shape, TextFormat, TextureHandle, TextureOptions, Vec2, pos2,
    text::LayoutJob, vec2,
};
use rust_chat::protocol::Attachment;

use crate::app::outbox::Shown;
use crate::media;
use crate::memo;
use crate::sound;
use crate::state::{Chat, Kind, Msg, is_new};
use crate::theme::{self, mono, p};

const SIZE: f32 = 13.5;
/// Navnekolonnen, i tegn.
const NAME_COLS: usize = 12;

pub fn clock(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%H:%M").to_string())
        .unwrap_or_default()
}

/// `18.12 22:31`
pub fn stamp(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|t| t.format("%d.%m %H:%M").to_string())
        .unwrap_or_default()
}

fn date_line(ts: i64) -> String {
    const DAYS: [&str; 7] = [
        "mandag", "tirsdag", "onsdag", "torsdag", "fredag", "lørdag", "søndag",
    ];
    const MONTHS: [&str; 12] = [
        "januar",
        "februar",
        "mars",
        "april",
        "mai",
        "juni",
        "juli",
        "august",
        "september",
        "oktober",
        "november",
        "desember",
    ];
    let Some(t) = Local.timestamp_opt(ts, 0).single() else {
        return String::new();
    };
    format!(
        "{} {}. {}",
        DAYS[t.weekday().num_days_from_monday() as usize],
        t.day(),
        MONTHS[t.month0() as usize]
    )
}

/// Husker hvor det sist brukte døgnet begynner og slutter. Å slå opp lokal tid
/// for hver melding i hvert bilde koster mer enn alt annet i lange samtaler.
#[derive(Default)]
struct Day {
    span: std::ops::Range<i64>,
    date: Option<NaiveDate>,
}

impl Day {
    fn date(&mut self, ts: i64) -> Option<NaiveDate> {
        if !self.span.contains(&ts) {
            self.date = Local.timestamp_opt(ts, 0).single().map(|t| t.date_naive());
            let midnight = |d: NaiveDate| {
                let t = d.and_hms_opt(0, 0, 0)?.and_local_timezone(Local);
                Some(t.earliest()?.timestamp())
            };
            // Mangler midnatt (sommertid i noen land), huskes bare dette tidspunktet.
            self.span = self
                .date
                .and_then(|d| Some(midnight(d)?..midnight(d.succ_opt()?)?))
                .filter(|s| s.contains(&ts))
                .unwrap_or(ts..ts.saturating_add(1));
        }
        self.date
    }

    fn same(&mut self, a: i64, b: i64) -> bool {
        self.date(a) == self.date(b)
    }
}

/// Ferdig oppsatt tekst, med plassene der egne emojier og lenker havnet.
pub struct Rich {
    pub job: LayoutJob,
    /// Tegnposisjon og navn på egne emojier. Det er satt av to usynlige tegn til hver.
    emojis: Vec<(usize, String)>,
    /// Tegnområder som er lenker.
    links: Vec<(std::ops::Range<usize>, String)>,
}

/// `**fet**` og lignende: teksten mellom merkene, og resten.
fn between<'a>(rest: &'a str, mark: &str) -> Option<(&'a str, &'a str)> {
    let r = rest.strip_prefix(mark)?;
    let end = r.find(mark).filter(|e| *e > 0)?;
    Some((&r[..end], &r[end + mark.len()..]))
}

/// Navnet i `:navn:` først i teksten, hvis serveren har en slik emoji.
fn custom_emoji<'a>(rest: &'a str, chat: Option<&Chat>) -> Option<(&'a str, &'a str)> {
    let (name, after) = between(rest, ":")?;
    let ok = name.chars().count() <= 32
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
    (ok && chat?.asset("emoji", name).is_some()).then_some((name, after))
}

/// Gjør teksten om til en `LayoutJob` med enkel markdown, nevninger, lenker og emojier.
pub fn rich(text: &str, base: Color32, me: &str, chat: Option<&Chat>) -> Rich {
    let c = p();
    let text = text.replace(rust_chat::protocol::NEWLINE, "\n");
    let mut out = Rich {
        job: LayoutJob::default(),
        emojis: Vec::new(),
        links: Vec::new(),
    };
    let normal = TextFormat {
        font_id: mono(SIZE),
        color: base,
        ..Default::default()
    };
    let me_lower = me.to_lowercase();
    let mut rest = text.as_str();
    let mut buf = String::new();
    let mut line_start = true;
    let put = |job: &mut LayoutJob, buf: &mut String, t: &str, f: TextFormat| {
        if !buf.is_empty() {
            job.append(buf, 0.0, normal.clone());
            buf.clear();
        }
        if !t.is_empty() {
            job.append(t, 0.0, f);
        }
    };
    while let Some(ch) = rest.chars().next() {
        let job = &mut out.job;
        if line_start && let Some(r) = rest.strip_prefix("> ") {
            put(
                job,
                &mut buf,
                "▎ ",
                TextFormat {
                    color: c.line_hi,
                    ..normal.clone()
                },
            );
            rest = r;
            line_start = false;
            continue;
        }
        line_start = false;
        if let Some((t, r)) = between(rest, "```") {
            let t = t.trim_matches('\n');
            let f = TextFormat {
                background: c.select,
                color: c.text,
                ..normal.clone()
            };
            put(job, &mut buf, t, f);
            rest = r;
            continue;
        }
        let styled = [
            (
                "**",
                TextFormat {
                    color: c.accent,
                    ..normal.clone()
                },
            ),
            (
                "__",
                TextFormat {
                    underline: egui::Stroke::new(1.0, base),
                    ..normal.clone()
                },
            ),
            (
                "~~",
                TextFormat {
                    strikethrough: egui::Stroke::new(1.0, base),
                    color: c.dim,
                    ..normal.clone()
                },
            ),
            // Skjult tekst: samme farge som bakgrunnen til man holder pekeren over.
            (
                "||",
                TextFormat {
                    background: c.line,
                    color: c.line,
                    ..normal.clone()
                },
            ),
            (
                "`",
                TextFormat {
                    background: c.select,
                    color: c.hot,
                    ..normal.clone()
                },
            ),
        ];
        if let Some((t, r, f)) = styled
            .iter()
            .find_map(|(m, f)| between(rest, m).map(|(t, r)| (t, r, f)))
        {
            put(job, &mut buf, t, f.clone());
            rest = r;
            continue;
        }
        if let Some((t, r)) = between(rest, "*")
            && !t.starts_with([' ', '*'])
        {
            let f = TextFormat {
                italics: true,
                ..normal.clone()
            };
            put(job, &mut buf, t, f);
            rest = r;
            continue;
        }
        if let Some((name, r)) = custom_emoji(rest, chat) {
            let at = job.text.chars().count() + buf.chars().count();
            let f = TextFormat {
                color: Color32::TRANSPARENT,
                ..normal.clone()
            };
            put(job, &mut buf, "██", f);
            out.emojis.push((at, name.to_string()));
            rest = r;
            continue;
        }
        if rest.starts_with("https://") || rest.starts_with("http://") {
            let len = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let url = rest[..len].trim_end_matches(['.', ',', ')', '!', '?', ';', ':']);
            if url.len() > 10 {
                let at = job.text.chars().count() + buf.chars().count();
                let f = TextFormat {
                    color: c.accent,
                    underline: egui::Stroke::new(1.0, c.line_hi),
                    ..normal.clone()
                };
                put(job, &mut buf, url, f);
                out.links
                    .push((at..at + url.chars().count(), url.to_string()));
                rest = &rest[url.len()..];
                continue;
            }
        }
        if ch == '@' {
            let len = rest[1..]
                .find(|x: char| !(x.is_alphanumeric() || x == '-' || x == '_'))
                .map_or(rest.len(), |i| i + 1);
            if len > 1 {
                // Nevner deg: invertert, som en markert linje i en terminal.
                let is_me = rest[1..len].to_lowercase() == me_lower;
                let f = TextFormat {
                    color: if is_me { c.bg } else { c.accent },
                    background: if is_me {
                        c.accent
                    } else {
                        Color32::TRANSPARENT
                    },
                    ..normal.clone()
                };
                put(job, &mut buf, &rest[..len], f);
                rest = &rest[len..];
                continue;
            }
        }
        line_start = ch == '\n';
        buf.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    put(&mut out.job, &mut buf, "", normal.clone());
    out
}

/// Tegner teksten med emojiene på plass. Gir lenken det ble klikket på.
fn show_rich(ui: &mut egui::Ui, mut r: Rich, shown: usize, chat: &Chat) -> Option<String> {
    let c = p();
    if shown != usize::MAX {
        truncate(&mut r.job, shown);
    }
    r.job.wrap.max_width = ui.available_width();
    let hidden = c.line;
    let (pos, galley, resp) = egui::Label::new(r.job)
        .wrap()
        .sense(Sense::click())
        .layout_in_ui(ui);
    if !ui.is_rect_visible(resp.rect) {
        return None;
    }
    // Skjult tekst vises når pekeren er over meldingen.
    if resp.hovered()
        && galley
            .job
            .sections
            .iter()
            .any(|s| s.format.color == hidden && s.format.background == hidden)
    {
        let mut job = (*galley.job).clone();
        for s in &mut job.sections {
            if s.format.color == hidden && s.format.background == hidden {
                s.format.color = c.text;
            }
        }
        let open = ui.painter().layout_job(job);
        ui.painter().galley(pos, open, c.text);
    } else {
        ui.painter().galley(pos, galley.clone(), c.text);
    }
    let at = |i: usize| {
        galley
            .pos_from_cursor(egui::text::CCursor::new(i))
            .translate(pos.to_vec2())
    };
    for (i, name) in r.emojis.iter().filter(|(i, _)| *i < shown) {
        let (a, b) = (at(*i), at(*i + 2));
        let h = a.height() * 1.15;
        let right = if b.left() > a.left() {
            b.left()
        } else {
            a.left() + h
        };
        let center = pos2((a.left() + right) / 2.0, a.center().y);
        draw_asset(
            ui,
            chat,
            "emoji",
            name,
            Rect::from_center_size(center, Vec2::splat(h)),
        );
    }
    let hover = resp.hover_pos()?;
    let i = galley.cursor_from_pos(hover - pos).index.0;
    let (_, url) = r.links.iter().find(|(range, _)| range.contains(&i))?;
    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    resp.clicked().then(|| url.clone())
}

/// Tegner en emoji eller et klistremerke, eller navnet mens det hentes.
pub fn draw_asset(ui: &egui::Ui, chat: &Chat, kind: &str, name: &str, rect: Rect) {
    let Some(a) = chat.asset(kind, name) else {
        return;
    };
    match media::image(ui.ctx(), &a.file) {
        Some(f) => {
            let k = (rect.width() / f.size.x).min(rect.height() / f.size.y);
            let r = Rect::from_center_size(rect.center(), f.size * k);
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(f.id, r, uv, Color32::WHITE);
        }
        None => {
            ui.painter().rect_filled(rect.shrink(2.0), 2, p().select);
        }
    }
}

/// Kutter en `LayoutJob` til de første `n` tegnene (skrivemaskineffekten).
fn truncate(job: &mut LayoutJob, n: usize) {
    let cut = job
        .text
        .char_indices()
        .nth(n)
        .map_or(job.text.len(), |(i, _)| i);
    job.text.truncate(cut);
    let cut_i = egui::text::ByteIndex(cut);
    job.sections.retain(|s| s.byte_range.start < cut_i);
    for s in &mut job.sections {
        s.byte_range.end = s.byte_range.end.min(cut_i);
    }
}

/// Teksten på én linje uten formatering, til sitater og søketreff.
pub fn plain(text: &str, max: usize) -> String {
    let text = rich(text, Color32::WHITE, "", None).job.text;
    text.replace('\n', " ").chars().take(max).collect()
}

/// Det brukeren gjorde i meldingsloggen.
pub enum Click {
    Profile(String),
    Reply(u64),
    Edit(u64),
    Delete(u64),
    Pin(u64),
    /// Reager med emojien. `true` = superreaksjon.
    React(u64, String, bool),
    /// Åpne emojivelgeren for meldingen.
    Picker(u64),
    Copy(String),
    Jump(u64),
    Link(String),
    View(Attachment),
    Save(Attachment),
    Play(Attachment),
    /// Spill eller stopp en talemelding.
    PlayMemo(Attachment),
    StopSound,
    Older,
}

/// Det loggen husker mellom bildene.
#[derive(Default)]
pub struct Log {
    textures: HashMap<u64, TextureHandle>,
    /// Målte høyder, så meldinger utenfor skjermen ikke må settes opp på nytt,
    /// med bredden som skal til for at høyden fortsatt stemmer (se [`need`]).
    heights: HashMap<u64, (f32, f32)>,
    width: f32,
    /// Bredden er nettopp endret: når høydene skal ryddes, og det smaleste siden sist.
    settle: Option<(f64, f32)>,
    day: Day,
    /// Rull til denne meldingen, og marker den til tidspunktet.
    pub jump: Option<u64>,
    /// Rull til «nye meldinger»-streken neste gang den tegnes.
    pub to_new: bool,
    flash: Option<(u64, f64)>,
    /// Talemeldingen som spilles: nøkkel og hvor langt den er kommet.
    pub playing: Option<(String, std::sync::Arc<sound::Progress>)>,
}

/// Så lenge etter siste breddeendring måles meldingene utenfor skjermen på nytt.
const SETTLE: f64 = 0.25;

impl Log {
    /// Hvor langt talemeldingen `key` er spilt, hvis det er den som spilles.
    pub fn part(&self, key: &str) -> Option<f32> {
        let (k, progress) = self.playing.as_ref()?;
        (k == key).then(|| progress.part())
    }

    /// Mens man drar i vinduet, brukes de gamle høydene utenfor skjermen, ellers
    /// ville alt blitt satt opp på nytt i hvert bilde. Når bredden står stille,
    /// måles det som brytes (eller kan komme til å brytes) på nytt én gang.
    fn resize(&mut self, ui: &egui::Ui, now: f64) {
        let width = ui.available_width();
        if (self.width - width).abs() > 0.5 {
            if !self.heights.is_empty() {
                let narrowest = self.settle.map_or(self.width, |s| s.1.min(self.width));
                self.settle = Some((now + SETTLE, narrowest.min(width)));
            }
            self.width = width;
        }
        let Some((at, narrowest)) = self.settle else {
            return;
        };
        // Skal det rulles til et bestemt sted, må høydene være riktige nå.
        if now >= at || self.jump.is_some() || self.to_new {
            self.heights.retain(|_, (_, need)| *need <= narrowest);
            self.settle = None;
        } else {
            let wait = std::time::Duration::from_secs_f64(at - now);
            ui.ctx().request_repaint_after(wait);
        }
    }
}

/// Alt som påvirker høyden til en melding.
fn layout_key(msg: &Msg, grouped: bool, loaded: bool, assets: usize) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (msg.ts, msg.extra.id, &msg.text, grouped, loaded, assets).hash(&mut h);
    (
        msg.extra.edited,
        msg.extra.pinned,
        msg.extra.reply.is_some(),
    )
        .hash(&mut h);
    for r in &msg.extra.reactions {
        (&r.emoji, r.names.len()).hash(&mut h);
    }
    msg.from.as_ref().map(|f| &f.name).hash(&mut h);
    h.finish()
}

/// Hvor bred loggen må være for at ingen linje i meldingen brytes. Slike
/// meldinger er like høye etter at vindusbredden er endret. Svaret skal heller
/// være for stort enn for lite; uendelig betyr «mål på nytt».
fn need(msg: &Msg, cw: f32) -> f32 {
    // Tid, navnekolonne og strek, og litt å gå på.
    const PREFIX: usize = NAME_COLS + 14;
    let file = msg.extra.file.is_some();
    // Emojier og klistremerker alene tegnes større enn teksten de er skrevet med.
    if file || msg.image.is_some() || msg.text.trim_start().starts_with(':') {
        return f32::INFINITY;
    }
    let mut longest = 0;
    for line in msg.text.split(['\n', '\u{2028}']) {
        let mut cols = 0;
        for ch in line.chars() {
            // Tegn herfra og opp kan være bredere enn en bokstav.
            if ch >= '\u{2000}' {
                return f32::INFINITY;
            }
            cols += 1;
        }
        longest = longest.max(cols);
    }
    if msg.kind == Kind::Action {
        longest += msg.from.as_ref().map_or(0, |f| f.name.chars().count() + 1);
    }
    let text = (PREFIX + longest) as f32 * cw;
    let reactions = PREFIX as f32 * cw + msg.extra.reactions.len() as f32 * 50.0;
    text.max(reactions)
}

/// Emojinavnene hvis meldingen bare består av egne emojier (høyst seks).
fn only_emojis<'a>(text: &'a str, chat: &Chat) -> Option<Vec<&'a str>> {
    let (mut rest, mut names) = (text.trim(), Vec::new());
    while !rest.is_empty() {
        let (name, r) = custom_emoji(rest, Some(chat))?;
        names.push(name);
        rest = r.trim_start();
    }
    (1..=6).contains(&names.len()).then_some(names)
}

/// Tegner meldingene. Gir det brukeren klikket på.
pub fn list(
    ui: &mut egui::Ui,
    msgs: &[Msg],
    chat: &Chat,
    log: &mut Log,
    new_from: Option<u64>,
) -> Vec<Click> {
    let c = p();
    let mut clicks = Vec::new();
    let me = chat.my_name().to_string();
    let now = ui.input(|i| i.time);
    let mut animating = false;
    let cw = ui.fonts_mut(|f| f.glyph_width(&mono(SIZE), 'M'));
    let mut prev: Option<&Msg> = None;
    log.resize(ui, now);
    if log.playing.as_ref().is_some_and(|(_, p)| p.done()) {
        log.playing = None;
    }
    animating |= log.playing.is_some();
    // Taket må være større enn samtalen, ellers måles alt på nytt i hvert bilde.
    if log.heights.len() > 2 * msgs.len().max(10_000) {
        log.heights.clear();
    }
    // Bilder fra `/bilde` lages på nytt fra pikslene, så de trenger ikke samles opp.
    if log.textures.len() > 200 {
        log.textures.clear();
    }

    ui.add_space(8.0);
    let mut new_from = new_from;
    for msg in msgs {
        let blocked = |m: &Msg| {
            m.from
                .as_ref()
                .is_some_and(|f| chat.blocked.contains(&f.name.to_lowercase()))
        };
        if !chat.blocked.is_empty() && blocked(msg) {
            continue;
        }
        if prev.is_none_or(|p| !log.day.same(p.ts, msg.ts)) && msg.ts > 0 {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let w = ui.available_width();
                let label = format!(" {} ", date_line(msg.ts));
                let side = ((w / cw) as usize).saturating_sub(label.chars().count() + 1) / 2;
                let line = "─".repeat(side);
                ui.label(egui::RichText::new(format!("{line}{label}{line}")).color(c.faint));
            });
            ui.add_space(4.0);
        }
        let first_new = new_from.is_some_and(|since| is_new(msg, since, &me));
        if first_new {
            new_from = None;
            let line = ui.horizontal(|ui| {
                let label = " nye meldinger ";
                let cols = (ui.available_width() / cw) as usize;
                let line = "─".repeat(cols.saturating_sub(label.len() + 3));
                ui.label(egui::RichText::new(format!(" {line}{label}──")).color(c.hot));
            });
            if std::mem::take(&mut log.to_new) {
                ui.scroll_to_rect(line.response.rect, Some(egui::Align::TOP));
            }
        }
        let grouped = !first_new
            && msg.extra.reply.is_none()
            && prev.is_some_and(|p| {
                matches!(p.kind, Kind::Chat | Kind::Private { .. })
                    && matches!(msg.kind, Kind::Chat | Kind::Private { .. })
                    && p.from.as_ref().map(|f| &f.name) == msg.from.as_ref().map(|f| &f.name)
                    && msg.ts - p.ts < 300
                    && log.day.same(p.ts, msg.ts)
            });
        prev = Some(msg);

        let picture = msg
            .extra
            .file
            .as_ref()
            .filter(|f| media::is_image(&f.name) && f.size <= media::MAX_AUTO);
        let top = ui.cursor().min.y;
        let loaded = picture.is_some_and(|f| media::loaded(&f.id));
        let key = layout_key(msg, grouped, loaded, chat.assets.len());
        let jump = msg.extra.id > 0 && log.jump == Some(msg.extra.id);
        let clip = ui.clip_rect();
        if let Some(&(h, _)) = log.heights.get(&key)
            && (top + h < clip.top() - 200.0 || top > clip.bottom() + 200.0)
        {
            if jump {
                let r = Rect::from_min_size(pos2(clip.left(), top), vec2(10.0, h));
                ui.scroll_to_rect(r, Some(egui::Align::Center));
                log.jump = None;
                log.flash = Some((msg.extra.id, now + 1.6));
            }
            ui.add_space(h);
            continue;
        }

        // Skrivemaskin: nye meldinger kommer inn over ~0,3 sekunder.
        let age = (now - msg.arrived) as f32;
        let total = msg.text.chars().count();
        let shown = if msg.arrived > 0.0 && age < 0.6 && !msg.extra.edited {
            let dur = (total as f32 * 0.012).clamp(0.08, 0.35);
            let n = ((age / dur).min(1.0) * total as f32) as usize;
            if n < total {
                animating = true;
                n
            } else {
                usize::MAX
            }
        } else {
            usize::MAX
        };

        let bg = ui.painter().add(Shape::Noop);
        let mention = msg.mention
            || (!me.is_empty()
                && msg.kind == Kind::Chat
                && msg
                    .from
                    .as_ref()
                    .is_some_and(|f| !f.name.eq_ignore_ascii_case(&me))
                && msg
                    .text
                    .to_lowercase()
                    .contains(&format!("@{}", me.to_lowercase())));

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(cw);
            let time = if grouped {
                "     ".to_string()
            } else {
                clock(msg.ts)
            };
            ui.label(egui::RichText::new(time).color(c.faint));
            ui.add_space(cw * 2.0);
            match (&msg.kind, &msg.from) {
                (Kind::System, _) | (_, None) => {
                    ui.label(
                        egui::RichText::new(format!("{:>w$}", "-!-", w = NAME_COLS)).color(c.faint),
                    );
                    ui.label(egui::RichText::new(" │ ").color(c.line));
                    let r = rich(&msg.text, c.dim, &me, Some(chat));
                    clicks.extend(show_rich(ui, r, shown, chat).map(Click::Link));
                }
                (Kind::Action, Some(from)) => {
                    ui.label(
                        egui::RichText::new(format!("{:>w$}", "*", w = NAME_COLS)).color(c.accent),
                    );
                    ui.label(egui::RichText::new(" │ ").color(c.line));
                    let r = ui.add(
                        egui::Label::new(
                            egui::RichText::new(&from.name).color(theme::named(&from.color)),
                        )
                        .sense(Sense::click()),
                    );
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        clicks.push(Click::Profile(from.name.clone()));
                    }
                    ui.label(" ");
                    let mut r = rich(&msg.text, c.dim, &me, Some(chat));
                    for s in &mut r.job.sections {
                        s.format.italics = true;
                    }
                    clicks.extend(show_rich(ui, r, shown, chat).map(Click::Link));
                }
                (kind, Some(from)) => {
                    if grouped {
                        ui.label(" ".repeat(NAME_COLS));
                    } else {
                        let job = name_label(chat, from);
                        let r = ui.add(egui::Label::new(job).sense(Sense::click()));
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            clicks.push(Click::Profile(from.name.clone()));
                        }
                    }
                    let sep = if mention { " ▌ " } else { " │ " };
                    ui.label(egui::RichText::new(sep).color(if mention {
                        c.accent
                    } else {
                        c.line
                    }));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
                        if !grouped {
                            tags(ui, chat, kind, &from.name, &me);
                        }
                        if let Some(q) = &msg.extra.reply {
                            let text = plain(&q.text, 90);
                            let line = format!("┌ {}: {text}", q.name);
                            let r = ui.add(
                                egui::Label::new(egui::RichText::new(line).small().color(c.dim))
                                    .truncate()
                                    .sense(Sense::click()),
                            );
                            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                clicks.push(Click::Jump(q.id));
                            }
                        }
                        body(ui, msg, chat, log, &me, shown, picture, &mut clicks);
                        animating |= reactions(ui, msg, chat, &me, now, &mut clicks);
                    });
                }
            }
        });

        let bottom = ui.cursor().min.y;
        if shown == usize::MAX {
            log.heights.insert(key, (bottom - top, need(msg, cw)));
        }
        let rect = Rect::from_min_max(
            pos2(ui.max_rect().left(), top - 1.0),
            pos2(ui.max_rect().right(), bottom + 1.0),
        );
        if jump {
            ui.scroll_to_rect(rect, Some(egui::Align::Center));
            log.jump = None;
            log.flash = Some((msg.extra.id, now + 1.6));
        }
        let flash = log
            .flash
            .filter(|(id, until)| *id == msg.extra.id && *until > now);
        if let Some((_, until)) = flash {
            let a = ((until - now) / 1.6 * 110.0) as u8;
            let color = theme::alpha(c.accent, a);
            ui.painter().set(bg, Shape::rect_filled(rect, 0, color));
            animating = true;
        } else if mention {
            ui.painter().set(bg, Shape::rect_filled(rect, 0, c.select));
        } else if ui.rect_contains_pointer(rect) {
            ui.painter()
                .set(bg, Shape::rect_filled(rect, 0, theme::alpha(c.select, 140)));
        }
        if msg.extra.id > 0 && ui.rect_contains_pointer(rect) {
            toolbar(ui, rect, msg, chat, &me, &mut clicks);
        }
    }
    if !msgs.is_empty() {
        log.to_new = false;
    }
    log.jump = None; // finnes den ikke her, skal den ikke dukke opp senere
    ui.add_space(10.0);
    if animating {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
    clicks
}

/// En melding som ikke er bekreftet ennå.
pub struct Outgoing<'a> {
    pub id: u64,
    pub ts: i64,
    pub shown: &'a Shown,
    /// Hvorfor den ikke ble sendt.
    pub failed: Option<&'a str>,
    pub confirmed: bool,
    /// Skrevet et sted som ikke finnes lenger.
    pub elsewhere: Option<&'a str>,
    pub encrypted: bool,
}

pub enum OutClick {
    Retry,
    Remove,
    Copy(String),
}

/// Egne meldinger på vei, under de andre og i samme kolonner. `last` er den
/// siste ekte meldingen, så navnet ikke gjentas.
pub fn outgoing(
    ui: &mut egui::Ui,
    chat: &Chat,
    last: Option<&Msg>,
    rows: &[Outgoing],
) -> Option<(u64, OutClick)> {
    let c = p();
    let me = chat.me.as_ref()?;
    let cw = ui.fonts_mut(|f| f.glyph_width(&mono(SIZE), 'M'));
    let mut clicked = None;
    let mut grouped = last.is_some_and(|m| {
        matches!(m.kind, Kind::Chat | Kind::Private { .. })
            && m.from.as_ref().is_some_and(|f| f.name == me.name)
            && rows.first().is_some_and(|o| o.ts - m.ts < 300)
    });
    // Lista over meldinger har alt lagt igjen en marg nederst.
    ui.add_space(-10.0);
    for o in rows {
        let grouped_here = grouped && o.shown.reply.is_none() && o.elsewhere.is_none();
        grouped = o.elsewhere.is_none();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(cw);
            let time = if grouped_here {
                "     ".to_string()
            } else {
                clock(o.ts)
            };
            ui.label(egui::RichText::new(time).color(c.faint));
            ui.add_space(cw * 2.0);
            if grouped_here {
                ui.label(" ".repeat(NAME_COLS));
            } else {
                ui.label(name_label(chat, me));
            }
            ui.label(egui::RichText::new(" │ ").color(c.line));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
                let small = |text: String, color| egui::RichText::new(text).small().color(color);
                if let Some(place) = o.elsewhere {
                    ui.label(small(format!("skrevet i {place}"), c.hot));
                }
                if let Some((name, text)) = &o.shown.reply {
                    let line = format!("┌ {name}: {}", plain(text, 90));
                    ui.add(egui::Label::new(small(line, c.dim)).truncate());
                }
                // Blek til den er bekreftet.
                let color = if o.confirmed { c.text } else { c.dim };
                if !o.shown.text.is_empty() {
                    show_rich(
                        ui,
                        rich(&o.shown.text, color, &me.name, Some(chat)),
                        usize::MAX,
                        chat,
                    );
                }
                if let Some(file) = &o.shown.file {
                    ui.label(egui::RichText::new(format!("▤ {file}")).color(color));
                }
                let lock = if o.encrypted { "[e2e] " } else { "" };
                match o.failed {
                    None if o.confirmed => {}
                    None => {
                        ui.label(small(format!("{lock}sendes …"), c.faint));
                    }
                    Some(why) => {
                        ui.add(
                            egui::Label::new(small(format!("{lock}ikke sendt: {why}"), c.hot))
                                .wrap(),
                        );
                        ui.horizontal(|ui| {
                            if o.elsewhere.is_some() {
                                if small_button(ui, "kopier").clicked() {
                                    clicked = Some((o.id, OutClick::Copy(o.shown.text.clone())));
                                }
                            } else if small_button(ui, "prøv igjen").clicked() {
                                clicked = Some((o.id, OutClick::Retry));
                            }
                            ui.add_space(8.0);
                            if small_button(ui, "fjern").clicked() {
                                clicked = Some((o.id, OutClick::Remove));
                            }
                        });
                    }
                }
            });
        });
    }
    ui.add_space(10.0);
    clicked
}

/// Navnet høyrejustert i kolonnen, i stilen brukeren har valgt.
fn name_label(chat: &Chat, from: &rust_chat::Profile) -> LayoutJob {
    let info = chat.card(&from.name, &from.color);
    let name: String = from.name.chars().take(NAME_COLS).collect();
    let color = theme::named(&from.color);
    let mut job = crate::card::name_job(
        &name,
        &info.card.name_style,
        color,
        info.accent2(),
        SIZE,
        None,
    );
    // Fyll ut foran, så navnene står på linje.
    let pad = " ".repeat(NAME_COLS - name.chars().count());
    for s in &mut job.sections {
        let move_by = pad.len();
        s.byte_range = s.byte_range.start + move_by..s.byte_range.end + move_by;
    }
    let space = TextFormat {
        font_id: mono(SIZE),
        ..Default::default()
    };
    let mut all = LayoutJob::default();
    all.append(&pad, 0.0, space);
    all.text.push_str(&job.text);
    all.sections.append(&mut job.sections);
    all
}

fn tags(ui: &mut egui::Ui, chat: &Chat, kind: &Kind, from: &str, me: &str) {
    let mut tags = Vec::new();
    if from == rust_chat::bot::BOT_NAME {
        tags.push("[bot]".to_string());
    }
    if let Kind::Private { to, encrypted } = kind {
        if *encrypted {
            tags.push("[e2e]".into());
        }
        if !to.eq_ignore_ascii_case(me) && !chat.view_is_dm() {
            tags.push(format!("[→ {to}]"));
        } else if !chat.view_is_dm() {
            tags.push("[privat]".into());
        }
    }
    if !tags.is_empty() {
        ui.label(egui::RichText::new(tags.join(" ")).small().color(p().hot));
    }
}

/// Teksten, bildet eller filen i en melding.
#[allow(clippy::too_many_arguments)]
fn body(
    ui: &mut egui::Ui,
    msg: &Msg,
    chat: &Chat,
    log: &mut Log,
    me: &str,
    shown: usize,
    picture: Option<&Attachment>,
    clicks: &mut Vec<Click>,
) {
    let c = p();
    if let Some((w, h, pixels)) = &msg.image {
        let key = image_key(msg);
        let tex = log.textures.entry(key).or_insert_with(|| {
            let img = egui::ColorImage::from_rgb([*w, *h], pixels);
            ui.ctx()
                .load_texture(format!("bilde-{key}"), img, TextureOptions::NEAREST)
        });
        let scale = (220.0 / *w.max(h) as f32).max(1.0);
        ui.add(egui::Image::new((
            tex.id(),
            vec2(*w as f32 * scale, *h as f32 * scale),
        )));
        return;
    }
    let file = msg.extra.file.as_ref();
    let auto = file.is_some_and(|f| msg.text == format!("📎 {}", f.name));
    let sticker = msg
        .text
        .trim()
        .strip_prefix(':')
        .and_then(|t| t.strip_suffix(':'))
        .filter(|n| chat.asset("emoji", n).is_none() && chat.asset("klistremerke", n).is_some());
    if let Some(name) = sticker {
        let (rect, r) = ui.allocate_exact_size(Vec2::splat(150.0), Sense::hover());
        draw_asset(ui, chat, "klistremerke", name, rect);
        r.on_hover_text(name);
    } else if let Some(names) = only_emojis(&msg.text, chat) {
        ui.horizontal(|ui| {
            for n in names {
                let (rect, r) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                draw_asset(ui, chat, "emoji", n, rect);
                r.on_hover_text(format!(":{n}:"));
            }
        });
    } else if !auto {
        let mut r = rich(&msg.text, c.text, me, Some(chat));
        if shown != usize::MAX {
            truncate(&mut r.job, shown);
            let f = TextFormat {
                font_id: mono(SIZE),
                color: c.accent,
                ..Default::default()
            };
            r.job.append("█", 0.0, f);
        }
        clicks.extend(show_rich(ui, r, shown.saturating_add(1), chat).map(Click::Link));
    }
    let mut notes = Vec::new();
    if msg.extra.edited {
        notes.push("(redigert)");
    }
    if msg.extra.pinned {
        notes.push("▲ festet");
    }
    if !notes.is_empty() {
        ui.label(egui::RichText::new(notes.join(" ")).small().color(c.faint));
    }
    if let Some(f) = picture.filter(|f| !media::failed(&f.id)) {
        let frame = media::image(ui.ctx(), &f.id);
        let size = frame.as_ref().map_or(vec2(260.0, 160.0), |f| {
            let max = vec2(ui.available_width().min(420.0), 300.0);
            let k = (max.x / f.size.x).min(max.y / f.size.y).min(1.0);
            (f.size * k).max(Vec2::splat(24.0))
        });
        let (rect, r) = ui.allocate_exact_size(size, Sense::click());
        match frame {
            Some(f) => {
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                ui.painter().image(f.id, rect, uv, Color32::WHITE);
            }
            None => {
                ui.painter().rect_filled(rect, 2, c.select);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "henter bildet …",
                    mono(11.0),
                    c.dim,
                );
            }
        }
        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            clicks.push(Click::View(f.clone()));
        }
    } else if let Some(f) = file.filter(|f| memo::is_memo(&f.name, f.size)) {
        // Får ikke «last ned» plass ved siden av, havner den på neste linje.
        ui.horizontal_wrapped(|ui| {
            // Lyden hentes først når meldingen faktisk vises.
            let next = Rect::from_min_size(ui.cursor().min, vec2(PLAYER_W, PLAYER_H));
            let clip = if ui.is_rect_visible(next) {
                media::memo(ui.ctx(), &f.id)
            } else {
                Ok(None)
            };
            match clip {
                Ok(clip) => {
                    let secs = clip
                        .as_ref()
                        .map_or(f.size.saturating_sub(44) as f32 / 32_000.0, |c| c.secs);
                    let bars = clip.as_ref().map(|c| &c.bars);
                    if memo_player(ui, secs, bars, log.part(&f.id)).clicked() {
                        clicks.push(Click::PlayMemo(f.clone()));
                    }
                }
                Err(()) => {
                    ui.label(egui::RichText::new("♪ talemeldingen kan ikke spilles").color(c.dim));
                }
            }
            ui.add_space(8.0);
            if small_button(ui, "last ned").clicked() {
                clicks.push(Click::Save(f.clone()));
            }
        });
    } else if let Some(f) = file {
        ui.horizontal(|ui| {
            let icon = if media::is_audio(&f.name) {
                "♪"
            } else {
                "▤"
            };
            ui.label(egui::RichText::new(icon).color(c.accent));
            ui.label(egui::RichText::new(&f.name).color(c.text));
            ui.label(
                egui::RichText::new(media::human(f.size))
                    .small()
                    .color(c.dim),
            );
            if media::is_audio(&f.name) && f.size <= media::MAX_AUTO {
                if small_button(ui, "spill").clicked() {
                    clicks.push(Click::Play(f.clone()));
                }
                if small_button(ui, "stopp").clicked() {
                    clicks.push(Click::StopSound);
                }
            }
            if small_button(ui, "last ned").clicked() {
                clicks.push(Click::Save(f.clone()));
            }
        });
    }
}

const PLAYER_W: f32 = 270.0;
const PLAYER_H: f32 = 26.0;

/// Spill/stopp, bølgeform og tid. `part` er satt mens den spilles. Uten
/// `bars` er lyden ikke hentet ennå.
pub fn memo_player(
    ui: &mut egui::Ui,
    secs: f32,
    bars: Option<&[f32; memo::BARS]>,
    part: Option<f32>,
) -> egui::Response {
    let c = p();
    // I smale vinduer krymper bølgeformen, så «last ned» får plass ved siden av.
    let room = ui.available_width();
    let width = (room - 100.0).clamp(150.0, PLAYER_W).min(room.max(110.0));
    let (rect, r) = ui.allocate_exact_size(vec2(width, PLAYER_H), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 3, c.panel);
    let color = if r.hovered() { c.hot } else { c.accent };
    let icon = pos2(rect.left() + 14.0, rect.center().y);
    if part.is_some() {
        let square = Rect::from_center_size(icon, Vec2::splat(9.0));
        painter.rect_filled(square, 1, color);
    } else {
        let points = vec![
            icon + vec2(-4.0, -6.0),
            icon + vec2(6.0, 0.0),
            icon + vec2(-4.0, 6.0),
        ];
        painter.add(Shape::convex_polygon(points, color, egui::Stroke::NONE));
    }
    let step = (width - 80.0) / memo::BARS as f32;
    for i in 0..memo::BARS {
        let h = bars.map_or(0.0, |b| b[i]).clamp(0.0, 1.0) * 18.0 + 2.0;
        let x = rect.left() + 28.0 + i as f32 * step;
        let bar = Rect::from_center_size(pos2(x, rect.center().y), vec2(step * 0.65, h));
        let played = part.is_some_and(|p| (i as f32) < p * memo::BARS as f32);
        painter.rect_filled(bar, 1, if played { c.accent } else { c.faint });
    }
    let shown = part.map_or(secs, |p| p * secs);
    painter.text(
        rect.right_center() - vec2(8.0, 0.0),
        egui::Align2::RIGHT_CENTER,
        memo::time(shown),
        mono(12.0),
        c.text,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Knappen inne i loggen: som `tbtn` ellers, bare mindre.
fn small_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let c = p();
    let label = format!("[ {text} ]");
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(label.clone(), font.clone(), c.dim);
    let (rect, r) = ui.allocate_exact_size(galley.size(), Sense::click());
    let mut color = c.dim;
    if r.hovered() || r.has_focus() {
        color = c.accent;
        ui.painter().rect_filled(rect.expand(1.0), 1, c.select);
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        color,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Reaksjonene under meldingen. Superreaksjoner pulserer. Sann hvis noe beveger seg.
fn reactions(
    ui: &mut egui::Ui,
    msg: &Msg,
    chat: &Chat,
    me: &str,
    now: f64,
    clicks: &mut Vec<Click>,
) -> bool {
    if msg.extra.reactions.is_empty() {
        return false;
    }
    let c = p();
    let mut moving = false;
    ui.add_space(1.0);
    ui.horizontal_wrapped(|ui| {
        for r in &msg.extra.reactions {
            let mine = r.names.iter().any(|n| n.eq_ignore_ascii_case(me));
            let big = !r.supers.is_empty();
            let (rect, resp) = ui.allocate_exact_size(vec2(46.0, 22.0), Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let hover = resp.hovered();
            // Superreaksjoner beveger seg bare når pekeren er der, så appen ellers hviler.
            let t = if big && (hover || ui.ui_contains_pointer()) {
                moving = true;
                now as f32
            } else {
                0.6
            };
            let edge = if big {
                egui::epaint::Hsva::new((t * 0.35).fract(), 0.75, 1.0, 1.0).into()
            } else if mine || hover {
                c.accent
            } else {
                c.line
            };
            ui.painter()
                .rect_filled(rect, 3, if mine { c.select } else { c.panel });
            ui.painter().rect_stroke(
                rect,
                3,
                egui::Stroke::new(if big { 1.5 } else { 1.0 }, edge),
                egui::StrokeKind::Inside,
            );
            let side = if big {
                17.0 + 2.5 * (t * 6.0).sin()
            } else {
                15.0
            };
            let icon =
                Rect::from_center_size(rect.left_center() + vec2(14.0, 0.0), Vec2::splat(side));
            draw_emoji(ui, chat, &r.emoji, icon);
            ui.painter().text(
                rect.right_center() - vec2(7.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                r.names.len().to_string(),
                mono(11.0),
                if mine { c.accent } else { c.dim },
            );
            let who = if r.names.is_empty() {
                "ingen ennå".into()
            } else {
                r.names.join(", ")
            };
            let super_click = ui.input(|i| i.modifiers.shift);
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(format!("{} {who}", r.emoji))
                .clicked()
            {
                clicks.push(Click::React(msg.extra.id, r.emoji.clone(), super_click));
            }
        }
    });
    moving
}

/// En vanlig emoji som tekst, eller en egen (`:navn:`) som bilde.
pub fn draw_emoji(ui: &egui::Ui, chat: &Chat, emoji: &str, rect: Rect) {
    match emoji.strip_prefix(':').and_then(|e| e.strip_suffix(':')) {
        Some(name) => draw_asset(ui, chat, "emoji", name, rect),
        None => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                emoji,
                mono(rect.height() * 0.9),
                p().text,
            );
        }
    }
}

/// Knappene som dukker opp når pekeren er over en melding.
fn toolbar(
    ui: &mut egui::Ui,
    row: Rect,
    msg: &Msg,
    chat: &Chat,
    me: &str,
    clicks: &mut Vec<Click>,
) {
    let c = p();
    let id = msg.extra.id;
    let mine = msg
        .from
        .as_ref()
        .is_some_and(|f| f.name.eq_ignore_ascii_case(me));
    let private = matches!(msg.kind, Kind::Private { .. });
    let sealed = matches!(
        msg.kind,
        Kind::Private {
            encrypted: true,
            ..
        }
    );
    let member = chat.logged_in.is_some();
    let mut buttons: Vec<(&str, &str, Click)> = Vec::new();
    if member {
        for e in ["👍", "😂", "❤"] {
            let tip = "reager (shift = super)";
            buttons.push((e, tip, Click::React(id, e.into(), false)));
        }
        buttons.push(("☺", "velg emoji", Click::Picker(id)));
    }
    // Et svar på en kryptert melding ville gått ukryptert.
    if !sealed {
        buttons.push(("↩", "svar", Click::Reply(id)));
    }
    buttons.push(("⎘", "kopier teksten", Click::Copy(msg.text.clone())));
    if member && !private && (mine || chat.moderates()) {
        let tip = if msg.extra.pinned { "løsne" } else { "fest" };
        buttons.push(("▲", tip, Click::Pin(id)));
    }
    if mine && !sealed {
        buttons.push(("✎", "rediger", Click::Edit(id)));
    }
    if mine || (!private && chat.moderates()) {
        let tip = if ui.input(|i| i.modifiers.shift) {
            "slett nå, uten å spørre (kan ikke angres)"
        } else {
            "slett (shift = uten å spørre)"
        };
        buttons.push(("✖", tip, Click::Delete(id)));
    }
    let size = vec2(26.0, 22.0);
    let w = size.x * buttons.len() as f32 + 6.0;
    let bar = Rect::from_min_size(
        pos2(row.right() - w - 12.0, row.top() - 4.0),
        vec2(w, size.y + 2.0),
    );
    ui.painter().rect_filled(bar, 3, c.panel);
    ui.painter().rect_stroke(
        bar,
        3,
        egui::Stroke::new(1.0, c.line_hi),
        egui::StrokeKind::Inside,
    );
    let shift = ui.input(|i| i.modifiers.shift);
    for (i, (icon, tip, click)) in buttons.into_iter().enumerate() {
        let r = Rect::from_min_size(bar.min + vec2(3.0 + size.x * i as f32, 1.0), size);
        let resp = ui
            .interact(r, ui.scope_id().with(("verktøy", id, i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        if resp.hovered() {
            ui.painter().rect_filled(r, 2, c.select);
        }
        ui.painter().text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            icon,
            mono(13.0),
            match (&click, shift) {
                // Med Shift slettes det uten spørsmål; da skal knappen se farlig ut.
                (Click::Delete(_), true) => c.err,
                _ if resp.hovered() => c.accent,
                _ => c.dim,
            },
        );
        if resp.clicked() {
            clicks.push(match click {
                Click::React(id, e, _) => Click::React(id, e, shift),
                c => c,
            });
        }
    }
}

fn image_key(msg: &Msg) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msg.ts.hash(&mut h);
    msg.from.as_ref().map(|f| &f.name).hash(&mut h);
    if let Some((w, hh, px)) = &msg.image {
        (w, hh, px.len(), px.get(..64)).hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_chat::protocol::Asset;

    #[test]
    fn formatting_links_and_custom_emojis() {
        let chat = Chat {
            assets: vec![Asset {
                kind: "emoji".into(),
                name: "krabbe".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let parse = |t: &str| rich(t, Color32::WHITE, "even", Some(&chat));
        let r = parse("**fet** ~~bort~~ :krabbe: og :ukjent: se https://rust-lang.org/a_b.");
        assert_eq!(
            r.job.text,
            "fet bort ██ og :ukjent: se https://rust-lang.org/a_b."
        );
        assert_eq!(r.emojis, [(9, "krabbe".to_string())]);
        assert_eq!(r.links[0].1, "https://rust-lang.org/a_b");
        let at: String = r
            .job
            .text
            .chars()
            .skip(r.links[0].0.start)
            .take(8)
            .collect();
        assert_eq!(at, "https://");
        // Merker uten slutt er vanlig tekst, og linjeskift blir med.
        for t in ["2 * 3 * 4", "**", "a ` b", "||", "@", ":", "http://"] {
            assert_eq!(parse(t).job.text, t);
        }
        assert_eq!(parse("a\u{2028}> sitat").job.text, "a\n▎ sitat");
        assert_eq!(
            only_emojis(":krabbe: :krabbe:", &chat).map(|n| n.len()),
            Some(2)
        );
        assert_eq!(only_emojis(":krabbe: hei", &chat), None);
    }

    /// En logg uten vindu, rullet slik den er i chatten.
    struct Screen {
        ctx: egui::Context,
        chat: Chat,
        log: Log,
        time: f64,
        new_from: Option<u64>,
        /// Tekstene som ble tegnet innenfor vinduet i siste bilde.
        seen: Vec<String>,
    }

    impl Screen {
        fn new(msgs: usize) -> Self {
            let ctx = egui::Context::default();
            theme::fonts(&ctx);
            let messages = (0..msgs)
                .map(|i| msg(i, &format!("melding-{i};")))
                .collect();
            let chat = Chat {
                messages,
                ..Default::default()
            };
            Self {
                ctx,
                chat,
                log: Log::default(),
                time: 1.0,
                new_from: None,
                seen: Vec::new(),
            }
        }

        fn frames(&mut self, n: usize, width: f32) {
            for _ in 0..n {
                self.time += 1.0 / 60.0;
                let size = vec2(width, 600.0);
                let screen = Rect::from_min_size(pos2(0.0, 0.0), size);
                let raw = egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(self.time),
                    ..Default::default()
                };
                let ctx = self.ctx.clone();
                let mut out = ctx.run_ui(raw, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            list(
                                ui,
                                &self.chat.messages,
                                &self.chat,
                                &mut self.log,
                                self.new_from,
                            )
                        });
                });
                out.textures_delta.clear();
                self.seen = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) if screen.contains(t.pos) && s.clip_rect.contains(t.pos) => {
                            Some(t.galley.text().to_string())
                        }
                        _ => None,
                    })
                    .collect();
            }
        }

        fn sees(&self, text: &str) -> bool {
            self.seen.iter().any(|t| t.contains(text))
        }
    }

    fn msg(i: usize, text: &str) -> Msg {
        Msg {
            from: Some(rust_chat::Profile {
                name: ["Kari", "Ola"][i / 3 % 2].into(),
                color: "cyan".into(),
            }),
            text: text.into(),
            ts: 1_700_000_000 + i as i64 * 60,
            kind: Kind::Chat,
            image: None,
            mention: false,
            extra: rust_chat::protocol::Extra {
                id: i as u64 + 1,
                ..Default::default()
            },
            arrived: 0.0,
        }
    }

    #[test]
    fn scrolls_to_the_right_place_also_after_a_resize() {
        let mut s = Screen::new(400);
        // Noen lange, som brytes forskjellig etter bredden.
        for i in (0..400).step_by(3) {
            s.chat.messages[i].text = format!("melding-{i}; {}", "og så videre ".repeat(12));
        }
        s.frames(4, 900.0);
        assert!(s.sees("melding-399;") && !s.sees("melding-100;"));
        s.log.jump = Some(101);
        s.frames(40, 900.0);
        assert!(s.sees("melding-100;"), "{:?}", s.seen);
        // Smalere vindu, og hopp til et annet sted før det har falt til ro.
        s.frames(2, 640.0);
        s.log.jump = Some(301);
        s.frames(40, 640.0);
        assert!(s.sees("melding-300;"), "{:?}", s.seen);
        s.new_from = Some(msg(200, "").ts as u64 * 1_000_000);
        // Uten id teller klokkeslettet.
        for m in &mut s.chat.messages {
            m.extra.id = 0;
        }
        s.log.to_new = true;
        s.frames(40, 700.0);
        assert!(s.sees("nye meldinger") && s.sees("melding-201;"));
    }

    #[test]
    fn stays_at_the_bottom_while_the_window_is_dragged() {
        let mut s = Screen::new(400);
        for m in &mut s.chat.messages {
            m.text += &" og så videre".repeat(8);
        }
        s.frames(4, 900.0);
        for i in 0..20 {
            s.frames(1, 900.0 - 12.0 * i as f32);
        }
        s.frames(40, 660.0);
        assert!(s.sees("melding-399;"));
        assert!(s.log.settle.is_none());
    }

    #[test]
    fn unwrapped_messages_keep_their_height() {
        let mut s = Screen::new(6);
        s.chat.messages[0].text = "a".repeat(40);
        s.chat.messages[1].text = "**fet** og `kode`\u{2028}> sitat ".to_string() + &"x".repeat(30);
        s.chat.messages[2].kind = Kind::Action;
        s.chat.messages[3].extra.reactions = vec![Default::default(); 7];
        s.frames(3, 1400.0);
        let wide: Vec<(u64, f32, f32)> =
            s.log.heights.iter().map(|(k, v)| (*k, v.0, v.1)).collect();
        assert_eq!(wide.len(), 6);
        // Akkurat så bredt som de sier de trenger, skal de være like høye.
        let need = wide.iter().map(|w| w.2).fold(0.0, f32::max);
        assert!(need < 1400.0, "{need}");
        for (key, height, need) in wide {
            s.log = Log::default();
            s.frames(3, need);
            assert_eq!(s.log.heights[&key].0, height, "bredde {need}");
        }
        assert!(need_of("hei 👋").is_infinite() && need_of(":krabbe:").is_infinite());
    }

    fn need_of(text: &str) -> f32 {
        need(&msg(0, text), 8.0)
    }

    #[test]
    fn remembers_days_correctly() {
        let mut day = Day::default();
        let date = |ts| Local.timestamp_opt(ts, 0).single().map(|t| t.date_naive());
        // Frem og tilbake over flere døgn og begge sommertidsskiftene.
        for start in [1_700_000_000, 1_711_800_000, 1_729_900_000] {
            for i in (0..300).chain((0..300).rev()) {
                let ts = start + i * 977;
                assert_eq!(day.date(ts), date(ts), "{ts}");
            }
        }
        assert_eq!(day.date(i64::MAX), None);
    }
}
