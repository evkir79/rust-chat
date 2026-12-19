//! Talechatten i appen: mikrofon inn, høyttaler ut, med `cpal`.
//!
//! Lyden fra mikrofonen regnes om til 16 kHz mono, deles i biter på 20 ms,
//! kodes med [`rust_chat::voice`] og sendes som `/v <base64>`, men bare når
//! du faktisk snakker (en enkel stemmesperre). Lyd fra de andre dekodes i
//! nettverkstråden og legges i en buffer per person. Høyttaleren blander
//! bufferne. Hver buffer starter først når den har 60 ms, og holdes under
//! 300 ms, så forsinkelsen aldri vokser selv om nettet hakker.
//!
//! Strømmene til lydkortet lever i en egen tråd, fordi de ikke kan sendes
//! mellom tråder på alle plattformer.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use rust_chat::voice::{FRAME, SAMPLE_RATE, decode_b64, encode_b64, level};

use crate::net::NetSender;

/// Lydnivå (0–1) som åpner stemmesperren.
const GATE: f32 = 0.015;
/// Så mange biter (à 20 ms) sperren holdes åpen etter at du slutter å snakke.
const HANGOVER: u32 = 15;
/// En taler begynner å spilles når bufferen har så mye lyd (sekunder).
const START_AFTER: f32 = 0.06;
/// Mer enn så mye lyd i bufferen kastes (sekunder): heller et hopp enn forsinkelse.
const MAX_BUFFER: f32 = 0.3;

/// Hvor lyden kommer fra. Testkildene lar oss prøve talechatten uten mikrofon.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Mic,
    Tone,
    Silence,
}

enum Ctl {
    Start,
    Stop,
}

/// Talechatten. Billig å klone: alle kloner deler den samme.
#[derive(Clone)]
pub struct Voice {
    shared: Arc<Shared>,
    ctl: mpsc::Sender<Ctl>,
}

struct Shared {
    mixer: Mutex<Mixer>,
    active: AtomicBool,
    muted: AtomicBool,
    deafened: AtomicBool,
    /// Siste mikrofonnivå, som `f32`-biter.
    mic_level: AtomicU32,
    /// Sist stemmesperren var åpen (du snakket).
    last_spoke: Mutex<Option<Instant>>,
    error: Mutex<Option<String>>,
    net: Mutex<Option<NetSender>>,
}

impl Voice {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            mixer: Mutex::new(Mixer::default()),
            active: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            mic_level: AtomicU32::new(0),
            last_spoke: Mutex::new(None),
            error: Mutex::new(None),
            net: Mutex::new(None),
        });
        let source = match std::env::var("RUST_CHAT_VOICE_TEST").as_deref() {
            Ok("tone") => Source::Tone,
            Ok("stille") | Ok("silence") => Source::Silence,
            _ => Source::Mic,
        };
        // Testkildene spiller ingenting i høyttaleren, så en test aldri lager lyd.
        if source != Source::Mic {
            shared.deafened.store(true, Ordering::Relaxed);
        }
        let (ctl, rx) = mpsc::channel();
        let s = shared.clone();
        std::thread::Builder::new()
            .name("lyd".into())
            .spawn(move || audio_thread(rx, s, source))
            .expect("lydtråd");
        Self { shared, ctl }
    }

    /// Hvor lyden fra mikrofonen skal sendes.
    pub fn set_net(&self, net: NetSender) {
        *self.shared.net.lock().unwrap() = Some(net);
    }

    /// Starter mikrofon og høyttaler. Feil (ingen mikrofon, ingen tilgang)
    /// kommer i [`Voice::take_error`].
    pub fn start(&self) {
        let _ = self.ctl.send(Ctl::Start);
    }

    pub fn stop(&self) {
        let _ = self.ctl.send(Ctl::Stop);
    }

    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Relaxed)
    }

    pub fn is_muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }

    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Ordering::Relaxed);
    }

    pub fn is_deafened(&self) -> bool {
        self.shared.deafened.load(Ordering::Relaxed)
    }

    pub fn set_deafened(&self, deaf: bool) {
        self.shared.deafened.store(deaf, Ordering::Relaxed);
    }

    pub fn mic_level(&self) -> f32 {
        f32::from_bits(self.shared.mic_level.load(Ordering::Relaxed))
    }

    /// Snakker jeg akkurat nå?
    pub fn me_speaking(&self) -> bool {
        self.shared
            .last_spoke
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
    }

    /// Snakker `name` akkurat nå (hørte lyd fra dem nylig)?
    pub fn speaking(&self, name: &str) -> bool {
        self.shared.mixer.lock().unwrap().speaking(name)
    }

    /// Hvor høyt `name` høres (0–2, 1 er vanlig).
    pub fn gain(&self, name: &str) -> f32 {
        let m = self.shared.mixer.lock().unwrap();
        m.gains.get(&name.to_lowercase()).copied().unwrap_or(1.0)
    }

    pub fn set_gain(&self, name: &str, gain: f32) {
        let mut m = self.shared.mixer.lock().unwrap();
        m.gains.insert(name.to_lowercase(), gain.clamp(0.0, 2.0));
    }

    pub fn gains(&self) -> HashMap<String, f32> {
        self.shared.mixer.lock().unwrap().gains.clone()
    }

    pub fn take_error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().take()
    }

    /// En lydbit fra serveren. Kalles fra nettverkstråden.
    pub fn receive(&self, from: &str, data: &str) {
        if !self.is_active() {
            return;
        }
        let samples = decode_b64(data);
        if !samples.is_empty() {
            self.shared.mixer.lock().unwrap().push(from, &samples);
        }
    }
}

// ── Blanding av lyd fra flere ─────────────────────────────────────

#[derive(Default)]
struct Mixer {
    /// Høyttalerens samplingsfrekvens (0 før den er startet).
    out_rate: u32,
    speakers: HashMap<String, Speaker>,
    /// Lydstyrken du har valgt for hver person (1.0 er vanlig).
    gains: HashMap<String, f32>,
}

struct Speaker {
    /// Lyd klar til høyttaleren, i dens frekvens.
    queue: VecDeque<f32>,
    playing: bool,
    last_heard: Instant,
    /// Siste sample og posisjon mellom samplene, for jevn omregning av frekvens.
    last: f32,
    pos: f64,
}

impl Mixer {
    fn push(&mut self, from: &str, samples: &[i16]) {
        if self.out_rate == 0 {
            return;
        }
        let rate = self.out_rate as f32;
        let sp = self.speakers.entry(from.to_string()).or_insert(Speaker {
            queue: VecDeque::new(),
            playing: false,
            last_heard: Instant::now(),
            last: 0.0,
            pos: 0.0,
        });
        sp.last_heard = Instant::now();
        // 16 kHz → høyttalerens frekvens med lineær interpolasjon.
        let step = SAMPLE_RATE as f64 / self.out_rate as f64;
        let input: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();
        while sp.pos < input.len() as f64 {
            let i = sp.pos.floor() as usize;
            let frac = (sp.pos - i as f64) as f32;
            let a = if i == 0 { sp.last } else { input[i - 1] };
            let b = input[i];
            sp.queue.push_back(a + (b - a) * frac);
            sp.pos += step;
        }
        sp.pos -= input.len() as f64;
        sp.last = *input.last().unwrap_or(&0.0);
        let max = (MAX_BUFFER * rate) as usize;
        if sp.queue.len() > max {
            let extra = sp.queue.len() - max;
            sp.queue.drain(..extra);
        }
        if sp.queue.len() >= (START_AFTER * rate) as usize {
            sp.playing = true;
        }
    }

    /// Fyller `out` (mono) med summen av alle som snakker.
    fn pull(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        for (name, sp) in &mut self.speakers {
            if !sp.playing {
                continue;
            }
            let gain = self.gains.get(&name.to_lowercase()).copied().unwrap_or(1.0);
            for o in out.iter_mut() {
                match sp.queue.pop_front() {
                    Some(s) => *o += s * gain,
                    None => {
                        // Tom: vent til det har bygd seg opp igjen.
                        sp.playing = false;
                        break;
                    }
                }
            }
        }
        for o in out.iter_mut() {
            *o = o.clamp(-1.0, 1.0);
        }
        self.speakers
            .retain(|_, sp| sp.last_heard.elapsed() < Duration::from_secs(10));
    }

    fn speaking(&self, name: &str) -> bool {
        self.speakers
            .get(name)
            .is_some_and(|sp| sp.last_heard.elapsed() < Duration::from_millis(250))
    }
}

// ── Mikrofon: omregning, stemmesperre og koding ────────────────────

struct Capture {
    shared: Arc<Shared>,
    in_rate: u32,
    /// Posisjon (i inn-sampler) til neste 16 kHz-sample.
    pos: f64,
    last: f32,
    frame: Vec<i16>,
    hangover: u32,
}

impl Capture {
    fn new(shared: Arc<Shared>, in_rate: u32) -> Self {
        Self {
            shared,
            in_rate,
            pos: 0.0,
            last: 0.0,
            frame: Vec::with_capacity(FRAME),
            hangover: 0,
        }
    }

    /// Mono-sampler (−1..1) fra mikrofonen i dens frekvens.
    fn feed(&mut self, mono: &[f32]) {
        let step = self.in_rate as f64 / SAMPLE_RATE as f64;
        while self.pos < mono.len() as f64 {
            let i = self.pos.floor() as usize;
            let frac = (self.pos - i as f64) as f32;
            let a = if i == 0 { self.last } else { mono[i - 1] };
            let b = mono[i];
            let s = (a + (b - a) * frac).clamp(-1.0, 1.0);
            self.frame.push((s * 32767.0) as i16);
            if self.frame.len() == FRAME {
                self.send_frame();
            }
            self.pos += step;
        }
        self.pos -= mono.len() as f64;
        self.last = *mono.last().unwrap_or(&0.0);
    }

    fn send_frame(&mut self) {
        let frame = std::mem::take(&mut self.frame);
        self.frame.reserve(FRAME);
        let muted = self.shared.muted.load(Ordering::Relaxed);
        let lvl = if muted { 0.0 } else { level(&frame) };
        self.shared
            .mic_level
            .store(lvl.to_bits(), Ordering::Relaxed);
        if muted {
            self.hangover = 0;
            return;
        }
        if lvl > GATE {
            self.hangover = HANGOVER;
        } else if self.hangover > 0 {
            self.hangover -= 1;
        } else {
            return; // stille: ingenting å sende
        }
        *self.shared.last_spoke.lock().unwrap() = Some(Instant::now());
        if let Some(net) = self.shared.net.lock().unwrap().as_ref() {
            net.send(format!("/v {}", encode_b64(&frame)));
        }
    }
}

// ── Lydtråden ──────────────────────────────────────────────────────

/// Strømmene som holder lydkortet i gang. Lever så lenge talechatten er på.
struct Running {
    _input: Option<cpal::Stream>,
    _output: cpal::Stream,
    /// Stopper testkilden (tone eller stillhet).
    test_stop: Option<Arc<AtomicBool>>,
}

fn audio_thread(rx: mpsc::Receiver<Ctl>, shared: Arc<Shared>, source: Source) {
    let mut running: Option<Running> = None;
    while let Ok(ctl) = rx.recv() {
        match ctl {
            Ctl::Start if running.is_none() => match start(&shared, source) {
                Ok(r) => {
                    running = Some(r);
                    shared.active.store(true, Ordering::Relaxed);
                }
                Err(e) => *shared.error.lock().unwrap() = Some(e),
            },
            Ctl::Stop => {
                if let Some(r) = running.take()
                    && let Some(stop) = r.test_stop
                {
                    stop.store(true, Ordering::Relaxed);
                }
                shared.active.store(false, Ordering::Relaxed);
                shared.mic_level.store(0, Ordering::Relaxed);
                let mut mixer = shared.mixer.lock().unwrap();
                mixer.speakers.clear();
                mixer.out_rate = 0;
            }
            Ctl::Start => {}
        }
    }
}

fn start(shared: &Arc<Shared>, source: Source) -> Result<Running, String> {
    let host = cpal::default_host();
    let output = host
        .default_output_device()
        .ok_or("Fant ingen høyttaler eller hodetelefoner.")?;
    let out_config = output
        .default_output_config()
        .map_err(|e| format!("Høyttaleren kan ikke brukes: {e}"))?;
    shared.mixer.lock().unwrap().out_rate = out_config.sample_rate();
    let output_stream = match out_config.sample_format() {
        SampleFormat::F32 => output_stream::<f32>(&output, out_config.config(), shared),
        SampleFormat::I16 => output_stream::<i16>(&output, out_config.config(), shared),
        SampleFormat::U16 => output_stream::<u16>(&output, out_config.config(), shared),
        SampleFormat::I32 => output_stream::<i32>(&output, out_config.config(), shared),
        f => Err(format!("Høyttaleren bruker et ukjent format ({f}).")),
    }?;
    output_stream
        .play()
        .map_err(|e| format!("Høyttaleren startet ikke: {e}"))?;

    if source != Source::Mic {
        let stop = Arc::new(AtomicBool::new(false));
        spawn_test_source(shared.clone(), source, stop.clone());
        return Ok(Running {
            _input: None,
            _output: output_stream,
            test_stop: Some(stop),
        });
    }

    let input = host
        .default_input_device()
        .ok_or("Fant ingen mikrofon. Koble til en og prøv igjen.")?;
    let in_config = input.default_input_config().map_err(|e| {
        format!("Mikrofonen kan ikke brukes: {e}. Har appen fått tilgang til mikrofonen?")
    })?;
    let input_stream = match in_config.sample_format() {
        SampleFormat::F32 => input_stream::<f32>(&input, in_config.config(), shared),
        SampleFormat::I16 => input_stream::<i16>(&input, in_config.config(), shared),
        SampleFormat::U16 => input_stream::<u16>(&input, in_config.config(), shared),
        SampleFormat::I32 => input_stream::<i32>(&input, in_config.config(), shared),
        f => Err(format!("Mikrofonen bruker et ukjent format ({f}).")),
    }?;
    input_stream.play().map_err(|e| {
        format!("Mikrofonen startet ikke: {e}. Sjekk at appen har tilgang i systeminnstillingene.")
    })?;
    Ok(Running {
        _input: Some(input_stream),
        _output: output_stream,
        test_stop: None,
    })
}

fn output_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    shared: &Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let shared = shared.clone();
    let mut mono = Vec::new();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let frames = data.len() / channels.max(1);
                mono.resize(frames, 0.0);
                shared.mixer.lock().unwrap().pull(&mut mono);
                let deaf = shared.deafened.load(Ordering::Relaxed);
                for (frame, &s) in data.chunks_mut(channels.max(1)).zip(&mono) {
                    let s = if deaf { 0.0 } else { s };
                    frame.fill(T::from_sample(s));
                }
            },
            |e| eprintln!("lyd ut: {e}"),
            None,
        )
        .map_err(|e| format!("Høyttaleren kan ikke åpnes: {e}"))
}

fn input_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    shared: &Arc<Shared>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let mut capture = Capture::new(shared.clone(), config.sample_rate);
    let mut mono = Vec::new();
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                // Alle kanaler slås sammen til mono.
                mono.clear();
                for frame in data.chunks(channels.max(1)) {
                    let sum: f32 = frame.iter().map(|s| s.to_sample::<f32>()).sum();
                    mono.push(sum / frame.len() as f32);
                }
                capture.feed(&mono);
            },
            |e| eprintln!("lyd inn: {e}"),
            None,
        )
        .map_err(|e| format!("Mikrofonen kan ikke åpnes: {e}"))
}

/// Sender en tone (eller stillhet) i stedet for mikrofonen, i sanntid.
fn spawn_test_source(shared: Arc<Shared>, source: Source, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut capture = Capture::new(shared, SAMPLE_RATE);
        let mut t = 0usize;
        while !stop.load(Ordering::Relaxed) {
            let chunk: Vec<f32> = (0..FRAME)
                .map(|i| match source {
                    Source::Tone => {
                        let x = (t + i) as f32 / SAMPLE_RATE as f32;
                        (x * 440.0 * std::f32::consts::TAU).sin() * 0.3
                    }
                    _ => 0.0,
                })
                .collect();
            t += FRAME;
            capture.feed(&chunk);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixer_waits_for_buffer_and_caps_latency() {
        let mut m = Mixer {
            out_rate: 48_000,
            ..Default::default()
        };
        let frame = vec![8000i16; FRAME];
        m.push("kari", &frame); // 20 ms: for lite til å starte
        let mut out = vec![0.0; 480];
        m.pull(&mut out);
        assert!(out.iter().all(|&s| s == 0.0));
        for _ in 0..4 {
            m.push("kari", &frame);
        }
        m.pull(&mut out);
        // Første sample glir opp fra stillhet (ingen klikk), resten er full styrke.
        assert!(
            out[4..].iter().all(|&s| s > 0.2),
            "skal spille når bufferen er fylt"
        );
        // Mye lyd på en gang: bufferen holdes under 300 ms.
        for _ in 0..100 {
            m.push("kari", &frame);
        }
        assert!(m.speakers["kari"].queue.len() <= (MAX_BUFFER * 48_000.0) as usize);
        assert!(m.speaking("kari"));
        assert!(!m.speaking("ola"));
    }

    #[test]
    fn resampling_keeps_duration() {
        let mut m = Mixer {
            out_rate: 44_100,
            ..Default::default()
        };
        for _ in 0..10 {
            m.push("a", &[0; FRAME]);
        }
        // 200 ms ved 44,1 kHz ≈ 8820 sampler.
        let n = m.speakers["a"].queue.len() as i32;
        assert!((n - 8820).abs() <= 2, "{n}");
    }
}
