//! Ryddig avslutning: klientene får beskjed, tilkoblingen lukkes og alt er lagret.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use rust_chat::{Hub, net, quic, tcp};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

/// Leser til serveren lukker, og gir alt som kom.
async fn read_to_end(reader: &mut net::Reader) -> String {
    let mut all = String::new();
    timeout(Duration::from_secs(5), async {
        while matches!(reader.read_line(&mut all).await, Ok(n) if n > 0) {}
    })
    .await
    .expect("serveren lukket ikke");
    all
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_are_told_and_everything_is_saved() {
    let dir = std::env::temp_dir().join(format!("rust-chat-stopp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let history = dir.join("h.jsonl");
    let hub = Hub::with_history(&history).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let tcp_addr = listener.local_addr().unwrap();
    let endpoint = quic::server_endpoint("127.0.0.1:0".parse::<SocketAddr>().unwrap()).unwrap();
    let udp_addr = endpoint.local_addr().unwrap();
    let tcp_server = tokio::spawn(tcp::run(listener, hub.clone()));
    let quic_server = tokio::spawn(quic::run(endpoint, hub.clone()));

    let mut a = net::connect(&tcp_addr.to_string()).await.unwrap();
    let mut b = net::connect(&format!("udp://{udp_addr}")).await.unwrap();
    a.writer.write_all(b"husk meg\n").await.unwrap();
    // Den andre ser meldingen, så vi vet at den har nådd serveren.
    let mut line = String::new();
    while !line.contains("husk meg") {
        line.clear();
        timeout(Duration::from_secs(5), b.reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
    }

    let start = Instant::now();
    let clients = tokio::spawn(async move {
        // Klientene legger på når serveren lukker, slik appen gjør.
        let tcp_text = read_to_end(&mut a.reader).await;
        drop(a);
        (tcp_text, read_to_end(&mut b.reader).await)
    });
    hub.shutdown().await;
    assert!(start.elapsed() < Duration::from_secs(5));
    let (tcp_text, udp_text) = clients.await.unwrap();
    for text in [tcp_text, udp_text] {
        assert!(text.contains("Serveren starter på nytt"), "{text}");
    }
    assert_eq!(hub.user_count(), 0);
    tcp_server.await.unwrap().unwrap();
    quic_server.await.unwrap().unwrap();
    assert!(
        tokio::net::TcpStream::connect(tcp_addr).await.is_err(),
        "tar fortsatt imot"
    );
    let saved = std::fs::read_to_string(&history).unwrap();
    assert!(saved.contains("husk meg"));
    let _ = std::fs::remove_dir_all(&dir);
}
