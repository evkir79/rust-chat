//! Én chat-økt, uavhengig av transport. Både TCP og QUIC sender sine
//! lese- og skrivehalvdeler hit. Én linje inn er én melding eller kommando.
//!
//! Økten har tre moduser:
//! - **Ren tekst** (standard): for `nc`, med ANSI-farger, spillbrett og bilder.
//! - **JSON** (`/json`): den nye terminalklienten, én [`Event`] per linje.
//! - **Tabulator** (`/tui`): protokollen til eldre klienter (v0.1–v0.2):
//!   `ME`, `MSG`, `SYS` og `USERS`.

use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::hub::MediaListener;
use crate::protocol::{Event, NEWLINE, Profile, Ttt, now};
use crate::{Hub, color_rgb};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Plain,
    Json,
    Legacy,
}

/// Største linje vi godtar fra en klient (en skjermbit er høyst 60 kB).
const MAX_LINE: usize = 64 * 1024;

/// Høyst så mange hendelser skrives i én operasjon.
const MAX_BATCH: usize = 256;

/// Hvor mange linjer en klient kan sende per vindu før den bremses.
const RATE_LIMIT: usize = 15;
const RATE_WINDOW: Duration = Duration::from_secs(5);

/// Teller linjer i et fast vindu.
struct Limiter {
    window_start: Instant,
    count: usize,
    warned: bool,
}

impl Limiter {
    fn new() -> Self {
        Self {
            window_start: Instant::now(),
            count: 0,
            warned: false,
        }
    }

    /// `true` hvis linjen kan slippes gjennom.
    fn allow(&mut self) -> bool {
        if self.window_start.elapsed() > RATE_WINDOW {
            self.window_start = Instant::now();
            self.count = 0;
            self.warned = false;
        }
        self.count += 1;
        self.count <= RATE_LIMIT
    }
}

/// Kommandoer som klienten sender ofte av seg selv, og som ikke telles som spam.
fn is_free(line: &str) -> bool {
    line.starts_with("/enhet ")
        || line.starts_with("/pixel ")
        || line == "/typing"
        || line.starts_with("/key ")
}

/// Neste lyd- eller skjermbit, eller vent for alltid hvis klienten ikke lytter.
async fn next_media(media: &mut Option<MediaListener>) -> Option<Event> {
    match media {
        Some(listener) => listener.recv().await,
        None => std::future::pending().await,
    }
}

/// Kjører en økt til klienten kobler fra.
///
/// Generisk over lese- og skrivehalvdelen: alt som implementerer tokios
/// `AsyncRead`/`AsyncWrite` virker, enten det er en TCP-socket eller en QUIC-strøm.
pub(crate) async fn serve<R, W>(reader: R, mut writer: W, hub: Hub) -> anyhow::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    // Filoverføringer har egne tilkoblinger: kjenn dem igjen før brukeren blir med.
    let reader = match hub.files() {
        Some(files) => match crate::files::sniff(reader).await? {
            crate::files::Sniffed::Transfer(request, reader) => {
                return crate::files::handle(files, request, reader, writer).await;
            }
            crate::files::Sniffed::Chat(reader) => reader,
        },
        None => crate::files::passthrough(reader),
    };
    let mut client = hub.join();
    let mut mode = Mode::Plain;
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    let mut limiter = Limiter::new();
    // Lyd fra talekanalen, bare mens klienten er med i den.
    let mut voice: Option<MediaListener> = None;
    // Skjermen klienten ser på, og hvem den tilhører.
    let mut screen: Option<MediaListener> = None;
    let mut watching: Option<u64> = None;

    let welcome = format!(
        "Velkommen! Du er {} i #{}. Skriv /hjelp for kommandoer.",
        paint(&client.profile()),
        client.room()
    );
    write(&mut writer, [welcome]).await?;

    loop {
        let out: Vec<String> = tokio::select! {
            read = read_line(&mut reader, &mut buf) => {
                let Some(text) = read? else { return Ok(()) }; // klienten lukket
                let text = text.trim();
                match text {
                    // Lydbiter kommer 50 ganger i sekundet: utenom spamgrensen og svarene.
                    _ if text.starts_with("/v ") => {
                        client.voice_frame(&text[3..]);
                        Vec::new()
                    }
                    _ if text.starts_with("/s ") => {
                        client.screen_tile(&text[3..]);
                        Vec::new()
                    }
                    "/json" => {
                        mode = Mode::Json;
                        client.room_snapshot().iter().flat_map(|e| format(mode, e)).collect()
                    }
                    "/tui" => {
                        // Gamle klienter venter på ME og USERS.
                        mode = Mode::Legacy;
                        client
                            .room_snapshot()
                            .iter()
                            .filter(|e| matches!(e, Event::Me { .. } | Event::Users { .. }))
                            .flat_map(|e| format(mode, e))
                            .collect()
                    }
                    _ if !is_free(text) && !limiter.allow() => {
                        if limiter.warned {
                            Vec::new()
                        } else {
                            limiter.warned = true;
                            format(mode, &Event::System {
                                text: "Rolig nå! Du sender for mye. Vent litt.".into(),
                                ts: now(),
                            })
                        }
                    }
                    _ => {
                        let before = client.profile();
                        let mut events = client.input(text);
                        if mode == Mode::Legacy && client.profile() != before {
                            events.push(Event::Me { profile: client.profile(), room: client.room() });
                        }
                        // Ble med i, forlot eller byttet rom: lytt på riktig talekanal.
                        match (client.in_voice(), &voice) {
                            (true, None) => voice = client.voice_listener(),
                            (false, Some(_)) => voice = None,
                            _ => {}
                        }
                        let now_watching = client.watching();
                        if now_watching != watching {
                            screen = now_watching.map(|id| client.screen_listener(id));
                            watching = now_watching;
                        }
                        events.iter().flat_map(|e| format(mode, e)).collect()
                    }
                }
            }
            audio = next_media(&mut voice) => match audio {
                Some(event) if mode == Mode::Json => format(mode, &event),
                _ => Vec::new(),
            },
            tile = next_media(&mut screen) => match tile {
                // Delingen kan ha stoppet siden sist, uten at klienten sa noe.
                Some(event) if mode == Mode::Json && client.watching() == watching => {
                    format(mode, &event)
                }
                _ => {
                    screen = None;
                    watching = None;
                    Vec::new()
                }
            },
            event = client.recv() => {
                let Some(first) = event else { return Ok(()) };
                // Ta med alt som allerede venter, så det blir én skriving i stedet for mange.
                let mut out = Vec::new();
                let mut next = Some(first);
                let mut batch = 0;
                while let Some((own, event)) = next {
                    // Kastet ut: si hvorfor, og avslutt økten.
                    if matches!(event, Event::Kicked { .. }) {
                        out.extend(format(mode, &event));
                        write(&mut writer, out).await?;
                        writer.shutdown().await.ok();
                        return Ok(());
                    }
                    if !skip_own(mode, own, &event) {
                        out.extend(format(mode, &event));
                    }
                    batch += 1;
                    next = if batch < MAX_BATCH { client.try_recv() } else { None };
                }
                out
            }
        };
        write(&mut writer, out).await?;
    }
}

/// Leser én linje, men aldri mer enn [`MAX_LINE`] byte. Ugyldig UTF-8 erstattes.
/// `None` når klienten har lukket.
///
/// Trygg å avbryte i `select!`: en halv linje blir liggende i `buf`.
async fn read_line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    buf: &mut Vec<u8>,
) -> anyhow::Result<Option<String>> {
    loop {
        let chunk = reader.fill_buf().await?;
        if chunk.is_empty() {
            return Ok(None);
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            buf.extend_from_slice(&chunk[..pos]);
            reader.consume(pos + 1);
            let line = String::from_utf8_lossy(buf).into_owned();
            buf.clear();
            return Ok(Some(line));
        }
        let n = chunk.len();
        buf.extend_from_slice(chunk);
        reader.consume(n);
        if buf.len() > MAX_LINE {
            anyhow::bail!("for lang linje");
        }
    }
}

async fn write<W: AsyncWrite + Unpin>(
    writer: &mut W,
    lines: impl IntoIterator<Item = String>,
) -> anyhow::Result<()> {
    let mut out = String::new();
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    if !out.is_empty() {
        writer.write_all(out.as_bytes()).await?;
    }
    Ok(())
}

/// Hvilke av klientens egne hendelser den ikke skal få tilbake.
/// JSON-klienten får egne meldinger (med tidsstempel) fra serveren,
/// mens `nc` og gamle klienter viser det brukeren skrev selv.
///
/// Profilkort og vennelister som kommer uoppfordret (noen endret profilen sin
/// eller logget inn) er bare til for appene, ikke for tekstklienter.
fn skip_own(mode: Mode, own: bool, event: &Event) -> bool {
    if mode != Mode::Json && matches!(event, Event::Card { .. } | Event::Friends { .. }) {
        return true;
    }
    own && match event {
        // Du får ditt eget svar («Du heter nå …») direkte fra kommandoen.
        Event::Typing { .. } | Event::System { .. } => true,
        Event::Chat { .. } => mode != Mode::Json,
        _ => false,
    }
}

/// Gjør en hendelse om til linjer for gitt modus.
fn format(mode: Mode, event: &Event) -> Vec<String> {
    let mut lines = format_as(mode, event);
    if mode != Mode::Json {
        // Linjeskift i meldinger finnes bare i appen.
        for l in &mut lines {
            *l = l.replace(NEWLINE, " ");
        }
    }
    lines
}

fn format_as(mode: Mode, event: &Event) -> Vec<String> {
    match mode {
        Mode::Json => serde_json::to_string(event).into_iter().collect(),
        Mode::Plain => plain(event),
        Mode::Legacy => legacy(event),
    }
}

fn plain(event: &Event) -> Vec<String> {
    const DIM: &str = "\x1b[2m";
    const RESET: &str = "\x1b[0m";
    match event {
        Event::Chat { from, text, .. } => vec![format!("{}: {text}", paint(from))],
        Event::Action { from, text, .. } => {
            vec![format!("✦ {} {}", paint(from), strip_md(text))]
        }
        Event::Private { from, to, text, .. } => vec![format!(
            "\x1b[35m[privat]{RESET} {} → {to}: {text}",
            paint(from)
        )],
        Event::System { text, .. } => vec![format!("{DIM}* {text}{RESET}")],
        Event::History { events } if !events.is_empty() => {
            let mut out = vec![format!("{DIM}── tidligere ──{RESET}")];
            out.extend(events.iter().flat_map(plain));
            out.push(format!("{DIM}── nå ──{RESET}"));
            out
        }
        Event::Kicked { reason, .. } => vec![format!("{DIM}* {reason}{RESET}")],
        Event::Blocked { names } if !names.is_empty() => {
            vec![format!("{DIM}* Blokkert: {}{RESET}", names.join(", "))]
        }
        Event::Found { title, events } => {
            let mut out = vec![format!("{DIM}── {title}: {} treff ──{RESET}", events.len())];
            out.extend(events.iter().flat_map(plain));
            out
        }
        Event::Game { game: Some(game) } => board(game),
        Event::LoggedIn { name, .. } => vec![format!("{DIM}* Du er logget inn som {name}.{RESET}")],
        Event::Conversations { list } => list
            .iter()
            .filter(|c| c.unread > 0)
            .map(|c| {
                format!(
                    "\x1b[35m✉ {} uleste fra {}{RESET} (/dm {})",
                    c.unread, c.name, c.name
                )
            })
            .collect(),
        Event::Dms { with, events } => {
            let mut out = vec![format!("{DIM}── samtale med {with} ──{RESET}")];
            out.extend(events.iter().flat_map(plain));
            out
        }
        Event::Image {
            from, w, h, data, ..
        } => {
            let mut out = vec![format!("{} delte et bilde:", paint(from))];
            out.extend(ansi_image(*w, *h, data));
            out
        }
        Event::Card { .. } | Event::Friends { .. } => social_lines(event)
            .into_iter()
            .map(|l| format!("{DIM}* {l}{RESET}"))
            .collect(),
        _ => Vec::new(),
    }
}

/// Profilkort og venneliste som tekstlinjer, for nc og gamle klienter.
fn social_lines(event: &Event) -> Vec<String> {
    match event {
        Event::Card {
            name,
            card,
            registered,
            online,
            ..
        } => {
            let mut out = vec![format!(
                "── {}{name}{} ──",
                if card.avatar.is_empty() {
                    String::new()
                } else {
                    format!("{} ", card.avatar)
                },
                if *online { " (pålogget)" } else { "" }
            )];
            if !card.status.is_empty() {
                out.push(format!("Status: {}", card.status));
            }
            if !card.bio.is_empty() {
                out.push(card.bio.clone());
            }
            if !registered {
                out.push("Gjest uten konto.".into());
            }
            out
        }
        Event::Friends {
            friends,
            incoming,
            outgoing,
        } => {
            let list: Vec<String> = friends
                .iter()
                .map(|f| format!("{}{}", f.name, if f.online { " ●" } else { "" }))
                .collect();
            let mut out = vec![if list.is_empty() {
                "Ingen venner ennå. Legg til med /venn <navn>.".into()
            } else {
                format!("Venner: {}", list.join(", "))
            }];
            if !incoming.is_empty() {
                out.push(format!(
                    "Vil bli venn med deg: {} (godta med /venn <navn>)",
                    incoming.join(", ")
                ));
            }
            if !outgoing.is_empty() {
                out.push(format!("Venter på svar fra: {}", outgoing.join(", ")));
            }
            out
        }
        _ => Vec::new(),
    }
}

fn legacy(event: &Event) -> Vec<String> {
    match event {
        Event::Me { profile, .. } => vec![format!("ME\t{}\t{}", profile.name, profile.color)],
        Event::Chat { from, text, .. } => {
            vec![format!("MSG\t{}\t{}\t{text}", from.name, from.color)]
        }
        Event::Action { from, text, .. } => {
            vec![format!("SYS\t✦ {} {}", from.name, strip_md(text))]
        }
        Event::Private { from, to, text, .. } => {
            vec![format!("SYS\t[privat] {} → {to}: {text}", from.name)]
        }
        Event::System { text, .. } => vec![format!("SYS\t{text}")],
        Event::Users { users } => {
            let list: Vec<String> = users
                .iter()
                .map(|p| format!("{}:{}", p.name, p.color))
                .collect();
            vec![format!("USERS\t{}", list.join("\t"))]
        }
        Event::History { events } => events.iter().flat_map(legacy).collect(),
        Event::LoggedIn { name, .. } => vec![format!("SYS\tDu er logget inn som {name}.")],
        Event::Dms { with, events } => std::iter::once(format!("SYS\t── samtale med {with} ──"))
            .chain(events.iter().flat_map(legacy))
            .collect(),
        Event::Game { game: Some(game) } => board(game)
            .iter()
            .map(|l| format!("SYS\t{}", strip_ansi(l)))
            .collect(),
        Event::Image { from, .. } => vec![format!(
            "SYS\t{} delte et bilde (oppdater klienten for å se det)",
            from.name
        )],
        Event::Card { .. } | Event::Friends { .. } => social_lines(event)
            .into_iter()
            .map(|l| format!("SYS\t{l}"))
            .collect(),
        _ => Vec::new(),
    }
}

/// Tre på rad tegnet med tekst.
fn board(g: &Ttt) -> Vec<String> {
    let cells: Vec<char> = g.board.chars().collect();
    let cell = |i: usize| match cells.get(i) {
        Some('X') => "\x1b[1;31mX\x1b[0m".to_string(),
        Some('O') => "\x1b[1;34mO\x1b[0m".to_string(),
        _ => format!("\x1b[2m{}\x1b[0m", i + 1),
    };
    let row = |r: usize| {
        format!(
            "   {} │ {} │ {}",
            cell(r * 3),
            cell(r * 3 + 1),
            cell(r * 3 + 2)
        )
    };
    let status = match (&g.winner, g.over) {
        (Some(w), _) => format!("🏆 {w} vant!"),
        (None, true) => "Uavgjort.".to_string(),
        _ => format!("{} sin tur (/ttt 1-9)", g.turn),
    };
    vec![
        format!("Tre på rad: {} (X) mot {} (O)", g.x, g.o),
        row(0),
        "  ───┼───┼───".into(),
        row(1),
        "  ───┼───┼───".into(),
        row(2),
        status,
    ]
}

/// Bilde tegnet med halve blokker: øvre piksel som forgrunn, nedre som bakgrunn.
fn ansi_image(w: u16, h: u16, data: &str) -> Vec<String> {
    let rgb = crate::protocol::decode_image(w, h, data);
    let px = |x: u16, y: u16| rgb[y as usize * w as usize + x as usize];
    (0..h.div_ceil(2))
        .map(|row| {
            let mut line = String::new();
            for x in 0..w {
                let [r, g, b] = px(x, row * 2);
                let [r2, g2, b2] = if row * 2 + 1 < h {
                    px(x, row * 2 + 1)
                } else {
                    [0, 0, 0]
                };
                line.push_str(&format!("\x1b[38;2;{r};{g};{b};48;2;{r2};{g2};{b2}m▀"));
            }
            line.push_str("\x1b[0m");
            line
        })
        .collect()
}

fn strip_md(text: &str) -> String {
    text.replace("**", "")
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::new();
    let mut in_escape = false;
    for c in text.chars() {
        match (in_escape, c) {
            (false, '\x1b') => in_escape = true,
            (true, 'm') => in_escape = false,
            (true, _) => {}
            (false, c) => out.push(c),
        }
    }
    out
}

/// Navnet i fet skrift og profilfargen, for terminaler som forstår ANSI.
fn paint(p: &Profile) -> String {
    let [r, g, b] = color_rgb(&p.color).unwrap_or([255, 255, 255]);
    format!("\x1b[1;38;2;{r};{g};{b}m{}\x1b[0m", p.name)
}
