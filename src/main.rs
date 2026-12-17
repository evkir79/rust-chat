use std::net::{IpAddr, SocketAddr, UdpSocket};

use rust_chat::{Hub, LOGO, quic, tcp, web};
use tokio::net::TcpListener;

/// Skriver logoen med fylte blokker i oransje og skyggen i mørkere oransje.
fn print_logo() {
    for line in LOGO {
        let mut out = String::from("  ");
        for c in line.chars() {
            match c {
                '█' => out.push_str("\x1b[38;2;247;118;72m█"),
                ' ' => out.push(' '),
                _ => out.push_str(&format!("\x1b[38;2;150;70;45m{c}")),
            }
        }
        println!("{out}\x1b[0m");
    }
    println!();
}

/// Finner maskinens adresse på det lokale nettverket (f.eks. 192.168.x.x).
/// `connect` på en UDP-socket sender ingenting; den bare velger nettverkskort.
fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    Some(socket.local_addr().ok()?.ip())
}

/// Skriver hvordan man kobler til, med adresser man faktisk kan koble til.
fn print_connect_hints(bound: SocketAddr) {
    let port = bound.port();
    let local = if bound.ip().is_unspecified() {
        IpAddr::from([127, 0, 0, 1])
    } else {
        bound.ip()
    };
    println!("Chat-server lytter på {bound}");
    println!(
        "Koble til herfra:  cargo run --bin client {local}:{port}   (eller: nc {local} {port})"
    );
    if bound.ip().is_unspecified() {
        if let Some(ip) = lan_ip() {
            println!("Fra andre maskiner: rust-chat-client {ip}:{port}   (eller: nc {ip} {port})");
        }
    } else if bound.ip().is_loopback() {
        println!(
            "Bare denne maskinen kan koble til. Start med CHAT_ADDR=0.0.0.0:{port} for å slippe inn andre."
        );
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = std::env::var("CHAT_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = TcpListener::bind(&addr).await?;
    let bound = listener.local_addr()?;
    // QUIC lytter på samme portnummer, men over UDP (TCP og UDP har hver sine porter).
    let endpoint = quic::server_endpoint(bound)?;

    print_logo();
    print_connect_hints(bound);
    println!("Lytter på både TCP og UDP (QUIC) port {}.", bound.port());

    let history = std::env::var("CHAT_HISTORY").unwrap_or_else(|_| "chat-historikk.jsonl".into());
    let hub = Hub::with_history(std::path::Path::new(&history))?;
    println!("Historikk lagres i {history}.");
    let users = std::env::var("CHAT_USERS").unwrap_or_else(|_| "brukere.json".into());
    let dms = std::env::var("CHAT_DMS").unwrap_or_else(|_| "dm.jsonl".into());
    let mut hub = hub.with_accounts(std::path::Path::new(&users), std::path::Path::new(&dms))?;
    println!(
        "{} brukerkontoer i {users}, DM-er i {dms}.",
        hub.account_count()
    );
    match std::env::var("ANTHROPIC_API_KEY") {
        Ok(key) if !key.trim().is_empty() => {
            let bot =
                rust_chat::bot::Bot::new(key.trim().into(), std::env::var("CLAUDE_MODEL").ok())?;
            println!(
                "🤖 Claude-boten er på ({}). Skriv @claude i chatten.",
                bot.model()
            );
            hub.enable_bot(bot);
        }
        _ => println!("Claude-boten er av. Start med ANTHROPIC_API_KEY satt for å slå den på."),
    }
    // Nettklient: samme program serverer siden og en WebSocket på egen port.
    let web_addr = std::env::var("CHAT_WEB_ADDR").unwrap_or_else(|_| "127.0.0.1:8090".into());
    let web_listener = TcpListener::bind(&web_addr).await?;
    let web_bound = web_listener.local_addr()?;
    let web_host = if web_bound.ip().is_unspecified() {
        format!("127.0.0.1:{}", web_bound.port())
    } else {
        web_bound.to_string()
    };
    println!("🌐 Nettklient: åpne http://{web_host} i nettleseren.");

    tokio::try_join!(
        tcp::run(listener, hub.clone()),
        quic::run(endpoint, hub.clone()),
        web::run(web_listener, hub),
    )?;
    Ok(())
}
