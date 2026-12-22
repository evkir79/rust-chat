//! Den nye JSON-protokollen: rom, spill, private og krypterte meldinger.

use std::time::Duration;

use rust_chat::e2e::Identity;
use rust_chat::protocol::Event;
use rust_chat::{Hub, tcp};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::TcpListener;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

struct Conn {
    lines: Lines<BufReader<OwnedReadHalf>>,
    w: OwnedWriteHalf,
}

impl Conn {
    async fn new(addr: std::net::SocketAddr, name: &str) -> Self {
        let (r, w) = tokio::net::TcpStream::connect(addr)
            .await
            .unwrap()
            .into_split();
        let mut c = Conn {
            lines: BufReader::new(r).lines(),
            w,
        };
        c.send("/json").await;
        c.send(&format!("/nick {name}")).await;
        c
    }

    async fn send(&mut self, line: &str) {
        self.w
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }

    /// Venter på første hendelse som passer.
    async fn expect(&mut self, pred: impl Fn(&Event) -> bool) -> Event {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let line = self.lines.next_line().await.unwrap().unwrap();
                if let Ok(e) = serde_json::from_str::<Event>(&line)
                    && pred(&e)
                {
                    return e;
                }
            }
        })
        .await
        .expect("fikk ikke forventet hendelse")
    }
}

#[tokio::test]
async fn rooms_games_and_encrypted_messages() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(tcp::run(listener, Hub::new()));

    let mut a = Conn::new(addr, "anna").await;
    a.expect(|e| matches!(e, Event::Me { profile, .. } if profile.name == "anna"))
        .await;
    let mut b = Conn::new(addr, "bjorn").await;
    b.expect(|e| matches!(e, Event::Me { profile, .. } if profile.name == "bjorn"))
        .await;

    // Nøklene sendes før stegene vi venter på, så serveren har dem når vi trenger dem.
    let (ia, ib) = (Identity::new(), Identity::new());
    a.send(&format!("/key {}", ia.public_b64())).await;
    b.send(&format!("/key {}", ib.public_b64())).await;

    // Begge går til #spill og spiller tre på rad.
    a.send("/join spill").await;
    a.expect(|e| matches!(e, Event::Me { room, .. } if room == "spill"))
        .await;
    b.send("/join spill").await;
    b.expect(|e| matches!(e, Event::Me { room, .. } if room == "spill"))
        .await;
    a.send("/ttt bjorn").await;
    for (who, cell) in [(0, 1), (1, 4), (0, 2), (1, 5), (0, 3)] {
        let c = if who == 0 { &mut a } else { &mut b };
        c.send(&format!("/ttt {cell}")).await;
        // Vent til trekket er gjort før neste spiller trekker.
        c.expect(|e| {
            matches!(e, Event::Game { game: Some(g) } if g.board.chars().nth(cell - 1) != Some(' '))
        })
        .await;
    }
    let won = b
        .expect(|e| matches!(e, Event::Game { game: Some(g) } if g.over))
        .await;
    let Event::Game { game: Some(g) } = won else {
        unreachable!()
    };
    assert_eq!(g.winner.as_deref(), Some("anna"));

    // Ende-til-ende-kryptert privatmelding: serveren ser bare chiffertekst.
    a.send("/pubkey bjorn").await;
    let Event::Key { key, .. } = a.expect(|e| matches!(e, Event::Key { .. })).await else {
        unreachable!()
    };
    let key = rust_chat::e2e::parse_key(&key).unwrap();
    a.send(&format!("/msg bjorn {}", ia.seal(&key, "hemmelig")))
        .await;
    let Event::Private { text, .. } = b.expect(|e| matches!(e, Event::Private { .. })).await else {
        unreachable!()
    };
    assert!(!text.contains("hemmelig"));
    assert_eq!(ib.open(&text, None).as_deref(), Some("hemmelig"));

    // «skriver …» når fram til den andre.
    a.send("/typing").await;
    b.expect(|e| matches!(e, Event::Typing { name } if name == "anna"))
        .await;
}
