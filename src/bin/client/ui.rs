//! Tegning av skjermen med ratatui.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use rust_chat::LOGO;
use rust_chat::protocol::{CANVAS_H, CANVAS_W};

use crate::app::{App, Entry, canvas_color, color};
use crate::markup;
use crate::theme::Theme;

const SIDEBAR_WIDTH: u16 = 26;
const PRIVATE: Color = Color::Rgb(200, 150, 255);

/// Hvor alt ligger på skjermen. Brukes både til tegning og til å forstå museklikk.
pub struct Areas {
    pub header: Rect,
    pub big_logo: bool,
    pub log: Rect,
    pub canvas: Option<Rect>,
    pub rooms: Option<Rect>,
    pub conversations: Option<Rect>,
    pub game: Option<Rect>,
    pub users: Option<Rect>,
    pub input: Rect,
    pub footer: Rect,
}

pub fn layout(area: Rect, app: &App) -> Areas {
    let logo_width = LOGO[0].chars().count() as u16;
    let big_logo = area.width >= logo_width + 2 && area.height >= 28;
    let [header, body, input, footer] = Layout::vertical([
        Constraint::Length(if big_logo { LOGO.len() as u16 + 1 } else { 1 }),
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(area);

    let (main, side) = if area.width >= 64 {
        let [main, side] =
            Layout::horizontal([Constraint::Min(20), Constraint::Length(SIDEBAR_WIDTH)])
                .areas(body);
        (main, Some(side))
    } else {
        (body, None)
    };

    let (canvas, log) = if app.canvas_open && main.height > CANVAS_H as u16 + 5 {
        let [c, log] =
            Layout::vertical([Constraint::Length(CANVAS_H as u16 + 2), Constraint::Min(3)])
                .areas(main);
        let width = (CANVAS_W as u16 * 2 + 2).min(c.width);
        (Some(Rect { width, ..c }), log)
    } else {
        (None, main)
    };

    let (mut rooms, mut conversations, mut game, mut users) = (None, None, None, None);
    if let Some(side) = side {
        let room_h = (app.rooms.len() as u16 + 2).clamp(3, 8);
        let conv_h = if app.logged_in.is_some() {
            (app.conversations.len().max(1) as u16 + 2).min(8)
        } else {
            0
        };
        let game_h = if app.game.is_some() { 9 } else { 0 };
        let [r, c, g, u] = Layout::vertical([
            Constraint::Length(room_h),
            Constraint::Length(conv_h),
            Constraint::Length(game_h),
            Constraint::Min(3),
        ])
        .areas(side);
        rooms = Some(r);
        conversations = (conv_h > 0).then_some(c);
        game = (game_h > 0).then_some(g);
        users = Some(u);
    }

    Areas {
        header,
        big_logo,
        log,
        canvas,
        rooms,
        conversations,
        game,
        users,
        input,
        footer,
    }
}

pub fn draw(frame: &mut Frame, app: &App) {
    if app.in_intro() {
        draw_intro(frame, app);
        return;
    }
    let a = layout(frame.area(), app);
    draw_header(frame, a.header, a.big_logo, &app.theme);
    draw_log(frame, a.log, app);
    if let Some(r) = a.canvas {
        draw_canvas(frame, r, app);
    }
    if let Some(r) = a.conversations {
        draw_conversations(frame, r, app);
    }
    if let Some(r) = a.rooms {
        draw_rooms(frame, r, app);
    }
    if let Some(r) = a.game {
        draw_game(frame, r, app);
    }
    if let Some(r) = a.users {
        draw_users(frame, r, app);
    }
    draw_input(frame, a.input, app);
    draw_footer(frame, a.footer, app);
    draw_menu(frame, a.input, app);
}

/// Kommandomenyen som spretter opp over skrivefeltet når du skriver `/`.
fn draw_menu(frame: &mut Frame, input: Rect, app: &App) {
    let menu = app.menu();
    if menu.is_empty() {
        return;
    }
    let t = &app.theme;
    let max_rows = input.y.saturating_sub(2).min(10) as usize;
    if max_rows == 0 {
        return;
    }
    let selected = app.menu_index.min(menu.len() - 1);
    // Rull lista så den valgte alltid er synlig.
    let first = selected.saturating_sub(max_rows - 1);
    let usage_w = menu
        .iter()
        .map(|c| c.usage().chars().count())
        .max()
        .unwrap_or(0);
    let lines: Vec<Line> = menu
        .iter()
        .enumerate()
        .skip(first)
        .take(max_rows)
        .map(|(i, c)| {
            let (cmd_style, help_style) = if i == selected {
                let bg = Style::new().bg(t.accent).fg(Color::Black);
                (bg.bold(), bg)
            } else {
                (Style::new().fg(t.accent).bold(), Style::new().fg(t.dim))
            };
            Line::from(vec![
                Span::styled(format!(" {:<usage_w$}  ", c.usage()), cmd_style),
                Span::styled(format!("{} ", c.help), help_style),
            ])
        })
        .collect();
    let width = lines.iter().map(Line::width).max().unwrap_or(0).max(34) as u16 + 2;
    let height = lines.len() as u16 + 2;
    let area = Rect {
        x: input.x + 1,
        y: input.y - height,
        width: width.min(input.width.saturating_sub(2)),
        height,
    };
    let block = rounded(Line::from(" kommandoer ".fg(t.accent).bold()), t.accent)
        .title_bottom(Line::from(" ↑↓ velg · Enter/Tab · Esc lukk ".fg(t.dim)).right_aligned());
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Logoen tegnes inn kolonne for kolonne med en lysende kant, så kommer undertittelen.
fn draw_intro(frame: &mut Frame, app: &App) {
    let t = &app.theme;
    let area = frame.area();
    let p = app.intro_progress();
    let logo_w = LOGO[0].chars().count();
    let fits = area.width as usize >= logo_w + 2 && area.height >= 10;
    // Hvor langt logoen er avdekket (0.0–1.2: litt ekstra for at kanten skal gli ut).
    let reveal = (p / 0.7).min(1.0) * 1.2;

    let mut lines: Vec<Line> = Vec::new();
    if fits {
        for row in LOGO {
            let spans: Vec<Span> = row
                .chars()
                .enumerate()
                .map(|(x, ch)| {
                    let pos = x as f32 / logo_w as f32;
                    // Litt forskyvning per rad gir en skrå kant.
                    if pos > reveal - 0.05 {
                        return Span::raw(" ");
                    }
                    let edge = reveal - pos < 0.08;
                    let fg = if edge {
                        Color::White
                    } else if ch == '█' {
                        t.gradient(pos)
                    } else {
                        t.shadow
                    };
                    Span::styled(ch.to_string(), Style::new().fg(fg))
                })
                .collect();
            lines.push(Line::from(spans).centered());
        }
    } else {
        let title = "▲ RUST CHAT";
        let n = (title.chars().count() as f32 * (p / 0.6).min(1.0)) as usize;
        lines.push(
            Line::from(title.chars().take(n).collect::<String>())
                .fg(t.accent)
                .bold()
                .centered(),
        );
    }
    lines.push(Line::raw(""));
    let subtitle = "chat i terminalen · skrevet i Rust 🦀";
    let shown = ((p - 0.6).max(0.0) / 0.3 * subtitle.chars().count() as f32) as usize;
    lines.push(
        Line::from(subtitle.chars().take(shown).collect::<String>())
            .fg(t.dim)
            .centered(),
    );
    // Versjonen dukker opp til slutt, så man ser hvilken klient man kjører.
    if p > 0.9 {
        lines.push(Line::raw(""));
        lines.push(
            Line::from(format!("v{}", env!("CARGO_PKG_VERSION")))
                .fg(t.shadow)
                .centered(),
        );
    }

    let h = lines.len() as u16;
    let y = area.y + area.height.saturating_sub(h) / 2;
    frame.render_widget(
        Paragraph::new(lines),
        Rect {
            y,
            height: h.min(area.height),
            ..area
        },
    );
}

/// Logoen i ANSI Shadow-stil med fargeovergang; skyggestrekene i mørkere farge.
fn draw_header(frame: &mut Frame, area: Rect, big: bool, t: &Theme) {
    if !big {
        let title = "RUST CHAT";
        let mut spans = vec![" ▲ ".fg(t.accent).bold()];
        let n = title.len() as f32;
        spans.extend(title.chars().enumerate().map(|(i, c)| {
            Span::styled(
                c.to_string(),
                Style::new().fg(t.gradient(i as f32 / n)).bold(),
            )
        }));
        frame.render_widget(Line::from(spans), area);
        return;
    }
    let w = LOGO[0].chars().count() as f32;
    let lines: Vec<Line> = LOGO
        .iter()
        .map(|row| {
            let spans: Vec<Span> = row
                .chars()
                .enumerate()
                .map(|(x, c)| {
                    let fg = if c == '█' {
                        t.gradient(x as f32 / w)
                    } else {
                        t.shadow
                    };
                    Span::styled(c.to_string(), Style::new().fg(fg))
                })
                .collect();
            Line::from(spans).centered()
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn rounded(title: Line<'static>, border: Color) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(border))
        .title(title)
}

/// «kari skriver…» med prikker som går rundt.
fn typing_line(app: &App) -> Option<Line<'static>> {
    let names = app.typing_now();
    if names.is_empty() {
        return None;
    }
    let who = match names.as_slice() {
        [one] => format!("{one} skriver"),
        [a, b] => format!("{a} og {b} skriver"),
        _ => format!("{} personer skriver", names.len()),
    };
    let dots = (app.started.elapsed().as_millis() / 300 % 4) as usize;
    Some(Line::from(
        format!(" {who}{:<3} ", ".".repeat(dots))
            .fg(app.theme.accent)
            .italic(),
    ))
}

fn draw_log(frame: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let (title, border, entries) = match &app.view {
        Some(peer) => (
            Line::from(vec![
                format!(" ✉ {peer} ").fg(PRIVATE).bold(),
                format!("· Esc tilbake til #{} ", app.room).fg(t.dim),
            ]),
            PRIVATE,
            &app.dm_entries,
        ),
        None => (
            Line::from(format!(" #{} ", app.room).fg(t.accent).bold()),
            t.dim,
            &app.entries,
        ),
    };
    let mut block = rounded(title, border);
    if app.view.is_none()
        && let Some(typing) = typing_line(app)
    {
        block = block.title_bottom(typing);
    }
    let inner = block.inner(area);
    let width = inner.width as usize;
    let lines: Vec<Line> = entries
        .iter()
        .flat_map(|e| entry_lines(e, width, app))
        .collect();

    let visible = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(visible);
    app.max_scroll.set(max_scroll);
    let scroll = app.scroll.min(max_scroll);
    if scroll > 0 {
        block = block.title_bottom(
            Line::from(format!(" ↓ {scroll} linjer under · End ").fg(t.dim)).right_aligned(),
        );
    }
    let end = lines.len() - scroll;
    let start = end.saturating_sub(visible);
    let shown: Vec<Line> = lines[start..end].to_vec();
    frame.render_widget(Paragraph::new(shown).block(block), area);
}

fn time_span(time: &str, t: &Theme) -> Span<'static> {
    Span::styled(format!(" {time} "), Style::new().fg(t.dim))
}

fn entry_lines(e: &Entry, width: usize, app: &App) -> Vec<Line<'static>> {
    let t = &app.theme;
    let me = app.my_name();
    let base = Style::new();
    let with_prefix = |prefix: Vec<Span<'static>>, body: Vec<Span<'static>>| {
        let indent: usize = prefix.iter().map(Span::width).sum();
        let mut all = prefix;
        all.extend(body);
        markup::wrap(all, width, indent)
    };
    match e {
        Entry::System { time, text } => with_prefix(
            vec![time_span(time, t)],
            vec![Span::styled(
                format!("• {text}"),
                Style::new().fg(t.dim).add_modifier(Modifier::ITALIC),
            )],
        ),
        Entry::Chat {
            time,
            from,
            text,
            mine,
            mention,
        } => {
            let c = color(&from.color);
            let marker = match (mine, mention) {
                (true, _) => Span::styled("▸ ", Style::new().fg(c)),
                (_, true) => Span::styled("★ ", Style::new().fg(t.accent).bold()),
                _ => Span::raw("  "),
            };
            with_prefix(
                vec![
                    time_span(time, t),
                    marker,
                    Span::styled(from.name.clone(), Style::new().fg(c).bold()),
                    Span::raw("  "),
                ],
                markup::render(text, base, t, me),
            )
        }
        Entry::Action { time, from, text } => {
            let c = color(&from.color);
            with_prefix(
                vec![
                    time_span(time, t),
                    Span::styled("✦ ", Style::new().fg(t.accent)),
                    Span::styled(format!("{} ", from.name), Style::new().fg(c).bold()),
                ],
                markup::render(text, base.add_modifier(Modifier::ITALIC), t, me),
            )
        }
        Entry::Private {
            time,
            from,
            to,
            text,
            mine,
            encrypted,
        } => {
            let icon = if *encrypted { "🔒 " } else { "✉ " };
            let who = if *mine {
                format!("du → {to}  ")
            } else {
                format!("{} → deg  ", from.name)
            };
            with_prefix(
                vec![
                    time_span(time, t),
                    Span::styled(icon, Style::new().fg(PRIVATE)),
                    Span::styled(who, Style::new().fg(PRIVATE).bold()),
                ],
                markup::render(text, base.fg(PRIVATE), t, me),
            )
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
    }
}

fn draw_canvas(frame: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let title = Line::from(" 🎨 tegnebrett ".fg(t.accent).bold());
    let block = rounded(title, t.accent).title_bottom(
        Line::from(" klikk/dra tegner · høyreklikk visker · /tøm ".fg(t.dim)).centered(),
    );
    let lines: Vec<Line> = (0..CANVAS_H)
        .map(|y| {
            Line::from(
                (0..CANVAS_W)
                    .map(|x| match canvas_color(app.canvas[y * CANVAS_W + x]) {
                        Some(c) => Span::styled("██", Style::new().fg(c)),
                        None => Span::styled("· ", Style::new().fg(Color::Rgb(60, 60, 70))),
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// Hvilken rute på tegnebrettet et klikk på (x, y) traff.
pub fn canvas_cell(area: Rect, x: u16, y: u16) -> Option<(u16, u16)> {
    let cx = x.checked_sub(area.x + 1)? / 2;
    let cy = y.checked_sub(area.y + 1)?;
    (cx < CANVAS_W as u16 && cy < CANVAS_H as u16).then_some((cx, cy))
}

/// Hvilket rom i romlista et klikk på linje `y` traff.
pub fn room_at(area: Rect, app: &App, y: u16) -> Option<String> {
    let i = y.checked_sub(area.y + 1)? as usize;
    app.rooms.get(i).map(|r| r.name.clone())
}

fn draw_rooms(frame: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let lines: Vec<Line> = app
        .rooms
        .iter()
        .map(|r| {
            let here = r.name == app.room;
            let style = if here {
                Style::new().fg(t.accent).bold()
            } else {
                Style::new()
            };
            Line::from(vec![
                Span::styled(if here { " ▸ #" } else { "   #" }, style),
                Span::styled(r.name.clone(), style),
                Span::styled(format!("  {}", r.users), Style::new().fg(t.dim)),
            ])
        })
        .collect();
    let title = Line::from(" rom · /join ".fg(t.dim));
    frame.render_widget(Paragraph::new(lines).block(rounded(title, t.dim)), area);
}

fn draw_game(frame: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let Some(g) = &app.game else { return };
    let cells: Vec<char> = g.board.chars().collect();
    let my_turn = app.my_turn();
    let x_color = Color::Rgb(239, 83, 80);
    let o_color = Color::Rgb(100, 149, 247);

    let mut lines = vec![Line::from(vec![
        Span::styled(" X ", Style::new().fg(x_color).bold()),
        Span::raw(trim(&g.x, 8)),
        Span::styled("  O ", Style::new().fg(o_color).bold()),
        Span::raw(trim(&g.o, 8)),
    ])];
    for row in 0..3 {
        let mut spans = vec![Span::raw("    ")];
        for col in 0..3 {
            let i = row * 3 + col;
            let (text, mut style) = match cells.get(i) {
                Some('X') => (" X ".to_string(), Style::new().fg(x_color).bold()),
                Some('O') => (" O ".to_string(), Style::new().fg(o_color).bold()),
                _ => (format!(" {} ", i + 1), Style::new().fg(t.dim)),
            };
            if my_turn && i == app.game_cursor {
                style = style.bg(t.accent).fg(Color::Black);
            }
            spans.push(Span::styled(text, style));
            if col < 2 {
                spans.push(Span::styled("│", Style::new().fg(t.dim)));
            }
        }
        lines.push(Line::from(spans));
        if row < 2 {
            lines.push(Line::from("    ───┼───┼───".fg(t.dim)));
        }
    }
    let status = match (&g.winner, g.over) {
        (Some(w), _) => format!(" 🏆 {w} vant!"),
        (None, true) => " 🤝 uavgjort".into(),
        _ if my_turn => " din tur! piler + Enter".into(),
        _ => format!(" {} sin tur", trim(&g.turn, 12)),
    };
    lines.push(Line::from(status.fg(t.accent)));
    let title = Line::from(" tre på rad ".fg(t.accent).bold());
    frame.render_widget(Paragraph::new(lines).block(rounded(title, t.accent)), area);
}

fn trim(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max - 1).chain(['…']).collect()
    }
}

fn draw_users(frame: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let title = Line::from(format!(" her ({}) ", app.users.len()).fg(t.dim));
    let me = app.my_name();
    let typing = app.typing_now();
    let lines: Vec<Line> = app
        .users
        .iter()
        .map(|u| {
            let c = color(&u.color);
            let mut spans = vec![
                Span::styled(" ● ", Style::new().fg(c)),
                Span::styled(u.name.clone(), Style::new().fg(c).bold()),
            ];
            if u.name == rust_chat::bot::BOT_NAME {
                spans.push(Span::styled(" 🤖", Style::new()));
            }
            if Some(u.name.as_str()) == me {
                spans.push(Span::styled(" (deg)", Style::new().fg(t.dim)));
            } else if typing.contains(&u.name.as_str()) {
                spans.push(Span::styled(" ✎", Style::new().fg(t.accent)));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).block(rounded(title, t.dim)), area);
}

/// `/logginn even hemmelig` vises som `/logginn even ••••••••`.
pub fn mask_password(input: &str) -> String {
    for cmd in ["/logginn ", "/registrer "] {
        if let Some(rest) = input.strip_prefix(cmd)
            && let Some((name, password)) = rest.split_once(' ')
        {
            return format!("{cmd}{name} {}", "•".repeat(password.chars().count()));
        }
    }
    input.to_string()
}

fn draw_conversations(frame: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let unread: usize = app.conversations.iter().map(|c| c.unread).sum();
    let title = if unread > 0 {
        Line::from(vec![
            " samtaler ".fg(t.dim),
            format!("{unread} nye ").fg(PRIVATE).bold(),
        ])
    } else {
        Line::from(" samtaler · /dm ".fg(t.dim))
    };
    let lines: Vec<Line> = if app.conversations.is_empty() {
        vec![Line::from(" /dm <navn> starter en".fg(t.dim).italic())]
    } else {
        app.conversations
            .iter()
            .map(|c| {
                let open = app
                    .view
                    .as_deref()
                    .is_some_and(|v| v.eq_ignore_ascii_case(&c.name));
                let style = if open || c.unread > 0 {
                    Style::new().fg(PRIVATE).bold()
                } else {
                    Style::new()
                };
                let mut spans = vec![
                    Span::styled(if open { " ▸ ✉ " } else { "   ✉ " }, style),
                    Span::styled(c.name.clone(), style),
                ];
                if c.unread > 0 {
                    spans.push(Span::styled(
                        format!("  {}", c.unread),
                        Style::new().fg(Color::Black).bg(PRIVATE).bold(),
                    ));
                }
                Line::from(spans)
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(lines).block(rounded(title, t.dim)), area);
}

/// Hvilken samtale i sidepanelet et klikk på linje `y` traff.
pub fn conversation_at(area: Rect, app: &App, y: u16) -> Option<String> {
    let i = y.checked_sub(area.y + 1)? as usize;
    app.conversations.get(i).map(|c| c.name.clone())
}

fn draw_input(frame: &mut Frame, area: Rect, app: &App) {
    let c = app.my_color();
    let who = app.me.as_ref().map_or("melding".into(), |p| p.name.clone());
    let mut title = vec![format!(" ✎ {who} ").fg(c).bold()];
    if app.logged_in.is_some() {
        title.push("✓ ".fg(app.theme.dim));
    }
    if let Some(peer) = &app.view {
        title.push(format!("→ {peer} ").fg(PRIVATE));
    }
    let title = Line::from(title);
    let block = rounded(title, c).padding(Padding::horizontal(1));
    let inner_w = area.width.saturating_sub(4) as usize;

    // Vis slutten av teksten hvis den er lengre enn feltet. Passord vises som prikker.
    let chars: Vec<char> = mask_password(&app.input).chars().collect();
    let skip = chars.len().saturating_sub(inner_w.saturating_sub(1));
    let shown: String = chars[skip..].iter().collect();
    let text = if app.input.is_empty() {
        Line::from(
            "skriv en melding, eller / for kommandoer"
                .fg(app.theme.dim)
                .italic(),
        )
    } else {
        Line::from(shown.clone())
    };
    frame.render_widget(Paragraph::new(text).block(block), area);

    let x = area.x + 2 + unicode_width::UnicodeWidthStr::width(shown.as_str()) as u16;
    frame.set_cursor_position((x.min(area.right().saturating_sub(3)), area.y + 1));
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    let t = &app.theme;
    let key = |k: &'static str| k.fg(t.accent).bold();
    let txt = |s: &'static str| s.fg(t.dim);
    let help = Line::from(vec![
        key(" /"),
        txt(" kommandoer  "),
        key("Enter"),
        txt(" send  "),
        key("Tab"),
        txt(" fullfør  "),
        key("PgUp/PgDn"),
        txt(" rull  "),
        key("Esc"),
        txt(" avslutt"),
    ]);
    let mut status = Vec::new();
    status.push(format!("v{} ", env!("CARGO_PKG_VERSION")).fg(t.dim));
    if app.unseen > 0 {
        status.push(Span::styled(
            format!("🔔 {} ", app.unseen),
            Style::new().fg(t.accent).bold(),
        ));
    }
    if app.connected {
        status.push("● ".green());
        status.push(format!("{} ", app.server).fg(t.dim));
    } else {
        status.push("● ".red());
        status.push("frakoblet ".fg(t.dim));
    }
    let status = Line::from(status);
    // Statusen vises bare når den får plass ved siden av hjelpeteksten.
    if help.width() + status.width() < area.width as usize {
        frame.render_widget(status.right_aligned(), area);
    }
    frame.render_widget(help, area);
}
