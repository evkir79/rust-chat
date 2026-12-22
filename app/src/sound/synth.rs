//! Lydeffektene, laget her i koden: myke toner uten skarpe pip.
//!
//! Hver lyd er noen få toner. En tone er en sinus med litt av oktaven over,
//! som stiger mykt og klinger ut. Til slutt settes styrken likt for alle
//! etter det øret merker (det kraftigste øyeblikket), ikke etter toppen.

use std::f32::consts::{PI, TAU};

use super::{Clip, Sound};

pub const RATE: u32 = 48_000;
/// Så lang tid bruker en tone på å komme opp. Kortere gir et knepp.
const ATTACK: f32 = 0.012;

const G3: f32 = 196.0;
const C4: f32 = 261.6;
const E4: f32 = 329.6;
const G4: f32 = 392.0;
const A4: f32 = 440.0;
const C5: f32 = 523.3;
const D5: f32 = 587.3;
const E5: f32 = 659.3;

/// En tone: når den starter, hvor lenge den klinger (sekunder), og tonehøyden.
type Note = (f32, f32, f32);

/// Styrken i det kraftigste øyeblikket ved fullt volum, og tonene.
fn score(sound: Sound) -> (f32, &'static [Note]) {
    match sound {
        // Det som gjelder deg: to rolige toner oppover.
        Sound::Mention => (0.085, &[(0.0, 0.30, G4), (0.11, 0.40, C5)]),
        Sound::Dm => (0.075, &[(0.0, 0.26, E4), (0.10, 0.36, A4)]),
        Sound::Request => (
            0.075,
            &[(0.0, 0.26, C4), (0.10, 0.28, E4), (0.20, 0.40, G4)],
        ),
        // Det som skjer rundt deg: korte og svakere.
        Sound::Message => (0.045, &[(0.0, 0.22, A4)]),
        Sound::Sent => (0.015, &[(0.0, 0.09, E4)]),
        Sound::FriendOnline => (0.040, &[(0.0, 0.20, E4), (0.09, 0.28, G4)]),
        Sound::Login => (
            0.050,
            &[(0.0, 0.30, C4), (0.10, 0.32, G4), (0.20, 0.50, C5)],
        ),
        Sound::Online => (0.045, &[(0.0, 0.24, G4), (0.10, 0.34, C5)]),
        Sound::Offline => (0.050, &[(0.0, 0.28, E4), (0.13, 0.42, G3)]),
        Sound::VoiceJoin => (0.050, &[(0.0, 0.20, C4), (0.08, 0.30, G4)]),
        Sound::VoiceLeave => (0.050, &[(0.0, 0.20, G4), (0.08, 0.30, C4)]),
        Sound::Mute => (0.040, &[(0.0, 0.16, C4)]),
        Sound::Unmute => (0.040, &[(0.0, 0.16, G4)]),
        Sound::ScreenStart => (0.045, &[(0.0, 0.22, E4), (0.09, 0.34, A4)]),
        Sound::ScreenStop => (0.045, &[(0.0, 0.22, A4), (0.09, 0.34, E4)]),
        Sound::Error => (0.050, &[(0.0, 0.16, C4), (0.12, 0.26, G3)]),
        Sound::Click => (0.012, &[(0.0, 0.06, G4)]),
        Sound::Move => (0.035, &[(0.0, 0.14, D5)]),
        Sound::Win => (
            0.070,
            &[
                (0.0, 0.26, C4),
                (0.11, 0.26, E4),
                (0.22, 0.26, G4),
                (0.33, 0.55, E5),
            ],
        ),
    }
}

/// Styrken (RMS) i det kraftigste 50 ms lange øyeblikket.
pub fn loudness(samples: &[f32], rate: u32) -> f32 {
    let window = (rate as usize / 20).max(1);
    samples
        .chunks(window)
        // Alltid delt på hele vinduet, så et kort knepp ikke teller som høyt.
        .map(|w| (w.iter().map(|s| s * s).sum::<f32>() / window as f32).sqrt())
        .fold(0.0, f32::max)
}

pub fn render(sound: Sound) -> Clip {
    let (target, notes) = score(sound);
    let at = |secs: f32| (secs * RATE as f32) as usize;
    let end = notes
        .iter()
        .map(|(from, len, _)| from + len)
        .fold(0.0, f32::max);
    let mut samples = vec![0.0f32; at(end) + 1];
    for &(from, len, hz) in notes {
        for (i, out) in samples[at(from)..].iter_mut().take(at(len)).enumerate() {
            let t = i as f32 / RATE as f32;
            let rise = 0.5 - 0.5 * (PI * (t / ATTACK).min(1.0)).cos();
            // Klinger ut, og er helt stille når tonen er over.
            let fall = (-5.0 * t / len).exp() * (1.0 - t / len);
            let octave = 0.12 * (-9.0 * t / len).exp() * (2.0 * TAU * hz * t).sin();
            *out += rise * fall * ((TAU * hz * t).sin() + octave);
        }
    }
    let gain = target / loudness(&samples, RATE).max(1e-6);
    samples.iter_mut().for_each(|s| *s *= gain);
    Clip {
        rate: RATE,
        samples,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hvor lys klangen er, i Hz: hvor fort signalet endrer seg.
    fn brightness(x: &[f32]) -> f32 {
        let energy: f32 = x.iter().map(|v| v * v).sum();
        let change: f32 = x.windows(2).map(|p| (p[1] - p[0]).powi(2)).sum();
        (change / energy).sqrt() * RATE as f32 / TAU
    }

    #[test]
    fn sounds_are_soft_even_and_without_clicks() {
        for s in Sound::ALL {
            let x = render(*s).samples;
            let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            let step = x.windows(2).fold(0.0f32, |m, p| m.max((p[1] - p[0]).abs()));
            let (loud, hz) = (loudness(&x, RATE), brightness(&x));
            println!(
                "{s:?}: {} ms, topp {peak:.2}, styrke {loud:.3}, klang {hz:.0} Hz",
                x.len() * 1000 / RATE as usize
            );
            assert!((0.01..=0.09).contains(&loud), "{s:?}: styrke {loud}");
            assert!(peak < 0.25, "{s:?}: topp {peak}");
            assert!(hz < 900.0, "{s:?} er skarp: {hz} Hz");
            assert!(step < 0.03, "{s:?} har et knepp: {step}");
            assert!(x[0] == 0.0 && x.last().unwrap().abs() < 0.001, "{s:?}");
            assert!(x.len() < RATE as usize, "{s:?} er for lang");
        }
    }
}
