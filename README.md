# rust-chat

En asynkron chat-server i Rust, bygget på [tokio](https://tokio.rs), med en egen **skrivebordsapp** laget med [egui](https://github.com/emilk/egui) og en terminalklient laget med [ratatui](https://ratatui.rs). Venner, egne profilkort, rom, private meldinger med ende-til-ende-kryptering, spill, felles tegnebrett, bildedeling og en Claude-bot. Over TCP og QUIC (UDP), og testet med 1000 samtidige klienter. Ingen HTML, ingen nettleser: alt er Rust.

![Skrivebordsappen i «terminal-noir» med et profilkort åpent](docs/app-profilkort.png)

```
               ██████╗ ██╗   ██╗███████╗████████╗     ██████╗██╗  ██╗ █████╗ ████████╗
               ██╔══██╗██║   ██║██╔════╝╚══██╔══╝    ██╔════╝██║  ██║██╔══██╗╚══██╔══╝
               ██████╔╝██║   ██║███████╗   ██║       ██║     ███████║███████║   ██║
               ██╔══██╗██║   ██║╚════██║   ██║       ██║     ██╔══██║██╔══██║   ██║
               ██║  ██║╚██████╔╝███████║   ██║       ╚██████╗██║  ██║██║  ██║   ██║
               ╚═╝  ╚═╝ ╚═════╝ ╚══════╝   ╚═╝        ╚═════╝╚═╝  ╚═╝╚═╝  ╚═╝   ╚═╝

╭ #lobby ─────────────────────────────────────────────────────╮╭ rom · /join ───────────╮
│ 20:21 • kari kom inn                                        ││ ▸ #lobby  3            │
│ 20:21   kari  hei alle sammen! 🔥                            ││   #spill  1            │
│ 20:21 ▸ even  heisann kari                                  │╰────────────────────────╯
│ 20:21 ✦ ola kaster 🎲 2d6: 3 + 4 = 7                         │╭ her (4) ───────────────╮
│ 20:21 ★ ola  @even se her                                   ││ ● even (deg)           │
│ 20:22   claude  En borrow checker sjekker at referanser     ││ ● kari ✎               │
│               aldri lever lenger enn dataene de peker på.   ││ ● ola                  │
│                                                             ││ ● claude 🤖            │
╰ kari skriver...  ───────────────────────────────────────────╯╰────────────────────────╯
╭ ✎ even ─────────────────────────────────────────────────────────────────────────────────╮
│ skriv en melding, eller / for kommandoer                                                │
╰─────────────────────────────────────────────────────────────────────────────────────────╯
 Enter send  Tab fullfør  PgUp/PgDn rull  /hjelp  Esc avslutt         🔔 1 ● 127.0.0.1:8080
```

## Skrivebordsappen

En egen app i stedet for en nettside: et vindu tegnet med GPU via egui, i ren Rust. Den kobler til samme server som terminalklienten.

Appen har sitt eget uttrykk, «terminal-noir»: fosfortekst på nesten svart bakgrunn, som en gammel terminalskjerm, men med alt du venter av en moderne chat.

- **Fosforskjerm**: skrivemaskinfont overalt, rammer med tittelen i kanten, svake CRT-skannlinjer og glød. Velg mellom rav, grønn og is (blå) fosfor, og slå CRT-effekten av og på. Valgene lagres
- **Logg som i en terminal-IRC**: klokkeslett, navn i en egen kolonne og teksten. Nevninger vises invertert, og nye meldinger skrives inn tegn for tegn
- **Forslag mens du skriver**: `/` viser alle kommandoene med forklaring, og etter kommandoen foreslås navn, rom, bannere, effekter og farger. `@` foreslår navn å nevne. Tab fullfører, Enter kjører, og pil opp blar i det du har sendt
- **Alle kommandoene virker**: også kryptert DM (`/emsg`), bilder (`/bilde`, eller dra filen inn i vinduet), tre på rad med klikkbart brett, `/nøkkel`, `/tema` og `/avslutt`
- **Kommandopalett (Ctrl+K)**: hopp til rom (`#`), personer (`@`) eller handlinger (`>`), eller lag et nytt rom. Ctrl+P åpner profilen og Ctrl+F vennene
- **Talechat**: hvert rom har en talekanal. Trykk «bli med i tale» (eller skriv `/tale`), og snakk. Du ser hvem som snakker, har en mikrofonmåler, og kan dempe (Ctrl+M) eller slå av lyden. Bruk hodetelefoner, så unngår du ekko
- **Venner**: send og godta venneforespørsler, se hvem som er pålogget, og start en samtale med ett klikk
- **Profilkort du designer selv**: banner tegnet med skyggetegn (solnedgang, hav, skog, neon, galakse, lava, is, natt, fersken, ren), animert ASCII-effekt (stjerner, bobler, snø, konfetti), egen aksentfarge, avatar, status og bio, med forhåndsvisning mens du redigerer
- **Rask og lett**: tegner bare når noe skjer, og bruker rundt 0 % CPU og 40 MB minne når den står i ro, også med CRT-effekten på (Discord bruker gjerne flere hundre MB). Nettverket går i en egen tokio-tråd, så vinduet aldri venter på serveren
- **Kobler til igjen av seg selv**, husker innloggingen (den samme som terminalklienten), og spretter i Docken ved nevninger og DM-er

```bash
cargo run -p rust-chat-app --release      # kjør appen
scripts/macos-app.sh --installer          # lag «Rust Chat.app» med ikon og legg den i ~/Applications
```

| Rom | Innlogging |
|---|---|
| ![Hovedvinduet med #lobby](docs/app-hovedvindu.png) | ![Innlogging som en oppstart](docs/app-innlogging.png) |
| **Kommandopalett (Ctrl+K)** | **Grønn fosfor og DM** |
| ![Kommandopaletten](docs/app-palett.png) | ![DM med profilkort, grønn fosfor](docs/app-gronn.png) |
| **Venner** | **Rediger profil** |
| ![Venner](docs/app-venner.png) | ![Profilredigering](docs/app-profil.png) |

## Funksjoner

- **Venner og profilkort** (se over), også fra terminalen: `/venn kari`, `/profil kari`, `/banner galakse`
- **Animert oppstart**: logoen tegnes inn med en fargeovergang, og fem temaer kan byttes med `/tema` (rust, synthwave, matrix, nord, sol)
- **Rom**: `/join spill`, romliste i sidepanelet (klikk for å bytte), historikk per rom som lagres på disk
- **@nevninger**: linjen lyser opp, terminalen piper og vinduets tittel viser antall uleste
- **«skriver …»** med animerte prikker, `/me`, markdown (`**fet**`, `*kursiv*`, `` `kode` ``, lenker) og emoji-snarveier (`:fire:` → 🔥, `:rust:` → 🦀)
- **Private meldinger** med `/msg`, og **ende-til-ende-krypterte** med `/emsg` (X25519 + ChaCha20-Poly1305: serveren ser bare chiffertekst)
- **Faste brukere** med `/registrer` og `/logginn`: passord lagres som argon2id-hash, og klienten logger inn automatisk neste gang
- **Lagrede DM-er**: samtaler mellom brukere overlever omstart, meldinger til noen som er logget av leveres ved innlogging, og uleste vises i sidepanelet (`/dm <navn>`)
- **Spill**: tre på rad med piltastene (`/ttt kari`), terninger (`/roll 2d6`), myntkast og den magiske kula
- **Felles tegnebrett** (`/tegn`): tegn med musa sammen med alle i rommet
- **Bilder** (`/bilde katt.png`): blir fargede halvblokker i terminalen, også for `nc`-brukere
- **Claude-bot**: skriv `@claude hva er en borrow checker?` og få svar rett i chatten
- **Mus og tastatur**: rulling med musehjul og PgUp/PgDn, Tab fullfører kommandoer, navn og rom, pil opp henter forrige melding
- **Robust**: spamgrense, begrenset linjelengde, gamle klienter (v0.1–v0.2) virker fortsatt

## Last ned (uten Rust)

Ferdige programmer for Windows, Mac og Linux ligger under [Releases](https://github.com/evkir79/rust-chat/releases/latest). Skrivebordsappen heter `rust-chat-app-*` (på Mac også `Rust-Chat-macos-arm64.zip` med en ferdig `.app`), terminalklienten `rust-chat-client-*`.

Du trenger ingen egen server: appen og terminalklienten kobler til den offentlige serveren automatisk. Bare start, lag en bruker og chat. Vil du heller bruke en server på egen maskin eller i eget nettverk, velg **lokal** eller **annen …** på innloggingen (eller skriv adressen i terminalklienten).

### Windows

1. Last ned `rust-chat-client-windows-x64.exe`.
2. Dobbeltklikk, og trykk Enter for å koble til den offentlige serveren. Vil du til en annen server, skriv adressen i stedet, f.eks. `192.168.10.213` (porten 8080 legges til automatisk).

Siden programmet ikke er signert, viser Windows en advarsel første gang. Det er normalt for en liten app som ikke er kjøpt kodesertifikat for — den er ikke farlig.

- **«Windows beskyttet PC-en din» (SmartScreen):** trykk **Mer info**, og så **Kjør likevel**. Appen starter. Dette trenger du bare gjøre første gang.
- **Får du ingen «Kjør likevel»-knapp?** Da har PC-en **Smart App Control** slått på, en strengere kontroll som blokkerer alle usignerte programmer helt. Du har tre valg:
  - **Enklest:** be om Linux- eller Mac-versjonen i stedet, eller kjør Windows-versjonen gjennom [WSL](https://learn.microsoft.com/windows/wsl/) (Linux inni Windows) — der gjelder ikke Smart App Control.
  - Eller slå Smart App Control av selv under **Windows-sikkerhet → App- og nettleserkontroll → Innstillinger for Smart App Control**. Merk at den ikke kan slås på igjen uten å installere Windows på nytt, så gjør dette bare hvis du vet hva du gjør.
  - En signert versjon (via kodesignering eller Microsoft Store) er på veikartet og vil fjerne advarselen helt.

Adressen kan også gis direkte: `rust-chat-client-windows-x64.exe 192.168.10.213`.

### Mac

Last ned `rust-chat-client-macos-arm64`, og kjør dette før du starter den:

```bash
chmod +x rust-chat-client-macos-arm64
xattr -d com.apple.quarantine rust-chat-client-macos-arm64
./rust-chat-client-macos-arm64 192.168.10.213
```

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
| `/join <rom>`, `/rom` | Bytter rom, viser romlista |
| `/liste` | Viser hvem som er i rommet |
| `/tale`, `/tale av` | Blir med i eller forlater talekanalen i rommet (i appen) |
| `/msg <navn> <tekst>` | Privat melding (lagres hvis dere begge har bruker) |
| `/registrer <navn> <passord>` | Lag en fast bruker |
| `/logginn <navn> <passord>` | Logg inn (klienten husker det) |
| `/loggut` | Logg ut og glem innloggingen |
| `/dm [navn]` | Vis samtalene dine, eller åpne én (Esc lukker) |
| `/venn [navn]` | Vis vennene dine, eller send/godta en venneforespørsel |
| `/uvenn <navn>` | Fjern en venn, avslå eller angre en forespørsel |
| `/profil [navn]` | Vis et profilkort |
| `/status`, `/bio`, `/avatar` | Status, «om meg» og avatar-emoji på profilkortet (tom verdi nullstiller) |
| `/banner <design>`, `/effekt <effekt>`, `/aksent <#hex>` | Design på profilkortet |
| `/emsg <navn> <tekst>` | Ende-til-ende-kryptert privat melding (terminalklienten) |
| `/nøkkel` | Viser fingeravtrykk av krypteringsnøklene, så dere kan sjekke dem |
| `/me <handling>` | `✦ even danser` |
| `/roll [2d6]`, `/flip`, `/8ball <spørsmål>` | Terninger, myntkast og den magiske kula |
| `/ttt <navn>`, `/ttt <1-9>`, `/ttt slutt` | Tre på rad (eller piltaster + Enter i klienten) |
| `/tegn`, `/tøm` | Åpner og tømmer tegnebrettet |
| `/bilde <fil>` | Deler et bilde (PNG, JPEG, GIF, WebP) |
| `/tema <navn>` | Bytter fargetema |
| `@claude …` | Spør Claude-boten |
| `/hjelp`, `/avslutt` | Hjelp og avslutt |

## Claude-boten

Start serveren med en API-nøkkel fra [Claude Console](https://platform.claude.com), så dukker `claude` opp i alle rom:

```bash
ANTHROPIC_API_KEY=... cargo run
```

Boten bruker `claude-opus-5-5` (kan endres med `CLAUDE_MODEL`), ser de 30 siste meldingene i rommet og svarer én person om gangen. Den bruker API-ets `fallbacks`, så en forespørsel som avvises av en sikkerhetsregel prøves på en annen modell. Uten nøkkel er boten av.

## Lasttest

```bash
ulimit -n 10000
cargo run --release --bin loadtest -- 1000 10
```

Resultat på en MacBook Air (klienter og server i samme prosess):

| Klienter | Leveringer | Leveringer/s | Median | p99 |
|---|---|---|---|---|
| 300 | 897 000 | 223 000 | 3,4 ms | 9,4 ms |
| 500 | 2 495 000 | 615 000 | 13 ms | 21 ms |
| 1000 | 9 990 000 | 638 000 | 14 ms | 68 ms |

To optimaliseringer gjorde dette mulig. Uten dem stoppet det ved rundt 220 000 leveringer i sekundet, og ventetiden gikk opp i flere sekunder:
1. Hver klient husker selv hvilket rom den er i. Da slipper serveren å ta en global lås for hver hendelse og hver mottaker.
2. Hendelser som allerede venter, skrives samlet i én systemkall i stedet for ett per melding.

## Test

```bash
cargo test --workspace
```

## Arkitektur

- `src/hub.rs`: `Hub` er midtpunktet. All tilstand (brukere, rom, historikk, spill, tegnebrett) ligger bak én `Mutex`, og alle hendelser går gjennom én `tokio::sync::broadcast`-kanal merket med mål (alle, et rom eller én bruker). Hver tilkobling får en `Client` som tolker kommandoer og plukker ut hendelsene som gjelder den.
- `src/protocol.rs`: `Event`, serialisert som JSON med serde (`{"t":"chat",...}`).
- `src/session.rs`: én økt, generisk over `AsyncRead`/`AsyncWrite`, så samme kode brukes for TCP og QUIC. Tre moduser: ren tekst for `nc` (ANSI-farger, spillbrett og bilder), JSON for terminalklienten og den gamle tabulatorprotokollen. Spamgrense og samlet skriving.
- `src/history.rs`: historikk på disk som JSON-linjer, komprimert ved oppstart.
- `src/games.rs`, `src/e2e.rs`, `src/bot.rs`: spill, kryptering og Claude-boten.
- `src/tcp.rs` og `src/quic.rs`: transportene (QUIC med quinn og rustls/ring).
- `src/voice.rs`: lydkodeken til talechatten, IMA-ADPCM i ren Rust. 20 ms lyd i 16 kHz blir 164 byte, omtrent 11 KB/s per person som snakker, lite nok for en gratis UDP-tunnel. Serveren videresender lyden (`/v`) bare til dem i talekanalen, i en egen `broadcast`-kanal, så en treg klient mister litt lyd i stedet for chatmeldinger.
- `src/accounts.rs`: kontoer (argon2id), innloggingsnøkler, lagrede DM-er, venner og profilkort, lagret som JSON.
- `src/net.rs` og `src/config.rs`: tilkobling (TCP, så QUIC) og lagret innlogging, delt mellom appen og terminalklienten.
- `app/`: skrivebordsappen, en egen pakke i workspacet så serveren slipper GUI-avhengighetene. `net.rs` kjører nettverket i en tokio-tråd og vekker vinduet bare når noe skjer, `state.rs` bygger tilstanden fra hendelsene, `theme.rs` har fosforpalettene, rammene og CRT-laget, `app.rs` tegner vinduet og kommandopaletten, `card.rs` tegner profilkort med bannere av skyggetegn og ASCII-effekter, `voice.rs` mikrofon og høyttaler med `cpal` (omregning til 16 kHz, stemmesperre, en buffer per taler på 60–300 ms som blandes), `messages.rs` loggen med skrivemaskineffekt og `icon.rs` appikonet (piksel for piksel, ingen bildefiler).
- `src/bin/client/`: terminalklienten. `app.rs` holder tilstanden, `ui.rs` tegner, `markup.rs` tar seg av markdown, emoji og linjebryting, `theme.rs` har temaene, og `main.rs` kobler til og kjører hendelsesløkka (nettverk, tastatur og mus, animasjonstikk).
- `src/bin/loadtest.rs`: lasttesten.

## Veikart

- [x] TCP-chat, terminalklient med logo, navn og farger
- [x] QUIC over UDP ved siden av TCP
- [x] Rom, historikk på disk, private og krypterte meldinger
- [x] Spill, tegnebrett, bilder, temaer og animert oppstart
- [x] Claude-bot
- [x] Spamgrense og lasttest med 1000 klienter
- [x] Innlogging med passord (`argon2`) og lagrede DM-er
- [x] Skrivebordsapp med venner og egne profilkort
- [x] Eget visuelt uttrykk i appen («terminal-noir») med kommandopalett
- [x] Talechat i hvert rom
- [ ] SSH-tilgang (`ssh chat.example.no`) uten nedlasting
- [ ] Graceful shutdown, Docker
