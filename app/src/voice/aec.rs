//! Ekkodemping: trekker det høyttaleren spiller ut av det mikrofonen hører,
//! så to uten hodetelefoner kan snakke sammen.
//!
//! Alt regnes i 16 kHz, i blokker på 8 ms:
//!
//! 1. **Forsinkelsen** fra det spilles til det høres anslås ved å sammenligne
//!    hvilke frekvensbånd som er sterke i de to signalene (opptil 0,5 s).
//! 2. **Et adaptivt filter** (NLMS i frekvensdomenet, delt i biter) lærer
//!    rommet og lager en kopi av ekkoet, som trekkes fra. Det er to filtre: ett
//!    som alltid lærer, og ett som brukes og bare overtar når det første gjør
//!    det bedre. Snakker begge samtidig, læres det tregt og ingenting overtas.
//! 3. **Resten** dempes per frekvens, ut fra hvor mye ekko filteret anslår.
//!
//! Alt minne settes av i [`Canceller::new`]: ingenting allokeres underveis.

use std::f32::consts::PI;

/// Samplingsfrekvensen alt regnes i.
pub const RATE: u32 = 16_000;
/// Sampler i en blokk (8 ms).
pub const BLOCK: usize = 128;
const FFT: usize = 2 * BLOCK;
/// Frekvensene i et reelt signal av lengde [`FFT`].
const BINS: usize = BLOCK + 1;
/// Biter i filteret: så lang etterklang (128 ms) det kan lære.
const PARTS: usize = 16;
/// Lengste forsinkelse det letes etter, i blokker (0,5 s).
const MAX_LAG: usize = 64;
/// Blokker med referanse som spares på.
const HISTORY: usize = MAX_LAG + PARTS;
/// Så mange blokker filteret starter før den anslåtte forsinkelsen.
const MARGIN: usize = 4;
/// Så mye filteret flytter seg per blokk.
const STEP: f32 = 0.5;
/// Så mye feilsignalet bremser læringen (snakker du selv, er feilen stor).
const CAUTION: f32 = 3.0;
/// Under denne middelstyrken regnes høyttaleren som stille (−60 dB).
const SILENT: f32 = 1e-6;
/// Første frekvensbånd i sammenligningen (250 Hz), 32 i alt.
const FIRST_BAND: usize = 4;
/// Resten dempes aldri mer enn dette (−24 dB), så stemmen din ikke forsvinner.
const FLOOR: f32 = 0.063;

#[derive(Clone, Copy, Default)]
struct C {
    re: f32,
    im: f32,
}

impl C {
    fn power(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    /// `self += a · b`
    fn add_mul(&mut self, a: C, b: C) {
        self.re += a.re * b.re - a.im * b.im;
        self.im += a.re * b.im + a.im * b.re;
    }
}

type Spectrum = [C; FFT];

/// Rask Fourier-transform (radix 2) med ferdig utregnede vinkler.
struct Fft {
    twiddle: [C; BLOCK],
}

impl Fft {
    fn new() -> Self {
        let mut twiddle = [C::default(); BLOCK];
        for (i, t) in twiddle.iter_mut().enumerate() {
            let a = -2.0 * PI * i as f32 / FFT as f32;
            *t = C {
                re: a.cos(),
                im: a.sin(),
            };
        }
        Self { twiddle }
    }

    fn run(&self, x: &mut Spectrum, inverse: bool) {
        let shift = usize::BITS - FFT.trailing_zeros();
        for i in 0..FFT {
            let j = i.reverse_bits() >> shift;
            if j > i {
                x.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= FFT {
            let step = FFT / len;
            for chunk in x.chunks_exact_mut(len) {
                let (a, b) = chunk.split_at_mut(len / 2);
                for (i, (a, b)) in a.iter_mut().zip(b).enumerate() {
                    let mut w = self.twiddle[i * step];
                    if inverse {
                        w.im = -w.im;
                    }
                    let mut t = C::default();
                    t.add_mul(w, *b);
                    *b = C {
                        re: a.re - t.re,
                        im: a.im - t.im,
                    };
                    a.re += t.re;
                    a.im += t.im;
                }
            }
            len *= 2;
        }
        if inverse {
            let scale = 1.0 / FFT as f32;
            for v in x.iter_mut() {
                v.re *= scale;
                v.im *= scale;
            }
        }
    }

    /// Spekteret til `first` fulgt av `second` (hver [`BLOCK`] lang).
    fn of(&self, first: &[f32], second: &[f32], out: &mut Spectrum) {
        for (o, &s) in out.iter_mut().zip(first.iter().chain(second)) {
            *o = C { re: s, im: 0.0 };
        }
        self.run(out, false);
    }
}

fn energy(x: &[f32]) -> f32 {
    x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32
}

// ── Forsinkelsen ───────────────────────────────────────────────────

/// Sammenligner mønsteret av sterke frekvensbånd i mikrofonen med mønsteret
/// i referansen for hver mulige forsinkelse.
struct Delay {
    far_mean: [f32; 32],
    near_mean: [f32; 32],
    /// Mønsteret i de siste blokkene, `None` når høyttaleren var stille.
    far: [Option<u32>; MAX_LAG],
    /// Glattet antall bånd som er ulike, per forsinkelse (16 er tilfeldig).
    cost: [f32; MAX_LAG],
    at: usize,
    /// Blokker på rad der et annet anslag har vært klart bedre.
    against: u32,
}

/// Et bånd er «på» når det er sterkere enn det pleier.
fn pattern(spectrum: &Spectrum, mean: &mut [f32; 32]) -> u32 {
    let mut bits = 0;
    for (i, (bin, mean)) in spectrum[FIRST_BAND..].iter().zip(mean).enumerate() {
        let p = bin.power().sqrt();
        if p > *mean {
            bits |= 1 << i;
        }
        *mean += (p - *mean) / 64.0;
    }
    bits
}

impl Delay {
    fn new() -> Self {
        Self {
            far_mean: [0.0; 32],
            near_mean: [0.0; 32],
            far: [None; MAX_LAG],
            cost: [16.0; MAX_LAG],
            at: 0,
            against: 0,
        }
    }

    /// Gir en ny startforsinkelse for filteret når den nåværende ikke duger.
    fn update(
        &mut self,
        far: &Spectrum,
        near: &Spectrum,
        far_on: bool,
        current: usize,
    ) -> Option<usize> {
        self.at = (self.at + 1) % MAX_LAG;
        let bits = pattern(far, &mut self.far_mean);
        self.far[self.at] = far_on.then_some(bits);
        let near = pattern(near, &mut self.near_mean);
        for (lag, cost) in self.cost.iter_mut().enumerate() {
            if let Some(far) = self.far[(self.at + MAX_LAG - lag) % MAX_LAG] {
                *cost += ((near ^ far).count_ones() as f32 - *cost) / 96.0;
            }
        }
        let (best, low) = self
            .cost
            .iter()
            .copied()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        // Ekkoet må begynne et stykke inn i filteret, men ikke for langt.
        // Anslaget heller mot etterklangen, så margin foran trengs.
        let start = best.saturating_sub(MARGIN);
        let fits = best <= current + MARGIN + 3 && (current == 0 || best >= current + 2);
        let held = self.cost[(current + MARGIN).min(MAX_LAG - 1)];
        if fits || start == current || low > 13.5 || low > held - 0.7 {
            self.against = 0;
            return None;
        }
        self.against += 1;
        (self.against > 40).then(|| {
            self.against = 0;
            start
        })
    }
}

// ── Klokkeavviket ──────────────────────────────────────────────────

/// Lengden på interpolasjonsfilteret og antall mellomposisjoner.
const TAPS: usize = 16;
const PHASES: usize = 128;
/// Referansen som venter på å bli lest (en potens av to).
const RING: usize = 1024;
/// Så mye klokkene i mikrofon og høyttaler kan avvike (500 milliondeler).
const MAX_DRIFT: f64 = 5e-4;
/// Hvor fort anslaget følger etter.
const DRIFT_GAIN: f64 = 1e-5;

/// Leser referansen litt raskere eller saktere enn den kommer, så den følger
/// mikrofonens klokke. Uten dette flytter ekkoet seg fortere enn filteret
/// rekker å lære.
struct Drift {
    /// `PHASES + 1` rader à `TAPS` koeffisienter.
    table: Vec<f32>,
    ring: [f32; RING],
    written: usize,
    /// Neste sample som skal leses (hele og brøkdel).
    read: usize,
    frac: f64,
    /// Anslått avvik: så mye saktere enn 1:1 leses det.
    rate: f64,
}

impl Drift {
    fn new() -> Self {
        let mut table = Vec::with_capacity((PHASES + 1) * TAPS);
        let half = TAPS as f32 / 2.0;
        for phase in 0..=PHASES {
            let frac = phase as f32 / PHASES as f32;
            for i in 0..TAPS {
                let x = i as f32 - (half - 1.0) - frac;
                let sinc = if x.abs() < 1e-6 {
                    1.0
                } else {
                    (PI * x).sin() / (PI * x)
                };
                let w = 0.42 + 0.5 * (PI * x / half).cos() + 0.08 * (2.0 * PI * x / half).cos();
                table.push(sinc * w);
            }
        }
        Self {
            table,
            ring: [0.0; RING],
            // Litt forsprang, så det alltid er nok å lese av.
            written: BLOCK + TAPS,
            read: 0,
            frac: 0.0,
            rate: 0.0,
        }
    }

    /// Tar imot en blokk og gir en blokk på mikrofonens klokke. Tallet er
    /// hvor mange blokker lesingen hoppet frem eller tilbake for å holde seg
    /// innenfor ringen.
    fn process(&mut self, input: &[f32; BLOCK], out: &mut [f32; BLOCK]) -> isize {
        for &s in input {
            self.ring[self.written % RING] = if s.is_finite() { s } else { 0.0 };
            self.written += 1;
        }
        let ahead = self.written - self.read;
        let mut jumped = 0;
        if ahead > 3 * BLOCK + TAPS {
            self.read += BLOCK;
            jumped = 1;
        } else if ahead < BLOCK + TAPS + 2 {
            self.read = self.read.saturating_sub(BLOCK);
            jumped = -1;
        }
        for o in out.iter_mut() {
            let at = self.frac * PHASES as f64;
            let phase = (at as usize).min(PHASES - 1);
            let mix = (at - phase as f64) as f32;
            let rows = &self.table[phase * TAPS..][..2 * TAPS];
            let (a, b) = rows.split_at(TAPS);
            *o = (0..TAPS)
                .map(|i| (a[i] + (b[i] - a[i]) * mix) * self.ring[(self.read + i) % RING])
                .sum();
            self.frac += 1.0 - self.rate;
            while self.frac >= 1.0 {
                self.frac -= 1.0;
                self.read += 1;
            }
        }
        jumped
    }

    /// Ligger feilen systematisk foran eller bak ekkokopien, går klokkene
    /// ulikt. `error` er det som er igjen etter det lærende filteret.
    fn learn(&mut self, error: &[f32; BLOCK], echo: &[f32; BLOCK]) {
        let (mut dot, mut slope) = (0.0f32, 0.0f32);
        for i in 1..BLOCK - 1 {
            let d = (echo[i + 1] - echo[i - 1]) * 0.5;
            dot += error[i] * d;
            slope += d * d;
        }
        if slope < 1e-6 {
            return;
        }
        // Forsinkelsen (i sampler) som ville forklart feilen best.
        let late = f64::from(-dot / slope).clamp(-0.1, 0.1);
        self.rate = (self.rate + DRIFT_GAIN * late).clamp(-MAX_DRIFT, MAX_DRIFT);
    }
}

// ── Filteret ───────────────────────────────────────────────────────

type Weights = Box<[[C; FFT]; PARTS]>;

fn zeroed() -> Weights {
    Box::new([[C::default(); FFT]; PARTS])
}

pub struct Canceller {
    fft: Fft,
    /// Spekteret til de siste blokkene med referanse (ring).
    far: Box<[Spectrum; HISTORY]>,
    far_energy: [f32; HISTORY],
    far_at: usize,
    far_previous: [f32; BLOCK],
    drift: Drift,
    near_previous: [f32; BLOCK],
    /// Forsinkelsen filteret starter på, i blokker.
    lag: usize,
    delay: Delay,
    /// Det som brukes.
    front: Weights,
    /// Det som lærer.
    back: Weights,
    front_error: f32,
    back_error: f32,
    /// Glattet styrke per frekvens av referansen og feilen, til steglengden.
    far_power: [f32; BINS],
    error_power: [f32; BINS],
    rest: Suppressor,
}

impl Canceller {
    pub fn new() -> Self {
        Self {
            fft: Fft::new(),
            far: Box::new([[C::default(); FFT]; HISTORY]),
            far_energy: [0.0; HISTORY],
            far_at: 0,
            far_previous: [0.0; BLOCK],
            drift: Drift::new(),
            near_previous: [0.0; BLOCK],
            lag: 0,
            delay: Delay::new(),
            front: zeroed(),
            back: zeroed(),
            front_error: 0.0,
            back_error: 0.0,
            far_power: [0.0; BINS],
            error_power: [0.0; BINS],
            rest: Suppressor::new(),
        }
    }

    /// Anslått forsinkelse der filteret starter, i millisekunder.
    #[cfg(test)]
    pub fn lag_ms(&self) -> u32 {
        (self.lag * BLOCK) as u32 * 1000 / RATE
    }

    /// Filterets kopi av ekkoet for referansen slik den ligger nå.
    fn estimate(&self, weights: &Weights, out: &mut [f32; BLOCK]) {
        let mut sum = [C::default(); FFT];
        for (p, w) in weights.iter().enumerate() {
            let x = &self.far[(self.far_at + HISTORY - self.lag - p) % HISTORY];
            for k in 0..BINS {
                sum[k].add_mul(w[k], x[k]);
            }
        }
        mirror(&mut sum);
        self.fft.run(&mut sum, true);
        for (o, v) in out.iter_mut().zip(&sum[BLOCK..]) {
            *o = v.re;
        }
    }

    /// Flytter filteret til en ny forsinkelse uten å kaste det som passer.
    fn move_to(&mut self, lag: usize) {
        let shift = lag as isize - self.lag as isize;
        for weights in [&mut self.front, &mut self.back] {
            let old = **weights;
            for (p, w) in weights.iter_mut().enumerate() {
                let from = p as isize + shift;
                *w = if (0..PARTS as isize).contains(&from) {
                    old[from as usize]
                } else {
                    [C::default(); FFT]
                };
            }
        }
        self.lag = lag;
    }

    /// Tar ekkoet ut av `mic`. `far` er det høyttaleren spilte samtidig (eller
    /// litt før: forsinkelsen finnes av seg selv). Ut kommer `mic` 8 ms senere.
    pub fn process(&mut self, mic: &mut [f32; BLOCK], far: &[f32; BLOCK]) {
        for s in mic.iter_mut() {
            if !s.is_finite() {
                *s = 0.0;
            }
        }
        let mut clean_far = [0.0; BLOCK];
        // Et hopp på en hel blokk oppveies nøyaktig av forsinkelsen.
        let jumped = self.drift.process(far, &mut clean_far);
        self.lag = self.lag.saturating_add_signed(jumped).min(MAX_LAG - 1);
        self.far_at = (self.far_at + 1) % HISTORY;
        self.fft
            .of(&self.far_previous, &clean_far, &mut self.far[self.far_at]);
        self.far_energy[self.far_at] = energy(&clean_far);
        self.far_previous = clean_far;

        let mut near = [C::default(); FFT];
        self.fft.of(&self.near_previous, mic, &mut near);
        self.near_previous = *mic;
        let far_on = self.far_energy[self.far_at] > SILENT;
        if let Some(lag) = self
            .delay
            .update(&self.far[self.far_at], &near, far_on, self.lag)
        {
            self.move_to(lag);
        }

        let (mut front, mut back) = ([0.0; BLOCK], [0.0; BLOCK]);
        self.estimate(&self.front, &mut front);
        self.estimate(&self.back, &mut back);
        let mut front_out = [0.0; BLOCK];
        let mut back_out = [0.0; BLOCK];
        for i in 0..BLOCK {
            front_out[i] = mic[i] - front[i];
            back_out[i] = mic[i] - back[i];
        }

        // Er det noe å lære av i det vinduet filteret ser på?
        let heard = (0..PARTS)
            .any(|p| self.far_energy[(self.far_at + HISTORY - self.lag - p) % HISTORY] > SILENT);
        if heard {
            // Bare når læringen går bra: ikke mens du snakker samtidig.
            if energy(&back_out) < energy(mic) * 0.25 {
                self.drift.learn(&back_out, &back);
            }
            self.adapt(&back_out);
            self.front_error += (energy(&front_out) - self.front_error) * 0.1;
            self.back_error += (energy(&back_out) - self.back_error) * 0.1;
            if self.back_error < self.front_error * 0.9 {
                *self.front = *self.back;
                self.front_error = self.back_error;
                front = back;
                front_out = back_out;
            } else if self.back_error > self.front_error * 4.0 {
                // Læringen har sporet av: begynn på nytt fra det som virker.
                *self.back = *self.front;
                self.back_error = self.front_error;
            }
        }
        // Et filter som gjør vondt verre, brukes ikke.
        if energy(&front_out) > energy(mic) * 2.0 {
            front = [0.0; BLOCK];
            front_out = *mic;
        }
        self.rest.process(&self.fft, &front_out, &front, mic);
    }

    /// Ett steg med NLMS i frekvensdomenet for det lærende filteret.
    fn adapt(&mut self, error: &[f32; BLOCK]) {
        let mut spectrum = [C::default(); FFT];
        self.fft.of(&[0.0; BLOCK], error, &mut spectrum);
        let mut power = [0.0f32; BINS];
        for p in 0..PARTS {
            let x = &self.far[(self.far_at + HISTORY - self.lag - p) % HISTORY];
            for k in 0..BINS {
                power[k] += x[k].power();
            }
        }
        let mut scaled = [C::default(); BINS];
        for k in 0..BINS {
            self.far_power[k] = power[k].max(self.far_power[k] * 0.9);
            let e = spectrum[k].power();
            self.error_power[k] += (e - self.error_power[k]) * 0.3;
            let slow = CAUTION * PARTS as f32 * self.error_power[k].max(e);
            let norm = self.far_power[k] + slow + 0.01;
            scaled[k] = C {
                re: spectrum[k].re * STEP / norm,
                im: spectrum[k].im * STEP / norm,
            };
        }
        for p in 0..PARTS {
            let x = &self.far[(self.far_at + HISTORY - self.lag - p) % HISTORY];
            let mut step = [C::default(); FFT];
            for k in 0..BINS {
                let conj = C {
                    re: x[k].re,
                    im: -x[k].im,
                };
                step[k].add_mul(conj, scaled[k]);
            }
            mirror(&mut step);
            // Hver bit skal bare dekke én blokk i tid; resten nulles.
            self.fft.run(&mut step, true);
            step[BLOCK..].fill(C::default());
            self.fft.run(&mut step, false);
            for (w, s) in self.back[p].iter_mut().zip(&step) {
                w.re += s.re;
                w.im += s.im;
            }
        }
    }
}

/// Fyller ut den øvre halvdelen av spekteret til et reelt signal.
fn mirror(x: &mut Spectrum) {
    for k in 1..BLOCK {
        x[FFT - k] = C {
            re: x[k].re,
            im: -x[k].im,
        };
    }
}

// ── Demping av resten ──────────────────────────────────────────────

/// Så mange blokker det letes etter det minste forholdet mellom rest og ekko.
const WINDOW: usize = 16;
const WINDOWS: usize = 8;

struct Suppressor {
    window: [f32; FFT],
    error_previous: [f32; BLOCK],
    echo_previous: [f32; BLOCK],
    tail: [f32; BLOCK],
    gain: [f32; BINS],
    echo_power: [f32; BINS],
    error_total: f32,
    echo_total: f32,
    /// Hvor stor del av ekkoet som blir igjen: det minste sett i hver periode.
    lows: [f32; WINDOWS],
    low: f32,
    count: usize,
    at: usize,
}

impl Suppressor {
    fn new() -> Self {
        let mut window = [0.0; FFT];
        for (i, w) in window.iter_mut().enumerate() {
            // Rot av Hann: brukt to ganger og overlappet summerer det til 1.
            *w = (PI * i as f32 / FFT as f32).sin();
        }
        Self {
            window,
            error_previous: [0.0; BLOCK],
            echo_previous: [0.0; BLOCK],
            tail: [0.0; BLOCK],
            gain: [1.0; BINS],
            echo_power: [0.0; BINS],
            error_total: 0.0,
            echo_total: 0.0,
            lows: [1.0; WINDOWS],
            low: 1.0,
            count: 0,
            at: 0,
        }
    }

    /// Anslått del av ekkoet som fortsatt er igjen etter filteret.
    fn leak(&self) -> f32 {
        let low = self.lows.iter().fold(self.low, |a, &b| a.min(b));
        (low * 2.0).clamp(0.01, 1.0)
    }

    fn process(
        &mut self,
        fft: &Fft,
        error: &[f32; BLOCK],
        echo: &[f32; BLOCK],
        out: &mut [f32; BLOCK],
    ) {
        let mut e = [C::default(); FFT];
        let mut y = [C::default(); FFT];
        for i in 0..BLOCK {
            let (a, b) = (self.window[i], self.window[BLOCK + i]);
            e[i].re = self.error_previous[i] * a;
            e[BLOCK + i].re = error[i] * b;
            y[i].re = self.echo_previous[i] * a;
            y[BLOCK + i].re = echo[i] * b;
        }
        self.error_previous = *error;
        self.echo_previous = *echo;
        fft.run(&mut e, false);
        fft.run(&mut y, false);

        let error_now: f32 = e[..BINS].iter().map(|v| v.power()).sum();
        let echo_now: f32 = y[..BINS].iter().map(|v| v.power()).sum();
        self.error_total += (error_now - self.error_total) * 0.3;
        self.echo_total += (echo_now - self.echo_total) * 0.3;
        // Bare når det faktisk er ekko å snakke om (−55 dB).
        if self.echo_total > 0.2 {
            self.low = self.low.min(self.error_total / self.echo_total);
            self.count += 1;
            if self.count == WINDOW {
                self.lows[self.at] = self.low;
                self.at = (self.at + 1) % WINDOWS;
                self.low = 1.0;
                self.count = 0;
            }
        }
        let leak = self.leak();

        for k in 0..BINS {
            self.echo_power[k] = y[k].power().max(self.echo_power[k] * 0.6);
            let rest = leak * self.echo_power[k];
            let now = e[k].power();
            let want = (1.0 - 1.5 * rest / (now + 1e-9)).max(0.0).sqrt();
            let want = want.max(FLOOR);
            // Åpner raskt for stemmen din, lukker litt roligere.
            let speed = if want > self.gain[k] { 0.8 } else { 0.5 };
            self.gain[k] += (want - self.gain[k]) * speed;
            e[k].re *= self.gain[k];
            e[k].im *= self.gain[k];
        }
        mirror(&mut e);
        fft.run(&mut e, true);
        for i in 0..BLOCK {
            out[i] = self.tail[i] + e[i].re * self.window[i];
            self.tail[i] = e[BLOCK + i].re * self.window[BLOCK + i];
        }
    }
}

#[cfg(test)]
#[path = "aec_tests.rs"]
mod tests;
