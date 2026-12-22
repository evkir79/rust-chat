//! Faste brukerkontoer og lagrede direktemeldinger (DM-er).
//!
//! - Passord lagres aldri, bare som argon2id-hash.
//! - Ved innlogging får klienten en tilfeldig *innloggingsnøkkel* (token), som den
//!   husker for å logge inn automatisk neste gang. Serveren lagrer bare SHA-256 av
//!   nøkkelen, så en lekket brukerfil gir ingen tilgang.
//! - DM-er mellom to kontoer lagres som JSON-linjer, så de overlever omstart og
//!   kan leveres til noen som ikke var pålogget.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::runtime::{Handle, RuntimeFlavor};

use crate::protocol::{Card, Conversation, Event, Extra, Profile};

pub const MIN_PASSWORD: usize = 6;
pub const MAX_PASSWORD: usize = 128;
/// Så mange DM-er sendes når du åpner en samtale.
const DM_PAGE: usize = 200;

/// Kjører argon2 uten å stanse resten av chatten. `block_in_place` flytter de
/// andre oppgavene til en annen tråd mens denne regner. Hver utregning bruker
/// 19 MB, så bare noen få får regne samtidig.
fn heavy<T>(work: impl FnOnce() -> T) -> T {
    static BUSY: Mutex<usize> = Mutex::new(0);
    static FREE: Condvar = Condvar::new();
    let run = || {
        let max = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        let mut busy = FREE
            .wait_while(busy, |n| *n >= max)
            .unwrap_or_else(|e| e.into_inner());
        *busy += 1;
        drop(busy);
        let result = work();
        *BUSY.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        FREE.notify_one();
        result
    };
    match Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(run),
        _ => run(),
    }
}

/// Lager en argon2id-hash av passordet. Tar bevisst litt tid (titalls millisekunder),
/// så den bør kalles uten at noen lås holdes.
pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let hash = heavy(|| Argon2::default().hash_password(password.as_bytes()))
        .map_err(|e| anyhow::anyhow!("kunne ikke hashe passordet: {e}"))?;
    Ok(hash.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| {
        heavy(|| {
            Argon2::default()
                .verify_password(password.as_bytes(), &h)
                .is_ok()
        })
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
    /// Meldings-id-en du sist hadde lest til, per rom.
    #[serde(default)]
    rooms_read: BTreeMap<String, u64>,
    /// Rom uten eget merke regnes som leste fram til hit. 0 = har aldri spurt om uleste.
    #[serde(default)]
    rooms_since: u64,
    /// Profilkortet brukeren har designet.
    #[serde(default)]
    pub card: Card,
    /// Venner (navn med små bokstaver).
    #[serde(default)]
    friends: BTreeSet<String>,
    /// Hvem som har spurt om å bli venn (navn med små bokstaver).
    #[serde(default)]
    requests: BTreeSet<String>,
    /// Hvem brukeren har blokkert (navn med små bokstaver).
    #[serde(default)]
    pub blocked: BTreeSet<String>,
    /// SHA-256 av nøkler for enheter som har logget inn før.
    #[serde(default)]
    devices: Vec<String>,
    /// Utestengt av en administrator.
    #[serde(default)]
    pub banned: bool,
    /// Kan ikke skrive før dette tidspunktet.
    #[serde(default)]
    pub muted_until: i64,
}

/// Hva som skjedde da noen trykket «legg til venn».
#[derive(Debug, PartialEq, Eq)]
pub enum Befriend {
    /// En forespørsel er sendt.
    Requested,
    /// Den andre hadde allerede spurt, så nå er dere venner.
    Accepted,
    AlreadyFriends,
    AlreadyRequested,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDm {
    pub from: String,
    pub from_color: String,
    pub to: String,
    pub text: String,
    pub ts: i64,
    #[serde(default, flatten)]
    pub extra: Extra,
    /// Meldingen med denne id-en er slettet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

impl StoredDm {
    pub fn event(self) -> Event {
        Event::Private {
            from: Profile {
                name: self.from,
                color: self.from_color,
            },
            to: self.to,
            text: self.text,
            ts: self.ts,
            extra: self.extra,
        }
    }
}

#[derive(Default)]
pub struct Accounts {
    users_path: Option<PathBuf>,
    dm_file: Option<File>,
    /// Kontoer etter navn med små bokstaver.
    users: BTreeMap<String, Account>,
    dms: Vec<StoredDm>,
}

/// Passordhasher, innloggingsnøkler og DM-er skal bare eieren kunne lese.
pub(crate) fn only_owner(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Tvinger en ferdig skrevet fil ned på disken. Windows krever skrivetilgang.
pub(crate) fn sync_file(path: &Path) {
    if let Ok(f) = OpenOptions::new().write(true).open(path) {
        let _ = f.sync_all();
    }
}

/// Linjene i filen. Ugyldig UTF-8 erstattes, så én ødelagt linje ikke skjuler resten.
pub(crate) fn lossy_lines(f: File) -> impl Iterator<Item = String> {
    BufReader::new(f)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|l| String::from_utf8_lossy(&l).into_owned())
}

/// Erstatter DM-filen. Skrives først ved siden av, så den aldri blir halvskrevet.
fn rewrite_dms(path: &Path, dms: &[StoredDm]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = std::io::BufWriter::new(File::create(&tmp)?);
    only_owner(&tmp);
    for dm in dms {
        writeln!(f, "{}", serde_json::to_string(dm)?)?;
    }
    f.into_inner()?.sync_all()?;
    std::fs::rename(&tmp, path)?;
    Ok(())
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
        let mut dms: Vec<StoredDm> = Vec::new();
        let (mut lines, mut unknown) = (0, false);
        if let Ok(f) = File::open(dm_path) {
            let mut place: HashMap<u64, usize> = HashMap::new();
            for (n, line) in lossy_lines(f).enumerate() {
                lines += 1;
                let Ok(mut dm) = serde_json::from_str::<StoredDm>(&line) else {
                    unknown = true;
                    continue;
                };
                // Filen blir bare lengre, så linjenummeret gir samme id hver gang.
                if dm.extra.id == 0 {
                    dm.extra.id = dm.ts.max(0) as u64 * 1_000_000 + (n % 1_000_000) as u64;
                }
                match place.get(&dm.extra.id) {
                    Some(i) => dms[*i] = dm,
                    None => {
                        place.insert(dm.extra.id, dms.len());
                        dms.push(dm);
                    }
                }
            }
            dms.retain(|d| !d.deleted);
            // Id-ene stiger med tiden, og oppslag bruker at lista er sortert.
            dms.sort_by_key(|d| d.extra.id);
        }
        // Reaksjoner og redigeringer legger til linjer. Skriv filen på nytt når mye er
        // utdatert, men aldri hvis noe i den ikke lot seg lese: det skal ikke gå tapt.
        if lines > dms.len() + 1000 && !unknown {
            rewrite_dms(dm_path, &dms)?;
        }
        let dm_file = OpenOptions::new().create(true).append(true).open(dm_path)?;
        only_owner(dm_path);
        if users_path.exists() {
            only_owner(users_path);
        }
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
            .map(|()| only_owner(&tmp))
            .and_then(|()| Ok(std::fs::rename(&tmp, path)?));
        if let Err(e) = result {
            eprintln!("[!] kunne ikke lagre kontoer: {e}");
        }
    }

    /// Ber operativsystemet skrive kontoer og DM-er til disken.
    pub(crate) fn sync(&self) {
        if let Some(f) = &self.dm_file {
            let _ = f.sync_all();
        }
        if let Some(path) = &self.users_path {
            sync_file(path);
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
                rooms_read: BTreeMap::new(),
                rooms_since: 0,
                card: Card::default(),
                friends: BTreeSet::new(),
                requests: BTreeSet::new(),
                blocked: BTreeSet::new(),
                devices: Vec::new(),
                banned: false,
                muted_until: 0,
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

    /// Endrer profilkortet og lagrer.
    pub fn edit_card(&mut self, name: &str, edit: impl FnOnce(&mut Card)) -> Option<Card> {
        let a = self.users.get_mut(&key(name))?;
        edit(&mut a.card);
        let card = a.card.clone();
        self.save();
        Some(card)
    }

    /// `me` vil bli venn med `other`. Begge må ha konto.
    pub fn befriend(&mut self, me: &str, other: &str) -> Befriend {
        let (me, other) = (key(me), key(other));
        let Some(mine) = self.users.get(&me) else {
            return Befriend::AlreadyRequested;
        };
        if mine.friends.contains(&other) {
            return Befriend::AlreadyFriends;
        }
        let result = if mine.requests.contains(&other) {
            for (a, b) in [(&me, &other), (&other, &me)] {
                if let Some(acc) = self.users.get_mut(a) {
                    acc.requests.remove(b);
                    acc.friends.insert(b.clone());
                }
            }
            Befriend::Accepted
        } else {
            let inserted = self
                .users
                .get_mut(&other)
                .is_some_and(|acc| acc.requests.insert(me.clone()));
            if !inserted {
                return Befriend::AlreadyRequested;
            }
            Befriend::Requested
        };
        self.save();
        result
    }

    /// Fjerner vennskap og forespørsler begge veier. Sann hvis noe ble fjernet.
    pub fn unfriend(&mut self, me: &str, other: &str) -> bool {
        let (me, other) = (key(me), key(other));
        let mut changed = false;
        for (a, b) in [(&me, &other), (&other, &me)] {
            if let Some(acc) = self.users.get_mut(a) {
                changed |= acc.friends.remove(b);
                changed |= acc.requests.remove(b);
            }
        }
        if changed {
            self.save();
        }
        changed
    }

    /// Vennene til `name` (små bokstaver).
    pub fn friends(&self, name: &str) -> Vec<String> {
        self.get(name)
            .map(|a| a.friends.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn are_friends(&self, a: &str, b: &str) -> bool {
        self.get(a).is_some_and(|acc| acc.friends.contains(&key(b)))
    }

    /// Forespørsler til `name`, som visningsnavn.
    pub fn incoming(&self, name: &str) -> Vec<String> {
        self.get(name)
            .map(|a| a.requests.iter().map(|r| self.display(r)).collect())
            .unwrap_or_default()
    }

    /// Forespørsler `name` har sendt, som visningsnavn.
    pub fn outgoing(&self, name: &str) -> Vec<String> {
        let me = key(name);
        self.users
            .values()
            .filter(|a| a.requests.contains(&me))
            .map(|a| a.name.clone())
            .collect()
    }

    /// Navnet slik brukeren skrev det.
    pub fn display(&self, name: &str) -> String {
        self.get(name)
            .map_or_else(|| name.to_string(), |a| a.name.clone())
    }

    fn write_dm(&mut self, dm: &StoredDm) {
        if let Some(f) = &mut self.dm_file
            && let Ok(json) = serde_json::to_string(dm)
        {
            let _ = writeln!(f, "{json}");
        }
    }

    pub fn add_dm(&mut self, dm: StoredDm) {
        self.write_dm(&dm);
        let at = self.dms.partition_point(|d| d.extra.id <= dm.extra.id);
        self.dms.insert(at, dm);
    }

    fn dm_place(&self, id: u64) -> Option<usize> {
        self.dms.binary_search_by_key(&id, |d| d.extra.id).ok()
    }

    pub fn dms(&self) -> &[StoredDm] {
        &self.dms
    }

    pub fn dm(&self, id: u64) -> Option<&StoredDm> {
        self.dm_place(id).map(|i| &self.dms[i])
    }

    /// Endrer en lagret DM og skriver den på nytt.
    pub fn edit_dm(&mut self, id: u64, edit: impl FnOnce(&mut StoredDm)) -> Option<StoredDm> {
        let i = self.dm_place(id)?;
        let d = &mut self.dms[i];
        edit(d);
        let d = d.clone();
        self.write_dm(&d);
        Some(d)
    }

    pub fn delete_dm(&mut self, id: u64) {
        let Some(i) = self.dm_place(id) else {
            return;
        };
        let mut d = self.dms.remove(i);
        // Selve teksten skal ikke ligge igjen i slettemerket.
        d.text.clear();
        d.deleted = true;
        d.extra = Extra {
            id,
            ..Default::default()
        };
        self.write_dm(&d);
    }

    /// Endrer en konto og lagrer. `None` hvis den ikke finnes.
    pub fn edit<R>(&mut self, name: &str, edit: impl FnOnce(&mut Account) -> R) -> Option<R> {
        let r = edit(self.users.get_mut(&key(name))?);
        self.save();
        Some(r)
    }

    pub fn blocks(&self, who: &str, other: &str) -> bool {
        self.get(who)
            .is_some_and(|a| a.blocked.contains(&key(other)))
    }

    /// En nøkkel som viser at denne enheten har logget inn på kontoen før.
    pub fn new_device(&mut self, name: &str) -> String {
        let device: String = rand::random::<[u8; 32]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        self.edit(name, |a| {
            a.devices.push(token_hash(&device));
            if a.devices.len() > 20 {
                a.devices.remove(0);
            }
        });
        device
    }

    pub fn knows_device(&self, name: &str, device: &str) -> bool {
        let h = token_hash(device);
        self.get(name).is_some_and(|a| a.devices.contains(&h))
    }

    /// Alle lagrede meldinger mellom to kontoer, eldste først.
    pub fn whole_conversation<'a>(
        &'a self,
        a: &'a str,
        b: &'a str,
    ) -> impl DoubleEndedIterator<Item = &'a StoredDm> {
        let (a, b) = (key(a), key(b));
        self.dms.iter().filter(move |d| {
            let (f, t) = (key(&d.from), key(&d.to));
            (f == a && t == b) || (f == b && t == a)
        })
    }

    /// Filene som er avatar eller banner til noen.
    pub fn card_files(&self) -> impl Iterator<Item = &str> {
        self.users
            .values()
            .flat_map(|a| [a.card.avatar_file.as_str(), a.card.banner_file.as_str()])
            .filter(|f| !f.is_empty())
    }

    /// De siste meldingene mellom to kontoer, eldste først.
    pub fn conversation(&self, a: &str, b: &str) -> Vec<StoredDm> {
        let all: Vec<&StoredDm> = self.whole_conversation(a, b).collect();
        all[all.len().saturating_sub(DM_PAGE)..]
            .iter()
            .map(|d| (*d).clone())
            .collect()
    }

    /// Har `from` sendt `to` en melding merket `nonce` blant de siste `back`?
    pub fn has_sent(&self, from: &str, to: &str, nonce: u64, back: usize) -> bool {
        let (from, to) = (key(from), key(to));
        self.dms
            .iter()
            .rev()
            .take(back)
            .any(|d| d.extra.nonce == nonce && key(&d.from) == from && key(&d.to) == to)
    }

    pub fn mark_read(&mut self, me: &str, peer: &str, ts: i64) {
        if let Some(a) = self.users.get_mut(&key(me)) {
            a.last_read.insert(key(peer), ts);
            self.save();
        }
    }

    /// Hvor langt kontoen har lest i rommet. `None` før den har spurt om uleste.
    pub fn room_read(&self, name: &str, room: &str) -> Option<u64> {
        let a = self.get(name)?;
        let own = a.rooms_read.get(room).copied().unwrap_or(0);
        (a.rooms_since > 0).then(|| own.max(a.rooms_since))
    }

    /// Første gang: alt fram til `now` regnes som lest.
    pub fn start_room_reads(&mut self, name: &str, now: u64) {
        if let Some(a) = self.users.get_mut(&key(name))
            && a.rooms_since == 0
        {
            a.rooms_since = now;
            self.save();
        }
    }

    pub fn mark_room_read(&mut self, name: &str, room: &str, id: u64) {
        if let Some(a) = self.users.get_mut(&key(name)) {
            a.rooms_read.insert(room.into(), id);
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
    fn friends_and_requests() {
        let mut acc = Accounts::in_memory();
        acc.register("Even", String::new(), "blå");
        acc.register("Kari", String::new(), "rosa");
        assert_eq!(acc.befriend("even", "kari"), Befriend::Requested);
        assert_eq!(acc.befriend("even", "kari"), Befriend::AlreadyRequested);
        assert_eq!(acc.incoming("kari"), ["Even"]);
        assert_eq!(acc.outgoing("even"), ["Kari"]);
        assert_eq!(acc.befriend("KARI", "even"), Befriend::Accepted);
        assert!(acc.are_friends("even", "kari") && acc.are_friends("kari", "even"));
        assert!(acc.incoming("kari").is_empty());
        assert_eq!(acc.befriend("even", "kari"), Befriend::AlreadyFriends);
        assert!(acc.unfriend("kari", "even"));
        assert!(!acc.are_friends("even", "kari"));
        assert!(!acc.unfriend("kari", "even"));

        let card = acc.edit_card("even", |c| c.bio = "hei".into()).unwrap();
        assert_eq!(card.bio, "hei");
        assert!(acc.edit_card("ingen", |_| ()).is_none());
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
                extra: Extra::default(),
                deleted: false,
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
