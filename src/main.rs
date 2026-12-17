use rust_chat::{Hub, tcp};
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let addr = std::env::var("CHAT_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = TcpListener::bind(&addr).await?;
    println!("Chat-server lytter på {addr}");
    println!("Koble til med: cargo run --bin client   (eller: nc {addr})");
    tcp::run(listener, Hub::new()).await
}
