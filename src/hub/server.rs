//! Drift: nedstengning, tilkoblingsgrenser og `/serverinfo`.

use std::path::{Path, PathBuf};

use tokio::sync::watch;

use super::*;
use crate::limits::Gate;

/// Beskjeden alle får når serveren stoppes. Appen kobler til igjen av seg selv.
pub(crate) const RESTARTING: &str =
    "Serveren starter på nytt. Appen kobler seg til igjen av seg selv.";
/// Så lenge venter vi på at øktene og filoverføringene blir ferdige.
const DRAIN: Duration = Duration::from_secs(4);

impl Hub {
    /// Tak på samtidige tilkoblinger (0 per adresse = ingen grense per adresse).
    pub fn with_limits(mut self, max_total: usize, max_per_address: usize) -> Self {
        self.gate = Gate::new(max_total, max_per_address);
        self
    }

    /// Mappen med sikkerhetskopier, så `/serverinfo` kan si når den siste ble tatt.
    pub fn with_backup_dir(mut self, dir: PathBuf) -> Self {
        self.backup_dir = Some(dir);
        self
    }

    pub(crate) fn gate(&self) -> &Gate {
        &self.gate
    }

    /// Blir sann når serveren skal stoppe.
    pub(crate) fn closing(&self) -> watch::Receiver<bool> {
        self.closing.subscribe()
    }

    /// Venter til serveren skal stoppe.
    pub(crate) async fn stopped(&self) {
        let _ = self.closing().wait_for(|c| *c).await;
    }

    /// Sier fra til klientene, venter til de er koblet fra (høyst noen sekunder)
    /// og sørger for at alt er skrevet til disk.
    pub async fn shutdown(&self) {
        self.closing.send_replace(true);
        let deadline = tokio::time::Instant::now() + DRAIN;
        while self.gate.open() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.flush();
    }

    /// Alle skrivinger skjer under en lås. Når vi har dem, er ingen halvferdige.
    fn flush(&self) {
        let st = self.lock();
        if let Some(store) = &self.store {
            store.sync();
        }
        st.accounts.sync();
        st.shared.sync();
        if let Some(files) = &self.files {
            files.sync();
        }
    }
}

fn duration(secs: u64) -> String {
    let (days, hours, minutes) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    match (days, hours) {
        (0, 0) => format!("{minutes} min"),
        (0, _) => format!("{hours} t {minutes} min"),
        _ => format!("{days} d {hours} t"),
    }
}

fn last_backup(dir: Option<&Path>) -> String {
    match dir {
        None => "slått av".into(),
        Some(dir) => crate::backup::latest(dir).map_or("ingen ennå".into(), |t| {
            t.format("%Y-%m-%d %H:%M").to_string()
        }),
    }
}

impl Client {
    /// `/serverinfo`, bare for administratorer.
    pub(super) fn server_info(&self) -> Vec<Event> {
        if !self.is_admin() {
            return reply("Bare administratorer kan gjøre dette.");
        }
        let (users, accounts, rooms) = {
            let st = self.hub.lock();
            let mut rooms: HashSet<&String> = st.rooms.keys().collect();
            rooms.extend(st.shared.rooms.keys());
            (st.users.len(), st.accounts.len(), rooms.len())
        };
        let files = match self.hub.files() {
            Some(f) => {
                let (count, bytes) = f.usage();
                let mb = bytes as f64 / (1024.0 * 1024.0);
                format!("{count} ({mb:.1} MB)")
            }
            None => "av".into(),
        };
        [
            format!(
                "Versjon {} · oppe i {}",
                env!("CARGO_PKG_VERSION"),
                duration(self.hub.started.elapsed().as_secs())
            ),
            format!("Tilkoblede: {users} · kontoer: {accounts} · rom: {rooms}"),
            format!("Filer: {files}"),
            format!(
                "Siste sikkerhetskopi: {}",
                last_backup(self.hub.backup_dir.as_deref())
            ),
        ]
        .into_iter()
        .map(system)
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_rooms_are_forgotten_and_the_number_is_limited() {
        let hub = Hub::new();
        let mut a = hub.join();
        for n in 0..50 {
            a.input(&format!("/join rom{n}"));
        }
        assert_eq!(hub.lock().rooms.len(), 2, "lobbyen og rommet man er i");
        a.input("noe å ta vare på");
        a.input("/join lobby");
        assert_eq!(hub.lock().rooms.len(), 2, "rom med historikk blir stående");
        drop(a);

        {
            let mut st = hub.lock();
            for n in st.rooms.len()..MAX_ROOMS {
                st.rooms.insert(format!("fullt{n}"), Room::default());
            }
        }
        let mut b = hub.join();
        let answer = format!("{:?}", b.input("/join ettforsmye"));
        assert!(answer.contains("for mange rom"), "{answer}");
        assert_eq!(b.room(), LOBBY);
    }

    #[test]
    fn serverinfo_is_for_admins() {
        let hub = Hub::new().with_admins(&["sjef".into()]);
        let mut guest = hub.join();
        let mut boss = hub.join();
        boss.input("/registrer sjef hemmelig1");
        let text = |events: Vec<Event>| format!("{events:?}");
        assert!(text(guest.input("/serverinfo")).contains("Bare administratorer"));
        let info = text(boss.input("/serverinfo"));
        assert!(
            info.contains("Tilkoblede: 2 · kontoer: 1 · rom: 1"),
            "{info}"
        );
        assert!(info.contains("Filer: av") && info.contains("slått av"));
        assert_eq!(duration(90), "1 min");
        assert_eq!(duration(3 * 86_400 + 7200), "3 d 2 t");
    }
}
