//! Filer: henter bilder, emojier og lyder fra serveren, laster opp og lagrer ned.
//!
//! Hver overføring har sin egen tilkobling i en egen tråd, så chatten aldri venter.
//! Bilder kommer fra andre brukere: størrelsen sjekkes før noe pakkes ut, og
//! teksturene har et samlet minnetak der de som er lengst siden i bruk kastes først.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, mpsc};
use std::time::{Duration, Instant};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Vec2, vec2};
use image::{AnimationDecoder, ImageDecoder, RgbaImage};
use rust_chat::files;
use rust_chat::net::{Link, open_transfer};
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;

use crate::memo;

/// Største bilde eller lyd som hentes av seg selv.
pub const MAX_AUTO: u64 = 25 * 1024 * 1024;
/// Største fil som kan lagres ned.
const MAX_SAVE: u64 = 4 * 1024 * 1024 * 1024;
/// Samlet plass til teksturer.
const MAX_TEXTURES: usize = 256 * 1024 * 1024;
/// Utpakket størrelse for ett bilde, med alle rutene i en animasjon.
const MAX_DECODED: usize = 64 * 1024 * 1024;
const MAX_SIDE: u32 = 1600;
/// Flest ruter i en animasjon. Hver blir en egen tekstur, så bitte små ruter må
/// begrenses i antall, ikke bare i byte.
const MAX_FRAMES: usize = 600;
/// Største side i den store visningen, på utklippstavla og i innlimte bilder.
const MAX_FULL_SIDE: u32 = 4096;
/// Samlet plass til hentede talemeldinger.
const MAX_MEMOS: usize = 24 * 1024 * 1024;
const MAX_ANIMATED_SIDE: u32 = 480;

/// Bildet slik det ser ut nå.
pub struct Frame {
    pub id: egui::TextureId,
    pub size: Vec2,
}

struct Picture {
    /// Teksturer med hvor lenge hver vises (sekunder).
    frames: Vec<(TextureHandle, f64)>,
    length: f64,
    bytes: usize,
    used: Instant,
}

enum Slot {
    Loading,
    Ready(Picture),
    /// Antall forsøk, og når det siste feilet.
    Failed(u32, Instant),
}

/// Noe som er ferdig, til vinduet.
pub enum Done {
    /// Opplastingen `tag` er ferdig, med fil-id.
    Uploaded {
        tag: String,
        id: String,
    },
    UploadFailed {
        tag: String,
        error: String,
    },
    Saved {
        path: PathBuf,
    },
    SaveFailed {
        name: String,
        error: String,
    },
    /// Et innlimt bilde er pakket til PNG, med et lite bilde til forhåndsvisningen.
    Pasted {
        place: String,
        png: Vec<u8>,
        thumb: ColorImage,
    },
    /// Et bilde som skal på utklippstavla.
    Copy(ColorImage),
    CopyFailed,
}

#[derive(Default)]
struct State {
    /// Serveren filene hentes fra, slik den står i [`Link::label`].
    server: String,
    pictures: HashMap<String, Slot>,
    /// Pågående overføringer: navn, og hvor mye av totalen som er ferdig.
    progress: HashMap<String, (String, u64, u64)>,
    /// Opplastingene, så de kan avbrytes.
    tasks: HashMap<String, tokio::task::AbortHandle>,
    /// Det ene bildet som vises stort, i høyere oppløsning.
    full: Option<(String, Option<Picture>)>,
    memos: HashMap<String, Memo>,
}

enum Memo {
    Loading,
    Ready(Arc<memo::Clip>),
    Failed,
}

struct Media {
    state: Mutex<State>,
    rt: tokio::runtime::Runtime,
    /// Så mange hentes samtidig.
    slots: Arc<Semaphore>,
    decoding: Semaphore,
    done: mpsc::Sender<Done>,
    finished: Mutex<mpsc::Receiver<Done>>,
}

fn media() -> &'static Media {
    static MEDIA: OnceLock<Media> = OnceLock::new();
    MEDIA.get_or_init(|| {
        let (done, finished) = mpsc::channel();
        Media {
            state: Mutex::default(),
            rt: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .max_blocking_threads(4)
                .thread_name("filer")
                .enable_all()
                .build()
                .expect("tokio"),
            slots: Arc::new(Semaphore::new(4)),
            decoding: Semaphore::new(1),
            done,
            finished: Mutex::new(finished),
        }
    })
}

fn lock() -> MutexGuard<'static, State> {
    media().state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Serveren vi er koblet til. En ny server har andre filer.
pub fn set_server(label: &str) {
    let mut st = lock();
    if st.server != label {
        st.server = label.into();
        st.pictures.clear();
        st.full = None;
        st.memos.clear();
    }
    // Prøv på nytt det som feilet mens vi var frakoblet.
    st.pictures.retain(|_, s| !matches!(s, Slot::Failed(..)));
}

/// Det som er ferdig siden sist.
pub fn poll() -> Vec<Done> {
    let rx = media().finished.lock().unwrap_or_else(|e| e.into_inner());
    rx.try_iter().collect()
}

/// Nedlastinger som pågår: navn, ferdig og totalt.
pub fn downloading() -> Vec<(String, u64, u64)> {
    let mut list: Vec<_> = lock()
        .progress
        .iter()
        .filter(|(tag, _)| tag.starts_with("ned-"))
        .map(|(_, p)| p.clone())
        .collect();
    list.sort();
    list
}

/// Hvor mange byte av opplastingen `tag` som er sendt.
pub fn sent(tag: &str) -> u64 {
    lock().progress.get(tag).map_or(0, |p| p.1)
}

/// Avbryter en opplasting. Tilkoblingen slippes, og serveren frigjør plassen.
pub fn cancel(tag: &str) {
    let mut st = lock();
    if let Some(task) = st.tasks.remove(tag) {
        task.abort();
    }
    st.progress.remove(tag);
}

/// En billett vi ikke skal bruke likevel: ta den i bruk og legg på, så plassen
/// ikke står reservert til den utløper.
pub fn discard(ticket: String) {
    let server = lock().server.clone();
    media().rt.spawn(async move {
        let Ok(Link {
            mut writer, quic, ..
        }) = open_transfer(&server).await
        else {
            return;
        };
        let line = format!("/fil-opp {ticket}\n");
        let _ = writer.write_all(line.as_bytes()).await;
        let _ = writer.shutdown().await;
        Link::close_quic(quic).await;
    });
}

/// Pakker et bilde fra utklippstavla til PNG utenfor vinduets tråd.
pub fn paste(ctx: &egui::Context, place: String, img: Arc<ColorImage>) {
    let ctx = ctx.clone();
    media().rt.spawn_blocking(move || {
        if let Some((png, thumb)) = pack(&img) {
            let _ = media().done.send(Done::Pasted { place, png, thumb });
            ctx.request_repaint();
        }
    });
}

/// PNG-en som sendes (høyst [`MAX_FULL_SIDE`]) og et lite bilde til forhåndsvisningen.
fn pack(img: &ColorImage) -> Option<(Vec<u8>, ColorImage)> {
    let rgba: Vec<u8> = img
        .pixels()
        .iter()
        .flat_map(|p| p.to_srgba_unmultiplied())
        .collect();
    let [w, h] = img.resolution();
    let img = RgbaImage::from_raw(w.try_into().ok()?, h.try_into().ok()?, rgba)?;
    let img = shrink(img, MAX_FULL_SIDE);
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some((out.into_inner(), color_image(&shrink(img, 128))))
}

fn color_image(img: &RgbaImage) -> ColorImage {
    let size = [img.width() as usize, img.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, img.as_raw())
}

/// Bildet i høy oppløsning, til den store visningen. `None` mens det hentes,
/// eller for animasjoner (de vises med [`image`]). Bare ett holdes i minnet.
pub fn full(ctx: &egui::Context, file: &str) -> Option<Frame> {
    if !files::valid_id(file) {
        return None;
    }
    let side = ctx.input(|i| i.max_texture_side) as u32;
    let side = side.min(MAX_FULL_SIDE);
    let mut st = lock();
    if let Some((id, picture)) = &st.full
        && id == file
    {
        let (texture, _) = picture.as_ref()?.frames.first()?;
        let [w, h] = texture.resolution();
        return Some(Frame {
            id: texture.id(),
            size: vec2(w as f32, h as f32),
        });
    }
    if st.server.is_empty() {
        return None;
    }
    st.full = Some((file.into(), None));
    let server = st.server.clone();
    drop(st);
    let (ctx, file) = (ctx.clone(), file.to_string());
    media().rt.spawn(async move {
        let Some(mut frames) = fetch_decoded(&server, &file, side).await else {
            return;
        };
        if frames.len() != 1 {
            return;
        }
        frames.truncate(1);
        let picture = upload_textures(&ctx, &file, frames);
        // Er man gått videre til et annet bilde, kastes dette.
        if let Some((id, slot)) = &mut lock().full
            && *id == file
        {
            *slot = Some(picture);
        }
        ctx.request_repaint();
    });
    None
}

/// Den store visningen er lukket.
pub fn close_full() {
    lock().full = None;
}

/// Henter bildet og gjør det klart for utklippstavla.
pub fn copy(ctx: &egui::Context, file: &str) {
    if !files::valid_id(file) {
        return;
    }
    let (ctx, server, file) = (ctx.clone(), lock().server.clone(), file.to_string());
    media().rt.spawn(async move {
        let frames = fetch_decoded(&server, &file, MAX_FULL_SIDE).await;
        let msg = match frames.and_then(|f| f.into_iter().next()) {
            Some((img, _)) => Done::Copy(color_image(&img)),
            None => Done::CopyFailed,
        };
        let _ = media().done.send(msg);
        ctx.request_repaint();
    });
}

async fn fetch_decoded(server: &str, file: &str, side: u32) -> Option<Vec<(RgbaImage, f64)>> {
    let data = fetch(server, file, MAX_AUTO).await.ok()?;
    // Ett om gangen: store bilder tar mye minne mens de pakkes ut.
    let _one = media().decoding.acquire().await;
    tokio::task::spawn_blocking(move || decode(&data, side))
        .await
        .ok()
        .flatten()
}

/// En talemelding, hentet første gang den vises. `Err` hvis den ikke lar seg spille.
pub fn memo(ctx: &egui::Context, file: &str) -> Result<Option<Arc<memo::Clip>>, ()> {
    if !files::valid_id(file) {
        return Err(());
    }
    let mut st = lock();
    match st.memos.get(file) {
        Some(Memo::Ready(c)) => return Ok(Some(c.clone())),
        Some(Memo::Loading) => return Ok(None),
        Some(Memo::Failed) => return Err(()),
        None => {}
    }
    if st.server.is_empty() {
        return Ok(None);
    }
    let held: usize = st
        .memos
        .values()
        .map(|m| match m {
            Memo::Ready(c) => c.wav.len(),
            _ => 0,
        })
        .sum();
    if held > MAX_MEMOS {
        st.memos.retain(|_, m| !matches!(m, Memo::Ready(_)));
    }
    st.memos.insert(file.into(), Memo::Loading);
    let server = st.server.clone();
    drop(st);
    let (ctx, file) = (ctx.clone(), file.to_string());
    media().rt.spawn(async move {
        let clip = fetch(&server, &file, memo::MAX_BYTES)
            .await
            .ok()
            .and_then(memo::read);
        let slot = clip.map_or(Memo::Failed, |c| Memo::Ready(Arc::new(c)));
        let mut st = lock();
        if st.server == server {
            st.memos.insert(file, slot);
        }
        drop(st);
        ctx.request_repaint();
    });
    Ok(None)
}

/// Er bildet klart til å vises?
pub fn loaded(file: &str) -> bool {
    matches!(lock().pictures.get(file), Some(Slot::Ready(_)))
}

/// Feilet bildet for godt?
pub fn failed(file: &str) -> bool {
    matches!(lock().pictures.get(file), Some(Slot::Failed(n, _)) if *n >= 3)
}

/// Bildet i filen, eller `None` mens det hentes. Animerte bilder ber selv om neste rute.
pub fn image(ctx: &egui::Context, file: &str) -> Option<Frame> {
    if !files::valid_id(file) {
        return None;
    }
    let (now, focused) = ctx.input(|i| (i.time, i.focused));
    let mut st = lock();
    let tries = match st.pictures.get_mut(file) {
        Some(Slot::Ready(p)) => {
            p.used = Instant::now();
            let mut at = if p.length > 0.0 { now % p.length } else { 0.0 };
            let mut current = &p.frames[0];
            for f in &p.frames {
                current = f;
                if at < f.1 {
                    break;
                }
                at -= f.1;
            }
            // Står vinduet i bakgrunnen, hviler animasjonen, så appen ikke bruker strøm.
            if p.frames.len() > 1 && focused {
                let left = (current.1 - at).max(0.02);
                ctx.request_repaint_after(Duration::from_secs_f64(left));
            }
            let [w, h] = current.0.resolution();
            return Some(Frame {
                id: current.0.id(),
                size: vec2(w as f32, h as f32),
            });
        }
        Some(Slot::Loading) => return None,
        Some(Slot::Failed(n, t)) if *n >= 3 || t.elapsed() < Duration::from_secs(5) => return None,
        Some(Slot::Failed(n, _)) => *n,
        None => 0,
    };
    if st.server.is_empty() {
        return None;
    }
    let server = st.server.clone();
    st.pictures.insert(file.into(), Slot::Loading);
    drop(st);
    let (ctx, file) = (ctx.clone(), file.to_string());
    media().rt.spawn(async move {
        let decoded = match fetch(&server, &file, MAX_AUTO).await {
            Ok(data) => {
                // Ett om gangen: store bilder tar mye minne mens de pakkes ut.
                let _one = media().decoding.acquire().await;
                tokio::task::spawn_blocking(move || decode(&data, MAX_SIDE))
                    .await
                    .ok()
                    .flatten()
            }
            Err(_) => None,
        };
        let slot = match decoded {
            Some(frames) => Slot::Ready(upload_textures(&ctx, &file, frames)),
            None => Slot::Failed(tries + 1, Instant::now()),
        };
        let mut st = lock();
        if st.server == server {
            st.pictures.insert(file, slot);
            make_room(&mut st);
        }
        drop(st);
        ctx.request_repaint();
    });
    None
}

fn upload_textures(ctx: &egui::Context, file: &str, frames: Vec<(RgbaImage, f64)>) -> Picture {
    let bytes = frames.iter().map(|(f, _)| f.as_raw().len()).sum();
    let length = frames.iter().map(|f| f.1).sum();
    let frames = frames
        .into_iter()
        .map(|(f, secs)| {
            let size = [f.width() as usize, f.height() as usize];
            let img = ColorImage::from_rgba_unmultiplied(size, f.as_raw());
            let name = format!("fil-{file}");
            (ctx.load_texture(name, img, TextureOptions::LINEAR), secs)
        })
        .collect();
    Picture {
        frames,
        length,
        bytes,
        used: Instant::now(),
    }
}

fn make_room(st: &mut State) {
    loop {
        let ready = || {
            st.pictures.iter().filter_map(|(k, s)| match s {
                Slot::Ready(p) => Some((k, p)),
                _ => None,
            })
        };
        if ready().map(|(_, p)| p.bytes).sum::<usize>() <= MAX_TEXTURES {
            return;
        }
        // Det som ble vist nå nettopp må få stå, ellers hentes det på nytt med en gang.
        let Some(oldest) = ready()
            .filter(|(_, p)| p.used.elapsed() > Duration::from_secs(2))
            .min_by_key(|(_, p)| p.used)
            .map(|(k, _)| k.clone())
        else {
            return;
        };
        st.pictures.remove(&oldest);
    }
}

/// Pakker ut et bilde fra en fremmed: PNG, JPEG, GIF eller WebP.
fn decode(data: &[u8], side: u32) -> Option<Vec<(RgbaImage, f64)>> {
    std::panic::catch_unwind(|| decode_inner(data, side))
        .ok()
        .flatten()
}

fn decode_inner(data: &[u8], side: u32) -> Option<Vec<(RgbaImage, f64)>> {
    use image::ImageFormat;
    let format = image::guess_format(data).ok()?;
    let reader = || {
        let mut r = image::ImageReader::with_format(Cursor::new(data), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(12_000);
        limits.max_image_height = Some(12_000);
        limits.max_alloc = Some(256 * 1024 * 1024);
        r.limits(limits);
        r
    };
    let (w, h) = reader().into_dimensions().ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 30_000_000 {
        return None;
    }
    let frames = match format {
        ImageFormat::Gif => Some(
            image::codecs::gif::GifDecoder::new(Cursor::new(data))
                .ok()?
                .into_frames(),
        ),
        ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(Cursor::new(data)).ok()?;
            d.has_animation().then(|| d.into_frames())
        }
        _ => None,
    };
    if let Some(frames) = frames {
        let (mut out, mut bytes) = (Vec::new(), 0);
        for f in frames {
            let Ok(f) = f else { break };
            let (n, d) = f.delay().numer_denom_ms();
            let ms = f64::from(n) / f64::from(d.max(1));
            // Som nettlesere: svært korte ruter vises i 100 ms.
            let secs = if ms < 20.0 { 0.1 } else { ms / 1000.0 };
            let img = shrink(f.into_buffer(), MAX_ANIMATED_SIDE);
            bytes += img.as_raw().len();
            if bytes > MAX_DECODED || out.len() == MAX_FRAMES {
                break;
            }
            out.push((img, secs));
        }
        return (!out.is_empty()).then_some(out);
    }
    let mut decoder = reader().into_decoder().ok()?;
    let turn = decoder.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turn) = turn {
        img.apply_orientation(turn); // bilder fra telefoner ligger ofte på siden
    }
    Some(vec![(shrink(img.to_rgba8(), side), 0.0)])
}

fn shrink(img: RgbaImage, side: u32) -> RgbaImage {
    if img.width() <= side && img.height() <= side {
        return img;
    }
    image::DynamicImage::ImageRgba8(img)
        .resize(side, side, image::imageops::FilterType::Triangle)
        .to_rgba8()
}

/// Henter en liten fil til minnet. Prøver igjen hvis serveren er opptatt.
async fn fetch(server: &str, file: &str, max: u64) -> anyhow::Result<Vec<u8>> {
    let _slot = media().slots.clone().acquire_owned().await?;
    let mut last = anyhow::anyhow!("opptatt");
    for wait in [0, 1, 3] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        let Link {
            reader,
            writer,
            quic,
            ..
        } = match open_transfer(server).await {
            Ok(l) => l,
            Err(e) => {
                last = e;
                continue;
            }
        };
        let mut out = Vec::new();
        let r = files::fetch_file(reader, writer, file, &mut out, max, |_| {}).await;
        Link::close_quic(quic).await;
        match r {
            Ok(_) => return Ok(out),
            Err(e) if e.to_string().contains("opptatt") => last = e,
            Err(e) => return Err(e),
        }
    }
    Err(last)
}

/// Henter en lyd og spiller den.
pub fn play(file: &str) {
    if !files::valid_id(file) {
        return;
    }
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(data) = cache.lock().ok().and_then(|c| c.get(file).cloned()) {
        crate::sound::play_file(data);
        return;
    }
    let (server, file) = (lock().server.clone(), file.to_string());
    media().rt.spawn(async move {
        if let Ok(data) = fetch(&server, &file, MAX_AUTO).await {
            if data.len() < 2 * 1024 * 1024
                && let Ok(mut c) = cache.lock()
            {
                if c.len() > 30 {
                    c.clear();
                }
                c.insert(file, data.clone());
            }
            crate::sound::play_file(data);
        }
    });
}

/// Det som skal lastes opp.
pub enum Source {
    Path(PathBuf),
    Bytes(Vec<u8>),
}

/// Sender filen med billetten serveren ga. Svaret kommer i [`poll`].
pub fn upload(ctx: &egui::Context, tag: &str, name: &str, ticket: String, size: u64, from: Source) {
    let (ctx, tag, server) = (ctx.clone(), tag.to_string(), lock().server.clone());
    lock()
        .progress
        .insert(tag.clone(), (format!("↑ {name}"), 0, size));
    let key = tag.clone();
    // Låsen holdes til håndtaket er lagret, så oppgaven ikke rekker å bli ferdig før.
    let mut st = lock();
    let task = media().rt.spawn(async move {
        let report = watcher(&ctx, &tag);
        let send = async {
            let Link {
                reader,
                writer,
                quic,
                ..
            } = open_transfer(&server).await?;
            let id = match from {
                Source::Path(p) => {
                    let f = tokio::fs::File::open(p).await?;
                    files::send_file(reader, writer, &ticket, f, size, report).await
                }
                Source::Bytes(b) => {
                    files::send_file(reader, writer, &ticket, Cursor::new(b), size, report).await
                }
            };
            Link::close_quic(quic).await;
            id
        };
        let msg = match send.await {
            Ok(id) => Done::Uploaded {
                tag: tag.clone(),
                id,
            },
            Err(e) => Done::UploadFailed {
                tag: tag.clone(),
                error: e.to_string(),
            },
        };
        finish(&ctx, &tag, msg);
    });
    st.tasks.insert(key, task.abort_handle());
}

/// Lagrer en fil i nedlastingsmappa.
pub fn save(ctx: &egui::Context, file: &str, name: &str, size: u64) {
    // Id-en blir en del av et filnavn, og den kommer fra serveren.
    if !files::valid_id(file) {
        return;
    }
    let (ctx, server, tag) = (ctx.clone(), lock().server.clone(), format!("ned-{file}"));
    if lock().progress.contains_key(&tag) {
        return;
    }
    let (file, name) = (file.to_string(), files::saved_name(name));
    lock()
        .progress
        .insert(tag.clone(), (format!("↓ {name}"), 0, size));
    media().rt.spawn(async move {
        let report = watcher(&ctx, &tag);
        let get = async {
            let dir = downloads().ok_or_else(|| anyhow::anyhow!("fant ikke nedlastingsmappa"))?;
            let part = dir.join(format!(".{file}.del"));
            let result = async {
                let mut out = tokio::fs::File::create(&part).await?;
                let Link {
                    reader,
                    writer,
                    quic,
                    ..
                } = open_transfer(&server).await?;
                let r = files::fetch_file(reader, writer, &file, &mut out, MAX_SAVE, report).await;
                Link::close_quic(quic).await;
                r?;
                out.flush().await?;
                let path = free_name(&dir, &name);
                tokio::fs::rename(&part, &path).await?;
                anyhow::Ok(path)
            }
            .await;
            if result.is_err() {
                let _ = tokio::fs::remove_file(&part).await;
            }
            result
        };
        let msg = match get.await {
            Ok(path) => Done::Saved { path },
            Err(e) => Done::SaveFailed {
                name: name.clone(),
                error: e.to_string(),
            },
        };
        finish(&ctx, &tag, msg);
    });
}

/// Melder fremdriften til vinduet, men ikke for ofte.
fn watcher(ctx: &egui::Context, tag: &str) -> impl FnMut(u64) + use<> {
    let (ctx, tag) = (ctx.clone(), tag.to_string());
    let mut last = Instant::now();
    move |n| {
        if let Some(p) = lock().progress.get_mut(&tag) {
            p.1 = n;
        }
        if last.elapsed() > Duration::from_millis(100) {
            last = Instant::now();
            ctx.request_repaint();
        }
    }
}

fn finish(ctx: &egui::Context, tag: &str, msg: Done) {
    {
        let mut st = lock();
        st.progress.remove(tag);
        st.tasks.remove(tag);
    }
    let _ = media().done.send(msg);
    ctx.request_repaint();
}

fn downloads() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let home = PathBuf::from(home);
    let dir = home.join("Downloads");
    Some(if dir.is_dir() { dir } else { home })
}

/// `navn.png`, eller `navn (2).png` hvis det er tatt.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

fn has_ext(name: &str, list: &[&str]) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| list.contains(&e.to_lowercase().as_str()))
}

pub fn is_image(name: &str) -> bool {
    has_ext(name, &["png", "jpg", "jpeg", "gif", "webp"])
}

pub fn is_audio(name: &str) -> bool {
    has_ext(name, &["mp3", "ogg", "wav", "m4a", "aac", "flac"])
}

/// `1,4 MB`
pub fn human(size: u64) -> String {
    match size {
        0..1024 => format!("{size} B"),
        1024..1_048_576 => format!("{} kB", size / 1024),
        _ => format!("{:.1} MB", size as f64 / 1_048_576.0).replace('.', ","),
    }
}

/// Gjør et bilde klart som emoji, klistremerke eller avatar: høyst `side` piksler.
/// GIF og WebP beholdes som de er, så animasjonen blir med.
pub fn prepare(data: Vec<u8>, side: u32) -> Option<(Vec<u8>, &'static str)> {
    match image::guess_format(&data).ok()? {
        image::ImageFormat::Gif => return decode(&data, MAX_SIDE).map(|_| (data, "gif")),
        image::ImageFormat::WebP => return decode(&data, MAX_SIDE).map(|_| (data, "webp")),
        _ => {}
    }
    let (img, _) = decode(&data, MAX_SIDE)?.into_iter().next()?;
    let mut out = Cursor::new(Vec::new());
    shrink(img, side)
        .write_to(&mut out, image::ImageFormat::Png)
        .ok()?;
    Some((out.into_inner(), "png"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        RgbaImage::new(w, h)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn decodes_and_shrinks_images() {
        let big = decode(&png(4000, 1000), MAX_SIDE).unwrap();
        assert_eq!(big[0].0.dimensions(), (1600, 400));
        let mut gif = Vec::new();
        {
            let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
            for _ in 0..3 {
                let f = image::Frame::from_parts(
                    RgbaImage::new(900, 900),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(50, 1),
                );
                e.encode_frame(f).unwrap();
            }
        }
        let frames = decode(&gif, MAX_SIDE).unwrap();
        assert_eq!((frames.len(), frames[0].0.width()), (3, 480));
        assert!((frames[0].1 - 0.05).abs() < 0.001);
        assert!(decode(b"ikke et bilde", MAX_SIDE).is_none());
        assert!(decode(&png(10, 10)[..30], MAX_SIDE).is_none());
        let (small, ext) = prepare(png(800, 400), 128).unwrap();
        assert_eq!(
            (decode(&small, MAX_SIDE).unwrap()[0].0.dimensions(), ext),
            ((128, 64), "png")
        );
    }

    #[test]
    fn an_animation_with_endless_tiny_frames_is_cut() {
        let mut gif = Vec::new();
        {
            let mut e = image::codecs::gif::GifEncoder::new(&mut gif);
            for _ in 0..3000 {
                e.encode_frame(image::Frame::new(RgbaImage::new(1, 1)))
                    .unwrap();
            }
        }
        assert_eq!(decode(&gif, MAX_SIDE).unwrap().len(), MAX_FRAMES);
    }

    #[test]
    fn packs_pasted_images() {
        let img = ColorImage::filled([6000, 100], egui::Color32::RED);
        let (data, thumb) = pack(&img).unwrap();
        let back = decode(&data, MAX_FULL_SIDE).unwrap();
        assert_eq!(back[0].0.width(), MAX_FULL_SIDE);
        assert_eq!(back[0].0.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(thumb.resolution()[0], 128);
    }

    #[test]
    fn never_overwrites_downloads() {
        let dir = std::env::temp_dir().join(format!("rust-chat-ned-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "a.png"), dir.join("a.png"));
        std::fs::write(dir.join("a.png"), "x").unwrap();
        assert_eq!(free_name(&dir, "a.png"), dir.join("a (2).png"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(human(1_468_006), "1,4 MB");
        assert!(is_image("Ferie.JPG") && !is_image("jpg"));
    }
}
