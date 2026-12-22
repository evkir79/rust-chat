# rust-chat

En chat-server i Rust, bygget på [tokio](https://tokio.rs), med en egen **skrivebordsapp** laget med [egui](https://github.com/emilk/egui) og en terminalklient laget med [ratatui](https://ratatui.rs). Serveren tar imot tilkoblinger over TCP og QUIC (UDP) på samme port.

Appen har venner, profilkort, rom med romstyring og invitasjonskoder, uleste meldinger, filer og bilder, talemeldinger, talechat, skjermdeling, private meldinger med ende-til-ende-kryptering, spill og en Claude-bot. Det finnes ingen betalt utgave. Alt er skrevet i Rust, også brukergrensesnittet: ingen HTML og ingen nettleser.

Hva som er nytt i neste versjon, står i [docs/ENDRINGER.md](docs/ENDRINGER.md).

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

Appen kobler til samme server som terminalklienten. Utseendet heter «terminal-noir»: fosfortekst på mørk bakgrunn, skrivemaskinfont og valgfrie skannlinjer. Fosforfarge (`rav`, `grønn`, `is` og fem andre, eller en egen `#hex`) velges med `/fosfor`, og skannlinjene slås av og på med `/crt`. Innstillingene finner du med Ctrl/Cmd+,.

- **Chat og uleste**: rom med nye meldinger er merket, og nye meldinger får en strek i loggen. Hold pekeren over en melding for å svare, reagere, redigere, slette, feste eller kopiere den. `/søk` og `/festet` finnes, og eldre meldinger hentes øverst i loggen. En melding kan være 4000 tegn, og Shift+Enter gir ny linje.
- **Rom og romstyring**: høyreklikk et rom, eller klikk navnet øverst, for å styre det: emne, medlemmer, moderatorer, invitasjonskoder og festede meldinger. `/privat` gjør et rom usynlig for andre, og `/inviter` slipper inn enkeltpersoner. Med `/invitasjon ny` lager eieren en kode (med tidsfrist og antall bruk), og andre bruker den med `/kode <kode>`. Eieren og moderatorene kan slette andres meldinger og dempe folk i rommet. Administratorer på serveren kan utestenge kontoer.
- **Tale med støydemping og trykk for å snakke**: trykk «bli med i tale» i rommet. Støydemping (RNNoise) kan slås av og på. Du kan la appen sende når du snakker, eller sende bare mens en tast holdes nede (Alt, Ctrl på Mac, eller F8). Du ser hvem som snakker, har en mikrofonmåler, og kan dempe mikrofonen med Ctrl/Cmd+M. Klikk på et navn for å stille lydstyrken for den personen.
- **Tale på tvers av rom**: med `/talefast`, som appen sender selv, blir du i talen når du bytter rom. Et nytt `/tale` flytter samtalen til rommet du er i.
- **Ekkodemping** finnes, men er av som standard. Den er bare prøvd på syntetisk lyd, ikke med ekte mikrofon og høyttaler (se nederst).
- **Skjermdeling**: trykk «del skjermen» i venstre panel, eller skriv `/skjerm`. Du velger skjerm eller vindu med forhåndsbilde, og kvalitet: skarp tekst eller jevn bevegelse. Opptil fire kan dele i samme rom. `/skjerm se <navn>` ser på en annens skjerm, `/skjerm lukk` lukker visningen, og `/skjerm av` stopper din deling. Ser ingen på, fanges ingenting. Du må være innlogget for å dele. Virker på Mac og Windows; på Linux kan du foreløpig bare se på andres skjerm. På Mac må appen få tilgang under Systeminnstillinger → Personvern og sikkerhet → Skjermopptak, og startes på nytt etterpå. Skjermdelingen er ikke ende-til-ende-kryptert.
- **Talemeldinger, filer og bilder**: ●-knappen ved meldingsfeltet tar opp en talemelding. `+`-knappen, eller å dra en fil inn i vinduet, deler en fil. Du kan lime inn et bilde fra utklippstavla og se forhåndsvisningen før du sender. Opplastinger står i kø, og du kan avbryte dem. Største fil er 200 MB som standard. Bilder og animerte GIF-er vises i chatten, og bilder kan vises stort.
- **Egne emojier, klistremerker og lydtavle (Ctrl/Cmd+E)**: last opp bilder, animerte GIF-er og lyder, så kan alle på serveren bruke dem i alle rom og samtaler. Lydtavla spilles for alle i talekanalen.
- **Venner og profilkort**: send og godta venneforespørsler, se hvem som er pålogget, og start en samtale med ett klikk. Profilkortet har banner tegnet med skyggetegn, animert ASCII-effekt, aksentfarge, avatar, status, bio, egne bilder og avatarrammer. Du ser en forhåndsvisning mens du redigerer.
- **Lyder**: 19 lydeffekter for meldinger, nevninger, DM-er, venner som logger på, tale, skjermdeling, knapper og feil. Styr dem med `/lyd 0-100`, `/lyd av` eller `/lyd på`. Standard er 70. Lydene er myke toner som lages i koden, og høye lydfiler fra andre dempes.
- **Varsler**: private meldinger, nevninger, svar og venneforespørsler kan gi varsel fra systemet når du ikke ser på vinduet. Velg med `/varsler alle`, `nevninger` eller `av`. På Mac kan du svare i varselet, og appen kjører videre i bakgrunnen når du lukker vinduet (Cmd+Q avslutter). På Windows og Linux må vinduet være åpent eller minimert.
- **Kobler seg igjen**: etter et brudd går appen tilbake til samme rom og samtale, og meldingene på skjermen blir stående mens den er frakoblet. Innloggingen huskes, og appen spretter i Docken ved nevninger og DM-er.
- **Ny versjon**: appen ser etter ny versjon ved oppstart og to ganger i døgnet, og viser en stripe med nedlastingsknapp (`/oppdatering`).

Kjør appen fra kildekoden, eller lag en Mac-app:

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
| **Skjermdeling** | **Filer, emojier og avstemning** |
| ![Skjermdeling med chatten under](docs/app-skjermdeling.png) | ![Meldinger med bilde, emojier, klistremerke og avstemning](docs/app-meldinger.png) |

Vil du vise fram appen uten internett, kjør `scripts/demo.sh` (se [docs/DEMO.md](docs/DEMO.md)).

### Taster

På Mac er Ctrl erstattet med Cmd der det står Ctrl/Cmd.

| Tast | Hva |
|---|---|
| Ctrl/Cmd+K | Kommandopalett: rom (`#`), personer (`@`) eller handlinger (`>`) |
| Ctrl/Cmd+, | Innstillinger |
| Ctrl/Cmd+E | Emojier, klistremerker og lydtavle |
| Ctrl/Cmd+P · Ctrl/Cmd+F | Din profil · venner |
| Ctrl/Cmd+M | Demp mikrofonen i talen |
| Alt+↑ / Alt+↓ (⌥ på Mac) | Forrige og neste rom |
| Ctrl/Cmd+1–9 | Gå til rom nummer 1–9 |
| Ctrl/Cmd+plus, minus, 0 | Større tekst, mindre tekst, vanlig tekst |
| Ctrl/Cmd+↑ / ↓ | Bla i det du har sendt |
| ↑ i tomt felt | Rediger siste melding |
| Shift+Enter | Ny linje i meldingen |
| Shift + klikk på en reaksjon | Superreaksjon |
| Tab | Fullfør kommando, navn eller rom |
| Esc | Lukk svar, vedlegg og vindu |

## Terminalklienten

`cargo run --bin client`, eller `rust-chat-client-*` fra Releases. Den har samme kommandoer som appen, og i tillegg:

- svar, reaksjoner, avstemninger, filer, søk og eldre meldinger, der du velger en melding med Ctrl+↑ eller klikk;
- spill og tegnebrett med musa (`/ttt`, `/tegn`), og bilder som fargede blokker (`/bilde`);
- fem temaer (`/tema rust|synthwave|matrix|nord|sol`) og en animert oppstart.

Terminalklienten har ikke tale, skjermdeling, lydtavle eller redigeringsvindu for profilen (profilkommandoene som `/bio` og `/banner` virker). Skriv `/hjelp` for lista over kommandoer.

## Last ned (uten Rust)

Ferdige programmer for Windows, Mac og Linux ligger under [Releases](https://github.com/evkir79/rust-chat/releases/latest). Skrivebordsappen heter `rust-chat-app-*` (på Mac også `Rust-Chat-macos-arm64.zip` med en ferdig `.app`), terminalklienten `rust-chat-client-*`.

Standard er den offentlige serveren. Vil du bruke en server du selv driver, eller en på eget nettverk, velg **lokal** eller **annen …** på innloggingen. I terminalklienten skriver du adressen direkte, f.eks. `rust-chat-client-windows-x64.exe 192.168.10.213` (porten 8080 legges til automatisk).

### Windows

1. Last ned `rust-chat-client-windows-x64.exe`.
2. Dobbeltklikk, og trykk Enter for å koble til den offentlige serveren.

Programmet er ikke signert, så Windows viser en advarsel første gang.

- **«Windows beskyttet PC-en din» (SmartScreen):** trykk **Mer info**, og så **Kjør likevel**. Dette trenger du bare gjøre første gang.
- **Får du ingen «Kjør likevel»-knapp?** Da har PC-en **Smart App Control** slått på, en strengere kontroll som blokkerer usignerte programmer. Du har tre valg:
  - **Enklest:** be om Linux- eller Mac-versjonen i stedet, eller kjør Windows-versjonen gjennom [WSL](https://learn.microsoft.com/windows/wsl/) (Linux inni Windows).
  - Eller slå Smart App Control av under **Windows-sikkerhet → App- og nettleserkontroll → Innstillinger for Smart App Control**. Den kan ikke slås på igjen uten å installere Windows på nytt, så gjør dette bare hvis du vet hva du gjør.
  - En signert versjon er på veikartet.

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

Serveren lytter på både **TCP** og **UDP** på samme port. Over UDP brukes [QUIC](https://en.wikipedia.org/wiki/QUIC) (via [quinn](https://github.com/quinn-rs/quinn)), som gir det samme som TCP (meldingene kommer fram i riktig rekkefølge) og alltid er kryptert med TLS 1.3.

Klienten prøver TCP først og faller tilbake til UDP. Skriv `udp://` eller `tcp://` foran adressen for å velge selv. Det gjør at chatten virker gjennom tunneler som bare slipper gjennom UDP, for eksempel en [playit.gg](https://playit.gg)-tunnel: lag en UDP-tunnel til port 8080, og gi andre adressen du får.

Sertifikatet er selvsignert og lagres i `server-identitet.pem`. Klienten husker fingeravtrykket første gang den kobler til over QUIC, og nekter å koble til hvis det endrer seg senere (som SSH). Har du byttet server selv, trykk «stol på den nye serveren» i appen, eller start terminalklienten med `--stol-paa-ny-server`. Vanlig TCP har ingen slik sjekk.

## Prøve og endre koden

`scripts/test.sh` åpner den nyeste koden i et eget testvindu, merket TEST, med en egen testserver og eksempelbrukere. Lagrer du en endring, bygges og åpnes appen på nytt. [docs/ENDRE.md](docs/ENDRE.md) viser hvor du endrer hva.

## Drift av serveren

Serveren er én prosess, `rust-chat-server`, som styres med miljøvariabler. Oppsett på en leid Linux-maskin med systemd, og flytting av data fra en eksisterende server, står i [docs/SERVER.md](docs/SERVER.md).

| Variabel | Standard | Hva |
|---|---|---|
| `CHAT_ADDR` | `127.0.0.1:8080` | Adressen serveren lytter på |
| `CHAT_USERS`, `CHAT_DMS`, `CHAT_HISTORY` | `brukere.json`, `dm.jsonl`, `chat-historikk.jsonl` | Kontoer, samtaler og historikk |
| `CHAT_SHARED` | `felles.json` | Rom, emojier, klistremerker og lyder |
| `CHAT_FILES` | `chat-filer` | Mappen med opplastede filer (høyst 5 GB til sammen, 1 GB per konto) |
| `CHAT_MAX_FILE_MB` | `200` | Største fil |
| `CHAT_IDENTITY` | `server-identitet.pem` | Serverens nøkkel |
| `CHAT_BACKUP` | `sikkerhetskopi` ved siden av `brukere.json` | Mappen for sikkerhetskopier. `av` slår dem av |
| `CHAT_MAX_CONNECTIONS`, `CHAT_MAX_PER_IP` | `2000`, `64` | Tak på samtidige tilkoblinger, i alt og per adresse (`0` per adresse: ingen grense) |
| `CHAT_ADMINS` | ingen | Administratorer, med komma mellom. Navnene må være registrert før serveren starter |
| `ANTHROPIC_API_KEY`, `CLAUDE_MODEL` | ingen, `claude-opus-5-5` | Claude-boten (se under) |

Ctrl+C og SIGTERM sier fra til klientene, skriver ferdig til disk og avslutter. `/serverinfo` viser oppetid, tilkoblede, plass brukt av filer og siste sikkerhetskopi, og kan bare brukes av administratorer.

### Sikkerhetskopi

Serveren tar én kopi per dag av kontoer, meldinger, rom, filer og serverens nøkkel, og beholder de 7 siste. Mappen for hver dag heter etter datoen. Slik henter du tilbake en dag (stopp serveren først, og bytt ut datoen):

```bash
cp -R sikkerhetskopi/2026-12-22/. .
```

- Standardmappen ligger på samme disk som serveren. Den hjelper mot feil og sletting, men ikke hvis disken ryker. Sett `CHAT_BACKUP` til en annen disk for det.
- Kopien inneholder serverens hemmelige nøkkel og private meldinger, så ikke legg den et sted andre kan lese.

## Claude-boten

Start serveren med en API-nøkkel fra [Claude Console](https://platform.claude.com), så dukker `claude` opp i alle rom:

```bash
ANTHROPIC_API_KEY=... cargo run
```

Boten bruker `claude-opus-5-5` som standard (kan endres med `CLAUDE_MODEL`) og ser de 30 siste hendelsene i rommet. Den bruker API-ets `fallbacks`, så en forespørsel som avvises av en sikkerhetsregel prøves på en annen modell. Uten nøkkel er boten av. Nevnes `@claude` i et privat rom, sendes de siste meldingene der også til Claude API-et.

## Kommandoer

Skriv `/` i appen eller terminalen for å se forslagene. Hele lista vises med `/hjelp`.

| Kommando | Hva den gjør |
|---|---|
| `/nick <navn>` | Bytter brukernavn (1–16 tegn: bokstaver, tall, `-` og `_`, unikt) |
| `/farge <farge>` | Bytter profilfarge: rød, oransje, gul, grønn, cyan, blå, lilla, rosa |
| `/join <rom>`, `/rom` | Bytter rom (lager det hvis det mangler), eller viser romlista |
| `/liste` | Viser hvem som er i rommet |
| `/tale`, `/tale av` | Blir med i eller forlater talekanalen i rommet (i appen) |
| `/skjerm`, `/skjerm av` | Velger skjerm og deler den i rommet, eller stopper (i appen) |
| `/skjerm se <navn>`, `/skjerm lukk` | Ser på en annens delte skjerm, eller lukker visningen (i appen) |
| `/lyd 0-100`, `/lyd av`, `/lyd på` | Lydstyrke på lydeffektene, eller av og på (i appen) |
| `/varsler alle`, `nevninger`, `av` | Når appen gir varsel fra systemet (i appen) |
| `/oppdatering`, `/oppdatering av` | Sjekker etter ny versjon nå, eller slår av den automatiske sjekken (i appen) |
| `/innstillinger`, `/emojier`, `/ikon <farge>`, `/crt`, `/demp`, `/fosfor <farge>` | Innstillinger, emojivelgeren, appikon, skannlinjer, mikrofon og fosforfarge (i appen) |
| `/msg <navn> <tekst>` | Privat melding (lagres hvis dere begge har bruker) |
| `/emsg <navn> <tekst>` | Ende-til-ende-kryptert privat melding |
| `/nøkkel` | Viser fingeravtrykk av krypteringsnøklene, så dere kan sjekke dem |
| `/registrer <navn> <passord>` | Lag en fast bruker |
| `/logginn <navn> <passord>` | Logg inn (klienten husker det) |
| `/loggut` | Logg ut og glem innloggingen |
| `/dm [navn]` | Vis samtalene dine, eller åpne én |
| `/venn [navn]` | Vis vennene dine, eller send/godta en venneforespørsel |
| `/uvenn <navn>` | Fjern en venn, avslå eller angre en forespørsel |
| `/blokker <navn>`, `/opphevblokk <navn>` | Skjuler meldinger fra noen, og opphever det |
| `/profil [navn]` | Vis et profilkort |
| `/status`, `/bio`, `/avatar` | Status, «om meg» og avatar-emoji på profilkortet (tom verdi nullstiller) |
| `/banner <design>`, `/effekt <effekt>`, `/aksent <#hex>` | Design på profilkortet |
| `/ramme`, `/navnestil`, `/skrivestil`, `/aksent2` | Mer pynt på profilen |
| `/me <handling>` | `✦ even danser` |
| `/roll [2d6]`, `/flip`, `/8ball <spørsmål>` | Terninger, myntkast og den magiske kula |
| `/ttt <navn>`, `/ttt <1-9>`, `/ttt slutt` | Tre på rad (eller piltaster og Enter i terminalen) |
| `/tegn`, `/tøm` | Åpner og tømmer tegnebrettet |
| `/bilde [fil]`, `/fil [fil]` | Deler en fil. Uten sti åpnes filvelgeren (i appen). I terminalen viser `/bilde` bildet, og `/fil` sender det |
| `/søk <tekst>`, `/festet` | Søker i rommet, og viser festede meldinger |
| `/avstemning <spørsmål \| valg \| valg>` | Lager en avstemning |
| `/emne <tekst>`, `/privat`, `/inviter <navn>`, `/fjern <navn>`, `/slettrom` | Styrer rommet ditt |
| `/rominfo`, `/moderator <navn> [av]`, `/romstum <navn> <min>` | Ser og styrer rommet: moderatorer, og demping i rommet |
| `/invitasjon ny [timer] [bruk]`, `/invitasjon trekk <nr>`, `/kode <kode>` | Invitasjonskoder til private rom |
| `/kast <navn>`, `/stum <navn> <min>`, `/utesteng <navn>`, `/opphev <navn>`, `/serverinfo` | Administratorer: moderering og serverinfo |
| `/lydtavle [lyd]`, `/inngangslyd <lyd>` | Spiller en lyd i talekanalen, eller velger lyden når du går inn |
| `/tema <navn>` | Bytter farger (i terminalen: fem temaer; i appen: fosforfarge) |
| `@claude …` | Spør Claude-boten |
| `/hjelp`, `/avslutt` | Hjelp og avslutt |

Svar, redigering, sletting, festing og reaksjoner gjør du med musa på meldingen. I terminalklienten velger du meldingen med Ctrl+↑ først.

## Test og bygging

Prosjektet er en Cargo-workspace med rotpakken (server, delt bibliotek, terminalklient, lasttest og demo) og `app/` (skrivebordsappen). Serveren skal ikke trekke inn GUI-avhengigheter, derfor er appen egen pakke.

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

- **Tester**: enhetstester i modulene, integrasjonstester i `tests/` (TCP, QUIC og JSON-protokollen mot en ekte server i prosessen), og forløpstester som kjører hele appen uten vindu mot en ekte server og trykker taster (`app/src/app/forlop.rs`). Appen kan også ta skjermbilder av seg selv med `RUST_CHAT_SHOT`. Målinger av ytelse og CPU er merket `#[ignore]` og kjøres eksplisitt.
- **CI** (GitHub Actions): fmt og clippy med `-D warnings` på Linux, og tester på Linux, Windows og Mac. En tag `v*` bygger programmene for Windows, Mac (arm64) og Linux, og lager en release.
- **Avhengigheter**: tokio, quinn, rustls med `ring` (ikke `aws-lc-rs`, som krever CMake og NASM på Windows), argon2id, serde, egui/eframe, cpal (lyd), nnnoiseless (RNNoise i ren Rust), xcap (skjermfangst, bare Mac og Windows) og ratatui.
- **Lasttest**: `ulimit -n 10000` og `cargo run --release --bin loadtest -- 1000 10`. Med 1000 klienter ga den 638 000 leveringer per sekund, målt tidligere og ikke gjort om for denne versjonen.
- **Ytelse i serveren**: hver klient husker selv rommet den er i, så serveren ikke trenger en global lås for hver hendelse, og ventende hendelser skrives samlet i ett systemkall.

### Arkitektur

- `src/hub.rs`: `Hub` er midtpunktet. All tilstand (brukere, rom, historikk, spill, tegnebrett) ligger bak én `Mutex`. Alle hendelser går gjennom én `broadcast`-kanal merket med mål (alle, et rom eller én bruker). Hver tilkobling får en `Client` som tolker kommandoer og plukker ut hendelsene som gjelder den.
- `src/hub/`: `messages.rs` (svar, reaksjoner, søk, avstemninger), `community.rs` (filer, emojier, moderering), `rooms.rs` (romstyring og invitasjonskoder), `unread.rs` (uleste per rom), `server.rs` (nedstengning og `/serverinfo`).
- `src/session.rs`: én økt, generisk over `AsyncRead`/`AsyncWrite`, så samme kode brukes for TCP og QUIC. Tre moduser: ren tekst for `nc`, JSON for terminalklienten og den gamle tabulatorprotokollen. Spamgrense og samlet skriving.
- `src/protocol.rs`: `Event`, serialisert som JSON med serde (`{"t":"chat",...}`). Nye felter har `#[serde(default)]`, så gamle klienter virker.
- `src/accounts.rs`: kontoer med argon2id, innloggingsnøkler, lagrede DM-er, venner og profilkort.
- `src/files.rs`, `src/shared.rs`, `src/history.rs`, `src/backup.rs`, `src/limits.rs`: filer med engangsbilletter på egen tilkobling, delte rom og emojier, historikk som JSON-linjer, daglig sikkerhetskopi, og tak på tilkoblinger.
- `src/voice.rs`: lydkodeken til talechatten, IMA-ADPCM i ren Rust, 16 kHz og 20 ms per pakke. Lyden går i en egen `broadcast`-kanal, bare til dem i talekanalen, så en treg klient mister lyd i stedet for chatmeldinger.
- `src/screen.rs`: skjermdeling. Skjermen skaleres ned og deles i ruter på 64 px. Bare endrede ruter sendes, som JPEG. Egen `broadcast`-kanal, så en treg seer mister ruter og aldri chat.
- `src/net.rs`, `src/config.rs`, `src/update.rs`: tilkobling (TCP, så QUIC), lagret innlogging og sjekk av ny versjon, delt mellom appen og terminalklienten.
- `src/games.rs`, `src/e2e.rs`, `src/bot.rs`: spill, kryptering (X25519 og ChaCha20-Poly1305) og Claude-boten.
- `app/src/`: `net.rs` kjører nettverket i en tokio-tråd og vekker vinduet bare når noe skjer. `state.rs` bygger tilstanden fra hendelsene. `app.rs` og `app/` tegner vinduet (rom, chat, innstillinger, kommandopalett, skjermdeling og tale). `voice.rs` og `voice/` har lydtråden, støydemping og ekkodemping. `screen.rs`, `sound.rs`, `media.rs`, `memo.rs` og `varsel.rs` gir skjermdeling, lydeffekter, bilder, talemeldinger og systemvarsler. `theme.rs`, `card.rs` og `messages.rs` tegner utseendet.
- `src/bin/client/`: terminalklienten (ratatui). `src/bin/loadtest.rs` er lasttesten, og `src/bin/demo.rs` er demoserveren.

## Hva som ikke er prøvd ennå

- **Ekkodemping med ekte lyd.** Den er bare testet på syntetisk lyd og i testmodus (`RUST_CHAT_VOICE_TEST`). Den er av som standard til den er prøvd med en ekte mikrofon og høyttaler.
- **Docker og serverguiden.** `Dockerfile` og oppsettet i [docs/SERVER.md](docs/SERVER.md) er skrevet, men ikke bygget eller kjørt på en ekte Linux-maskin.
- **Windows og Linux.** Kode bak `#[cfg]` for disse systemene bygges bare i CI, ikke på utviklermaskinen.
- Mobil finnes ikke. Kameravideo finnes ikke. Linux kan ikke dele skjerm.

## Veikart

- [x] Chat med rom, historikk på disk, private og krypterte meldinger
- [x] Spill, tegnebrett, bilder, temaer og animert oppstart
- [x] Claude-bot, spamgrense og lasttest med 1000 klienter
- [x] Passordinnlogging (argon2id), lagrede DM-er og ventetid etter feil passord
- [x] Skrivebordsapp med venner, profilkort og «terminal-noir»
- [x] Talechat, skjermdeling og lydeffekter
- [x] Svar, reaksjoner, filer, egne emojier, klistremerker, lydtavle og private rom
- [x] Uleste per rom, romstyring, moderatorer og invitasjonskoder
- [x] Klienten husker serverens identitet
- [x] Ryddig nedstengning, tilkoblingsgrenser, daglig sikkerhetskopi
- [ ] Docker og serverguiden prøvd på en ekte Linux-maskin
- [ ] Signert app for Windows og Mac
- [ ] SSH-tilgang (`ssh chat.example.no`) uten nedlasting
