use std::net::{IpAddr, SocketAddr, UdpSocket};

use rust_chat::{Hub, LOGO, quic, tcp};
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
    let identity = std::env::var("CHAT_IDENTITY").unwrap_or_else(|_| "server-identitet.pem".into());
    let (endpoint, fingerprint) =
        quic::server_endpoint_with_identity(bound, std::path::Path::new(&identity))?;

    print_logo();
    print_connect_hints(bound);
    println!("Lytter på både TCP og UDP (QUIC) port {}.", bound.port());
    println!(
        "Serveridentitet i {identity}, fingeravtrykk: {}",
        quic::group_fingerprint(&fingerprint)
    );

    let history = std::env::var("CHAT_HISTORY").unwrap_or_else(|_| "chat-historikk.jsonl".into());
    let hub = Hub::with_history(std::path::Path::new(&history))?;
    println!("Historikk lagres i {history}.");
    let users = std::env::var("CHAT_USERS").unwrap_or_else(|_| "brukere.json".into());
    let dms = std::env::var("CHAT_DMS").unwrap_or_else(|_| "dm.jsonl".into());
    let shared = std::env::var("CHAT_SHARED").unwrap_or_else(|_| "felles.json".into());
    let files_dir = std::env::var("CHAT_FILES").unwrap_or_else(|_| "chat-filer".into());
    let mut limits = rust_chat::files::Limits::default();
    if let Some(mb) = std::env::var("CHAT_MAX_FILE_MB")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        limits.max_file = mb.saturating_mul(1024 * 1024);
    }
    let files = rust_chat::files::Files::open(std::path::Path::new(&files_dir), limits)?;
    println!("Filer lagres i {files_dir}.");
    let admins: Vec<String> = std::env::var("CHAT_ADMINS")
        .unwrap_or_default()
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect();
    let mut hub = hub
        .with_accounts(std::path::Path::new(&users), std::path::Path::new(&dms))?
        .with_shared(std::path::Path::new(&shared))?
        .with_files(files);
    // Et navn ingen har registrert kan tas av hvem som helst, så det får ikke være admin.
    let (admins, missing): (Vec<String>, Vec<String>) =
        admins.into_iter().partition(|n| hub.account_exists(n));
    for name in missing {
        println!(
            "[!] CHAT_ADMINS: {name} er ikke registrert, så navnet er ikke administrator. Registrer det og start på nytt."
        );
    }
    hub = hub.with_admins(&admins);
    if admins.is_empty() {
        println!("Ingen administratorer. Sett CHAT_ADMINS=navn for å kunne moderere.");
    }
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
    tokio::try_join!(tcp::run(listener, hub.clone()), quic::run(endpoint, hub))?;
    Ok(())
}
