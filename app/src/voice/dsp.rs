//! Lydbehandlingen i talechatten, uten lydkort og tråder så den kan testes:
//! omregning av samplingsfrekvens, støydemping og avgjørelsen om hva som sendes.

use std::f64::consts::PI;

use nnnoiseless::DenoiseState;
use rust_chat::voice::{FRAME, SAMPLE_RATE};

use super::aec::{self, Canceller};

/// Støydempingen (RNNoise) krever 48 kHz i biter på 480 sampler (10 ms).
const DENOISE_RATE: u32 = 48_000;
const BLOCK: usize = DenoiseState::FRAME_SIZE;

// ── Omregning av samplingsfrekvens ─────────────────────────────────

/// Så mange mellomposisjoner filteret er regnet ut for.
const PHASES: usize = 256;

/// Regner om fra én frekvens til en annen med et vindusfiltrert sinc-filter.
/// Filteret fjerner også det som ikke får plass i den laveste frekvensen
/// (ellers ville det dukket opp som falske toner). Forsinker 1–2 ms.
pub struct Resampler {
    /// Inn-sampler per ut-sample.
    step: f64,
    taps: usize,
    /// `PHASES` rader à `taps` koeffisienter. Tom når frekvensene er like.
    table: Vec<f32>,
    history: Vec<f32>,
    pos: f64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let step = from.max(1) as f64 / to.max(1) as f64;
        if from == to {
            return Self {
                step,
                taps: 0,
                table: Vec::new(),
                history: Vec::new(),
                pos: 0.0,
            };
        }
        let taps = 32 * step.ceil().max(1.0) as usize;
        // Grensefrekvensen, som andel av inn-frekvensen.
        let cutoff = 0.45 * (1.0 / step).min(1.0);
        let half = taps as f64 / 2.0;
        let mut table = Vec::with_capacity(PHASES * taps);
        for phase in 0..PHASES {
            let frac = phase as f64 / PHASES as f64;
            let start = table.len();
            for i in 0..taps {
                let x = i as f64 - (half - 1.0) - frac;
                let arg = 2.0 * PI * cutoff * x;
                let sinc = if arg.abs() < 1e-9 {
                    1.0
                } else {
                    arg.sin() / arg
                };
                // Blackman-vindu.
                let w = 0.42 + 0.5 * (PI * x / half).cos() + 0.08 * (2.0 * PI * x / half).cos();
                table.push((2.0 * cutoff * sinc * w) as f32);
            }
            // Hver rad summerer til 1, så lydstyrken er den samme.
            let sum: f32 = table[start..].iter().sum();
            table[start..].iter_mut().for_each(|c| *c /= sum);
        }
        let mut history = Vec::with_capacity(taps + 8192);
        history.resize(taps - 1, 0.0);
        Self {
            step,
            taps,
            table,
            history,
            pos: 0.0,
        }
    }

    /// Regner om `input` og legger resultatet til i `out`.
    pub fn process(&mut self, input: &[f32], mut out: impl FnMut(f32)) {
        if self.table.is_empty() {
            input.iter().for_each(|&s| out(s));
            return;
        }
        self.history.extend_from_slice(input);
        while self.pos as usize + self.taps <= self.history.len() {
            let i = self.pos as usize;
            let phase = ((self.pos - i as f64) * PHASES as f64) as usize;
            let row = &self.table[phase.min(PHASES - 1) * self.taps..][..self.taps];
            let window = &self.history[i..i + self.taps];
            out(row.iter().zip(window).map(|(a, b)| a * b).sum());
            self.pos += self.step;
        }
        let used = (self.pos as usize).min(self.history.len());
        self.history.drain(..used);
        self.pos -= used as f64;
    }
}

// ── Mikrofonen: til 48 kHz, støydemping, ned til 16 kHz ────────────

/// Gjør mono fra mikrofonen om til biter på 20 ms i 16 kHz.
pub struct Processor {
    up: Resampler,
    down: Resampler,
    denoiser: Box<DenoiseState<'static>>,
    block: Vec<f32>,
    frame: Vec<i16>,
}

impl Processor {
    pub fn new(in_rate: u32) -> Self {
        Self {
            up: Resampler::new(in_rate, DENOISE_RATE),
            down: Resampler::new(DENOISE_RATE, SAMPLE_RATE),
            denoiser: DenoiseState::new(),
            block: Vec::with_capacity(BLOCK),
            frame: Vec::with_capacity(FRAME),
        }
    }

    /// Kaller `emit` for hver ferdige bit.
    pub fn feed(&mut self, mono: &[f32], denoise: bool, mut emit: impl FnMut(&[i16])) {
        let Self {
            up,
            down,
            denoiser,
            block,
            frame,
        } = self;
        up.process(mono, |s| {
            // Et ugyldig tall ville ødelagt tilstanden i filtrene for godt.
            block.push(if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            });
            if block.len() < BLOCK {
                return;
            }
            let mut clean = [0.0f32; BLOCK];
            if denoise {
                // RNNoise regner i 16-bits område, ikke -1..1.
                let mut scaled = [0.0f32; BLOCK];
                for (to, from) in scaled.iter_mut().zip(block.iter()) {
                    *to = from * 32768.0;
                }
                denoiser.process_frame(&mut clean, &scaled);
                clean.iter_mut().for_each(|s| *s /= 32768.0);
            } else {
                clean.copy_from_slice(block);
            }
            block.clear();
            down.process(&clean, |s| {
                frame.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
                if frame.len() == FRAME {
                    emit(frame);
                    frame.clear();
                }
            });
        });
    }
}

// ── Med ekkodemping ────────────────────────────────────────────────

/// Mikrofonen til 16 kHz, gjennom ekkodempingen, og så den vanlige veien.
pub struct EchoPath {
    down: Resampler,
    canceller: Canceller,
    processor: Processor,
    block: [f32; aec::BLOCK],
    filled: usize,
}

impl EchoPath {
    pub fn new(in_rate: u32) -> Self {
        Self {
            down: Resampler::new(in_rate, aec::RATE),
            canceller: Canceller::new(),
            processor: Processor::new(aec::RATE),
            block: [0.0; aec::BLOCK],
            filled: 0,
        }
    }

    /// Som [`Processor::feed`]. `far` fyller inn det høyttaleren spilte, i 16 kHz.
    pub fn feed(
        &mut self,
        mono: &[f32],
        denoise: bool,
        mut far: impl FnMut(&mut [f32; aec::BLOCK]),
        mut emit: impl FnMut(&[i16]),
    ) {
        let Self {
            down,
            canceller,
            processor,
            block,
            filled,
        } = self;
        down.process(mono, |s| {
            block[*filled] = s;
            *filled += 1;
            if *filled < aec::BLOCK {
                return;
            }
            *filled = 0;
            let mut reference = [0.0; aec::BLOCK];
            far(&mut reference);
            canceller.process(block, &reference);
            processor.feed(block, denoise, &mut emit);
        });
    }
}

// ── Hva som sendes: stemmesperre eller trykk for å snakke ──────────

/// Så mange biter (à 20 ms) sperren holdes åpen etter at du slutter å snakke.
const HANGOVER: u32 = 15;
/// Etter at tasten slippes sendes litt til, så siste ord ikke kuttes.
const PTT_TAIL: u32 = 8;
/// Ekkosperren: mikrofonen må være så sterk i forhold til det høyttaleren spiller.
pub const ECHO_COUPLING: f32 = 0.5;

/// Lydnivået (0–1) som åpner sperren, ut fra følsomheten (0–100).
/// 50 gir omtrent 0,015, som appen alltid har brukt.
pub fn threshold(sensitivity: u32) -> f32 {
    let db = -12.0 - sensitivity.min(100) as f32 * 0.49;
    10f32.powf(db / 20.0)
}

#[derive(Clone, Copy)]
pub struct GateInput {
    pub level: f32,
    pub muted: bool,
    pub push_to_talk: bool,
    pub key_down: bool,
    pub sensitivity: u32,
    /// Ekkosperre: hvor sterkt høyttaleren spiller nå (0 når den er av).
    pub far_level: f32,
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    Drop,
    Send,
    /// Send også biten før, så starten av ordet kommer med.
    SendWithPrevious,
}

#[derive(Default)]
pub struct Gate {
    hangover: u32,
    open: bool,
}

impl Gate {
    pub fn decide(&mut self, i: GateInput) -> Decision {
        if i.muted {
            *self = Self::default();
            return Decision::Drop;
        }
        let echo = i.far_level * ECHO_COUPLING;
        let (on, tail) = if i.push_to_talk {
            (i.key_down, PTT_TAIL)
        } else {
            (i.level > threshold(i.sensitivity).max(echo), HANGOVER)
        };
        let was_open = self.open;
        if on {
            self.hangover = tail;
        } else if self.hangover > 0 {
            self.hangover -= 1;
        } else {
            self.open = false;
            return Decision::Drop;
        }
        self.open = true;
        // Aldri noe fra før tasten ble trykket, og ikke noe som kan være ekko.
        if !was_open && !i.push_to_talk && echo <= threshold(i.sensitivity) {
            Decision::SendWithPrevious
        } else {
            Decision::Send
        }
    }
}

/// Tasten for «trykk for å snakke». Ingen av dem skriver tegn i meldingsfeltet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PttKey {
    Alt,
    Ctrl,
    F8,
}

impl PttKey {
    pub const ALL: [PttKey; 3] = [PttKey::Alt, PttKey::Ctrl, PttKey::F8];

    /// Navnet i innstillingsfilen.
    pub fn id(self) -> &'static str {
        match self {
            PttKey::Alt => "alt",
            PttKey::Ctrl => "ctrl",
            PttKey::F8 => "f8",
        }
    }

    pub fn from_id(id: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|k| k.id() == id)
            .unwrap_or(PttKey::Alt)
    }

    pub fn label(self) -> &'static str {
        match self {
            PttKey::Alt if cfg!(target_os = "macos") => "⌥ option",
            PttKey::Alt => "Alt",
            PttKey::Ctrl => "Ctrl",
            PttKey::F8 => "F8",
        }
    }

    /// Holdes tasten nede? Bare når vinduet er i bruk. AltGr (som på Windows
    /// meldes som Ctrl+Alt) teller ikke, så @ og {} ikke åpner mikrofonen.
    pub fn is_down(self, focused: bool, alt: bool, ctrl: bool, f8: bool) -> bool {
        focused
            && match self {
                PttKey::Alt => alt && !ctrl,
                PttKey::Ctrl => ctrl && !alt,
                PttKey::F8 => f8,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_chat::voice::level;

    fn sine(rate: u32, freq: f32, amp: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (i as f32 / rate as f32 * freq * std::f32::consts::TAU).sin() * amp)
            .collect()
    }

    /// Hvit støy fra en enkel generator, så testen er lik hver gang.
    fn noise(amp: f32, n: usize) -> Vec<f32> {
        let mut x = 0x2545_f491u32;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x as f32 / u32::MAX as f32 * 2.0 - 1.0) * amp
            })
            .collect()
    }

    /// Stemmelignende lyd: grunntone på 120 Hz med overtoner, formet rundt
    /// vanlige vokalformanter, i «stavelser» med korte opphold.
    fn voice_like(rate: u32, n: usize) -> Vec<f32> {
        let formants = [(700.0, 110.0), (1220.0, 130.0), (2600.0, 180.0)];
        (0..n)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let f0 = 120.0 * (1.0 + 0.04 * (t * 17.0).sin());
                let mut s = 0.0;
                for h in 1..30 {
                    let f = f0 * h as f32;
                    let gain: f32 = formants
                        .iter()
                        .map(|&(c, w): &(f32, f32)| 1.0 / (1.0 + ((f - c) / w).powi(2)))
                        .sum();
                    s += gain * (t * f * std::f32::consts::TAU).sin();
                }
                let syllable = (t * 3.0 * std::f32::consts::PI).sin().abs();
                s * 0.12 * syllable
            })
            .collect()
    }

    /// Kjører lyden gjennom i små biter, slik lydkortet leverer den.
    fn run(rate: u32, input: &[f32], denoise: bool) -> Vec<i16> {
        let mut p = Processor::new(rate);
        let mut out = Vec::new();
        for chunk in input.chunks(441) {
            p.feed(chunk, denoise, |f| out.extend_from_slice(f));
        }
        out
    }

    #[test]
    fn resampling_keeps_pitch_level_and_duration() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let out = run(rate, &sine(rate, 440.0, 0.5, rate as usize), false);
            assert!(
                (out.len() as i32 - 16_000).abs() < 400,
                "{rate}: {}",
                out.len()
            );
            let steady = &out[2000..];
            let rms = level(steady);
            assert!((rms - 0.354).abs() < 0.02, "{rate}: {rms}");
            let ups = steady.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
            let hz = ups as f32 * 16_000.0 / steady.len() as f32;
            assert!((hz - 440.0).abs() < 4.0, "{rate}: {hz}");
        }
    }

    #[test]
    fn downsampling_removes_what_does_not_fit() {
        // 12 kHz finnes ikke i 16 kHz-lyd og skal bort, ikke bli til 4 kHz.
        let out = run(48_000, &sine(48_000, 12_000.0, 0.5, 48_000), false);
        assert!(level(&out[1000..]) < 0.005, "{}", level(&out[1000..]));
    }

    #[test]
    fn denoising_removes_noise_and_keeps_voice() {
        let n = 3 * 48_000;
        let hiss = noise(0.05, n);
        let off = run(48_000, &hiss, false);
        let on = run(48_000, &hiss, true);
        let skip = 16_000;
        let (before, after) = (level(&off[skip..]), level(&on[skip..]));
        assert!(after < before * 0.2, "støy: {before} → {after}");

        let speech = voice_like(48_000, n);
        let off = run(48_000, &speech, false);
        let on = run(48_000, &speech, true);
        let (before, after) = (level(&off[skip..]), level(&on[skip..]));
        assert!(after > before * 0.6, "stemme: {before} → {after}");
    }

    #[test]
    fn bad_samples_do_not_poison_the_filters() {
        let mut p = Processor::new(48_000);
        p.feed(&[f32::NAN; 960], true, |_| {});
        let mut out = Vec::new();
        p.feed(&voice_like(48_000, 48_000), true, |f| {
            out.extend_from_slice(f)
        });
        assert!(level(&out) > 0.01);
    }

    fn input(level: f32) -> GateInput {
        GateInput {
            level,
            muted: false,
            push_to_talk: false,
            key_down: false,
            sensitivity: 50,
            far_level: 0.0,
        }
    }

    #[test]
    fn gate_opens_holds_and_closes() {
        assert!((threshold(50) - 0.015).abs() < 0.001);
        assert!(threshold(100) < threshold(0));
        let mut g = Gate::default();
        assert_eq!(g.decide(input(0.001)), Decision::Drop);
        assert_eq!(g.decide(input(0.1)), Decision::SendWithPrevious);
        assert_eq!(g.decide(input(0.1)), Decision::Send);
        for _ in 0..HANGOVER {
            assert_eq!(g.decide(input(0.001)), Decision::Send);
        }
        assert_eq!(g.decide(input(0.001)), Decision::Drop);
    }

    #[test]
    fn push_to_talk_ignores_level_and_respects_mute() {
        let mut g = Gate::default();
        let ptt = |key_down, level| GateInput {
            push_to_talk: true,
            key_down,
            ..input(level)
        };
        assert_eq!(g.decide(ptt(false, 0.5)), Decision::Drop);
        assert_eq!(g.decide(ptt(true, 0.0)), Decision::Send);
        for _ in 0..PTT_TAIL {
            assert_eq!(g.decide(ptt(false, 0.5)), Decision::Send);
        }
        assert_eq!(g.decide(ptt(false, 0.5)), Decision::Drop);
        assert_eq!(g.decide(ptt(true, 0.5)), Decision::Send);
        let muted = GateInput {
            muted: true,
            ..ptt(true, 0.5)
        };
        assert_eq!(g.decide(muted), Decision::Drop);
        // Ingen hale etter at mikrofonen har vært dempet.
        assert_eq!(g.decide(ptt(false, 0.5)), Decision::Drop);
    }

    #[test]
    fn ptt_key_needs_focus_and_ignores_altgr() {
        assert!(PttKey::Alt.is_down(true, true, false, false));
        assert!(!PttKey::Alt.is_down(false, true, false, false));
        assert!(!PttKey::Alt.is_down(true, true, true, false));
        assert!(!PttKey::Ctrl.is_down(true, true, true, false));
        assert!(PttKey::Ctrl.is_down(true, false, true, false));
        assert!(PttKey::F8.is_down(true, false, false, true));
        for k in PttKey::ALL {
            assert_eq!(PttKey::from_id(k.id()), k);
        }
    }

    /// Ekkoet fra høyttaleren (svakere og 60 ms forsinket) skal ikke sendes,
    /// men din egen stemme skal sendes uendret, også mens andre snakker.
    #[test]
    fn echo_guard_stops_echo_but_not_own_voice() {
        let n = 2 * 16_000;
        let far = run(16_000, &voice_like(16_000, n), false);
        let echo: Vec<i16> = std::iter::repeat_n(0, 960)
            .chain(far.iter().map(|&s| (s as f32 * 0.3) as i16))
            .take(far.len())
            .collect();
        let count = |mic: &[i16], guard: bool| {
            let mut gate = Gate::default();
            let mut env = 0.0f32;
            let mut sent = 0;
            for (m, f) in mic.chunks(FRAME).zip(far.chunks(FRAME)) {
                // Samme etterklang som i avspillingen (se `voice.rs`).
                env = level(f).max(env * (-0.02f32 / crate::voice::FAR_DECAY).exp());
                let d = gate.decide(GateInput {
                    far_level: if guard { env } else { 0.0 },
                    ..input(level(m))
                });
                sent += usize::from(d != Decision::Drop);
            }
            sent
        };
        let total = echo.len() / FRAME;
        assert!(
            count(&echo, false) > total / 2,
            "uten sperre slipper ekkoet ut"
        );
        assert!(count(&echo, true) * 10 < total, "{}", count(&echo, true));
        // Du snakker høyere enn ekkoet, samtidig med de andre.
        let near: Vec<i16> = echo
            .iter()
            .enumerate()
            .map(|(i, &e)| {
                let t = i as f32 / 16_000.0;
                let own = (t * 310.0 * std::f32::consts::TAU).sin() * 0.4;
                e.saturating_add((own * 32767.0) as i16)
            })
            .collect();
        assert!(count(&near, true) >= total - 1, "{}", count(&near, true));
    }
}
