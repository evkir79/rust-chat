# rust-chat – notater for Claude

Læringsprosjekt og CV-prosjekt: asynkron chat-server i Rust med terminalklient. Eieren lærer Rust, så forklar nye konsepter kort når de dukker opp, og svar på norsk. Kun terminal: eieren vil ikke ha nettleserstøtte. Visuell stil: «ANSI Shadow»-blokkbokstaver, oransje aksent, runde rammer.

## Kommandoer
- Sjekk: `cargo check` (raskest), `cargo clippy --all-targets -- -D warnings`
- Test: `cargo test` (skjermtestene printer skjermen med `-- --nocapture`)
- Kjør server: `cargo run`; klient: `cargo run --bin client` (eller `nc localhost 8080`)
- Rust ligger i `/opt/homebrew/opt/rustup/bin` (Homebrew rustup)
- CI (`.github/workflows/ci.yml`): fmt + clippy på Linux, `cargo test` på Linux, Windows og Mac
- Release (`.github/workflows/release.yml`): tag `v*` → bygger `rust-chat-client-*` og `rust-chat-server-*` for windows-x64, macos-arm64, linux-x64 og lager GitHub-release. Ny versjon: bump `version` i Cargo.toml, `git tag vX.Y.Z && git push origin vX.Y.Z`
- Klientens adresse: argument → `CHAT_ADDR` → spør (for dobbeltklikk); port 8080 legges til hvis den mangler
- Eierens venn bruker Windows og er på et annet nett. De bruker en gratis playit.gg-UDP-tunnel (TCP er Premium der) til port 8080 → klienten går over QUIC. Playit-agenten er bygd fra kilde i `~/Documents/GitHub/playit-agent` og kjører som macOS launch agent (`target/release/playit-cli uninstall` fjerner den). Tailscale er også installert som alternativ (Mac: 100.79.77.119)

## Struktur
- `src/hub.rs`: `Hub` (én `Mutex<State>` med brukere/rom/historikk/spill/tegnebrett; én broadcast av `Envelope{from_id, target: Everyone|Room|User, event}`), `Client` (`input` → kommandoer, returnerer svar kun til avsender; `room` caches i `Client` så `recv`/`try_recv` ikke låser; `Drop` melder avgang). `enable_bot`/`ask_bot`
- `src/protocol.rs`: `Event` (serde, `#[serde(tag = "t")]`), `Profile`, `RoomInfo`, `Ttt`, `CANVAS_W/H`, `encode_image`/`decode_image`
- `src/session.rs`: `serve` generisk over `AsyncRead`/`AsyncWrite`; moduser `Plain` (nc), `Json` (`/json`, ny klient), `Legacy` (`/tui`, klienter v0.1–v0.2). Spamgrense 15 linjer/5 s (ikke `/pixel`, `/typing`, `/key`), maks linje 32 kB, samler ventende hendelser i én skriving
- `src/accounts.rs`: `Accounts` (kontoer i `brukere.json` (`CHAT_USERS`), argon2id-hash, innloggingsnøkler lagret som SHA-256, DM-er som JSON-linjer i `dm.jsonl` (`CHAT_DMS`), uleste via `last_read`). Hub: `Target::Account`, kommandoer `/registrer /logginn /token /loggut /dm`; hendelser `LoggedIn LoggedOut Conversations Dms`. Klienten lagrer token + e2e-nøkkel i `~/.config/rust-chat/` (`src/bin/client/config.rs`)
- `src/history.rs` (JSON-linjer på disk, `CHAT_HISTORY`, standard `chat-historikk.jsonl`), `src/games.rs` (terning, mynt, 8ball, `Ttt`), `src/e2e.rs` (X25519 + ChaCha20-Poly1305, `e2e:`-prefiks), `src/bot.rs` (Claude via reqwest, `ANTHROPIC_API_KEY`, `CLAUDE_MODEL`, standard `claude-opus-5-5`, effort low, `fallbacks: "default"`)
- `src/lib.rs`: `COLORS`, `LOGO`, `validate_name`, `validate_room`, `color_index`, `set_quiet`/`log`
- `src/tcp.rs`, `src/quic.rs`: transporter. rustls med `ring` (ikke aws-lc-rs: krever CMake/NASM på Windows); reqwest bygges med `rustls-no-provider` og bruker samme ring-leverandør
- `src/main.rs`: logo, hint, `CHAT_ADDR`, historikk, bot, TCP + QUIC på samme port
- `src/bin/client/`: `main.rs` (tilkobling, hendelsesløkke med tast/mus/tikk, lokale kommandoer `/tema /tegn /bilde /emsg /nøkkel /avslutt`), `app.rs` (`App`, `on_event`, Tab-fullføring, historikk), `ui.rs` (`layout` brukes også til museklikk, intro, logg med rulling, rom, spill, tegnebrett), `markup.rs` (emoji, markdown, wrap), `theme.rs`
- `src/bin/loadtest.rs`: `cargo run --release --bin loadtest -- 1000 10` (trenger `ulimit -n 10000`)
- Tester: enhetstester i modulene, `tests/broadcast.rs` (TCP, gammel protokoll), `tests/quic.rs`, `tests/json.rs` (rom, spill, kryptering, typing)

## Protokoll
- Klient → server: alltid ren tekst, én melding eller `/kommando` per linje. Interne kommandoer: `/json`, `/tui`, `/typing`, `/pixel x y [c]`, `/img w h hex`, `/key b64`, `/pubkey navn`, `/canvas`
- Server → klient i JSON-modus: én `Event` per linje. Etter `/json` og `/join` kommer et øyeblikksbilde: `me`, `users`, `rooms`, `history`, `game`, `canvas`
- Egne hendelser: `Typing` og `System` sendes aldri tilbake; egen `Chat` bare i JSON-modus
- Gammel modus: `ME\tnavn\tfarge`, `MSG\tnavn\tfarge\ttekst`, `SYS\ttekst`, `USERS\tnavn:farge\t…`

## Status
v0.3.3 (2026-12-17): versjonsnummeret vises i klienten (intro + bunnlinje). v0.3.2: faste brukere (/registrer, /logginn) med argon2id-hash og automatisk innlogging, lagrede DM-er (/dm) med uleste og offline-levering, Windows-nedlastingsguide. Tidligere (v0.3.1): rom, historikk, /msg, /emsg, /me, skriver-indikator, nevninger med pip, temaer, animert intro, markdown, emoji, rulling, Tab, terninger, tre på rad, bilder, tegnebrett, Claude-bot, kommandomeny, spamgrense, lasttest (1000 klienter, 638k leveringer/s). Neste: signering/Microsoft Store (usignert exe blokkeres av Smart App Control), graceful shutdown.

## Tokensparing
- Ikke les `target/` eller `Cargo.lock`.
- Les denne filen først; åpne bare kildefilene oppgaven trenger.
- Hold denne filen oppdatert (status, struktur, protokoll) etter hvert steg.
