//! Nettverket kjører i en egen tråd med tokio, så vinduet aldri venter på
//! serveren. Tråden og vinduet snakker sammen gjennom to kanaler, og tråden
//! vekker vinduet (`request_repaint`) bare når noe faktisk har skjedd.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use eframe::egui;
use rust_chat::Event;
use rust_chat::net::{Link, Writer};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, mpsc as tmpsc};

use crate::screen::Viewer;
use crate::voice::Voice;

/// Så mange skjermbiter kan vente på nettet. Kort, så delingen ikke henger etter.
const TILE_QUEUE: usize = 3;

/// Fra vinduet til nettverkstråden.
enum Cmd {
    Connect(String),
    Send(String),
    Disconnect,
}

/// Fra nettverkstråden til vinduet.
pub enum NetMsg {
    Connected(String),
    Event(Box<Event>),
    Disconnected(String),
    /// Serveren har en annen identitet enn sist. Vi kobler ikke til igjen av oss selv.
    IdentityChanged {
        addr: String,
        fingerprint: String,
        text: String,
    },
}

pub struct Net {
    tx: tmpsc::UnboundedSender<Cmd>,
    tiles: tmpsc::Sender<String>,
    pub rx: mpsc::Receiver<NetMsg>,
}

/// Sender linjer til serveren fra andre tråder (lydtråden).
#[derive(Clone)]
pub struct NetSender {
    tx: tmpsc::UnboundedSender<Cmd>,
    tiles: tmpsc::Sender<String>,
}

impl NetSender {
    pub fn send(&self, line: String) {
        let _ = self.tx.send(Cmd::Send(line));
    }

    /// Ledige plasser i køen for skjermbiter.
    pub fn tile_room(&self) -> usize {
        self.tiles.capacity()
    }

    /// Sender en skjermbit hvis det er plass. Chat og tale går alltid foran.
    pub fn send_tile(&self, line: String) -> bool {
        self.tiles.try_send(line).is_ok()
    }
}

impl Net {
    pub fn start(ctx: egui::Context, voice: Voice, viewer: Viewer) -> Self {
        let (tx, cmd_rx) = tmpsc::unbounded_channel();
        let (tiles, tile_rx) = tmpsc::channel(TILE_QUEUE);
        let (msg_tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("nettverk".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("tokio");
                rt.block_on(run(cmd_rx, tile_rx, msg_tx, ctx, voice, viewer));
            })
            .expect("nettverkstråd");
        Self { tx, tiles, rx }
    }

    pub fn sender(&self) -> NetSender {
        NetSender {
            tx: self.tx.clone(),
            tiles: self.tiles.clone(),
        }
    }

    pub fn connect(&self, addr: &str) {
        let _ = self.tx.send(Cmd::Connect(addr.to_string()));
    }

    pub fn send(&self, line: impl Into<String>) {
        let line: String = line.into();
        // Én linje er én kommando; linjeskift ville blitt flere.
        let line = line.replace(['\r', '\n'], " ");
        let _ = self.tx.send(Cmd::Send(line));
    }

    pub fn disconnect(&self) {
        let _ = self.tx.send(Cmd::Disconnect);
    }
}

/// Skriver til serveren i en egen oppgave, så en treg linje opp aldri stopper
/// lesingen. Linjer (chat, tale) går alltid foran skjermbiter. Ferdig når
/// `lines` lukkes.
async fn write_all(
    mut writer: Writer,
    mut lines: tmpsc::UnboundedReceiver<String>,
    tiles: Arc<Mutex<tmpsc::Receiver<String>>>,
) {
    let mut tiles = tiles.lock().await;
    while tiles.try_recv().is_ok() {} // rester fra forrige tilkobling
    loop {
        let line = tokio::select! {
            biased;
            l = lines.recv() => match l {
                Some(l) => l,
                None => return,
            },
            Some(t) = tiles.recv() => t,
        };
        if writer
            .write_all(format!("{line}\n").as_bytes())
            .await
            .is_err()
        {
            return;
        }
    }
}

async fn run(
    mut cmds: tmpsc::UnboundedReceiver<Cmd>,
    tiles: tmpsc::Receiver<String>,
    out: mpsc::Sender<NetMsg>,
    ctx: egui::Context,
    voice: Voice,
    viewer: Viewer,
) {
    // Køen overlever tilkoblingene; oppgaven som skriver låner den.
    let tiles = Arc::new(Mutex::new(tiles));
    let emit = |m: NetMsg| {
        let _ = out.send(m);
        ctx.request_repaint();
    };
    let mut next: Option<String> = None;
    loop {
        // Vent på en adresse å koble til.
        let addr = match next.take() {
            Some(a) => a,
            None => match cmds.recv().await {
                Some(Cmd::Connect(a)) => a,
                Some(_) => continue,
                None => return,
            },
        };
        let link = match rust_chat::net::connect(&addr).await {
            Ok(l) => l,
            Err(e) => {
                if let Some(ic) = e.downcast_ref::<rust_chat::net::IdentityChanged>() {
                    emit(NetMsg::IdentityChanged {
                        addr: ic.addr.clone(),
                        fingerprint: ic.fingerprint.clone(),
                        text: ic.to_string(),
                    });
                    continue;
                }
                emit(NetMsg::Disconnected(format!(
                    "Fikk ikke koblet til {addr}: {e}"
                )));
                continue;
            }
        };
        let Link {
            mut reader,
            writer,
            label,
            quic,
        } = link;
        emit(NetMsg::Connected(label));
        let pacing = quic
            .as_ref()
            .map(|(_, c)| tokio::spawn(rust_chat::quic::keep_queue_short(c.clone())));
        let (lines, line_rx) = tmpsc::unbounded_channel();
        let mut writing = tokio::spawn(write_all(writer, line_rx, tiles.clone()));
        let mut line = String::new();
        let reason = loop {
            tokio::select! {
                // Skrivingen feilet: linjen opp er død selv om vi fortsatt kan lese.
                _ = &mut writing => break "Mistet forbindelsen til serveren.".to_string(),
                n = reader.read_line(&mut line) => {
                    match n {
                        Ok(0) | Err(_) => break "Mistet forbindelsen til serveren.".to_string(),
                        Ok(_) => {
                            match serde_json::from_str::<Event>(line.trim_end()) {
                                // Lyd går rett til høyttaleren og vekker ikke vinduet.
                                Ok(Event::Audio { from, data }) => voice.receive(&from, &data),
                                Ok(Event::Screen { from, w, h, x, y, data }) => {
                                    viewer.receive(&from, (w, h), (x, y), &data);
                                    ctx.request_repaint();
                                }
                                Ok(ev) => {
                                    let _ = out.send(NetMsg::Event(Box::new(ev)));
                                    // Billig: egui slår sammen mange forespørsler til ett nytt bilde.
                                    ctx.request_repaint();
                                }
                                Err(_) => {}
                            }
                            line.clear();
                        }
                    }
                }
                cmd = cmds.recv() => match cmd {
                    Some(Cmd::Send(l)) => {
                        if lines.send(l).is_err() {
                            break "Mistet forbindelsen til serveren.".to_string();
                        }
                    }
                    Some(Cmd::Connect(a)) => { next = Some(a); break String::new(); }
                    Some(Cmd::Disconnect) => break String::new(),
                    None => return,
                }
            }
        };
        // La det som ligger i køen komme av gårde, men ikke vent på en død linje.
        drop(lines);
        if !writing.is_finished()
            && tokio::time::timeout(Duration::from_millis(500), &mut writing)
                .await
                .is_err()
        {
            writing.abort();
        }
        if let Some(task) = pacing {
            task.abort();
        }
        Link::close_quic(quic).await;
        emit(NetMsg::Disconnected(reason));
    }
}
