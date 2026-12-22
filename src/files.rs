//! Fillagring og filoverføring.
//!
//! Filer går over egne tilkoblinger (TCP eller QUIC), aldri over chatten, så
//! chatten blir aldri blokkert av en stor fil. Flyten er:
//!
//! 1. Appen ber om plass med [`Files::reserve`] og får en engangsbillett.
//! 2. Opplasting: ny tilkobling, `/fil-opp <billett>`, serveren svarer
//!    `KLAR 0`, klienten sender nøyaktig `size` byte og får `OK <id>`.
//! 3. Nedlasting: ny tilkobling, `/fil-hent <id> [offset]`, serveren svarer
//!    `OK <størrelse> <navn>` og sender så filen. Id-en er selve nøkkelen.
//!
//! Første linje på en tilkobling kikkes på av [`sniff`] før brukeren blir med
//! i chatten, så overføringer vises aldri som brukere.

use std::collections::HashMap;
use std::io::{Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{
    AsyncBufRead, AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt, Chain,
};
use tokio::time::timeout;

/// Størrelsen på buffrene når filer strømmes.
const CHUNK: usize = 64 * 1024;
/// Hvor lenge vi venter på første linje før vi antar at det er en vanlig chat-klient.
const SNIFF: Duration = Duration::from_millis(150);
/// Lengste svarlinje vi leser på klientsiden.
const MAX_REPLY: u64 = 2048;
/// Lengste filnavn.
const MAX_NAME: usize = 120;
/// Høyst så mange uferdige opplastinger per eier.
const MAX_PENDING: usize = 3;
const UPLOAD: &str = "/fil-opp ";
const DOWNLOAD: &str = "/fil-hent ";

/// Grenser for lagringen, i byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_file: u64,
    pub max_total: u64,
    pub max_per_owner: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_file: 200 * 1024 * 1024,
            max_total: 5 * 1024 * 1024 * 1024,
            max_per_owner: 1024 * 1024 * 1024,
        }
    }
}

/// Tider og tak som kan skrus ned i tester.
#[derive(Clone, Copy, Debug)]
pub struct Tuning {
    /// Hvor lenge en billett gjelder.
    pub ticket_ttl: Duration,
    /// Hvor lenge en overføring kan stå uten fremgang.
    pub idle: Duration,
    /// Høyeste antall overføringer samtidig.
    pub max_transfers: usize,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            ticket_ttl: Duration::from_secs(60),
            idle: Duration::from_secs(30),
            max_transfers: 32,
        }
    }
}

/// En lagret fil. `id` er nøkkelen til å laste den ned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub owner: String,
    pub ts: i64,
}

/// En plass som er reservert: billetten er ikke brukt, eller opplastingen pågår.
struct Slot {
    owner: String,
    size: u64,
    name: String,
    created: Instant,
    claimed: bool,
}

struct State {
    files: HashMap<String, Info>,
    slots: HashMap<String, Slot>,
    index: std::fs::File,
}

struct Inner {
    dir: PathBuf,
    limits: Limits,
    tuning: Tuning,
    state: Mutex<State>,
    active: AtomicUsize,
}

/// Fillageret. Billig å klone: alle kloner deler samme tilstand.
#[derive(Clone)]
pub struct Files {
    inner: Arc<Inner>,
}

/// Er dette en gyldig id eller billett: nøyaktig 32 små heksadesimale tegn?
pub fn valid_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn random_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// Tegn som snur leseretningen. De kan få `fil‹snu›gpj.exe` til å se ut som et bilde.
fn turns_text(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Gjør et filnavn trygt å vise: uten sti, kontrolltegn og ledende punktum.
/// Kolon byttes ut, siden det peker på en skjult del av filen på Windows.
pub fn sanitize_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && !turns_text(*c))
        .map(|c| if c == ':' { '_' } else { c })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim();
    let short: String = clean.chars().take(MAX_NAME).collect();
    let short = short.trim();
    if short.is_empty() {
        "fil".into()
    } else {
        short.into()
    }
}

/// Som [`sanitize_name`], for filer som skal lagres på disk: heller ingen tegn
/// eller navn Windows nekter.
pub fn saved_name(name: &str) -> String {
    let name: String = sanitize_name(name)
        .chars()
        .map(|c| if "<>\"|?*".contains(c) { '_' } else { c })
        .collect();
    let name = sanitize_name(name.trim_end_matches(['.', ' ']));
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if device { format!("_{name}") } else { name }
}

fn mb(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1024 * 1024))
}

#[cfg(unix)]
fn private_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn private_dir(_: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Åpner en ny fil som bare eieren kan lese.
fn create_private(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    if append {
        options.append(true).create(true);
    } else {
        options.write(true).create_new(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

impl Files {
    /// Åpner (og lager om nødvendig) fillageret i `dir`.
    pub fn open(dir: &Path, limits: Limits) -> anyhow::Result<Files> {
        Self::open_with(dir, limits, Tuning::default())
    }

    /// Som [`Files::open`], men med egne tider og tak.
    pub fn open_with(dir: &Path, limits: Limits, tuning: Tuning) -> anyhow::Result<Files> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("kunne ikke lage {}", dir.display()))?;
        private_dir(dir)?;
        let index_path = dir.join("filer.jsonl");
        let mut files = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(&index_path) {
            for line in text.lines() {
                // En avkuttet eller ødelagt linje hoppes over.
                let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
                    continue;
                };
                if let Some(id) = value.get("slett").and_then(|v| v.as_str()) {
                    files.remove(id);
                } else if let Ok(info) = serde_json::from_value::<Info>(value)
                    && valid_id(&info.id)
                {
                    files.insert(info.id.clone(), info);
                }
            }
        }
        // Behold bare det som faktisk ligger på disk med riktig størrelse.
        files.retain(|id, info| {
            std::fs::metadata(dir.join(id)).is_ok_and(|m| m.is_file() && m.len() == info.size)
        });
        // Rydd: halvferdige opplastinger og filer uten indeksoppføring.
        for entry in std::fs::read_dir(dir)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".tmp") || (valid_id(&name) && !files.contains_key(&name)) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let mut index = create_private(&index_path, true)?;
        // Er siste linje avkuttet, avslutt den så neste oppføring får sin egen linje.
        if std::fs::read(&index_path).is_ok_and(|b| !b.is_empty() && b.last() != Some(&b'\n')) {
            index.write_all(b"\n")?;
        }
        Ok(Files {
            inner: Arc::new(Inner {
                dir: dir.to_path_buf(),
                limits,
                tuning,
                state: Mutex::new(State {
                    files,
                    slots: HashMap::new(),
                    index,
                }),
                active: AtomicUsize::new(0),
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Antall lagrede filer og hvor mange byte de bruker.
    pub fn usage(&self) -> (usize, u64) {
        let st = self.lock();
        (st.files.len(), st.files.values().map(|i| i.size).sum())
    }

    /// Ber operativsystemet skrive fillista til disken.
    pub(crate) fn sync(&self) {
        let _ = self.lock().index.sync_all();
    }

    pub fn max_file(&self) -> u64 {
        self.inner.limits.max_file
    }

    fn path(&self, id: &str) -> PathBuf {
        self.inner.dir.join(id)
    }

    /// Reserverer plass til en fil og gir en engangsbillett til opplastingen.
    pub fn reserve(&self, owner: &str, name: &str, size: u64) -> Result<String, String> {
        let limits = self.inner.limits;
        if size == 0 {
            return Err("Filen er tom.".into());
        }
        if size > limits.max_file {
            return Err(format!(
                "Filen er for stor (maks {} per fil).",
                mb(limits.max_file)
            ));
        }
        let mut st = self.lock();
        self.purge(&mut st);
        let pending = st.slots.values().filter(|s| s.owner == owner).count();
        if pending >= MAX_PENDING {
            return Err("Du har for mange opplastinger i gang. Vent litt.".into());
        }
        let stored: u64 = st.files.values().map(|i| i.size).sum();
        let reserved: u64 = st.slots.values().map(|s| s.size).sum();
        if stored + reserved + size > limits.max_total {
            return Err("Serveren har ikke plass til flere filer akkurat nå.".into());
        }
        let mine: u64 = st
            .files
            .values()
            .filter(|i| i.owner == owner)
            .map(|i| i.size)
            .chain(
                st.slots
                    .values()
                    .filter(|s| s.owner == owner)
                    .map(|s| s.size),
            )
            .sum();
        if mine + size > limits.max_per_owner {
            return Err(format!(
                "Du har brukt opp lagringsplassen din (maks {}). Slett en gammel fil.",
                mb(limits.max_per_owner)
            ));
        }
        let ticket = random_id();
        st.slots.insert(
            ticket.clone(),
            Slot {
                owner: owner.into(),
                size,
                name: sanitize_name(name),
                created: Instant::now(),
                claimed: false,
            },
        );
        Ok(ticket)
    }

    /// Fjerner billetter som ikke ble brukt i tide.
    fn purge(&self, st: &mut State) {
        let ttl = self.inner.tuning.ticket_ttl;
        st.slots
            .retain(|_, s| s.claimed || s.created.elapsed() < ttl);
    }

    /// Bruker en billett og åpner en midlertidig fil. Billetten kan bare brukes én gang.
    pub fn claim(&self, ticket: &str) -> Result<Upload, String> {
        const BAD: &str = "Ugyldig eller utløpt billett.";
        if !valid_id(ticket) {
            return Err(BAD.into());
        }
        let (size, name, owner) = {
            let mut st = self.lock();
            self.purge(&mut st);
            match st.slots.get_mut(ticket) {
                Some(slot) if !slot.claimed => {
                    slot.claimed = true;
                    (slot.size, slot.name.clone(), slot.owner.clone())
                }
                _ => return Err(BAD.into()),
            }
        };
        let tmp = self.inner.dir.join(format!("{}.tmp", random_id()));
        // Fra nå frigjør `Upload` plassen igjen hvis noe går galt.
        let mut up = Upload {
            files: self.clone(),
            ticket: ticket.into(),
            tmp,
            file: None,
            size,
            written: 0,
            name,
            owner,
            done: false,
        };
        match create_private(&up.tmp, false) {
            Ok(f) => up.file = Some(tokio::fs::File::from_std(f)),
            Err(_) => return Err("Kunne ikke lagre filen.".into()),
        }
        Ok(up)
    }

    /// Opplysninger om en fil, eller `None` hvis id-en er ugyldig eller ukjent.
    pub fn get(&self, id: &str) -> Option<Info> {
        if !valid_id(id) {
            return None;
        }
        self.lock().files.get(id).cloned()
    }

    /// Sletter en fil. `true` hvis den fantes.
    pub fn delete(&self, id: &str) -> bool {
        if !valid_id(id) {
            return false;
        }
        let mut st = self.lock();
        if st.files.remove(id).is_none() {
            return false;
        }
        let line = format!("{}\n", serde_json::json!({ "slett": id }));
        let _ = st.index.write_all(line.as_bytes());
        let _ = std::fs::remove_file(self.path(id));
        true
    }

    /// Sletter filer ingen bruker, men ikke dem som nettopp er lastet opp.
    pub fn prune(&self, used: &std::collections::HashSet<String>) {
        let old = crate::protocol::now() - 3600;
        let unused: Vec<String> = self
            .lock()
            .files
            .values()
            .filter(|f| f.ts < old && !used.contains(&f.id))
            .map(|f| f.id.clone())
            .collect();
        for id in unused {
            self.delete(&id);
        }
    }

    /// Tar en plass blant de samtidige overføringene.
    fn enter(&self) -> Option<ActiveGuard> {
        let n = self.inner.active.fetch_add(1, Ordering::SeqCst);
        let guard = ActiveGuard(self.clone());
        (n < self.inner.tuning.max_transfers).then_some(guard)
    }
}

struct ActiveGuard(Files);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.inner.active.fetch_sub(1, Ordering::SeqCst);
    }
}

/// En opplasting som pågår. Blir den droppet før [`Upload::finish`], slettes
/// den midlertidige filen og reservasjonen frigjøres.
pub struct Upload {
    files: Files,
    ticket: String,
    tmp: PathBuf,
    file: Option<tokio::fs::File>,
    size: u64,
    written: u64,
    name: String,
    owner: String,
    done: bool,
}

impl Upload {
    /// Avtalt størrelse i byte.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// Skriver mottatte byte. Feiler hvis det blir mer enn avtalt.
    pub async fn write(&mut self, data: &[u8]) -> Result<(), String> {
        if self.written + data.len() as u64 > self.size {
            return Err("Fikk mer data enn avtalt.".into());
        }
        let file = self.file.as_mut().ok_or("Opplastingen er ferdig.")?;
        file.write_all(data)
            .await
            .map_err(|_| "Kunne ikke lagre filen.".to_string())?;
        self.written += data.len() as u64;
        Ok(())
    }

    /// Gjør filen tilgjengelig. Krever at nøyaktig `size` byte er skrevet.
    pub async fn finish(mut self) -> Result<Info, String> {
        if self.written != self.size {
            return Err("Opplastingen ble ikke fullført.".into());
        }
        let mut file = self.file.take().ok_or("Opplastingen er ferdig.")?;
        file.flush()
            .await
            .map_err(|_| "Kunne ikke lagre filen.".to_string())?;
        drop(file);
        let id = random_id();
        let path = self.files.path(&id);
        std::fs::rename(&self.tmp, &path).map_err(|_| "Kunne ikke lagre filen.".to_string())?;
        let info = Info {
            id: id.clone(),
            name: self.name.clone(),
            size: self.size,
            owner: self.owner.clone(),
            ts: chrono::Utc::now().timestamp(),
        };
        let line = format!(
            "{}\n",
            serde_json::to_string(&info).map_err(|e| e.to_string())?
        );
        let mut st = self.files.lock();
        if st.index.write_all(line.as_bytes()).is_err() {
            drop(st);
            let _ = std::fs::remove_file(&path);
            return Err("Kunne ikke lagre filen.".into());
        }
        st.files.insert(id, info.clone());
        st.slots.remove(&self.ticket);
        self.done = true;
        Ok(info)
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        self.file = None;
        let _ = std::fs::remove_file(&self.tmp);
        self.files.lock().slots.remove(&self.ticket);
    }
}

// ---------------------------------------------------------------- tjener

/// Hva en tilkobling ber om, etter første linje.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Upload { ticket: String },
    Download { id: String, offset: u64 },
    Invalid(String),
}

/// Leser kommandoen i en linje som begynner med `/fil-opp ` eller `/fil-hent `.
fn parse(line: &str) -> Request {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(rest) = line.strip_prefix(UPLOAD) {
        return Request::Upload {
            ticket: rest.trim().into(),
        };
    }
    let rest = line.strip_prefix(DOWNLOAD).unwrap_or("");
    let mut parts = rest.split_whitespace();
    let id = parts.next().unwrap_or("").to_string();
    let offset = match parts.next() {
        None => 0,
        Some(o) => match o.parse() {
            Ok(o) => o,
            Err(_) => return Request::Invalid("Ugyldig startpunkt.".into()),
        },
    };
    Request::Download { id, offset }
}

/// Leser fra en tilkobling, med de bytene som allerede er kikket på først.
pub(crate) type Replay<R> = Chain<Cursor<Vec<u8>>, R>;

pub(crate) fn passthrough<R: AsyncRead + Unpin>(reader: R) -> Replay<R> {
    Cursor::new(Vec::new()).chain(reader)
}

pub(crate) enum Sniffed<R> {
    Transfer(Request, Replay<R>),
    Chat(Replay<R>),
}

fn compatible(buf: &[u8]) -> bool {
    [UPLOAD, DOWNLOAD]
        .iter()
        .any(|p| p.as_bytes().starts_with(buf) || buf.starts_with(p.as_bytes()))
}

/// Kikker på starten av en tilkobling i inntil 150 ms. Kommer det en
/// `/fil-opp`- eller `/fil-hent`-linje, er det en overføring. Ellers leveres
/// alle bytene tilbake i riktig rekkefølge. Dekker bare ikke-tomme, ufullstendige
/// linjer: en klient som sender noe annet enn `/fil-` blir sluppet gjennom med én gang.
pub(crate) async fn sniff<R: AsyncRead + Unpin>(mut reader: R) -> std::io::Result<Sniffed<R>> {
    let deadline = tokio::time::Instant::now() + SNIFF;
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 512];
    loop {
        if !compatible(&buf) || buf.len() > 512 {
            break;
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(&buf[..pos]).into_owned();
            let rest = buf.split_off(pos + 1);
            return Ok(Sniffed::Transfer(
                parse(&line),
                Cursor::new(rest).chain(reader),
            ));
        }
        match tokio::time::timeout_at(deadline, reader.read(&mut tmp)).await {
            Err(_) | Ok(Ok(0)) => break,
            Ok(Err(e)) => return Err(e),
            Ok(Ok(n)) => buf.extend_from_slice(&tmp[..n]),
        }
    }
    Ok(Sniffed::Chat(Cursor::new(buf).chain(reader)))
}

async fn reply<W: AsyncWrite + Unpin>(writer: &mut W, line: &str) -> Result<(), String> {
    let text = format!("{line}\n");
    writer
        .write_all(text.as_bytes())
        .await
        .map_err(|_| "Tilkoblingen ble brutt.".to_string())
}

/// Håndterer en hel overføring på en tilkobling.
pub(crate) async fn handle<R, W>(
    files: &Files,
    request: Request,
    mut reader: R,
    mut writer: W,
) -> anyhow::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let result = match files.enter() {
        None => Err("opptatt".to_string()),
        Some(_guard) => match request {
            Request::Upload { ticket } => upload(files, &ticket, &mut reader, &mut writer).await,
            Request::Download { id, offset } => download(files, &id, offset, &mut writer).await,
            Request::Invalid(msg) => Err(msg),
        },
    };
    if let Err(msg) = result {
        let _ = reply(&mut writer, &format!("FEIL {msg}")).await;
    }
    // Avslutt sendingen pent og vent på at klienten er ferdig, så ikke QUIC kaster
    // de siste bytene når tilkoblingen droppes.
    let _ = writer.shutdown().await;
    let mut sink = [0u8; 256];
    let _ = timeout(Duration::from_secs(5), async {
        while matches!(reader.read(&mut sink).await, Ok(n) if n > 0) {}
    })
    .await;
    Ok(())
}

async fn upload<R, W>(
    files: &Files,
    ticket: &str,
    reader: &mut R,
    writer: &mut W,
) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let idle = files.inner.tuning.idle;
    let mut up = files.claim(ticket)?;
    reply(writer, "KLAR 0").await?;
    let mut buf = vec![0u8; CHUNK];
    let mut remaining = up.size();
    while remaining > 0 {
        let cap = remaining.min(CHUNK as u64) as usize;
        let n = match timeout(idle, reader.read(&mut buf[..cap])).await {
            Err(_) => return Err("Tidsavbrudd under opplasting.".into()),
            Ok(Err(_)) | Ok(Ok(0)) => return Err("Opplastingen ble avbrutt.".into()),
            Ok(Ok(n)) => n,
        };
        up.write(&buf[..n]).await?;
        remaining -= n as u64;
    }
    // Sendte klienten mer enn avtalt?
    let mut extra = [0u8; 1];
    if let Ok(Ok(n)) = timeout(Duration::from_millis(100), reader.read(&mut extra)).await
        && n > 0
    {
        return Err("Fikk mer data enn avtalt.".into());
    }
    let info = up.finish().await?;
    reply(writer, &format!("OK {}", info.id)).await
}

async fn download<W: AsyncWrite + Unpin>(
    files: &Files,
    id: &str,
    offset: u64,
    writer: &mut W,
) -> Result<(), String> {
    let idle = files.inner.tuning.idle;
    let info = files.get(id).ok_or("Finner ikke filen.")?;
    if offset > info.size {
        return Err("Startpunktet er etter slutten av filen.".into());
    }
    let broken = |_| "Kunne ikke lese filen.".to_string();
    let mut file = tokio::fs::File::open(files.path(id))
        .await
        .map_err(broken)?;
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(broken)?;
    reply(writer, &format!("OK {} {}", info.size, info.name)).await?;
    let mut buf = vec![0u8; CHUNK];
    let mut remaining = info.size - offset;
    while remaining > 0 {
        let cap = remaining.min(CHUNK as u64) as usize;
        let n = file.read(&mut buf[..cap]).await.map_err(broken)?;
        if n == 0 {
            return Err("Filen ble kortere enn ventet.".into());
        }
        match timeout(idle, writer.write_all(&buf[..n])).await {
            Ok(Ok(())) => {}
            _ => return Err("Tilkoblingen ble brutt.".into()),
        }
        remaining -= n as u64;
    }
    writer
        .flush()
        .await
        .map_err(|_| "Tilkoblingen ble brutt.".to_string())
}

// ---------------------------------------------------------------- klient

/// Svaret på en nedlasting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    pub name: String,
    pub size: u64,
}

const CLIENT_IDLE: Duration = Duration::from_secs(30);

/// Leser én svarlinje (uten linjeskift). `FEIL …` blir til en feil.
async fn read_reply<R: AsyncBufRead + Unpin>(reader: &mut R) -> anyhow::Result<String> {
    let mut line = String::new();
    let n = timeout(
        CLIENT_IDLE,
        (&mut *reader).take(MAX_REPLY).read_line_lossy(&mut line),
    )
    .await
    .context("serveren svarte ikke")??;
    if n == 0 {
        bail!("tilkoblingen ble lukket");
    }
    let line = line.trim_end().to_string();
    if let Some(msg) = line.strip_prefix("FEIL") {
        bail!("{}", msg.trim());
    }
    Ok(line)
}

/// Små tillegg for å lese en linje med ugyldig UTF-8 erstattet.
trait ReadLineLossy {
    async fn read_line_lossy(&mut self, out: &mut String) -> std::io::Result<usize>;
}

impl<T: AsyncBufRead + Unpin> ReadLineLossy for T {
    async fn read_line_lossy(&mut self, out: &mut String) -> std::io::Result<usize> {
        use tokio::io::AsyncBufReadExt;
        let mut bytes = Vec::new();
        let n = self.read_until(b'\n', &mut bytes).await?;
        out.push_str(&String::from_utf8_lossy(&bytes));
        Ok(n)
    }
}

/// Laster opp `size` byte fra `file` med en billett fra [`Files::reserve`].
/// Gir filens id. `progress` får antall byte sendt så langt.
pub async fn send_file<R, W, F>(
    mut reader: R,
    mut writer: W,
    ticket: &str,
    mut file: F,
    size: u64,
    mut progress: impl FnMut(u64),
) -> anyhow::Result<String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
    F: AsyncRead + Unpin,
{
    writer
        .write_all(format!("{UPLOAD}{ticket}\n").as_bytes())
        .await?;
    writer.flush().await?;
    let line = read_reply(&mut reader).await?;
    if !line.starts_with("KLAR") {
        bail!("uventet svar: {line}");
    }
    let mut buf = vec![0u8; CHUNK];
    let mut sent = 0u64;
    while sent < size {
        let cap = (size - sent).min(CHUNK as u64) as usize;
        let n = file.read(&mut buf[..cap]).await?;
        if n == 0 {
            bail!("filen ble kortere enn ventet");
        }
        timeout(CLIENT_IDLE, writer.write_all(&buf[..n]))
            .await
            .context("tidsavbrudd under sending")??;
        sent += n as u64;
        progress(sent);
    }
    writer.flush().await?;
    let line = read_reply(&mut reader).await?;
    let _ = writer.shutdown().await;
    match line.strip_prefix("OK ") {
        Some(id) if valid_id(id.trim()) => Ok(id.trim().into()),
        _ => bail!("uventet svar: {line}"),
    }
}

/// Laster ned en fil til `out`. Nekter filer større enn `max` byte.
pub async fn fetch_file<R, W>(
    reader: R,
    writer: W,
    id: &str,
    out: impl AsyncWrite + Unpin,
    max: u64,
    progress: impl FnMut(u64),
) -> anyhow::Result<Fetched>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    fetch_file_from(reader, writer, id, 0, out, max, progress).await
}

/// Som [`fetch_file`], men fortsetter fra `offset` (for å gjenoppta). `out`
/// får bare bytene fra `offset` og utover; `progress` teller fra starten av filen.
pub async fn fetch_file_from<R, W>(
    mut reader: R,
    mut writer: W,
    id: &str,
    offset: u64,
    mut out: impl AsyncWrite + Unpin,
    max: u64,
    mut progress: impl FnMut(u64),
) -> anyhow::Result<Fetched>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    writer
        .write_all(format!("{DOWNLOAD}{id} {offset}\n").as_bytes())
        .await?;
    writer.flush().await?;
    let line = read_reply(&mut reader).await?;
    let rest = line
        .strip_prefix("OK ")
        .with_context(|| format!("uventet svar: {line}"))?;
    let (size, name) = rest.split_once(' ').unwrap_or((rest, "fil"));
    let size: u64 = size.parse().context("ugyldig størrelse fra serveren")?;
    if size > max {
        bail!("filen er for stor ({size} byte, maks {max})");
    }
    if offset > size {
        bail!("ugyldig startpunkt");
    }
    let mut buf = vec![0u8; CHUNK];
    let mut got = offset;
    while got < size {
        let cap = (size - got).min(CHUNK as u64) as usize;
        let n = timeout(CLIENT_IDLE, reader.read(&mut buf[..cap]))
            .await
            .context("tidsavbrudd under nedlasting")??;
        if n == 0 {
            bail!("tilkoblingen ble lukket før hele filen kom");
        }
        out.write_all(&buf[..n]).await?;
        got += n as u64;
        progress(got);
    }
    out.flush().await?;
    let _ = writer.shutdown().await;
    Ok(Fetched {
        name: name.into(),
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rust-chat-files-{tag}-{}", rand::random::<u64>()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn names_are_sanitised() {
        assert_eq!(saved_name("hva?.txt. "), "hva_.txt");
        assert_eq!(saved_name("con.png"), "_con.png");
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("C:\\Users\\x\\bilde.png"), "bilde.png");
        assert_eq!(sanitize_name(".skjult"), "skjult");
        assert_eq!(sanitize_name("a\nb\x07c.txt"), "abc.txt");
        assert_eq!(sanitize_name("..."), "fil");
        assert_eq!(sanitize_name("bilde\u{202e}gpj.exe"), "bildegpj.exe");
        assert_eq!(
            sanitize_name("notat.txt:skjult.exe"),
            "notat.txt_skjult.exe"
        );
        assert_eq!(sanitize_name(""), "fil");
        assert_eq!(sanitize_name("a/"), "fil");
        assert_eq!(sanitize_name(&"x".repeat(500)).chars().count(), MAX_NAME);
    }

    #[test]
    fn ids_are_validated() {
        assert!(valid_id(&"a0".repeat(16)));
        assert!(!valid_id("../x"));
        assert!(!valid_id(&"A0".repeat(16)));
        assert!(!valid_id(&"a".repeat(31)));
        assert!(!valid_id(&"a".repeat(33)));
        assert!(!valid_id(&format!("{}/..", "a".repeat(29))));
    }

    #[test]
    fn parses_requests() {
        assert_eq!(
            parse("/fil-opp abc"),
            Request::Upload {
                ticket: "abc".into()
            }
        );
        assert_eq!(
            parse("/fil-hent abc 5\r"),
            Request::Download {
                id: "abc".into(),
                offset: 5
            }
        );
        assert_eq!(
            parse("/fil-hent abc"),
            Request::Download {
                id: "abc".into(),
                offset: 0
            }
        );
        assert!(matches!(parse("/fil-hent abc x"), Request::Invalid(_)));
    }

    #[test]
    fn quota_counts_pending_and_frees() {
        let dir = tmp_dir("quota");
        let limits = Limits {
            max_file: 100,
            max_total: 150,
            max_per_owner: 120,
        };
        let files = Files::open(&dir, limits).unwrap();
        let t = files.reserve("a", "x", 100).unwrap();
        // Per eier: 100 + 30 > 120. Totalt: 100 + 60 > 150 for en annen.
        assert!(files.reserve("a", "y", 30).is_err());
        assert!(files.reserve("b", "y", 60).is_err());
        assert!(files.reserve("b", "y", 50).is_ok());
        assert!(files.reserve("b", "z", 101).is_err());
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn at_most_three_pending() {
        let dir = tmp_dir("pending");
        let files = Files::open(&dir, Limits::default()).unwrap();
        for _ in 0..3 {
            files.reserve("a", "x", 1).unwrap();
        }
        assert!(files.reserve("a", "x", 1).is_err());
        assert!(files.reserve("b", "x", 1).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tickets_expire_and_are_single_use() {
        let dir = tmp_dir("ticket");
        let files = Files::open(&dir, Limits::default()).unwrap();
        let t = files.reserve("a", "x", 3).unwrap();
        // Billetten gjøres gammel i stedet for å vente på klokka.
        files.lock().slots.get_mut(&t).unwrap().created -= Duration::from_secs(61);
        assert!(files.claim(&t).is_err());
        // Utløpt billett frigjør plassen.
        let t2 = files.reserve("a", "x", 3).unwrap();
        let mut up = files.claim(&t2).unwrap();
        assert!(files.claim(&t2).is_err());
        up.write(b"abc").await.unwrap();
        assert!(up.write(b"d").await.is_err());
        let info = up.finish().await.unwrap();
        assert_eq!(files.get(&info.id).unwrap().size, 3);
        assert!(files.claim(&t2).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn survives_reopen_and_truncated_index() {
        let dir = tmp_dir("reopen");
        let files = Files::open(&dir, Limits::default()).unwrap();
        let t = files.reserve("a", "../hei.txt", 3).unwrap();
        let mut up = files.claim(&t).unwrap();
        up.write(b"abc").await.unwrap();
        let info = up.finish().await.unwrap();
        let t = files.reserve("a", "slettes", 1).unwrap();
        let mut up = files.claim(&t).unwrap();
        up.write(b"z").await.unwrap();
        let gone = up.finish().await.unwrap();
        assert!(files.delete(&gone.id));
        assert!(!files.delete(&gone.id));
        // Halvferdig temp-fil og avkuttet siste linje.
        std::fs::write(dir.join("rest.tmp"), b"x").unwrap();
        let mut index = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("filer.jsonl"))
            .unwrap();
        index.write_all(b"{\"id\":\"abc").unwrap();
        drop(files);
        let files = Files::open(&dir, Limits::default()).unwrap();
        assert_eq!(files.get(&info.id), Some(info.clone()));
        assert_eq!(info.name, "hei.txt");
        assert!(files.get(&gone.id).is_none());
        assert!(!dir.join("rest.tmp").exists());
        // Nye oppføringer etter en avkuttet linje blir lest riktig neste gang.
        let t = files.reserve("a", "ny", 1).unwrap();
        let mut up = files.claim(&t).unwrap();
        up.write(b"n").await.unwrap();
        let newer = up.finish().await.unwrap();
        drop(files);
        let files = Files::open(&dir, Limits::default()).unwrap();
        assert!(files.get(&newer.id).is_some());
        assert!(files.get(&info.id).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn permissions_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp_dir("perm");
        let files = Files::open(&dir, Limits::default()).unwrap();
        let t = files.reserve("a", "x", 1).unwrap();
        let mut up = files.claim(&t).unwrap();
        up.write(b"x").await.unwrap();
        let info = up.finish().await.unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(&info.id)), 0o600);
        assert_eq!(mode(&dir.join("filer.jsonl")), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
