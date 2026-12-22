//! Lagrer meldingshistorikken på disk som JSON-linjer, så den overlever omstart.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::protocol::Event;

/// Siste linje for en melding gjelder: en endret melding skrives på nytt, og en
/// slettet skrives som [`Event::Deleted`].
#[derive(Serialize, Deserialize)]
struct Line {
    room: String,
    event: Event,
}

pub(crate) struct Store {
    file: Mutex<File>,
}

pub(crate) type Rooms = BTreeMap<String, VecDeque<Event>>;

/// Kaster de eldste hendelsene over `keep`, men beholder festede meldinger.
pub(crate) fn trim(h: &mut VecDeque<Event>, keep: usize) {
    while h.len() > keep {
        let i = h
            .iter()
            .position(|e| !e.extra().is_some_and(|x| x.pinned))
            .unwrap_or(0);
        h.remove(i);
    }
}

impl Store {
    /// Leser inn de siste `keep` hendelsene per rom og åpner filen for skriving.
    /// Filen skrives samtidig om med bare det som beholdes, så den ikke vokser for alltid.
    pub fn open(path: &Path, keep: usize) -> anyhow::Result<(Self, Rooms)> {
        let mut rooms = Rooms::new();
        if let Ok(f) = File::open(path) {
            for (n, line) in crate::accounts::lossy_lines(f).enumerate() {
                let Ok(mut l) = serde_json::from_str::<Line>(&line) else {
                    continue;
                };
                // Meldinger fra før v0.7.0 har ingen id; lag en av tidspunktet.
                if let Event::Chat { ts, extra, .. } = &mut l.event
                    && extra.id == 0
                {
                    extra.id = (*ts).max(0) as u64 * 1_000_000 + (n % 1_000_000) as u64;
                }
                // Id 0: hele rommet ble slettet.
                if matches!(l.event, Event::Deleted { id: 0 }) {
                    rooms.remove(&l.room);
                    continue;
                }
                let h = rooms.entry(l.room).or_default();
                let id = match &l.event {
                    Event::Deleted { id } => Some(*id),
                    e => e.extra().map(|x| x.id),
                };
                let old = id.and_then(|id| {
                    h.iter()
                        .rposition(|e| e.extra().is_some_and(|x| x.id == id))
                });
                match (l.event, old) {
                    (Event::Deleted { .. }, Some(i)) => {
                        h.remove(i);
                    }
                    (Event::Deleted { .. }, None) => {}
                    (event, Some(i)) => h[i] = event,
                    (event, None) => {
                        h.push_back(event);
                        trim(h, keep);
                    }
                }
            }
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }

        let mut compacted = String::new();
        for (room, events) in &rooms {
            for event in events {
                let line = Line {
                    room: room.clone(),
                    event: event.clone(),
                };
                compacted.push_str(&serde_json::to_string(&line)?);
                compacted.push('\n');
            }
        }
        // Skriv ved siden av og bytt, så et strømbrudd ikke tar med seg historikken.
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, compacted)?;
        crate::accounts::only_owner(&tmp);
        std::fs::rename(&tmp, path)?;

        let file = OpenOptions::new().append(true).open(path)?;
        Ok((
            Self {
                file: Mutex::new(file),
            },
            rooms,
        ))
    }

    /// Ber operativsystemet skrive alt til disken, før serveren stopper.
    pub fn sync(&self) {
        if let Ok(f) = self.file.lock() {
            let _ = f.sync_all();
        }
    }

    pub fn append(&self, room: &str, event: &Event) {
        let line = Line {
            room: room.into(),
            event: event.clone(),
        };
        if let (Ok(json), Ok(mut f)) = (serde_json::to_string(&line), self.file.lock()) {
            let _ = writeln!(f, "{json}");
        }
    }
}
