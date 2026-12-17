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
    let endpoint = quic::server_endpoint(bound)?;

    print_logo();
    print_connect_hints(bound);
    println!("Lytter på både TCP og UDP (QUIC) port {}.", bound.port());

    let hub = Hub::new();
    tokio::try_join!(tcp::run(listener, hub.clone()), quic::run(endpoint, hub))?;
    Ok(())
}
