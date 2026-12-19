//! Lydeffektene: varsler, talekanal, skjermdeling og knapper.
//!
//! Filene ligger i `app/lyder/` (Kenney «Interface Sounds», CC0) og bygges inn i
//! programmet. De dekodes første gang de brukes. Høyttaleren åpnes bare når noe
//! skal spilles og lukkes etter noen sekunder, så appen bruker ingenting i ro.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use rust_chat::config;

macro_rules! sounds {
    ($($name:ident => $file:literal, $gain:literal;)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Sound { $($name),* }

        impl Sound {
            #[cfg(test)]
            const ALL: &[Sound] = &[$(Sound::$name),*];

            /// Lydfilen og hvor høyt den skal spilles i forhold til de andre.
            fn data(self) -> (&'static [u8], f32) {
                match self {
                    $(Sound::$name => (include_bytes!(concat!("../lyder/", $file, ".ogg")), $gain)),*
                }
            }
        }
    };
}

sounds! {
    Message => "melding", 0.5;
    Mention => "nevning", 1.0;
    Dm => "dm", 0.9;
    Sent => "sendt", 0.35;
    Request => "foresporsel", 0.9;
    FriendOnline => "venn-paa", 0.6;
    Login => "inn", 0.7;
    Offline => "frakoblet", 0.7;
    Online => "tilkoblet", 0.7;
    VoiceJoin => "tale-inn", 0.8;
    VoiceLeave => "tale-ut", 0.8;
    Mute => "demp", 0.7;
    Unmute => "demp-av", 0.7;
    ScreenStart => "skjerm-start", 0.8;
    ScreenStop => "skjerm-slutt", 0.8;
    Error => "feil", 0.7;
    Click => "klikk", 0.35;
    Move => "trekk", 0.7;
    Win => "seier", 0.9;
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

/// Stopper lydfilene som spilles.
pub fn stop_files() {
    all().send(Play::Stop);
}

enum Play {
    Effect(Sound),
    File(Vec<u8>),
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

fn decode(data: &[u8]) -> Option<Clip> {
    let mut r = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(data)).ok()?;
    let rate = r.ident_hdr.audio_sample_rate;
    let channels = usize::from(r.ident_hdr.audio_channels).max(1);
    let mut samples = Vec::new();
    while let Ok(Some(packet)) = r.read_dec_packet_itl() {
        samples.extend(
            packet
                .chunks(channels)
                .map(|f| f.iter().map(|&s| f32::from(s) / 32768.0).sum::<f32>() / channels as f32),
        );
    }
    Some(Clip { rate, samples })
}

/// Lengste lydfil vi spiller. Resten kuttes.
const MAX_FILE_SECS: usize = 10 * 60;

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
        if samples.len() > MAX_FILE_SECS * rate as usize {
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

/// Lydene som spilles akkurat nå, med posisjon.
type Playing = Arc<Mutex<Vec<(Vec<f32>, usize)>>>;

fn player(rx: mpsc::Receiver<Play>, volume: Arc<AtomicU8>) {
    let mut clips: HashMap<Sound, Option<Clip>> = HashMap::new();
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
                let Some(clip) = decode_file(data) else {
                    continue;
                };
                if out.is_none() {
                    out = open(&playing);
                }
                if let Some((_, rate)) = &out {
                    let samples = resample(&clip, *rate, gain);
                    let mut list = playing.lock().unwrap();
                    if list.len() < 12 {
                        list.push((samples, 0));
                    }
                }
                continue;
            }
        };
        if last.get(&sound).is_some_and(|t| t.elapsed() < MIN_GAP) {
            continue;
        }
        last.insert(sound, Instant::now());
        if out.is_none() {
            out = open(&playing);
        }
        let Some((_, rate)) = &out else { continue };
        let (data, own) = sound.data();
        if let Some(clip) = clips.entry(sound).or_insert_with(|| decode(data)) {
            let samples = resample(clip, *rate, gain * own);
            playing.lock().unwrap().push((samples, 0));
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
                    for (samples, pos) in list.iter_mut() {
                        if let Some(s) = samples.get(*pos) {
                            sum += s;
                            *pos += 1;
                        }
                    }
                    frame.fill(T::from_sample(sum.clamp(-1.0, 1.0)));
                }
                list.retain(|(s, pos)| *pos < s.len());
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
    fn every_sound_decodes_and_is_audible() {
        for s in Sound::ALL {
            let clip = decode(s.data().0).unwrap_or_else(|| panic!("{s:?} kan ikke dekodes"));
            let secs = clip.samples.len() as f32 / clip.rate as f32;
            let peak = clip.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((0.005..1.5).contains(&secs), "{s:?} varer {secs} s");
            assert!(peak > 0.02, "{s:?} er nesten stille: {peak}");
            let out = resample(&clip, 48_000, 1.0);
            let want = secs * 48_000.0;
            assert!((out.len() as f32 - want).abs() < 4.0);
        }
    }

    #[test]
    fn decodes_files_from_others() {
        // Samme lyd gjennom begge dekoderne, og en liten WAV.
        let clip = decode_file(Sound::Login.data().0.to_vec()).expect("ogg");
        let same = decode(Sound::Login.data().0).unwrap();
        assert_eq!(clip.rate, same.rate);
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
            let clip = decode(s.data().0).unwrap();
            playing
                .lock()
                .unwrap()
                .push((resample(&clip, rate, 0.0), 0));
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
}
