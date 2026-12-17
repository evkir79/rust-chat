//! Fargetemaer. Bytt med `/tema <navn>`.

use ratatui::style::Color;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    /// Taster, rammer og markeringer.
    pub accent: Color,
    /// Skyggestrekene i logoen.
    pub shadow: Color,
    /// Tidsstempler, systemmeldinger og rammer.
    pub dim: Color,
    /// Logoens fargeovergang, fra venstre til høyre.
    pub from: [u8; 3],
    pub to: [u8; 3],
    /// Bakgrunnen bak linjer som nevner deg.
    pub mention: Color,
}

const fn rgb([r, g, b]: [u8; 3]) -> Color {
    Color::Rgb(r, g, b)
}

pub const THEMES: [Theme; 5] = [
    Theme {
        name: "rust",
        accent: rgb([247, 118, 72]),
        shadow: rgb([150, 70, 45]),
        dim: rgb([110, 116, 134]),
        from: [247, 118, 72],
        to: [240, 98, 146],
        mention: rgb([70, 40, 30]),
    },
    Theme {
        name: "synthwave",
        accent: rgb([255, 64, 200]),
        shadow: rgb([90, 30, 120]),
        dim: rgb([140, 110, 170]),
        from: [255, 64, 200],
        to: [64, 220, 255],
        mention: rgb([60, 20, 70]),
    },
    Theme {
        name: "matrix",
        accent: rgb([0, 255, 102]),
        shadow: rgb([0, 90, 40]),
        dim: rgb([60, 140, 80]),
        from: [180, 255, 180],
        to: [0, 160, 60],
        mention: rgb([0, 50, 20]),
    },
    Theme {
        name: "nord",
        accent: rgb([136, 192, 208]),
        shadow: rgb([67, 76, 94]),
        dim: rgb([110, 120, 140]),
        from: [143, 188, 187],
        to: [180, 142, 173],
        mention: rgb([46, 52, 64]),
    },
    Theme {
        name: "sol",
        accent: rgb([255, 200, 60]),
        shadow: rgb([140, 90, 20]),
        dim: rgb([150, 130, 100]),
        from: [255, 230, 90],
        to: [255, 110, 50],
        mention: rgb([70, 50, 10]),
    },
];

pub fn find(name: &str) -> Option<Theme> {
    let name = name.trim().to_lowercase();
    THEMES.iter().copied().find(|t| t.name == name)
}

pub fn names() -> String {
    THEMES.map(|t| t.name).join(", ")
}

impl Default for Theme {
    fn default() -> Self {
        THEMES[0]
    }
}

impl Theme {
    /// Fargen `t` (0.0–1.0) av veien gjennom fargeovergangen.
    pub fn gradient(&self, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color::Rgb(
            mix(self.from[0], self.to[0]),
            mix(self.from[1], self.to[1]),
            mix(self.from[2], self.to[2]),
        )
    }
}
