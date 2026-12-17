# rust-chat

En asynkron chat-server i Rust, bygget på [tokio](https://tokio.rs), med en egen terminalklient laget med [ratatui](https://ratatui.rs). Mange klienter kan koble seg til samtidig, og meldinger sendes til alle i sanntid.

```
 ▲ rust-chat                     ● tilkoblet 127.0.0.1:8080
╭ meldinger ───────────────────────────────────────────────╮
│ 18:34 • Du er koblet til som 127.0.0.1:5000              │
│ 18:34 127.0.0.1:6000  hei!                               │
│ 18:34 du  heisann                                        │
╰──────────────────────────────────────────────────────────╯
╭ ✎ melding ───────────────────────────────────────────────╮
│ skriver…                                                 │
╰──────────────────────────────────────────────────────────╯
 Enter send   Esc avslutt
```

## Kjør

Start serveren i én terminalfane:

```bash
cargo run
```

Åpne en ny fane (Cmd+T) for hver bruker og start klienten:

```bash
cargo run --bin client
```

Du kan også koble til med `nc localhost 8080`. Adressen endres med `CHAT_ADDR`, for eksempel `CHAT_ADDR=0.0.0.0:9000 cargo run`.

## Test

```bash
cargo test
```

## Arkitektur

- `Hub` (i `src/lib.rs`) er midtpunktet: en `tokio::sync::broadcast`-kanal som alle klienter deler. Hver klient får en `Client` med egen id, slik at den ikke får sine egne meldinger tilbake.
- `src/tcp.rs`: én `tokio::spawn`-oppgave per tilkobling, som bruker `tokio::select!` til å lese fra socketen og fra kanalen samtidig.
- `src/bin/client.rs`: terminalklienten. Nettverket leses i en tokio-oppgave og tastaturet i en egen tråd; begge sender hendelser til én kanal som UI-løkka tegner fra.

## Veikart

- [x] **Steg 1:** TCP-chat med ett felles rom
- [x] **Terminalklient** med ratatui
- [ ] **Steg 2:** brukernavn og rom (`/nick`, `/join`, `/list`)
- [ ] **Steg 3:** JSON-protokoll med `serde`, brukerliste i klienten
- [ ] **Steg 4:** meldingshistorikk (`sqlx` + SQLite), innlogging (`argon2`), rate limiting, graceful shutdown, Docker
- [ ] **Steg 5:** lasttest med 10 000+ klienter, skalering med Redis pub/sub
