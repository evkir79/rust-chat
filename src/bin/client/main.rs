//! Terminalklient for rust-chat, laget med ratatui.
//!
//! Kjør: `cargo run --bin client [adresse]` (serveren må kjøre).
//! Adressen tas fra argumentet, ellers `CHAT_ADDR`, ellers spør klienten.
//!
//! Klienten prøver TCP først og deretter QUIC over UDP. Skriv `tcp://` eller
//! `udp://` foran adressen for å velge selv.

mod app;
use rust_chat::commands;
mod log;
mod markup;
mod select;
#[cfg(test)]
mod tests;
mod theme;
mod transfer;
mod ui;

use std::time::Duration;

use anyhow::anyhow;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use rust_chat::config;
use rust_chat::net::{DEFAULT_ADDR, Link, Reader, Writer, connect, with_port};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use app::App;

/// Spør etter serveradressen i terminalen. Tom linje gir den offentlige serveren.
fn ask_for_addr() -> String {
    use std::io::Write;
    println!("Trykk Enter for den offentlige serveren, eller skriv en annen adresse.");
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
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Godta en ny serveridentitet: glem det som er festet for adressen.
    let accept_new = args.iter().any(|a| a == "--stol-paa-ny-server");
    args.retain(|a| a != "--stol-paa-ny-server");
    let given = args
        .into_iter()
        .next()
        .or_else(|| std::env::var("CHAT_ADDR").ok());
    let asked = given.is_none();
    let server = given.map_or_else(ask_for_addr, |a| with_port(&a));

    if accept_new {
        rust_chat::net::forget(&server);
    }
    println!("Kobler til {server} …");
    let link = match connect(&server).await {
        Ok(link) => link,
        Err(e) => {
            if e.is::<rust_chat::net::IdentityChanged>() {
                eprintln!("{e}");
                eprintln!(
                    "Er du sikker på at det er riktig server, start på nytt med --stol-paa-ny-server."
                );
                if asked {
                    eprintln!("Trykk Enter for å avslutte.");
                    let _ = std::io::stdin().read_line(&mut String::new());
                }
                std::process::exit(1);
            }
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
    Link::close_quic(quic).await;
    result
}

/// Alt som kan skje: en tast, musa, en linje fra serveren eller et klokketikk.
enum AppEvent {
    Key(event::KeyEvent),
    Mouse(event::MouseEvent),
    Server(Option<String>), // None = serveren lukket tilkoblingen
    Transfer(transfer::Update),
    NewVersion(rust_chat::update::Update),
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
        "/tale" | "/voice" => {
            app.system(
                "Tale finnes i skrivebordsappen (Rust Chat). Her i terminalen er det bare tekst.",
            );
        }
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
            for line in select::HELP {
                app.system(line);
            }
        }
        "/fil" | "/file" => {
            if let Some(line) = app.share_file(arg) {
                send(writer, &line).await?;
            }
        }
        "/søk" | "/search" if app.view.is_some() => {
            if let Some(peer) = app.view.clone() {
                send(writer, &format!("/søkdm {peer} {arg}")).await?;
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
        "/profil" | "/profile" => {
            let me = app.my_name().unwrap_or_default().to_string();
            app.want_card = Some(if arg.is_empty() {
                me
            } else {
                arg.trim_start_matches('@').to_string()
            });
            send(writer, text).await?;
        }
        "/venn" | "/venner" | "/friends" if arg.is_empty() => {
            app.want_friends = true;
            send(writer, text).await?;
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

    // Filoverføringer og versjonssjekken melder fra her.
    let (side_tx, mut side_rx) = mpsc::unbounded_channel();
    let updates = config::setting("oppdatering").as_deref() != Some("av")
        && std::env::var_os("RUST_CHAT_TEST").is_none();
    if updates {
        let tx = tx.clone();
        tokio::spawn(async move {
            // Får vi ikke svar, sier vi ingenting; neste oppstart prøver igjen.
            if let Ok(Some(u)) = rust_chat::update::check_client(env!("CARGO_PKG_VERSION")).await {
                let _ = tx.send(AppEvent::NewVersion(u));
            }
        });
    }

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
        app.after_draw();
        let ev = tokio::select! {
            ev = rx.recv() => match ev {
                Some(ev) => ev,
                None => break,
            },
            Some(u) = side_rx.recv() => AppEvent::Transfer(u),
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
                if let Some((account, device)) = effect.device {
                    config::set_device(&server_key, &account, &device);
                }
                if let Some((tag, ticket)) = effect.ticket {
                    app.start_upload(&tag, ticket, &side_tx);
                }
                if let Some(name) = effect.key_for {
                    flush_pending(&mut app, &mut writer, &name).await?;
                }
            }
            AppEvent::Transfer(u) => {
                if let Some(line) = app.on_transfer(u) {
                    send(&mut writer, &line).await?;
                }
            }
            AppEvent::NewVersion(u) => {
                app.system(format!("Ny versjon {} finnes: {}", u.version, u.download));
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
                    M::ScrollUp => app.scroll_up(page),
                    M::ScrollDown => app.scroll_down(page),
                    M::Down(MouseButton::Left) if app.click_log(layout.log, m.column, m.row) => {}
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
                if matches!(m.kind, M::ScrollUp)
                    && let Some(line) = app.want_older()
                {
                    send(&mut writer, &line).await?;
                }
            }
            AppEvent::Key(key) if key.kind == KeyEventKind::Press => {
                if app.in_intro() {
                    app.intro_done = true; // en tast hopper over animasjonen
                    continue;
                }
                if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                    break;
                }
                // Valgt melding og søkefeltet tar tastene sine først.
                match app.select_key(key) {
                    select::Key::Ignored => {}
                    select::Key::Used => {
                        if let Some(line) = app.want_older() {
                            send(&mut writer, &line).await?;
                        }
                        continue;
                    }
                    select::Key::Send(line) => {
                        send(&mut writer, &line).await?;
                        continue;
                    }
                    select::Key::Copy(text) => {
                        transfer::copy(text, &side_tx);
                        continue;
                    }
                    select::Key::Download(file) => {
                        app.start_download(&file, &side_tx);
                        continue;
                    }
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
                    KeyCode::Esc if app.view.is_some() => app.close_view(),
                    KeyCode::Esc => break,
                    KeyCode::Enter if board => {
                        send(&mut writer, &format!("/ttt {}", app.game_cursor + 1)).await?;
                    }
                    KeyCode::Enter => {
                        let text = app.take_input();
                        set_title(0);
                        app.scroll = 0;
                        // Sender man noe, vil man se loggen igjen.
                        app.found = None;
                        if text.is_empty() {
                        } else if !app.connected {
                            app.system("Ikke tilkoblet.");
                        } else if text.starts_with('/') {
                            // Enhetsnøkkelen først, så andres feil passord ikke stenger oss ute.
                            let account = text
                                .strip_prefix("/logginn ")
                                .and_then(|r| r.split(' ').next());
                            if let Some(d) = account.and_then(|a| config::device(&server_key, a)) {
                                send(&mut writer, &format!("/enhet {d}")).await?;
                            }
                            if let Flow::Quit = run_command(&mut app, &mut writer, &text).await? {
                                break;
                            }
                        } else if app.draft.is_some() {
                            if let Some(line) = app.submit_draft(&text) {
                                send(&mut writer, &line).await?;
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
                    KeyCode::PageUp => app.scroll_up(half_page),
                    KeyCode::PageDown => app.scroll_down(half_page),
                    KeyCode::Home => app.scroll_up(usize::MAX),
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
                if matches!(key.code, KeyCode::PageUp | KeyCode::Home)
                    && let Some(line) = app.want_older()
                {
                    send(&mut writer, &line).await?;
                }
            }
            AppEvent::Key(_) => {}
        }
    }
    Ok(())
}
