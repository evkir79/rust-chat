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
