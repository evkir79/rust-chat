//! Det som gjør appen god å bruke hele dagen: tekststørrelse, plass i små
//! vinduer, hurtigtaster mellom rom og samtaler, og velkomsten etter at man
//! har laget bruker.

use super::*;
use egui::Vec2;

/// Tekststørrelsene man kan velge, i prosent.
pub(super) const SIZES: [u32; 6] = [80, 90, 100, 110, 125, 150];

/// Minste vindu på skjermen, uansett tekststørrelse.
pub const MIN_WINDOW: Vec2 = vec2(900.0, 560.0);

/// Så mange punkter må oppsettet ha. Større tekst enn det er plass til blir
/// ikke brukt før vinduet gjøres større.
const FLOOR: Vec2 = vec2(720.0, 440.0);

#[derive(Default)]
pub(super) struct Comfort {
    /// Valgt tekststørrelse i prosent.
    pub size: u32,
    /// Forstørrelsen minste vindusstørrelse sist ble regnet ut for.
    min_for: f32,
    /// Vis velkomsten (rett etter at man har laget bruker).
    pub welcome: bool,
    /// Har innloggingen fått satt markøren i et felt?
    pub login_focused: bool,
    /// Alt brukes sammen med en piltast, så den er ikke taletast nå.
    chord: bool,
}

impl Comfort {
    pub fn load() -> Self {
        Self {
            size: size_from(config::setting("zoom").as_deref()),
            ..Default::default()
        }
    }

    /// Alt+pil bytter rom. Holdes Alt for å snakke, skal ikke det samme
    /// trykket åpne mikrofonen: sperret fra pilen trykkes til Alt slippes.
    pub fn alt_chord(&mut self, alt: bool, arrow: bool) -> bool {
        self.chord = alt && (self.chord || arrow);
        self.chord
    }
}

/// Lagret tekststørrelse, eller 100 hvis den mangler eller er ugyldig.
pub fn size_from(saved: Option<&str>) -> u32 {
    saved
        .and_then(|s| s.parse().ok())
        .filter(|s| SIZES.contains(s))
        .unwrap_or(100)
}

/// Ett hakk større (`up`) eller mindre.
fn next_size(size: u32, up: bool) -> u32 {
    let next = if up {
        SIZES.iter().find(|s| **s > size)
    } else {
        SIZES.iter().rev().find(|s| **s < size)
    };
    next.copied().unwrap_or(size)
}

/// Størrelsen som faktisk brukes i et vindu (målt uten forstørrelse).
fn fitting(chosen: u32, window: Vec2) -> u32 {
    // Ett punkt slingringsmonn for avrunding.
    let fits = |s: u32| {
        let need = FLOOR * (s as f32 / 100.0);
        window.x + 1.0 >= need.x && window.y + 1.0 >= need.y
    };
    SIZES
        .into_iter()
        .rev()
        .find(|&s| s <= chosen && (s <= 100 || fits(s)))
        .unwrap_or(chosen)
}

/// Bredden på kolonnen med rom og samtaler.
pub(super) fn sidebar_width(window: f32) -> f32 {
    if window < 860.0 { 210.0 } else { 250.0 }
}

/// Bredden på «her nå», eller `None` når chatten trenger plassen. Et spill
/// som pågår, holder den framme.
pub(super) fn members_width(window: f32, game: bool) -> Option<f32> {
    match window {
        w if w < 760.0 && !game => None,
        w if w < 860.0 => Some(180.0),
        _ => Some(240.0),
    }
}

/// Bredden på profilkortet i en samtale.
pub(super) fn profile_width(window: f32) -> Option<f32> {
    match window {
        w if w < 760.0 => None,
        w if w < 1000.0 => Some(250.0),
        _ => Some(310.0),
    }
}

/// Neste eller forrige plass i en liste med `len` valg, rundt i ring.
fn neighbour(len: usize, current: Option<usize>, down: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match current {
        Some(i) if down => (i + 1) % len,
        Some(i) => (i + len - 1) % len,
        None if down => 0,
        None => len - 1,
    })
}

impl ChatApp {
    pub(super) fn set_text_size(&mut self, size: u32) {
        self.comfort.size = size;
        // Skjermbildeturer skal ikke endre det du har valgt.
        if self.shot.is_none() {
            config::set_setting("zoom", &size.to_string());
        }
    }

    /// Bruker tekststørrelsen, så langt vinduet har plass.
    pub(super) fn apply_text_size(&mut self, ctx: &egui::Context) {
        let zoom = ctx.zoom_factor();
        let window = ctx.content_rect().size() * zoom;
        if window.x < 100.0 || window.y < 100.0 {
            return;
        }
        let want = fitting(self.comfort.size, window) as f32 / 100.0;
        if (want - zoom).abs() > 0.001 {
            ctx.set_zoom_factor(want);
        } else if (self.comfort.min_for - zoom).abs() > 0.001 {
            // Minste størrelse oppgis i punkter, så den må regnes om.
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(MIN_WINDOW / zoom));
            self.comfort.min_for = zoom;
        }
    }

    /// Valgt størrelse får ikke plass: så stor er teksten nå.
    pub(super) fn size_capped(&self, ctx: &egui::Context) -> Option<u32> {
        let now = (ctx.zoom_factor() * 100.0).round() as u32;
        (now < self.comfort.size).then_some(now)
    }

    /// Tekststørrelse, og hopping mellom rom og samtaler.
    pub(super) fn comfort_keys(&mut self, ctx: &egui::Context) {
        let command =
            |ctx: &egui::Context, key| ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
        let size = self.comfort.size;
        // På engelske tastaturer ligger + på samme tast som =.
        if command(ctx, Key::Plus) || command(ctx, Key::Equals) {
            self.set_text_size(next_size(size, true));
        }
        if command(ctx, Key::Minus) {
            self.set_text_size(next_size(size, false));
        }
        if command(ctx, Key::Num0) {
            self.set_text_size(100);
        }
        if self.screen != Screen::Main || self.modal_open() {
            return;
        }
        const DIGITS: [Key; 9] = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        for (n, key) in DIGITS.into_iter().enumerate() {
            if command(ctx, key)
                && let Some(room) = self.chat.ordered_rooms().get(n)
            {
                let room = room.name.clone();
                self.run_action(ctx, Action::Room(room));
            }
        }
        for (key, down) in [(Key::ArrowUp, false), (Key::ArrowDown, true)] {
            if ctx.input_mut(|i| i.consume_key(Modifiers::ALT, key)) {
                self.step_conversation(ctx, down);
            }
        }
    }

    /// Rommene og så samtalene, i rekkefølgen de står i kolonnen.
    fn step_conversation(&mut self, ctx: &egui::Context, down: bool) {
        let mut places: Vec<Action> = self
            .chat
            .ordered_rooms()
            .into_iter()
            .map(|r| Action::Room(r.name))
            .collect();
        places.extend(self.chat.dm_list().into_iter().map(|(n, _)| Action::Dm(n)));
        let current = places
            .iter()
            .position(|place| match (place, &self.chat.view) {
                (Action::Room(r), View::Room) => *r == self.chat.room,
                (Action::Dm(n), View::Dm(peer)) => lower(n) == *peer,
                _ => false,
            });
        if let Some(i) = neighbour(places.len(), current, down) {
            self.run_action(ctx, places.swap_remove(i));
        }
    }

    /// En kort velkomst til en ny bruker: fire ting man kan gjøre.
    pub(super) fn welcome_modal(&mut self, ctx: &egui::Context) {
        if !self.comfort.welcome {
            return;
        }
        // Meldingsfeltet skal ikke ta imot taster bak vinduet.
        ctx.memory_mut(|m| m.surrender_focus(Id::unique("chat-input")));
        let c = p();
        let title = format!("velkommen, {}", self.chat.my_name());
        let mut choice = None;
        let close = window(ctx, "velkomst", &title, "esc lukker", 430.0, |ui| {
            ui.label(
                RichText::new("Brukeren er klar. Vil du begynne med noe av dette?").color(c.dim),
            );
            ui.add_space(8.0);
            for (i, (name, about)) in [
                ("lag profilen din", "avatar, farger og status"),
                ("finn en venn", "legg til noen på navn"),
                ("prøv tale", "velg mikrofon og test den"),
                ("åpne hjelpen", "kommandoer og taster"),
            ]
            .into_iter()
            .enumerate()
            {
                let resp = row(ui, false, |ui| {
                    ui.label(RichText::new("›").color(c.accent));
                    ui.label(RichText::new(name).color(c.text));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(about).small().color(c.faint));
                    });
                });
                if resp.clicked() {
                    choice = Some(i);
                }
            }
            ui.add_space(10.0);
            if tbtn(ui, "lukk", false).clicked() {
                choice = Some(usize::MAX);
            }
        });
        if !close && choice.is_none() {
            return;
        }
        self.comfort.welcome = false;
        self.focus_input = true;
        match choice {
            Some(0) => self.open_editor(),
            Some(1) => {
                self.chat.view = View::Friends;
                self.friends_tab = FriendsTab::Add;
            }
            Some(2) => {
                self.settings = true;
                self.settings_voice = true;
                self.voice.list_devices();
            }
            Some(3) => self.help = Some(String::new()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_size_is_limited_by_the_window() {
        assert_eq!(size_from(None), 100);
        assert_eq!(size_from(Some("125")), 125);
        assert_eq!(size_from(Some("9000")), 100);
        assert_eq!(next_size(100, true), 110);
        assert_eq!(next_size(150, true), 150);
        assert_eq!(next_size(80, false), 80);
        assert_eq!(fitting(150, MIN_WINDOW), 125);
        assert_eq!(fitting(100, MIN_WINDOW), 100);
        assert_eq!(fitting(80, MIN_WINDOW), 80);
        assert_eq!(fitting(150, vec2(1240.0, 780.0)), 150);
    }

    #[test]
    fn stepping_goes_round() {
        assert_eq!(neighbour(3, Some(2), true), Some(0));
        assert_eq!(neighbour(3, Some(0), false), Some(2));
        assert_eq!(neighbour(3, None, false), Some(2));
        assert_eq!(neighbour(0, None, true), None);
    }

    #[test]
    fn alt_with_arrow_does_not_talk_until_released() {
        let mut c = Comfort::default();
        assert!(!c.alt_chord(true, false));
        assert!(c.alt_chord(true, true));
        assert!(c.alt_chord(true, false));
        assert!(!c.alt_chord(false, false));
        assert!(!c.alt_chord(true, false));
    }
}
