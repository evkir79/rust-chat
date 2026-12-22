//! TCP-transporten: `nc localhost 8080` eller terminalklienten.

use std::time::Duration;

use tokio::net::TcpListener;

use crate::{Hub, session};

/// Sendes før vi legger på når det er for mange tilkoblinger.
const FULL: &[u8] = "For mange tilkoblinger. Prøv igjen om litt.\n".as_bytes();

/// Oppdager klienter som forsvant uten å si fra (strømbrudd, mistet nett).
fn keep_alive(socket: &tokio::net::TcpStream) {
    let keep_alive = socket2::TcpKeepalive::new()
        .with_time(Duration::from_secs(60))
        .with_interval(Duration::from_secs(15));
    let _ = socket2::SockRef::from(socket).set_tcp_keepalive(&keep_alive);
}

/// Tar imot TCP-tilkoblinger til serveren stoppes og starter én oppgave per klient.
pub async fn run(listener: TcpListener, hub: Hub) -> anyhow::Result<()> {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            _ = hub.stopped() => return Ok(()),
        };
        let (socket, addr) = match accepted {
            Ok(conn) => conn,
            Err(e) => {
                // F.eks. «for mange åpne filer» eller en klient som ga opp underveis.
                // Det skal ikke stoppe serveren: vent litt og prøv igjen.
                eprintln!("[!] tcp  accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let Some(permit) = hub.gate().enter(addr.ip()) else {
            let _ = socket.try_write(FULL);
            continue;
        };
        keep_alive(&socket);
        crate::log(format_args!("[+] tcp  {addr} koblet til"));
        let hub = hub.clone();
        tokio::spawn(async move {
            let (reader, writer) = socket.into_split();
            if let Err(e) = session::serve(reader, writer, hub).await {
                crate::log(format_args!("[!] tcp  {addr}: {e}"));
            }
            crate::log(format_args!("[-] tcp  {addr} koblet fra"));
            drop(permit);
        });
    }
}
