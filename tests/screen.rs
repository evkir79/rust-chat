//! Skjermdeling over en ekte QUIC-forbindelse, mens chatten går som vanlig.

use std::time::Duration;

use rust_chat::net::{Link, connect};
use rust_chat::protocol::Event;
use rust_chat::{Hub, quic};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

async fn send(l: &mut Link, line: &str) {
    l.writer
        .write_all(format!("{line}\n").as_bytes())
        .await
        .unwrap();
}

async fn expect(l: &mut Link, pred: impl Fn(&Event) -> bool) -> Event {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let mut line = String::new();
            assert!(l.reader.read_line(&mut line).await.unwrap() > 0, "lukket");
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

#[tokio::test(flavor = "multi_thread")]
async fn screen_sharing_over_quic() {
    let endpoint = quic::server_endpoint("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = format!("udp://{}", endpoint.local_addr().unwrap());
    tokio::spawn(quic::run(endpoint, Hub::new()));

    let mut even = connect(&addr).await.unwrap();
    let mut kari = connect(&addr).await.unwrap();
    send(&mut even, "/registrer Even hemmelig1").await;
    expect(&mut even, |e| matches!(e, Event::LoggedIn { .. })).await;
    send(&mut even, "/skjerm").await;

    // Alle i rommet får vite at Even deler; bildene kommer først når noen ser på.
    expect(
        &mut kari,
        |e| matches!(e, Event::Screens { sharers } if sharers.len() == 1),
    )
    .await;
    send(&mut kari, "/skjerm se Even").await;
    expect(
        &mut even,
        |e| matches!(e, Event::Screens { sharers } if sharers[0].viewers == 1),
    )
    .await;

    // Store biter, og en vanlig melding midt i strømmen.
    let data = "Q".repeat(40_000);
    for x in 0..8 {
        send(&mut even, &format!("/s 1280 800 {} 0 {data}", x * 64)).await;
    }
    send(&mut even, "ser du skjermen?").await;
    for x in 0..8u16 {
        let e = expect(&mut kari, |e| matches!(e, Event::Screen { .. })).await;
        let Event::Screen {
            from,
            x: got,
            data: d,
            ..
        } = e
        else {
            unreachable!()
        };
        assert_eq!((from.as_str(), got, d.len()), ("Even", x * 64, data.len()));
    }
    // Etter stopp får ingen flere biter, selv om noen fortsatt sender.
    send(&mut even, "/skjerm av").await;
    expect(
        &mut kari,
        |e| matches!(e, Event::Screens { sharers } if sharers.is_empty()),
    )
    .await;
    send(&mut even, "/s 1280 800 0 0 QQQQ").await;
    send(&mut even, "ferdig").await;
    let next = expect(&mut kari, |e| {
        matches!(e, Event::Screen { .. })
            || matches!(e, Event::Chat { text, .. } if text == "ferdig")
    })
    .await;
    assert!(matches!(next, Event::Chat { .. }), "fikk bilde etter stopp");
}
