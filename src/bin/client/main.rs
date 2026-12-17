//! Terminalklient for rust-chat, laget med ratatui.
//!
//! Kjør: `cargo run --bin client [adresse]` (serveren må kjøre).
//! Adressen tas fra argumentet, ellers `CHAT_ADDR`, ellers spør klienten.
//!
//! Klienten prøver TCP først og deretter QUIC over UDP. Skriv `tcp://` eller
//! `udp://` foran adressen for å velge selv.

mod app;
mod ui;

use std::time::Duration;

use anyhow::{anyhow, bail};
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use rust_chat::quic;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::time::timeout;

use app::App;

type Reader = Box<dyn AsyncBufRead + Unpin + Send>;
type Writer = Box<dyn AsyncWrite + Unpin + Send>;

const TCP_TIMEOUT: Duration = Duration::from_secs(3);
const QUIC_TIMEOUT: Duration = Duration::from_secs(5);

/// En åpen tilkobling til serveren, over TCP eller QUIC.
struct Link {
    reader: Reader,
    writer: Writer,
    /// Vises i statuslinja, f.eks. «1.2.3.4:8080 (UDP)».
    label: String,
    /// QUIC-endepunktet og -forbindelsen må leve så lenge strømmene brukes.
    quic: Option<(quinn::Endpoint, quinn::Connection)>,
}

/// Ber om TUI-formatet og venter på velkomstlinja. Først da vet vi at det
/// faktisk er en chat-server i andre enden.
async fn handshake(mut reader: Reader, mut writer: Writer) -> anyhow::Result<(Reader, Writer)> {
    writer.write_all(b"/tui\n").await?;
    let wait_for_welcome = async {
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).await? == 0 {
                bail!("serveren lukket tilkoblingen");
            }
            if line.starts_with("Velkommen") {
                return Ok(());
            }
        }
    };
    timeout(TCP_TIMEOUT, wait_for_welcome)
        .await
        .map_err(|_| anyhow!("ingen svar fra chat-serveren"))??;
    Ok((reader, writer))
}

async fn connect_tcp(addr: &str) -> anyhow::Result<Link> {
    let stream = timeout(TCP_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| anyhow!("tidsavbrudd"))??;
    let (r, w) = stream.into_split();
    let (reader, writer) = handshake(Box::new(BufReader::new(r)), Box::new(w)).await?;
    Ok(Link {
        reader,
        writer,
        label: addr.to_string(),
        quic: None,
    })
}

async fn connect_quic(addr: &str) -> anyhow::Result<Link> {
    // Velg IPv4 hvis navnet har både IPv4- og IPv6-adresser.
    let target = tokio::net::lookup_host(addr)
        .await?
        .min_by_key(|a| a.is_ipv6())
        .ok_or_else(|| anyhow!("fant ingen adresse for {addr}"))?;
    let conn = timeout(QUIC_TIMEOUT, quic::connect(target))
        .await
        .map_err(|_| anyhow!("tidsavbrudd"))??;
    let (reader, writer) =
        handshake(Box::new(BufReader::new(conn.recv)), Box::new(conn.send)).await?;
    Ok(Link {
        reader,
        writer,
        label: format!("{addr} (UDP)"),
        quic: Some((conn.endpoint, conn.connection)),
    })
}

/// Kobler til med valgt transport, eller TCP først og så UDP.
async fn connect(input: &str) -> anyhow::Result<Link> {
    if let Some(addr) = input.strip_prefix("udp://") {
        return connect_quic(addr).await;
    }
    if let Some(addr) = input.strip_prefix("tcp://") {
        return connect_tcp(addr).await;
    }
    match connect_tcp(input).await {
        Ok(link) => Ok(link),
        Err(tcp_err) => connect_quic(input)
            .await
            .map_err(|udp_err| anyhow!("TCP: {tcp_err}. UDP: {udp_err}")),
    }
}

/// Alt som kan skje: en tast eller en linje fra serveren.
enum AppEvent {
    Key(event::KeyEvent),
    Server(Option<String>), // None = serveren lukket tilkoblingen
}

const DEFAULT_ADDR: &str = "127.0.0.1:8080";
const DEFAULT_PORT: u16 = 8080;

/// Legger til standardporten hvis brukeren bare skrev en IP-adresse.
/// Et eventuelt `tcp://` eller `udp://` foran beholdes.
fn with_port(addr: &str) -> String {
    let addr = addr.trim();
    let (scheme, rest) = match addr.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), addr),
    };
    if rest.contains(':') {
        format!("{scheme}{rest}")
    } else {
        format!("{scheme}{rest}:{DEFAULT_PORT}")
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

    println!("Kobler til {server} …");
    let link = match connect(&server).await {
        Ok(link) => link,
        Err(e) => {
            eprintln!("Fikk ikke koblet til {server}. {e}. Kjører serveren?");
            if asked {
                // Uten dette lukkes vinduet før man rekker å lese feilen.
                eprintln!("Trykk Enter for å avslutte.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            std::process::exit(1);
        }
    };

    let Link {
        reader,
        writer,
        label,
        quic,
    } = link;
    let terminal = ratatui::init();
    let result = run(terminal, reader, writer, label).await;
    ratatui::restore();

    // Si pent ha det over QUIC, så serveren ser at vi gikk med en gang.
    if let Some((endpoint, connection)) = quic {
        connection.close(0u32.into(), b"ha det");
        let _ = timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
    }
    result
}

async fn run(
    mut terminal: DefaultTerminal,
    reader: Reader,
    mut writer: Writer,
    server: String,
) -> anyhow::Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel();

    // Leser linjer fra serveren i en egen oppgave.
    let net_tx = tx.clone();
    tokio::spawn(async move {
        let mut lines = reader.lines();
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
        assert_eq!(with_port("udp://10.0.0.5"), "udp://10.0.0.5:8080");
        assert_eq!(with_port("tcp://a.ply.gg:123"), "tcp://a.ply.gg:123");
    }

    /// Ekte tilkobling: klienten faller tilbake til UDP når bare QUIC svarer.
    #[tokio::test]
    async fn falls_back_to_quic() {
        let hub = rust_chat::Hub::new();
        // Bare QUIC på denne porten; TCP-forsøket får «connection refused».
        let endpoint = quic::server_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap();
        tokio::spawn(quic::run(endpoint, hub));

        let link = connect(&addr.to_string()).await.unwrap();
        assert!(link.label.ends_with("(UDP)"));
        assert!(link.quic.is_some());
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
