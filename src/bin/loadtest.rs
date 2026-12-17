//! Lasttest: starter en server i samme prosess, kobler til mange klienter
//! og måler hvor lang tid det tar fra en melding sendes til alle har fått den.
//!
//! Kjør: `cargo run --release --bin loadtest -- [klienter] [meldinger per klient]`
//! (standard 200 og 10). Én melding går til alle de andre,
//! så 1000 klienter × 10 meldinger gir nesten 10 millioner leveringer. Ved mange klienter: øk grensen for åpne filer med `ulimit -n 10000`.

use std::time::{Duration, Instant};

use rust_chat::{Hub, tcp};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Barrier, mpsc};

/// Pause mellom meldinger fra hver klient: holder oss under spamgrensen (15 per 5 s).
const SEND_EVERY: Duration = Duration::from_millis(400);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let clients: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(200);
    let per_client: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(10);

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    rust_chat::set_quiet(true);
    tokio::spawn(tcp::run(listener, Hub::new()));

    println!("🦀 Lasttest: {clients} klienter × {per_client} meldinger mot {addr}");
    let start = Instant::now();
    let (lat_tx, mut lat_rx) = mpsc::unbounded_channel::<u64>();
    let ready = std::sync::Arc::new(Barrier::new(clients));

    // Koble til én og én: tusen samtidige forsøk sprenger køen hos operativsystemet.
    let connect_start = Instant::now();
    let mut sockets = Vec::with_capacity(clients);
    for _ in 0..clients {
        sockets.push(TcpStream::connect(addr).await?);
    }
    let connect_time = connect_start.elapsed();
    let expected = clients * per_client * (clients - 1);

    let mut tasks = Vec::new();
    for socket in sockets {
        let lat_tx = lat_tx.clone();
        let ready = ready.clone();
        tasks.push(tokio::spawn(async move {
            let (r, mut w) = socket.into_split();
            let mut lines = BufReader::new(r).lines();
            // Vent til alle er koblet til, så ingen går glipp av meldinger.
            ready.wait().await;

            let reader = tokio::spawn(async move {
                let mut got = 0;
                while got < per_client * (clients - 1) {
                    let Ok(Ok(Some(line))) =
                        tokio::time::timeout(Duration::from_secs(10), lines.next_line()).await
                    else {
                        break;
                    };
                    // Linjen ser ut som «gjest-7: ping 123456» (mikrosekunder siden start).
                    if let Some(us) = line
                        .rsplit("ping ")
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                    {
                        let now = start.elapsed().as_micros() as u64;
                        let _ = lat_tx.send(now.saturating_sub(us));
                        got += 1;
                    }
                }
            });

            // Spre sendingen litt, så ikke alle sender i nøyaktig samme øyeblikk.
            tokio::time::sleep(Duration::from_millis(rand::random_range(0..400))).await;
            for _ in 0..per_client {
                let us = start.elapsed().as_micros();
                w.write_all(format!("ping {us}\n").as_bytes()).await?;
                tokio::time::sleep(SEND_EVERY).await;
            }
            reader.await?;
            anyhow::Ok(())
        }));
    }
    drop(lat_tx);
    let send_start = Instant::now();

    let mut latencies = Vec::with_capacity(expected);
    while let Some(us) = lat_rx.recv().await {
        latencies.push(us);
    }
    let elapsed = send_start.elapsed();
    for t in tasks {
        t.await??;
    }

    latencies.sort_unstable();
    let pct = |p: f64| -> f64 {
        let i = ((latencies.len() as f64 * p) as usize).min(latencies.len().saturating_sub(1));
        latencies.get(i).copied().unwrap_or(0) as f64 / 1000.0
    };
    println!(
        "Tilkoblet {clients} klienter på {:.0} ms",
        connect_time.as_secs_f64() * 1000.0
    );
    println!(
        "Leverte {} av {expected} meldinger ({:.0} leveringer/s)",
        latencies.len(),
        latencies.len() as f64 / elapsed.as_secs_f64()
    );
    println!(
        "Ventetid: median {:.2} ms · p99 {:.2} ms · maks {:.2} ms",
        pct(0.5),
        pct(0.99),
        pct(1.0)
    );
    Ok(())
}
