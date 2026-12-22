//! Demoserver: en egen, lokal chat med eksempelbrukere, til å vise fram appen.
//!
//! Alt ligger i minnet og på denne maskinen: ingen ekte kontoer, samtaler eller
//! tunneler er i bruk. Ola og Mia er skriptede og svarer ikke på ordentlig.
//! Kjøres av `scripts/demo.sh` og `scripts/test.sh`, som også åpner app-vinduene.
//! Argumenter: mappen for innstillinger, og porten (8090).

use std::path::PathBuf;
use std::time::Duration;

use rust_chat::files::{Files, Limits};
use rust_chat::hub::Client;
use rust_chat::{Event, Hub, quic, tcp};
use tokio::net::TcpListener;

const PORT: &str = "8090";

/// Lager en bruker med profilkort. Gir klienten og innloggingsnøkkelen.
fn person(hub: &Hub, name: &str, profile: &[&str]) -> (Client, String) {
    let mut c = hub.join();
    let password: String = format!("{:032x}", rand::random::<u128>());
    let token = c
        .input(&format!("/registrer {name} {password}"))
        .into_iter()
        .find_map(|e| match e {
            Event::LoggedIn { token, .. } => token,
            _ => None,
        })
        .unwrap_or_default();
    for line in profile {
        c.input(line);
    }
    (c, token)
}

/// Id-en til den siste meldingen i rommet.
fn last(c: &Client) -> u64 {
    c.room_snapshot()
        .iter()
        .find_map(|e| match e {
            Event::History { events } => events.iter().rev().find_map(|e| Some(e.extra()?.id)),
            _ => None,
        })
        .unwrap_or_default()
}

/// Innstillingene til et app-vindu som går rett inn som denne brukeren.
fn write_config(dir: &str, addr: &str, token: &str) -> anyhow::Result<()> {
    let dir = PathBuf::from(dir).join("rust-chat");
    std::fs::create_dir_all(&dir)?;
    let tokens = serde_json::json!({ addr: token });
    std::fs::write(dir.join("innlogging.json"), tokens.to_string())?;
    std::fs::write(dir.join("siste-server.txt"), addr)?;
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let dir = std::env::args().nth(1).unwrap_or("target/demo".into());
    let port = std::env::args().nth(2).unwrap_or(PORT.into());
    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr).await?;
    let endpoint = quic::server_endpoint(listener.local_addr()?)?;
    let store = PathBuf::from(&dir).join("server");
    std::fs::create_dir_all(&store)?;
    let hub = Hub::new()
        .with_shared(&store.join("felles.json"))?
        .with_files(Files::open(&store.join("filer"), Limits::default())?);
    rust_chat::set_quiet(true);

    let (mut even, even_token) = person(
        &hub,
        "Even",
        &[
            "/farge oransje",
            "/banner galakse",
            "/effekt stjerner",
            "/avatar 🦊",
            "/status bygger rust-chat",
            "/ramme radar",
            "/navnestil overgang",
            "/aksent2 #ffb000",
            "/bio Laget hele appen i Rust, fra nettverk til piksler.",
        ],
    );
    let (mut kari, kari_token) = person(
        &hub,
        "Kari",
        &[
            "/farge rosa",
            "/banner solnedgang",
            "/effekt konfetti",
            "/avatar 🎧",
            "/status designer",
            "/ramme regnbue",
            "/navnestil regnbue",
            "/skrivestil bølge",
            "/bio Farger, fonter og altfor mye kaffe ☕",
        ],
    );
    let (mut ola, _) = person(
        &hub,
        "Ola",
        &[
            "/farge cyan",
            "/banner hav",
            "/effekt bobler",
            "/avatar 🚀",
            "/status tester v2",
        ],
    );
    let (mut mia, _) = person(
        &hub,
        "Mia",
        &[
            "/farge lilla",
            "/banner neon",
            "/avatar 🌙",
            "/status i #design",
        ],
    );
    for line in ["/venn Kari", "/venn Ola"] {
        even.input(line);
    }
    kari.input("/venn Even");
    ola.input("/venn Even");
    mia.input("/venn Even");

    ola.input("God morgen! Er alle klare for visningen?");
    kari.input("Ja! Nytt **fargetema** er inne, prøv `/tema is`");
    let theme = last(&kari);
    ola.input(&format!("/reager {theme} 🔥 super"));
    even.input(&format!(
        "/svar {theme} Ser bra ut! Jeg deler skjermen om litt"
    ));
    kari.input("/avstemning Hva viser vi først? | Tale | Skjermdeling | Profilkort");
    ola.input(&format!("/reager {} 2️⃣", last(&ola)));
    ola.input("@Even kan du vise talechatten også?");
    ola.input("/roll 2d6");
    kari.input("/msg Even Skal vi ta en prat i #design etterpå?");
    mia.input("/join design");
    mia.input("Utkastet til ikonet ligger klart her");

    write_config(&format!("{dir}/even"), &addr, &even_token)?;
    write_config(&format!("{dir}/kari"), &addr, &kari_token)?;
    // Vinduene logger selv inn som Even og Kari.
    drop((even, kari));
    println!("Demoserveren kjører på {addr}. Ctrl+C stopper den.");

    // Litt liv mens man viser fram: en skriptet melding i ny og ne.
    tokio::spawn(async move {
        let lines = [
            "Den starter på under et sekund her 👀",
            "Profilkortene er favoritten min",
            "/me henter kaffe ☕",
            "Skjermdelingen er skarp, jeg kan lese koden din",
        ];
        for line in lines.iter().cycle() {
            tokio::time::sleep(Duration::from_secs(45)).await;
            ola.input("/typing");
            tokio::time::sleep(Duration::from_secs(2)).await;
            ola.input(line);
            mia.input("/typing");
        }
    });
    tokio::try_join!(tcp::run(listener, hub.clone()), quic::run(endpoint, hub))?;
    Ok(())
}
