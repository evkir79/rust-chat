//! Terminalklient for rust-chat, laget med ratatui.
//!
//! Kjør: `cargo run --bin client [adresse]` (serveren må kjøre).
//! Adressen tas fra argumentet, ellers `CHAT_ADDR`, ellers spør klienten.

mod app;
mod ui;

use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use app::App;

/// Alt som kan skje: en tast eller en linje fra serveren.
enum AppEvent {
    Key(event::KeyEvent),
    Server(Option<String>), // None = serveren lukket tilkoblingen
}

const DEFAULT_ADDR: &str = "127.0.0.1:8080";
const DEFAULT_PORT: u16 = 8080;

/// Legger til standardporten hvis brukeren bare skrev en IP-adresse.
fn with_port(addr: &str) -> String {
    let addr = addr.trim();
    if addr.contains(':') {
        addr.to_string()
    } else {
        format!("{addr}:{DEFAULT_PORT}")
    }
}

/// Spør etter serveradressen i terminalen. Tom linje gir standardadressen.
fn ask_for_addr() -> String {
    use std::io::Write;
    print!("Serveradresse [{DEFAULT_ADDR}]: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if line.trim().is_empty() {
        DEFAULT_ADDR.to_string()
    } else {
        with_port(&line)
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Argument, så miljøvariabel, ellers spør vi (f.eks. ved dobbeltklikk på client.exe).
    let given = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("CHAT_ADDR").ok());
    let asked = given.is_none();
    let server = given.map_or_else(ask_for_addr, |a| with_port(&a));

    let stream = match TcpStream::connect(&server).await {
        Ok(stream) => stream,
        Err(e) => {
            eprintln!("Fikk ikke koblet til {server}: {e}. Kjører serveren?");
            if asked {
                // Uten dette lukkes vinduet før man rekker å lese feilen.
                eprintln!("Trykk Enter for å avslutte.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            std::process::exit(1);
        }
    };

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
    // Be serveren om det maskinlesbare formatet (se src/tcp.rs).
    writer.write_all(b"/tui\n").await?;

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
        terminal.draw(|f| ui::draw(f, &app))?;
        let Some(ev) = rx.recv().await else { break };
        match ev {
            AppEvent::Server(Some(line)) => app.on_server_line(&line),
            AppEvent::Server(None) => {
                app.connected = false;
                app.system("Serveren lukket tilkoblingen. Trykk Esc.");
            }
            AppEvent::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                KeyCode::Esc => break,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Enter => {
                    let text = app.input.trim().to_string();
                    app.input.clear();
                    if !text.is_empty() && app.connected {
                        writer.write_all(format!("{text}\n").as_bytes()).await?;
                        // Kommandoer besvares av serveren; vanlige meldinger vises med en gang.
                        if !text.starts_with('/') {
                            app.own_message(text);
                        }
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

    fn render(app: &App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| ui::draw(f, app)).unwrap();
        let buf = terminal.backend().buffer();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn adds_default_port() {
        assert_eq!(with_port("192.168.10.213"), "192.168.10.213:8080");
        assert_eq!(with_port(" 10.0.0.5:9000\n"), "10.0.0.5:9000");
    }

    fn demo_app() -> App {
        let mut app = App::new("127.0.0.1:8080".into());
        app.on_server_line("ME\teven\tblå");
        app.on_server_line("USERS\teven:blå\tkari:rosa\tola:grønn");
        app.on_server_line("SYS\tkari kom inn");
        app.on_server_line("MSG\tkari\trosa\thei alle sammen!");
        app.own_message("heisann kari".into());
        app.on_server_line("MSG\tola\tgrønn\tkult design");
        app.input = "skriver…".into();
        app
    }

    #[test]
    fn draws_logo_messages_and_users() {
        let screen = render(&demo_app(), 80, 24);
        println!("{screen}");
        assert!(screen.contains("██████╗ ██╗   ██╗"));
        assert!(screen.contains("kari  hei alle sammen!"));
        assert!(screen.contains("▸ even  heisann kari"));
        assert!(screen.contains("pålogget (3)"));
        assert!(screen.contains("● even (deg)"));
        assert!(screen.contains("✎ even"));
    }

    #[test]
    fn small_terminal_uses_compact_logo() {
        let screen = render(&demo_app(), 50, 14);
        println!("{screen}");
        assert!(screen.contains("▲ RUST CHAT"));
        assert!(!screen.contains("██"));
    }
}
