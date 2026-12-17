//! Terminalklient for rust-chat, laget med ratatui.
//!
//! Kjør: `cargo run --bin client [adresse]` (serveren må kjøre).
//! Adressen tas fra argumentet, ellers `CHAT_ADDR`, ellers spør klienten.
//!
//! Klienten prøver TCP først og deretter QUIC over UDP. Skriv `tcp://` eller
//! `udp://` foran adressen for å velge selv.

mod app;
mod commands;
mod config;
mod markup;
mod theme;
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
    writer.write_all(b"/json\n").await?;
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
    let _ = ratatui::crossterm::execute!(
        std::io::stdout(),
        ratatui::crossterm::event::EnableMouseCapture,
        ratatui::crossterm::terminal::SetTitle("RUST CHAT")
    );
    let result = run(terminal, reader, writer, label).await;
    let _ = ratatui::crossterm::execute!(
        std::io::stdout(),
        ratatui::crossterm::event::DisableMouseCapture
    );
    ratatui::restore();

    // Si pent ha det over QUIC, så serveren ser at vi gikk med en gang.
    if let Some((endpoint, connection)) = quic {
        connection.close(0u32.into(), b"ha det");
        let _ = timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
    }
    result
}

/// Alt som kan skje: en tast, musa, en linje fra serveren eller et klokketikk.
enum AppEvent {
    Key(event::KeyEvent),
    Mouse(event::MouseEvent),
    Server(Option<String>), // None = serveren lukket tilkoblingen
}

/// Hvor ofte skjermen tegnes på nytt for animasjoner.
const FRAME: Duration = Duration::from_millis(40);
/// Hvor ofte vi forteller at vi skriver.
const TYPING_EVERY: Duration = Duration::from_secs(3);
/// Største bilde vi sender, i piksler.
const IMAGE_MAX: u32 = rust_chat::protocol::MAX_IMAGE_W as u32;

async fn send(writer: &mut Writer, line: &str) -> anyhow::Result<()> {
    writer.write_all(format!("{line}\n").as_bytes()).await?;
    Ok(())
}

/// Leser et bilde fra disk og gjør det om til `/img b h data`.
fn load_image(path: &str) -> anyhow::Result<String> {
    // Dra-og-slipp i terminalen gir ofte fnutter eller `\ ` rundt stien.
    let path = path.trim().trim_matches(['\'', '"']).replace("\\ ", " ");
    let img = image::open(&path).map_err(|e| anyhow!("kunne ikke åpne {path}: {e}"))?;
    let img = img.thumbnail(IMAGE_MAX, IMAGE_MAX).to_rgb8();
    let pixels: Vec<[u8; 3]> = img.pixels().map(|p| p.0).collect();
    Ok(format!(
        "/img {} {} {}",
        img.width(),
        img.height(),
        rust_chat::protocol::encode_image(&pixels)
    ))
}

fn set_title(unseen: usize) {
    let title = if unseen > 0 {
        format!("({unseen}) RUST CHAT")
    } else {
        "RUST CHAT".into()
    };
    let _ = ratatui::crossterm::execute!(
        std::io::stdout(),
        ratatui::crossterm::terminal::SetTitle(title)
    );
}

/// Piper i terminalen (og får vinduet til å blinke i mange terminaler).
fn bell() {
    use std::io::Write;
    let mut out = std::io::stdout();
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}

/// Hva hovedløkka skal gjøre etter en kommando.
enum Flow {
    Continue,
    Quit,
}

/// Kommandoer klienten tar seg av selv. Resten sendes til serveren.
async fn run_command(app: &mut App, writer: &mut Writer, text: &str) -> anyhow::Result<Flow> {
    let (cmd, arg) = text.split_once(' ').unwrap_or((text, ""));
    let arg = arg.trim();
    match cmd {
        "/avslutt" | "/quit" | "/exit" => return Ok(Flow::Quit),
        "/tema" | "/theme" => match theme::find(arg) {
            Some(t) => {
                app.theme = t;
                app.system(format!("Tema: {}", t.name));
            }
            None => app.system(format!("Velg et tema: /tema <{}>", theme::names())),
        },
        "/tegn" | "/draw" => {
            app.canvas_open = !app.canvas_open;
            if app.canvas_open {
                app.system("Tegnebrettet er åpent. Klikk og dra med musa. Esc eller /tegn lukker.");
            }
        }
        "/bilde" | "/image" if arg.is_empty() => {
            app.system("Skriv /bilde <fil>, eller dra en bildefil inn i terminalen.");
        }
        "/bilde" | "/image" => {
            let path = arg.to_string();
            match tokio::task::spawn_blocking(move || load_image(&path)).await? {
                Ok(line) => send(writer, &line).await?,
                Err(e) => app.system(e.to_string()),
            }
        }
        "/emsg" => {
            let Some((to, msg)) = arg.split_once(' ') else {
                app.system("Skriv /emsg <navn> <melding> for en ende-til-ende-kryptert melding.");
                return Ok(Flow::Continue);
            };
            let msg = markup::emojify(msg.trim());
            let known = app
                .keys
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(to))
                .map(|(name, key)| (name.clone(), *key));
            match known {
                Some((name, key)) => {
                    let sealed = app.identity.seal(&key, &msg);
                    send(writer, &format!("/msg {name} {sealed}")).await?;
                }
                None => {
                    // Hent nøkkelen først; meldingen sendes når den kommer.
                    app.pending.push((to.to_string(), msg));
                    send(writer, &format!("/pubkey {to}")).await?;
                }
            }
        }
        "/dm" if arg.is_empty() => {
            if app.conversations.is_empty() {
                app.system("Ingen samtaler ennå. Start en med /dm <navn>.");
            }
            for c in app.conversations.clone() {
                let unread = if c.unread > 0 {
                    format!(" ({} uleste)", c.unread)
                } else {
                    String::new()
                };
                app.system(format!("✉ {}{unread}: /dm {}", c.name, c.name));
            }
        }
        "/dm" => {
            // Hent nøkkelen først, så krypterte meldinger i samtalen kan leses.
            send(writer, &format!("/pubkey {arg}")).await?;
            send(writer, &format!("/dm {arg}")).await?;
        }
        "/hjelp" | "/help" => {
            for line in commands::help_lines() {
                app.system(line);
            }
        }
        "/nøkkel" | "/key" => {
            let mine = rust_chat::e2e::fingerprint(&app.identity.public());
            app.system(format!("Ditt fingeravtrykk: {mine}"));
            let peers: Vec<String> = app
                .keys
                .iter()
                .map(|(n, k)| format!("{n}: {}", rust_chat::e2e::fingerprint(k)))
                .collect();
            for p in peers {
                app.system(p);
            }
            app.system("Sammenlign fingeravtrykkene på et annet sted for å vite at ingen lytter.");
        }
        _ => send(writer, &markup::emojify(text)).await?,
    }
    Ok(Flow::Continue)
}

/// Sender krypterte meldinger som ventet på nøkkelen til `name`.
async fn flush_pending(app: &mut App, writer: &mut Writer, name: &str) -> anyhow::Result<()> {
    let Some(key) = app.keys.get(name).copied() else {
        return Ok(());
    };
    let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut app.pending)
        .into_iter()
        .partition(|(to, _)| to.eq_ignore_ascii_case(name));
    app.pending = waiting;
    for (_, msg) in ready {
        let sealed = app.identity.seal(&key, &msg);
        send(writer, &format!("/msg {name} {sealed}")).await?;
    }
    Ok(())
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

    // Tastatur og mus leses blokkerende, så de får sin egen tråd.
    std::thread::spawn(move || {
        loop {
            if event::poll(Duration::from_millis(250)).unwrap_or(false) {
                let ev = match event::read() {
                    Ok(Event::Key(key)) => AppEvent::Key(key),
                    Ok(Event::Mouse(m)) => AppEvent::Mouse(m),
                    _ => continue,
                };
                if tx.send(ev).is_err() {
                    return;
                }
            } else if tx.is_closed() {
                return;
            }
        }
    });

    // Innloggingen huskes per serveradresse (uten «(UDP)»).
    let server_key = server.trim_end_matches(" (UDP)").to_string();
    let mut app = App::new(server);
    app.identity = config::identity();
    // Gi serveren vår offentlige nøkkel, så andre kan sende oss krypterte meldinger.
    send(&mut writer, &format!("/key {}", app.identity.public_b64())).await?;
    if let Some(token) = config::token(&server_key) {
        send(&mut writer, &format!("/token {token}")).await?;
    }

    let mut frames = tokio::time::interval(FRAME);
    let mut area = ratatui::layout::Rect::default();
    let mut last_pixel = None;

    loop {
        terminal.draw(|f| {
            area = f.area();
            ui::draw(f, &app);
        })?;
        let ev = tokio::select! {
            ev = rx.recv() => match ev {
                Some(ev) => ev,
                None => break,
            },
            _ = frames.tick() => continue,
        };
        match ev {
            AppEvent::Server(Some(line)) => {
                let effect = app.on_server_line(&line);
                if effect.notify {
                    bell();
                    set_title(app.unseen);
                }
                if let Some(login) = effect.login {
                    config::set_token(&server_key, login.as_deref());
                }
                if let Some(name) = effect.key_for {
                    flush_pending(&mut app, &mut writer, &name).await?;
                }
            }
            AppEvent::Server(None) => {
                app.connected = false;
                app.system("Serveren lukket tilkoblingen. Trykk Esc.");
            }
            AppEvent::Mouse(m) => {
                use event::{MouseButton, MouseEventKind as M};
                let layout = ui::layout(area, &app);
                let page = 3;
                match m.kind {
                    M::ScrollUp => app.scroll = (app.scroll + page).min(app.max_scroll.get()),
                    M::ScrollDown => app.scroll = app.scroll.saturating_sub(page),
                    M::Down(button) | M::Drag(button) => {
                        let erase = button == MouseButton::Right;
                        if let Some(cell) = layout
                            .canvas
                            .and_then(|r| ui::canvas_cell(r, m.column, m.row))
                        {
                            // Ikke send samme rute igjen og igjen mens musa står stille.
                            if last_pixel != Some((cell, erase)) && app.connected {
                                last_pixel = Some((cell, erase));
                                let c = if erase { " 0" } else { "" };
                                send(&mut writer, &format!("/pixel {} {}{c}", cell.0, cell.1))
                                    .await?;
                            }
                        } else if matches!(m.kind, M::Down(MouseButton::Left))
                            && let Some(peer) = layout
                                .conversations
                                .and_then(|r| ui::conversation_at(r, &app, m.row))
                        {
                            send(&mut writer, &format!("/pubkey {peer}")).await?;
                            send(&mut writer, &format!("/dm {peer}")).await?;
                        } else if matches!(m.kind, M::Down(MouseButton::Left))
                            && let Some(room) =
                                layout.rooms.and_then(|r| ui::room_at(r, &app, m.row))
                            && room != app.room
                        {
                            send(&mut writer, &format!("/join {room}")).await?;
                        }
                    }
                    M::Up(_) => last_pixel = None,
                    _ => {}
                }
            }
            AppEvent::Key(key) if key.kind == KeyEventKind::Press => {
                if app.in_intro() {
                    app.intro_done = true; // en tast hopper over animasjonen
                    continue;
                }
                let board = app.input.is_empty() && app.my_turn();
                // Kommandomenyen tar piltastene, Tab, Enter og Esc mens den er åpen.
                if let Some(choice) = app.menu_choice() {
                    let handled = match key.code {
                        KeyCode::Up => {
                            app.menu_step(false);
                            true
                        }
                        KeyCode::Down => {
                            app.menu_step(true);
                            true
                        }
                        KeyCode::Esc => {
                            app.menu_closed = true;
                            true
                        }
                        KeyCode::Tab | KeyCode::Enter if !choice.instant() => {
                            app.input = format!("{} ", choice.name);
                            app.menu_closed = true;
                            true
                        }
                        KeyCode::Tab => {
                            app.input = choice.name.to_string();
                            app.menu_closed = true;
                            true
                        }
                        KeyCode::Enter => {
                            app.input = choice.name.to_string();
                            false // kjør kommandoen med en gang
                        }
                        _ => false,
                    };
                    if handled {
                        continue;
                    }
                }
                let half_page = (area.height / 3).max(3) as usize;
                match key.code {
                    KeyCode::Esc if app.canvas_open => app.canvas_open = false,
                    KeyCode::Esc if app.view.is_some() => {
                        app.view = None;
                        app.scroll = 0;
                    }
                    KeyCode::Esc => break,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                    KeyCode::Enter if board => {
                        send(&mut writer, &format!("/ttt {}", app.game_cursor + 1)).await?;
                    }
                    KeyCode::Enter => {
                        let text = app.take_input();
                        set_title(0);
                        app.scroll = 0;
                        if text.is_empty() {
                        } else if !app.connected {
                            app.system("Ikke tilkoblet.");
                        } else if text.starts_with('/') {
                            if let Flow::Quit = run_command(&mut app, &mut writer, &text).await? {
                                break;
                            }
                        } else if let Some(peer) = app.view.clone() {
                            // I en åpen samtale går meldingen bare til den andre.
                            send(
                                &mut writer,
                                &format!("/msg {peer} {}", markup::emojify(&text)),
                            )
                            .await?;
                        } else {
                            send(&mut writer, &markup::emojify(&text)).await?;
                            app.last_typing_sent = None;
                        }
                    }
                    KeyCode::Left if board => app.move_game_cursor(-1, 0),
                    KeyCode::Right if board => app.move_game_cursor(1, 0),
                    KeyCode::Up if board => app.move_game_cursor(0, -1),
                    KeyCode::Down if board => app.move_game_cursor(0, 1),
                    KeyCode::Up => app.history_step(true),
                    KeyCode::Down => app.history_step(false),
                    KeyCode::PageUp => {
                        app.scroll = (app.scroll + half_page).min(app.max_scroll.get());
                    }
                    KeyCode::PageDown => app.scroll = app.scroll.saturating_sub(half_page),
                    KeyCode::Home => app.scroll = app.max_scroll.get(),
                    KeyCode::End => app.scroll = 0,
                    KeyCode::Tab => app.complete(),
                    KeyCode::Backspace => app.backspace(),
                    KeyCode::Char(c) => {
                        app.type_char(c);
                        let due = app
                            .last_typing_sent
                            .is_none_or(|t| t.elapsed() > TYPING_EVERY);
                        if due && app.connected && !app.input.starts_with('/') {
                            app.last_typing_sent = Some(std::time::Instant::now());
                            send(&mut writer, "/typing").await?;
                        }
                    }
                    _ => {}
                }
            }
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
        use rust_chat::protocol::{Event as E, RoomInfo, now};
        let p = |name: &str, color: &str| rust_chat::Profile {
            name: name.into(),
            color: color.into(),
        };
        let mut app = App::new("127.0.0.1:8080".into());
        app.intro_done = true;
        for e in [
            E::Me {
                profile: p("even", "blå"),
                room: "lobby".into(),
            },
            E::Users {
                users: vec![p("even", "blå"), p("kari", "rosa"), p("ola", "grønn")],
            },
            E::Rooms {
                rooms: vec![
                    RoomInfo {
                        name: "lobby".into(),
                        users: 3,
                    },
                    RoomInfo {
                        name: "spill".into(),
                        users: 1,
                    },
                ],
            },
            E::System {
                text: "kari kom inn".into(),
                ts: now(),
            },
            E::Chat {
                from: p("kari", "rosa"),
                text: "hei alle sammen! :fire:".into(),
                ts: now(),
            },
            E::Chat {
                from: p("even", "blå"),
                text: "heisann **kari**".into(),
                ts: now(),
            },
            E::Action {
                from: p("ola", "grønn"),
                text: "kaster 🎲 2d6: 3 + 4 = **7**".into(),
                ts: now(),
            },
            E::Chat {
                from: p("ola", "grønn"),
                text: "@even se her".into(),
                ts: now(),
            },
            E::Typing {
                name: "kari".into(),
            },
        ] {
            app.on_event(e, true);
        }
        app.input = "skriver…".into();
        app
    }

    #[test]
    fn draws_logo_messages_and_users() {
        let screen = render(&demo_app(), 100, 30);
        println!("{screen}");
        assert!(screen.contains("██████╗ ██╗   ██╗"));
        assert!(screen.contains("kari  hei alle sammen! :fire:"));
        assert!(screen.contains("▸ even  heisann kari"));
        assert!(screen.contains("✦ ola kaster"));
        assert!(screen.contains("★ ola  @even se her"));
        assert!(screen.contains("her (3)"));
        assert!(screen.contains("▸ #lobby"));
        assert!(screen.contains("● even (deg)"));
        assert!(screen.contains("kari skriver"));
        assert!(screen.contains("✎ even"));
    }

    #[test]
    fn slash_opens_command_menu() {
        let mut app = demo_app();
        app.input = "/".into();
        app.menu_index = 1;
        let screen = render(&app, 100, 30);
        println!("{screen}");
        assert!(screen.contains("kommandoer"));
        assert!(screen.contains("/msg <navn> <tekst>"));
        assert!(screen.contains("privat melding"));
        // Filtrering: /fa gir bare /farge.
        app.input = "/fa".into();
        assert_eq!(app.menu().len(), 1);
        assert!(render(&app, 100, 30).contains("/farge <farge>"));
    }

    #[test]
    fn small_terminal_uses_compact_logo() {
        let screen = render(&demo_app(), 50, 14);
        println!("{screen}");
        assert!(screen.contains("▲ RUST CHAT"));
        assert!(!screen.contains("██"));
    }
}
