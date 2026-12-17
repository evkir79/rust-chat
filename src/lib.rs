//! rust-chat: en asynkron chat-server bygget på tokio.
//!
//! Alle klienter, både `nc` og terminalklienten, kobler seg til
//! den samme [`Hub`]-en og deler ett felles rom.

pub mod tcp;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::broadcast;

/// Hvor mange meldinger en treg klient kan ligge bak før den mister meldinger.
const CHANNEL_CAPACITY: usize = 100;

/// En melding som sendes rundt mellom klientene.
#[derive(Clone, Debug)]
pub struct Message {
    pub from_id: u64,
    pub from: String,
    pub text: String,
}

/// Midtpunktet i chatten. Billig å klone: alle kloner deler samme kanal.
#[derive(Clone)]
pub struct Hub {
    tx: broadcast::Sender<Message>,
    next_id: Arc<AtomicU64>,
}

impl Default for Hub {
    fn default() -> Self {
        Self::new()
    }
}

impl Hub {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(CHANNEL_CAPACITY);
        Self {
            tx,
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Registrerer en ny klient med et visningsnavn.
    pub fn join(&self, name: String) -> Client {
        Client {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            name,
            tx: self.tx.clone(),
            rx: self.tx.subscribe(),
        }
    }
}

/// Én tilkoblet klient, uavhengig av om den kom via TCP eller WebSocket.
pub struct Client {
    pub id: u64,
    pub name: String,
    tx: broadcast::Sender<Message>,
    rx: broadcast::Receiver<Message>,
}

impl Client {
    /// Sender en melding til alle de andre. Tomme meldinger ignoreres.
    pub fn send(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        // Feiler bare hvis ingen lytter, og det er greit.
        let _ = self.tx.send(Message {
            from_id: self.id,
            from: self.name.clone(),
            text: text.to_string(),
        });
    }

    /// Venter på neste melding fra en annen klient, ferdig formatert.
    /// Gir `None` når chatten er stengt.
    ///
    /// Trygg å bruke i `tokio::select!`: blir den avbrutt, går ingen melding tapt.
    pub async fn recv(&mut self) -> Option<String> {
        loop {
            match self.rx.recv().await {
                Ok(msg) if msg.from_id != self.id => {
                    return Some(format!("{}: {}", msg.from, msg.text));
                }
                Ok(_) => {} // vår egen melding
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    return Some(format!("[mistet {n} meldinger]"));
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}
