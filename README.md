# rust-chat

En asynkron chat-server i Rust, bygget på [tokio](https://tokio.rs). Mange klienter kan koble seg til samtidig, og meldinger sendes til alle i sanntid.

## Kjør

```bash
cargo run
```

Koble til fra to eller flere terminaler:

```bash
nc localhost 8080
```

Skriv en linje i én terminal, og den dukker opp i de andre. Adressen kan endres med `CHAT_ADDR=0.0.0.0:9000 cargo run`.

## Test

```bash
cargo test
```

## Arkitektur

- Én `tokio::spawn`-oppgave per klient.
- En `tokio::sync::broadcast`-kanal deler meldingene mellom alle oppgavene.
- Hver klientoppgave bruker `tokio::select!` til å lese fra socketen og fra kanalen samtidig.

## Veikart

- [x] **Steg 1:** TCP-chat med ett felles rom
- [ ] **Steg 2:** brukernavn og rom (`/nick`, `/join`, `/list`)
- [ ] **Steg 3:** JSON-protokoll med `serde` og en terminalklient med `ratatui`
- [ ] **Steg 4:** WebSockets med `axum` og en webklient
- [ ] **Steg 5:** meldingshistorikk (`sqlx` + Postgres/SQLite), innlogging (`argon2` + JWT), rate limiting, graceful shutdown, Docker og CI
- [ ] **Steg 6:** lasttest med 10 000+ klienter, skalering med Redis pub/sub
