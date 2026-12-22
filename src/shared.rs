//! Det alle deler: hvem som eier rommene, og emojier, klistremerker og lyder
//! brukerne har lastet opp. Lagres som én JSON-fil.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::protocol::Asset;

pub const MAX_TOPIC: usize = 120;
pub const MAX_ASSETS: usize = 600;
pub const MAX_ASSETS_EACH: usize = 60;
pub const MAX_ROOMS_EACH: usize = 20;
/// Så mange invitasjonskoder kan et rom ha ute samtidig.
pub const MAX_INVITES: usize = 10;

/// Største fil per slag i [`crate::protocol::ASSET_KINDS`].
pub fn max_size(kind: &str) -> u64 {
    match kind {
        "emoji" => 512 * 1024,
        "klistremerke" => 1024 * 1024,
        _ => 1536 * 1024,
    }
}

/// Et rom laget av en innlogget bruker. Slike rom blir stående når de er tomme.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RoomMeta {
    /// Kontoen som eier rommet (små bokstaver).
    pub owner: String,
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub private: bool,
    /// Kontoer som slipper inn i et privat rom (små bokstaver). Eieren er alltid med.
    #[serde(default)]
    pub members: BTreeSet<String>,
    /// Kontoer eieren har gjort til moderator (små bokstaver).
    #[serde(default)]
    pub moderators: BTreeSet<String>,
    /// Kontoer som ikke får skrive i rommet, og til når (sekunder siden 1970).
    #[serde(default)]
    pub muted: BTreeMap<String, i64>,
    /// Tatt ut av rommet. Slipper ikke inn igjen med en invitasjonskode.
    #[serde(default)]
    pub removed: BTreeSet<String>,
    #[serde(default)]
    pub invites: Vec<Invite>,
    /// Siste nummer gitt til en kode. Brukes aldri om igjen, så et gammelt
    /// vindu ikke kan trekke tilbake feil kode.
    #[serde(default)]
    pub last_invite: u32,
}

/// En invitasjonskode. Selve koden lagres aldri, bare et avtrykk av den.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Invite {
    /// Nummeret eieren bruker for å trekke den tilbake.
    pub id: u32,
    /// SHA-256 av koden.
    pub hash: String,
    /// Sekunder siden 1970.
    pub expires: i64,
    pub uses_left: u32,
}

impl Invite {
    pub fn alive(&self, now: i64) -> bool {
        self.uses_left > 0 && self.expires > now
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Shared {
    #[serde(default)]
    pub rooms: BTreeMap<String, RoomMeta>,
    #[serde(default)]
    pub assets: Vec<Asset>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Shared {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let mut s: Self = match std::fs::read_to_string(path) {
            Ok(json) => serde_json::from_str(&json)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.into()),
        };
        s.path = Some(path.to_path_buf());
        Ok(s)
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let tmp = path.with_extension("tmp");
        let result = serde_json::to_string_pretty(self)
            .map_err(anyhow::Error::from)
            .and_then(|json| Ok(std::fs::write(&tmp, json)?))
            .map(|()| crate::accounts::only_owner(&tmp))
            .and_then(|()| Ok(std::fs::rename(&tmp, path)?));
        if let Err(e) = result {
            eprintln!("[!] kunne ikke lagre {}: {e}", path.display());
        }
    }

    /// Ber operativsystemet skrive filen til disken.
    pub(crate) fn sync(&self) {
        if let Some(path) = &self.path {
            crate::accounts::sync_file(path);
        }
    }

    /// Får kontoen (små bokstaver, `None` for gjester) være i rommet?
    pub fn may_enter(&self, room: &str, account: Option<&str>) -> bool {
        match self.rooms.get(room) {
            Some(r) if r.private => account.is_some_and(|a| r.owner == a || r.members.contains(a)),
            _ => true,
        }
    }

    pub fn asset(&self, kind: &str, name: &str) -> Option<&Asset> {
        self.assets
            .iter()
            .find(|a| a.kind == kind && a.name.eq_ignore_ascii_case(name))
    }
}
