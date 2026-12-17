//! rust-chat: en asynkron chat-server bygget på tokio.
//!
//! Steg 1: alle tilkoblede klienter deler ett rom. En linje fra én klient
//! sendes til alle de andre.

use std::net::SocketAddr;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

/// Hvor mange meldinger en treg klient kan ligge bak før den mister meldinger.
const CHANNEL_CAPACITY: usize = 100;

/// En melding som sendes rundt mellom klientene.
#[derive(Clone, Debug)]
pub struct Message {
    pub from: SocketAddr,
    pub text: String,
}

/// Tar imot tilkoblinger for alltid og starter én oppgave per klient.
pub async fn run(listener: TcpListener) -> anyhow::Result<()> {
    let (tx, _) = broadcast::channel::<Message>(CHANNEL_CAPACITY);

    loop {
        let (socket, addr) = listener.accept().await?;
        println!("[+] {addr} koblet til");
        let tx = tx.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_client(socket, addr, tx).await {
                eprintln!("[!] {addr}: {e}");
            }
            println!("[-] {addr} koblet fra");
        });
    }
}

/// Leser linjer fra klienten og sender dem ut, og skriver andres meldinger tilbake.
async fn handle_client(
    socket: TcpStream,
    addr: SocketAddr,
    tx: broadcast::Sender<Message>,
) -> anyhow::Result<()> {
    let mut rx = tx.subscribe();
    let (reader, mut writer) = socket.into_split();
    let mut lines = BufReader::new(reader).lines();

    writer
        .write_all(format!("Velkommen! Du er {addr}\n").as_bytes())
        .await?;

    loop {
        tokio::select! {
            line = lines.next_line() => {
                match line? {
                    Some(text) => {
                        let text = text.trim().to_string();
                        if !text.is_empty() {
                            // Feiler bare hvis ingen lytter, og det er greit.
                            let _ = tx.send(Message { from: addr, text });
                        }
                    }
                    None => return Ok(()), // klienten lukket tilkoblingen
                }
            }
            msg = rx.recv() => {
                match msg {
                    Ok(msg) if msg.from != addr => {
                        writer
                            .write_all(format!("{}: {}\n", msg.from, msg.text).as_bytes())
                            .await?;
                    }
                    Ok(_) => {} // vår egen melding
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        writer
                            .write_all(format!("[mistet {n} meldinger]\n").as_bytes())
                            .await?;
                    }
                    Err(broadcast::error::RecvError::Closed) => return Ok(()),
                }
            }
        }
    }
}
