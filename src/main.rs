use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::time::Duration;

use rust_chat::{Hub, LOGO, MAX_CONNECTIONS, MAX_PER_ADDRESS, quic, tcp};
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

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(serve());
    // En sikkerhetskopi midt i arbeidet får ikke holde igjen: den tas på nytt neste gang.
    runtime.shutdown_timeout(Duration::from_secs(1));
    result
}

/// Venter på Ctrl+C, og på Unix også SIGTERM (systemd og `docker stop`).
async fn stop_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = term.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

/// Et tall fra en miljøvariabel, eller standardverdien.
fn env_number(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(default)
}

async fn serve() -> anyhow::Result<()> {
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
        .with_files(files)
        .with_limits(
            env_number("CHAT_MAX_CONNECTIONS", MAX_CONNECTIONS),
            env_number("CHAT_MAX_PER_IP", MAX_PER_ADDRESS),
        );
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
    // Ved siden av kontoene som standard, så en testserver ikke blander seg med den ekte.
    let backup = std::env::var("CHAT_BACKUP").unwrap_or_else(|_| {
        let dir = std::path::Path::new(&users).with_file_name("sikkerhetskopi");
        dir.to_string_lossy().into_owned()
    });
    if backup.trim() == "av" {
        println!("Sikkerhetskopi er slått av.");
    } else {
        println!(
            "Daglig sikkerhetskopi i {backup} (de {} siste beholdes).",
            rust_chat::backup::KEEP
        );
        hub = hub.with_backup_dir(backup.clone().into());
        tokio::spawn(rust_chat::backup::run(rust_chat::backup::Plan {
            dir: backup.into(),
            data: vec![
                (users.into(), "brukere.json"),
                (dms.into(), "dm.jsonl"),
                (history.into(), "chat-historikk.jsonl"),
                (shared.into(), "felles.json"),
                (identity.into(), rust_chat::backup::KEY),
            ],
            files: files_dir.into(),
        }));
    }
    let listening = async {
        tokio::try_join!(
            tcp::run(listener, hub.clone()),
            quic::run(endpoint, hub.clone())
        )
    };
    tokio::select! {
        result = listening => {
            result?;
        }
        result = stop_signal() => {
            result?;
            println!("Stopper: sier fra til klientene og skriver ferdig.");
            hub.shutdown().await;
            println!("Stoppet.");
        }
    }
    Ok(())
}
