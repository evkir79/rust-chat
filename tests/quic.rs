//! QUIC over UDP og TCP havner i samme chat.

use std::time::Duration;

use rust_chat::{Hub, quic, tcp};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(3);

/// Neste linje fra QUIC-strømmen, med tidsavbrudd.
async fn next(lines: &mut Lines<BufReader<quinn::RecvStream>>) -> String {
    timeout(WAIT, lines.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn quic_and_tcp_share_the_room() {
    let hub = Hub::new();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    // Samme portnummer for TCP og UDP, akkurat som i main.
    let endpoint = quic::server_endpoint(addr).unwrap();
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
