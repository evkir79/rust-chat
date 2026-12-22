//! Ser etter en nyere versjon på GitHub. Laster ikke ned noe selv: appen viser en
//! knapp, og nettleseren henter filen.

use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::Value;

const LATEST: &str = "https://api.github.com/repos/evkir79/rust-chat/releases/latest";
/// Lenker utenfor prosjektets egne versjoner åpnes aldri.
const TRUSTED: &str = "https://github.com/evkir79/rust-chat/releases/";

/// Skrivebordsappen for systemet vi kjører på. `None`: det bygges ingen.
pub const APP_FILE: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("Rust-Chat-macos-arm64.zip")
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Some("rust-chat-app-windows-x64.exe")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("rust-chat-app-linux-x64")
} else {
    None
};

/// Terminalklienten for systemet vi kjører på. `None`: det bygges ingen.
pub const CLIENT_FILE: Option<&str> = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("rust-chat-client-macos-arm64")
} else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
    Some("rust-chat-client-windows-x64.exe")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("rust-chat-client-linux-x64")
} else {
    None
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    /// Uten `v`, f.eks. `0.8.0`.
    pub version: String,
    pub download: String,
    /// Siden som forteller hva som er nytt.
    pub page: String,
}

fn parse(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let v = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(v)
}

/// Leser svaret fra GitHub. `None` hvis vi har nyeste versjon, eller hvis filen for
/// dette systemet ikke er lagt ut ennå (den bygges en stund etter at versjonen lages).
fn newer(release: &Value, current: &str, file: &str) -> Option<Update> {
    let tag = parse(release["tag_name"].as_str()?)?;
    if tag <= parse(current)? {
        return None;
    }
    let asset = release["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == file && a["state"] == "uploaded")?;
    let trusted = |v: &Value| {
        v.as_str()
            .filter(|u| u.starts_with(TRUSTED))
            .map(String::from)
    };
    Some(Update {
        version: tag.map(|n| n.to_string()).join("."),
        download: trusted(&asset["browser_download_url"])?,
        page: trusted(&release["html_url"])?,
    })
}

/// Finnes det en nyere skrivebordsapp?
pub async fn check(current: &str) -> anyhow::Result<Option<Update>> {
    check_file(current, APP_FILE).await
}

/// Finnes det en nyere terminalklient?
pub async fn check_client(current: &str) -> anyhow::Result<Option<Update>> {
    check_file(current, CLIENT_FILE).await
}

async fn check_file(current: &str, file: Option<&str>) -> anyhow::Result<Option<Update>> {
    let Some(file) = file else {
        return Ok(None);
    };
    let _ = (*crate::quic::provider()).clone().install_default();
    let resp = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("rust-chat-app")
        .build()?
        .get(LATEST)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .context("fikk ikke kontakt med GitHub")?;
    if !resp.status().is_success() {
        bail!("GitHub svarte {}", resp.status().as_u16());
    }
    let release: Value = resp.json().await.context("ugyldig svar fra GitHub")?;
    Ok(newer(&release, current, file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, url: &str) -> Value {
        json!({
            "tag_name": tag,
            "html_url": format!("{TRUSTED}tag/{tag}"),
            "assets": [{"name": "app", "state": "uploaded", "browser_download_url": url}],
        })
    }

    #[test]
    fn only_newer_versions_with_a_ready_file() {
        let url = format!("{TRUSTED}download/v0.10.0/app");
        let r = release("v0.10.0", &url);
        let u = newer(&r, "0.9.3", "app").unwrap();
        assert_eq!((u.version.as_str(), &u.download), ("0.10.0", &url));
        assert_eq!(newer(&r, "0.10.0", "app"), None);
        assert_eq!(newer(&r, "0.11.0", "app"), None);
        assert_eq!(newer(&r, "0.9.3", "ikke-ferdig"), None);
        assert_eq!(newer(&release("nightly", &url), "0.9.3", "app"), None);
        // En lenke til et annet sted godtas ikke.
        let bad = release("v0.10.0", "https://example.com/app");
        assert_eq!(newer(&bad, "0.9.3", "app"), None);
        assert_eq!(
            newer(&json!({"message": "Not Found"}), "0.9.3", "app"),
            None
        );
    }
}
