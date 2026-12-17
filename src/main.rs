use rust_chat::{Hub, LOGO, tcp};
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = std::env::var("CHAT_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = TcpListener::bind(&addr).await?;
    print_logo();
    println!("Chat-server lytter på {addr}");
    println!("Koble til med: cargo run --bin client   (eller: nc {addr})");
    tcp::run(listener, Hub::new()).await
}
