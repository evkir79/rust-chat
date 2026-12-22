//! Beskjed om ny versjon. En egen tråd spør GitHub ved oppstart og to ganger i
//! døgnet, og sover ellers.

use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use eframe::egui;
use rust_chat::config;
pub use rust_chat::update::Update;

/// Hvor ofte vi ser etter ny versjon, og hvor snart vi prøver igjen etter en feil.
const EVERY: Duration = Duration::from_secs(12 * 3600);
const RETRY: Duration = Duration::from_secs(3600);

pub enum Answer {
    New(Update),
    /// Bare når brukeren spurte selv.
    Newest,
    Failed(String),
}

pub struct Updates {
    ask: mpsc::Sender<()>,
    answers: mpsc::Receiver<Answer>,
    /// Versjonen stripa viser.
    pub found: Option<Update>,
    /// Er nedlastingen startet i nettleseren?
    pub downloading: bool,
}

pub fn auto() -> bool {
    config::setting("oppdatering").as_deref() != Some("av")
}

impl Updates {
    pub fn start(ctx: &egui::Context) -> Self {
        let (ask, asked) = mpsc::channel();
        let (tx, answers) = mpsc::channel();
        // Test: lat som vi har denne versjonen. Skjermbilder spør ellers aldri.
        let fake = std::env::var("RUST_CHAT_UPDATE_TEST").ok();
        let quiet = fake.is_none() && std::env::var_os("RUST_CHAT_SHOT").is_some();
        let current = fake.unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("oppdatering".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                let mut by_hand = false;
                loop {
                    let mut wait = EVERY;
                    if by_hand || (auto() && !quiet) {
                        let answer = match rt.block_on(rust_chat::update::check(&current)) {
                            Ok(Some(u)) => Some(Answer::New(u)),
                            Ok(None) => by_hand.then_some(Answer::Newest),
                            Err(e) => {
                                wait = RETRY;
                                by_hand.then(|| Answer::Failed(e.to_string()))
                            }
                        };
                        if let Some(a) = answer {
                            if tx.send(a).is_err() {
                                return;
                            }
                            ctx.request_repaint();
                        }
                    }
                    by_hand = match asked.recv_timeout(wait) {
                        Ok(()) => true,
                        Err(RecvTimeoutError::Timeout) => false,
                        Err(RecvTimeoutError::Disconnected) => return,
                    };
                }
            });
        Self {
            ask,
            answers,
            found: None,
            downloading: false,
        }
    }

    /// Se etter ny versjon nå.
    pub fn check(&self) {
        let _ = self.ask.send(());
    }

    /// Tar imot svar. Gir en linje til chatten når brukeren har spurt selv.
    pub fn poll(&mut self) -> Option<String> {
        let mut line = None;
        while let Ok(answer) = self.answers.try_recv() {
            match answer {
                Answer::New(u) => {
                    let hidden = config::setting("oppdatering-skjult");
                    if hidden.as_deref() != Some(&u.version) && self.found.as_ref() != Some(&u) {
                        self.found = Some(u);
                        self.downloading = false;
                    }
                }
                Answer::Newest => line = Some("Du har nyeste versjon.".into()),
                Answer::Failed(e) => {
                    line = Some(format!("Kunne ikke se etter ny versjon: {e}."));
                }
            }
        }
        line
    }
}
