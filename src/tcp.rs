//! TCP-serveren. Én linje er én melding eller kommando.
//!
//! Hver tilkobling starter i *ren tekst*-modus, som passer for `nc`
//! (navn farges med ANSI-koder). Terminalklienten sender `/tui` og får
//! da tabulatordelte linjer som er lette å tolke:
//!
//! - `ME\t<navn>\t<farge>`: din egen profil
//! - `MSG\t<navn>\t<farge>\t<tekst>`: en chatmelding
//! - `SYS\t<tekst>`: systemmelding
//! - `USERS\t<navn>:<farge>\t…`: alle påloggede

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::{Event, Hub, Profile, color_rgb};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Plain,
    Tui,
}

/// Tar imot TCP-tilkoblinger for alltid og starter én oppgave per klient.
pub async fn run(listener: TcpListener, hub: Hub) -> anyhow::Result<()> {
    loop {
        let (socket, addr) = listener.accept().await?;
        println!("[+] {addr} koblet til");
        let hub = hub.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_client(socket, hub).await {
                eprintln!("[!] {addr}: {e}");
            }
            println!("[-] {addr} koblet fra");
        });
    }
}

async fn handle_client(socket: TcpStream, hub: Hub) -> anyhow::Result<()> {
    let mut client = hub.join();
    let mut mode = Mode::Plain;
    let (reader, mut writer) = socket.into_split();
    let mut lines = BufReader::new(reader).lines();

    let welcome = format!(
        "Velkommen! Du er {}. Skriv /hjelp for kommandoer.",
        paint(&client.profile())
    );
    writer.write_all(format!("{welcome}\n").as_bytes()).await?;

    loop {
        // Linjene som skal skrives til klienten i denne runden.
        let mut out: Vec<String> = Vec::new();
        tokio::select! {
            line = lines.next_line() => {
                let Some(text) = line? else { return Ok(()) }; // klienten lukket
                if text.trim() == "/tui" {
                    mode = Mode::Tui;
                    out.push(me_line(&client.profile()));
                    out.extend(format(mode, &Event::Roster(client.roster())));
                } else {
                    let before = client.profile();
                    if let Some(reply) = client.input(&text) {
                        out.extend(format(mode, &Event::System(reply)));
                    }
                    let after = client.profile();
                    if mode == Mode::Tui && after != before {
                        out.push(me_line(&after));
                    }
                }
            }
            event = client.recv() => {
                let Some(event) = event else { return Ok(()) };
                out.extend(format(mode, &event));
            }
        }
        for line in out {
            writer.write_all(format!("{line}\n").as_bytes()).await?;
        }
    }
}

/// Gjør en hendelse om til tekst for gitt modus. `None` = ikke vis.
fn format(mode: Mode, event: &Event) -> Option<String> {
    match (mode, event) {
        (Mode::Plain, Event::Chat { from, text }) => Some(format!("{}: {text}", paint(from))),
        (Mode::Plain, Event::System(text)) => Some(format!("\x1b[2m* {text}\x1b[0m")),
        (Mode::Plain, Event::Roster(_)) => None,
        (Mode::Tui, Event::Chat { from, text }) => {
            Some(format!("MSG\t{}\t{}\t{text}", from.name, from.color))
        }
        (Mode::Tui, Event::System(text)) => Some(format!("SYS\t{text}")),
        (Mode::Tui, Event::Roster(users)) => {
            let list: Vec<String> = users
                .iter()
                .map(|p| format!("{}:{}", p.name, p.color))
                .collect();
            Some(format!("USERS\t{}", list.join("\t")))
        }
    }
}

fn me_line(p: &Profile) -> String {
    format!("ME\t{}\t{}", p.name, p.color)
}

/// Navnet i fet skrift og profilfargen, for terminaler som forstår ANSI.
fn paint(p: &Profile) -> String {
    let [r, g, b] = color_rgb(&p.color).unwrap_or([255, 255, 255]);
    format!("\x1b[1;38;2;{r};{g};{b}m{}\x1b[0m", p.name)
}
