//! Meldingsloggen, satt som i en terminal-IRC-klient: klokkeslett, navnet
//! høyrejustert i en fast kolonne, en strek, og teksten. Nye meldinger
//! skrives inn tegn for tegn. Enkel markdown (**fet**, *kursiv*, `kode`),
//! nevninger i invertert farge og bilder som teksturer.

use std::collections::HashMap;

use chrono::{Datelike, Local, TimeZone};
use eframe::egui::{
    self, Color32, Rect, Sense, Shape, TextFormat, TextureHandle, TextureOptions, Vec2, pos2,
    text::LayoutJob, vec2,
};
use rust_chat::protocol::Attachment;

use crate::media;
use crate::state::{Chat, Kind, Msg};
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

fn same_day(a: i64, b: i64) -> bool {
    let d = |ts| Local.timestamp_opt(ts, 0).single().map(|t| t.date_naive());
    d(a) == d(b)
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
    StopSound,
    Older,
}

/// Det loggen husker mellom bildene.
#[derive(Default)]
pub struct Log {
    textures: HashMap<u64, TextureHandle>,
    /// Målte høyder, så meldinger utenfor skjermen ikke må settes opp på nytt.
    heights: HashMap<u64, f32>,
    width: f32,
    /// Rull til denne meldingen, og marker den til tidspunktet.
    pub jump: Option<u64>,
    flash: Option<(u64, f64)>,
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
pub fn list(ui: &mut egui::Ui, msgs: &[Msg], chat: &Chat, log: &mut Log) -> Vec<Click> {
    let c = p();
    let mut clicks = Vec::new();
    let me = chat.my_name().to_string();
    let now = ui.input(|i| i.time);
    let mut animating = false;
    let cw = ui.fonts_mut(|f| f.glyph_width(&mono(SIZE), 'M'));
    let mut prev: Option<&Msg> = None;
    if (log.width - ui.available_width()).abs() > 0.5 {
        log.width = ui.available_width();
        log.heights.clear();
    }
    if log.heights.len() > 20_000 {
        log.heights.clear();
    }

    ui.add_space(8.0);
    for msg in msgs {
        let blocked = |m: &Msg| {
            m.from
                .as_ref()
                .is_some_and(|f| chat.blocked.contains(&f.name.to_lowercase()))
        };
        if !chat.blocked.is_empty() && blocked(msg) {
            continue;
        }
        if prev.is_none_or(|p| !same_day(p.ts, msg.ts)) && msg.ts > 0 {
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
        let grouped = msg.extra.reply.is_none()
            && prev.is_some_and(|p| {
                matches!(p.kind, Kind::Chat | Kind::Private { .. })
                    && matches!(msg.kind, Kind::Chat | Kind::Private { .. })
                    && p.from.as_ref().map(|f| &f.name) == msg.from.as_ref().map(|f| &f.name)
                    && msg.ts - p.ts < 300
                    && same_day(p.ts, msg.ts)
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
        if let Some(h) = log.heights.get(&key)
            && (top + h < clip.top() - 200.0 || top > clip.bottom() + 200.0)
        {
            let h = *h;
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
            log.heights.insert(key, bottom - top);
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
    log.jump = None; // finnes den ikke her, skal den ikke dukke opp senere
    ui.add_space(10.0);
    if animating {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(33));
    }
    clicks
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

fn small_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let c = p();
    let r = ui.add(
        egui::Label::new(
            egui::RichText::new(format!("[ {text} ]"))
                .small()
                .color(c.accent),
        )
        .sense(Sense::click()),
    );
    if r.hovered() {
        ui.painter()
            .rect_filled(r.rect.expand(1.0), 1, theme::alpha(c.accent, 40));
    }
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
        buttons.push(("✖", "slett (shift = uten å spørre)", Click::Delete(id)));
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
            if resp.hovered() { c.accent } else { c.dim },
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
}
