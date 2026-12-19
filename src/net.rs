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

/// Serveren viser en annen identitet enn den vi husker for adressen.
/// Ingenting er sendt til den.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityChanged {
    pub addr: String,
    /// Det nye fingeravtrykket, som små hex-tegn uten mellomrom.
    pub fingerprint: String,
}

impl std::fmt::Display for IdentityChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Identiteten til serveren {} har endret seg (nytt fingeravtrykk: {}). \
             Det kan være en ny server, eller noen som utgir seg for å være den. \
             Ingenting ble sendt.",
            self.addr,
            quic::group_fingerprint(&self.fingerprint)
        )
    }
}

impl std::error::Error for IdentityChanged {}

/// Der festede fingeravtrykk ligger. Egen type, så tester slipper den ekte config-mappa.
pub trait PinStore: Sync {
    fn get(&self, addr: &str) -> Option<String>;
    fn set(&self, addr: &str, fingerprint: &str);
}

/// Festene i `kjente-servere.json`.
pub struct ConfigPins;

impl PinStore for ConfigPins {
    fn get(&self, addr: &str) -> Option<String> {
        crate::config::known_server(addr)
    }
    fn set(&self, addr: &str, fingerprint: &str) {
        crate::config::set_known_server(addr, Some(fingerprint));
    }
}

/// Nøkkelen en server festes under: adressen uten `udp://`.
pub fn pin_key(addr: &str) -> String {
    addr.trim().trim_start_matches("udp://").to_string()
}

/// Stoler på dette fingeravtrykket for adressen fra nå av.
pub fn trust(addr: &str, fingerprint: &str) {
    let fp: String = fingerprint
        .chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    crate::config::set_known_server(&pin_key(addr), Some(&fp));
}

/// Glemmer det festede fingeravtrykket for adressen.
pub fn forget(addr: &str) {
    crate::config::set_known_server(&pin_key(addr), None);
}

/// Hva vi gjør med en server vi nettopp har snakket TLS med.
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    /// Første gang, og serveren har en vedvarende identitet: fest den.
    Pin,
    /// Gammel server uten vedvarende identitet og uten fest: slipp inn, uten å feste.
    Allow,
    /// Samme identitet som sist.
    Ok,
    /// Endret identitet, eller en festet server som har mistet merket.
    Refuse,
}

pub fn decide(pinned: Option<&str>, fingerprint: &str, stable: bool) -> Decision {
    match pinned {
        None if stable => Decision::Pin,
        None => Decision::Allow,
        Some(p) if p == fingerprint && stable => Decision::Ok,
        Some(_) => Decision::Refuse,
    }
}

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

async fn open_tcp(addr: &str) -> anyhow::Result<Link> {
    let stream = timeout(TCP_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| anyhow!("tidsavbrudd"))??;
    let (r, w) = stream.into_split();
    Ok(Link {
        reader: Box::new(BufReader::new(r)),
        writer: Box::new(w),
        label: addr.to_string(),
        quic: None,
    })
}

async fn open_quic(addr: &str, pins: &dyn PinStore) -> anyhow::Result<Link> {
    let key = pin_key(addr);
    // Velg IPv4 hvis navnet har både IPv4- og IPv6-adresser.
    let target = tokio::net::lookup_host(addr)
        .await?
        .min_by_key(|a| a.is_ipv6())
        .ok_or_else(|| anyhow!("fant ingen adresse for {addr}"))?;
    let conn = timeout(
        QUIC_TIMEOUT,
        quic::connect_with(target, |peer| {
            match decide(pins.get(&key).as_deref(), &peer.fingerprint, peer.stable) {
                Decision::Pin => pins.set(&key, &peer.fingerprint),
                Decision::Allow | Decision::Ok => {}
                Decision::Refuse => {
                    return Err(IdentityChanged {
                        addr: key.clone(),
                        fingerprint: peer.fingerprint.clone(),
                    }
                    .into());
                }
            }
            Ok(())
        }),
    )
    .await
    .map_err(|_| anyhow!("tidsavbrudd"))??;
    Ok(Link {
        reader: Box::new(BufReader::new(conn.recv)),
        writer: Box::new(conn.send),
        label: format!("{addr} (UDP)"),
        quic: Some((conn.endpoint, conn.connection)),
    })
}

/// Gjør en rå tilkobling om til en chat-økt.
async fn chat(link: Link) -> anyhow::Result<Link> {
    let (reader, writer) = handshake(link.reader, link.writer).await?;
    Ok(Link {
        reader,
        writer,
        ..link
    })
}

async fn connect_tcp(addr: &str) -> anyhow::Result<Link> {
    chat(open_tcp(addr).await?).await
}

async fn connect_quic(addr: &str, pins: &dyn PinStore) -> anyhow::Result<Link> {
    chat(open_quic(addr, pins).await?).await
}

/// En egen tilkobling for én filoverføring, se [`crate::files`]. `label` er den
/// fra chat-tilkoblingen, så vi bruker samme transport og sjekker samme identitet.
pub async fn open_transfer(label: &str) -> anyhow::Result<Link> {
    match label.strip_suffix(" (UDP)") {
        Some(addr) => open_quic(addr, &ConfigPins).await,
        None => open_tcp(label).await,
    }
}

/// Kobler til med valgt transport, eller TCP først og så UDP.
/// Endret serveridentitet (UDP) gir feilen [`IdentityChanged`].
pub async fn connect(input: &str) -> anyhow::Result<Link> {
    connect_with(input, &ConfigPins).await
}

/// Som [`connect`], med egne festede fingeravtrykk (til tester).
pub async fn connect_with(input: &str, pins: &dyn PinStore) -> anyhow::Result<Link> {
    if let Some(addr) = input.strip_prefix("udp://") {
        return connect_quic(addr, pins).await;
    }
    if let Some(addr) = input.strip_prefix("tcp://") {
        return connect_tcp(addr).await;
    }
    match connect_tcp(input).await {
        Ok(link) => Ok(link),
        Err(tcp_err) => connect_quic(input, pins).await.map_err(|udp_err| {
            // Endret identitet må ikke gjemmes bak en TCP-feil.
            if udp_err.is::<IdentityChanged>() {
                udp_err
            } else {
                anyhow!("TCP: {tcp_err}. UDP: {udp_err}")
            }
        }),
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

        let link = connect_with(&addr.to_string(), &MemPins::default())
            .await
            .unwrap();
        assert!(link.label.ends_with("(UDP)"));
        assert!(link.quic.is_some());
    }

    use std::collections::BTreeMap;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemPins(Mutex<BTreeMap<String, String>>);

    impl PinStore for MemPins {
        fn get(&self, addr: &str) -> Option<String> {
            self.0.lock().unwrap().get(addr).cloned()
        }
        fn set(&self, addr: &str, fp: &str) {
            self.0.lock().unwrap().insert(addr.into(), fp.into());
        }
    }

    #[test]
    fn pin_policy() {
        assert_eq!(decide(None, "a", true), Decision::Pin);
        assert_eq!(decide(None, "a", false), Decision::Allow);
        assert_eq!(decide(Some("a"), "a", true), Decision::Ok);
        assert_eq!(decide(Some("a"), "b", true), Decision::Refuse);
        assert_eq!(decide(Some("a"), "b", false), Decision::Refuse);
        assert_eq!(decide(Some("a"), "a", false), Decision::Refuse);
    }

    #[test]
    fn pin_key_drops_scheme() {
        assert_eq!(pin_key("udp://h:1"), "h:1");
        assert_eq!(pin_key("h:1"), "h:1");
    }

    fn temp_identity(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rust-chat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("identitet.pem")
    }

    /// Første tilkobling fester serveren, og en annen identitet nektes før noe er sendt.
    #[tokio::test]
    async fn changed_identity_is_refused_before_any_data() {
        let path_a = temp_identity("a");
        let path_b = temp_identity("b");
        let (ep_a, fp_a) =
            quic::server_endpoint_with_identity("127.0.0.1:0".parse().unwrap(), &path_a).unwrap();
        let (ep_b, fp_b) =
            quic::server_endpoint_with_identity("127.0.0.1:0".parse().unwrap(), &path_b).unwrap();
        assert_ne!(fp_a, fp_b);
        let addr_a = ep_a.local_addr().unwrap().to_string();
        let addr_b = ep_b.local_addr().unwrap().to_string();
        tokio::spawn(quic::run(ep_a, crate::Hub::new()));
        // Server B teller alt som kommer inn på en strøm.
        let (seen_tx, seen_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let incoming = ep_b.accept().await.unwrap();
            let seen = match incoming.await {
                Ok(conn) => matches!(
                    tokio::time::timeout(WAIT_B, conn.accept_bi()).await,
                    Ok(Ok(_))
                ),
                Err(_) => false,
            };
            let _ = seen_tx.send(seen);
        });

        let pins = MemPins::default();
        let link = connect_with(&format!("udp://{addr_a}"), &pins)
            .await
            .unwrap();
        Link::close_quic(link.quic).await;
        assert_eq!(pins.get(&addr_a), Some(fp_a.clone()));

        // Samme adressenøkkel, annen identitet: A sitt avtrykk ligger på B sin adresse.
        pins.set(&addr_b, &fp_a);
        let err = connect_with(&format!("udp://{addr_b}"), &pins)
            .await
            .err()
            .expect("skal nektes");
        let changed = err.downcast_ref::<IdentityChanged>().expect("typet feil");
        assert_eq!(changed.fingerprint, fp_b);
        assert_eq!(changed.addr, addr_b);
        assert_eq!(pins.get(&addr_b), Some(fp_a), "festet er uendret");
        assert!(!seen_rx.await.unwrap(), "serveren fikk en strøm");

        // Uten skjema: TCP feiler først, men feilen skal fortsatt være typet.
        let (ep_c, _) =
            quic::server_endpoint_with_identity("127.0.0.1:0".parse().unwrap(), &path_b).unwrap();
        let addr_c = ep_c.local_addr().unwrap().to_string();
        tokio::spawn(quic::run(ep_c, crate::Hub::new()));
        pins.set(&addr_c, "00");
        let err = connect_with(&addr_c, &pins).await.err().unwrap();
        assert!(err.is::<IdentityChanged>());
    }

    const WAIT_B: Duration = Duration::from_millis(800);
}
