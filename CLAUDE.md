# rust-chat – notater for Claude

Læringsprosjekt og CV-prosjekt: asynkron chat-server i Rust. Eieren lærer Rust, så forklar nye konsepter kort når de dukker opp, og svar på norsk.

## Kommandoer
- Bygg/sjekk: `cargo check` (raskest), `cargo clippy`
- Test: `cargo test`
- Kjør: `cargo run`, koble til med `nc localhost 8080`
- Rust ligger i `/opt/homebrew/opt/rustup/bin` (Homebrew rustup)

## Struktur
- `src/lib.rs`: `run(listener)` (accept-loop) og `handle_client` (per klient, `select!` over socket og broadcast-kanal)
- `src/main.rs`: leser `CHAT_ADDR` (standard `127.0.0.1:8080`) og kaller `run`
- `tests/broadcast.rs`: integrasjonstest som starter serveren på port 0

## Status
Steg 1 ferdig. Neste: steg 2 (brukernavn og rom). Hele veikartet står i README.md.

## Tokensparing
- Ikke les `target/` eller `Cargo.lock`.
- Les denne filen og README.md først; åpne bare kildefilene som trengs for oppgaven.
- Hold denne filen oppdatert (status og struktur) etter hvert steg.
