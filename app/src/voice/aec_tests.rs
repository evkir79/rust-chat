//! Ekkodempingen på syntetisk lyd: stemmelignende referanse gjennom et
//! kunstig rom, med og uten egen stemme.

use super::*;
use crate::voice::dsp::Resampler;

/// Enkel tilfeldig-generator, så testene er like hver gang.
struct Rng(u32);

impl Rng {
    /// Jevnt fordelt i [0, 1).
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }

    fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

/// Tale-lignende lyd: stavelser med varierende lengde, grunntone og formanter,
/// noen ustemte (sus), og tilfeldige pauser. Toppnivå rundt 0,3.
fn speech(seed: u32, seconds: f32, pitch: f32) -> Vec<f32> {
    let n = (seconds * RATE as f32) as usize;
    let mut rng = Rng(seed);
    let mut out = Vec::with_capacity(n);
    let mut phase = 0.0f32;
    let mut low = 0.0f32;
    while out.len() < n {
        let len = (rng.range(0.07, 0.25) * RATE as f32) as usize;
        let gap = if rng.next() < 0.2 {
            rng.range(0.1, 0.4)
        } else {
            rng.range(0.0, 0.04)
        };
        let voiced = rng.next() > 0.2;
        let f0 = pitch * rng.range(0.8, 1.3);
        let loud = rng.range(0.4, 1.0);
        let formants = [
            (rng.range(300.0, 850.0), 90.0),
            (rng.range(900.0, 2300.0), 120.0),
            (rng.range(2400.0, 3300.0), 180.0),
        ];
        let harmonics = (3800.0 / f0) as usize;
        let gains: Vec<f32> = (1..=harmonics)
            .map(|h| {
                let f = f0 * h as f32;
                formants
                    .iter()
                    .map(|&(c, w): &(f32, f32)| 1.0 / (1.0 + ((f - c) / w).powi(2)))
                    .sum()
            })
            .collect();
        for i in 0..len {
            let shape = (PI * i as f32 / len as f32).sin() * loud;
            let s = if voiced {
                phase = (phase + f0 / RATE as f32).fract();
                gains
                    .iter()
                    .enumerate()
                    .map(|(h, g)| g * (2.0 * PI * phase * (h + 1) as f32).sin())
                    .sum::<f32>()
                    * 0.13
            } else {
                let white = rng.range(-1.0, 1.0);
                let high = white - low;
                low = white;
                high * 0.08
            };
            out.push(s * shape);
        }
        let quiet = (gap * RATE as f32) as usize;
        out.extend(std::iter::repeat_n(0.0, quiet));
    }
    out.truncate(n);
    out
}

/// Ekkoet: `far` forsinket `delay_ms`, gjennom et rom med direktelyd og
/// refleksjoner som dør ut over 90 ms. `drift` er klokkeavviket (1.0001 er
/// 100 milliondeler).
fn echo(far: &[f32], delay_ms: u32, drift: f64) -> Vec<f32> {
    let mut rng = Rng(0x9e37_79b9);
    let delay = (delay_ms * RATE / 1000) as usize;
    let mut room = vec![(delay, 0.35f32)];
    for _ in 0..60 {
        let t = rng.range(0.002, 0.09);
        let gain = 0.18 * (-t / 0.03).exp() * rng.range(-1.0, 1.0);
        room.push((delay + (t * RATE as f32) as usize, gain));
    }
    let mut out = vec![0.0f32; far.len()];
    for &(d, g) in &room {
        for (o, &s) in out.iter_mut().skip(d).zip(far) {
            *o += s * g;
        }
    }
    if drift == 1.0 {
        return out;
    }
    let mut resampled = Vec::with_capacity(out.len());
    let rate = 1_000_000;
    Resampler::new((f64::from(rate) * drift).round() as u32, rate)
        .process(&out, |s| resampled.push(s));
    resampled.resize(out.len(), 0.0);
    resampled
}

/// Kjører hele opptaket gjennom dempingen. Utgangen er flyttet tilbake de
/// 8 millisekundene, så den ligger likt med inngangen.
fn cancel(mic: &[f32], far: &[f32]) -> (Vec<f32>, Canceller) {
    let mut aec = Canceller::new();
    let mut out = Vec::with_capacity(mic.len());
    let far = far.as_chunks::<BLOCK>().0;
    for (m, f) in mic.as_chunks::<BLOCK>().0.iter().zip(far) {
        let mut block = *m;
        aec.process(&mut block, f);
        out.extend_from_slice(&block);
    }
    out.drain(..BLOCK);
    (out, aec)
}

fn db(a: f32, b: f32) -> f32 {
    10.0 * (a / b.max(1e-12)).log10()
}

fn mix(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(a, b)| a + b).collect()
}

/// Uavhengige tilfeller hver i sin tråd: dempingen er treg uten optimalisering,
/// og byggemaskinene har flere kjerner.
fn side_by_side<T: Send, const N: usize>(cases: [T; N], check: impl Fn(T) + Sync) {
    let check = &check;
    std::thread::scope(|s| {
        for case in cases {
            s.spawn(move || check(case));
        }
    });
}

/// Etter så mange sampler regnes filteret som innkjørt.
const SETTLED: usize = 4 * RATE as usize;

#[test]
fn removes_echo_at_all_delays_and_with_clock_drift() {
    let far = speech(1, 12.0, 120.0);
    side_by_side(
        [
            (20, 1.0),
            (80, 1.0),
            (200, 1.0),
            (60, 1.0001),
            (120, 0.9999),
        ],
        |(delay, drift)| {
            let mic = echo(&far, delay, drift);
            let (out, aec) = cancel(&mic, &far);
            let erle = db(energy(&mic[SETTLED..out.len()]), energy(&out[SETTLED..]));
            println!(
                "forsinkelse {delay} ms, klokke {drift}: {erle:.1} dB (filteret starter på {} ms)",
                aec.lag_ms()
            );
            assert!(
                erle > if drift == 1.0 { 14.0 } else { 9.0 },
                "{delay} ms: {erle}"
            );
        },
    );
}

/// Du snakker samtidig: stemmen din skal bli igjen, ekkoet skal bort.
#[test]
fn keeps_own_voice_while_the_other_talks() {
    let far = speech(1, 16.0, 120.0);
    // Du kommer inn etter 5 sekunder, omtrent like sterk som ekkoet og svakere.
    let start = 5 * RATE as usize;
    let cases = [(40, 1.0, 1.0), (150, 1.0001, 0.35), (60, 1.0, 0.15)];
    side_by_side(cases, |(delay, drift, loud)| {
        let heard = echo(&far, delay, drift);
        let mut own = speech(77, 16.0, 190.0);
        own[..start].fill(0.0);
        own.iter_mut().for_each(|s| *s *= loud);
        let (out, _) = cancel(&mix(&heard, &own), &far);
        let range = start..out.len();
        let rest: Vec<f32> = out.iter().zip(&own).map(|(o, n)| o - n).collect();
        let before = db(energy(&own[range.clone()]), energy(&heard[range.clone()]));
        let after = db(energy(&own[range.clone()]), energy(&rest[range.clone()]));
        // Hvor mye av stemmen din som er igjen: projeksjonen på det du sa.
        let dot: f32 = range.clone().map(|i| out[i] * own[i]).sum();
        let own_power: f32 = range.clone().map(|i| own[i] * own[i]).sum();
        let kept = 20.0 * (dot / own_power).log10();
        println!(
            "samtidig, {delay} ms, styrke {loud}: stemme/forstyrrelse {before:.1} → {after:.1} dB, stemmen {kept:.1} dB"
        );
        assert!(after > before + 5.0, "{delay} ms: {before} → {after}");
        assert!(kept > -3.0, "{delay} ms: {kept}");

        // Etterpå skal filteret fortsatt virke: samtalen har ikke ødelagt det.
        let alone = 12 * RATE as usize;
        own[alone..].fill(0.0);
        let mic = mix(&heard, &own);
        let (out, _) = cancel(&mic, &far);
        let tail = alone + RATE as usize / 2..out.len();
        let erle = db(energy(&mic[tail.clone()]), energy(&out[tail]));
        println!("  etterpå: {erle:.1} dB");
        assert!(erle > 14.0, "{delay} ms etter samtidig tale: {erle}");
    });
}

/// Sammenlignet med ekkosperren, gjennom den samme stemmesperren appen bruker:
/// hva slipper ut når bare den andre snakker, og når du snakker.
#[test]
fn beats_the_echo_guard() {
    use crate::voice::dsp::{Decision, Gate, GateInput};
    let far = speech(1, 16.0, 120.0);
    let heard = echo(&far, 100, 1.0);
    let start = 8 * RATE as usize;
    let mut own = speech(77, 16.0, 190.0);
    own[..start].fill(0.0);
    own.iter_mut().for_each(|s| *s *= 0.35);
    let mic = mix(&heard, &own);
    let (cancelled, _) = cancel(&mic, &far);
    let rms = |x: &[f32]| energy(x).sqrt();
    const FRAME: usize = 320;
    // (ekko alene sendt, av så mange; din tale sendt, av så mange)
    let run = |signal: &[f32], guard: bool| {
        let mut gate = Gate::default();
        let mut envelope = 0.0f32;
        let (mut echoes, mut echo_frames, mut spoken, mut own_frames) = (0, 0, 0, 0);
        for (i, frame) in signal.as_chunks::<FRAME>().0.iter().enumerate() {
            let at = i * FRAME..(i + 1) * FRAME;
            envelope = rms(&far[at.clone()]).max(envelope * (-0.02f32 / 0.2).exp());
            let sent = gate.decide(GateInput {
                level: rms(frame),
                muted: false,
                push_to_talk: false,
                key_down: false,
                sensitivity: 50,
                far_level: if guard { envelope } else { 0.0 },
            }) != Decision::Drop;
            // De første sekundene lærer filteret seg rommet.
            if at.start < SETTLED {
                continue;
            }
            if rms(&own[at.clone()]) > 0.015 {
                own_frames += 1;
                spoken += u32::from(sent);
            } else if at.end <= start && rms(&heard[at]) > 0.015 {
                echo_frames += 1;
                echoes += u32::from(sent);
            }
        }
        let share = |a: u32, b: u32| 100.0 * a as f32 / b.max(1) as f32;
        (share(echoes, echo_frames), share(spoken, own_frames))
    };
    let plain = run(&mic, false);
    let guard = run(&mic, true);
    let aec = run(&cancelled, false);
    println!(
        "sendt (ekko alene / din tale): uten {plain:?}, ekkosperre {guard:?}, demping {aec:?}"
    );
    assert!(aec.0 < 20.0 && aec.1 > 90.0, "{aec:?}");
    assert!(aec.1 > guard.1, "{guard:?} {aec:?}");
}

#[test]
fn leaves_the_voice_alone_without_echo() {
    // Med hodetelefoner: noe spilles, men ingenting av det når mikrofonen.
    let far = speech(1, 8.0, 120.0);
    let own = speech(77, 8.0, 190.0);
    let (out, _) = cancel(&own, &far);
    let rest: Vec<f32> = out.iter().zip(&own).map(|(o, n)| o - n).collect();
    let snr = db(energy(&own[..out.len()]), energy(&rest));
    println!("uten ekko: stemme/forvrengning {snr:.1} dB");
    assert!(snr > 15.0, "{snr}");
    // Er høyttaleren stille, går lyden rett gjennom.
    let (out, _) = cancel(&own, &vec![0.0; own.len()]);
    let worst = out
        .iter()
        .zip(&own)
        .map(|(o, n)| (o - n).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-4, "{worst}");
}

/// Hvor mye regnekraft én samtale koster: skriver tiden per sekund lyd.
/// Kjør med `-- --ignored --nocapture` og optimalisering for et riktig tall.
#[test]
#[ignore = "måling, ikke en test"]
fn cpu_time() {
    let far = speech(1, 30.0, 120.0);
    let mic = echo(&far, 80, 1.0001);
    let start = std::time::Instant::now();
    let (out, _) = cancel(&mic, &far);
    let used = start.elapsed().as_secs_f64();
    println!(
        "{:.2} ms regnetid per sekund lyd ({:.2} % av én kjerne)",
        used / 30.0 * 1000.0,
        used / 30.0 * 100.0
    );
    assert!(energy(&out).is_finite());
}

#[test]
fn bad_samples_do_not_poison_the_filter() {
    let mut aec = Canceller::new();
    let mut block = [f32::NAN; BLOCK];
    aec.process(&mut block, &[f32::INFINITY; BLOCK]);
    let far = speech(1, 6.0, 120.0);
    let mic = echo(&far, 40, 1.0);
    let far = far.as_chunks::<BLOCK>().0;
    for (m, f) in mic.as_chunks::<BLOCK>().0.iter().zip(far) {
        block = *m;
        aec.process(&mut block, f);
        assert!(block.iter().all(|s| s.is_finite()));
    }
}
