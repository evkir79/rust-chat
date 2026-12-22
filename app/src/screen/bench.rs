//! Målinger av skjermdelingen på syntetisk innhold, uten ekte skjermopptak.
//!
//! ```text
//! XDG_CONFIG_HOME=$(mktemp -d) cargo test --profile prove -p rust-chat-app \
//!     -- --ignored --nocapture --test-threads 1 maal_
//! ```
//!
//! `maal_trinn` måler hva hvert trinn koster. `maal_linje` kjører en ekte
//! server, den ekte delingen og en seer over QUIC gjennom en strupet linje,
//! mens den som deler også sender tale.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::AtomicU64;

use rust_chat::{Event, Hub, quic};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UdpSocket;

use super::*;
use crate::net::{Net, NetMsg};
use crate::voice::Voice;

#[derive(Clone, Copy, Debug)]
enum Content {
    /// Kode som ruller jevnt oppover.
    Text,
    /// Alt i bildet beveger seg, som video eller et spill.
    Video,
    /// Ingenting skjer.
    Still,
}

/// Rutene i merket øverst til venstre: bildets nummer som svart og hvitt.
const BITS: u32 = 16;
const BLOCK: u32 = 24;

/// Falske «bokstaver»: tynne streker i et fast mønster, på mørk bunn.
fn page(w: u32, h: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(w, h, image::Rgba([18, 18, 24, 255]));
    let mut seed = 7u32;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for line in 0..h / 18 {
        let len = next() % (w / 9);
        let indent = next() % 8 * 4;
        for col in indent..len.max(indent) {
            if next() % 6 == 0 {
                continue;
            }
            let glyph = next();
            for gy in 0..11 {
                for gx in 0..6 {
                    if glyph >> ((gx + gy * 5) % 31) & 1 == 1 {
                        let (x, y) = (col * 9 + gx + 8, line * 18 + gy + 3);
                        if x < w && y < h {
                            img.put_pixel(x, y, image::Rgba([215, 215, 200, 255]));
                        }
                    }
                }
            }
        }
    }
    img
}

/// Bilde nummer `n` ved tiden `t`.
struct Synth {
    content: Content,
    w: u32,
    h: u32,
    page: RgbaImage,
}

impl Synth {
    fn new(content: Content, w: u32, h: u32) -> Self {
        Self {
            content,
            w,
            h,
            page: page(w, h * 3),
        }
    }

    fn frame(&self, t: f32, n: u32) -> RgbaImage {
        let (w, h) = (self.w, self.h);
        let row = w as usize * 4;
        let mut img = match self.content {
            Content::Text | Content::Still => {
                let off = if matches!(self.content, Content::Text) {
                    (t * 120.0) as usize % (2 * h as usize)
                } else {
                    0
                };
                let raw = self.page.as_raw()[off * row..(off + h as usize) * row].to_vec();
                RgbaImage::from_raw(w, h, raw).expect("størrelse")
            }
            Content::Video => {
                let s = (t * 90.0) as u32;
                RgbaImage::from_fn(w, h, |x, y| {
                    let (a, b) = (x + s, y + s / 2);
                    let grain = (a.wrapping_mul(2654435761) ^ b.wrapping_mul(40503)) >> 28;
                    image::Rgba([
                        ((a / 3) % 256) as u8,
                        ((((a + b) / 4) % 256) as u8).wrapping_add(grain as u8 / 2),
                        ((b / 2 + grain) % 256) as u8,
                        255,
                    ])
                })
            }
        };
        if !matches!(self.content, Content::Still) {
            for y in 0..BLOCK {
                for x in 0..BITS * BLOCK {
                    let on = n >> (x / BLOCK) & 1 == 1;
                    let v = if on { 255 } else { 0 };
                    img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
                }
            }
        }
        img
    }
}

fn marker(c: &Canvas) -> Option<u32> {
    if c.w < (BITS * BLOCK) as usize || c.h < BLOCK as usize {
        return None;
    }
    let at = |i: u32| {
        let x = (i * BLOCK + BLOCK / 2) as usize;
        c.rgba[((BLOCK / 2) as usize * c.w + x) * 4]
    };
    Some((0..BITS).filter(|&i| at(i) > 128).map(|i| 1 << i).sum())
}

fn percentiles(mut v: Vec<f64>) -> String {
    if v.is_empty() {
        return "ingen".into();
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize];
    format!("{:.0}/{:.0}/{:.0}", at(0.5), at(0.95), at(1.0))
}

// ── Trinn for trinn ────────────────────────────────────────────────

#[test]
#[ignore = "måling"]
fn maal_trinn() {
    println!("ms median/95 %/verst, 20 bilder à 33 ms bevegelse");
    for (w, h) in [(1280, 800), (2560, 1440)] {
        for content in [Content::Text, Content::Video, Content::Still] {
            let synth = Synth::new(content, w, h);
            for (q, name, _) in Quality::ALL {
                let mut d = Differ::new(q.jpeg());
                let v = Viewer::default();
                v.open("a");
                let (mut sc, mut di, mut en, mut de) = (vec![], vec![], vec![], vec![]);
                let (mut bytes, mut tiles) = (0, 0);
                for n in 0..21u32 {
                    let img = synth.frame(n as f32 / 30.0, n);
                    let t = Instant::now();
                    let small = scale(&img, q.max_size());
                    let a = t.elapsed();
                    d.update(small, 0);
                    let b = t.elapsed();
                    let mut lines = Vec::new();
                    loop {
                        let next = d.next_tiles(workers());
                        if next.is_empty() {
                            break;
                        }
                        lines.extend(next);
                    }
                    let c = t.elapsed();
                    for l in &lines {
                        let t =
                            rust_chat::screen::parse(l.strip_prefix("/s ").unwrap()).expect("ok");
                        v.receive("a", (t.w, t.h), (t.x, t.y), t.data);
                    }
                    let e = t.elapsed();
                    if n > 0 {
                        sc.push(a.as_secs_f64() * 1e3);
                        di.push((b - a).as_secs_f64() * 1e3);
                        en.push((c - b).as_secs_f64() * 1e3);
                        de.push((e - c).as_secs_f64() * 1e3);
                        bytes += lines.iter().map(String::len).sum::<usize>();
                        tiles += lines.len();
                    }
                }
                println!(
                    "{w}×{h} {content:?} {name}: skaler {} sammenlign {} kod {} dekod {} | {} kB og {} biter per bilde",
                    percentiles(sc),
                    percentiles(di),
                    percentiles(en),
                    percentiles(de),
                    bytes / 20 / 1024,
                    tiles / 20
                );
            }
        }
    }
}

// ── Over en strupet linje ──────────────────────────────────────────

/// Slipper pakker gjennom med `rate` byte/s. Køen er kort, som i en ruter;
/// det som ikke får plass kastes.
async fn pipe(
    mut queue: tokio::sync::mpsc::Receiver<Vec<u8>>,
    rate: f64,
    out: Arc<UdpSocket>,
    to: Arc<Mutex<Option<SocketAddr>>>,
    sent: Arc<AtomicU64>,
) {
    let mut free_at = tokio::time::Instant::now();
    while let Some(p) = queue.recv().await {
        free_at = free_at.max(tokio::time::Instant::now() - Duration::from_millis(5));
        free_at += Duration::from_secs_f64(p.len() as f64 / rate);
        tokio::time::sleep_until(free_at).await;
        sent.fetch_add(p.len() as u64, Ordering::Relaxed);
        let to = *to.lock().unwrap();
        if let Some(to) = to {
            let _ = out.send_to(&p, to).await;
        }
    }
}

/// En UDP-mellommann foran `server`: `up` byte/s mot serveren, `down` tilbake.
async fn proxy(server: SocketAddr, up: f64, down: f64) -> (SocketAddr, Arc<AtomicU64>) {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let back = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr = front.local_addr().unwrap();
    let client = Arc::new(Mutex::new(None));
    let sent_up = Arc::new(AtomicU64::new(0));
    // Rundt 100 ms kø, men aldri så lite at et par pakker fyller den.
    let room = |rate: f64| ((rate / 10.0 / 1200.0) as usize).max(32);
    let (tx_up, rx_up) = tokio::sync::mpsc::channel(room(up));
    let (tx_down, rx_down) = tokio::sync::mpsc::channel(room(down));
    let to_server = Arc::new(Mutex::new(Some(server)));
    tokio::spawn(pipe(rx_up, up, back.clone(), to_server, sent_up.clone()));
    tokio::spawn(pipe(
        rx_down,
        down,
        front.clone(),
        client.clone(),
        Arc::default(),
    ));
    tokio::spawn(async move {
        let mut buf = vec![0; 65536];
        while let Ok((n, from)) = front.recv_from(&mut buf).await {
            *client.lock().unwrap() = Some(from);
            let _ = tx_up.try_send(buf[..n].to_vec());
        }
    });
    tokio::spawn(async move {
        let mut buf = vec![0; 65536];
        while let Ok((n, _)) = back.recv_from(&mut buf).await {
            let _ = tx_down.try_send(buf[..n].to_vec());
        }
    });
    (addr, sent_up)
}

struct Run {
    content: Content,
    quality: Quality,
    /// Byte/s for den som deler (opp) og den som ser (ned).
    up: f64,
    down: f64,
}

const SECONDS: u64 = 8;

async fn run(r: Run) {
    let dir = std::env::temp_dir().join(format!("skjermmaal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let hub = Hub::new()
        .with_accounts(&dir.join("u.json"), &dir.join("d.jsonl"))
        .unwrap();
    let endpoint = quic::server_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
    let server = endpoint.local_addr().unwrap();
    tokio::spawn(quic::run(endpoint, hub));
    let (near_sharer, sent_up) = proxy(server, r.up, 12e6).await;
    let (near_viewer, _) = proxy(server, 12e6, r.down).await;

    // Den som deler: det ekte nettverkslaget i appen.
    let net = Net::start(
        eframe::egui::Context::default(),
        Voice::new(),
        Viewer::default(),
    );
    net.connect(&format!("udp://{near_sharer}"));
    let wait = |net: &Net| loop {
        match net.rx.recv_timeout(Duration::from_secs(5)).expect("svar") {
            NetMsg::Connected(_) => break,
            NetMsg::Disconnected(e) => panic!("{e}"),
            _ => {}
        }
    };
    wait(&net);
    for line in ["/json", "/registrer kari passord123", "/tale", "/skjerm"] {
        net.send(line);
    }
    tokio::time::sleep(Duration::from_millis(600)).await;

    // Seeren.
    let mut q = quic::connect(near_viewer).await.unwrap();
    for line in [
        "/json",
        "/registrer ola passord123",
        "/tale",
        "/skjerm se kari",
    ] {
        q.send
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }
    let mut lines = BufReader::new(q.recv).lines();
    tokio::time::sleep(Duration::from_millis(600)).await;

    let grabbed: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let synth = Synth::new(r.content, 1280, 800);
    let times = grabbed.clone();
    let share = Share::start_with(
        move || {
            let start = Instant::now();
            Ok(Box::new(move || {
                let mut times = times.lock().unwrap();
                times.push(Instant::now());
                let n = times.len() as u32 - 1;
                drop(times);
                Ok(Some(synth.frame(start.elapsed().as_secs_f32(), n)))
            }) as Grab)
        },
        r.quality,
        net.sender(),
    );
    share.set_viewers(1);
    let began = Instant::now();

    // Tale 50 ganger i sekundet fra den som deler.
    let spoken: Arc<Mutex<VecDeque<(String, Instant)>>> = Arc::default();
    let (sender, said) = (net.sender(), spoken.clone());
    let talk = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        let mut n = 0u32;
        loop {
            tick.tick().await;
            n += 1;
            let samples: Vec<i16> = (0..320u32)
                .map(|i| ((i * n * 37) % 8000) as i16 - 4000)
                .collect();
            let data = rust_chat::voice::encode_b64(&samples);
            said.lock()
                .unwrap()
                .push_back((data.clone(), Instant::now()));
            sender.send(format!("/v {data}"));
        }
    });

    let viewer = Viewer::default();
    viewer.open("kari");
    let (mut voice_ms, mut screen_ms, mut gaps) = (vec![], vec![], vec![]);
    let (mut last_voice, mut shown, mut frames, mut tiles) = (None::<Instant>, u32::MAX, 0, 0u32);
    let mut whole = None;
    let end = tokio::time::Instant::now() + Duration::from_secs(SECONDS);
    while let Ok(Ok(Some(line))) = tokio::time::timeout_at(end, lines.next_line()).await {
        match serde_json::from_str::<Event>(&line) {
            Ok(Event::Audio { data, .. }) => {
                let now = Instant::now();
                let mut said = spoken.lock().unwrap();
                while let Some((d, t)) = said.pop_front() {
                    if d == data {
                        voice_ms.push((now - t).as_secs_f64() * 1e3);
                        break;
                    }
                }
                if let Some(l) = last_voice.replace(now) {
                    gaps.push((now - l).as_secs_f64() * 1e3);
                }
            }
            Ok(Event::Screen {
                from,
                w,
                h,
                x,
                y,
                data,
            }) => {
                viewer.receive(&from, (w, h), (x, y), &data);
                tiles += 1;
                // Noen få piksler kan tilfeldigvis ha bakgrunnsfargen.
                if whole.is_none()
                    && tiles.is_multiple_of(8)
                    && viewer
                        .with("kari", |c| {
                            let all = c.rgba.as_chunks::<4>().0.iter();
                            all.filter(|p| p[..3] == [8, 8, 10]).count() < c.w * c.h / 100
                        })
                        .unwrap_or(false)
                {
                    whole = Some(began.elapsed());
                }
                if (x, y) == (0, 0)
                    && let Some(Some(n)) = viewer.with("kari", marker)
                    && n != shown
                    && let Some(t) = grabbed.lock().unwrap().get(n as usize)
                {
                    shown = n;
                    frames += 1;
                    screen_ms.push(t.elapsed().as_secs_f64() * 1e3);
                }
            }
            _ => {}
        }
    }
    talk.abort();
    drop(share);
    let said = SECONDS * 50;
    println!(
        "{:?} {:?} opp {:.0} kB/s ned {:.0} kB/s: {:.1} bilder/s, forsinkelse {} ms, hele bildet etter {}, {} biter, {:.0} kB/s opp, tale {}/{said} forsinkelse {} ms, verste hull {} ms",
        r.content,
        r.quality,
        r.up / 1e3,
        r.down / 1e3,
        f64::from(frames) / SECONDS as f64,
        percentiles(screen_ms),
        whole.map_or("aldri".into(), |d: Duration| format!(
            "{:.1} s",
            d.as_secs_f64()
        )),
        tiles,
        sent_up.load(Ordering::Relaxed) as f64 / 1e3 / began.elapsed().as_secs_f64(),
        voice_ms.len(),
        percentiles(voice_ms),
        percentiles(gaps),
    );
}

/// `MAAL=tekst,video,stille`, `MAAL_Q=skarp,flytende` og
/// `MAAL_L=rask,tregopp,tregned` snevrer inn.
#[test]
#[ignore = "måling"]
fn maal_linje() {
    let pick = |var: &str, name: &str| {
        std::env::var(var).map_or(true, |v| v.split(',').any(|p| p == name))
    };
    let rt = tokio::runtime::Runtime::new().unwrap();
    for (content, c) in [
        (Content::Text, "tekst"),
        (Content::Video, "video"),
        (Content::Still, "stille"),
    ] {
        for (quality, q) in [(Quality::Sharp, "skarp"), (Quality::Smooth, "flytende")] {
            for (up, down, l) in [
                (12e6, 12e6, "rask"),
                (600e3, 12e6, "tregopp"),
                (12e6, 300e3, "tregned"),
            ] {
                if pick("MAAL", c) && pick("MAAL_Q", q) && pick("MAAL_L", l) {
                    rt.block_on(run(Run {
                        content,
                        quality,
                        up,
                        down,
                    }));
                }
            }
        }
    }
}

/// Deler testinnhold til en kjørende testserver i 40 sekunder, så man kan se på
/// det i appen (`send:/skjerm se petter`). Adressen står i `MAAL_ADDR`.
#[test]
#[ignore = "trenger en testserver"]
fn del_til_testserver() {
    let Ok(addr) = std::env::var("MAAL_ADDR") else {
        return;
    };
    let net = Net::start(
        eframe::egui::Context::default(),
        Voice::new(),
        Viewer::default(),
    );
    net.connect(&addr);
    loop {
        match net.rx.recv_timeout(Duration::from_secs(5)).expect("svar") {
            NetMsg::Connected(_) => break,
            NetMsg::Disconnected(e) => panic!("{e}"),
            _ => {}
        }
    }
    for line in ["/json", "/registrer petter passord123", "/skjerm"] {
        net.send(line);
    }
    std::thread::sleep(Duration::from_millis(600));
    let synth = Synth::new(Content::Text, 1280, 800);
    let share = Share::start_with(
        move || {
            let start = Instant::now();
            Ok(Box::new(move || Ok(Some(synth.frame(start.elapsed().as_secs_f32(), 0)))) as Grab)
        },
        Quality::Sharp,
        net.sender(),
    );
    share.set_viewers(1);
    std::thread::sleep(Duration::from_secs(40));
}
