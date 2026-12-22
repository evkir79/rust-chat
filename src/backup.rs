//! Daglig sikkerhetskopi av alt serveren lagrer: én mappe per dag (`2026-12-22`)
//! med filene under standardnavnene sine. Å hente tilbake en dag er derfor bare å
//! kopiere innholdet i mappen tilbake mens serveren er stoppet.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use chrono::NaiveDate;

/// Så mange dager beholdes.
pub const KEEP: usize = 7;
/// Kopien bygges her og får datoen som navn først når den er hel.
const UNFINISHED: &str = "uferdig.tmp";
const FILES: &str = "chat-filer";
/// Navnet serverens nøkkel har i kopien.
pub const KEY: &str = "server-identitet.pem";

/// Hva som skal kopieres, og hvor.
#[derive(Clone, Debug)]
pub struct Plan {
    pub dir: PathBuf,
    /// (fil på disk, navn i kopien)
    pub data: Vec<(PathBuf, &'static str)>,
    /// Mappen med opplastede filer.
    pub files: PathBuf,
}

impl Plan {
    /// Tar dagens kopi hvis den mangler. `Ok(None)` betyr at den finnes fra før.
    pub fn run(&self, today: NaiveDate) -> anyhow::Result<Option<PathBuf>> {
        let done = self.dir.join(today.to_string());
        if done.exists() {
            return Ok(None);
        }
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("kunne ikke lage {}", self.dir.display()))?;
        private_dir(&self.dir)?;
        let tmp = self.dir.join(UNFINISHED);
        if tmp.exists() {
            std::fs::remove_dir_all(&tmp)?;
        }
        std::fs::create_dir(&tmp)?;
        let mut any = false;
        for (from, name) in &self.data {
            let size = copy_data(from, &tmp.join(name))
                .with_context(|| format!("kunne ikke kopiere {}", from.display()))?;
            // Nøkkelen lages ved første oppstart, så den alene er ikke noe å ta vare på.
            any |= size > 0 && *name != KEY;
        }
        if !any {
            // Helt ny server: vent til det finnes noe, så dagens kopi ikke blir tom.
            std::fs::remove_dir_all(&tmp)?;
            return Ok(None);
        }
        let previous = self.days()?.pop().map(|(_, path)| path.join(FILES));
        self.copy_files(&tmp.join(FILES), previous.as_deref())
            .context("kunne ikke kopiere de opplastede filene")?;
        std::fs::rename(&tmp, &done)?;
        self.prune()?;
        Ok(Some(done))
    }

    fn copy_files(&self, to: &Path, previous: Option<&Path>) -> anyhow::Result<()> {
        let entries = match std::fs::read_dir(&self.files) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        std::fs::create_dir(to)?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if crate::files::valid_id(&name.to_string_lossy()) {
                share(
                    &entry.path(),
                    &to.join(&name),
                    previous.map(|p| p.join(&name)),
                )?;
            }
        }
        // Indeksen vokser, så den må være en ekte kopi.
        copy_data(&self.files.join("filer.jsonl"), &to.join("filer.jsonl"))?;
        Ok(())
    }

    /// Kopiene som finnes, eldste først. Alt annet i mappen lar vi være i fred.
    fn days(&self) -> anyhow::Result<Vec<(NaiveDate, PathBuf)>> {
        let mut days: Vec<_> = std::fs::read_dir(&self.dir)?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let day: NaiveDate = name.parse().ok()?;
                (day.to_string() == name).then(|| (day, e.path()))
            })
            .collect();
        days.sort();
        Ok(days)
    }

    fn prune(&self) -> anyhow::Result<()> {
        let days = self.days()?;
        for (_, path) in &days[..days.len().saturating_sub(KEEP)] {
            std::fs::remove_dir_all(path)?;
        }
        Ok(())
    }
}

/// Kopierer en datafil og gir størrelsen (0 hvis den ikke finnes).
fn copy_data(from: &Path, to: &Path) -> anyhow::Result<usize> {
    let mut bytes = match std::fs::read(from) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e.into()),
    };
    // Serveren kan være midt i en linje. Ta bare med hele linjer.
    if from.extension().is_some_and(|e| e == "jsonl") {
        let end = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        bytes.truncate(end);
    }
    std::fs::write(to, &bytes)?;
    // Samme rettigheter som originalen (serverens nøkkel er bare for eieren).
    std::fs::set_permissions(to, std::fs::metadata(from)?.permissions())?;
    Ok(bytes.len())
}

/// Opplastede filer endres aldri etter at de er lagret. Da holder det at kopien
/// peker på de samme bytene (hard lenke), fra forrige kopi eller originalen.
/// Ligger kopien på en annen disk, går ikke det siste, og da kopieres filen.
fn share(from: &Path, to: &Path, previous: Option<PathBuf>) -> std::io::Result<()> {
    let size = match std::fs::metadata(from) {
        Ok(m) => m.len(),
        // Slettet mens vi holdt på.
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if let Some(old) = previous
        && std::fs::metadata(&old).is_ok_and(|m| m.len() == size)
        && std::fs::hard_link(&old, to).is_ok()
    {
        return Ok(());
    }
    if std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    match std::fs::copy(from, to) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        other => other.map(|_| ()),
    }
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

/// Når den nyeste kopien i `dir` ble tatt.
pub fn latest(dir: &Path) -> Option<chrono::DateTime<chrono::Local>> {
    let plan = Plan {
        dir: dir.to_path_buf(),
        data: Vec::new(),
        files: PathBuf::new(),
    };
    let (_, path) = plan.days().ok()?.pop()?;
    Some(std::fs::metadata(path).ok()?.modified().ok()?.into())
}

/// Ser etter hver time om dagens kopi mangler. En feil stopper aldri serveren.
pub async fn run(plan: Plan) {
    loop {
        let job = plan.clone();
        let result =
            tokio::task::spawn_blocking(move || job.run(chrono::Local::now().date_naive())).await;
        match result {
            Ok(Ok(Some(path))) => {
                crate::log(format_args!("Sikkerhetskopi lagret i {}.", path.display()));
            }
            Ok(Ok(None)) => {}
            Ok(Err(e)) => eprintln!("[!] Sikkerhetskopien feilet, prøver igjen om en time: {e:#}"),
            Err(e) => eprintln!("[!] Sikkerhetskopien krasjet: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn setup(name: &str) -> (PathBuf, Plan) {
        let root = std::env::temp_dir().join(format!("rc-kopi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(FILES)).unwrap();
        let plan = Plan {
            dir: root.join("kopi"),
            data: vec![
                (root.join("brukere.json"), "brukere.json"),
                (root.join("dm.jsonl"), "dm.jsonl"),
                (root.join("id.pem"), KEY),
            ],
            files: root.join(FILES),
        };
        (root, plan)
    }

    fn day(n: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, n).unwrap()
    }

    #[test]
    fn one_copy_a_day_with_whole_lines_and_files() {
        let (root, plan) = setup("dag");
        std::fs::write(root.join("id.pem"), "nøkkel").unwrap();
        std::fs::write(root.join("dm.jsonl"), "").unwrap();
        assert!(plan.run(day(1)).unwrap().is_none(), "ingenting å kopiere");
        std::fs::write(root.join("brukere.json"), "{}").unwrap();
        std::fs::write(root.join("dm.jsonl"), "{\"a\":1}\n{\"halv").unwrap();
        std::fs::write(root.join(FILES).join(ID), "bilde").unwrap();
        std::fs::write(root.join(FILES).join("rest.tmp"), "x").unwrap();
        std::fs::write(root.join(FILES).join("filer.jsonl"), "{}\n").unwrap();
        let copy = plan.run(day(1)).unwrap().unwrap();
        assert!(plan.run(day(1)).unwrap().is_none(), "bare én per dag");

        // Det som skjer etterpå, skal ikke endre kopien.
        std::fs::write(root.join("brukere.json"), "ødelagt").unwrap();
        std::fs::remove_file(root.join(FILES).join(ID)).unwrap();
        let read = |p: &str| std::fs::read_to_string(copy.join(p)).unwrap();
        assert_eq!(read("brukere.json"), "{}");
        assert_eq!(read("dm.jsonl"), "{\"a\":1}\n");
        assert_eq!(read(&format!("{FILES}/{ID}")), "bilde");
        assert_eq!(read(&format!("{FILES}/filer.jsonl")), "{}\n");
        assert!(!copy.join(FILES).join("rest.tmp").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn keeps_the_newest_and_leaves_other_things_alone() {
        let (root, plan) = setup("rydd");
        std::fs::write(root.join("brukere.json"), "{}").unwrap();
        std::fs::create_dir_all(plan.dir.join("mine notater")).unwrap();
        std::fs::create_dir_all(plan.dir.join(UNFINISHED)).unwrap();
        for n in 1..=10 {
            plan.run(day(n)).unwrap().unwrap();
        }
        let days: Vec<_> = plan.days().unwrap().into_iter().map(|d| d.0).collect();
        assert_eq!(days, (4..=10).map(day).collect::<Vec<_>>());
        assert!(plan.dir.join("mine notater").exists());
        assert!(!plan.dir.join(UNFINISHED).exists());
        std::fs::remove_dir_all(root).unwrap();
    }
}
