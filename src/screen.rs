//! Skjermdeling: grensene klienten og serveren er enige om.
//!
//! Skjermen deles opp i ruter på [`TILE`] piksler. Den som deler sender bare
//! rutene som har endret seg, som JPEG i base64:
//!
//! ```text
//! /s <skjermbredde> <skjermhøyde> <x> <y> <base64>
//! ```
//!
//! Serveren videresender dem bare til dem som ser på, i en egen kanal. En treg
//! seer mister ruter, aldri chat, og den som deler sender alt på nytt med jevne
//! mellomrom, så hull i bildet fylles av seg selv.

/// Største bredde og høyde som deles. Større skjermer skaleres ned.
pub const MAX_W: u32 = 2560;
pub const MAX_H: u32 = 1600;
/// Størrelsen på rutene det sammenlignes på.
pub const TILE: u32 = 64;
/// Største bit i base64. Må være mindre enn serverens linjegrense.
pub const MAX_DATA: usize = 60 * 1024;
/// Så mange byte (base64) én klient kan sende per sekund.
pub const MAX_BYTES_PER_SEC: usize = 3 * 1024 * 1024;
/// Hver bit koster minst så mye av grensen, så tusenvis av bittesmå biter
/// ikke kan fortrenge de andres skjermer.
pub const TILE_COST: usize = 2048;
/// Så mange kan dele skjerm samtidig i ett rom.
pub const MAX_SHARERS: usize = 4;

pub fn to_b64(data: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::STANDARD};
    STANDARD.encode(data)
}

pub fn from_b64(data: &str) -> Option<Vec<u8>> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    STANDARD.decode(data).ok()
}

/// Én bit av skjermen, slik den ligger på linjen etter `/s `.
#[derive(Debug, PartialEq, Eq)]
pub struct Tile<'a> {
    pub w: u16,
    pub h: u16,
    pub x: u16,
    pub y: u16,
    pub data: &'a str,
}

/// Tolker og sjekker en bit. `None` hvis noe er ugyldig.
pub fn parse(arg: &str) -> Option<Tile<'_>> {
    let mut parts = arg.split_ascii_whitespace();
    let mut num = || parts.next()?.parse::<u16>().ok();
    let (w, h, x, y) = (num()?, num()?, num()?, num()?);
    let data = parts.next()?;
    let ok = (1..=MAX_W).contains(&u32::from(w))
        && (1..=MAX_H).contains(&u32::from(h))
        && x < w
        && y < h
        && data.len() <= MAX_DATA
        && data
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
    ok.then_some(Tile { w, h, x, y, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_valid_tiles() {
        let t = parse("1280 800 64 128 AAAA").unwrap();
        assert_eq!((t.w, t.h, t.x, t.y, t.data), (1280, 800, 64, 128, "AAAA"));
        for bad in [
            "",
            "1280 800 64 128",
            "1280 800 1280 0 AAAA", // utenfor skjermen
            "0 800 0 0 AAAA",
            "9000 800 0 0 AAAA",
            "1280 800 -1 0 AAAA",
            "1280 800 0 0 A\"}A", // ikke base64
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        let big = format!("1280 800 0 0 {}", "A".repeat(MAX_DATA + 1));
        assert!(parse(&big).is_none());
    }
}
