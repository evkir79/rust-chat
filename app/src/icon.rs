//! Appikonet, tegnet piksel for piksel: en avrundet firkant med oransje
//! fargeovergang og en hvit snakkeboble med tre prikker. Ingen bildefiler.

/// RGBA-piksler for et kvadratisk ikon på `size` × `size`.
pub fn rgba(size: u32) -> Vec<u8> {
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
            let mut c = [247.0 - t * 60.0, 118.0 - t * 70.0, 72.0 - t * 30.0];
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

pub fn icon_data() -> eframe::egui::IconData {
    let size = 256;
    eframe::egui::IconData {
        rgba: rgba(size),
        width: size,
        height: size,
    }
}

/// Skriver ikonet som PNG (brukes når Mac-appen pakkes).
pub fn write_png(path: &str, size: u32) -> anyhow::Result<()> {
    image::save_buffer(path, &rgba(size), size, size, image::ColorType::Rgba8)?;
    Ok(())
}
