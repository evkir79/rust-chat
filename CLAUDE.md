# rust-chat – notater for Claude

Læringsprosjekt og CV-prosjekt: asynkron chat-server i Rust med terminalklient. Eieren lærer Rust, så forklar nye konsepter kort når de dukker opp, og svar på norsk. Kun terminal: eieren vil ikke ha nettleserstøtte.

## Kommandoer
- Sjekk: `cargo check` (raskest), `cargo clippy --all-targets -- -D warnings`
- Test: `cargo test`
- Kjør server: `cargo run`; klient: `cargo run --bin client` (eller `nc localhost 8080`)
- Rust ligger i `/opt/homebrew/opt/rustup/bin` (Homebrew rustup)
- CI (GitHub Actions) kjører `cargo fmt --check`, clippy og testene

## Struktur
- `src/lib.rs`: `Hub` (broadcast-kanal + id-teller) og `Client` (`send`, `recv` som hopper over egne meldinger)
- `src/tcp.rs`: `run(listener, hub)` accept-loop og `handle_client` (`select!` over socket og `client.recv()`)
- `src/main.rs`: leser `CHAT_ADDR` (standard `127.0.0.1:8080`) og kaller `tcp::run`
- `src/bin/client.rs`: ratatui-klient. `App` (tilstand), `draw` (UI), `run` (hendelsesløkke: nettverk i tokio-oppgave, tastatur i egen tråd, begge via mpsc). Har en test som tegner til `TestBackend`
- `tests/broadcast.rs`: integrasjonstest over TCP

## Protokoll (foreløpig ren tekst)
- Server → klient: `Velkommen! Du er <addr>`, ellers `<addr>: <tekst>` eller `[mistet N meldinger]`
- Klient → server: én linje per melding

## Status
Steg 1 og terminalklienten er ferdige. Neste: steg 2 (brukernavn og rom). Veikartet står i README.md.

## Tokensparing
- Ikke les `target/` eller `Cargo.lock`.
- Les denne filen først; åpne bare kildefilene oppgaven trenger.
- Hold denne filen oppdatert (status, struktur, protokoll) etter hvert steg.
