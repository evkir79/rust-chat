//! Det klienten og serveren sender til hverandre i JSON-modus.
//!
//! Klient → server er alltid ren tekst: én melding eller `/kommando` per linje.
//! Server → klient er én JSON-hendelse per linje, f.eks.
//! `{"t":"chat","from":{"name":"even","color":"blå"},"text":"hei","ts":1766000000}`.

use serde::{Deserialize, Serialize};

/// Tegnebrettets størrelse i ruter.
pub const CANVAS_W: usize = 24;
pub const CANVAS_H: usize = 12;

/// Største bilde, i piksler. To piksler i høyden blir én tekstrad.
pub const MAX_IMAGE_W: u16 = 48;
pub const MAX_IMAGE_H: u16 = 48;

/// Hvem en bruker er.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub color: String,
}

/// Bannerdesignene man kan velge til profilkortet (`/banner`).
pub const BANNERS: [&str; 10] = [
    "solnedgang",
    "hav",
    "skog",
    "neon",
    "galakse",
    "lava",
    "is",
    "natt",
    "fersken",
    "ren",
];

/// Animerte effekter på profilkortet (`/effekt`).
pub const EFFECTS: [&str; 5] = ["ingen", "stjerner", "bobler", "snø", "konfetti"];

pub const MAX_BIO: usize = 190;
pub const MAX_STATUS: usize = 60;

/// Profilkortet en bruker designer selv. Tomme felt betyr standard.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    #[serde(default)]
    pub bio: String,
    /// Kort tekst under navnet, f.eks. «spiller sjakk».
    #[serde(default)]
    pub status: String,
    /// En emoji eller to bokstaver i stedet for forbokstaven.
    #[serde(default)]
    pub avatar: String,
    /// Et av [`BANNERS`].
    #[serde(default)]
    pub banner: String,
    /// Aksentfarge som `#rrggbb`.
    #[serde(default)]
    pub accent: String,
    /// En av [`EFFECTS`].
    #[serde(default)]
    pub effect: String,
}

/// En venn i vennelista.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friend {
    pub name: String,
    pub color: String,
    pub online: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub avatar: String,
}

/// Et rom i romlista.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomInfo {
    pub name: String,
    pub users: usize,
}

/// Et spill tre på rad. `board` har 9 tegn: `X`, `O` eller mellomrom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ttt {
    pub x: String,
    pub o: String,
    pub board: String,
    pub turn: String,
    pub winner: Option<String>,
    pub over: bool,
}

/// En DM-samtale i sidepanelet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub name: String,
    pub unread: usize,
    /// Tidspunkt for siste melding.
    pub last: i64,
}

/// Alt som kan skje i chatten.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    /// Din egen profil og rommet du er i.
    Me {
        profile: Profile,
        room: String,
    },
    Chat {
        from: Profile,
        text: String,
        ts: i64,
    },
    /// `/me`, terninger, myntkast og lignende.
    Action {
        from: Profile,
        text: String,
        ts: i64,
    },
    Private {
        from: Profile,
        to: String,
        text: String,
        ts: i64,
    },
    System {
        text: String,
        ts: i64,
    },
    /// Hvem som er i rommet ditt.
    Users {
        users: Vec<Profile>,
    },
    Rooms {
        rooms: Vec<RoomInfo>,
    },
    /// De siste meldingene i rommet, sendt når du kommer inn.
    History {
        events: Vec<Event>,
    },
    Typing {
        name: String,
    },
    /// Spillet i rommet, eller `None` hvis det ikke er noe spill.
    Game {
        game: Option<Ttt>,
    },
    /// Bilde som heksadesimal RGB, `w * h * 6` tegn.
    Image {
        from: Profile,
        w: u16,
        h: u16,
        data: String,
        ts: i64,
    },
    /// Hele tegnebrettet: `CANVAS_W * CANVAS_H` sifre, `0` = tom, `1`–`8` = farge.
    Canvas {
        cells: String,
    },
    Pixel {
        x: u16,
        y: u16,
        c: u8,
    },
    /// Du er logget inn. `token` er en ny innloggingsnøkkel klienten kan huske.
    LoggedIn {
        name: String,
        token: Option<String>,
    },
    /// Du er logget ut (eller innloggingsnøkkelen var ugyldig): glem nøkkelen.
    LoggedOut,
    /// Dine DM-samtaler, nyeste først.
    Conversations {
        list: Vec<Conversation>,
    },
    /// En hel DM-samtale (som `Private`-hendelser), svar på `/dm navn`.
    Dms {
        with: String,
        events: Vec<Event>,
    },
    /// En brukers profilkort. Svar på `/kort` og `/profil`, og sendes til alle
    /// når noen endrer sitt. `registered` er usann for gjester.
    Card {
        name: String,
        color: String,
        card: Card,
        registered: bool,
        online: bool,
    },
    /// Vennelista di: venner, forespørsler til deg og forespørsler du har sendt.
    Friends {
        friends: Vec<Friend>,
        incoming: Vec<String>,
        outgoing: Vec<String>,
    },
    /// Svar på `/pubkey`: en brukers offentlige nøkkel for ende-til-ende-kryptering.
    Key {
        name: String,
        key: String,
    },
    /// Hvem som er med i talekanalen i rommet ditt. Sendes når noen blir med eller går.
    Voice {
        members: Vec<Profile>,
    },
    /// 20 ms lyd fra en som snakker, kodet med [`crate::voice`] og base64.
    /// Går bare til dem som er med i talekanalen.
    Audio {
        from: String,
        data: String,
    },
}

/// Gjør `#rrggbb`, `rrggbb` eller et fargenavn fra [`crate::COLORS`] om til `#rrggbb`.
pub fn parse_accent(input: &str) -> Option<String> {
    let input = input.trim();
    if let Some(rgb) = crate::color_rgb(input) {
        return Some(format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]));
    }
    let hex = input.strip_prefix('#').unwrap_or(input);
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", hex.to_lowercase()))
}

/// Sekunder siden 1970, brukt som tidsstempel.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Gjør bildedata (heksadesimal RGB) om til piksler. Ugyldige tegn blir svart.
pub fn decode_image(w: u16, h: u16, data: &str) -> Vec<[u8; 3]> {
    let bytes = data.as_bytes();
    let hex = |i: usize| -> u8 {
        bytes
            .get(i..i + 2)
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .unwrap_or(0)
    };
    (0..w as usize * h as usize)
        .map(|p| [hex(p * 6), hex(p * 6 + 2), hex(p * 6 + 4)])
        .collect()
}

/// Gjør piksler om til bildedata for [`Event::Image`].
pub fn encode_image(pixels: &[[u8; 3]]) -> String {
    pixels
        .iter()
        .map(|[r, g, b]| format!("{r:02x}{g:02x}{b:02x}"))
        .collect()
}
