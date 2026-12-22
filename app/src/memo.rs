//! Talemeldinger: opptak fra mikrofonen, og lydfilen det blir til.
//!
//! En talemelding er en vanlig WAV (16 kHz mono, 16 bit) som sendes som et
//! vedlegg, så eldre apper får den som en lydfil. Opptaket har sin egen
//! mikrofonstrøm i sin egen tråd, og rører ikke talechatten.

use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};

/// Lengste talemelding, i sekunder.
pub const MAX_SECS: u32 = 120;
/// Samplingsfrekvensen i filen. Nok til tale, og to minutter blir under 4 MB.
const RATE: u32 = 16_000;
/// Største fil som vises som talemelding, og hentes av seg selv.
pub const MAX_BYTES: u64 = 44 + (MAX_SECS * RATE * 2) as u64 + 4096;
/// Antall søyler i bølgeformen.
pub const BARS: usize = 40;
const PREFIX: &str = "talemelding-";

/// Filnavnet til en ny talemelding.
pub fn file_name() -> String {
    format!("{PREFIX}{}.wav", chrono::Local::now().format("%H%M%S"))
}

/// Skal vedlegget vises som en talemelding?
pub fn is_memo(name: &str, size: u64) -> bool {
    name.starts_with(PREFIX) && name.ends_with(".wav") && size <= MAX_BYTES
}

/// En talemelding klar til å spilles.
pub struct Clip {
    pub wav: Vec<u8>,
    pub secs: f32,
    /// Toppnivået i hver del, 0–1 etter høyeste topp.
    pub bars: [f32; BARS],
}

/// `0:07`
pub fn time(secs: f32) -> String {
    let s = secs.max(0.0).round() as u32;
    format!("{}:{:02}", s / 60, s % 60)
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend(b"RIFF");
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    out
}

/// Leser en WAV fra noen andre: bare 16 bit PCM. Alt annet vises som en vanlig fil.
pub fn read(data: Vec<u8>) -> Option<Clip> {
    if data.len() as u64 > MAX_BYTES || data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WAVE" {
        return None;
    }
    let u16_at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(data.get(i..i + 4)?.try_into().ok()?));
    let (mut at, mut format) = (12, None);
    let samples = loop {
        let id = data.get(at..at + 4)?;
        let len = u32_at(at + 4)? as usize;
        let body = at + 8;
        if id == b"fmt " {
            format = Some((
                u16_at(body)?,
                u16_at(body + 2)?,
                u32_at(body + 4)?,
                u16_at(body + 14)?,
            ));
        } else if id == b"data" {
            break &data[body..data.len().min(body.saturating_add(len))];
        }
        // Delene ligger på partallsadresser.
        at = body.checked_add(len)?.checked_add(len & 1)?;
    };
    let (1, channels @ (1 | 2), rate @ 4000..=192_000, 16) = format? else {
        return None;
    };
    let values: Vec<f32> = samples
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b).unsigned_abs()) / 32768.0)
        .collect();
    if values.is_empty() {
        return None;
    }
    let secs = values.len() as f32 / (rate * u32::from(channels)) as f32;
    let bars = bars(&values);
    Some(Clip {
        wav: data,
        secs,
        bars,
    })
}

fn bars(values: &[f32]) -> [f32; BARS] {
    let mut bars = [0.0f32; BARS];
    for (i, bar) in bars.iter_mut().enumerate() {
        let from = i * values.len() / BARS;
        let to = ((i + 1) * values.len() / BARS)
            .max(from + 1)
            .min(values.len());
        *bar = values[from.min(to)..to].iter().fold(0.0, |m, v| m.max(*v));
    }
    let top = bars.iter().fold(0.01f32, |m, v| m.max(*v));
    bars.map(|v| v / top)
}

/// Regner om til 16 kHz. Hvert punkt er snittet av det det dekker, så høye
/// toner ikke folder seg ned når frekvensen senkes.
fn to_16k(input: &[f32], rate: u32) -> Vec<i16> {
    let step = f64::from(rate.max(1)) / f64::from(RATE);
    let n = ((input.len() as f64 / step) as usize).min((MAX_SECS * RATE) as usize);
    (0..n)
        .map(|i| {
            let from = ((i as f64 * step) as usize).min(input.len() - 1);
            let to = (((i + 1) as f64 * step) as usize).clamp(from + 1, input.len());
            let part = &input[from..to];
            let mean = part.iter().sum::<f32>() / part.len() as f32;
            (mean.clamp(-1.0, 1.0) * 32767.0) as i16
        })
        .collect()
}

/// Hva mikrofontråden har samlet.
#[derive(Default)]
struct Tape {
    samples: Mutex<Vec<f32>>,
    rate: AtomicU32,
    /// Siste nivå, som `f32`-biter.
    level: AtomicU32,
    stop: AtomicBool,
}

impl Tape {
    fn push(&self, mono: &[f32]) {
        let top = mono.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        self.level.store(top.to_bits(), Ordering::Relaxed);
        let max = self.rate.load(Ordering::Relaxed) as usize * MAX_SECS as usize;
        let mut samples = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        let room = max.saturating_sub(samples.len());
        samples.extend_from_slice(&mono[..mono.len().min(room)]);
    }
}

/// Et opptak som pågår. Slippes det, stoppes mikrofonen og lyden kastes.
pub struct Recorder {
    tape: Arc<Tape>,
    started: Instant,
    failed: mpsc::Receiver<String>,
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.tape.stop.store(true, Ordering::Relaxed);
    }
}

impl Recorder {
    /// Starter opptak fra mikrofonen med denne id-en, eller standardmikrofonen.
    pub fn start(device: Option<String>) -> Self {
        let tape = Arc::new(Tape::default());
        let (tx, failed) = mpsc::channel();
        let own = tape.clone();
        // Testkjøringer skal aldri ta opp fra en ekte mikrofon.
        let synthetic = cfg!(test)
            || std::env::var_os("RUST_CHAT_VOICE_TEST").is_some()
            || std::env::var_os("RUST_CHAT_SHOT").is_some();
        let spawned = std::thread::Builder::new()
            .name("talemelding".into())
            .spawn(move || {
                if synthetic {
                    test_signal(&own);
                } else if let Err(e) = record(&own, device) {
                    let _ = tx.send(e);
                }
            });
        if spawned.is_err() {
            tape.stop.store(true, Ordering::Relaxed);
        }
        Self {
            tape,
            started: Instant::now(),
            failed,
        }
    }

    pub fn secs(&self) -> f32 {
        self.started.elapsed().as_secs_f32().min(MAX_SECS as f32)
    }

    /// Så mange sekunder lyd som faktisk er tatt opp.
    #[cfg(test)]
    pub fn recorded(&self) -> f32 {
        let rate = self.tape.rate.load(Ordering::Relaxed).max(1);
        let samples = self.tape.samples.lock().unwrap_or_else(|e| e.into_inner());
        samples.len() as f32 / rate as f32
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.tape.level.load(Ordering::Relaxed))
    }

    pub fn full(&self) -> bool {
        self.started.elapsed() >= Duration::from_secs(u64::from(MAX_SECS))
    }

    pub fn error(&self) -> Option<String> {
        self.failed.try_recv().ok()
    }

    /// Stopper og gjør opptaket til en talemelding.
    pub fn finish(self) -> Result<Clip, &'static str> {
        self.tape.stop.store(true, Ordering::Relaxed);
        let rate = self.tape.rate.load(Ordering::Relaxed);
        let samples =
            std::mem::take(&mut *self.tape.samples.lock().unwrap_or_else(|e| e.into_inner()));
        if rate == 0 || samples.len() < rate as usize / 2 {
            return Err("Talemeldingen ble for kort.");
        }
        if samples.iter().all(|s| *s == 0.0) {
            return Err(
                "Opptaket er helt stille. Har appen fått tilgang til mikrofonen i systeminnstillingene?",
            );
        }
        read(wav(&to_16k(&samples, rate))).ok_or("Kunne ikke lage talemeldingen.")
    }
}

/// En tone som går opp og ned, i stedet for mikrofonen.
fn test_signal(tape: &Tape) {
    tape.rate.store(RATE, Ordering::Relaxed);
    let mut t = 0usize;
    while !tape.stop.load(Ordering::Relaxed) {
        let chunk: Vec<f32> = (0..RATE as usize / 50)
            .map(|i| {
                let x = (t + i) as f32 / RATE as f32;
                let strength = 0.05 + 0.3 * (x * 4.0).sin().abs();
                (x * 330.0 * std::f32::consts::TAU).sin() * strength
            })
            .collect();
        t += chunk.len();
        tape.push(&chunk);
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn record(tape: &Arc<Tape>, chosen: Option<String>) -> Result<(), String> {
    let host = cpal::default_host();
    let chosen = chosen.and_then(|id| {
        let id = cpal::DeviceId::from_str(&id).ok()?;
        host.input_devices()
            .ok()?
            .find(|d| d.id().ok().as_ref() == Some(&id))
    });
    let device = chosen
        .or_else(|| host.default_input_device())
        .ok_or("Fant ingen mikrofon. Koble til en og prøv igjen.")?;
    let supported = device.default_input_config().map_err(|e| {
        format!("Mikrofonen kan ikke brukes: {e}. Har appen fått tilgang til mikrofonen?")
    })?;
    let config = supported.config();
    tape.rate.store(config.sample_rate, Ordering::Relaxed);
    let stream = match supported.sample_format() {
        SampleFormat::F32 => input::<f32>(&device, config, tape),
        SampleFormat::I16 => input::<i16>(&device, config, tape),
        SampleFormat::U16 => input::<u16>(&device, config, tape),
        SampleFormat::I32 => input::<i32>(&device, config, tape),
        f => Err(format!("Mikrofonen bruker et ukjent format ({f}).")),
    }?;
    stream.play().map_err(|e| {
        format!("Mikrofonen startet ikke: {e}. Sjekk at appen har tilgang i systeminnstillingene.")
    })?;
    while !tape.stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tape: &Arc<Tape>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels).max(1);
    let tape = tape.clone();
    let mut mono = Vec::with_capacity(8192);
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                mono.clear();
                for frame in data.chunks(channels) {
                    let sum: f32 = frame.iter().map(|s| s.to_sample::<f32>()).sum();
                    mono.push(sum / frame.len() as f32);
                }
                tape.push(&mono);
            },
            |e| eprintln!("talemelding: {e}"),
            None,
        )
        .map_err(|e| format!("Mikrofonen kan ikke åpnes: {e}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_wav() {
        let tone: Vec<f32> = (0..48_000)
            .map(|i| if i < 24_000 { 0.1 } else { 0.4 })
            .collect();
        let clip = read(wav(&to_16k(&tone, 48_000))).expect("wav");
        assert!((clip.secs - 1.0).abs() < 0.01);
        assert!((clip.bars[0] - 0.25).abs() < 0.01 && clip.bars[BARS - 1] > 0.99);
        assert_eq!(clip.wav.len(), 44 + 2 * 16_000);
        assert_eq!(to_16k(&tone, 44_100).len(), 17_414);
        assert!(is_memo(&file_name(), 1000));
        assert!(!is_memo("talemelding-1.wav", MAX_BYTES + 1) && !is_memo("sang.wav", 1000));
    }

    #[test]
    fn rejects_broken_files() {
        let good = wav(&[1, 2, 3, 4]);
        assert!(read(good[..20].to_vec()).is_none());
        assert!(read(b"RIFF\0\0\0\0WAVEdata\xff\xff\xff\xff".to_vec()).is_none());
        assert!(read(vec![0; 100]).is_none());
        // En del med oppdiktet lengde skal ikke krasje.
        let mut long = good.clone();
        long[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read(long).is_none());
    }

    #[test]
    fn records_a_synthetic_memo() {
        let r = Recorder::start(None);
        // På en travel maskin kommer bitene saktere enn klokka går.
        let start = Instant::now();
        while r.recorded() < 0.6 {
            assert!(start.elapsed() < Duration::from_secs(30), "tar ikke opp");
            std::thread::sleep(Duration::from_millis(10));
        }
        let clip = r.finish().expect("opptak");
        // Ikke mer lyd enn det har gått tid til (én bit kommer med en gang).
        let most = start.elapsed().as_secs_f32() + 0.1;
        assert!(clip.secs >= 0.55 && clip.secs < most, "{}", clip.secs);
    }
}
