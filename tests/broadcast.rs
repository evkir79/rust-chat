use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

async fn start_server() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(rust_chat::tcp::run(listener, rust_chat::Hub::new()));
    addr
}

#[tokio::test]
async fn message_reaches_other_client_but_not_sender() {
    let addr = start_server().await;

    let (a_read, mut a_write) = TcpStream::connect(addr).await.unwrap().into_split();
    let (b_read, _b_write) = TcpStream::connect(addr).await.unwrap().into_split();
    let mut a = BufReader::new(a_read).lines();
    let mut b = BufReader::new(b_read).lines();

    // Hopp over velkomstmeldingene.
    a.next_line().await.unwrap();
    b.next_line().await.unwrap();

    a_write.write_all(b"hei fra a\n").await.unwrap();

    let got = timeout(Duration::from_secs(2), b.next_line())
        .await
        .expect("b fikk ingen melding")
        .unwrap()
        .unwrap();
    assert!(got.ends_with(": hei fra a"), "uventet melding: {got}");

    // Avsenderen skal ikke få sin egen melding tilbake.
    assert!(
        timeout(Duration::from_millis(200), a.next_line())
            .await
            .is_err()
    );
}
