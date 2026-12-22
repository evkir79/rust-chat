//! rust-chat: en asynkron chat-server bygget på tokio.
//!
//! Alle klienter, både `nc` og terminalklienten, kobler seg til den samme
//! [`Hub`]-en. Den har rom, privatmeldinger, historikk, spill, et felles
//! tegnebrett og (hvis den er slått på) en Claude-bot.

pub mod accounts;
pub mod backup;
pub mod bot;
pub mod commands;
pub mod config;
pub mod e2e;
pub mod files;
pub mod games;
mod history;
pub mod hub;
mod limits;
pub mod net;
pub mod protocol;
pub mod quic;
pub mod screen;
mod session;
pub mod shared;
pub mod tcp;
pub mod update;
pub mod voice;

pub use hub::{Client, Hub};

pub use limits::{MAX_CONNECTIONS, MAX_PER_ADDRESS};

static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Skrur av loggen over til- og frakoblinger (brukes av lasttesten).
pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, std::sync::atomic::Ordering::Relaxed);
}

/// Skriver en logglinje, med mindre loggen er skrudd av.
pub(crate) fn log(line: std::fmt::Arguments) {
    if !QUIET.load(std::sync::atomic::Ordering::Relaxed) {
        println!("{line}");
    }
}
pub use protocol::{Event, Profile};

pub const MAX_NAME_LEN: usize = 16;

/// Fargene man kan velge med `/farge`.
pub const COLORS: [(&str, [u8; 3]); 8] = [
    ("rød", [239, 83, 80]),
    ("oransje", [247, 118, 72]),
    ("gul", [255, 213, 79]),
    ("grønn", [129, 199, 132]),
    ("cyan", [77, 208, 225]),
    ("blå", [100, 149, 247]),
    ("lilla", [170, 130, 230]),
    ("rosa", [240, 98, 146]),
];

/// Logoen i «ANSI Shadow»-stil: fylte blokker med strekskygge.
pub const LOGO: [&str; 6] = [
    "██████╗ ██╗   ██╗███████╗████████╗     ██████╗██╗  ██╗ █████╗ ████████╗",
    "██╔══██╗██║   ██║██╔════╝╚══██╔══╝    ██╔════╝██║  ██║██╔══██╗╚══██╔══╝",
    "██████╔╝██║   ██║███████╗   ██║       ██║     ███████║███████║   ██║   ",
    "██╔══██╗██║   ██║╚════██║   ██║       ██║     ██╔══██║██╔══██║   ██║   ",
    "██║  ██║╚██████╔╝███████║   ██║       ╚██████╗██║  ██║██║  ██║   ██║   ",
    "╚═╝  ╚═╝ ╚═════╝ ╚══════╝   ╚═╝        ╚═════╝╚═╝  ╚═╝╚═╝  ╚═╝   ╚═╝   ",
];

/// RGB-verdien til en farge fra [`COLORS`], hvis navnet finnes.
pub fn color_rgb(name: &str) -> Option<[u8; 3]> {
    COLORS.iter().find(|(n, _)| *n == name).map(|(_, rgb)| *rgb)
}

pub fn color_names() -> String {
    COLORS.map(|(n, _)| n).join(", ")
}

/// Sjekker at et brukernavn er lovlig: 1–16 tegn, bokstaver, tall, `-` og `_`.
pub fn validate_name(name: &str) -> Result<(), String> {
    let len = name.chars().count();
    let ok_chars = name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    if (1..=MAX_NAME_LEN).contains(&len) && ok_chars {
        Ok(())
    } else {
        Err(format!(
            "Navnet må være 1–{MAX_NAME_LEN} tegn: bokstaver, tall, - og _."
        ))
    }
}

/// Fargens nummer på tegnebrettet: 1–8, eller 1 hvis fargen er ukjent.
pub fn color_index(name: &str) -> u8 {
    COLORS
        .iter()
        .position(|(n, _)| *n == name)
        .map_or(1, |i| i as u8 + 1)
}

/// Sjekker et romnavn og gjør det om til normal form: små bokstaver, uten `#`.
pub fn validate_room(name: &str) -> Result<String, String> {
    let name = name.trim().trim_start_matches('#').to_lowercase();
    let ok = (1..=MAX_NAME_LEN).contains(&name.chars().count())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    if ok {
        Ok(name)
    } else {
        Err(format!(
            "Romnavnet må være 1–{MAX_NAME_LEN} tegn: bokstaver, tall, - og _."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_rules() {
        assert!(validate_name("even").is_ok());
        assert!(validate_name("Bjørn_2").is_ok());
        assert!(validate_name("").is_err());
        assert!(validate_name("har mellomrom").is_err());
        assert!(validate_name("a:b").is_err());
        assert!(validate_name("x".repeat(17).as_str()).is_err());
    }

    #[test]
    fn logo_lines_have_equal_width() {
        let w = LOGO[0].chars().count();
        assert!(LOGO.iter().all(|l| l.chars().count() == w));
    }

    #[test]
    fn room_rules() {
        assert_eq!(validate_room("#Spill").unwrap(), "spill");
        assert_eq!(validate_room("lobby").unwrap(), "lobby");
        assert!(validate_room("").is_err());
        assert!(validate_room("to ord").is_err());
    }
}
