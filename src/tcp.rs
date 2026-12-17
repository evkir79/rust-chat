//! Ren TCP-chat: koble til med `nc localhost 8080`. Én linje er én melding.

use std::net::SocketAddr;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::Hub;

/// Tar imot TCP-tilkoblinger for alltid og starter én oppgave per klient.
pub async fn run(listener: TcpListener, hub: Hub) -> anyhow::Result<()> {
    loop {
        let (socket, addr) = listener.accept().await?;
        println!("[+] tcp {addr} koblet til");
        let hub = hub.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_client(socket, addr, hub).await {
                eprintln!("[!] tcp {addr}: {e}");
            }
            println!("[-] tcp {addr} koblet fra");
        });
    }
}

async fn handle_client(socket: TcpStream, addr: SocketAddr, hub: Hub) -> anyhow::Result<()> {
    let mut client = hub.join(addr.to_string());
    let (reader, mut writer) = socket.into_split();
    let mut lines = BufReader::new(reader).lines();

    writer
        .write_all(format!("Velkommen! Du er {addr}\n").as_bytes())
        .await?;

    loop {
        tokio::select! {
            line = lines.next_line() => match line? {
                Some(text) => client.send(&text),
                None => return Ok(()), // klienten lukket tilkoblingen
            },
            msg = client.recv() => match msg {
                Some(msg) => writer.write_all(format!("{msg}\n").as_bytes()).await?,
                None => return Ok(()),
            },
        }
    }
}
