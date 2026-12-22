//! Lydeffektene: varsler, talekanal, skjermdeling og knapper.
//!
//! Lydene lages i [`synth`] første gang de brukes. Høyttaleren åpnes bare når noe
//! skal spilles og lukkes etter noen sekunder, så appen bruker ingenting i ro.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use rust_chat::config;

mod synth;

macro_rules! sounds {
    ($($name:ident),* $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Sound { $($name),* }

        #[cfg(test)]
        impl Sound {
            const ALL: &[Sound] = &[$(Sound::$name),*];
        }
    };
}

sounds! {
    Message, Mention, Dm, Sent, Request, FriendOnline, Login, Offline, Online,
    VoiceJoin, VoiceLeave, Mute, Unmute, ScreenStart, ScreenStop, Error, Click,
    Move, Win,
}

impl Sound {
    /// Så lenge må det gå før samme lyd spilles igjen. Varsler kommer ofte i
    /// klynger, og da holder det med ett.
    fn gap(self) -> Duration {
        match self {
            Sound::Message | Sound::Mention | Sound::Dm => Duration::from_millis(1500),
            Sound::VoiceJoin | Sound::VoiceLeave | Sound::FriendOnline | Sound::Error => {
                Duration::from_millis(1000)
            }
            _ => MIN_GAP,
        }
    }
}

/// Så lenge holdes høyttaleren åpen etter siste lyd.
const IDLE: Duration = Duration::from_secs(4);
/// Samme lyd spilles ikke oftere enn dette, så en travel kanal ikke blir bråk.
const MIN_GAP: Duration = Duration::from_millis(250);
pub const DEFAULT_VOLUME: u8 = 70;

/// Spiller en lyd. Trygt å kalle hvor som helst; gjør ingenting når lyden er av.
pub fn play(sound: Sound) {
    all().play(sound);
}

/// Spiller en lydfil fra noen andre (lydtavla, lydvedlegg): mp3, ogg, wav, m4a, flac.
pub fn play_file(data: Vec<u8>) {
    all().send(Play::File(data));
}

/// Hvor langt avspillingen av en talemelding er kommet.
#[derive(Default)]
pub struct Progress {
    pos: AtomicUsize,
    len: AtomicUsize,
    done: AtomicBool,
}

impl Progress {
    /// Andelen som er spilt, 0–1.
    pub fn part(&self) -> f32 {
        let len = self.len.load(Ordering::Relaxed);
        self.pos.load(Ordering::Relaxed) as f32 / len.max(1) as f32
    }

    pub fn done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
}

/// Melder ferdig når lyden slippes, enten den er spilt ut, stoppet eller aldri kom i gang.
struct Tracker(Arc<Progress>);

impl Drop for Tracker {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::Relaxed);
    }
}

/// Spiller en lydfil og forteller hvor langt den er kommet. `None` når lyden er av.
pub fn play_tracked(data: Vec<u8>) -> Option<Arc<Progress>> {
    let sounds = all();
    if sounds.volume() == 0 || sounds.tx.is_none() {
        return None;
    }
    let progress = Arc::new(Progress::default());
    sounds.send(Play::Tracked(data, Tracker(progress.clone())));
    Some(progress)
}

/// Stopper lydfilene som spilles.
pub fn stop_files() {
    all().send(Play::Stop);
}

enum Play {
    Effect(Sound),
    File(Vec<u8>),
    Tracked(Vec<u8>, Tracker),
    Stop,
}

pub fn volume() -> u8 {
    all().volume()
}

pub fn set_volume(v: u8) {
    all().set_volume(v);
}

fn all() -> &'static Sounds {
    static SOUNDS: OnceLock<Sounds> = OnceLock::new();
    SOUNDS.get_or_init(Sounds::new)
}

struct Sounds {
    tx: Option<mpsc::Sender<Play>>,
    /// 0–100. 0 er av.
    volume: Arc<AtomicU8>,
}

impl Sounds {
    fn new() -> Self {
        let volume = config::setting("lyd")
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(DEFAULT_VOLUME)
            .min(100);
        let volume = Arc::new(AtomicU8::new(volume));
        // Skjermbilder og tester skal være stille.
        if std::env::var_os("RUST_CHAT_SHOT").is_some() {
            return Self { tx: None, volume };
        }
        let (tx, rx) = mpsc::channel();
        let vol = volume.clone();
        let spawned = std::thread::Builder::new()
            .name("lydeffekter".into())
            .spawn(move || player(rx, vol));
        Self {
            tx: spawned.ok().map(|_| tx),
            volume,
        }
    }

    fn play(&self, sound: Sound) {
        self.send(Play::Effect(sound));
    }

    fn send(&self, what: Play) {
        if self.volume() > 0
            && let Some(tx) = &self.tx
        {
            let _ = tx.send(what);
        }
    }

    fn volume(&self) -> u8 {
        self.volume.load(Ordering::Relaxed)
    }

    fn set_volume(&self, v: u8) {
        let v = v.min(100);
        self.volume.store(v, Ordering::Relaxed);
        config::set_setting("lyd", &v.to_string());
    }
}

/// En dekodet lyd: mono, med sin egen samplingsfrekvens.
struct Clip {
    rate: u32,
    samples: Vec<f32>,
}

/// Lengste lydfil vi spiller. Resten kuttes.
const MAX_FILE_SECS: usize = 10 * 60;
/// Tak på minnet (ca. 115 MB), også når filen har svært høy samplingsfrekvens.
const MAX_FILE_SAMPLES: usize = MAX_FILE_SECS * 48_000;

/// Dekoder en lydfil. Den kommer fra andre, så feil og krasj gir bare `None`.
fn decode_file(data: Vec<u8>) -> Option<Clip> {
    std::panic::catch_unwind(|| decode_any(data)).ok().flatten()
}

fn decode_any(data: Vec<u8>) -> Option<Clip> {
    use symphonia::core::{
        audio::SampleBuffer, codecs::DecoderOptions, formats::FormatOptions, io::MediaSourceStream,
        meta::MetadataOptions, probe::Hint,
    };
    let source = MediaSourceStream::new(Box::new(std::io::Cursor::new(data)), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?
        .format;
    let track = format.default_track()?.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .ok()?;
    let (mut rate, mut samples) = (0u32, Vec::new());
    while let Ok(packet) = format.next_packet() {
        if packet.track_id() != track.id {
            continue;
        }
        let Ok(frame) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *frame.spec();
        rate = spec.rate;
        let channels = spec.channels.count().max(1);
        let mut buf = SampleBuffer::<f32>::new(frame.capacity() as u64, spec);
        buf.copy_interleaved_ref(frame);
        samples.extend(
            buf.samples()
                .chunks(channels)
                .map(|f| f.iter().sum::<f32>() / channels as f32),
        );
        if samples.len() > MAX_FILE_SAMPLES.min(MAX_FILE_SECS * rate as usize) {
            break;
        }
    }
    (!samples.is_empty() && (4000..=384_000).contains(&rate)).then_some(Clip { rate, samples })
}

/// Lineær omregning til høyttalerens frekvens.
fn resample(clip: &Clip, rate: u32, gain: f32) -> Vec<f32> {
    let step = f64::from(clip.rate) / f64::from(rate);
    let n = (clip.samples.len() as f64 / step) as usize;
    (0..n)
        .map(|i| {
            let pos = i as f64 * step;
            let k = pos as usize;
            let a = clip.samples.get(k).copied().unwrap_or(0.0);
            let b = clip.samples.get(k + 1).copied().unwrap_or(0.0);
            (a + (b - a) * (pos - k as f64) as f32) * gain
        })
        .collect()
}

/// En lyd som spilles akkurat nå.
struct Voice {
    samples: Vec<f32>,
    pos: usize,
    tracker: Option<Tracker>,
}

impl Voice {
    fn new(samples: Vec<f32>, tracker: Option<Tracker>) -> Self {
        if let Some(t) = &tracker {
            t.0.len.store(samples.len(), Ordering::Relaxed);
        }
        Self {
            samples,
            pos: 0,
            tracker,
        }
    }
}

type Playing = Arc<Mutex<Vec<Voice>>>;

fn player(rx: mpsc::Receiver<Play>, volume: Arc<AtomicU8>) {
    let mut clips: HashMap<Sound, Clip> = HashMap::new();
    let mut last: HashMap<Sound, Instant> = HashMap::new();
    let playing: Playing = Playing::default();
    let mut out: Option<(cpal::Stream, u32)> = None;
    loop {
        let what = if out.is_some() {
            match rx.recv_timeout(IDLE) {
                Ok(s) => s,
                Err(mpsc::RecvTimeoutError::Timeout) if !playing.lock().unwrap().is_empty() => {
                    continue; // en lang lydfil spiller fortsatt
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    out = None; // lukk høyttaleren
                    playing.lock().unwrap().clear();
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match rx.recv() {
                Ok(s) => s,
                Err(_) => return,
            }
        };
        let gain = f32::from(volume.load(Ordering::Relaxed)) / 100.0;
        let sound = match what {
            Play::Effect(s) => s,
            Play::Stop => {
                playing.lock().unwrap().clear();
                continue;
            }
            Play::File(data) => {
                add_file(data, None, gain, &playing, &mut out);
                continue;
            }
            Play::Tracked(data, tracker) => {
                add_file(data, Some(tracker), gain, &playing, &mut out);
                continue;
            }
        };
        if last.get(&sound).is_some_and(|t| t.elapsed() < sound.gap()) {
            continue;
        }
        last.insert(sound, Instant::now());
        if out.is_none() {
            out = open(&playing);
        }
        let Some((_, rate)) = &out else { continue };
        let clip = clips.entry(sound).or_insert_with(|| synth::render(sound));
        let samples = resample(clip, *rate, gain);
        playing.lock().unwrap().push(Voice::new(samples, None));
    }
}

/// Høyeste styrke for lyder fra andre, litt over våre egne.
const MAX_LOUDNESS: f32 = 0.12;

/// Demper lydfiler som er for høye. Svake lyder skrus aldri opp.
fn tame(clip: &Clip) -> f32 {
    (MAX_LOUDNESS / synth::loudness(&clip.samples, clip.rate).max(1e-6)).min(1.0)
}

/// Runder av toppene når mange lyder spilles samtidig, i stedet for å kutte dem
/// så det skurrer. Under halv styrke er lyden urørt.
fn soften(x: f32) -> f32 {
    let over = x.abs() - 0.5;
    if over <= 0.0 {
        return x;
    }
    (0.5 + 0.4 * (over / 0.4).tanh()).copysign(x)
}

/// Legger en lydfil fra noen andre i miksen.
fn add_file(
    data: Vec<u8>,
    tracker: Option<Tracker>,
    gain: f32,
    playing: &Playing,
    out: &mut Option<(cpal::Stream, u32)>,
) {
    let Some(clip) = decode_file(data) else {
        return;
    };
    if out.is_none() {
        *out = open(playing);
    }
    if let Some((_, rate)) = out {
        let samples = resample(&clip, *rate, gain * tame(&clip));
        let mut list = playing.lock().unwrap();
        if list.len() < 12 {
            list.push(Voice::new(samples, tracker));
        }
    }
}

fn open(playing: &Playing) -> Option<(cpal::Stream, u32)> {
    let device = cpal::default_host().default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let rate = supported.sample_rate();
    let config = supported.config();
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(&device, config, playing),
        SampleFormat::I16 => build::<i16>(&device, config, playing),
        SampleFormat::U16 => build::<u16>(&device, config, playing),
        SampleFormat::I32 => build::<i32>(&device, config, playing),
        _ => None,
    }?;
    stream.play().ok()?;
    Some((stream, rate))
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    playing: &Playing,
) -> Option<cpal::Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels).max(1);
    let playing = playing.clone();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let mut list = playing.lock().unwrap();
                for frame in data.chunks_mut(channels) {
                    let mut sum = 0.0;
                    for v in list.iter_mut() {
                        if let Some(s) = v.samples.get(v.pos) {
                            sum += s;
                            v.pos += 1;
                        }
                    }
                    frame.fill(T::from_sample(soften(sum)));
                }
                for v in list.iter() {
                    if let Some(t) = &v.tracker {
                        t.0.pos.store(v.pos, Ordering::Relaxed);
                    }
                }
                list.retain(|v| v.pos < v.samples.len());
            },
            |e| eprintln!("lydeffekt: {e}"),
            None,
        )
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_audible() {
        for s in Sound::ALL {
            let clip = synth::render(*s);
            let secs = clip.samples.len() as f32 / clip.rate as f32;
            let peak = clip.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((0.005..1.5).contains(&secs), "{s:?} varer {secs} s");
            assert!(peak > 0.01, "{s:?} er nesten stille: {peak}");
            let out = resample(&clip, 48_000, 1.0);
            let want = secs * 48_000.0;
            assert!((out.len() as f32 - want).abs() < 4.0);
        }
    }

    #[test]
    fn decodes_files_from_others() {
        // En OGG og en liten WAV.
        let clip = decode_file(include_bytes!("../testdata/lyd.ogg").to_vec()).expect("ogg");
        assert!(clip.samples.len() > 1000 && clip.rate >= 8000);
        let mut wav = b"RIFF\x00\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00".to_vec();
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(1600u32.to_le_bytes());
        wav.extend((0..800i16).flat_map(|i| (i * 40).to_le_bytes()));
        let total = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&total.to_le_bytes());
        assert_eq!(decode_file(wav).expect("wav").samples.len(), 800);
        // Søppel skal ikke krasje.
        assert!(decode_file(vec![0; 5000]).is_none());
        assert!(decode_file(b"OggS garbage".to_vec()).is_none());
    }

    /// Åpner den ekte høyttaleren og spiller med volum 0, så den er lydløs.
    /// Kjør: `cargo test -p rust-chat-app -- --ignored speaker`
    #[test]
    #[ignore = "trenger et lydkort"]
    fn speaker_plays_to_the_end() {
        let playing: Playing = Playing::default();
        let (_stream, rate) = open(&playing).expect("høyttaler");
        for s in Sound::ALL {
            let clip = synth::render(*s);
            playing
                .lock()
                .unwrap()
                .push(Voice::new(resample(&clip, rate, 0.0), None));
        }
        let start = Instant::now();
        while !playing.lock().unwrap().is_empty() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "lydene ble aldri ferdige"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn loud_files_are_tamed_and_quiet_ones_left_alone() {
        let noise = |level: f32| Clip {
            rate: 48_000,
            samples: (0..48_000)
                .map(|i| if i % 7 < 3 { level } else { -level })
                .collect(),
        };
        let loud = noise(1.0);
        assert!((synth::loudness(&loud.samples, loud.rate) * tame(&loud) - 0.12).abs() < 0.001);
        assert_eq!(tame(&noise(0.05)), 1.0);
        // Miksen går aldri over taket, og vanlige lyder er urørt.
        assert_eq!(soften(0.3), 0.3);
        assert!(soften(12.0) <= 0.9 && soften(-12.0) >= -0.9);
    }
}
