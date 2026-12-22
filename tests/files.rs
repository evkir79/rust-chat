//! Filoverføring over ekte TCP og QUIC, ved siden av chatten.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use rust_chat::files::{Files, Limits, Tuning, fetch_file, send_file};
use rust_chat::{Hub, quic, tcp};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(30);

struct Server {
    addr: SocketAddr,
    files: Files,
    dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// En ledig port for både TCP og UDP. Tester som kjører samtidig, kan ha tatt
/// det samme nummeret for UDP, og da prøver vi et nytt.
async fn both_ports() -> (TcpListener, quinn::Endpoint, SocketAddr) {
    for _ in 0..50 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        if let Ok(endpoint) = quic::server_endpoint(addr) {
            return (listener, endpoint, addr);
        }
    }
    panic!("fant ingen port som var ledig for både TCP og UDP");
}

async fn start(limits: Limits, tuning: Tuning) -> Server {
    let dir = std::env::temp_dir().join(format!("rust-chat-ft-{}", rand::random::<u64>()));
    let files = Files::open_with(&dir, limits, tuning).unwrap();
    let hub = Hub::new().with_files(files.clone());
    let (listener, endpoint, addr) = both_ports().await;
    tokio::spawn(tcp::run(listener, hub.clone()));
    tokio::spawn(quic::run(endpoint, hub));
    Server { addr, files, dir }
}

fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

async fn tcp_upload(s: &Server, ticket: &str, bytes: Vec<u8>) -> anyhow::Result<String> {
    let (r, w) = TcpStream::connect(s.addr).await?.into_split();
    let size = bytes.len() as u64;
    send_file(BufReader::new(r), w, ticket, &bytes[..], size, |_| {}).await
}

async fn tcp_download(s: &Server, id: &str) -> anyhow::Result<(String, Vec<u8>)> {
    let (r, w) = TcpStream::connect(s.addr).await?.into_split();
    let mut out = Vec::new();
    let got = fetch_file(BufReader::new(r), w, id, &mut out, u64::MAX, |_| {}).await?;
    Ok((got.name, out))
}

async fn quic_upload(s: &Server, ticket: &str, bytes: Vec<u8>) -> anyhow::Result<String> {
    let c = quic::connect(s.addr).await?;
    let size = bytes.len() as u64;
    let id = send_file(
        BufReader::new(c.recv),
        c.send,
        ticket,
        &bytes[..],
        size,
        |_| {},
    )
    .await?;
    drop(c.connection);
    Ok(id)
}

async fn quic_download(s: &Server, id: &str) -> anyhow::Result<(String, Vec<u8>)> {
    let c = quic::connect(s.addr).await?;
    let mut out = Vec::new();
    let got = fetch_file(
        BufReader::new(c.recv),
        c.send,
        id,
        &mut out,
        u64::MAX,
        |_| {},
    )
    .await?;
    drop(c.connection);
    Ok((got.name, out))
}

fn tmp_files(s: &Server) -> usize {
    std::fs::read_dir(&s.dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .count()
}

#[tokio::test]
async fn round_trip_over_tcp() {
    let s = start(Limits::default(), Tuning::default()).await;
    let bytes = data(3 * 1024 * 1024 + 17);
    let ticket = s
        .files
        .reserve("even", "../bilde.bin", bytes.len() as u64)
        .unwrap();
    let id = timeout(WAIT, tcp_upload(&s, &ticket, bytes.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s.files.get(&id).unwrap().owner, "even");
    let (name, got) = timeout(WAIT, tcp_download(&s, &id)).await.unwrap().unwrap();
    assert_eq!(name, "bilde.bin");
    assert!(got == bytes);
    assert_eq!(tmp_files(&s), 0);
}

#[tokio::test]
async fn round_trip_over_quic() {
    let s = start(Limits::default(), Tuning::default()).await;
    let bytes = data(3 * 1024 * 1024);
    let ticket = s
        .files
        .reserve("even", "q.bin", bytes.len() as u64)
        .unwrap();
    let id = timeout(WAIT, quic_upload(&s, &ticket, bytes.clone()))
        .await
        .unwrap()
        .unwrap();
    let (_, got) = timeout(WAIT, quic_download(&s, &id))
        .await
        .unwrap()
        .unwrap();
    assert!(got == bytes);
    // Samme fil kan hentes over TCP, og fra et startpunkt.
    let (r, w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut out = Vec::new();
    rust_chat::files::fetch_file_from(BufReader::new(r), w, &id, 1000, &mut out, u64::MAX, |_| {})
        .await
        .unwrap();
    assert!(out == bytes[1000..]);
}

#[tokio::test]
async fn early_disconnect_frees_quota_and_temp_file() {
    let limits = Limits {
        max_file: 1000,
        max_total: 10_000,
        max_per_owner: 1000,
    };
    let s = start(limits, Tuning::default()).await;
    let ticket = s.files.reserve("a", "x", 800).unwrap();
    assert!(s.files.reserve("a", "y", 800).is_err());
    let (r, mut w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut lines = BufReader::new(r);
    w.write_all(format!("/fil-opp {ticket}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    lines.read_line(&mut line).await.unwrap();
    assert_eq!(line, "KLAR 0\n");
    w.write_all(&data(100)).await.unwrap();
    drop(w);
    drop(lines);
    timeout(WAIT, async {
        loop {
            if s.files.reserve("a", "y", 800).is_ok() && tmp_files(&s) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("plassen ble ikke frigjort");
}

#[tokio::test]
async fn too_many_bytes_is_rejected() {
    let s = start(Limits::default(), Tuning::default()).await;
    let ticket = s.files.reserve("a", "x", 100).unwrap();
    let (r, mut w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut lines = BufReader::new(r);
    w.write_all(format!("/fil-opp {ticket}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    lines.read_line(&mut line).await.unwrap();
    w.write_all(&data(250)).await.unwrap();
    line.clear();
    timeout(WAIT, lines.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert!(line.starts_with("FEIL"), "{line}");
    assert_eq!(tmp_files(&s), 0);
    // Reservasjonen er frigjort.
    assert!(s.files.reserve("a", "x", 100).is_ok());
}

#[tokio::test]
async fn stalled_upload_times_out() {
    let tuning = Tuning {
        idle: Duration::from_millis(200),
        ..Tuning::default()
    };
    let s = start(Limits::default(), tuning).await;
    let ticket = s.files.reserve("a", "x", 100).unwrap();
    let (r, mut w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut lines = BufReader::new(r);
    w.write_all(format!("/fil-opp {ticket}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    lines.read_line(&mut line).await.unwrap();
    w.write_all(&data(10)).await.unwrap();
    line.clear();
    timeout(WAIT, lines.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert!(line.starts_with("FEIL"), "{line}");
    assert_eq!(tmp_files(&s), 0);
}

#[tokio::test]
async fn bad_reused_and_expired_tickets() {
    let tuning = Tuning {
        // Romslig nok til at den gyldige billetten rekkes på en treg maskin.
        ticket_ttl: Duration::from_secs(3),
        ..Tuning::default()
    };
    let s = start(Limits::default(), tuning).await;
    assert!(tcp_upload(&s, "nei", data(3)).await.is_err());
    assert!(tcp_upload(&s, &"0".repeat(32), data(3)).await.is_err());
    let ticket = s.files.reserve("a", "x", 3).unwrap();
    tcp_upload(&s, &ticket, data(3)).await.unwrap();
    let err = tcp_upload(&s, &ticket, data(3)).await.unwrap_err();
    assert!(err.to_string().contains("billett"), "{err}");
    let ticket = s.files.reserve("a", "x", 3).unwrap();
    tokio::time::sleep(tuning.ticket_ttl + Duration::from_millis(200)).await;
    assert!(tcp_upload(&s, &ticket, data(3)).await.is_err());
}

#[tokio::test]
async fn bad_download_ids() {
    let s = start(Limits::default(), Tuning::default()).await;
    for id in ["../x", &"A".repeat(32), "abc", &"b".repeat(32)] {
        assert!(tcp_download(&s, id).await.is_err(), "{id}");
    }
}

#[tokio::test]
async fn busy_when_too_many_transfers() {
    let tuning = Tuning {
        max_transfers: 1,
        ..Tuning::default()
    };
    let s = start(Limits::default(), tuning).await;
    let ticket = s.files.reserve("a", "x", 100).unwrap();
    let (r, mut w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut first = BufReader::new(r);
    w.write_all(format!("/fil-opp {ticket}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    first.read_line(&mut line).await.unwrap();
    let err = tcp_download(&s, &"c".repeat(32)).await.unwrap_err();
    assert!(err.to_string().contains("opptatt"), "{err}");
}

#[tokio::test]
async fn fetch_refuses_big_files_and_early_end() {
    let s = start(Limits::default(), Tuning::default()).await;
    let ticket = s.files.reserve("a", "x", 1000).unwrap();
    let id = tcp_upload(&s, &ticket, data(1000)).await.unwrap();
    let (r, w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut out = Vec::new();
    let err = fetch_file(BufReader::new(r), w, &id, &mut out, 999, |_| {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("for stor"));
    // En tjener som lyver om størrelsen og lukker for tidlig.
    let fake = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = fake.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut sock, _) = fake.accept().await.unwrap();
        let mut b = [0u8; 100];
        let _ = sock.read(&mut b).await;
        sock.write_all(b"OK 1000 x\nabc").await.unwrap();
    });
    let (r, w) = TcpStream::connect(addr).await.unwrap().into_split();
    let err = fetch_file(BufReader::new(r), w, &id, &mut Vec::new(), u64::MAX, |_| {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("lukket"), "{err}");
}

#[tokio::test]
async fn nc_client_gets_welcome_without_sending() {
    let s = start(Limits::default(), Tuning::default()).await;
    let (r, _w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut lines = BufReader::new(r).lines();
    let line = timeout(WAIT, lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(line.starts_with("Velkommen"));
}

#[tokio::test]
async fn partial_first_line_is_not_lost() {
    let s = start(Limits::default(), Tuning::default()).await;
    let (r, mut w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut lines = BufReader::new(r).lines();
    // Begynner som en filkommando, men er /json. Begge halvdelene må komme fram.
    w.write_all(b"/fil-").await.unwrap();
    let first = timeout(WAIT, lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(first.starts_with("Velkommen"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    w.write_all(b"x hei\n/json\n").await.unwrap();
    let mut seen = false;
    for _ in 0..8 {
        let line = timeout(WAIT, lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        seen |= line.starts_with('{');
        if seen {
            break;
        }
    }
    assert!(seen, "JSON-modus ble ikke slått på");
}

#[tokio::test]
async fn json_client_is_unaffected_and_transfers_are_invisible() {
    let s = start(Limits::default(), Tuning::default()).await;
    // Chat-klient på egen tilkobling.
    let (r, mut w) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut chat = BufReader::new(r).lines();
    w.write_all(b"/json\n").await.unwrap();
    let mut got_me = false;
    for _ in 0..6 {
        let line = timeout(WAIT, chat.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        got_me |= line.contains("\"me\"") || line.contains("gjest");
        if got_me {
            break;
        }
    }
    assert!(got_me);
    // Overføring med chatten i gang: en annen klient skriver midt i en opplasting.
    let bytes = data(1024 * 1024);
    let ticket = s.files.reserve("a", "x", bytes.len() as u64).unwrap();
    let (fr, mut fw) = TcpStream::connect(s.addr).await.unwrap().into_split();
    let mut fr = BufReader::new(fr);
    fw.write_all(format!("/fil-opp {ticket}\n").as_bytes())
        .await
        .unwrap();
    let mut line = String::new();
    fr.read_line(&mut line).await.unwrap();
    fw.write_all(&bytes[..500_000]).await.unwrap();
    w.write_all(b"hei midt i opplasting\n").await.unwrap();
    timeout(WAIT, async {
        loop {
            let line = chat.next_line().await.unwrap().unwrap();
            // Ingen «kom inn» fra filtilkoblingen.
            assert!(!line.contains("kom inn"), "{line}");
            if line.contains("hei midt i opplasting") {
                break;
            }
        }
    })
    .await
    .expect("chatten stoppet under opplastingen");
    fw.write_all(&bytes[500_000..]).await.unwrap();
    line.clear();
    fr.read_line(&mut line).await.unwrap();
    assert!(line.starts_with("OK "), "{line}");
    drop((fr, fw));
    // Heller ingen «gikk ut»/«kom inn» etterpå.
    assert!(
        timeout(Duration::from_millis(400), chat.next_line())
            .await
            .is_err()
    );
}
