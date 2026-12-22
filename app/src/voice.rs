//! Talechatten i appen: mikrofon inn, høyttaler ut, med `cpal`.
//!
//! Lyden fra mikrofonen støydempes og regnes om til 16 kHz mono (se [`dsp`]),
//! deles i biter på 20 ms, kodes med [`rust_chat::voice`] og sendes som
//! `/v <base64>`, men bare når du snakker (stemmesperre) eller holder inne
//! tasten for «trykk for å snakke». Lyd fra de andre dekodes i
//! nettverkstråden og legges i en buffer per person. Høyttaleren blander
//! bufferne. Hver buffer starter først når den har 60 ms, og holdes under
//! 300 ms, så forsinkelsen aldri vokser selv om nettet hakker.
//!
//! Strømmene til lydkortet lever i en egen tråd, fordi de ikke kan sendes
//! mellom tråder på alle plattformer.

mod aec;
mod dsp;

use std::collections::{HashMap, VecDeque};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SampleFormat, SizedSample};
use rust_chat::config;
use rust_chat::voice::{FRAME, SAMPLE_RATE, decode_b64, encode_b64, level};

use dsp::{Decision, EchoPath, Gate, GateInput, Processor, Resampler};
pub use dsp::{PttKey, threshold};

use crate::net::NetSender;

/// En taler begynner å spilles når bufferen har så mye lyd (sekunder).
const START_AFTER: f32 = 0.06;
/// Mer enn så mye lyd i bufferen kastes (sekunder): heller et hopp enn forsinkelse.
const MAX_BUFFER: f32 = 0.3;
/// Så fort ekkosperren glemmer det høyttaleren spilte (sekunder). Må være
/// lengre enn forsinkelsen fra høyttaler til mikrofon.
pub(crate) const FAR_DECAY: f32 = 0.2;
/// Vanlig følsomhet på stemmesperren.
const SENSITIVITY: u32 = 50;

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
    /// Bare mikrofonen, til nivåmåleren i innstillingene. Ingenting sendes.
    Monitor(bool),
    /// Du har valgt en annen enhet: åpne på nytt.
    Reopen,
    ListDevices,
}

/// En mikrofon eller høyttaler.
#[derive(Clone, PartialEq)]
pub struct Device {
    /// Navnet lydsystemet kjenner den på (stabilt mellom omstarter).
    pub id: String,
    pub name: String,
}

#[derive(Clone, Default)]
pub struct Devices {
    pub inputs: Vec<Device>,
    pub outputs: Vec<Device>,
}

/// Valgene i lagringsformat: `id<tab>navn`, tomt for standardenheten.
fn parse_device(s: &str) -> Option<Device> {
    let (id, name) = s.split_once('\t')?;
    Some(Device {
        id: id.to_string(),
        name: name.to_string(),
    })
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
    /// Beskjed som ikke er en feil, f.eks. at valgt enhet er borte.
    notice: Mutex<Option<String>>,
    net: Mutex<Option<NetSender>>,
    /// Mikrofonen er på for nivåmåleren.
    monitoring: AtomicBool,
    /// En strøm sluttet å virke (enheten ble trukket ut).
    broken: AtomicBool,
    denoise: AtomicBool,
    push_to_talk: AtomicBool,
    key_down: AtomicBool,
    ptt_key: Mutex<PttKey>,
    sensitivity: AtomicU32,
    echo_guard: AtomicBool,
    echo_cancel: AtomicBool,
    /// Det høyttaleren har spilt, til ekkodempingen.
    far_end: Mutex<FarEnd>,
    /// Hvor sterkt høyttaleren spiller, som `f32`-biter.
    far_level: AtomicU32,
    input: Mutex<Option<Device>>,
    output: Mutex<Option<Device>>,
    devices: Mutex<Option<Devices>>,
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
            notice: Mutex::new(None),
            net: Mutex::new(None),
            monitoring: AtomicBool::new(false),
            broken: AtomicBool::new(false),
            denoise: AtomicBool::new(true),
            push_to_talk: AtomicBool::new(false),
            key_down: AtomicBool::new(false),
            ptt_key: Mutex::new(PttKey::Alt),
            sensitivity: AtomicU32::new(SENSITIVITY),
            echo_guard: AtomicBool::new(false),
            echo_cancel: AtomicBool::new(false),
            far_end: Mutex::new(FarEnd::default()),
            far_level: AtomicU32::new(0),
            input: Mutex::new(None),
            output: Mutex::new(None),
            devices: Mutex::new(None),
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

    /// Henter det du har valgt i innstillingene.
    pub fn load_settings(&self) {
        let s = &self.shared;
        let is = |name: &str, value: &str| config::setting(name).as_deref() == Some(value);
        s.denoise.store(!is("stoydemping", "av"), Ordering::Relaxed);
        s.push_to_talk
            .store(is("talemodus", "ptt"), Ordering::Relaxed);
        s.echo_guard
            .store(is("ekkosperre", "på"), Ordering::Relaxed);
        s.echo_cancel
            .store(is("ekkodemping", "på"), Ordering::Relaxed);
        *s.ptt_key.lock().unwrap() =
            PttKey::from_id(&config::setting("taletast").unwrap_or_default());
        let sensitivity = config::setting("folsomhet").and_then(|v| v.parse::<u32>().ok());
        s.sensitivity.store(
            sensitivity.unwrap_or(SENSITIVITY).min(100),
            Ordering::Relaxed,
        );
        *s.input.lock().unwrap() = config::setting("mikrofon").and_then(|v| parse_device(&v));
        *s.output.lock().unwrap() = config::setting("hoyttaler").and_then(|v| parse_device(&v));
    }

    pub fn denoise(&self) -> bool {
        self.shared.denoise.load(Ordering::Relaxed)
    }

    pub fn set_denoise(&self, on: bool) {
        self.shared.denoise.store(on, Ordering::Relaxed);
        config::set_setting("stoydemping", if on { "på" } else { "av" });
    }

    pub fn push_to_talk(&self) -> bool {
        self.shared.push_to_talk.load(Ordering::Relaxed)
    }

    pub fn set_push_to_talk(&self, on: bool) {
        self.shared.push_to_talk.store(on, Ordering::Relaxed);
        config::set_setting("talemodus", if on { "ptt" } else { "sperre" });
    }

    pub fn ptt_key(&self) -> PttKey {
        *self.shared.ptt_key.lock().unwrap()
    }

    pub fn set_ptt_key(&self, key: PttKey) {
        *self.shared.ptt_key.lock().unwrap() = key;
        config::set_setting("taletast", key.id());
    }

    /// Holdes tasten for «trykk for å snakke» nede?
    pub fn key_down(&self) -> bool {
        self.shared.key_down.load(Ordering::Relaxed)
    }

    pub fn set_key_down(&self, down: bool) {
        self.shared.key_down.store(down, Ordering::Relaxed);
    }

    pub fn sensitivity(&self) -> u32 {
        self.shared.sensitivity.load(Ordering::Relaxed)
    }

    /// `save` når du slipper glidebryteren, så filen ikke skrives hele tiden.
    pub fn set_sensitivity(&self, value: u32, save: bool) {
        self.shared.sensitivity.store(value, Ordering::Relaxed);
        if save {
            config::set_setting("folsomhet", &value.to_string());
        }
    }

    pub fn echo_guard(&self) -> bool {
        self.shared.echo_guard.load(Ordering::Relaxed)
    }

    pub fn set_echo_guard(&self, on: bool) {
        self.shared.echo_guard.store(on, Ordering::Relaxed);
        config::set_setting("ekkosperre", if on { "på" } else { "av" });
    }

    pub fn echo_cancel(&self) -> bool {
        self.shared.echo_cancel.load(Ordering::Relaxed)
    }

    pub fn set_echo_cancel(&self, on: bool) {
        self.shared.far_end.lock().unwrap().clear();
        self.shared.echo_cancel.store(on, Ordering::Relaxed);
        config::set_setting("ekkodemping", if on { "på" } else { "av" });
    }

    /// Valgt mikrofon (`input`) eller høyttaler. `None` er standardenheten.
    pub fn device(&self, input: bool) -> Option<Device> {
        self.shared.choice(input).lock().unwrap().clone()
    }

    /// Bytter enhet, også midt i en samtale.
    pub fn set_device(&self, input: bool, device: Option<Device>) {
        let name = if input { "mikrofon" } else { "hoyttaler" };
        let value = device
            .as_ref()
            .map_or_else(String::new, |d| format!("{}\t{}", d.id, d.name));
        config::set_setting(name, &value);
        *self.shared.choice(input).lock().unwrap() = device;
        let _ = self.ctl.send(Ctl::Reopen);
    }

    /// Ber om en ny liste over enheter (kommer i [`Voice::devices`]).
    pub fn list_devices(&self) {
        let _ = self.ctl.send(Ctl::ListDevices);
    }

    pub fn devices(&self) -> Option<Devices> {
        self.shared.devices.lock().unwrap().clone()
    }

    pub fn is_monitoring(&self) -> bool {
        self.shared.monitoring.load(Ordering::Relaxed)
    }

    pub fn set_monitoring(&self, on: bool) {
        self.shared.monitoring.store(on, Ordering::Relaxed);
        let _ = self.ctl.send(Ctl::Monitor(on));
    }

    pub fn take_notice(&self) -> Option<String> {
        self.shared.notice.lock().unwrap().take()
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
    /// Navnet med små bokstaver, så lydtråden slipper å lage det hver gang.
    key: String,
    resampler: Resampler,
}

impl Mixer {
    fn push(&mut self, from: &str, samples: &[i16]) {
        if self.out_rate == 0 {
            return;
        }
        let out_rate = self.out_rate;
        let rate = out_rate as f32;
        let sp = self
            .speakers
            .entry(from.to_string())
            .or_insert_with(|| Speaker {
                queue: VecDeque::with_capacity(out_rate as usize / 2),
                playing: false,
                last_heard: Instant::now(),
                key: from.to_lowercase(),
                resampler: Resampler::new(SAMPLE_RATE, out_rate),
            });
        sp.last_heard = Instant::now();
        let input: Vec<f32> = samples.iter().map(|&s| s as f32 / 32768.0).collect();
        let Speaker {
            resampler, queue, ..
        } = sp;
        resampler.process(&input, |s| queue.push_back(s));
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
        for sp in self.speakers.values_mut() {
            if !sp.playing {
                continue;
            }
            let gain = self.gains.get(&sp.key).copied().unwrap_or(1.0);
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

// ── Det høyttaleren spilte, til ekkodempingen ─────────────────────

/// Referansen fra lydtråden for høyttaleren til den for mikrofonen, i 16 kHz.
struct FarEnd {
    queue: VecDeque<f32>,
    /// Det minste som har ligget igjen siden sist vi ryddet.
    low: usize,
    pulls: u32,
}

impl Default for FarEnd {
    fn default() -> Self {
        Self {
            // Plass til alt med en gang, så lydtråden ikke allokerer.
            queue: VecDeque::with_capacity(aec::RATE as usize),
            low: usize::MAX,
            pulls: 0,
        }
    }
}

impl FarEnd {
    const MAX: usize = aec::RATE as usize / 2;

    fn clear(&mut self) {
        self.queue.clear();
        self.low = usize::MAX;
        self.pulls = 0;
    }

    fn push(&mut self, samples: &[f32]) {
        let skip = samples.len().saturating_sub(Self::MAX);
        let samples = &samples[skip..];
        let over = (self.queue.len() + samples.len()).saturating_sub(Self::MAX);
        self.queue.drain(..over);
        self.queue.extend(samples);
    }

    /// Neste blokk. Har det hopet seg opp i over ett sekund i strekk, kastes
    /// det overflødige: ellers kom referansen for sent i forhold til ekkoet.
    fn pull(&mut self, out: &mut [f32; aec::BLOCK]) {
        for o in out.iter_mut() {
            *o = self.queue.pop_front().unwrap_or(0.0);
        }
        self.low = self.low.min(self.queue.len());
        self.pulls += 1;
        if self.pulls == 125 {
            if self.low > 480 {
                let extra = (self.low - 160).min(self.queue.len());
                self.queue.drain(..extra);
            }
            self.low = usize::MAX;
            self.pulls = 0;
        }
    }
}

// ── Mikrofon: behandling, sperre og koding ─────────────────────────

struct Capture {
    shared: Arc<Shared>,
    processor: Processor,
    /// Veien gjennom ekkodempingen. Lages med en gang, så den kan slås på
    /// midt i en samtale uten å allokere i lydtråden.
    cancelling: Box<EchoPath>,
    gate: Gate,
    /// Biten før, til når sperren åpner.
    previous: Vec<i16>,
    /// Bare for nivåmåleren: ingenting sendes.
    monitor: bool,
    /// Testlyden er en ren tone, som støydempingen ville fjernet.
    raw: bool,
}

impl Capture {
    fn new(shared: Arc<Shared>, in_rate: u32, monitor: bool) -> Self {
        shared.far_end.lock().unwrap().clear();
        Self {
            shared,
            processor: Processor::new(in_rate),
            cancelling: Box::new(EchoPath::new(in_rate)),
            gate: Gate::default(),
            previous: Vec::with_capacity(FRAME),
            monitor,
            raw: false,
        }
    }

    /// Mono-sampler (−1..1) fra mikrofonen i dens frekvens.
    fn feed(&mut self, mono: &[f32]) {
        let denoise = !self.raw && self.shared.denoise.load(Ordering::Relaxed);
        let Self {
            shared,
            processor,
            cancelling,
            gate,
            previous,
            monitor,
            ..
        } = self;
        let emit = |frame: &[i16]| {
            let muted = !*monitor && shared.muted.load(Ordering::Relaxed);
            let lvl = if muted { 0.0 } else { level(frame) };
            shared.mic_level.store(lvl.to_bits(), Ordering::Relaxed);
            let echo = shared.echo_guard.load(Ordering::Relaxed);
            let far = f32::from_bits(shared.far_level.load(Ordering::Relaxed));
            let decision = gate.decide(GateInput {
                level: lvl,
                muted,
                push_to_talk: shared.push_to_talk.load(Ordering::Relaxed),
                key_down: shared.key_down.load(Ordering::Relaxed),
                sensitivity: shared.sensitivity.load(Ordering::Relaxed),
                far_level: if echo { far } else { 0.0 },
            });
            if decision != Decision::Drop {
                *shared.last_spoke.lock().unwrap() = Some(Instant::now());
                if !*monitor && let Some(net) = shared.net.lock().unwrap().as_ref() {
                    if decision == Decision::SendWithPrevious && !previous.is_empty() {
                        net.send(format!("/v {}", encode_b64(previous)));
                    }
                    net.send(format!("/v {}", encode_b64(frame)));
                }
            }
            previous.clear();
            // Ingenting fra mens mikrofonen var dempet.
            if !muted {
                previous.extend_from_slice(frame);
            }
        };
        if shared.echo_cancel.load(Ordering::Relaxed) {
            let far = |out: &mut _| shared.far_end.lock().unwrap().pull(out);
            cancelling.feed(mono, denoise, far, emit);
        } else {
            processor.feed(mono, denoise, emit);
        }
    }
}

// ── Lydtråden ──────────────────────────────────────────────────────

impl Shared {
    fn choice(&self, input: bool) -> &Mutex<Option<Device>> {
        if input { &self.input } else { &self.output }
    }

    fn set_error(&self, e: String) {
        *self.error.lock().unwrap() = Some(e);
    }

    /// Kalles fra lydsystemet når noe går galt med en strøm.
    fn stream_error(&self, what: &str, e: cpal::Error) {
        if matches!(
            e.kind(),
            ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated
        ) {
            self.broken.store(true, Ordering::Relaxed);
        }
        if e.kind() != ErrorKind::Xrun {
            eprintln!("lyd {what}: {e}");
        }
    }
}

/// Strømmene som holder lydkortet i gang. Lever så lenge de trengs.
struct Running {
    _input: Option<cpal::Stream>,
    _output: Option<cpal::Stream>,
    /// Stopper testkilden (tone eller stillhet).
    test_stop: Option<Arc<AtomicBool>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(stop) = &self.test_stop {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

fn audio_thread(rx: mpsc::Receiver<Ctl>, shared: Arc<Shared>, source: Source) {
    let mut running: Option<Running> = None;
    let (mut voice, mut monitor) = (false, false);
    let mut opened = Instant::now();
    loop {
        // Uten strømmer er det ingenting å passe på, så vent til noen ber om noe.
        let next = if running.is_some() {
            rx.recv_timeout(Duration::from_millis(500))
        } else {
            rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        };
        let reopen = match next {
            Ok(Ctl::Start) if !voice => {
                voice = true;
                true
            }
            Ok(Ctl::Stop) if voice => {
                voice = false;
                true
            }
            Ok(Ctl::Monitor(on)) if monitor != on => {
                monitor = on;
                // I en samtale er mikrofonen allerede på.
                !voice
            }
            Ok(Ctl::Reopen) => true,
            Ok(Ctl::ListDevices) => {
                *shared.devices.lock().unwrap() = Some(list_devices());
                false
            }
            Ok(_) => false,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Enheten forsvant: prøv igjen, men ikke i ett kjør.
                opened.elapsed() > Duration::from_secs(2)
                    && shared.broken.swap(false, Ordering::Relaxed)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if !reopen {
            continue;
        }
        // Lukk de gamle strømmene før vi åpner nye.
        running = None;
        opened = Instant::now();
        shared.broken.store(false, Ordering::Relaxed);
        shared.mic_level.store(0, Ordering::Relaxed);
        shared.far_level.store(0, Ordering::Relaxed);
        {
            let mut mixer = shared.mixer.lock().unwrap();
            mixer.speakers.clear();
            mixer.out_rate = 0;
        }
        if voice || monitor {
            match start(&shared, source, voice) {
                Ok(r) => running = Some(r),
                Err(e) => {
                    shared.set_error(e);
                    voice = false;
                    monitor = false;
                    shared.monitoring.store(false, Ordering::Relaxed);
                }
            }
        }
        shared
            .active
            .store(voice && running.is_some(), Ordering::Relaxed);
    }
}

fn list_devices() -> Devices {
    let host = cpal::default_host();
    let inputs = host.input_devices();
    let outputs = host.output_devices();
    Devices {
        inputs: inputs.map_or_else(|_| Vec::new(), |d| d.filter_map(|d| describe(&d)).collect()),
        outputs: outputs.map_or_else(|_| Vec::new(), |d| d.filter_map(|d| describe(&d)).collect()),
    }
}

fn describe(d: &cpal::Device) -> Option<Device> {
    Some(Device {
        id: d.id().ok()?.to_string(),
        name: d.description().ok()?.name().to_string(),
    })
}

/// Den valgte enheten hvis den finnes, ellers `None`.
fn find(host: &cpal::Host, choice: &Device, input: bool) -> Option<cpal::Device> {
    let id = cpal::DeviceId::from_str(&choice.id).ok()?;
    let same = |d: &cpal::Device| d.id().ok().as_ref() == Some(&id);
    if input {
        host.input_devices().ok()?.find(same)
    } else {
        host.output_devices().ok()?.find(same)
    }
}

/// Åpner den valgte enheten, og faller tilbake til standardenheten (med
/// beskjed) om den er borte eller ikke lar seg åpne.
fn open(shared: &Arc<Shared>, input: bool, monitor: bool) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let open_one = |d: &cpal::Device| {
        if input {
            open_input(d, shared, monitor)
        } else {
            open_output(d, shared)
        }
    };
    let what = if input {
        "standardmikrofonen"
    } else {
        "standardhøyttaleren"
    };
    let chosen = shared.choice(input).lock().unwrap().clone();
    if let Some(choice) = chosen {
        match find(&host, &choice, input).map(|d| open_one(&d)) {
            Some(Ok(stream)) => return Ok(stream),
            Some(Err(e)) => {
                *shared.notice.lock().unwrap() = Some(format!("{e} Bruker {what}."));
            }
            None => {
                *shared.notice.lock().unwrap() =
                    Some(format!("Fant ikke «{}». Bruker {what}.", choice.name));
            }
        }
    }
    let device = if input {
        host.default_input_device()
            .ok_or("Fant ingen mikrofon. Koble til en og prøv igjen.")?
    } else {
        host.default_output_device()
            .ok_or("Fant ingen høyttaler eller hodetelefoner.")?
    };
    open_one(&device)
}

/// `voice`: samtale med høyttaler, ellers bare mikrofonen til nivåmåleren.
fn start(shared: &Arc<Shared>, source: Source, voice: bool) -> Result<Running, String> {
    let output = if voice {
        Some(open(shared, false, false)?)
    } else {
        None
    };
    if source != Source::Mic {
        let stop = Arc::new(AtomicBool::new(false));
        spawn_test_source(shared.clone(), source, stop.clone(), !voice);
        return Ok(Running {
            _input: None,
            _output: output,
            test_stop: Some(stop),
        });
    }
    Ok(Running {
        _input: Some(open(shared, true, !voice)?),
        _output: output,
        test_stop: None,
    })
}

fn open_output(device: &cpal::Device, shared: &Arc<Shared>) -> Result<cpal::Stream, String> {
    let config = device
        .default_output_config()
        .map_err(|e| format!("Høyttaleren kan ikke brukes: {e}."))?;
    shared.mixer.lock().unwrap().out_rate = config.sample_rate();
    let stream = match config.sample_format() {
        SampleFormat::F32 => output_stream::<f32>(device, config.config(), shared),
        SampleFormat::I16 => output_stream::<i16>(device, config.config(), shared),
        SampleFormat::U16 => output_stream::<u16>(device, config.config(), shared),
        SampleFormat::I32 => output_stream::<i32>(device, config.config(), shared),
        f => Err(format!("Høyttaleren bruker et ukjent format ({f}).")),
    }?;
    stream
        .play()
        .map_err(|e| format!("Høyttaleren startet ikke: {e}."))?;
    Ok(stream)
}

fn open_input(
    device: &cpal::Device,
    shared: &Arc<Shared>,
    monitor: bool,
) -> Result<cpal::Stream, String> {
    let config = device.default_input_config().map_err(|e| {
        format!("Mikrofonen kan ikke brukes: {e}. Har appen fått tilgang til mikrofonen?")
    })?;
    let c = config.config();
    let stream = match config.sample_format() {
        SampleFormat::F32 => input_stream::<f32>(device, c, shared, monitor),
        SampleFormat::I16 => input_stream::<i16>(device, c, shared, monitor),
        SampleFormat::U16 => input_stream::<u16>(device, c, shared, monitor),
        SampleFormat::I32 => input_stream::<i32>(device, c, shared, monitor),
        f => Err(format!("Mikrofonen bruker et ukjent format ({f}).")),
    }?;
    stream.play().map_err(|e| {
        format!("Mikrofonen startet ikke: {e}. Sjekk at appen har tilgang i systeminnstillingene.")
    })?;
    Ok(stream)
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
    let rate = config.sample_rate.max(1) as f32;
    let shared = shared.clone();
    let errors = shared.clone();
    let mut mono = Vec::with_capacity(8192);
    let mut far = 0.0f32;
    // Det samme i 16 kHz, til ekkodempingen.
    let mut to_cancel = Resampler::new(config.sample_rate, aec::RATE);
    let mut reference = Vec::with_capacity(8192);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                let frames = data.len() / channels.max(1);
                mono.resize(frames, 0.0);
                shared.mixer.lock().unwrap().pull(&mut mono);
                let deaf = shared.deafened.load(Ordering::Relaxed);
                // Til ekkosperren: hvor sterkt det spilles, med litt etterklang.
                let sum: f32 = mono.iter().map(|s| s * s).sum();
                let now = (sum / frames.max(1) as f32).sqrt();
                let decay = (-(frames as f32) / rate / FAR_DECAY).exp();
                far = if deaf { 0.0 } else { now.max(far * decay) };
                shared.far_level.store(far.to_bits(), Ordering::Relaxed);
                if shared.echo_cancel.load(Ordering::Relaxed) {
                    reference.clear();
                    let played = if deaf { 0.0 } else { 1.0 };
                    to_cancel.process(&mono, |s| reference.push(s * played));
                    shared.far_end.lock().unwrap().push(&reference);
                }
                for (frame, &s) in data.chunks_mut(channels.max(1)).zip(&mono) {
                    let s = if deaf { 0.0 } else { s };
                    frame.fill(T::from_sample(s));
                }
            },
            move |e| errors.stream_error("ut", e),
            None,
        )
        .map_err(|e| format!("Høyttaleren kan ikke åpnes: {e}."))
}

fn input_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    shared: &Arc<Shared>,
    monitor: bool,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let mut capture = Capture::new(shared.clone(), config.sample_rate, monitor);
    let errors = shared.clone();
    let mut mono = Vec::with_capacity(8192);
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
            move |e| errors.stream_error("inn", e),
            None,
        )
        .map_err(|e| format!("Mikrofonen kan ikke åpnes: {e}."))
}

/// Sender en tone (eller stillhet) i stedet for mikrofonen, i sanntid.
fn spawn_test_source(shared: Arc<Shared>, source: Source, stop: Arc<AtomicBool>, monitor: bool) {
    std::thread::spawn(move || {
        let mut capture = Capture::new(shared, SAMPLE_RATE, monitor);
        capture.raw = true;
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
        // Starten glir opp fra stillhet (ingen klikk), resten er full styrke.
        assert!(
            out[96..].iter().all(|&s| s > 0.2),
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
    fn far_end_stays_short() {
        let mut far = FarEnd::default();
        let capacity = far.queue.capacity();
        far.push(&vec![0.1; 3 * FarEnd::MAX]);
        far.push(&[0.2; 960]);
        assert_eq!(far.queue.len(), FarEnd::MAX);
        assert_eq!(far.queue.capacity(), capacity, "ingen ny allokering");
        // Går forbruket like fort som påfyllet, ryddes etterslepet bort.
        let mut block = [0.0; aec::BLOCK];
        for _ in 0..250 {
            far.push(&[0.0; aec::BLOCK]);
            far.pull(&mut block);
        }
        assert!(far.queue.len() <= 480, "{}", far.queue.len());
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
