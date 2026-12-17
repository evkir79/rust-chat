//! Nettverket kjører i en egen tråd med tokio, så vinduet aldri venter på
//! serveren. Tråden og vinduet snakker sammen gjennom to kanaler, og tråden
//! vekker vinduet (`request_repaint`) bare når noe faktisk har skjedd.

use std::sync::mpsc;

use eframe::egui;
use rust_chat::Event;
use rust_chat::net::Link;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::sync::mpsc as tmpsc;

use crate::voice::Voice;

/// Fra vinduet til nettverkstråden.
enum Cmd {
    Connect(String),
    Send(String),
    Disconnect,
}

/// Fra nettverkstråden til vinduet.
pub enum NetMsg {
    Connected(String),
    Event(Event),
    Disconnected(String),
}

pub struct Net {
    tx: tmpsc::UnboundedSender<Cmd>,
    pub rx: mpsc::Receiver<NetMsg>,
}

/// Sender linjer til serveren fra andre tråder (lydtråden).
#[derive(Clone)]
pub struct NetSender(tmpsc::UnboundedSender<Cmd>);

impl NetSender {
    pub fn send(&self, line: String) {
        let _ = self.0.send(Cmd::Send(line));
    }
}

impl Net {
    pub fn start(ctx: egui::Context, voice: Voice) -> Self {
        let (tx, cmd_rx) = tmpsc::unbounded_channel();
        let (msg_tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("nettverk".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("tokio");
                rt.block_on(run(cmd_rx, msg_tx, ctx, voice));
            })
            .expect("nettverkstråd");
        Self { tx, rx }
    }

    pub fn sender(&self) -> NetSender {
        NetSender(self.tx.clone())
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

async fn run(
    mut cmds: tmpsc::UnboundedReceiver<Cmd>,
    out: mpsc::Sender<NetMsg>,
    ctx: egui::Context,
    voice: Voice,
) {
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
                emit(NetMsg::Disconnected(format!(
                    "Fikk ikke koblet til {addr}: {e}"
                )));
                continue;
            }
        };
        let Link {
            mut reader,
            mut writer,
            label,
            quic,
        } = link;
        emit(NetMsg::Connected(label));
        let mut line = String::new();
        let reason = loop {
            tokio::select! {
                n = reader.read_line(&mut line) => {
                    match n {
                        Ok(0) | Err(_) => break "Mistet forbindelsen til serveren.".to_string(),
                        Ok(_) => {
                            match serde_json::from_str::<Event>(line.trim_end()) {
                                // Lyd går rett til høyttaleren og vekker ikke vinduet.
                                Ok(Event::Audio { from, data }) => voice.receive(&from, &data),
                                Ok(ev) => {
                                    let _ = out.send(NetMsg::Event(ev));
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
                        if writer.write_all(format!("{l}\n").as_bytes()).await.is_err() {
                            break "Mistet forbindelsen til serveren.".to_string();
                        }
                    }
                    Some(Cmd::Connect(a)) => { next = Some(a); break String::new(); }
                    Some(Cmd::Disconnect) => break String::new(),
                    None => return,
                }
            }
        };
        Link::close_quic(quic).await;
        emit(NetMsg::Disconnected(reason));
    }
}
