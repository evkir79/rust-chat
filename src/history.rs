//! Lagrer meldingshistorikken på disk som JSON-linjer, så den overlever omstart.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::protocol::Event;

#[derive(Serialize, Deserialize)]
struct Line {
    room: String,
    event: Event,
}

pub(crate) struct Store {
    file: Mutex<File>,
}

pub(crate) type Rooms = BTreeMap<String, VecDeque<Event>>;

impl Store {
    /// Leser inn de siste `keep` hendelsene per rom og åpner filen for skriving.
    /// Filen skrives samtidig om med bare det som beholdes, så den ikke vokser for alltid.
    pub fn open(path: &Path, keep: usize) -> anyhow::Result<(Self, Rooms)> {
        let mut rooms = Rooms::new();
        if let Ok(f) = File::open(path) {
            for line in BufReader::new(f).lines().map_while(Result::ok) {
                if let Ok(l) = serde_json::from_str::<Line>(&line) {
                    let h = rooms.entry(l.room).or_default();
                    h.push_back(l.event);
                    if h.len() > keep {
                        h.pop_front();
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
        std::fs::write(path, compacted)?;

        let file = OpenOptions::new().append(true).open(path)?;
        Ok((
            Self {
                file: Mutex::new(file),
            },
            rooms,
        ))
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
