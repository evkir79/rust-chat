//! Tilkobling fra en klient til serveren, over TCP eller QUIC (UDP).
//! Brukes av både terminalklienten og skrivebordsappen.

use std::time::Duration;

use anyhow::{anyhow, bail};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::quic;

pub type Reader = Box<dyn AsyncBufRead + Unpin + Send>;
pub type Writer = Box<dyn AsyncWrite + Unpin + Send>;

const TCP_TIMEOUT: Duration = Duration::from_secs(3);
const QUIC_TIMEOUT: Duration = Duration::from_secs(5);

/// En åpen tilkobling til serveren, over TCP eller QUIC.
pub struct Link {
    pub reader: Reader,
    pub writer: Writer,
    /// Vises i statuslinja, f.eks. «1.2.3.4:8080 (UDP)».
    pub label: String,
    /// QUIC-endepunktet og -forbindelsen må leve så lenge strømmene brukes.
    pub quic: Option<(quinn::Endpoint, quinn::Connection)>,
}

/// Ber om TUI-formatet og venter på velkomstlinja. Først da vet vi at det
/// faktisk er en chat-server i andre enden.
async fn handshake(mut reader: Reader, mut writer: Writer) -> anyhow::Result<(Reader, Writer)> {
    writer.write_all(b"/json\n").await?;
    let wait_for_welcome = async {
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).await? == 0 {
                bail!("serveren lukket tilkoblingen");
            }
            if line.starts_with("Velkommen") {
                return Ok(());
            }
        }
    };
    timeout(TCP_TIMEOUT, wait_for_welcome)
        .await
        .map_err(|_| anyhow!("ingen svar fra chat-serveren"))??;
    Ok((reader, writer))
}

async fn connect_tcp(addr: &str) -> anyhow::Result<Link> {
    let stream = timeout(TCP_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| anyhow!("tidsavbrudd"))??;
    let (r, w) = stream.into_split();
    let (reader, writer) = handshake(Box::new(BufReader::new(r)), Box::new(w)).await?;
    Ok(Link {
        reader,
        writer,
        label: addr.to_string(),
        quic: None,
    })
}

async fn connect_quic(addr: &str) -> anyhow::Result<Link> {
    // Velg IPv4 hvis navnet har både IPv4- og IPv6-adresser.
    let target = tokio::net::lookup_host(addr)
        .await?
        .min_by_key(|a| a.is_ipv6())
        .ok_or_else(|| anyhow!("fant ingen adresse for {addr}"))?;
    let conn = timeout(QUIC_TIMEOUT, quic::connect(target))
        .await
        .map_err(|_| anyhow!("tidsavbrudd"))??;
    let (reader, writer) =
        handshake(Box::new(BufReader::new(conn.recv)), Box::new(conn.send)).await?;
    Ok(Link {
        reader,
        writer,
        label: format!("{addr} (UDP)"),
        quic: Some((conn.endpoint, conn.connection)),
    })
}

/// Kobler til med valgt transport, eller TCP først og så UDP.
pub async fn connect(input: &str) -> anyhow::Result<Link> {
    if let Some(addr) = input.strip_prefix("udp://") {
        return connect_quic(addr).await;
    }
    if let Some(addr) = input.strip_prefix("tcp://") {
        return connect_tcp(addr).await;
    }
    match connect_tcp(input).await {
        Ok(link) => Ok(link),
        Err(tcp_err) => connect_quic(input)
            .await
            .map_err(|udp_err| anyhow!("TCP: {tcp_err}. UDP: {udp_err}")),
    }
}

/// Den offentlige serveren som nedlastede klienter kobler til automatisk, så de
/// slipper å skrive inn noe. Kan byttes ved bygging: `RUST_CHAT_SERVER=… cargo build`.
pub const PUBLIC_SERVER: &str = match option_env!("RUST_CHAT_SERVER") {
    Some(addr) => addr,
    None => "udp://psychic-enlarge.tun.ply.gg:25393",
};

/// En server på samme maskin (`cargo run`).
pub const LOCAL_SERVER: &str = "127.0.0.1:8080";

/// Serveren klientene bruker når ingen annen er valgt.
pub const DEFAULT_ADDR: &str = PUBLIC_SERVER;
pub const DEFAULT_PORT: u16 = 8080;

/// Legger til standardporten hvis brukeren bare skrev en IP-adresse.
/// Et eventuelt `tcp://` eller `udp://` foran beholdes.
pub fn with_port(addr: &str) -> String {
    let addr = addr.trim();
    let (scheme, rest) = match addr.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), addr),
    };
    if rest.contains(':') {
        format!("{scheme}{rest}")
    } else {
        format!("{scheme}{rest}:{DEFAULT_PORT}")
    }
}

impl Link {
    /// Lukker QUIC-forbindelsen pent, så serveren ser at vi gikk med en gang.
    pub async fn close_quic(quic: Option<(quinn::Endpoint, quinn::Connection)>) {
        if let Some((endpoint, connection)) = quic {
            connection.close(0u32.into(), b"ha det");
            let _ = timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_default_port() {
        assert_eq!(with_port("192.168.10.213"), "192.168.10.213:8080");
        assert_eq!(with_port(" 10.0.0.5:9000\n"), "10.0.0.5:9000");
        assert_eq!(with_port("udp://10.0.0.5"), "udp://10.0.0.5:8080");
        assert_eq!(with_port("tcp://a.ply.gg:123"), "tcp://a.ply.gg:123");
    }

    /// Ekte tilkobling: klienten faller tilbake til UDP når bare QUIC svarer.
    #[tokio::test]
    async fn falls_back_to_quic() {
        let hub = crate::Hub::new();
        // Bare QUIC på denne porten; TCP-forsøket får «connection refused».
        let endpoint = quic::server_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
        let addr = endpoint.local_addr().unwrap();
        tokio::spawn(quic::run(endpoint, hub));

        let link = connect(&addr.to_string()).await.unwrap();
        assert!(link.label.ends_with("(UDP)"));
        assert!(link.quic.is_some());
    }
}
