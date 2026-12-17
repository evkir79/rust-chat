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
- `src/lib.rs`: `Hub` (broadcast av `Envelope{from_id, Event}`, `users: Mutex<BTreeMap<id, Profile>>`), `Client` (`input` tolker `/nick` `/farge` `/liste` `/hjelp` og returnerer privat svar; `recv` hopper over egne hendelser; `Drop` melder avgang). `COLORS`, `LOGO`, `validate_name`
- `src/session.rs`: `serve(reader, writer, hub)` generisk over `AsyncRead`/`AsyncWrite`; modus `Plain` (nc, ANSI-farger) eller `Tui` etter `/tui`; `format(mode, event)`
- `src/tcp.rs`: accept-loop → `session::serve`
- `src/quic.rs`: quinn. `server_endpoint` (selvsignert rcgen-sertifikat), `run` (accept → `accept_bi` → `session::serve`), `connect` (klient, `AcceptAnyCert`-verifier). rustls med `ring` (ikke aws-lc-rs: krever CMake/NASM på Windows). Keep-alive 5 s, idle 30 s
- `src/main.rs`: skriver logoen og tilkoblingshint, leser `CHAT_ADDR` (standard `127.0.0.1:8080`), kjører TCP og QUIC på samme portnummer
- `src/bin/client/`: `main.rs` (`connect`: `udp://`/`tcp://` eller TCP 3 s → QUIC 5 s; `handshake` sender `/tui` og venter på «Velkommen»; hendelsesløkke + tester), `app.rs` (`App`, `on_server_line`), `ui.rs` (`draw`: logo, logg, sidepanel, input, footer)
- `tests/broadcast.rs` (TCP, hjelpere `connect`, `expect_line`) og `tests/quic.rs` (QUIC ↔ TCP)

## Protokoll (TUI-modus, tabulatordelt)
- Klient → server: første linje `/tui`, deretter én melding/kommando per linje
- Server → klient: `ME\tnavn\tfarge`, `MSG\tnavn\tfarge\ttekst`, `SYS\ttekst`, `USERS\tnavn:farge\t…`
- Navn: 1–16 tegn, bokstaver/tall/`-`/`_` (så de aldri inneholder tab eller `:`)

## Status
Ferdig: TCP-chat, terminalklient, logo, `/nick`, `/farge`, brukerliste, QUIC over UDP, releaser for Windows/Mac/Linux. Neste: passord + rate limiting (før serveren eksponeres mer), så flere rom. Veikart i README.md.

## Tokensparing
- Ikke les `target/` eller `Cargo.lock`.
- Les denne filen først; åpne bare kildefilene oppgaven trenger.
- Hold denne filen oppdatert (status, struktur, protokoll) etter hvert steg.
