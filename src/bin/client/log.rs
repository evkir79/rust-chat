//! Loggen: meldingene med sitat, fil, avstemning og reaksjoner, og søkefeltet.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use rust_chat::protocol::{Attachment, Extra, NEWLINE, Reaction};
use unicode_width::UnicodeWidthStr;

use crate::app::{App, Entry, Found, color};
use crate::markup;
use crate::theme::Theme;
use crate::ui::{PRIVATE, rounded, trim, typing_line};

/// Avstemningene serveren lager begynner med dette tegnet.
const POLL: char = '📊';
/// Valgene i en avstemning er disse reaksjonene.
pub const NUMBERS: [&str; 9] = ["1️⃣", "2️⃣", "3️⃣", "4️⃣", "5️⃣", "6️⃣", "7️⃣", "8️⃣", "9️⃣"];
/// Kolonnen sitat, fil og reaksjoner rykkes inn til.
const INDENT: usize = 9;

pub fn is_poll(text: &str) -> bool {
    text.starts_with(POLL)
}

/// `1,4 MB`
pub fn human(size: u64) -> String {
    match size {
        0..1024 => format!("{size} B"),
        1024..1_048_576 => format!("{} kB", size / 1024),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.0).replace('.', ","),
    }
}

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    app.rows.borrow_mut().clear();
    if let Some(found) = &app.found {
        draw_found(frame, area, app, found);
        return;
    }
    let t = &app.theme;
    let (title, border) = match &app.view {
        Some(peer) => (
            Line::from(vec![
                format!(" ✉ {peer} ").fg(PRIVATE).bold(),
                format!("· Esc tilbake til #{} ", app.room).fg(t.dim),
            ]),
            PRIVATE,
        ),
        None => (
            Line::from(format!(" #{} ", app.room).fg(t.accent).bold()),
            t.dim,
        ),
    };
    let mut block = rounded(title, border);
    if app.view.is_none() {
        if app.loading_older {
            block = block.title_bottom(Line::from(" henter eldre meldinger… ".fg(t.dim)));
        } else if let Some(typing) = typing_line(app) {
            block = block.title_bottom(typing);
        }
    }
    let inner = block.inner(area);
    let width = inner.width as usize;
    let selected = app.selected.as_ref().map_or(0, |s| s.id);

    let mut lines: Vec<Line> = Vec::new();
    let mut ids: Vec<u64> = Vec::new();
    // Linjene den valgte meldingen dekker.
    let mut chosen = None;
    for e in app.shown() {
        let id = e.id();
        let here = id > 0 && id == selected;
        let start = lines.len();
        lines.extend(entry_lines(e, width, app, here));
        ids.resize(lines.len(), id);
        if here {
            chosen = Some((start, lines.len()));
        }
    }

    let visible = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(visible);
    app.max_scroll.set(max_scroll);
    let mut scroll = app.scroll.min(max_scroll);
    if app.follow.get()
        && let Some((start, end)) = chosen
    {
        // Minste rulling som viser hele meldingen; toppen går foran hvis den er høy.
        let lowest = lines.len() - end;
        let highest = lines.len().saturating_sub(start + visible);
        scroll = scroll.min(lowest).max(highest).min(max_scroll);
    }
    app.shown_scroll.set(scroll);
    if scroll > 0 {
        block = block.title_bottom(
            Line::from(format!(" ↓ {scroll} linjer under · End ").fg(t.dim)).right_aligned(),
        );
    }
    let end = lines.len() - scroll;
    let start = end.saturating_sub(visible);
    *app.rows.borrow_mut() = ids[start..end].to_vec();
    let shown: Vec<Line> = lines.drain(start..end).collect();
    frame.render_widget(Paragraph::new(shown).block(block), area);
}

/// Treffene fra `/søk` og de festede meldingene, i stedet for loggen.
fn draw_found(frame: &mut Frame, area: Rect, app: &App, found: &Found) {
    let t = &app.theme;
    let title = Line::from(vec![
        format!(" {} ", found.title).fg(t.accent).bold(),
        format!("· {} treff ", found.entries.len()).fg(t.dim),
    ]);
    let block = rounded(title, t.accent)
        .title_bottom(Line::from(" ↑↓ rull · Esc lukk ".fg(t.dim)).right_aligned());
    let inner = block.inner(area);
    let mut lines: Vec<Line> = found
        .entries
        .iter()
        .flat_map(|e| entry_lines(e, inner.width as usize, app, false))
        .collect();
    if lines.is_empty() {
        lines.push(Line::from(" Ingen treff.".fg(t.dim).italic()));
    }
    let max = lines.len().saturating_sub(inner.height as usize);
    app.max_scroll.set(max);
    let skip = found.scroll.min(max);
    let shown: Vec<Line> = lines.into_iter().skip(skip).collect();
    frame.render_widget(Paragraph::new(shown).block(block), area);
}

fn time_span(time: &str, t: &Theme) -> Span<'static> {
    Span::styled(format!(" {time} "), Style::new().fg(t.dim))
}

/// Prefikset (tid og avsender) foran første linje; resten rykkes inn like langt.
fn body(
    prefix: Vec<Span<'static>>,
    text: &str,
    style: Style,
    width: usize,
    app: &App,
) -> Vec<Line<'static>> {
    let indent: usize = prefix.iter().map(Span::width).sum();
    let mut prefix = Some(prefix);
    let mut out = Vec::new();
    for line in text.split(NEWLINE) {
        let mut spans = prefix
            .take()
            .unwrap_or_else(|| vec![Span::raw(" ".repeat(indent.min(width / 2)))]);
        spans.extend(markup::render(line, style, &app.theme, app.my_name()));
        out.extend(markup::wrap(spans, width, indent));
    }
    out
}

fn entry_lines(e: &Entry, width: usize, app: &App, selected: bool) -> Vec<Line<'static>> {
    let t = &app.theme;
    let base = Style::new();
    let mut lines = match e {
        Entry::System { time, text } => body(
            vec![time_span(time, t), "• ".fg(t.dim)],
            text,
            Style::new().fg(t.dim).add_modifier(Modifier::ITALIC),
            width,
            app,
        ),
        Entry::Chat {
            time,
            from,
            text,
            mine,
            mention,
            extra,
        } => {
            let c = color(&from.color);
            let marker = match (mine, mention) {
                (true, _) => Span::styled("▸ ", Style::new().fg(c)),
                (_, true) => Span::styled("★ ", Style::new().fg(t.accent).bold()),
                _ => Span::raw("  "),
            };
            let prefix = vec![
                time_span(time, t),
                marker,
                Span::styled(from.name.clone(), Style::new().fg(c).bold()),
                Span::raw("  "),
            ];
            message(prefix, text, extra, base, width, app, selected)
        }
        Entry::Action { time, from, text } => {
            let c = color(&from.color);
            body(
                vec![
                    time_span(time, t),
                    Span::styled("✦ ", Style::new().fg(t.accent)),
                    Span::styled(format!("{} ", from.name), Style::new().fg(c).bold()),
                ],
                &markup::spoilers(text, false),
                base.add_modifier(Modifier::ITALIC),
                width,
                app,
            )
        }
        Entry::Private {
            time,
            from,
            to,
            text,
            mine,
            encrypted,
            extra,
        } => {
            let icon = if *encrypted { "🔒 " } else { "✉ " };
            let who = if *mine {
                format!("du → {to}  ")
            } else {
                format!("{} → deg  ", from.name)
            };
            let prefix = vec![
                time_span(time, t),
                Span::styled(icon, Style::new().fg(PRIVATE)),
                Span::styled(who, Style::new().fg(PRIVATE).bold()),
            ];
            message(prefix, text, extra, base.fg(PRIVATE), width, app, selected)
        }
        Entry::Image {
            time,
            from,
            w,
            h,
            pixels,
        } => {
            let mut out = vec![Line::from(vec![
                time_span(time, t),
                Span::styled("🖼  ", Style::new().fg(t.accent)),
                Span::styled(
                    from.name.clone(),
                    Style::new().fg(color(&from.color)).bold(),
                ),
                Span::styled(" delte et bilde", Style::new().fg(t.dim)),
            ])];
            let px = |x: u16, y: u16| {
                let [r, g, b] = pixels[y as usize * *w as usize + x as usize];
                Color::Rgb(r, g, b)
            };
            for row in 0..h.div_ceil(2) {
                let mut spans = vec![Span::raw("       ")];
                for x in 0..*w {
                    let top = px(x, row * 2);
                    let mut style = Style::new().fg(top);
                    if row * 2 + 1 < *h {
                        style = style.bg(px(x, row * 2 + 1));
                    }
                    spans.push(Span::styled("▀", style));
                }
                out.push(Line::from(spans));
            }
            out
        }
    };
    if selected {
        for line in &mut lines {
            line.style = Style::new().bg(t.mention);
            // En strek i margen, så valget synes også uten farger.
            if let Some(first) = line.spans.first_mut()
                && let Some(rest) = first.content.strip_prefix(' ')
            {
                first.content = format!("▌{rest}").into();
            }
        }
    }
    lines
}

/// En melding med alt den har utenom teksten.
fn message(
    prefix: Vec<Span<'static>>,
    text: &str,
    extra: &Extra,
    style: Style,
    width: usize,
    app: &App,
    selected: bool,
) -> Vec<Line<'static>> {
    let t = &app.theme;
    let dim = Style::new().fg(t.dim);
    let pad = || Span::raw(" ".repeat(INDENT));
    let mut out = Vec::new();

    if let Some(q) = &extra.reply {
        let quote = format!("{}: {}", q.name, markup::quote_spoilers(&q.text));
        let quote = trim(
            &quote.replace(NEWLINE, " "),
            width.saturating_sub(INDENT + 3).max(8),
        );
        out.push(Line::from(vec![
            pad(),
            Span::styled(format!("┌ {quote}"), dim),
        ]));
    }

    let text = markup::spoilers(text, selected);
    let poll = is_poll(&text) && !extra.reactions.is_empty();
    // Uten egen tekst har serveren satt «📎 navn»; fillinja sier det samme.
    let only_file = extra
        .file
        .as_ref()
        .is_some_and(|f| text == format!("📎 {}", f.name));
    if poll {
        let mut choices = text.split(NEWLINE);
        let question = choices.next().unwrap_or_default();
        out.extend(body(prefix, question, style, width, app));
        for choice in choices {
            out.extend(markup::wrap(
                poll_line(choice, extra, app),
                width,
                INDENT + 4,
            ));
        }
    } else if only_file && let Some(f) = &extra.file {
        let indent = prefix.iter().map(Span::width).sum();
        let mut spans = prefix;
        spans.extend(file_spans(f, t));
        out.extend(markup::wrap(spans, width, indent));
    } else {
        out.extend(body(prefix, &text, style, width, app));
    }

    let mut marks = String::new();
    if extra.edited {
        marks.push_str(" (redigert)");
    }
    if extra.pinned {
        marks.push_str(" 📌 festet");
    }
    if !marks.is_empty() {
        match out.last_mut() {
            Some(last) if last.width() + marks.width() <= width => {
                last.spans.push(Span::styled(marks, dim));
            }
            _ => out.push(Line::from(vec![pad(), Span::styled(marks, dim)])),
        }
    }

    if let Some(f) = extra.file.as_ref().filter(|_| !only_file) {
        let mut spans = vec![pad()];
        spans.extend(file_spans(f, t));
        out.extend(markup::wrap(spans, width, INDENT));
    }

    let reactions: Vec<&Reaction> = extra
        .reactions
        .iter()
        .filter(|r| !r.names.is_empty() && !(poll && NUMBERS.contains(&r.emoji.as_str())))
        .collect();
    if !reactions.is_empty() {
        let mut spans = vec![pad()];
        for r in reactions {
            let mine = app
                .my_name()
                .is_some_and(|me| r.names.iter().any(|n| n == me));
            let style = if mine {
                Style::new().fg(t.accent).bold()
            } else {
                dim
            };
            // Talltastene vises som vanlige tall; terminaler tegner dem ulikt bredt.
            let emoji = match NUMBERS.iter().position(|n| *n == r.emoji) {
                Some(i) => format!("[{}]", i + 1),
                None => r.emoji.clone(),
            };
            spans.push(Span::styled(format!("{emoji} {}", r.names.len()), style));
            spans.push(Span::raw("  "));
        }
        out.extend(markup::wrap(spans, width, INDENT));
    }
    out
}

fn file_spans(f: &Attachment, t: &Theme) -> [Span<'static>; 2] {
    [
        Span::styled(format!("📎 {}", f.name), Style::new().fg(t.accent)),
        Span::styled(format!(" · {}", human(f.size)), Style::new().fg(t.dim)),
    ]
}

/// `[2] pizza  ■■ 2`
fn poll_line(choice: &str, extra: &Extra, app: &App) -> Vec<Span<'static>> {
    let t = &app.theme;
    let found = NUMBERS
        .iter()
        .enumerate()
        .find_map(|(i, n)| choice.strip_prefix(n).map(|rest| (i, *n, rest.trim())));
    let Some((i, emoji, label)) = found else {
        return vec![Span::raw(" ".repeat(INDENT)), Span::raw(choice.to_string())];
    };
    let votes = extra.reactions.iter().find(|r| r.emoji == emoji);
    let count = votes.map_or(0, |r| r.names.len());
    let mine = app
        .my_name()
        .is_some_and(|me| votes.is_some_and(|r| r.names.iter().any(|n| n == me)));
    let mut spans = vec![
        Span::raw(" ".repeat(INDENT)),
        Span::styled(format!("[{}] ", i + 1), Style::new().fg(t.dim)),
        Span::raw(format!("{label}  ")),
        Span::styled(
            format!("{} {count}", "■".repeat(count.min(20))),
            Style::new().fg(t.accent),
        ),
    ];
    if mine {
        spans.push(Span::styled(" (din)", Style::new().fg(t.dim)));
    }
    spans
}
