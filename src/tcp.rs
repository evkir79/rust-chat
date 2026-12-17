//! TCP-transporten: `nc localhost 8080` eller terminalklienten.

use tokio::net::TcpListener;

use crate::{Hub, session};

/// Tar imot TCP-tilkoblinger for alltid og starter én oppgave per klient.
pub async fn run(listener: TcpListener, hub: Hub) -> anyhow::Result<()> {
    loop {
        let (socket, addr) = match listener.accept().await {
            Ok(conn) => conn,
            Err(e) => {
                // F.eks. «for mange åpne filer» eller en klient som ga opp underveis.
                // Det skal ikke stoppe serveren: vent litt og prøv igjen.
                eprintln!("[!] tcp  accept: {e}");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                continue;
            }
        };
        crate::log(format_args!("[+] tcp  {addr} koblet til"));
        let hub = hub.clone();
        tokio::spawn(async move {
            let (reader, writer) = socket.into_split();
            if let Err(e) = session::serve(reader, writer, hub).await {
                crate::log(format_args!("[!] tcp  {addr}: {e}"));
            }
            crate::log(format_args!("[-] tcp  {addr} koblet fra"));
        });
    }
}
