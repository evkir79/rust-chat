//! Det klienten husker mellom gangene: innloggingsnøkler per server og
//! krypteringsnøkkelen. Ligger i `~/.config/rust-chat/` (Windows: `%APPDATA%\rust-chat\`).
//! Passord lagres aldri.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::e2e::Identity;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;

fn dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(base.join("rust-chat"))
}

/// En fil i mappa der klienten husker ting (til vindusplasseringen i appen).
pub fn file(name: &str) -> Option<PathBuf> {
    Some(dir()?.join(name))
}

/// Skriver en fil som bare du kan lese (på Mac og Linux).
fn write_private(path: &PathBuf, contents: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, contents)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Skriver `name` i innstillingsmappa så bare du kan lese den, og bytter ut den
/// gamle i ett steg, så et avbrudd aldri etterlater en halv fil.
pub fn save_private(name: &str, contents: &str) -> std::io::Result<()> {
    let Some(path) = file(name) else {
        return Ok(());
    };
    let tmp = path.with_extension("tmp");
    write_private(&tmp, contents)?;
    std::fs::rename(&tmp, &path)
}

fn tokens_path() -> Option<PathBuf> {
    Some(dir()?.join("innlogging.json"))
}

fn read_tokens() -> BTreeMap<String, String> {
    tokens_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Innloggingsnøkkelen for denne serveren, hvis vi har en.
pub fn token(server: &str) -> Option<String> {
    read_tokens().remove(server)
}

/// Husker (eller glemmer, med `None`) innloggingsnøkkelen for serveren.
pub fn set_token(server: &str, token: Option<&str>) {
    let Some(path) = tokens_path() else { return };
    let mut all = read_tokens();
    match token {
        Some(t) => all.insert(server.to_string(), t.to_string()),
        None => all.remove(server),
    };
    if let Ok(json) = serde_json::to_string_pretty(&all) {
        let _ = write_private(&path, &json);
    }
}

/// Krypteringsnøkkelen, lagret første gang så den er den samme neste gang.
pub fn identity() -> Identity {
    let Some(path) = dir().map(|d| d.join("nøkkel")) else {
        return Identity::new();
    };
    let saved = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| STANDARD.decode(s.trim()).ok())
        .and_then(|b| <[u8; 32]>::try_from(b).ok());
    match saved {
        Some(secret) => Identity::from_secret(secret),
        None => {
            let id = Identity::new();
            let _ = write_private(&path, &STANDARD.encode(id.secret()));
            id
        }
    }
}

/// Enhetsnøkkelen for kontoen på serveren, se `/enhet`.
pub fn device(server: &str, account: &str) -> Option<String> {
    read_map("enheter.json").remove(&format!("{server} {}", account.to_lowercase()))
}

pub fn set_device(server: &str, account: &str, device: &str) {
    let Some(path) = dir().map(|d| d.join("enheter.json")) else {
        return;
    };
    let mut all = read_map("enheter.json");
    all.insert(
        format!("{server} {}", account.to_lowercase()),
        device.to_string(),
    );
    if let Ok(json) = serde_json::to_string_pretty(&all) {
        let _ = write_private(&path, &json);
    }
}

fn read_map(file: &str) -> BTreeMap<String, String> {
    dir()
        .and_then(|d| std::fs::read_to_string(d.join(file)).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn last_server_path() -> Option<PathBuf> {
    Some(dir()?.join("siste-server.txt"))
}

/// Serveren appen sist koblet til.
pub fn last_server() -> Option<String> {
    let s = std::fs::read_to_string(last_server_path()?).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

pub fn set_last_server(server: &str) {
    if let Some(path) = last_server_path() {
        let _ = write_private(&path, server);
    }
}

/// En enkel innstilling for appen (f.eks. fosforfarge), lagret som én fil.
pub fn setting(name: &str) -> Option<String> {
    let s = std::fs::read_to_string(dir()?.join(format!("{name}.txt"))).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

pub fn set_setting(name: &str, value: &str) {
    if let Some(d) = dir() {
        let _ = write_private(&d.join(format!("{name}.txt")), value);
    }
}

fn known_servers_path() -> Option<PathBuf> {
    Some(dir()?.join("kjente-servere.json"))
}

fn read_known_servers() -> BTreeMap<String, String> {
    known_servers_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Fingeravtrykket vi har festet for denne serveren, hvis vi har et.
pub fn known_server(addr: &str) -> Option<String> {
    read_known_servers().remove(addr)
}

/// Fester (eller glemmer, med `None`) fingeravtrykket for serveren.
pub fn set_known_server(addr: &str, fingerprint: Option<&str>) {
    let Some(path) = known_servers_path() else {
        return;
    };
    let mut all = read_known_servers();
    match fingerprint {
        Some(f) => all.insert(addr.to_string(), f.to_string()),
        None => all.remove(addr),
    };
    if let Ok(json) = serde_json::to_string_pretty(&all) {
        let _ = write_private(&path, &json);
    }
}
