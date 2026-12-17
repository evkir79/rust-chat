//! Tilstanden til klienten, og tolking av linjene serveren sender.

use chrono::Local;
use ratatui::style::Color;
use rust_chat::{Profile, color_rgb};

/// Én linje i chatloggen.
pub enum Entry {
    Chat {
        time: String,
        name: String,
        color: Color,
        text: String,
        mine: bool,
    },
    System {
        time: String,
        text: String,
    },
}

/// All tilstand klienten tegner fra.
pub struct App {
    pub server: String,
    pub me: Option<Profile>,
    pub connected: bool,
    pub entries: Vec<Entry>,
    pub users: Vec<Profile>,
    pub input: String,
}

/// Gjør et fargenavn fra serveren om til en terminalfarge.
pub fn color(name: &str) -> Color {
    color_rgb(name)
        .map(|[r, g, b]| Color::Rgb(r, g, b))
        .unwrap_or(Color::White)
}

fn now() -> String {
    Local::now().format("%H:%M").to_string()
}

impl App {
    pub fn new(server: String) -> Self {
        Self {
            server,
            me: None,
            connected: true,
            entries: Vec::new(),
            users: Vec::new(),
            input: String::new(),
        }
    }

    pub fn my_color(&self) -> Color {
        self.me.as_ref().map_or(Color::White, |p| color(&p.color))
    }

    pub fn system(&mut self, text: impl Into<String>) {
        self.entries.push(Entry::System {
            time: now(),
            text: text.into(),
        });
    }

    /// Legger til en melding vi selv skrev.
    pub fn own_message(&mut self, text: String) {
        let name = self.me.as_ref().map_or("du".into(), |p| p.name.clone());
        self.entries.push(Entry::Chat {
            time: now(),
            name,
            color: self.my_color(),
            text,
            mine: true,
        });
    }

    /// Tolker én linje fra serveren (se protokollen i `src/tcp.rs`).
    pub fn on_server_line(&mut self, line: &str) {
        let (kind, rest) = line.split_once('\t').unwrap_or((line, ""));
        match kind {
            "ME" => {
                if let Some((name, color)) = rest.split_once('\t') {
                    let first = self.me.is_none();
                    self.me = Some(Profile {
                        name: name.into(),
                        color: color.into(),
                    });
                    if first {
                        self.system(format!(
                            "Du er {name}. Bytt navn med /nick og farge med /farge."
                        ));
                    }
                }
            }
            "MSG" => {
                let mut parts = rest.splitn(3, '\t');
                if let (Some(name), Some(c), Some(text)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    self.entries.push(Entry::Chat {
                        time: now(),
                        name: name.into(),
                        color: color(c),
                        text: text.into(),
                        mine: false,
                    });
                }
            }
            "SYS" => self.system(rest),
            "USERS" => {
                self.users = rest
                    .split('\t')
                    .filter_map(|u| u.split_once(':'))
                    .map(|(name, color)| Profile {
                        name: name.into(),
                        color: color.into(),
                    })
                    .collect();
            }
            _ => {} // ren tekst sendt før serveren fikk /tui; ignoreres
        }
    }
}
