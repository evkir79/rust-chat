//! Faste brukerkontoer og lagrede direktemeldinger (DM-er).
//!
//! - Passord lagres aldri, bare som argon2id-hash.
//! - Ved innlogging får klienten en tilfeldig *innloggingsnøkkel* (token), som den
//!   husker for å logge inn automatisk neste gang. Serveren lagrer bare SHA-256 av
//!   nøkkelen, så en lekket brukerfil gir ingen tilgang.
//! - DM-er mellom to kontoer lagres som JSON-linjer, så de overlever omstart og
//!   kan leveres til noen som ikke var pålogget.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::protocol::Conversation;

pub const MIN_PASSWORD: usize = 6;
pub const MAX_PASSWORD: usize = 128;
/// Så mange DM-er sendes når du åpner en samtale.
const DM_PAGE: usize = 200;

/// Lager en argon2id-hash av passordet. Tar bevisst litt tid (titalls millisekunder),
/// så den bør kalles uten at noen lås holdes.
pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let hash = Argon2::default()
        .hash_password(password.as_bytes())
        .map_err(|e| anyhow::anyhow!("kunne ikke hashe passordet: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    /// Navnet slik brukeren skrev det (store og små bokstaver beholdes).
    pub name: String,
    pub hash: String,
    pub color: String,
    /// SHA-256 av gyldige innloggingsnøkler.
    #[serde(default)]
    tokens: Vec<String>,
    /// Offentlig nøkkel for ende-til-ende-kryptering, så andre kan sende
    /// krypterte meldinger selv når du ikke er pålogget.
    #[serde(default)]
    pub key: Option<String>,
    /// Tidspunktet du sist leste samtalen med hver person.
    #[serde(default)]
    last_read: BTreeMap<String, i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDm {
    pub from: String,
    pub from_color: String,
    pub to: String,
    pub text: String,
    pub ts: i64,
}

#[derive(Default)]
pub struct Accounts {
    users_path: Option<PathBuf>,
    dm_file: Option<File>,
    /// Kontoer etter navn med små bokstaver.
    users: BTreeMap<String, Account>,
    dms: Vec<StoredDm>,
}

fn key(name: &str) -> String {
    name.to_lowercase()
}

impl Accounts {
    /// Kontoer som bare finnes i minnet (tester).
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Leser kontoer og DM-er fra disk, eller starter tomt.
    pub fn open(users_path: &Path, dm_path: &Path) -> anyhow::Result<Self> {
        let users = match std::fs::read_to_string(users_path) {
            Ok(json) => serde_json::from_str(&json)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(e.into()),
        };
        let mut dms = Vec::new();
        if let Ok(f) = File::open(dm_path) {
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                if let Ok(dm) = serde_json::from_str::<StoredDm>(&line) {
                    dms.push(dm);
                }
            }
        }
        let dm_file = OpenOptions::new().create(true).append(true).open(dm_path)?;
        Ok(Self {
            users_path: Some(users_path.to_path_buf()),
            dm_file: Some(dm_file),
            users,
            dms,
        })
    }

    pub fn len(&self) -> usize {
        self.users.len()
    }

    pub fn is_empty(&self) -> bool {
        self.users.is_empty()
    }

    /// Skriver kontoene til disk. Skrives først til en midlertidig fil og flyttes,
    /// så filen aldri blir halvskrevet om serveren stopper midt i.
    fn save(&self) {
        let Some(path) = &self.users_path else { return };
        let tmp = path.with_extension("tmp");
        let result = serde_json::to_string_pretty(&self.users)
            .map_err(anyhow::Error::from)
            .and_then(|json| Ok(std::fs::write(&tmp, json)?))
            .and_then(|()| Ok(std::fs::rename(&tmp, path)?));
        if let Err(e) = result {
            eprintln!("[!] kunne ikke lagre kontoer: {e}");
        }
    }

    pub fn get(&self, name: &str) -> Option<&Account> {
        self.users.get(&key(name))
    }

    pub fn exists(&self, name: &str) -> bool {
        self.users.contains_key(&key(name))
    }

    /// Lager kontoen og gir tilbake en innloggingsnøkkel.
    pub fn register(&mut self, name: &str, hash: String, color: &str) -> String {
        self.users.insert(
            key(name),
            Account {
                name: name.into(),
                hash,
                color: color.into(),
                tokens: Vec::new(),
                key: None,
                last_read: BTreeMap::new(),
            },
        );
        self.new_token(name)
    }

    /// Lager en ny innloggingsnøkkel. Hver konto har høyst 10 (eldste kastes).
    pub fn new_token(&mut self, name: &str) -> String {
        let token: String = rand::random::<[u8; 32]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if let Some(a) = self.users.get_mut(&key(name)) {
            a.tokens.push(token_hash(&token));
            if a.tokens.len() > 10 {
                a.tokens.remove(0);
            }
        }
        self.save();
        token
    }

    /// Kontoen en innloggingsnøkkel hører til.
    pub fn by_token(&self, token: &str) -> Option<&Account> {
        let h = token_hash(token);
        self.users.values().find(|a| a.tokens.contains(&h))
    }

    pub fn remove_token(&mut self, name: &str, token: &str) {
        let h = token_hash(token);
        if let Some(a) = self.users.get_mut(&key(name)) {
            a.tokens.retain(|t| *t != h);
        }
        self.save();
    }

    pub fn set_color(&mut self, name: &str, color: &str) {
        if let Some(a) = self.users.get_mut(&key(name)) {
            a.color = color.into();
            self.save();
        }
    }

    pub fn set_key(&mut self, name: &str, pubkey: &str) {
        if let Some(a) = self.users.get_mut(&key(name))
            && a.key.as_deref() != Some(pubkey)
        {
            a.key = Some(pubkey.into());
            self.save();
        }
    }

    pub fn add_dm(&mut self, dm: StoredDm) {
        if let Some(f) = &mut self.dm_file
            && let Ok(json) = serde_json::to_string(&dm)
        {
            let _ = writeln!(f, "{json}");
        }
        self.dms.push(dm);
    }

    fn between<'a>(&'a self, a: &'a str, b: &'a str) -> impl Iterator<Item = &'a StoredDm> {
        let (a, b) = (key(a), key(b));
        self.dms.iter().filter(move |d| {
            let (f, t) = (key(&d.from), key(&d.to));
            (f == a && t == b) || (f == b && t == a)
        })
    }

    /// De siste meldingene mellom to kontoer, eldste først.
    pub fn conversation(&self, a: &str, b: &str) -> Vec<StoredDm> {
        let all: Vec<&StoredDm> = self.between(a, b).collect();
        all[all.len().saturating_sub(DM_PAGE)..]
            .iter()
            .map(|d| (*d).clone())
            .collect()
    }

    pub fn mark_read(&mut self, me: &str, peer: &str, ts: i64) {
        if let Some(a) = self.users.get_mut(&key(me)) {
            a.last_read.insert(key(peer), ts);
            self.save();
        }
    }

    /// Alle samtalene til `me`, nyeste først, med antall uleste.
    pub fn conversations(&self, me: &str) -> Vec<Conversation> {
        let me_key = key(me);
        let last_read = self.users.get(&me_key).map(|a| &a.last_read);
        let mut map: BTreeMap<String, Conversation> = BTreeMap::new();
        for d in &self.dms {
            let (peer, incoming) = if key(&d.to) == me_key {
                (&d.from, true)
            } else if key(&d.from) == me_key {
                (&d.to, false)
            } else {
                continue;
            };
            let read_until = last_read
                .and_then(|r| r.get(&key(peer)))
                .copied()
                .unwrap_or(0);
            let name = self.get(peer).map_or(peer.clone(), |a| a.name.clone());
            let c = map.entry(key(peer)).or_insert(Conversation {
                name,
                unread: 0,
                last: 0,
            });
            c.last = c.last.max(d.ts);
            if incoming && d.ts > read_until {
                c.unread += 1;
            }
        }
        let mut list: Vec<Conversation> = map.into_values().collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.last));
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_and_tokens() {
        let hash = hash_password("hemmelig1").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("hemmelig1", &hash));
        assert!(!verify_password("feil", &hash));

        let mut acc = Accounts::in_memory();
        let token = acc.register("Even", hash, "blå");
        assert!(acc.exists("even"));
        assert_eq!(acc.by_token(&token).unwrap().name, "Even");
        acc.remove_token("even", &token);
        assert!(acc.by_token(&token).is_none());
    }

    #[test]
    fn dms_and_unread() {
        let mut acc = Accounts::in_memory();
        acc.register("even", String::new(), "blå");
        acc.register("kari", String::new(), "rosa");
        for (from, to, ts) in [
            ("kari", "even", 10),
            ("kari", "even", 20),
            ("even", "kari", 30),
        ] {
            acc.add_dm(StoredDm {
                from: from.into(),
                from_color: "blå".into(),
                to: to.into(),
                text: "hei".into(),
                ts,
            });
        }
        assert_eq!(acc.conversation("even", "KARI").len(), 3);
        let c = &acc.conversations("even")[0];
        assert_eq!((c.name.as_str(), c.unread, c.last), ("kari", 2, 30));
        acc.mark_read("even", "kari", 30);
        assert_eq!(acc.conversations("even")[0].unread, 0);
        // Kari har lest sine egne; evens melding er ulest for henne.
        assert_eq!(acc.conversations("kari")[0].unread, 1);
    }
}
