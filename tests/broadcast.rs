//! Integrasjonstester: starter en ekte server og kobler til over TCP.

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

type Reader = Lines<BufReader<OwnedReadHalf>>;

async fn start_server() -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(rust_chat::tcp::run(listener, rust_chat::Hub::new()));
    addr
}

async fn connect(addr: std::net::SocketAddr) -> (Reader, OwnedWriteHalf) {
    let (r, w) = TcpStream::connect(addr).await.unwrap().into_split();
    let mut lines = BufReader::new(r).lines();
    lines.next_line().await.unwrap(); // velkomst
    (lines, w)
}

async fn send(w: &mut OwnedWriteHalf, line: &str) {
    w.write_all(format!("{line}\n").as_bytes()).await.unwrap();
}

/// Leser linjer til en av dem oppfyller `pred`, og returnerer den.
async fn expect_line(lines: &mut Reader, pred: impl Fn(&str) -> bool) -> String {
    timeout(Duration::from_secs(30), async {
        loop {
            let line = lines.next_line().await.unwrap().expect("tilkobling lukket");
            if pred(&line) {
                return line;
            }
        }
    })
    .await
    .expect("fikk ikke forventet linje")
}

/// Sjekker at ingen linje som oppfyller `pred` kommer innen kort tid.
async fn expect_no_line(lines: &mut Reader, pred: impl Fn(&str) -> bool) {
    let _ = timeout(Duration::from_millis(300), async {
        while let Ok(Some(line)) = lines.next_line().await {
            assert!(!pred(&line), "uventet linje: {line}");
        }
    })
    .await;
}

#[tokio::test]
async fn message_reaches_other_client_but_not_sender() {
    let addr = start_server().await;
    let (mut a, mut a_w) = connect(addr).await;
    let (mut b, _b_w) = connect(addr).await;

    send(&mut a_w, "hei fra a").await;

    expect_line(&mut b, |l| l.ends_with(": hei fra a")).await;
    expect_no_line(&mut a, |l| l.contains("hei fra a")).await;
}

#[tokio::test]
async fn tui_protocol_nick_and_color() {
    let addr = start_server().await;
    let (mut a, mut a_w) = connect(addr).await;
    let (mut b, mut b_w) = connect(addr).await;

    send(&mut a_w, "/tui").await;
    expect_line(&mut a, |l| l.starts_with("ME\tgjest-1\t")).await;

    // Navnebytte: A får bekreftelse og ny profil, B får beskjed.
    send(&mut a_w, "/nick even").await;
    expect_line(&mut a, |l| l == "SYS\tDu heter nå even").await;
    expect_line(&mut a, |l| l.starts_with("ME\teven\t")).await;
    expect_line(&mut b, |l| l.contains("gjest-1 heter nå even")).await;

    // Fargebytte vises i brukerlista.
    send(&mut a_w, "/farge lilla").await;
    expect_line(&mut a, |l| l == "ME\teven\tlilla").await;
    expect_line(&mut a, |l| {
        l.starts_with("USERS\t") && l.contains("even:lilla")
    })
    .await;

    // B kan ikke ta samme navn.
    send(&mut b_w, "/nick Even").await;
    expect_line(&mut b, |l| l.contains("Navnet Even er opptatt")).await;

    // Meldinger fra B kommer strukturert til A.
    send(&mut b_w, "hei even").await;
    expect_line(&mut a, |l| {
        l.starts_with("MSG\tgjest-2\t") && l.ends_with("\thei even")
    })
    .await;
}
