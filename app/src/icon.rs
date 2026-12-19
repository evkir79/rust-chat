//! Appikonet, tegnet piksel for piksel: en avrundet firkant med oransje
//! fargeovergang og en hvit snakkeboble med tre prikker. Ingen bildefiler.

/// Variantene man kan velge mellom.
pub const ICONS: [&str; 7] = ["oransje", "rav", "grønn", "is", "lilla", "pride", "mono"];

/// Fargeovergangen (oppe til venstre, nede til høyre) for en variant.
fn gradient(variant: &str) -> ([f32; 3], [f32; 3]) {
    match variant {
        "rav" => ([255.0, 196.0, 48.0], [196.0, 108.0, 0.0]),
        "grønn" => ([70.0, 225.0, 120.0], [10.0, 120.0, 60.0]),
        "is" => ([120.0, 220.0, 255.0], [40.0, 108.0, 190.0]),
        "lilla" => ([190.0, 130.0, 255.0], [88.0, 40.0, 168.0]),
        "mono" => ([120.0, 120.0, 124.0], [38.0, 38.0, 42.0]),
        _ => ([247.0, 118.0, 72.0], [187.0, 48.0, 42.0]),
    }
}

/// Regnbuestripene i «pride»-varianten, ovenfra og ned.
const PRIDE: [[f32; 3]; 6] = [
    [228.0, 3.0, 3.0],
    [255.0, 140.0, 0.0],
    [255.0, 237.0, 0.0],
    [0.0, 128.0, 38.0],
    [0.0, 77.0, 255.0],
    [117.0, 7.0, 135.0],
];

/// RGBA-piksler for det oransje ikonet.
pub fn rgba(size: u32) -> Vec<u8> {
    rgba_with(size, "oransje")
}

/// RGBA-piksler for et kvadratisk ikon på `size` × `size` i en av [`ICONS`].
/// Ukjent variant gir det oransje.
pub fn rgba_with(size: u32, variant: &str) -> Vec<u8> {
    let (c0, c1) = gradient(variant);
    let pride = variant == "pride";
    let s = size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    // Avstand fra et punkt til en avrundet firkant (negativ = innenfor).
    let rounded = |x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32| {
        let dx = (x - cx).abs() - (hw - r);
        let dy = (y - cy).abs() - (hh - r);
        let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
        outside + dx.max(dy).min(0.0) - r
    };
    for py in 0..size {
        for px in 0..size {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            // Bakgrunn: avrundet firkant med litt marg, som macOS-ikoner.
            let m = s * 0.09;
            let bg = rounded(x, y, s / 2.0, s / 2.0, s / 2.0 - m, s / 2.0 - m, s * 0.2);
            let bg_a = (0.5 - bg).clamp(0.0, 1.0);
            let t = (x + y) / (2.0 * s);
            let mut c = if pride {
                PRIDE[((y / s * PRIDE.len() as f32) as usize).min(PRIDE.len() - 1)]
            } else {
                [
                    c0[0] + (c1[0] - c0[0]) * t,
                    c0[1] + (c1[1] - c0[1]) * t,
                    c0[2] + (c1[2] - c0[2]) * t,
                ]
            };
            // Lys glans øverst.
            let shine = (1.0 - y / s).powi(3) * 25.0;
            for v in &mut c {
                *v = (*v + shine).min(255.0);
            }
            // Snakkeboble: avrundet firkant og en hale nederst til venstre.
            let bubble = rounded(x, y, s * 0.5, s * 0.46, s * 0.25, s * 0.18, s * 0.09);
            let (tx, ty) = ((x - s * 0.34) / (s * 0.11), (y - s * 0.62) / (s * 0.11));
            let tail = tx >= 0.0 && ty >= 0.0 && tx + ty <= 1.0 && ty <= 1.0;
            let mut white = (0.5 - bubble).clamp(0.0, 1.0);
            if tail {
                white = 1.0;
            }
            // Tre prikker i boblen.
            for k in 0..3 {
                let dx = x - s * (0.40 + 0.1 * k as f32);
                let dy = y - s * 0.46;
                let d = (dx * dx + dy * dy).sqrt() - s * 0.032;
                white *= (d + 0.5).clamp(0.0, 1.0).max(1.0 - white);
                if d < 0.5 {
                    white = (d + 0.5).clamp(0.0, 1.0);
                }
            }
            for v in &mut c {
                *v = *v * (1.0 - white) + 255.0 * white;
            }
            out.extend([c[0] as u8, c[1] as u8, c[2] as u8, (bg_a * 255.0) as u8]);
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
        let base = rgba_with(64, "oransje");
        assert_eq!(base, rgba(64));
        for v in ICONS {
            let px = rgba_with(64, v);
            assert_eq!(px.len(), 64 * 64 * 4, "{v}");
            // Hjørnet er gjennomsiktig, midten dekker.
            assert_eq!(px[3], 0, "{v}");
            assert_eq!(px[(32 * 64 + 8) * 4 + 3], 255, "{v}");
        }
        assert_ne!(rgba_with(64, "is"), base);
    }
}
