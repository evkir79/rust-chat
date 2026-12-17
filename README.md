# rust-chat

En asynkron chat-server i Rust, bygget på [tokio](https://tokio.rs), med en egen terminalklient laget med [ratatui](https://ratatui.rs). Mange klienter kan koble seg til samtidig, velge navn og farge, og se hvem som er pålogget.

```
     ██████╗ ██╗   ██╗███████╗████████╗     ██████╗██╗  ██╗ █████╗ ████████╗
     ██╔══██╗██║   ██║██╔════╝╚══██╔══╝    ██╔════╝██║  ██║██╔══██╗╚══██╔══╝
     ██████╔╝██║   ██║███████╗   ██║       ██║     ███████║███████║   ██║
     ██╔══██╗██║   ██║╚════██║   ██║       ██║     ██╔══██║██╔══██║   ██║
     ██║  ██║╚██████╔╝███████║   ██║       ╚██████╗██║  ██║██║  ██║   ██║
     ╚═╝  ╚═╝ ╚═════╝ ╚══════╝   ╚═╝        ╚═════╝╚═╝  ╚═╝╚═╝  ╚═╝   ╚═╝

╭ meldinger ───────────────────────────────────────────╮╭ pålogget (3) ────────╮
│ 18:46 • kari kom inn                                 ││ ● even (deg)         │
│ 18:46   kari  hei alle sammen!                       ││ ● kari               │
│ 18:46 ▸ even  heisann kari                           ││ ● ola                │
│ 18:46   ola  kult design                             ││                      │
╰──────────────────────────────────────────────────────╯╰──────────────────────╯
╭ ✎ even ──────────────────────────────────────────────────────────────────────╮
│ skriver…                                                                     │
╰──────────────────────────────────────────────────────────────────────────────╯
 Enter send  /nick navn  /farge farge  /hjelp  Esc avslutt     ● 127.0.0.1:8080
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

## Kommandoer

| Kommando | Hva den gjør |
|---|---|
| `/nick <navn>` | Bytter brukernavn (1–16 tegn, unikt) |
| `/farge <farge>` | Bytter profilfarge: rød, oransje, gul, grønn, cyan, blå, lilla, rosa |
| `/liste` | Viser hvem som er pålogget |
| `/hjelp` | Viser kommandoene |

## Test

```bash
cargo test
```

## Arkitektur

- `src/lib.rs`: `Hub` er midtpunktet, med en `tokio::sync::broadcast`-kanal og en tabell over profiler (navn og farge). Hver tilkobling får en `Client` som tolker kommandoer, sender meldinger og fjerner seg selv fra chatten når den droppes.
- `src/tcp.rs`: én `tokio::spawn`-oppgave per tilkobling. Tilkoblingen starter i ren tekst (for `nc`, med fargede navn). Terminalklienten sender `/tui` og får da en enkel, tabulatordelt protokoll.
- `src/bin/client/`: terminalklienten. `app.rs` holder tilstanden og tolker protokollen, `ui.rs` tegner skjermen, og `main.rs` kjører hendelsesløkka (nettverk i en tokio-oppgave, tastatur i en egen tråd).

## Veikart

- [x] TCP-chat med ett felles rom
- [x] Terminalklient med ratatui og logo
- [x] Brukernavn, profilfarger og brukerliste
- [ ] Flere rom (`/join`, `/rom`)
- [ ] Meldingshistorikk (`sqlx` + SQLite), innlogging (`argon2`), rate limiting, graceful shutdown, Docker
- [ ] Lasttest med 10 000+ klienter
