# rust-chat – notater for Claude

Læringsprosjekt og CV-prosjekt: asynkron chat-server i Rust med en skrivebordsapp (egui) og en terminalklient. Eieren lærer Rust, så forklar nye konsepter kort når de dukker opp, og svar på norsk. Ingen nettleser og ingen HTML/CSS: eieren vil ha alt i Rust (en nettklient ble laget og fjernet igjen). Appen skal ligne Discord, men være raskere og lettere. Visuell stil: «ANSI Shadow»-blokkbokstaver, oransje aksent (#f77648), mørke flater, runde hjørner.

## Kommandoer
- Workspace: rotpakken `rust-chat` (server, lib, terminalklient) + `app/` (`rust-chat-app`, egui 0.38). Cargo-kommandoer i rota gjelder bare rotpakken; bruk `--workspace` eller `-p rust-chat-app`
- Sjekk: `cargo check --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all`
- Test: `cargo test --workspace` (skjermtestene printer skjermen med `-- --nocapture`)
- Kjør server: `cargo run`; app: `cargo run -p rust-chat-app --release`; terminal: `cargo run --bin client` (eller `nc localhost 8080`)
- Mac-app: `scripts/macos-app.sh [--installer]` lager `target/Rust Chat.app` (ikon fra `rust-chat-app --ikon fil.png`) og legger den i `~/Applications`
- Se appen uten å klikke: `RUST_CHAT_SHOT=fil.png RUST_CHAT_SHOT_VIEW=<friends|card:navn|editor|dm:navn|palette|fosfor:navn|login:navn:passord> rust-chat-app` tar skjermbilde etter ~5 s og avslutter (flere steg med komma, f.eks. `fosfor:grønn,dm:Kari`). Bruk `XDG_CONFIG_HOME` til en egen mappe så eierens innlogging ikke røres, og en testserver på annen port med `CHAT_USERS`/`CHAT_DMS`/`CHAT_HISTORY` i en midlertidig mappe
- Rust ligger i `/opt/homebrew/opt/rustup/bin` (Homebrew rustup)
- CI (`.github/workflows/ci.yml`): fmt + clippy på Linux, `cargo test` på Linux, Windows og Mac
- CI installerer libxkbcommon/wayland/xcb på Linux for egui
- Release (`.github/workflows/release.yml`): tag `v*` → bygger `rust-chat-app-*`, `rust-chat-client-*` og `rust-chat-server-*` for windows-x64, macos-arm64, linux-x64 (+ `Rust-Chat-macos-arm64.zip`) og lager GitHub-release. Ny versjon: bump `version` i Cargo.toml og app/Cargo.toml, `git tag vX.Y.Z && git push origin vX.Y.Z`
- Klientens adresse: argument → `CHAT_ADDR` → spør (for dobbeltklikk); port 8080 legges til hvis den mangler
- Eierens venn bruker Windows og er på et annet nett. De bruker en gratis playit.gg-UDP-tunnel (TCP er Premium der) til port 8080 → klienten går over QUIC. Playit-agenten er bygd fra kilde i `~/Documents/GitHub/playit-agent` og kjører som macOS launch agent (`target/release/playit-cli uninstall` fjerner den). Tailscale er også installert som alternativ (Mac: 100.79.77.119)

## Struktur
- `src/hub.rs`: `Hub` (én `Mutex<State>` med brukere/rom/historikk/spill/tegnebrett; én broadcast av `Envelope{from_id, target: Everyone|Room|User, event}`), `Client` (`input` → kommandoer, returnerer svar kun til avsender; `room` caches i `Client` så `recv`/`try_recv` ikke låser; `Drop` melder avgang). `enable_bot`/`ask_bot`
- `src/protocol.rs`: `Event` (serde, `#[serde(tag = "t")]`), `Profile`, `RoomInfo`, `Ttt`, `Card` (bio, status, avatar, banner, accent `#rrggbb`, effect), `Friend`, `BANNERS`, `EFFECTS`, `parse_accent`, `CANVAS_W/H`, `encode_image`/`decode_image`
- `src/session.rs`: `serve` generisk over `AsyncRead`/`AsyncWrite`; moduser `Plain` (nc), `Json` (`/json`, ny klient), `Legacy` (`/tui`, klienter v0.1–v0.2). Spamgrense 15 linjer/5 s (ikke `/pixel`, `/typing`, `/key`), maks linje 32 kB, samler ventende hendelser i én skriving
- `src/accounts.rs`: `Accounts` (kontoer i `brukere.json` (`CHAT_USERS`), argon2id-hash, innloggingsnøkler lagret som SHA-256, DM-er som JSON-linjer i `dm.jsonl` (`CHAT_DMS`), uleste via `last_read`, `card`, `friends`, `requests` (innkommende), `befriend`/`unfriend`). Hub: `Target::Account`, kommandoer `/registrer /logginn /token /loggut /dm /venn /uvenn /profil /kort /bio /status /avatar /banner /aksent /effekt`; hendelser `LoggedIn LoggedOut Conversations Dms Card Friends`. `presence_changed` sender ny venneliste til vennene ved inn-/utlogging og profilendring; `Card` sendes til alle ved endring (tekstklienter (`nc`, legacy) filtrerer bort uoppfordrede `Card`/`Friends` i `skip_own`)
- `src/net.rs` (`Link`, `connect` TCP→QUIC, `with_port`, `DEFAULT_ADDR`) og `src/config.rs` (token per server, e2e-nøkkel, `last_server`, i `~/.config/rust-chat/`), delt av app og terminal
- `app/src/`: `main.rs` (viewport; Mac: skjult tittellinje, `--ikon`), `net.rs` (tokio-tråd, `Cmd`/`NetMsg`, `request_repaint` per hendelse), `state.rs` (`Chat`, `View::{Room,Dm,Friends}`, `on_event`, `missing_cards` → `/kort a b c`), `app.rs` (`ChatApp`: boot-innlogging, statuslinje, hurtigtastlinje, sidebar med `boxed`-rammer, members/dm-profil, venner, modaler for kort/redigering, kommandopalett Ctrl+K (`Palette`/`Item`/`Action`), auto-reconnect, skjermbildekrok), `card.rs` (`draw_banner` med ░▒▓█ per rad som `LayoutJob`, ASCII-`draw_effect`, kvadratisk `draw_avatar`, `draw_card` som «mappe»), `messages.rs` (IRC-logg: tid, navnekolonne på 12 tegn, `-!-`/`*`, inverterte nevninger, skrivemaskin via `Msg::arrived`), `theme.rs` (terminal-noir: `Palette` rav/grønn/is, `p()` gir gjeldende farger, `set_palette`/`set_crt` lagres som `fosfor.txt`/`crt.txt` via `config::setting`, Hack-mono overalt, `frame_title`, `crt_overlay`, `glow`), `icon.rs`
- egui 0.38-API: `App::ui(&mut self, ui, frame)`, `egui::Panel::left/right/top/bottom(..).show(ui, ..)`, `Id::unique`, `ui.scope_id()`, `Frame::NONE`, `Margin` er i8, `TextEdit::frame(Frame)`. Tegn som ✦ og ✕ mangler i fontene: bruk ★ og ×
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
v0.5.0 (2026-12-17): appen redesignet som «terminal-noir» (fosforpaletter, CRT-lag, IRC-logg med skrivemaskin, boot-innlogging, ASCII-profilkort, Ctrl+K-palett). ~0 % CPU og ~40 MB i ro. Medlemslista viser hvert navn én gang.
v0.4.1 (2026-12-17): appen henger ikke lenger på «Kobler til …» ved feil innlogging, henter profilkort først etter innlogging, og viser en stripe når serveren er eldre enn v0.4.0 (svarer «Ukjent kommando /kort»).
v0.4.0 (2026-12-17): skrivebordsapp i egui (Discord-lignende, ~0,4 % CPU i ro), venner (forespørsler, pålogget-status), egne profilkort (banner, effekt, aksent, avatar, status, bio), nettklienten fjernet, `net`/`config` flyttet til lib, Mac-app med ikon (`~/Applications/Rust Chat.app`). Neste: uleste per rom, bilder/spill/tegnebrett i appen, signering.
v0.3.3 (2026-12-17): versjonsnummeret vises i klienten (intro + bunnlinje). v0.3.2: faste brukere (/registrer, /logginn) med argon2id-hash og automatisk innlogging, lagrede DM-er (/dm) med uleste og offline-levering, Windows-nedlastingsguide. Tidligere (v0.3.1): rom, historikk, /msg, /emsg, /me, skriver-indikator, nevninger med pip, temaer, animert intro, markdown, emoji, rulling, Tab, terninger, tre på rad, bilder, tegnebrett, Claude-bot, kommandomeny, spamgrense, lasttest (1000 klienter, 638k leveringer/s). Neste: signering/Microsoft Store (usignert exe blokkeres av Smart App Control), graceful shutdown.

## Tokensparing
- Ikke les `target/` eller `Cargo.lock`.
- Les denne filen først; åpne bare kildefilene oppgaven trenger.
- Hold denne filen oppdatert (status, struktur, protokoll) etter hvert steg.
