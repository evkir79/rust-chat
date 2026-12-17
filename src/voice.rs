//! Lyd til talechatten: IMA-ADPCM, en enkel og gammel kodek som pakker
//! 16-bits lyd ned til 4 bit per sample, skrevet i ren Rust.
//!
//! Lyden tas opp i mono med 16 kHz og deles i biter på 20 ms (320 sampler).
//! Hver bit blir 4 + 160 byte, og med base64 rundt 220 tegn: omtrent 11 KB/s
//! per person som snakker. Det er lite nok til å gå gjennom en gratis
//! UDP-tunnel. Hver bit har sin egen starttilstand, så en tapt bit ødelegger
//! ikke de neste.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Samplingsfrekvensen alle klienter bruker på nettet.
pub const SAMPLE_RATE: u32 = 16_000;
/// Sampler per bit (20 ms).
pub const FRAME: usize = 320;
/// Lengste base64-tekst serveren godtar for én bit.
pub const MAX_FRAME_B64: usize = 400;

const INDEX_TABLE: [i32; 16] = [-1, -1, -1, -1, 2, 4, 6, 8, -1, -1, -1, -1, 2, 4, 6, 8];

const STEP_TABLE: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// Tilstanden kodeken bærer fra sample til sample.
#[derive(Clone, Copy, Default)]
struct State {
    predicted: i32,
    index: i32,
}

impl State {
    /// Dekoder én 4-bits kode og oppdaterer tilstanden.
    fn step(&mut self, code: u8) -> i16 {
        let step = STEP_TABLE[self.index as usize];
        let mut diff = step >> 3;
        if code & 4 != 0 {
            diff += step;
        }
        if code & 2 != 0 {
            diff += step >> 1;
        }
        if code & 1 != 0 {
            diff += step >> 2;
        }
        if code & 8 != 0 {
            self.predicted -= diff;
        } else {
            self.predicted += diff;
        }
        self.predicted = self.predicted.clamp(i16::MIN as i32, i16::MAX as i32);
        self.index = (self.index + INDEX_TABLE[code as usize]).clamp(0, 88);
        self.predicted as i16
    }

    /// Finner koden som kommer nærmest `sample`.
    fn encode(&mut self, sample: i16) -> u8 {
        let step = STEP_TABLE[self.index as usize];
        let mut diff = sample as i32 - self.predicted;
        let mut code = 0u8;
        if diff < 0 {
            code = 8;
            diff = -diff;
        }
        let mut s = step;
        for bit in [4u8, 2, 1] {
            if diff >= s {
                code |= bit;
                diff -= s;
            }
            s >>= 1;
        }
        // Samme regnestykke som dekoderen, så begge sider følger hverandre.
        self.step(code);
        code
    }
}

/// Koder sampler til ADPCM: fire byte starttilstand, så to sampler per byte.
pub fn encode(samples: &[i16]) -> Vec<u8> {
    let first = samples.first().copied().unwrap_or(0);
    let mut state = State {
        predicted: first as i32,
        index: start_index(samples),
    };
    let mut out = Vec::with_capacity(4 + samples.len().div_ceil(2));
    out.extend_from_slice(&first.to_le_bytes());
    out.push(state.index as u8);
    out.push(0);
    for pair in samples.chunks(2) {
        let lo = state.encode(pair[0]);
        let hi = pair.get(1).map_or(0, |&s| state.encode(s));
        out.push(lo | (hi << 4));
    }
    out
}

/// Dekoder en bit fra [`encode`]. Ødelagte data gir en tom bit i stedet for panikk.
pub fn decode(data: &[u8]) -> Vec<i16> {
    if data.len() < 4 || data[2] > 88 {
        return Vec::new();
    }
    let mut state = State {
        predicted: i16::from_le_bytes([data[0], data[1]]) as i32,
        index: data[2] as i32,
    };
    let mut out = Vec::with_capacity((data.len() - 4) * 2);
    for &byte in &data[4..] {
        out.push(state.step(byte & 0x0f));
        out.push(state.step(byte >> 4));
    }
    out
}

/// Et godt sted å starte trinnstørrelsen, så starten av biten ikke blir forvrengt.
fn start_index(samples: &[i16]) -> i32 {
    let first_diff = samples
        .windows(2)
        .take(8)
        .map(|w| (w[1] as i32 - w[0] as i32).abs())
        .max()
        .unwrap_or(0);
    STEP_TABLE
        .iter()
        .position(|&s| s >= first_diff)
        .unwrap_or(88) as i32
}

/// Koder en bit til tekst for `/v`-kommandoen.
pub fn encode_b64(samples: &[i16]) -> String {
    STANDARD.encode(encode(samples))
}

pub fn decode_b64(text: &str) -> Vec<i16> {
    STANDARD
        .decode(text.trim())
        .map(|d| decode(&d))
        .unwrap_or_default()
}

/// Lydstyrken i en bit (RMS), fra 0 til 1. Brukes til å oppdage tale.
pub fn level(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&s| (s as f64).powi(2)).sum();
    ((sum / samples.len() as f64).sqrt() / i16::MAX as f64) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, amp: f32) -> Vec<i16> {
        (0..FRAME)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                ((t * freq * std::f32::consts::TAU).sin() * amp * i16::MAX as f32) as i16
            })
            .collect()
    }

    /// Signal-støy-forhold i dB mellom original og dekodet lyd.
    fn snr(original: &[i16], decoded: &[i16]) -> f64 {
        let signal: f64 = original.iter().map(|&s| (s as f64).powi(2)).sum();
        let noise: f64 = original
            .iter()
            .zip(decoded)
            .map(|(&a, &b)| (a as f64 - b as f64).powi(2))
            .sum();
        10.0 * (signal / noise.max(1.0)).log10()
    }

    #[test]
    fn round_trip_keeps_speech_like_tones() {
        for freq in [200.0, 440.0, 1000.0, 3000.0] {
            let input = tone(freq, 0.5);
            let output = decode(&encode(&input));
            assert_eq!(output.len(), FRAME);
            // ADPCM blir svakere i diskanten, men tale ligger mest under 1 kHz.
            let want = if freq > 2000.0 { 15.0 } else { 25.0 };
            let db = snr(&input, &output);
            assert!(db > want, "for dårlig ved {freq} Hz: {db:.1} dB");
        }
    }

    #[test]
    fn frame_is_small_enough_for_the_tunnel() {
        let text = encode_b64(&tone(440.0, 0.8));
        assert!(text.len() <= MAX_FRAME_B64, "{} tegn", text.len());
        assert_eq!(decode_b64(&text).len(), FRAME);
    }

    #[test]
    fn garbage_does_not_panic() {
        assert!(decode(&[]).is_empty());
        assert!(decode(&[1, 2, 200, 0, 5]).is_empty());
        assert!(decode_b64("ikke base64!").is_empty());
        let _ = decode(&[0xff; 200]);
    }

    #[test]
    fn level_tells_silence_from_speech() {
        assert!(level(&[0; FRAME]) < 0.001);
        assert!(level(&tone(300.0, 0.3)) > 0.1);
    }
}
