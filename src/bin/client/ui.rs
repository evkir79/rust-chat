//! Tegning av skjermen med ratatui.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};
use rust_chat::LOGO;

use crate::app::{App, Entry, color};

pub const ACCENT: Color = Color::Rgb(247, 118, 72);
const SHADOW: Color = Color::Rgb(150, 70, 45);
const DIM: Color = Color::Rgb(110, 116, 134);
const SIDEBAR_WIDTH: u16 = 24;

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let logo_width = LOGO[0].chars().count() as u16;
    let big_logo = area.width >= logo_width + 2 && area.height >= 22;

    let [header, body, input, footer] = Layout::vertical([
        Constraint::Length(if big_logo { LOGO.len() as u16 + 1 } else { 1 }),
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(area);

    draw_header(frame, header, big_logo);

    if area.width >= 60 {
        let [log, side] =
            Layout::horizontal([Constraint::Min(20), Constraint::Length(SIDEBAR_WIDTH)])
                .areas(body);
        draw_log(frame, log, app);
        draw_users(frame, side, app);
    } else {
        draw_log(frame, body, app);
    }

    draw_input(frame, input, app);
    draw_footer(frame, footer, app);
}

/// Logoen i ANSI Shadow-stil: blokkene i oransje, skyggestrekene mørkere.
fn draw_header(frame: &mut Frame, area: Rect, big: bool) {
    if !big {
        let small = Line::from(vec![" ▲ ".fg(ACCENT).bold(), "RUST CHAT".fg(ACCENT).bold()]);
        frame.render_widget(small, area);
        return;
    }
    let lines: Vec<Line> = LOGO
        .iter()
        .map(|row| {
            let spans: Vec<Span> = row
                .chars()
                .map(|c| {
                    let fg = if c == '█' { ACCENT } else { SHADOW };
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

fn draw_log(frame: &mut Frame, area: Rect, app: &App) {
    let block = rounded(Line::from(" meldinger ".fg(DIM)), DIM);
    let visible = block.inner(area).height as usize;
    let lines: Vec<Line> = app
        .entries
        .iter()
        .skip(app.entries.len().saturating_sub(visible))
        .map(entry_line)
        .collect();
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn entry_line(e: &Entry) -> Line<'_> {
    match e {
        Entry::System { time, text } => Line::from(vec![
            Span::styled(format!(" {time} "), Style::new().fg(DIM)),
            Span::styled(
                format!("• {text}"),
                Style::new().fg(DIM).add_modifier(Modifier::ITALIC),
            ),
        ]),
        Entry::Chat {
            time,
            name,
            color,
            text,
            mine,
        } => {
            let marker = if *mine { "▸ " } else { "  " };
            Line::from(vec![
                Span::styled(format!(" {time} "), Style::new().fg(DIM)),
                Span::styled(marker, Style::new().fg(*color)),
                Span::styled(name.as_str(), Style::new().fg(*color).bold()),
                Span::raw("  "),
                Span::raw(text.as_str()),
            ])
        }
    }
}

fn draw_users(frame: &mut Frame, area: Rect, app: &App) {
    let title = Line::from(format!(" pålogget ({}) ", app.users.len()).fg(DIM));
    let me = app.me.as_ref().map(|p| p.name.as_str());
    let lines: Vec<Line> = app
        .users
        .iter()
        .map(|u| {
            let c = color(&u.color);
            let mut spans = vec![
                Span::styled(" ● ", Style::new().fg(c)),
                Span::styled(u.name.clone(), Style::new().fg(c).bold()),
            ];
            if Some(u.name.as_str()) == me {
                spans.push(Span::styled(" (deg)", Style::new().fg(DIM)));
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).block(rounded(title, DIM)), area);
}

fn draw_input(frame: &mut Frame, area: Rect, app: &App) {
    let c = app.my_color();
    let who = app.me.as_ref().map_or("melding".into(), |p| p.name.clone());
    let title = Line::from(format!(" ✎ {who} ").fg(c).bold());
    let block = rounded(title, c).padding(Padding::horizontal(1));
    frame.render_widget(Paragraph::new(app.input.as_str()).block(block), area);

    let x = area.x + 2 + app.input.chars().count() as u16;
    frame.set_cursor_position((x.min(area.right().saturating_sub(3)), area.y + 1));
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    let key = |k: &'static str| k.fg(ACCENT).bold();
    let txt = |t: &'static str| t.fg(DIM);
    let help = Line::from(vec![
        key(" Enter"),
        txt(" send  "),
        key("/nick"),
        txt(" navn  "),
        key("/farge"),
        txt(" farge  "),
        key("/hjelp"),
        txt("  "),
        key("Esc"),
        txt(" avslutt"),
    ]);
    let status = if app.connected {
        Line::from(vec!["● ".green(), format!("{} ", app.server).fg(DIM)])
    } else {
        Line::from(vec!["● ".red(), "frakoblet ".fg(DIM)])
    };
    // Statusen vises bare når den får plass ved siden av hjelpeteksten.
    if help.width() + status.width() < area.width as usize {
        frame.render_widget(status.right_aligned(), area);
    }
    frame.render_widget(help, area);
}
