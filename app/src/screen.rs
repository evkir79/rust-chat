//! Skjermdelingen i appen: fange og sende skjermen, og sette sammen andres.
//!
//! En egen tråd fanger skjermen, skalerer den ned og deler den i ruter. Bare
//! ruter som har endret seg sendes, som JPEG. Køen til nettet er kort: er den
//! full, venter rutene til neste runde med nyeste innhold. Slik synker bare
//! bildefrekvensen på en treg linje, mens chat og tale går foran.
//! Ser ingen på, fanges ingenting.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use image::{RgbImage, RgbaImage};
use rust_chat::screen::{MAX_DATA, MAX_H, MAX_W, TILE, TILE_COST, from_b64, to_b64};

use crate::net::NetSender;

/// Hva som er viktigst når skjermen deles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Full oppløsning og lite komprimering: kode og dokumenter.
    Sharp,
    Balanced,
    /// Flere bilder i sekundet, lavere oppløsning: video og spill.
    Smooth,
}

impl Quality {
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Sharp, "skarp", "best til tekst og kode"),
        (Self::Balanced, "balansert", "passer til det meste"),
        (Self::Smooth, "flytende", "best til video og spill"),
    ];

    /// Tiden mellom hver fangst.
    fn tick(self) -> Duration {
        Duration::from_millis(match self {
            Self::Smooth => 33,
            _ => 100,
        })
    }

    /// Så mye (base64) sendes høyst i sekundet. Serverens grense er høyere.
    fn per_second(self) -> usize {
        match self {
            Self::Sharp => 1400 * 1024,
            Self::Balanced => 450 * 1024,
            Self::Smooth => 2000 * 1024,
        }
    }

    fn max_size(self) -> (u32, u32) {
        match self {
            Self::Sharp => (MAX_W, MAX_H),
            Self::Balanced => (1920, 1200),
            Self::Smooth => (1280, 800),
        }
    }

    fn jpeg(self) -> u8 {
        match self {
            Self::Sharp => 88,
            Self::Balanced => 72,
            Self::Smooth => 62,
        }
    }
}

/// Nabo-ruter som har endret seg sendes sammen, opptil så mange.
const MAX_RUN: u32 = 6;
/// Ruter som sendes på nytt hver runde selv om de er uendret, så hull fylles.
const REFRESH: usize = 2;

/// En skjerm man kan dele.
#[derive(Clone, Debug)]
pub struct Display {
    pub id: u32,
    pub label: String,
}

fn test_mode() -> bool {
    std::env::var_os("RUST_CHAT_SCREEN_TEST").is_some()
}

/// Kan denne plattformen dele skjerm?
pub fn supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows")) || test_mode()
}

/// Har appen lov til å se skjermen? Spør macOS om tilgang hvis ikke.
pub fn ensure_access() -> bool {
    #[cfg(target_os = "macos")]
    if !test_mode() {
        use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
        return CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess();
    }
    true
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn displays() -> Vec<Display> {
    if test_mode() {
        return vec![test_display()];
    }
    let mut list: Vec<(bool, Display)> = xcap::Monitor::all()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| {
            let id = m.id().ok()?;
            let name = m.friendly_name().or_else(|_| m.name()).unwrap_or_default();
            let (w, h) = (m.width().unwrap_or(0), m.height().unwrap_or(0));
            let label = format!("{name} {w}×{h}").trim().to_string();
            Some((m.is_primary().unwrap_or(false), Display { id, label }))
        })
        .collect();
    list.sort_by_key(|(primary, _)| !primary);
    list.into_iter().map(|(_, d)| d).collect()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn displays() -> Vec<Display> {
    if test_mode() {
        vec![test_display()]
    } else {
        Vec::new()
    }
}

fn test_display() -> Display {
    Display {
        id: 0,
        label: "testbilde 1280×800".into(),
    }
}

/// Gir et bilde av skjermen hver gang den kalles.
type Grab = Box<dyn FnMut() -> Result<RgbaImage, String>>;

fn source(id: u32) -> Result<Grab, String> {
    if test_mode() {
        let start = Instant::now();
        return Ok(Box::new(move || {
            Ok(test_image(start.elapsed().as_secs_f32()))
        }));
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let monitor = xcap::Monitor::all()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|m| m.id().is_ok_and(|i| i == id))
            .ok_or("Fant ikke skjermen. Er den koblet fra?")?;
        Ok(Box::new(move || {
            monitor.capture_image().map_err(|e| e.to_string())
        }))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = id;
        Err("Skjermdeling støttes ikke på Linux ennå, men du kan se på andres.".into())
    }
}

/// Et testbilde: fargerutenett med en firkant som beveger seg.
fn test_image(t: f32) -> RgbaImage {
    let bx = ((t * 0.5).sin() * 0.5 + 0.5) * 1080.0;
    RgbaImage::from_fn(1280, 800, |x, y| {
        let inside = (bx..bx + 200.0).contains(&(x as f32)) && (300..500).contains(&y);
        if inside {
            image::Rgba([255, 176, 0, 255])
        } else if x % 80 == 0 || y % 80 == 0 {
            image::Rgba([90, 90, 110, 255])
        } else {
            image::Rgba([(x / 8) as u8, (y / 5) as u8, 90, 255])
        }
    })
}

// ── Sende ──────────────────────────────────────────────────────────

struct ShareState {
    stop: AtomicBool,
    viewers: AtomicUsize,
    error: Mutex<Option<String>>,
}

/// Skjermen deles så lenge denne finnes.
pub struct Share {
    state: Arc<ShareState>,
}

impl Share {
    pub fn start(display: u32, quality: Quality, net: NetSender) -> Self {
        let state = Arc::new(ShareState {
            stop: AtomicBool::new(false),
            viewers: AtomicUsize::new(0),
            error: Mutex::new(None),
        });
        let s = state.clone();
        let spawned = std::thread::Builder::new()
            .name("skjermdeling".into())
            .spawn(move || {
                if let Err(e) = capture_loop(display, quality, &net, &s) {
                    *s.error.lock().unwrap() = Some(e);
                }
            });
        if let Err(e) = spawned {
            *state.error.lock().unwrap() = Some(e.to_string());
        }
        Self { state }
    }

    pub fn set_viewers(&self, n: usize) {
        self.state.viewers.store(n, Ordering::Relaxed);
    }

    pub fn take_error(&self) -> Option<String> {
        self.state.error.lock().unwrap().take()
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Relaxed);
    }
}

fn capture_loop(
    display: u32,
    quality: Quality,
    net: &NetSender,
    st: &ShareState,
) -> Result<(), String> {
    let tick = quality.tick();
    let mut last = Instant::now();
    let mut grab = source(display)?;
    let mut differ = Differ::new(quality.jpeg());
    let mut seen = 0;
    let mut failures = 0;
    while !st.stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        // Budsjettet følger den virkelige tiden, så farten er riktig selv om
        // selve skjermfangsten er treg.
        let passed = last.elapsed().clamp(tick, Duration::from_millis(200));
        last = started;
        let budget = (quality.per_second() as f64 * passed.as_secs_f64()) as usize;
        let viewers = st.viewers.load(Ordering::Relaxed);
        if viewers > seen {
            differ.resend_all(); // en ny seer trenger hele bildet
        }
        seen = viewers;
        // Ingen ser på, eller nettet henger etter: ikke fang noe nå.
        if viewers > 0 && net.tile_room() > 0 {
            match grab() {
                Ok(img) => {
                    failures = 0;
                    differ.update(scale(&img, quality.max_size()));
                    let mut sent = 0;
                    while sent < budget && net.tile_room() > 0 && !st.stop.load(Ordering::Relaxed) {
                        let Some(line) = differ.next_tile() else {
                            break;
                        };
                        sent += line.len() + TILE_COST;
                        if !net.send_tile(line) {
                            break;
                        }
                    }
                }
                Err(e) => {
                    failures += 1;
                    if failures >= 10 {
                        return Err(format!("Kunne ikke lese skjermen: {e}"));
                    }
                }
            }
        }
        std::thread::sleep(
            tick.saturating_sub(started.elapsed())
                .max(Duration::from_millis(5)),
        );
    }
    Ok(())
}

/// Skalerer ned til største tillatte størrelse og fjerner alfakanalen.
fn scale(img: &RgbaImage, (max_w, max_h): (u32, u32)) -> RgbImage {
    let (w, h) = img.dimensions();
    let k = (f64::from(max_w) / f64::from(w.max(1)))
        .min(f64::from(max_h) / f64::from(h.max(1)))
        .min(1.0);
    let rgb = |src: &RgbaImage| {
        let mut out = Vec::with_capacity(src.len() / 4 * 3);
        for px in src.as_raw().as_chunks::<4>().0 {
            out.extend_from_slice(&px[..3]);
        }
        RgbImage::from_raw(src.width(), src.height(), out).unwrap_or_default()
    };
    if k >= 1.0 {
        return rgb(img);
    }
    let (nw, nh) = (
        ((f64::from(w) * k) as u32).max(1),
        ((f64::from(h) * k) as u32).max(1),
    );
    rgb(&image::imageops::thumbnail(img, nw, nh))
}

/// Holder rede på hvilke ruter seerne mangler.
struct Differ {
    jpeg: u8,
    frame: RgbImage,
    cols: u32,
    rows: u32,
    dirty: Vec<bool>,
    /// Hvor neste runde begynner, så hele skjermen får sin tur.
    cursor: usize,
    refresh: usize,
}

impl Differ {
    fn new(jpeg: u8) -> Self {
        Self {
            jpeg,
            frame: RgbImage::default(),
            cols: 0,
            rows: 0,
            dirty: Vec::new(),
            cursor: 0,
            refresh: 0,
        }
    }

    fn resend_all(&mut self) {
        self.dirty.fill(true);
    }

    fn update(&mut self, new: RgbImage) {
        let (w, h) = new.dimensions();
        if self.frame.dimensions() != (w, h) {
            self.cols = w.div_ceil(TILE);
            self.rows = h.div_ceil(TILE);
            self.dirty = vec![true; (self.cols * self.rows) as usize];
            self.cursor = 0;
        } else {
            let (stride, old, raw) = (w as usize * 3, self.frame.as_raw(), new.as_raw());
            for i in 0..self.dirty.len() {
                if self.dirty[i] {
                    continue;
                }
                let (x, y, tw, th) = self.rect(i as u32, 1, w, h);
                let (a, n) = (x as usize * 3, tw as usize * 3);
                self.dirty[i] = (y..y + th).any(|row| {
                    let at = row as usize * stride + a;
                    old[at..at + n] != raw[at..at + n]
                });
            }
            for _ in 0..REFRESH.min(self.dirty.len()) {
                self.refresh = (self.refresh + 1) % self.dirty.len();
                self.dirty[self.refresh] = true;
            }
        }
        self.frame = new;
    }

    /// `run` ruter bortover fra rute `i`, i piksler.
    fn rect(&self, i: u32, run: u32, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let (x, y) = ((i % self.cols) * TILE, (i / self.cols) * TILE);
        (x, y, (run * TILE).min(w - x), TILE.min(h - y))
    }

    /// Neste bit å sende, som en ferdig `/s`-linje.
    fn next_tile(&mut self) -> Option<String> {
        let n = self.dirty.len();
        let i = (0..n)
            .map(|k| (self.cursor + k) % n)
            .find(|&i| self.dirty[i])?;
        let (w, h) = self.frame.dimensions();
        let col = i as u32 % self.cols;
        let mut run = 1;
        while run < MAX_RUN && col + run < self.cols && self.dirty[i + run as usize] {
            run += 1;
        }
        loop {
            let (x, y, tw, th) = self.rect(i as u32, run, w, h);
            let crop = image::imageops::crop_imm(&self.frame, x, y, tw, th).to_image();
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, self.jpeg)
                .encode_image(&crop)
                .ok()?;
            let data = to_b64(&jpeg);
            if data.len() > MAX_DATA && run > 1 {
                run = 1;
                continue;
            }
            self.dirty[i..i + run as usize].fill(false);
            self.cursor = (i + run as usize) % n;
            return Some(format!("/s {w} {h} {x} {y} {data}"));
        }
    }
}

// ── Motta ──────────────────────────────────────────────────────────

/// Bildet av en skjerm vi ser på, bygd opp bit for bit.
#[derive(Default)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
    /// Øker for hver bit, så vinduet vet når teksturen må oppdateres.
    pub version: u64,
    pub last: Option<Instant>,
}

/// Dekoder en bit. Bildet kommer fra andre, så størrelsen sjekkes før noe pakkes ut.
fn decode_tile(jpeg: &[u8]) -> Option<RgbImage> {
    let reader =
        || image::ImageReader::with_format(std::io::Cursor::new(jpeg), image::ImageFormat::Jpeg);
    let (w, h) = reader().into_dimensions().ok()?;
    let ok = (1..=MAX_RUN * TILE).contains(&w) && (1..=TILE).contains(&h);
    ok.then(|| reader().decode().ok().map(|i| i.to_rgb8()))?
}

/// Skjermene vi ser på. Billig å klone: alle kloner deler den samme.
#[derive(Clone, Default)]
pub struct Viewer(Arc<Mutex<HashMap<String, Canvas>>>);

impl Viewer {
    /// En bit fra serveren. Kalles fra nettverkstråden.
    pub fn receive(&self, from: &str, size: (u16, u16), at: (u16, u16), data: &str) {
        let (w, h) = (usize::from(size.0), usize::from(size.1));
        if w > MAX_W as usize || h > MAX_H as usize || at.0 >= size.0 || at.1 >= size.1 {
            return;
        }
        let Some(tile) = from_b64(data).and_then(|b| decode_tile(&b)) else {
            return;
        };
        let mut map = self.0.lock().unwrap();
        // Bare skjermen vi har åpnet (se `open`).
        let Some(c) = map.get_mut(&from.to_lowercase()) else {
            return;
        };
        if (c.w, c.h) != (w, h) {
            (c.w, c.h) = (w, h);
            c.rgba = [8, 8, 10, 255].repeat(w * h);
        }
        let (x0, y0) = (usize::from(at.0), usize::from(at.1));
        let tw = tile.width() as usize;
        let n = tw.min(w.saturating_sub(x0));
        for (row, src) in tile.as_raw().chunks_exact(tw * 3).enumerate() {
            let y = y0 + row;
            if y >= h {
                break;
            }
            let start = (y * w + x0) * 4;
            for (dst, px) in c.rgba[start..start + n * 4]
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<3>().0)
            {
                dst[..3].copy_from_slice(px);
            }
        }
        c.version += 1;
        c.last = Some(Instant::now());
    }

    pub fn open(&self, name: &str) {
        let mut map = self.0.lock().unwrap();
        map.clear();
        map.insert(name.to_lowercase(), Canvas::default());
    }

    pub fn close(&self) {
        self.0.lock().unwrap().clear();
    }

    pub fn with<R>(&self, name: &str, f: impl FnOnce(&Canvas) -> R) -> Option<R> {
        self.0.lock().unwrap().get(&name.to_lowercase()).map(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sender alle ventende biter til en seer, og gir antall biter.
    fn pump(d: &mut Differ, v: &Viewer) -> usize {
        let mut n = 0;
        while let Some(line) = d.next_tile() {
            let t = rust_chat::screen::parse(line.strip_prefix("/s ").unwrap()).expect("gyldig");
            v.receive("Kari", (t.w, t.h), (t.x, t.y), t.data);
            n += 1;
        }
        n
    }

    fn error(v: &Viewer, want: &RgbImage) -> f64 {
        v.with("kari", |c| {
            assert_eq!((c.w as u32, c.h as u32), want.dimensions());
            let sum: u64 = c
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(want.as_raw().as_chunks::<3>().0)
                .flat_map(|(a, b)| (0..3).map(move |i| u64::from(a[i].abs_diff(b[i]))))
                .sum();
            sum as f64 / want.as_raw().len() as f64
        })
        .unwrap()
    }

    #[test]
    fn screen_round_trip_sends_only_changes() {
        let (mut d, v) = (Differ::new(72), Viewer::default());
        v.open("Kari");
        let first = scale(&test_image(0.0), (1920, 1200));
        d.update(first.clone());
        let all = pump(&mut d, &v);
        assert!(error(&v, &first) < 6.0, "{}", error(&v, &first));

        // Uendret: bare de få rutene som alltid friskes opp.
        d.update(first.clone());
        assert!(pump(&mut d, &v) <= REFRESH);

        // En liten endring sender lite, og seeren får riktig bilde.
        let second = scale(&test_image(0.4), (1920, 1200));
        d.update(second.clone());
        let some = pump(&mut d, &v);
        assert!(some > 0 && some < all / 2, "{some} av {all}");
        assert!(error(&v, &second) < 6.0);

        // Ny størrelse (annen skjerm) starter på nytt.
        let small = RgbImage::from_pixel(130, 70, image::Rgb([200, 10, 10]));
        d.update(small.clone());
        assert!(pump(&mut d, &v) > 0);
        assert!(error(&v, &small) < 6.0);
    }

    #[test]
    fn big_screens_are_scaled_down() {
        let img = RgbaImage::new(5120, 2880);
        assert_eq!(scale(&img, (1920, 1200)).dimensions(), (1920, 1080));
        assert_eq!(
            scale(&RgbaImage::new(800, 600), (1920, 1200)).dimensions(),
            (800, 600)
        );
    }

    #[test]
    fn garbage_and_unopened_screens_are_ignored() {
        let v = Viewer::default();
        v.receive("ola", (100, 100), (0, 0), "AAAA");
        v.open("ola");
        v.receive("ola", (100, 100), (0, 0), "ikke jpeg");
        // Gyldig JPEG, men utenfor skjermen, på en tom skjerm eller altfor stor.
        let jpeg = |w, h| {
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut out)
                .encode_image(&RgbImage::new(w, h))
                .unwrap();
            to_b64(&out)
        };
        for (size, at) in [
            ((100, 100), (100, 99)),
            ((0, 100), (5, 5)),
            ((0, 0), (0, 0)),
        ] {
            v.receive("ola", size, at, &jpeg(64, 64));
        }
        v.receive("ola", (1900, 1500), (0, 0), &jpeg(1900, 1500));
        assert_eq!(v.with("ola", |c| c.version), Some(0));
        // En bit som stikker utenfor kanten klippes.
        v.receive("ola", (100, 100), (64, 64), &jpeg(64, 64));
        assert_eq!(v.with("ola", |c| c.version), Some(1));
    }

    /// Måler fangst av den ekte skjermen. Skriver bare ut tall, aldri innhold.
    /// Kjør: `cargo test --release -p rust-chat-app -- --ignored --nocapture real_screen`
    #[test]
    #[ignore = "trenger en skjerm og tilgang til skjermopptak"]
    fn real_screen_is_fast_enough() {
        let display = displays().first().cloned().expect("en skjerm");
        let mut grab = source(display.id).unwrap();
        let (mut d, v) = (Differ::new(72), Viewer::default());
        v.open("Kari");
        for round in 0..5 {
            let t = Instant::now();
            let img = grab().unwrap();
            let grabbed = t.elapsed();
            let small = scale(&img, (1920, 1200));
            d.update(small.clone());
            let prepared = t.elapsed();
            let n = pump(&mut d, &v);
            println!(
                "{round}: fangst {grabbed:?}, klar {prepared:?}, {n} biter, totalt {:?}",
                t.elapsed()
            );
            assert!(error(&v, &small) < 8.0);
        }
    }
}
