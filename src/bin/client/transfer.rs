//! Filer til og fra serveren på egne tilkoblinger, og utklippstavla.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rust_chat::files;
use rust_chat::net::{Link, open_transfer};
use rust_chat::protocol::Attachment;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::mpsc::UnboundedSender;

use crate::app::App;
use crate::markup;

/// Største fil vi laster ned.
const MAX_DOWNLOAD: u64 = 4 << 30;
/// Så lenge venter vi på billetten før opplastingen glemmes.
const TICKET_WAIT: Duration = Duration::from_secs(60);

/// Hvor en opplastet fil skal.
#[derive(Clone, Debug, PartialEq)]
pub enum Purpose {
    Room { room: String, reply: Option<u64> },
    Dm(String),
}

struct Upload {
    path: PathBuf,
    size: u64,
    purpose: Purpose,
    asked: Instant,
}

struct Progress {
    label: String,
    done: u64,
    total: u64,
}

/// Det som er i gang.
#[derive(Default)]
pub struct Transfers {
    next: u32,
    waiting: BTreeMap<String, Upload>,
    running: BTreeMap<String, Progress>,
    purposes: BTreeMap<String, Purpose>,
}

impl Transfers {
    /// `↑ bilde.png 43 %`, til bunnlinja.
    pub fn status(&self) -> Option<String> {
        let p = self.running.values().next()?;
        let percent = (p.done.saturating_mul(100) / p.total.max(1)).min(100);
        let more = match self.running.len() {
            1 => String::new(),
            n => format!(" (+{})", n - 1),
        };
        Some(format!("{} {percent} %{more}", p.label))
    }
}

/// Beskjed fra en overføring.
pub enum Update {
    Progress { tag: String, done: u64 },
    Uploaded { tag: String, id: String },
    Saved { tag: String, path: PathBuf },
    Failed { tag: String, error: String },
    Copied(&'static str),
}

/// Stien slik den ser ut når den er skrevet eller dratt inn i terminalen.
fn typed_path(arg: &str) -> PathBuf {
    let mut path = arg.trim().trim_matches(['\'', '"']).to_string();
    if !cfg!(windows) {
        path = path.replace("\\ ", " ");
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => path.into(),
    }
}

/// Et filnavn fra andre, trygt å lagre: ingen stier, styretegn eller navn Windows nekter.
fn safe_name(name: &str) -> String {
    let name: String = markup::clean(&files::sanitize_name(name))
        .chars()
        .filter(|c| *c != rust_chat::protocol::NEWLINE)
        .collect();
    files::saved_name(&name)
}

/// Lager en tom fil med et ledig navn: `navn.png`, ellers `navn (2).png` …
fn claim_name(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let p = Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut path = dir.join(name);
    for n in 2..1000 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                path = dir.join(format!("{stem} ({n}){ext}"));
            }
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

fn downloads() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let home = PathBuf::from(home);
    let dir = home.join("Downloads");
    Some(if dir.is_dir() { dir } else { home })
}

/// Melder fremdriften, men ikke for ofte.
fn watcher(tx: &UnboundedSender<Update>, tag: &str) -> impl FnMut(u64) + use<> {
    let (tx, tag) = (tx.clone(), tag.to_string());
    let mut last = Instant::now();
    move |done| {
        if last.elapsed() > Duration::from_millis(100) {
            last = Instant::now();
            let tag = tag.clone();
            let _ = tx.send(Update::Progress { tag, done });
        }
    }
}

async fn upload(
    server: &str,
    ticket: &str,
    path: &Path,
    size: u64,
    progress: impl FnMut(u64),
) -> anyhow::Result<String> {
    let file = tokio::fs::File::open(path).await?;
    let Link {
        reader,
        writer,
        quic,
        ..
    } = open_transfer(server).await?;
    let id = files::send_file(reader, writer, ticket, file, size, progress).await;
    Link::close_quic(quic).await;
    id
}

/// Laster ned til en midlertidig fil i `dir` og gir den så et ledig navn.
pub async fn download(
    server: &str,
    id: &str,
    name: &str,
    dir: &Path,
    progress: impl FnMut(u64),
) -> anyhow::Result<PathBuf> {
    // Id-en blir en del av et filnavn, og den kommer utenfra.
    anyhow::ensure!(files::valid_id(id), "ugyldig fil-id");
    let part = dir.join(format!(".{id}.del"));
    let result = async {
        let mut out = tokio::fs::File::create(&part).await?;
        let Link {
            reader,
            writer,
            quic,
            ..
        } = open_transfer(server).await?;
        let got = files::fetch_file(reader, writer, id, &mut out, MAX_DOWNLOAD, progress).await;
        Link::close_quic(quic).await;
        got?;
        out.flush().await?;
        drop(out);
        let path = claim_name(dir, &safe_name(name))?;
        tokio::fs::rename(&part, &path).await?;
        anyhow::Ok(path)
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    result
}

impl App {
    /// `/fil <sti>`: gir linja som ber serveren om plass.
    pub fn share_file(&mut self, arg: &str) -> Option<String> {
        if arg.is_empty() {
            self.system("Skriv /fil <sti>, eller skriv /fil og dra filen inn i terminalen.");
            return None;
        }
        if self.logged_in.is_none() {
            self.system("Logg inn for å dele filer.");
            return None;
        }
        let path = typed_path(arg);
        let size = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => m.len(),
            _ => {
                self.system(format!("Fant ingen fil på {}.", path.display()));
                return None;
            }
        };
        let name = safe_name(&path.file_name().unwrap_or_default().to_string_lossy());
        // Svarer man på en melding, blir filen svaret.
        let reply = match &self.draft {
            Some(crate::select::Draft::Reply { id, .. }) => Some(*id),
            _ => None,
        };
        self.draft = None;
        let purpose = match &self.view {
            Some(peer) if reply.is_none() => Purpose::Dm(peer.clone()),
            _ => Purpose::Room {
                room: self.room.clone(),
                reply,
            },
        };
        self.transfers.next += 1;
        let tag = format!("t{}", self.transfers.next);
        self.transfers
            .waiting
            .retain(|_, u| u.asked.elapsed() < TICKET_WAIT);
        self.transfers.waiting.insert(
            tag.clone(),
            Upload {
                path,
                size,
                purpose,
                asked: Instant::now(),
            },
        );
        Some(format!("/fil {tag} {size} {name}"))
    }

    /// Serveren ga en billett: send filen.
    pub fn start_upload(&mut self, tag: &str, ticket: String, tx: &UnboundedSender<Update>) {
        let Some(u) = self.transfers.waiting.remove(tag) else {
            return;
        };
        let name = safe_name(&u.path.file_name().unwrap_or_default().to_string_lossy());
        self.transfers.purposes.insert(tag.into(), u.purpose);
        self.transfers.running.insert(
            tag.into(),
            Progress {
                label: format!("↑ {name}"),
                done: 0,
                total: u.size,
            },
        );
        let (server, tag, tx) = (self.server.clone(), tag.to_string(), tx.clone());
        tokio::spawn(async move {
            let progress = watcher(&tx, &tag);
            let _ = tx.send(
                match upload(&server, &ticket, &u.path, u.size, progress).await {
                    Ok(id) => Update::Uploaded { tag, id },
                    Err(e) => Update::Failed {
                        tag,
                        error: e.to_string(),
                    },
                },
            );
        });
    }

    pub fn start_download(&mut self, file: &Attachment, tx: &UnboundedSender<Update>) {
        let tag = format!("ned-{}", file.id);
        if self.transfers.running.contains_key(&tag) {
            return;
        }
        let Some(dir) = downloads() else {
            self.system("Fant ikke nedlastingsmappa.");
            return;
        };
        self.transfers.running.insert(
            tag.clone(),
            Progress {
                label: format!("↓ {}", safe_name(&file.name)),
                done: 0,
                total: file.size,
            },
        );
        let (server, file, tx) = (self.server.clone(), file.clone(), tx.clone());
        tokio::spawn(async move {
            let progress = watcher(&tx, &tag);
            let _ = tx.send(
                match download(&server, &file.id, &file.name, &dir, progress).await {
                    Ok(path) => Update::Saved { tag, path },
                    Err(e) => Update::Failed {
                        tag,
                        error: e.to_string(),
                    },
                },
            );
        });
    }

    /// Tar imot beskjeden, og gir linja som eventuelt skal sendes.
    pub fn on_transfer(&mut self, update: Update) -> Option<String> {
        match update {
            Update::Progress { tag, done } => {
                if let Some(p) = self.transfers.running.get_mut(&tag) {
                    p.done = done;
                }
            }
            Update::Uploaded { tag, id } => {
                self.transfers.running.remove(&tag);
                match self.transfers.purposes.remove(&tag)? {
                    Purpose::Dm(name) => return Some(format!("/dmvedlegg {name} {id}")),
                    // Filen skal ikke havne i et annet rom enn den var ment for.
                    Purpose::Room { room, .. } if room != self.room => {
                        self.system(format!(
                            "Filen ble ikke delt, for du gikk fra #{room} før den var sendt."
                        ));
                    }
                    Purpose::Room { reply: Some(r), .. } => {
                        return Some(format!("/vedlegg svar:{r} {id}"));
                    }
                    Purpose::Room { .. } => return Some(format!("/vedlegg {id}")),
                }
            }
            Update::Saved { tag, path } => {
                self.transfers.running.remove(&tag);
                self.system(format!("Lagret i {}", path.display()));
            }
            Update::Failed { tag, error } => {
                self.transfers.purposes.remove(&tag);
                let what = self.transfers.running.remove(&tag).map(|p| p.label);
                self.system(format!(
                    "Overføringen av {} stoppet: {error}",
                    what.as_deref().unwrap_or("filen")
                ));
            }
            Update::Copied(how) => self.system(how),
        }
        None
    }
}

/// Programmene som kan ta imot tekst til utklippstavla, i den rekkefølgen vi prøver.
fn clipboard_programs() -> &'static [&'static [&'static str]] {
    if cfg!(target_os = "macos") {
        &[&["pbcopy"]]
    } else if cfg!(windows) {
        &[&["clip.exe"]]
    } else {
        &[
            &["wl-copy"],
            &["xclip", "-selection", "clipboard"],
            &["xsel", "--clipboard", "--input"],
        ]
    }
}

fn pipe(program: &[&str], data: &[u8]) -> std::io::Result<bool> {
    let mut child = Command::new(program[0])
        .args(&program[1..])
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data)?;
    }
    Ok(child.wait()?.success())
}

/// Kopierer teksten. Uten et program for det ber vi terminalen gjøre det (OSC 52).
pub fn copy(text: String, tx: &UnboundedSender<Update>) {
    let tx = tx.clone();
    tokio::task::spawn_blocking(move || {
        // clip.exe forstår UTF-16 med merke, ikke UTF-8.
        let data: Vec<u8> = if cfg!(windows) {
            std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(u16::to_le_bytes)
                .collect()
        } else {
            text.clone().into_bytes()
        };
        let done = clipboard_programs()
            .iter()
            .any(|p| pipe(p, &data).unwrap_or(false));
        let how = if done {
            "Kopiert."
        } else {
            let mut out = std::io::stdout();
            // Base64, så innholdet ikke kan bryte ut av sekvensen.
            let _ = write!(out, "\x1b]52;c;{}\x07", STANDARD.encode(&text));
            let _ = out.flush();
            "Ba terminalen kopiere teksten. Ikke alle terminaler støtter det."
        };
        let _ = tx.send(Update::Copied(how));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_others_are_made_safe() {
        assert_eq!(safe_name("../../.ssh/authorized_keys"), "authorized_keys");
        assert_eq!(safe_name("..\\..\\a\x1b[2J.txt"), "a[2J.txt");
        assert_eq!(safe_name("a:b?.txt. "), "a_b_.txt");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("gnp\u{202e}.exe"), "gnp.exe");
        assert_eq!(safe_name(".."), "fil");
    }

    #[test]
    fn existing_files_are_never_overwritten() {
        let dir = std::env::temp_dir().join(format!("rust-chat-navn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "min").unwrap();
        assert_eq!(claim_name(&dir, "a.txt").unwrap(), dir.join("a (2).txt"));
        assert_eq!(claim_name(&dir, "a.txt").unwrap(), dir.join("a (3).txt"));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "min");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
