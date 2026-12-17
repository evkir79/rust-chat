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

## Last ned (uten Rust)

Ferdige programmer for Windows, Mac og Linux ligger under [Releases](https://github.com/evkir79/rust-chat/releases/latest).

**Windows:** last ned `rust-chat-client-windows-x64.exe` og dobbeltklikk. Klienten spør etter serveradressen; skriv f.eks. `192.168.10.213` (porten 8080 legges til automatisk). Viser Windows «Windows beskyttet PC-en», trykk **Mer info → Kjør likevel**: filen er ikke signert.

**Mac:** last ned `rust-chat-client-macos-arm64`, og kjør `chmod +x` og `xattr -d com.apple.quarantine` på filen før du starter den.

Adressen kan også gis direkte: `rust-chat-client-windows-x64.exe 192.168.10.213`.

## Kjør fra kildekoden

Start serveren i én terminalfane:

```bash
cargo run
```

Åpne en ny fane (Cmd+T) for hver bruker og start klienten:

```bash
cargo run --bin client
```

Du kan også koble til med `nc localhost 8080`. Serverens adresse endres med `CHAT_ADDR`. For at andre på samme nettverk skal kunne koble til, start den med `CHAT_ADDR=0.0.0.0:8080 cargo run`.

## TCP og UDP (QUIC)

Serveren lytter på både **TCP** og **UDP** på samme port. Over UDP brukes [QUIC](https://en.wikipedia.org/wiki/QUIC) (via [quinn](https://github.com/quinn-rs/quinn)), som gir det samme som TCP (alle meldinger kommer fram, i riktig rekkefølge) og alltid er kryptert med TLS 1.3.

Klienten prøver TCP først og faller tilbake til UDP. Skriv `udp://` eller `tcp://` foran adressen for å velge selv.

Det gjør at chatten virker gjennom tunneler som bare slipper gjennom UDP, for eksempel en gratis [playit.gg](https://playit.gg)-tunnel: lag en UDP-tunnel til port 8080, og gi andre adressen du får (f.eks. `noe.gl.at.ply.gg:12345`).

Sertifikatet er selvsignert og lages ved oppstart, og klienten godtar det uten å sjekke det. Trafikken er altså kryptert, men klienten kan ikke bevise hvem serveren er.

## Ny versjon

Push en tag, så bygger GitHub Actions alle filene og lager en release:

```bash
git tag v0.2.0 && git push origin v0.2.0
```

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
- `src/session.rs`: én chat-økt, generisk over tokios `AsyncRead`/`AsyncWrite`, så samme kode brukes for TCP og QUIC. Økten starter i ren tekst (for `nc`, med fargede navn). Terminalklienten sender `/tui` og får da en enkel, tabulatordelt protokoll.
- `src/tcp.rs` og `src/quic.rs`: transportene. Begge starter én `tokio::spawn`-oppgave per tilkobling og gir lese- og skrivehalvdelen videre til `session`.
- `src/bin/client/`: terminalklienten. `app.rs` holder tilstanden og tolker protokollen, `ui.rs` tegner skjermen, og `main.rs` kobler til (TCP, ellers QUIC) og kjører hendelsesløkka (nettverk i en tokio-oppgave, tastatur i en egen tråd).

## Veikart

- [x] TCP-chat med ett felles rom
- [x] Terminalklient med ratatui og logo
- [x] Brukernavn, profilfarger og brukerliste
- [x] QUIC over UDP ved siden av TCP
- [ ] Flere rom (`/join`, `/rom`)
- [ ] Meldingshistorikk (`sqlx` + SQLite), innlogging (`argon2`), rate limiting, graceful shutdown, Docker
- [ ] Lasttest med 10 000+ klienter
