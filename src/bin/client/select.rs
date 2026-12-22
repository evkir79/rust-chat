//! Valg av en melding med tastaturet eller musa, og det man kan gjøre med den.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::Line;
use rust_chat::protocol::{Attachment, NEWLINE};

use crate::app::{App, Entry};
use crate::log::{NUMBERS, is_poll};
use crate::markup;

/// Hurtigreaksjonene, i samme rekkefølge som talltastene.
const QUICK: [&str; 8] = ["👍", "❤️", "😂", "😮", "😢", "🎉", "🔥", "👀"];

/// Tillegg til `/hjelp`.
pub const HELP: [&str; 3] = [
    "Velg en melding: Ctrl+↑ (eller Shift+↑, Ctrl+P, klikk). ↑↓ flytter, Esc går ut.",
    "På valgt melding: s svar, r reager, e rediger, x slett, f fest, k kopier, l last ned.",
    "I en avstemning stemmer du med tallet. ||tekst|| er skjult til meldingen velges.",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Actions,
    Reacting,
    Deleting,
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub id: u64,
    pub mode: Mode,
}

/// Det som skrives i feltet gjelder en bestemt melding.
#[derive(Clone, Debug)]
pub enum Draft {
    Reply {
        id: u64,
        name: String,
        /// Den andre i samtalen, når meldingen var kryptert: svaret krypteres også.
        sealed_for: Option<String>,
    },
    Edit {
        id: u64,
    },
    React {
        id: u64,
    },
}

impl Draft {
    pub fn id(&self) -> u64 {
        match self {
            Draft::Reply { id, .. } | Draft::Edit { id } | Draft::React { id } => *id,
        }
    }
}

/// Hva hovedløkka skal gjøre med en tast.
#[derive(Debug, PartialEq)]
pub enum Key {
    /// Ikke vår: behandle den som vanlig.
    Ignored,
    Used,
    Send(String),
    Copy(String),
    Download(Attachment),
}

/// Det vi trenger å vite om den valgte meldingen.
struct Chosen {
    id: u64,
    name: String,
    text: String,
    mine: bool,
    private: bool,
    encrypted: bool,
    /// Den andre, i en privatmelding.
    peer: String,
    file: Option<Attachment>,
}

fn chosen(e: &Entry) -> Option<Chosen> {
    let extra = e.extra()?;
    let (name, text, mine, private, encrypted, peer) = match e {
        Entry::Chat {
            from, text, mine, ..
        } => (&from.name, text, *mine, false, false, String::new()),
        Entry::Private {
            from,
            to,
            text,
            mine,
            encrypted,
            ..
        } => {
            let peer = if *mine { to } else { &from.name };
            (&from.name, text, *mine, true, *encrypted, peer.clone())
        }
        _ => return None,
    };
    Some(Chosen {
        id: extra.id,
        name: name.clone(),
        text: text.clone(),
        mine,
        private,
        encrypted,
        peer,
        file: extra.file.clone(),
    })
}

impl App {
    fn chosen(&self) -> Option<Chosen> {
        let id = self.selected.as_ref()?.id;
        self.shown().iter().find(|e| e.id() == id).and_then(chosen)
    }

    fn select(&mut self, id: u64) {
        self.selected = Some(Selection {
            id,
            mode: Mode::Actions,
        });
        self.follow.set(true);
    }

    /// Flytter valget til forrige eller neste melding. Går man forbi den nyeste,
    /// slippes valget.
    fn step(&mut self, up: bool) {
        let ids: Vec<u64> = self
            .shown()
            .iter()
            .map(Entry::id)
            .filter(|i| *i > 0)
            .collect();
        let now = self
            .selected
            .as_ref()
            .and_then(|s| ids.iter().position(|i| *i == s.id));
        let next = match (now, up) {
            (None, true) => ids.len().checked_sub(1),
            (None, false) => None,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) => Some(i + 1).filter(|i| *i < ids.len()),
        };
        match next {
            Some(i) => {
                self.select(ids[i]);
                // På den eldste: rull helt opp, så eldre meldinger hentes.
                if up && i == 0 {
                    self.scroll = self.max_scroll.get();
                }
            }
            None => {
                self.selected = None;
                if now.is_some() {
                    self.scroll = 0;
                } else if up {
                    self.system("Ingen meldinger å velge her.");
                }
            }
        }
    }

    pub fn scroll_up(&mut self, lines: usize) {
        match &mut self.found {
            Some(f) => f.scroll = f.scroll.saturating_sub(lines),
            None => self.scroll = self.scroll.saturating_add(lines).min(self.max_scroll.get()),
        }
    }

    pub fn scroll_down(&mut self, lines: usize) {
        match &mut self.found {
            Some(f) => f.scroll = f.scroll.saturating_add(lines).min(self.max_scroll.get()),
            None => self.scroll = self.scroll.saturating_sub(lines),
        }
    }

    /// Et klikk i loggen velger meldingen, og velger den bort hvis den alt var valgt.
    pub fn click_log(&mut self, log: Rect, x: u16, y: u16) -> bool {
        if x <= log.x || x + 1 >= log.right() || y <= log.y || y + 1 >= log.bottom() {
            return false;
        }
        let id = self.rows.borrow().get((y - log.y - 1) as usize).copied();
        match id.filter(|id| *id > 0) {
            Some(id) if self.selected.as_ref().is_some_and(|s| s.id == id) => self.selected = None,
            Some(id) => self.select(id),
            None => self.selected = None,
        }
        true
    }

    pub fn select_key(&mut self, key: KeyEvent) -> Key {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT);
        let modified = key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::SHIFT | KeyModifiers::ALT);

        if self.found.is_some() {
            match key.code {
                KeyCode::Esc => self.found = None,
                KeyCode::Up => self.scroll_up(1),
                KeyCode::Down => self.scroll_down(1),
                KeyCode::PageUp => self.scroll_up(8),
                KeyCode::PageDown => self.scroll_down(8),
                // Skriving går til feltet som vanlig.
                _ => return Key::Ignored,
            }
            return Key::Used;
        }

        let up = (key.code == KeyCode::Up && (modified || self.selected.is_some()))
            || (ctrl && key.code == KeyCode::Char('p'));
        let down = (key.code == KeyCode::Down && (modified || self.selected.is_some()))
            || (ctrl && key.code == KeyCode::Char('n'));
        if up || down {
            self.step(up);
            return Key::Used;
        }

        let Some(mode) = self.selected.as_ref().map(|s| s.mode) else {
            if key.code == KeyCode::Esc && self.draft.is_some() {
                self.reset_selection();
                return Key::Used;
            }
            return Key::Ignored;
        };
        if matches!(
            key.code,
            KeyCode::PageUp | KeyCode::PageDown | KeyCode::Home | KeyCode::End
        ) {
            return Key::Ignored;
        }
        let Some(m) = self.chosen() else {
            self.selected = None;
            return Key::Used;
        };
        match (mode, key.code) {
            (Mode::Actions, KeyCode::Esc) => {
                self.selected = None;
                self.scroll = 0;
                Key::Used
            }
            (_, KeyCode::Esc) => self.set_mode(Mode::Actions),
            (Mode::Deleting, KeyCode::Char('j')) => {
                self.selected = None;
                Key::Send(format!("/slett {}", m.id))
            }
            (Mode::Deleting, _) => self.set_mode(Mode::Actions),
            (Mode::Reacting, KeyCode::Char(c @ '1'..='8')) => {
                self.set_mode(Mode::Actions);
                let i = c as usize - '1' as usize;
                Key::Send(format!("/reager {} {}", m.id, QUICK[i]))
            }
            (Mode::Reacting, KeyCode::Char('e')) => {
                self.selected = None;
                self.draft = Some(Draft::React { id: m.id });
                self.input.clear();
                Key::Used
            }
            (Mode::Reacting, _) => Key::Used,
            (Mode::Actions, KeyCode::Char('s') | KeyCode::Enter) => {
                self.selected = None;
                self.scroll = 0;
                self.draft = Some(Draft::Reply {
                    id: m.id,
                    name: m.name,
                    sealed_for: m.encrypted.then_some(m.peer),
                });
                Key::Used
            }
            (Mode::Actions, KeyCode::Char('r')) => self.set_mode(Mode::Reacting),
            (Mode::Actions, KeyCode::Char('e')) if m.mine && !m.encrypted => {
                self.selected = None;
                self.draft = Some(Draft::Edit { id: m.id });
                self.input = m.text;
                Key::Used
            }
            // Andres meldinger kan en moderator slette i rommet; serveren avgjør.
            (Mode::Actions, KeyCode::Char('x') | KeyCode::Delete) if m.mine || !m.private => {
                self.set_mode(Mode::Deleting)
            }
            (Mode::Actions, KeyCode::Char('f')) => Key::Send(format!("/fest {}", m.id)),
            (Mode::Actions, KeyCode::Char('k')) => Key::Copy(m.text.replace(NEWLINE, "\n")),
            (Mode::Actions, KeyCode::Char('l')) => match m.file {
                Some(f) => Key::Download(f),
                None => Key::Used,
            },
            (Mode::Actions, KeyCode::Char(c @ '1'..='9')) if is_poll(&m.text) => {
                let i = c as usize - '1' as usize;
                if m.text.contains(NUMBERS[i]) {
                    Key::Send(format!("/reager {} {}", m.id, NUMBERS[i]))
                } else {
                    Key::Used
                }
            }
            _ => Key::Used,
        }
    }

    fn set_mode(&mut self, mode: Mode) -> Key {
        if let Some(s) = &mut self.selected {
            s.mode = mode;
        }
        Key::Used
    }

    /// Linja som sendes for det som står i feltet når det gjelder en melding.
    pub fn submit_draft(&mut self, text: &str) -> Option<String> {
        match self.draft.take()? {
            Draft::Edit { id } => Some(format!("/rediger {id} {}", markup::emojify(text))),
            Draft::React { id } => Some(format!("/reager {id} {}", markup::emojify(text))),
            Draft::Reply {
                id,
                name,
                sealed_for,
            } => {
                let mut body = markup::emojify(text);
                if let Some(peer) = &sealed_for {
                    let key = self
                        .keys
                        .iter()
                        .find(|(n, _)| n.eq_ignore_ascii_case(peer))
                        .map(|(_, k)| *k);
                    let Some(key) = key else {
                        // Heller ikke sende enn å sende ukryptert.
                        self.system(format!(
                            "Mangler nøkkelen til {peer}, så svaret er ikke sendt. Skriv /dm {peer} først."
                        ));
                        self.input = text.to_string();
                        self.draft = Some(Draft::Reply {
                            id,
                            name,
                            sealed_for,
                        });
                        return None;
                    };
                    body = self.identity.seal(&key, &body);
                }
                Some(format!("/svar {id} {body}"))
            }
        }
    }

    /// Bunnlinja når tastene gjør noe annet enn vanlig.
    pub fn key_help(&self) -> Option<Line<'static>> {
        let accent = self.theme.accent;
        let dim = self.theme.dim;
        let line = |pairs: &[(&'static str, &'static str)]| {
            let spans = pairs
                .iter()
                .flat_map(|(k, t)| [format!(" {k}").fg(accent).bold(), format!(" {t} ").fg(dim)]);
            Line::from(spans.collect::<Vec<_>>())
        };
        if self.found.is_some() {
            return Some(line(&[("↑↓", "rull"), ("Esc", "lukk")]));
        }
        let Some(s) = &self.selected else {
            return self.draft.as_ref().map(|d| {
                let what = match d {
                    Draft::Reply { .. } => "send svaret",
                    Draft::Edit { .. } => "lagre",
                    Draft::React { .. } => "reager",
                };
                line(&[("Enter", what), ("Esc", "avbryt")])
            });
        };
        let m = self.chosen()?;
        Some(match s.mode {
            Mode::Deleting => line(&[("Slette meldingen?", ""), ("j", "ja"), ("n", "nei")]),
            Mode::Reacting => {
                let mut spans: Vec<_> = QUICK
                    .iter()
                    .enumerate()
                    .flat_map(|(i, e)| [format!(" {}", i + 1).fg(accent).bold(), (*e).into()])
                    .collect();
                spans.extend([" e".fg(accent).bold(), " annen ".fg(dim)]);
                spans.extend([" Esc".fg(accent).bold(), " tilbake".fg(dim)]);
                Line::from(spans)
            }
            Mode::Actions => {
                let mut keys = vec![("s", "svar"), ("r", "reager")];
                if m.mine && !m.encrypted {
                    keys.push(("e", "rediger"));
                }
                if m.mine || !m.private {
                    keys.push(("x", "slett"));
                }
                keys.extend([("f", "fest"), ("k", "kopier")]);
                if m.file.is_some() {
                    keys.push(("l", "last ned"));
                }
                if is_poll(&m.text) {
                    keys.push(("1-9", "stem"));
                }
                keys.push(("Esc", "ut"));
                line(&keys)
            }
        })
    }
}
