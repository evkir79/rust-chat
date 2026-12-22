//! Skjermdelingen i appen: fange og sende skjermen, og sette sammen andres.
//!
//! En egen tråd fanger skjermen, skalerer den ned og deler den i ruter. Bare
//! ruter som har endret seg sendes, som JPEG, kodet på noen få tråder. Køen til
//! nettet er kort: er den full, venter rutene til neste runde med nyeste
//! innhold. På en treg linje synker først bildekvaliteten og så
//! bildefrekvensen, mens chat og tale går foran. Står bildet stille, skjerpes
//! det. Ser ingen på, fanges ingenting.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use image::{RgbImage, RgbaImage};
use rust_chat::screen::{MAX_DATA, MAX_H, MAX_W, TILE, TILE_COST, from_b64, to_b64};

use crate::net::NetSender;

/// Hva som er viktigst når skjermen deles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Full oppløsning og lite komprimering: kode og dokumenter.
    Sharp,
    /// Flere bilder i sekundet, lavere oppløsning: video og spill.
    Smooth,
}

impl Quality {
    pub const ALL: [(Self, &str, &str); 2] = [
        (Self::Sharp, "skarp tekst", "kode og dokumenter"),
        (Self::Smooth, "jevn bevegelse", "spill og video"),
    ];

    /// Tiden mellom hver fangst.
    fn tick(self) -> Duration {
        Duration::from_millis(match self {
            Self::Sharp => 66,
            Self::Smooth => 33,
        })
    }

    /// Så mye (base64) sendes høyst i sekundet. Serverens grense er høyere.
    fn per_second(self) -> usize {
        match self {
            Self::Sharp => 2000 * 1024,
            Self::Smooth => 2400 * 1024,
        }
    }

    fn max_size(self) -> (u32, u32) {
        match self {
            Self::Sharp => (MAX_W, MAX_H),
            Self::Smooth => (1280, 800),
        }
    }

    fn jpeg(self) -> u8 {
        match self {
            Self::Sharp => 88,
            Self::Smooth => 62,
        }
    }
}

/// Rutene som sendes når bildet har stått stille, får denne kvaliteten.
const STILL_JPEG: u8 = 88;
/// Så lenge må bildet stå stille før det skjerpes.
const STILL_AFTER: Duration = Duration::from_millis(500);
/// Så mye kan kvaliteten senkes når linjen ikke henger med.
const MAX_DROP: u8 = 30;

/// Tråder til skalering og koding. Halve maskinen, så tale og vindu får plass.
fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
}

/// Nabo-ruter som har endret seg sendes sammen, opptil så mange.
const MAX_RUN: u32 = 6;
/// Så mange uendrede ruter sendes på nytt i sekundet, så hull fylles.
const REFRESH_PER_SEC: f64 = 4.0;

/// Det som kan deles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Screen(u32),
    Window(u32),
}

impl Target {
    /// Systemets nummer på skjermen eller vinduet.
    pub fn id(self) -> u32 {
        match self {
            Self::Screen(id) | Self::Window(id) => id,
        }
    }
}

/// En skjerm eller et vindu i lista man velger fra.
#[derive(Clone, Debug)]
pub struct Choice {
    pub target: Target,
    pub label: String,
}

/// Så mange vinduer vises i velgeren, de fremste først.
#[cfg(any(target_os = "macos", target_os = "windows"))]
const MAX_WINDOWS: usize = 12;
/// Største forhåndsbilde.
pub const THUMB: (u32, u32) = (192, 120);

/// Valgene og forhåndsbildene deres. Bildene tas i en egen tråd, så vinduet
/// ikke venter; de forsvinner når velgeren lukkes.
pub struct Picker {
    pub choices: Vec<Choice>,
    thumbs: mpsc::Receiver<(Target, RgbImage)>,
}

impl Picker {
    pub fn open(choices: Vec<Choice>) -> Self {
        let (tx, thumbs) = mpsc::channel();
        let targets: Vec<Target> = choices.iter().map(|c| c.target).collect();
        let spawned = std::thread::Builder::new()
            .name("forhåndsbilder".into())
            .spawn(move || {
                for target in targets {
                    let Ok(Some(img)) = source(target).and_then(|mut grab| grab()) else {
                        continue;
                    };
                    if tx.send((target, scale(&img, THUMB))).is_err() {
                        return; // velgeren er lukket
                    }
                }
            });
        if let Err(e) = spawned {
            eprintln!("skjermdeling: ingen forhåndsbilder: {e}");
        }
        Self { choices, thumbs }
    }

    /// Forhåndsbilder som har kommet siden sist.
    pub fn new_thumbs(&self) -> impl Iterator<Item = (Target, RgbImage)> + '_ {
        self.thumbs.try_iter()
    }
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

/// Skjermene (hovedskjermen først) og deretter vinduene som kan deles.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn targets() -> Vec<Choice> {
    if test_mode() {
        return test_targets();
    }
    let mut screens: Vec<(bool, Choice)> = xcap::Monitor::all()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| {
            let target = Target::Screen(m.id().ok()?);
            let name = m.friendly_name().or_else(|_| m.name()).unwrap_or_default();
            let (w, h) = (m.width().unwrap_or(0), m.height().unwrap_or(0));
            let label = format!("{name} {w}×{h}").trim().to_string();
            Some((m.is_primary().unwrap_or(false), Choice { target, label }))
        })
        .collect();
    screens.sort_by_key(|(primary, _)| !primary);
    let mut list: Vec<Choice> = screens.into_iter().map(|(_, c)| c).collect();
    let me = std::process::id();
    let windows = xcap::Window::all()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|w| {
            // Ikke oss selv, ikke skjulte, og ikke småting som menylinjer og ikoner.
            if w.pid().ok()? == me
                || w.is_minimized().unwrap_or(false)
                || w.width().ok()? < 200
                || w.height().ok()? < 120
            {
                return None;
            }
            let app = w.app_name().unwrap_or_default();
            let title = w.title().unwrap_or_default();
            let label = window_label(&app, &title)?;
            let target = Target::Window(w.id().ok()?);
            Some(Choice { target, label })
        })
        .take(MAX_WINDOWS);
    list.extend(windows);
    list
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn targets() -> Vec<Choice> {
    if test_mode() {
        test_targets()
    } else {
        Vec::new()
    }
}

/// Navnet på et vindu i velgeren. `None` for systemets egne flater.
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn window_label(app: &str, title: &str) -> Option<String> {
    const SYSTEM: [&str; 5] = [
        "Window Server",
        "Dock",
        "Control Centre",
        "Control Center",
        "Notification Center",
    ];
    let (app, title) = (app.trim(), title.trim());
    if title.is_empty() || SYSTEM.contains(&app) || title == "Program Manager" {
        return None;
    }
    Some(if app.is_empty() || title.contains(app) {
        title.to_string()
    } else {
        format!("{app}: {title}")
    })
}

fn test_targets() -> Vec<Choice> {
    let choice = |target, label: &str| Choice {
        target,
        label: label.into(),
    };
    vec![
        choice(Target::Screen(0), "testbilde 1280×800"),
        choice(Target::Window(1), "testvindu: kode"),
    ]
}

/// Gir et bilde hver gang den kalles, eller `None` hvis det ikke er noe å vise
/// akkurat nå (vinduet er minimert).
type Grab = Box<dyn FnMut() -> Result<Option<RgbaImage>, String>>;

fn source(target: Target) -> Result<Grab, String> {
    if test_mode() {
        let start = Instant::now();
        return Ok(Box::new(move || {
            let img = test_image(start.elapsed().as_secs_f32());
            Ok(Some(match target {
                Target::Screen(_) => img,
                Target::Window(_) => image::imageops::crop_imm(&img, 0, 200, 800, 500).to_image(),
            }))
        }));
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        match target {
            Target::Screen(id) => {
                let monitor = xcap::Monitor::all()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|m| m.id().is_ok_and(|i| i == id))
                    .ok_or("Fant ikke skjermen. Er den koblet fra?")?;
                Ok(Box::new(move || {
                    monitor.capture_image().map(Some).map_err(|e| e.to_string())
                }))
            }
            Target::Window(id) => {
                let window = xcap::Window::all()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .find(|w| w.id().is_ok_and(|i| i == id))
                    .ok_or("Fant ikke vinduet. Er det lukket?")?;
                Ok(Box::new(move || {
                    if window.is_minimized().unwrap_or(false) {
                        return Ok(None);
                    }
                    window.capture_image().map(Some).map_err(|e| e.to_string())
                }))
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = target;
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
    pub fn start(target: Target, quality: Quality, net: NetSender) -> Self {
        Self::start_with(move || source(target), quality, net)
    }

    /// Som [`Share::start`], men med en egen bildekilde (målingene bruker det).
    fn start_with(
        make: impl FnOnce() -> Result<Grab, String> + Send + 'static,
        quality: Quality,
        net: NetSender,
    ) -> Self {
        let state = Arc::new(ShareState {
            stop: AtomicBool::new(false),
            viewers: AtomicUsize::new(0),
            error: Mutex::new(None),
        });
        let s = state.clone();
        let spawned = std::thread::Builder::new()
            .name("skjermdeling".into())
            .spawn(move || {
                if let Err(e) = make().and_then(|grab| capture_loop(grab, quality, &net, &s)) {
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
    mut grab: Grab,
    quality: Quality,
    net: &NetSender,
    st: &ShareState,
) -> Result<(), String> {
    let tick = quality.tick();
    let mut last = Instant::now();
    let mut differ = Differ::new(quality.jpeg());
    let threads = workers();
    // Ferdig kodede linjer som venter på plass i køen.
    let mut ready = VecDeque::new();
    let mut seen = 0;
    let mut failures = 0;
    let mut refresh = 0.0;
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
                Ok(None) => failures = 0,
                Ok(Some(img)) => {
                    failures = 0;
                    refresh += REFRESH_PER_SEC * passed.as_secs_f64();
                    differ.update(scale(&img, quality.max_size()), refresh as usize);
                    refresh = refresh.fract();
                    let mut sent = 0;
                    while sent < budget && !st.stop.load(Ordering::Relaxed) {
                        if ready.is_empty() {
                            ready.extend(differ.next_tiles(threads));
                        }
                        if ready.is_empty() {
                            break;
                        }
                        if net.tile_room() == 0 {
                            // Vent litt på linjen, men ikke forbi neste fangst.
                            if started.elapsed() >= tick {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        let Some(line) = ready.pop_front() else {
                            break;
                        };
                        sent += line.len() + TILE_COST;
                        if !net.send_tile(line) {
                            break;
                        }
                    }
                    differ.adapt();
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
                .max(Duration::from_millis(2)),
        );
    }
    Ok(())
}

/// Skalerer ned til største tillatte størrelse og fjerner alfakanalen. Hver
/// piksel er snittet av de den dekker, regnet ut i vannrette striper på tråder.
fn scale(img: &RgbaImage, (max_w, max_h): (u32, u32)) -> RgbImage {
    let (w, h) = img.dimensions();
    let k = (f64::from(max_w) / f64::from(w.max(1)))
        .min(f64::from(max_h) / f64::from(h.max(1)))
        .min(1.0);
    let (nw, nh) = (
        ((f64::from(w) * k) as u32).max(1),
        ((f64::from(h) * k) as u32).max(1),
    );
    if w == 0 || h == 0 {
        return RgbImage::default();
    }
    let (w, h, nw, nh) = (w as usize, h as usize, nw as usize, nh as usize);
    // Kildepikslene [fra, til) bak piksel `i` av `n`.
    let span = |i: usize, src: usize, n: usize| {
        let from = i * src / n;
        (from, ((i + 1) * src / n).max(from + 1))
    };
    let cols: Vec<(usize, usize)> = (0..nw).map(|x| span(x, w, nw)).collect();
    let src = img.as_raw();
    let mut out = vec![0; nw * nh * 3];
    let band = nh.div_ceil(workers());
    let fill = |first: usize, rows: &mut [u8]| {
        for (i, row) in rows.chunks_exact_mut(nw * 3).enumerate() {
            let (y0, y1) = span(first + i, h, nh);
            if (nw, nh) == (w, h) {
                let line = &src[y0 * w * 4..(y0 + 1) * w * 4];
                for (d, s) in row
                    .as_chunks_mut::<3>()
                    .0
                    .iter_mut()
                    .zip(line.as_chunks::<4>().0)
                {
                    d.copy_from_slice(&s[..3]);
                }
                continue;
            }
            for (d, &(x0, x1)) in row.as_chunks_mut::<3>().0.iter_mut().zip(&cols) {
                let mut sum = [0u32; 3];
                for y in y0..y1 {
                    for p in src[(y * w + x0) * 4..(y * w + x1) * 4].as_chunks::<4>().0 {
                        sum[0] += u32::from(p[0]);
                        sum[1] += u32::from(p[1]);
                        sum[2] += u32::from(p[2]);
                    }
                }
                let n = ((x1 - x0) * (y1 - y0)) as u32;
                *d = sum.map(|c| ((c + n / 2) / n) as u8);
            }
        }
    };
    std::thread::scope(|s| {
        for (i, rows) in out.chunks_mut(band * nw * 3).enumerate() {
            let fill = &fill;
            s.spawn(move || fill(i * band, rows));
        }
    });
    RgbImage::from_raw(nw as u32, nh as u32, out).unwrap_or_default()
}

/// Holder rede på hvilke ruter seerne mangler.
struct Differ {
    /// Kvaliteten brukeren valgte.
    preset: u8,
    /// Kvaliteten akkurat nå: senkes når linjen ikke henger med.
    jpeg: u8,
    frame: RgbImage,
    cols: u32,
    rows: u32,
    dirty: Vec<bool>,
    /// Ruter seerne har i dårligere kvalitet enn [`STILL_JPEG`].
    soft: Vec<bool>,
    /// Sist noe på skjermen endret seg.
    changed: Instant,
    /// Skjerper et stillestående bilde.
    sharpening: bool,
    /// Hvor neste runde begynner, så hele skjermen får sin tur.
    cursor: usize,
    refresh: usize,
}

/// Noen ruter ved siden av hverandre som skal kodes i ett.
type Run = (u32, u32);

impl Differ {
    fn new(jpeg: u8) -> Self {
        Self {
            preset: jpeg,
            jpeg,
            frame: RgbImage::default(),
            cols: 0,
            rows: 0,
            dirty: Vec::new(),
            soft: Vec::new(),
            changed: Instant::now(),
            sharpening: false,
            cursor: 0,
            refresh: 0,
        }
    }

    fn resend_all(&mut self) {
        self.dirty.fill(true);
    }

    fn update(&mut self, new: RgbImage, refresh: usize) {
        let (w, h) = new.dimensions();
        let mut changed = false;
        if self.frame.dimensions() != (w, h) {
            self.cols = w.div_ceil(TILE);
            self.rows = h.div_ceil(TILE);
            self.dirty = vec![true; (self.cols * self.rows) as usize];
            self.soft = vec![false; self.dirty.len()];
            self.cursor = 0;
            changed = true;
        } else {
            let (stride, old, raw) = (w as usize * 3, self.frame.as_raw(), new.as_raw());
            for i in 0..self.dirty.len() {
                let (x, y, tw, th) = self.rect(i as u32, 1, w, h);
                let (a, n) = (x as usize * 3, tw as usize * 3);
                let differs = (y..y + th).any(|row| {
                    let at = row as usize * stride + a;
                    old[at..at + n] != raw[at..at + n]
                });
                changed |= differs;
                self.dirty[i] |= differs;
            }
            for _ in 0..refresh.min(self.dirty.len()) {
                self.refresh = (self.refresh + 1) % self.dirty.len();
                self.dirty[self.refresh] = true;
            }
        }
        self.frame = new;
        if changed {
            self.changed = Instant::now();
            self.sharpening = false;
        } else if !self.sharpening && self.changed.elapsed() >= STILL_AFTER {
            self.sharpening = true;
            for (dirty, soft) in self.dirty.iter_mut().zip(&self.soft) {
                *dirty |= *soft;
            }
        }
    }

    /// Kvaliteten til rutene som sendes nå.
    fn quality(&self) -> u8 {
        if self.sharpening {
            STILL_JPEG.max(self.preset)
        } else {
            self.jpeg
        }
    }

    /// Kalles etter hver runde: lå det mye igjen, komprimeres det hardere så
    /// bildefrekvensen holder seg; kom alt fram, går kvaliteten opp igjen.
    fn adapt(&mut self) {
        let left = self.dirty.iter().filter(|&&d| d).count();
        if self.sharpening {
            return;
        }
        if left > self.dirty.len() / 8 {
            self.jpeg = self.jpeg.saturating_sub(5).max(self.preset - MAX_DROP);
        } else if left == 0 {
            self.jpeg = (self.jpeg + 2).min(self.preset);
        }
    }

    /// `run` ruter bortover fra rute `i`, i piksler.
    fn rect(&self, i: u32, run: u32, w: u32, h: u32) -> (u32, u32, u32, u32) {
        let (x, y) = ((i % self.cols) * TILE, (i / self.cols) * TILE);
        (x, y, (run * TILE).min(w - x), TILE.min(h - y))
    }

    /// Velger neste bit og regner den som sendt.
    fn next_run(&mut self) -> Option<Run> {
        let n = self.dirty.len();
        let i = (0..n)
            .map(|k| (self.cursor + k) % n)
            .find(|&i| self.dirty[i])?;
        let col = i as u32 % self.cols;
        let mut run = 1;
        while run < MAX_RUN && col + run < self.cols && self.dirty[i + run as usize] {
            run += 1;
        }
        let end = i + run as usize;
        self.dirty[i..end].fill(false);
        let soft = self.quality() < STILL_JPEG;
        self.soft[i..end].fill(soft);
        self.cursor = end % n;
        Some((i as u32, run))
    }

    /// Koder en bit til ferdige `/s`-linjer (flere hvis den ble for stor).
    fn encode(&self, (i, run): Run) -> Vec<String> {
        let (w, h) = self.frame.dimensions();
        let (x, y, tw, th) = self.rect(i, run, w, h);
        let crop = image::imageops::crop_imm(&self.frame, x, y, tw, th).to_image();
        let mut jpeg = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, self.quality());
        if let Err(e) = { encoder }.encode_image(&crop) {
            eprintln!("skjermdeling: kunne ikke kode en rute: {e}");
            return Vec::new();
        }
        let data = to_b64(&jpeg);
        if data.len() > MAX_DATA && run > 1 {
            return (i..i + run).flat_map(|i| self.encode((i, 1))).collect();
        }
        vec![format!("/s {w} {h} {x} {y} {data}")]
    }

    /// De neste bitene, høyst `max`, kodet samtidig. Tom når alt er sendt.
    fn next_tiles(&mut self, max: usize) -> Vec<String> {
        let runs: Vec<Run> = std::iter::from_fn(|| self.next_run()).take(max).collect();
        let this = &*self;
        std::thread::scope(|s| {
            let jobs: Vec<_> = runs
                .into_iter()
                .map(|r| s.spawn(move || this.encode(r)))
                .collect();
            jobs.into_iter()
                .flat_map(|j| j.join().unwrap_or_default())
                .collect()
        })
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
    /// Rutene som er tegnet i bildet som bygges nå.
    seen: HashSet<(u16, u16)>,
    /// Når de siste bildene begynte.
    frames: VecDeque<Instant>,
}

/// Bildefrekvensen regnes over så lang tid.
const RATE_WINDOW: Duration = Duration::from_secs(3);

impl Canvas {
    /// Protokollen har ingen bilder, bare ruter: kommer samme rute igjen, har
    /// et nytt bilde begynt.
    fn count(&mut self, at: (u16, u16), now: Instant) {
        if !self.seen.insert(at) {
            self.seen.clear();
            self.seen.insert(at);
            self.frames.push_back(now);
        }
        while self.frames.front().is_some_and(|&t| now - t > RATE_WINDOW) {
            self.frames.pop_front();
        }
    }

    /// Bilder i sekundet den siste stunden.
    pub fn rate(&self, now: Instant) -> f32 {
        let recent = self.frames.iter().filter(|&&t| now - t <= RATE_WINDOW);
        recent.count() as f32 / RATE_WINDOW.as_secs_f32()
    }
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
        let now = Instant::now();
        c.count(at, now);
        c.last = Some(now);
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
mod bench;

#[cfg(test)]
mod tests {
    use super::*;

    /// Sender alle ventende biter til en seer, og gir antall biter.
    fn pump(d: &mut Differ, v: &Viewer) -> usize {
        let mut n = 0;
        loop {
            let lines = d.next_tiles(3);
            if lines.is_empty() {
                return n;
            }
            for line in lines {
                let t =
                    rust_chat::screen::parse(line.strip_prefix("/s ").unwrap()).expect("gyldig");
                v.receive("Kari", (t.w, t.h), (t.x, t.y), t.data);
                n += 1;
            }
        }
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
        d.update(first.clone(), 0);
        let all = pump(&mut d, &v);
        assert!(error(&v, &first) < 6.0, "{}", error(&v, &first));

        // Uendret: bare rutene som friskes opp.
        // På en travel maskin kan bildet ellers ha stått stille lenge nok til å skjerpes.
        d.changed = Instant::now();
        d.update(first.clone(), 2);
        assert!(pump(&mut d, &v) <= 2);

        // En liten endring sender lite, og seeren får riktig bilde.
        let second = scale(&test_image(0.4), (1920, 1200));
        d.update(second.clone(), 0);
        let some = pump(&mut d, &v);
        assert!(some > 0 && some < all / 2, "{some} av {all}");
        assert!(error(&v, &second) < 6.0);

        // Ny størrelse (annen skjerm) starter på nytt.
        let small = RgbImage::from_pixel(130, 70, image::Rgb([200, 10, 10]));
        d.update(small.clone(), 0);
        assert!(pump(&mut d, &v) > 0);
        assert!(error(&v, &small) < 6.0);
    }

    #[test]
    fn slow_links_lower_quality_and_still_screens_are_sharpened() {
        let (mut d, v) = (Differ::new(62), Viewer::default());
        v.open("Kari");
        let img = scale(&test_image(0.0), (1280, 800));
        d.update(img.clone(), 0);
        // Ingenting sendt ennå: neste runde komprimerer hardere, men aldri for hardt.
        for _ in 0..20 {
            d.adapt();
        }
        assert_eq!(d.quality(), 62 - MAX_DROP);
        let all = pump(&mut d, &v);
        d.adapt();
        assert!(d.quality() > 62 - MAX_DROP);
        // Når bildet har stått stille, sendes de uklare rutene skarpt, én gang.
        d.changed -= STILL_AFTER;
        d.update(img.clone(), 0);
        assert_eq!(d.quality(), STILL_JPEG);
        assert_eq!(pump(&mut d, &v), all);
        d.update(img.clone(), 0);
        assert_eq!(pump(&mut d, &v), 0);
    }

    #[test]
    fn counts_frames_and_names_windows() {
        let (mut c, start) = (Canvas::default(), Instant::now());
        // Tre bilder à to ruter.
        for i in 0..3 {
            let t = start + Duration::from_millis(100 * i);
            c.count((0, 0), t);
            c.count((64, 0), t);
        }
        assert_eq!(c.frames.len(), 2);
        assert!(c.rate(start + Duration::from_secs(1)) > 0.5);
        assert_eq!(c.rate(start + Duration::from_secs(9)), 0.0);

        assert_eq!(window_label("Kode", "main.rs").unwrap(), "Kode: main.rs");
        assert_eq!(window_label("Spill", "Spill").unwrap(), "Spill");
        assert!(window_label("Dock", "Dock").is_none());
        assert!(window_label("Kode", " ").is_none());
    }

    #[test]
    fn big_screens_are_scaled_down() {
        let flat = RgbaImage::from_pixel(300, 100, image::Rgba([10, 200, 30, 255]));
        let small = scale(&flat, (128, 128));
        assert_eq!(small.dimensions(), (128, 42));
        assert!(small.pixels().all(|p| p.0 == [10, 200, 30]));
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
        let first = targets().first().cloned().expect("en skjerm");
        let mut grab = source(first.target).unwrap();
        let (mut d, v) = (Differ::new(72), Viewer::default());
        v.open("Kari");
        for round in 0..5 {
            let t = Instant::now();
            let img = grab().unwrap().expect("et bilde");
            let grabbed = t.elapsed();
            let small = scale(&img, (1920, 1200));
            d.update(small.clone(), 0);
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
