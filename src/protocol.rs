//! Det klienten og serveren sender til hverandre i JSON-modus.
//!
//! Klient → server er alltid ren tekst: én melding eller `/kommando` per linje.
//! Server → klient er én JSON-hendelse per linje, f.eks.
//! `{"t":"chat","from":{"name":"even","color":"blå"},"text":"hei","ts":1766000000}`.

use std::collections::BTreeSet;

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

/// Rammer rundt avataren (`/ramme`).
pub const FRAMES: [&str; 7] = [
    "ingen", "puls", "flamme", "glitch", "regnbue", "radar", "krone",
];

/// Hvordan «skriver …» ser ut for de andre.
pub const TYPING_STYLES: [&str; 6] = ["ingen", "slange", "puls", "blokk", "bølge", "radar"];

/// Hvordan navnet tegnes (`/navnestil`).
pub const NAME_STYLES: [&str; 5] = ["ingen", "overgang", "glød", "regnbue", "bølge"];

pub const MAX_BIO: usize = 500;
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
    /// Andre aksentfarge: kortet får en overgang mellom de to.
    #[serde(default)]
    pub accent2: String,
    /// Bilde som avatar og banner: fil-id, se [`crate::files`]. Kan være animert.
    #[serde(default)]
    pub avatar_file: String,
    #[serde(default)]
    pub banner_file: String,
    /// En av [`FRAMES`].
    #[serde(default)]
    pub frame: String,
    /// En av [`NAME_STYLES`].
    #[serde(default)]
    pub name_style: String,
    /// En av [`TYPING_STYLES`].
    #[serde(default)]
    pub typing_style: String,
    /// Lyd fra lydtavla som spilles når du går inn i en talekanal.
    #[serde(default)]
    pub entry_sound: String,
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomInfo {
    pub name: String,
    pub users: usize,
    /// Hva rommet handler om (`/emne`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub topic: String,
    /// Den som laget rommet, hvis det var en innlogget bruker.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub owner: String,
    /// Bare for inviterte. Vises ikke for andre.
    #[serde(default, skip_serializing_if = "is_default")]
    pub private: bool,
    /// De eieren har gjort til moderator.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moderators: Vec<String>,
    /// Hvem som får se et privat rom. Bare på serveren, sendes aldri.
    #[serde(skip)]
    pub members: BTreeSet<String>,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// Alt om ett rom, svar på `/rominfo`. Det bare eieren eller moderatorene
/// skal se, er tomt for alle andre.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomDetails {
    pub room: String,
    #[serde(default)]
    pub topic: String,
    /// Tomt for rom ingen eier, som lobbyen.
    #[serde(default)]
    pub owner: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub moderators: Vec<String>,
    /// Bare for private rom: hvem som slipper inn, eieren medregnet.
    #[serde(default)]
    pub members: Vec<String>,
    /// Bare for moderatorer: hvem som ikke får skrive her.
    #[serde(default)]
    pub muted: Vec<RoomMute>,
    /// Bare for eieren: kodene som fortsatt virker.
    #[serde(default)]
    pub invites: Vec<InviteInfo>,
    #[serde(default)]
    pub pinned: Vec<Event>,
    /// Koden som nettopp ble laget. Sendes bare denne ene gangen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_code: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomMute {
    pub name: String,
    pub minutes: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteInfo {
    pub id: u32,
    pub uses_left: u32,
    pub minutes_left: u32,
}

/// `45 min`, `3 t` eller `2 døgn`.
pub fn short_time(minutes: u32) -> String {
    match minutes {
        0..=59 => format!("{minutes} min"),
        60..=2879 => format!("{} t", minutes.div_ceil(60)),
        _ => format!("{} døgn", minutes.div_ceil(1440)),
    }
}

impl RoomDetails {
    /// Som tekst, for terminalklientene.
    pub fn lines(&self) -> Vec<String> {
        let kind = if self.private { "privat" } else { "åpent" };
        let mut out = vec![format!("#{} ({kind})", self.room)];
        if !self.topic.is_empty() {
            out.push(format!("Emne: {}", self.topic));
        }
        if !self.owner.is_empty() {
            out.push(format!("Eier: {}", self.owner));
        }
        for (what, names) in [
            ("Moderatorer", &self.moderators),
            ("Medlemmer", &self.members),
        ] {
            if !names.is_empty() {
                out.push(format!("{what}: {}", names.join(", ")));
            }
        }
        for m in &self.muted {
            out.push(format!(
                "Kan ikke skrive: {} ({} igjen)",
                m.name,
                short_time(m.minutes)
            ));
        }
        for i in &self.invites {
            out.push(format!(
                "Kode nr. {}: {} bruk igjen, virker i {}. Trekk tilbake med /invitasjon trekk {}",
                i.id,
                i.uses_left,
                short_time(i.minutes_left),
                i.id
            ));
        }
        if !self.pinned.is_empty() {
            out.push(format!(
                "Festede meldinger: {} (/festet)",
                self.pinned.len()
            ));
        }
        if let Some(code) = &self.new_code {
            out.push(format!(
                "Ny invitasjonskode: {code}  Den vises bare nå. Den som får den, skriver /kode {code}"
            ));
        }
        out
    }
}

/// Meldingen det svares på.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub id: u64,
    pub name: String,
    /// Begynnelsen av teksten.
    pub text: String,
}

/// Alle som har reagert med samme emoji.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reaction {
    /// En emoji, eller `:navn:` for en egen.
    pub emoji: String,
    pub names: Vec<String>,
    /// De av `names` som brukte superreaksjon (animert).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supers: Vec<String>,
}

/// En fil i en melding. Hentes med `id`, se [`crate::files`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub name: String,
    pub size: u64,
}

/// Det en melding har utenom tekst og avsender. Gamle meldinger har ingenting av det.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extra {
    /// Unik på serveren. 0 = kan ikke svares på, redigeres eller reageres på.
    #[serde(default, skip_serializing_if = "is_default")]
    pub id: u64,
    /// Skrevet av en innlogget bruker, så navnet ikke kan overtas av andre.
    #[serde(default, skip_serializing_if = "is_default")]
    pub account: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub edited: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Quote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<Attachment>,
    /// Avsenderens egen merkelapp på meldingen (`/kvittering`), så den kjenner
    /// igjen sin egen og serveren kan se om den er sendt før. 0 = ingen.
    #[serde(default, skip_serializing_if = "is_default")]
    pub nonce: u64,
}

/// Noe brukerne har lastet opp til alle: emoji, klistremerke eller lyd.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    /// En av [`ASSET_KINDS`].
    pub kind: String,
    pub name: String,
    /// Fil-id.
    pub file: String,
    pub by: String,
}

pub const ASSET_KINDS: [&str; 3] = ["emoji", "klistremerke", "lyd"];

/// Linjeskift i en melding. Protokollen er linjebasert, så klienten sender dette tegnet.
pub const NEWLINE: char = '\u{2028}';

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

/// Et rom med meldinger du ikke har lest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomUnread {
    pub room: String,
    /// Alt etter denne id-en (mikrosekunder siden 1970) er nytt.
    pub since: u64,
    /// Hvor mange av de nye som nevner deg.
    #[serde(default)]
    pub mentions: u32,
}

/// En som deler skjermen sin i rommet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sharer {
    pub name: String,
    pub color: String,
    /// Hvor mange som ser på akkurat nå.
    pub viewers: usize,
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
        #[serde(default, flatten)]
        extra: Extra,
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
        #[serde(default, flatten)]
        extra: Extra,
    },
    /// En melding er endret (redigert, reagert på, festet): hele meldingen på nytt.
    Update {
        event: Box<Event>,
    },
    Deleted {
        id: u64,
    },
    /// Eldre meldinger i rommet, svar på `/eldre`. `more` = det finnes flere.
    Older {
        events: Vec<Event>,
        more: bool,
    },
    /// Svar på `/rominfo` og `/invitasjon`.
    RoomDetails(Box<RoomDetails>),
    /// Svar på `/søk` og `/festet`.
    Found {
        title: String,
        events: Vec<Event>,
    },
    /// Emojier, klistremerker og lyder alle kan bruke.
    Assets {
        list: Vec<Asset>,
    },
    /// Noen spilte en lyd fra lydtavla i talekanalen.
    Board {
        from: String,
        name: String,
        file: String,
    },
    /// Klar til å ta imot filen: koble til på nytt og send den med `ticket`.
    Ticket {
        ticket: String,
        /// Det klienten kalte opplastingen.
        tag: String,
    },
    /// Serveren avslutter økten. `reason` vises til brukeren.
    Kicked {
        reason: String,
        /// Du kan koble til igjen med en gang (du ble bare tatt ut av et rom).
        #[serde(default)]
        again: bool,
    },
    /// Hvem du har blokkert.
    Blocked {
        names: Vec<String>,
    },
    System {
        text: String,
        ts: i64,
    },
    /// Noen skrev i et annet rom du har tilgang til. Bare hvor og om det gjelder
    /// deg, aldri innholdet. Sendes til innloggede som har bedt om det med `/uleste`.
    Activity {
        room: String,
        id: u64,
        #[serde(default)]
        mention: bool,
    },
    /// Svar på `/uleste`: rommene med noe nytt siden du sist var der.
    Unread {
        rooms: Vec<RoomUnread>,
    },
    /// Svar på `/kvittering` uten noe mer: serveren kan bekrefte meldinger.
    Receipts,
    /// Svar på en melding sendt med `/kvittering <id> …`. Uten `error` er den
    /// tatt imot; med `error` ble den ikke sendt.
    Receipt {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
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
        /// Viser at du har logget inn herfra før, så andres feil passord ikke
        /// stenger deg ute. Sendes med `/enhet` før `/logginn`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
        /// Kan slette andres meldinger og utestenge.
        #[serde(default, skip_serializing_if = "is_default")]
        admin: bool,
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
    /// Hvem som er med i talekanalen i et rom: det du står i, eller det du
    /// snakker i. Sendes når noen blir med eller går.
    Voice {
        /// Tomt fra eldre servere: da gjelder det rommet du står i.
        #[serde(default)]
        room: String,
        members: Vec<Profile>,
    },
    /// Serveren har tatt deg ut av talekanalen i `room`. Går bare til klienter
    /// som har sendt `/talefast`.
    VoiceEnded {
        room: String,
    },
    /// 20 ms lyd fra en som snakker, kodet med [`crate::voice`] og base64.
    /// Går bare til dem som er med i talekanalen.
    Audio {
        from: String,
        data: String,
    },
    /// Hvem som deler skjermen sin i rommet ditt, og hvor mange som ser på.
    Screens {
        sharers: Vec<Sharer>,
    },
    /// En bit av skjermen til en du ser på: JPEG i base64, se [`crate::screen`].
    /// `w` og `h` er hele skjermens størrelse, `x` og `y` hjørnet til biten.
    Screen {
        from: String,
        w: u16,
        h: u16,
        x: u16,
        y: u16,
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

impl Event {
    /// Det en melding har utenom teksten, hvis dette er en melding.
    pub fn extra(&self) -> Option<&Extra> {
        match self {
            Event::Chat { extra, .. } | Event::Private { extra, .. } => Some(extra),
            _ => None,
        }
    }

    pub fn extra_mut(&mut self) -> Option<&mut Extra> {
        match self {
            Event::Chat { extra, .. } | Event::Private { extra, .. } => Some(extra),
            _ => None,
        }
    }

    /// Avsender og tekst i en melding.
    pub fn message(&self) -> Option<(&Profile, &str)> {
        match self {
            Event::Chat { from, text, .. } | Event::Private { from, text, .. } => {
                Some((from, text))
            }
            _ => None,
        }
    }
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
