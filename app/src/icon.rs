//! Appikonet, tegnet piksel for piksel: R-en fra logoen, i gule blokker med
//! doble streker som skygge, på en mørk skjerm. Ingen bildefiler.

/// Variantene man kan velge mellom. Den første er standard.
pub const ICONS: [&str; 7] = ["rav", "oransje", "grønn", "is", "lilla", "pride", "mono"];

type Rgb = [f32; 3];

/// Blokkene og strekene i en variant.
fn colors(variant: &str) -> (Rgb, Rgb) {
    match variant {
        "oransje" => ([247.0, 118.0, 72.0], [255.0, 190.0, 120.0]),
        "grønn" => ([80.0, 225.0, 120.0], [40.0, 140.0, 100.0]),
        "is" => ([120.0, 215.0, 255.0], [80.0, 130.0, 220.0]),
        "lilla" => ([190.0, 140.0, 255.0], [235.0, 110.0, 190.0]),
        "pride" => ([255.0, 255.0, 255.0], [225.0, 225.0, 230.0]),
        "mono" => ([225.0, 225.0, 228.0], [130.0, 130.0, 136.0]),
        _ => ([245.0, 184.0, 65.0], [226.0, 125.0, 96.0]),
    }
}

/// Regnbuestripene i «pride»-varianten, én per rad i bokstaven.
const PRIDE: [Rgb; 6] = [
    [240.0, 50.0, 50.0],
    [255.0, 150.0, 30.0],
    [255.0, 230.0, 50.0],
    [40.0, 180.0, 80.0],
    [60.0, 120.0, 255.0],
    [165.0, 70.0, 200.0],
];

/// Bokstaven i ruter: R-en er de åtte første tegnene i hver rad av logoen.
const COLS: usize = 8;
const ROWS: usize = rust_chat::LOGO.len();
/// Høyden på en rute i forhold til bredden, som i terminalen.
const CELL: f32 = 1.75;

enum Ink {
    Block,
    Line,
}

/// Hva som er tegnet i punktet (`u`, `v`), målt i rutebredder fra øverst til venstre.
fn ink(letter: &[[char; COLS]; ROWS], u: f32, v: f32) -> Option<Ink> {
    if u < 0.0 || v < 0.0 {
        return None;
    }
    let (col, row) = (u as usize, (v / CELL) as usize);
    let ch = *letter.get(row)?.get(col)?;
    if ch == '█' {
        return Some(Ink::Block);
    }
    // Avstand fra midten av ruten, og de to strekene på hver side av den.
    let (x, y) = (u - col as f32 - 0.5, v - (row as f32 + 0.5) * CELL);
    const GAP: f32 = 0.17;
    const HALF: f32 = 0.085;
    let on = |a: f32, at: f32| (a - at).abs() <= HALF;
    // Hjørner: retningen strekene går ut i (vannrett, loddrett).
    let (h, w) = match ch {
        '═' => return (on(y, GAP) || on(y, -GAP)).then_some(Ink::Line),
        '║' => return (on(x, GAP) || on(x, -GAP)).then_some(Ink::Line),
        '╗' => (-1.0, 1.0),
        '╔' => (1.0, 1.0),
        '╝' => (-1.0, -1.0),
        '╚' => (1.0, -1.0),
        _ => return None,
    };
    // Snudd slik at strekene alltid går mot høyre og ned.
    let (x, y) = (x * h, y * w);
    [-GAP, GAP]
        .into_iter()
        .any(|at| (on(y, at) && x >= at - HALF) || (on(x, at) && y >= at - HALF))
        .then_some(Ink::Line)
}

/// RGBA-piksler for standardikonet.
pub fn rgba(size: u32) -> Vec<u8> {
    rgba_with(size, ICONS[0])
}

/// RGBA-piksler for et kvadratisk ikon på `size` × `size` i en av [`ICONS`].
/// Ukjent variant gir standardikonet.
pub fn rgba_with(size: u32, variant: &str) -> Vec<u8> {
    let (block, line) = colors(variant);
    let letter: [[char; COLS]; ROWS] = std::array::from_fn(|r| {
        let mut chars = rust_chat::LOGO[r].chars();
        std::array::from_fn(|_| chars.next().unwrap_or(' '))
    });
    let s = size as f32;
    // Avstand fra kanten av den avrundede firkanten (negativ = innenfor),
    // med litt marg, som macOS-ikoner.
    let edge = |x: f32, y: f32| {
        let (half, r) = (s * 0.41, s * 0.2);
        let dx = (x - s / 2.0).abs() - (half - r);
        let dy = (y - s / 2.0).abs() - (half - r);
        (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt() + dx.max(dy).min(0.0) - r
    };
    // Bokstaven midt i. Nederste rad er bare skygge, så den løftes ikke.
    let cell = s * 0.6 / (ROWS as f32 * CELL);
    let left = (s - COLS as f32 * cell) / 2.0;
    let top = (s - ROWS as f32 * CELL * cell) / 2.0;
    // Flere prøver per piksel gir jevne kanter, også når ikonet er lite.
    const N: u32 = 4;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            let d = edge(x, y);
            // Mørk skjerm, litt lysere øverst, med en tynn kant som skiller den
            // fra en mørk Dock.
            let glow = 1.0 - y / s;
            let mut base = [13.0 + 16.0 * glow, 11.0 + 12.0 * glow, 9.0 + 8.0 * glow];
            let rim = (1.0 - (d + s * 0.008).abs() / (s * 0.008)).clamp(0.0, 1.0);
            for (b, l) in base.iter_mut().zip(line) {
                *b += (l - *b) * rim * 0.45;
            }
            let mut sum = [0.0f32; 3];
            for i in 0..N * N {
                let sx = px as f32 + ((i % N) as f32 + 0.5) / N as f32;
                let sy = py as f32 + ((i / N) as f32 + 0.5) / N as f32;
                let (u, v) = ((sx - left) / cell, (sy - top) / cell);
                let c = match ink(&letter, u, v) {
                    Some(Ink::Block) if variant == "pride" => {
                        PRIDE[((v / CELL) as usize).min(PRIDE.len() - 1)]
                    }
                    Some(Ink::Block) => block,
                    Some(Ink::Line) => line,
                    None => base,
                };
                for (a, b) in sum.iter_mut().zip(c) {
                    *a += b;
                }
            }
            let alpha = (0.5 - d).clamp(0.0, 1.0);
            let [r, g, b] = sum.map(|v| (v / (N * N) as f32).clamp(0.0, 255.0) as u8);
            out.extend([r, g, b, (alpha * 255.0) as u8]);
        }
    }
    out
}

/// Vinduikonet i en av [`ICONS`].
pub fn icon_data_for(variant: &str) -> eframe::egui::IconData {
    let size = 256;
    eframe::egui::IconData {
        rgba: rgba_with(size, variant),
        width: size,
        height: size,
    }
}

/// Skriver ikonet som PNG (brukes når Mac-appen pakkes).
pub fn write_png(path: &str, size: u32) -> anyhow::Result<()> {
    image::save_buffer(path, &rgba(size), size, size, image::ColorType::Rgba8)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_variants_render() {
        let base = rgba(64);
        assert_eq!(base, rgba_with(64, "finnes ikke"));
        let mut seen = std::collections::HashSet::new();
        for v in ICONS {
            let px = rgba_with(64, v);
            assert_eq!(px.len(), 64 * 64 * 4, "{v}");
            // Hjørnet er gjennomsiktig, midten dekker.
            assert_eq!(px[3], 0, "{v}");
            assert_eq!(px[(32 * 64 + 8) * 4 + 3], 255, "{v}");
            assert!(seen.insert(px), "{v} er lik en annen");
        }
    }
}
