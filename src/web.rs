//! Nettklient. Samme program serverer både nettsiden og en WebSocket-inngang,
//! så folk kan chatte i nettleseren uten å laste ned noe. WebSocket-en bruker
//! den samme [`Hub`]-en og den samme JSON-protokollen som terminalklienten:
//! én [`Event`] per linje.

use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

use crate::Hub;
use crate::protocol::{Event, now};

/// Selve siden, bakt inn i programmet så det ikke trengs noen filer ved siden av.
const PAGE: &str = include_str!("web/index.html");

/// Samme spamgrense som terminaløkten: linjer per vindu.
const RATE_LIMIT: usize = 15;
const RATE_WINDOW: Duration = Duration::from_secs(5);
const MAX_LINE: usize = 32 * 1024;
const MAX_BATCH: usize = 256;

/// Tar imot HTTP- og WebSocket-tilkoblinger for alltid.
pub async fn run(listener: TcpListener, hub: Hub) -> anyhow::Result<()> {
    loop {
        let (socket, addr) = match listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                eprintln!("[!] web  accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let hub = hub.clone();
        tokio::spawn(async move {
            if let Err(e) = handle(socket, hub).await {
                crate::log(format_args!("[!] web  {addr}: {e}"));
            }
        });
    }
}

async fn handle(stream: TcpStream, hub: Hub) -> anyhow::Result<()> {
    // Vi ser på forespørselen uten å spise den, så WebSocket-håndtrykket
    // fortsatt får hele GET-en.
    let head = peek_head(&stream).await?;
    if head.to_lowercase().contains("upgrade: websocket") {
        let ws = tokio_tungstenite::accept_async(stream).await?;
        crate::log(format_args!("[+] web  nettklient koblet til"));
        let result = chat(ws, hub).await;
        crate::log(format_args!("[-] web  nettklient koblet fra"));
        result
    } else {
        serve_page(stream, &head).await
    }
}

/// Leser forespørselens hoder uten å fjerne dem fra strømmen.
async fn peek_head(stream: &TcpStream) -> anyhow::Result<String> {
    let mut buf = vec![0u8; 4096];
    for _ in 0..50 {
        let n = stream.peek(&mut buf).await?;
        if n == 0 {
            anyhow::bail!("tom forespørsel");
        }
        if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") || n >= buf.len() {
            return Ok(String::from_utf8_lossy(&buf[..n]).into_owned());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Serverer selve nettsiden på en vanlig GET.
async fn serve_page(mut stream: TcpStream, head: &str) -> anyhow::Result<()> {
    let (status, body, ctype) = if head.starts_with("GET ") {
        ("200 OK", PAGE, "text/html; charset=utf-8")
    } else {
        ("405 Method Not Allowed", "", "text/plain")
    };
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(resp.as_bytes()).await?;
    stream.shutdown().await.ok();
    Ok(())
}

/// Kjører én nettklient-økt over WebSocket til den kobler fra.
async fn chat(ws: WebSocketStream<TcpStream>, hub: Hub) -> anyhow::Result<()> {
    let (mut tx, mut rx) = ws.split();
    let mut client = hub.join();
    let mut limiter = Limiter::new();

    send_batch(&mut tx, client.room_snapshot()).await?;

    loop {
        tokio::select! {
            incoming = rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(t))) => {
                        let line = t.as_str().trim();
                        if line.is_empty() || line.len() > MAX_LINE {
                            continue;
                        }
                        if !is_free(line) && !limiter.allow() {
                            if !limiter.warned {
                                limiter.warned = true;
                                send_batch(&mut tx, vec![system("Rolig nå! Du sender for mye. Vent litt.")]).await?;
                            }
                            continue;
                        }
                        let events = client.input(line);
                        send_batch(&mut tx, events).await?;
                    }
                    Some(Ok(Message::Ping(p))) => tx.send(Message::Pong(p)).await?,
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(e)) => {
                        crate::log(format_args!("[!] web  {e}"));
                        break;
                    }
                    _ => {}
                }
            }
            event = client.recv() => {
                let Some(first) = event else { break };
                // Ta med alt som allerede venter, så det blir én melding i stedet for mange.
                let mut out = Vec::new();
                let mut next = Some(first);
                let mut batch = 0;
                while let Some((own, event)) = next {
                    if !skip_own(own, &event) {
                        out.push(event);
                    }
                    batch += 1;
                    next = if batch < MAX_BATCH { client.try_recv() } else { None };
                }
                send_batch(&mut tx, out).await?;
            }
        }
    }
    Ok(())
}

/// Sender flere hendelser som én melding, én JSON-linje hver (som TCP-protokollen).
async fn send_batch(
    tx: &mut futures_util::stream::SplitSink<WebSocketStream<TcpStream>, Message>,
    events: Vec<Event>,
) -> anyhow::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let mut out = String::new();
    for event in &events {
        out.push_str(&serde_json::to_string(event)?);
        out.push('\n');
    }
    tx.send(Message::Text(out.into())).await?;
    Ok(())
}

/// Nettklienten får egne meldinger (med tidsstempel) fra serveren, så den
/// skal ikke få sine egne «skriver»- og system-hendelser i retur.
fn skip_own(own: bool, event: &Event) -> bool {
    own && matches!(event, Event::Typing { .. } | Event::System { .. })
}

fn system(text: &str) -> Event {
    Event::System {
        text: text.into(),
        ts: now(),
    }
}

/// Kommandoer klienten sender ofte av seg selv, og som ikke telles som spam.
fn is_free(line: &str) -> bool {
    line.starts_with("/pixel ") || line == "/typing" || line.starts_with("/key ")
}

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
