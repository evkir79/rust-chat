//! QUIC over UDP og TCP havner i samme chat.

use std::net::SocketAddr;
use std::time::Duration;

use rust_chat::{Hub, quic, tcp};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(30);

/// Neste linje fra QUIC-strømmen, med tidsavbrudd.
async fn next(lines: &mut Lines<BufReader<quinn::RecvStream>>) -> String {
    timeout(WAIT, lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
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

#[tokio::test]
async fn quic_and_tcp_share_the_room() {
    let hub = Hub::new();
    // Samme portnummer for TCP og UDP, akkurat som i main.
    let (listener, endpoint, addr) = both_ports().await;
    tokio::spawn(tcp::run(listener, hub.clone()));
    tokio::spawn(quic::run(endpoint, hub));

    // QUIC-klient i TUI-modus. Klienten må skrive først for at strømmen skal åpnes.
    let mut q = timeout(WAIT, quic::connect(addr)).await.unwrap().unwrap();
    q.send.write_all(b"/tui\n").await.unwrap();
    let mut q_lines = BufReader::new(q.recv).lines();
    assert!(next(&mut q_lines).await.starts_with("Velkommen"));
    assert!(next(&mut q_lines).await.starts_with("ME\tgjest-1\t"));

    // TCP-klient sender en melding som QUIC-klienten skal få.
    let (r, mut w) = TcpStream::connect(addr).await.unwrap().into_split();
    let mut t_lines = BufReader::new(r).lines();
    t_lines.next_line().await.unwrap(); // velkomst
    w.write_all(b"hei over udp\n").await.unwrap();

    loop {
        let line = next(&mut q_lines).await;
        if line.starts_with("MSG\t") {
            assert!(line.ends_with("\thei over udp"), "uventet: {line}");
            break;
        }
    }

    // Og motsatt vei: QUIC -> TCP.
    q.send.write_all(b"hei over tcp\n").await.unwrap();
    let got = timeout(WAIT, async {
        loop {
            let line = t_lines.next_line().await.unwrap().unwrap();
            if line.contains("hei over tcp") {
                return line;
            }
        }
    })
    .await
    .unwrap();
    assert!(got.ends_with(": hei over tcp"));
    drop(q.connection);
}
