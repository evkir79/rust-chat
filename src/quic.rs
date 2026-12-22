//! QUIC-transporten: chat over UDP, f.eks. gjennom en UDP-tunnel (playit).
//!
//! QUIC gir det samme som TCP (alt kommer fram, i riktig rekkefølge) og er
//! alltid kryptert med TLS. Hver klient åpner én toveis strøm, og den
//! behandles nøyaktig som en TCP-tilkobling av [`session::serve`].
//!
//! Sertifikat: serveren har et selvsignert sertifikat. Det kan ligge i en fil
//! og bli det samme hver gang (`server_endpoint_with_identity`). Klienten tar
//! imot hvilket som helst sertifikat i håndtrykket, men sjekker signaturen, og
//! `net` husker fingeravtrykket første gang og nekter om det senere endrer seg.

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use quinn::crypto::rustls::QuicClientConfig;
use quinn::{
    ClientConfig, Connection, Endpoint, RecvStream, SendStream, ServerConfig, TransportConfig,
};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

use crate::{Hub, session};

/// Navnet i sertifikatet; klienten bruker det samme ved tilkobling.
const SERVER_NAME: &str = "rust-chat";

/// Kryptobiblioteket. Vi bruker `ring` fordi alternativet (aws-lc-rs) krever
/// CMake og NASM for å bygges på Windows. `ring` mangler post-kvante-algoritmer,
/// derfor er funksjonen merket som foreldet i rustls.
#[allow(deprecated)]
pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Sender livstegn jevnlig, så tunneler og rutere ikke glemmer forbindelsen.
fn transport() -> TransportConfig {
    let mut t = TransportConfig::default();
    t.keep_alive_interval(Some(Duration::from_secs(5)));
    t.max_idle_timeout(Some(
        Duration::from_secs(30).try_into().expect("gyldig tid"),
    ));
    t
}

/// Minste og største mengde som får ligge på vei eller vente i sendebufferet.
const WINDOW: (u64, u64) = (32 * 1024, 8 * 1024 * 1024);

/// Holder sendekøen kort, så tale og chat ikke blir liggende bak en haug med
/// skjermbiter på en treg linje. Uten dette tar quinn imot opptil et megabyte
/// før skrivingen må vente. Vinduet følger det linjen faktisk tåler (litt over
/// metningsvinduet), så en rask linje ikke bremses. Blir aldri ferdig: kjøres
/// ved siden av tilkoblingen og slippes sammen med den.
pub async fn keep_queue_short(connection: Connection) {
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tick.tick().await;
        let cwnd = connection.stats().path.cwnd;
        let window = cwnd.saturating_add(cwnd / 4).saturating_add(16 * 1024);
        connection.set_send_window(window.clamp(WINDOW.0, WINDOW.1));
    }
}

/// Klienten åpner én strøm. Flere ville bare la den binde opp minne hos oss.
fn server_transport() -> Arc<TransportConfig> {
    let mut t = transport();
    t.max_concurrent_bidi_streams(1u8.into());
    t.max_concurrent_uni_streams(0u8.into());
    Arc::new(t)
}

/// Navnene som merker et vedvarende sertifikat. Gamle servere med engangssertifikat har dem ikke.
const STABLE_NAMES: [&str; 2] = [SERVER_NAME, "stabil.rust-chat"];

/// Setter opp endepunktet for et gitt sertifikat og en gitt nøkkel.
fn endpoint_for(
    addr: SocketAddr,
    cert_der: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
) -> anyhow::Result<Endpoint> {
    let tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key.into())?;
    let mut config = ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(tls)?,
    ));
    config.transport_config(server_transport());
    Endpoint::server(config, addr).context("kunne ikke åpne UDP-porten")
}

/// Lager et QUIC-endepunkt som lytter på `addr` med et nytt, selvsignert sertifikat.
pub fn server_endpoint(addr: SocketAddr) -> anyhow::Result<Endpoint> {
    let cert = rcgen::generate_simple_self_signed(vec![SERVER_NAME.into()])?;
    let cert_der = CertificateDer::from(cert.cert);
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    endpoint_for(addr, cert_der, key)
}

/// Som [`server_endpoint`], men sertifikatet og nøkkelen ligger i `path` og
/// er de samme neste gang. Finnes ikke filen, lages den (bare du kan lese den).
/// En fil som finnes men ikke kan leses, røres aldri. Gir også fingeravtrykket.
pub fn server_endpoint_with_identity(
    addr: SocketAddr,
    path: &Path,
) -> anyhow::Result<(Endpoint, String)> {
    let (cert_der, key) = load_or_create_identity(path)?;
    let fingerprint = fingerprint(&cert_der);
    Ok((endpoint_for(addr, cert_der, key)?, fingerprint))
}

fn load_or_create_identity(
    path: &Path,
) -> anyhow::Result<(CertificateDer<'static>, PrivatePkcs8KeyDer<'static>)> {
    match std::fs::read_to_string(path) {
        Ok(text) => return parse_identity(&text, path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("kunne ikke lese {}", path.display())),
    }
    let key_pair = rcgen::KeyPair::generate()?;
    let params = rcgen::CertificateParams::new(STABLE_NAMES.map(String::from).to_vec())?;
    let cert = params.self_signed(&key_pair)?;
    let text = format!("{}{}", cert.pem(), key_pair.serialize_pem());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            use std::io::Write;
            file.write_all(text.as_bytes())
                .with_context(|| format!("kunne ikke skrive {}", path.display()))?;
        }
        // Noen andre rakk det før oss: bruk den som ligger der.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return parse_identity(&std::fs::read_to_string(path)?, path);
        }
        Err(e) => return Err(e).with_context(|| format!("kunne ikke lage {}", path.display())),
    }
    parse_identity(&text, path)
}

fn parse_identity(
    text: &str,
    path: &Path,
) -> anyhow::Result<(CertificateDer<'static>, PrivatePkcs8KeyDer<'static>)> {
    let bad = || {
        anyhow::anyhow!(
            "{} er ikke en gyldig serveridentitet. Filen er ikke endret; rett den eller flytt den vekk.",
            path.display()
        )
    };
    let cert = pem_block(text, "CERTIFICATE").ok_or_else(bad)?;
    let key = pem_block(text, "PRIVATE KEY").ok_or_else(bad)?;
    // Nøkkelen må kunne leses, ellers er filen ødelagt.
    rcgen::KeyPair::try_from(&PrivatePkcs8KeyDer::from(key.clone())).map_err(|_| bad())?;
    Ok((CertificateDer::from(cert), PrivatePkcs8KeyDer::from(key)))
}

/// Innholdet i den første PEM-blokken med denne typen.
fn pem_block(text: &str, label: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let from = text.find(&begin)? + begin.len();
    let to = from + text[from..].find(&end)?;
    let body: String = text[from..to].split_whitespace().collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// SHA-256 av sertifikatet, som små hex-tegn uten skilletegn.
pub fn fingerprint(cert: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(cert)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Fingeravtrykket i grupper på fire tegn, så det er lett å lese og sammenligne.
pub fn group_fingerprint(fp: &str) -> String {
    fp.as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Har sertifikatet merket for vedvarende identitet? Navnene ligger som ren
/// tekst i DER-dataene. Merket er ingen sikkerhet; det er festet (pin) som gjelder.
fn has_marker(cert: &[u8]) -> bool {
    let needle = STABLE_NAMES[1].as_bytes();
    cert.windows(needle.len()).any(|w| w == needle)
}

/// Det vi vet om serveren etter håndtrykket.
#[derive(Debug, Clone)]
pub struct Peer {
    pub fingerprint: String,
    pub stable: bool,
}

/// Så lenge har klienten på seg til å åpne strømmen etter håndtrykket.
const OPEN_STREAM: Duration = Duration::from_secs(10);

/// Tar imot QUIC-tilkoblinger til serveren stoppes og starter én oppgave per klient.
pub async fn run(endpoint: Endpoint, hub: Hub) -> anyhow::Result<()> {
    loop {
        let incoming = tokio::select! {
            incoming = endpoint.accept() => incoming,
            _ = hub.stopped() => return Ok(()),
        };
        let Some(incoming) = incoming else {
            return Ok(());
        };
        // Be avsenderen bevise at adressen er ekte før den får en plass.
        // Lokalt (også via en tunnel som playit) er adressen alltid ekte, og en
        // ekstra runde gir ingenting.
        let local = incoming.remote_address().ip().to_canonical().is_loopback();
        if !local && !incoming.remote_address_validated() {
            let _ = incoming.retry();
            continue;
        }
        let Some(permit) = hub.gate().enter(incoming.remote_address().ip()) else {
            incoming.refuse();
            continue;
        };
        let hub = hub.clone();
        tokio::spawn(async move {
            let addr = incoming.remote_address();
            let result = async {
                let conn = incoming.await?;
                crate::log(format_args!("[+] udp  {addr} koblet til"));
                let (send, recv) = tokio::time::timeout(OPEN_STREAM, conn.accept_bi())
                    .await
                    .context("åpnet ingen strøm")??;
                tokio::select! {
                    done = session::serve(recv, send, hub) => done,
                    () = keep_queue_short(conn.clone()) => Ok(()),
                }
            }
            .await;
            if let Err(e) = result {
                crate::log(format_args!("[!] udp  {addr}: {e}"));
            }
            crate::log(format_args!("[-] udp  {addr} koblet fra"));
            drop(permit);
        });
    }
}

/// En åpen QUIC-forbindelse fra klientsiden. Endepunktet og forbindelsen
/// må leve så lenge strømmene brukes.
pub struct ClientConn {
    pub peer: Peer,
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub send: SendStream,
    pub recv: RecvStream,
}

/// Kobler til en QUIC-server og åpner én toveis strøm, uten å sjekke hvem serveren er.
pub async fn connect(addr: SocketAddr) -> anyhow::Result<ClientConn> {
    connect_with(addr, |_| Ok(())).await
}

/// Som [`connect`], men `verify` får se serveren først. Sier den nei, lukkes
/// forbindelsen før noe er sendt. Signaturen i TLS-håndtrykket er alltid sjekket,
/// så serveren har bevist at den eier nøkkelen til sertifikatet.
pub async fn connect_with(
    addr: SocketAddr,
    verify: impl FnOnce(&Peer) -> anyhow::Result<()>,
) -> anyhow::Result<ClientConn> {
    let tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(provider())))
        .with_no_client_auth();
    let mut config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    config.transport_config(Arc::new(transport()));

    let bind: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse()?
    } else {
        "0.0.0.0:0".parse()?
    };
    let mut endpoint = Endpoint::client(bind)?;
    endpoint.set_default_client_config(config);

    let connection = endpoint.connect(addr, SERVER_NAME)?.await?;
    let cert = connection
        .peer_identity()
        .and_then(|id| id.downcast::<Vec<CertificateDer<'static>>>().ok())
        .and_then(|certs| certs.first().map(|c| c.as_ref().to_vec()))
        .context("serveren viste ikke noe sertifikat")?;
    let peer = Peer {
        fingerprint: fingerprint(&cert),
        stable: has_marker(&cert),
    };
    if let Err(e) = verify(&peer) {
        connection.close(1u32.into(), b"ukjent identitet");
        let _ = tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
        return Err(e);
    }
    let (send, recv) = connection.open_bi().await?;
    Ok(ClientConn {
        peer,
        endpoint,
        connection,
        send,
        recv,
    })
}

/// Godtar alle sertifikater, men sjekker fortsatt at signaturene stemmer.
#[derive(Debug)]
struct AcceptAnyCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rust-chat-q-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("identitet.pem")
    }

    #[tokio::test]
    async fn identity_persists_between_starts() {
        let path = temp_path("persist");
        let any = "127.0.0.1:0".parse().unwrap();
        let (_a, fp1) = server_endpoint_with_identity(any, &path).unwrap();
        let (_b, fp2) = server_endpoint_with_identity(any, &path).unwrap();
        assert_eq!(fp1, fp2);
        assert_eq!(fp1.len(), 64);
        // Merket er med i sertifikatet.
        let (cert, _) = load_or_create_identity(&path).unwrap();
        assert!(has_marker(&cert));
        assert!(!has_marker(&server_cert_for_test()));
    }

    fn server_cert_for_test() -> Vec<u8> {
        rcgen::generate_simple_self_signed(vec![SERVER_NAME.into()])
            .unwrap()
            .cert
            .der()
            .to_vec()
    }

    #[tokio::test]
    async fn corrupt_identity_is_an_error_and_untouched() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "dette er ikke et sertifikat").unwrap();
        let any = "127.0.0.1:0".parse().unwrap();
        assert!(server_endpoint_with_identity(any, &path).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "dette er ikke et sertifikat"
        );
        // Gyldig sertifikat med ødelagt nøkkel er også en feil.
        let good = temp_path("half");
        server_endpoint_with_identity(any, &good).unwrap();
        let text = std::fs::read_to_string(&good).unwrap();
        let cut = text.split("-----BEGIN PRIVATE KEY-----").next().unwrap();
        std::fs::write(&good, cut).unwrap();
        assert!(server_endpoint_with_identity(any, &good).is_err());
        assert_eq!(std::fs::read_to_string(&good).unwrap(), cut);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn identity_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("mode");
        server_endpoint_with_identity("127.0.0.1:0".parse().unwrap(), &path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn groups_fingerprint() {
        assert_eq!(group_fingerprint("abcdef012"), "abcd ef01 2");
    }
}
