//! Terminalklient for rust-chat, laget med ratatui.
//!
//! Kjør: `cargo run --bin client` (serveren må kjøre). Adresse: `CHAT_ADDR`.

use std::time::Duration;

use chrono::Local;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Padding, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

const ACCENT: Color = Color::Rgb(247, 76, 0); // Rust-oransje
const DIM: Color = Color::Rgb(110, 116, 134);
const PALETTE: [Color; 6] = [
    Color::Rgb(79, 195, 247),
    Color::Rgb(240, 98, 146),
    Color::Rgb(255, 213, 79),
    Color::Rgb(129, 199, 132),
    Color::Rgb(149, 117, 205),
    Color::Rgb(255, 138, 101),
];

/// Én linje i chatloggen.
struct Entry {
    time: String,
    /// `None` betyr systemmelding.
    name: Option<String>,
    text: String,
}

/// All tilstand klienten tegner fra.
struct App {
    server: String,
    me: String,
    connected: bool,
    entries: Vec<Entry>,
    input: String,
}

impl App {
    fn new(server: String) -> Self {
        Self {
            server,
            me: String::new(),
            connected: true,
            entries: Vec::new(),
            input: String::new(),
        }
    }

    fn push(&mut self, name: Option<String>, text: String) {
        self.entries.push(Entry {
            time: Local::now().format("%H:%M").to_string(),
            name,
            text,
        });
    }

    /// Tolker en linje fra serveren: "navn: tekst", ellers systemmelding.
    fn on_server_line(&mut self, line: String) {
        if let Some(addr) = line.strip_prefix("Velkommen! Du er ") {
            self.me = addr.to_string();
            self.push(None, format!("Du er koblet til som {addr}"));
        } else if let Some((name, text)) = line.split_once(": ") {
            self.push(Some(name.to_string()), text.to_string());
        } else {
            self.push(None, line);
        }
    }
}

fn color_for(name: &str) -> Color {
    let sum: u32 = name.bytes().map(u32::from).sum();
    PALETTE[sum as usize % PALETTE.len()]
}

fn draw(frame: &mut Frame, app: &App) {
    let [header, body, input, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    // Toppfelt: logo til venstre, status til høyre.
    let (dot, status) = if app.connected {
        ("●".green(), format!(" tilkoblet {} ", app.server))
    } else {
        ("●".red(), " frakoblet ".to_string())
    };
    let logo = Line::from(vec![
        " ▲ ".fg(ACCENT).bold(),
        "rust".fg(ACCENT).bold(),
        "-chat".bold(),
    ]);
    frame.render_widget(logo, header);
    frame.render_widget(
        Line::from(vec![dot, Span::raw(status).fg(DIM)]).right_aligned(),
        header,
    );

    // Chatloggen: viser de nyeste linjene som får plass.
    let log_block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(DIM))
        .title(" meldinger ".fg(DIM));
    let visible = log_block.inner(body).height as usize;
    let lines: Vec<Line> = app
        .entries
        .iter()
        .skip(app.entries.len().saturating_sub(visible))
        .map(|e| entry_line(e, &app.me))
        .collect();
    frame.render_widget(Paragraph::new(lines).block(log_block), body);

    // Skrivefeltet med markør.
    let input_block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(" ✎ melding ".fg(ACCENT).bold())
        .padding(Padding::horizontal(1));
    frame.render_widget(Paragraph::new(app.input.as_str()).block(input_block), input);
    let cursor_x = input.x + 2 + app.input.chars().count() as u16;
    frame.set_cursor_position((cursor_x.min(input.right() - 3), input.y + 1));

    // Hjelpelinje.
    frame.render_widget(
        Line::from(vec![
            " Enter".fg(ACCENT).bold(),
            " send   ".fg(DIM),
            "Esc".fg(ACCENT).bold(),
            " avslutt".fg(DIM),
        ]),
        footer,
    );
}

fn entry_line<'a>(e: &'a Entry, me: &str) -> Line<'a> {
    let time = Span::styled(format!(" {} ", e.time), Style::new().fg(DIM));
    match &e.name {
        None => Line::from(vec![
            time,
            Span::styled(
                format!("• {}", e.text),
                Style::new().fg(DIM).add_modifier(Modifier::ITALIC),
            ),
        ]),
        Some(name) => {
            let (label, color) = if name == me || name == "du" {
                ("du".to_string(), ACCENT)
            } else {
                (name.clone(), color_for(name))
            };
            Line::from(vec![
                time,
                Span::styled(label, Style::new().fg(color).bold()),
                Span::raw("  "),
                Span::raw(e.text.as_str()),
            ])
        }
    }
}

/// Alt som kan skje: en tast eller en linje fra serveren.
enum AppEvent {
    Key(event::KeyEvent),
    Server(Option<String>), // None = serveren lukket tilkoblingen
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let server = std::env::var("CHAT_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let stream = TcpStream::connect(&server)
        .await
        .map_err(|e| anyhow::anyhow!("fikk ikke koblet til {server}: {e}. Kjører serveren?"))?;

    let terminal = ratatui::init();
    let result = run(terminal, stream, server).await;
    ratatui::restore();
    result
}

async fn run(
    mut terminal: DefaultTerminal,
    stream: TcpStream,
    server: String,
) -> anyhow::Result<()> {
    let (reader, mut writer) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel();

    // Leser linjer fra serveren i en egen oppgave.
    let net_tx = tx.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if net_tx.send(AppEvent::Server(Some(line))).is_err() {
                return;
            }
        }
        let _ = net_tx.send(AppEvent::Server(None));
    });

    // Tastatur leses blokkerende, så det får sin egen tråd.
    std::thread::spawn(move || {
        loop {
            if event::poll(Duration::from_millis(250)).unwrap_or(false) {
                if let Ok(Event::Key(key)) = event::read()
                    && tx.send(AppEvent::Key(key)).is_err()
                {
                    return;
                }
            } else if tx.is_closed() {
                return;
            }
        }
    });

    let mut app = App::new(server);
    loop {
        terminal.draw(|f| draw(f, &app))?;
        let Some(ev) = rx.recv().await else { break };
        match ev {
            AppEvent::Server(Some(line)) => app.on_server_line(line),
            AppEvent::Server(None) => {
                app.connected = false;
                app.push(None, "Serveren lukket tilkoblingen. Trykk Esc.".into());
            }
            AppEvent::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Esc => break,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Enter => {
                    let text = app.input.trim().to_string();
                    app.input.clear();
                    if !text.is_empty() && app.connected {
                        writer.write_all(format!("{text}\n").as_bytes()).await?;
                        app.push(Some("du".into()), text);
                    }
                }
                KeyCode::Backspace => {
                    app.input.pop();
                }
                KeyCode::Char(c) => app.input.push(c),
                _ => {}
            },
            AppEvent::Key(_) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Rect;

    fn render(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buf = terminal.backend().buffer();
        let area = Rect::new(0, 0, buf.area.width, buf.area.height);
        (area.top()..area.bottom())
            .map(|y| {
                (area.left()..area.right())
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn draws_messages_and_input() {
        let mut app = App::new("127.0.0.1:8080".into());
        app.on_server_line("Velkommen! Du er 127.0.0.1:5000".into());
        app.on_server_line("127.0.0.1:6000: hei!".into());
        app.push(Some("du".into()), "heisann".into());
        app.input = "skriver…".into();

        let screen = render(&app);
        println!("{screen}");
        assert!(screen.contains("rust-chat"));
        assert!(screen.contains("127.0.0.1:6000  hei!"));
        assert!(screen.contains("du  heisann"));
        assert!(screen.contains("skriver…"));
    }
}
