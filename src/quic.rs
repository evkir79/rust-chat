//! QUIC-transporten: chat over UDP, f.eks. gjennom en UDP-tunnel (playit).
//!
//! QUIC gir det samme som TCP (alt kommer fram, i riktig rekkefølge) og er
//! alltid kryptert med TLS. Hver klient åpner én toveis strøm, og den
//! behandles nøyaktig som en TCP-tilkobling av [`session::serve`].
//!
//! Sertifikat: serveren lager et selvsignert sertifikat ved oppstart, og
//! klienten godtar hvilket som helst sertifikat. Trafikken er altså kryptert,
//! men klienten sjekker ikke *hvem* serveren er. Godt nok for en hobbychat.

use std::net::SocketAddr;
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
fn transport() -> Arc<TransportConfig> {
    let mut t = TransportConfig::default();
    t.keep_alive_interval(Some(Duration::from_secs(5)));
    t.max_idle_timeout(Some(
        Duration::from_secs(30).try_into().expect("gyldig tid"),
    ));
    Arc::new(t)
}

/// Lager et QUIC-endepunkt som lytter på `addr` med et nytt, selvsignert sertifikat.
pub fn server_endpoint(addr: SocketAddr) -> anyhow::Result<Endpoint> {
    let cert = rcgen::generate_simple_self_signed(vec![SERVER_NAME.into()])?;
    let cert_der = CertificateDer::from(cert.cert);
    let key = PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());

    let tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key.into())?;
    let mut config = ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(tls)?,
    ));
    config.transport_config(transport());
    Endpoint::server(config, addr).context("kunne ikke åpne UDP-porten")
}

/// Tar imot QUIC-tilkoblinger for alltid og starter én oppgave per klient.
pub async fn run(endpoint: Endpoint, hub: Hub) -> anyhow::Result<()> {
    while let Some(incoming) = endpoint.accept().await {
        let hub = hub.clone();
        tokio::spawn(async move {
            let addr = incoming.remote_address();
            let result = async {
                let conn = incoming.await?;
                crate::log(format_args!("[+] udp  {addr} koblet til"));
                let (send, recv) = conn.accept_bi().await?;
                session::serve(recv, send, hub).await
            }
            .await;
            if let Err(e) = result {
                crate::log(format_args!("[!] udp  {addr}: {e}"));
            }
            crate::log(format_args!("[-] udp  {addr} koblet fra"));
        });
    }
    Ok(())
}

/// En åpen QUIC-forbindelse fra klientsiden. Endepunktet og forbindelsen
/// må leve så lenge strømmene brukes.
pub struct ClientConn {
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub send: SendStream,
    pub recv: RecvStream,
}

/// Kobler til en QUIC-server og åpner én toveis strøm.
pub async fn connect(addr: SocketAddr) -> anyhow::Result<ClientConn> {
    let tls = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(provider())))
        .with_no_client_auth();
    let mut config = ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls)?));
    config.transport_config(transport());

    let bind: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse()?
    } else {
        "0.0.0.0:0".parse()?
    };
    let mut endpoint = Endpoint::client(bind)?;
    endpoint.set_default_client_config(config);

    let connection = endpoint.connect(addr, SERVER_NAME)?.await?;
    let (send, recv) = connection.open_bi().await?;
    Ok(ClientConn {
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
