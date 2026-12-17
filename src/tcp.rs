//! TCP-transporten: `nc localhost 8080` eller terminalklienten.

use tokio::net::TcpListener;

use crate::{Hub, session};

/// Tar imot TCP-tilkoblinger for alltid og starter én oppgave per klient.
pub async fn run(listener: TcpListener, hub: Hub) -> anyhow::Result<()> {
    loop {
        let (socket, addr) = listener.accept().await?;
        println!("[+] tcp  {addr} koblet til");
        let hub = hub.clone();
        tokio::spawn(async move {
            let (reader, writer) = socket.into_split();
            if let Err(e) = session::serve(reader, writer, hub).await {
                eprintln!("[!] tcp  {addr}: {e}");
            }
            println!("[-] tcp  {addr} koblet fra");
        });
    }
}
