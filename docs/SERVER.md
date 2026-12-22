# Flytte serveren til en leid Linux-maskin

Eksemplene bruker `chat.example.com`. Bytt ut med ditt eget navn eller maskinens IP-adresse.

## 1. Leie maskinen

- En liten virtuell maskin er nok til å begynne med. Vi har ikke målt hvor mye prosessor og minne serveren trenger under last. Disken må ha plass til filene brukerne laster opp (høyst 5 GB som standard) og sikkerhetskopiene.
- Velg x64 (Intel/AMD) og Ubuntu 24.04 eller Debian 13. Den ferdigbygde serveren er bygget på GitHubs `ubuntu-latest`, så den kan kreve en nyere glibc enn eldre utgaver har. Har du en eldre utgave, bygg serveren selv med `cargo build --release -p rust-chat`.
- Logg inn med SSH-nøkkel, ikke passord.
- Pek gjerne et domenenavn til maskinen. Da kan du bytte maskin senere uten å bygge appen på nytt.

## 2. Legge inn serveren

Last ned `rust-chat-server-linux-x64` fra Releases-siden på GitHub, og kopier den til maskinen sammen med `docs/rust-chat.service`:

```bash
scp rust-chat-server-linux-x64 docs/rust-chat.service bruker@chat.example.com:
```

Ryddig avslutning, grenser for tilkoblinger og `/serverinfo` finnes bare i utgaver nyere enn v0.7.1. Har du ikke laget en ny utgave ennå, må du gjøre det først (bytt versjonsnummer og dytt en `v*`-tag).

På maskinen:

```bash
sudo useradd --system --home-dir /var/lib/rust-chat --shell /usr/sbin/nologin rust-chat
sudo install -m 755 rust-chat-server-linux-x64 /usr/local/bin/rust-chat-server
sudo install -m 644 rust-chat.service /etc/systemd/system/rust-chat.service
sudo install -d -m 700 -o rust-chat -g rust-chat /var/lib/rust-chat
```

Ikke start den ennå hvis du skal flytte med deg data (punkt 4).

## 3. Brannmur

```bash
sudo ufw allow OpenSSH
sudo ufw allow 8080/udp
sudo ufw allow 8080/tcp
sudo ufw enable
```

Åpne de samme portene hos leverandøren hvis de har en egen brannmur.

- **UDP** er QUIC, som alltid er kryptert. Det er denne appen bør bruke.
- **TCP** er ukryptert: passord og meldinger kan leses underveis. Den trengs bare for `nc` og svært gamle klienter. Bruker alle appen med `udp://`-adresse, kan du la TCP-porten være stengt.

## 4. Flytte data fra dagens server

Alt ligger i mappen serveren startes fra i dag (med mindre du har satt `CHAT_…`-variabler):

| Fil | Innhold |
|---|---|
| `server-identitet.pem` | Serverens nøkkel |
| `brukere.json` | Kontoer |
| `dm.jsonl` | Private samtaler |
| `chat-historikk.jsonl` | Rommenes historikk |
| `felles.json` | Rom, emojier, klistremerker og lyder |
| `chat-filer/` | Opplastede filer |

1. **Stopp den gamle serveren først** (Ctrl+C), og ikke start den igjen. To servere i drift gir to ulike historikker.
2. Fra den mappen:

   ```bash
   tar -czf flytting.tar.gz server-identitet.pem brukere.json dm.jsonl chat-historikk.jsonl felles.json chat-filer
   scp flytting.tar.gz bruker@chat.example.com:
   ```

   Mangler en av filene (for eksempel `felles.json`), tar du den bare bort fra lista.
3. På den nye maskinen:

   ```bash
   sudo tar -xzf flytting.tar.gz -C /var/lib/rust-chat
   sudo chown -R rust-chat:rust-chat /var/lib/rust-chat
   rm flytting.tar.gz
   sudo systemctl daemon-reload
   sudo systemctl enable --now rust-chat
   journalctl -u rust-chat -n 30
   ```

4. Sjekk at loggen viser samme fingeravtrykk og samme antall brukerkontoer som før. Slett `flytting.tar.gz` på den gamle maskinen også: den inneholder serverens hemmelige nøkkel.

`server-identitet.pem` **må** bli med. Appen husker fingeravtrykket for hver adresse, og får brukerne en annen nøkkel på en adresse de kjenner, får de advarsel og nektes tilkobling.

### Administrator og andre innstillinger

```bash
sudo tee /etc/rust-chat.env >/dev/null <<'SLUTT'
CHAT_ADMINS=ditt-navn
SLUTT
sudo chmod 600 /etc/rust-chat.env
sudo systemctl restart rust-chat
```

Navnet må være registrert før serveren starter. `/serverinfo` i chatten viser oppetid, tilkoblede, plass brukt av filer og siste sikkerhetskopi.

| Variabel | Standard | Hva |
|---|---|---|
| `CHAT_MAX_CONNECTIONS` | `2000` | Høyeste antall tilkoblinger i alt |
| `CHAT_MAX_PER_IP` | `64` | Høyeste antall fra samme adresse, `0` for ingen grense |

Grensen per adresse gjelder ikke tilkoblinger fra maskinen selv, så en tunnel eller mellomtjener på samme maskin stopper ikke brukerne.

## 5. Appen må få den nye adressen

Adressen appen foreslår er bygd inn i den. Bygg på nytt med:

```bash
RUST_CHAT_SERVER=udp://chat.example.com:8080 cargo build --release -p rust-chat-app
```

For at utgavene på Releases skal få adressen, må du endre den i `src/net.rs` (`PUBLIC_SERVER`), eller legge `RUST_CHAT_SERVER` inn som `env` på byggesteget i `.github/workflows/release.yml`, før du lager neste utgave. På Mac virker også `RUST_CHAT_SERVER=… scripts/macos-app.sh`.

Dette skjer hos brukerne:

- Ingen advarsel om identitet, så lenge nøkkelen ble med.
- Appen husker serveren den brukte sist. De som har brukt den før, må velge **offentlig** én gang på innloggingen. De som ikke vil oppdatere, kan velge **annen …** og skrive `udp://chat.example.com:8080`.
- Innloggingen huskes per adresse, så alle må skrive passordet én gang. Kontoer, venner og meldinger er de samme.

Når alle er over, kan du fjerne tunnelen på den gamle maskinen.

## Oppdatere

```bash
sudo cp /usr/local/bin/rust-chat-server /usr/local/bin/rust-chat-server.forrige
sudo install -m 755 rust-chat-server-linux-x64 /usr/local/bin/rust-chat-server
sudo systemctl restart rust-chat
```

Klientene får beskjed om at serveren starter på nytt, og appen kobler seg til igjen selv. Virker ikke den nye, kopierer du `.forrige` tilbake og starter på nytt.

## Oppgradering og tilbakerulling

Gjelder mellom v0.7.1 og nyere utgaver.

**Oppgradere:** serveren og appen kan byttes i hvilken rekkefølge som helst. Den gamle appen virker mot ny server, og den nye appen virker mot gammel server (kvitteringer, uleste per rom, invitasjonskoder og romvinduet kommer først når serveren er ny). Kontoer, meldinger, filer og serverens fingeravtrykk er de samme etterpå, og ingen må logge inn på nytt.

**Rulle tilbake til v0.7.1:** meldinger, DM-er, kontoer, filer, private rom med medlemmer og fingeravtrykket beholdes. Den gamle serveren kjenner ikke de nye feltene, og fjerner dem første gang den lagrer `felles.json` og `brukere.json`:

- moderatorer i rommene
- `/romstum`: **de dempede kan skrive igjen med en gang**
- hvem som er tatt ut av et rom, og invitasjonskodene
- hva hver enkelt har lest i rommene (etter neste oppgradering regnes alt som lest)

Det kommer ikke tilbake når du oppgraderer igjen. Ta vare på `felles.json` før du ruller tilbake:

```bash
sudo systemctl stop rust-chat
sudo cp -p /var/lib/rust-chat/felles.json /root/felles.json.ny
sudo cp /usr/local/bin/rust-chat-server.forrige /usr/local/bin/rust-chat-server
sudo systemctl start rust-chat
```

Når du oppgraderer igjen, kan du stoppe serveren og kopiere `felles.json.ny` tilbake til `/var/lib/rust-chat/felles.json` (eier `rust-chat`). Da forsvinner endringene i rom, emojier, klistremerker og lyder som er gjort i mellomtiden.

Den gamle serveren tar sine egne sikkerhetskopier, uten de nye feltene, og beholder bare 7. Ikke stol på at kopien fra før tilbakerullingen ligger der en uke senere.

## Sikkerhetskopi

Serveren tar én kopi per dag i `/var/lib/rust-chat/sikkerhetskopi` og beholder de 7 siste. `CHAT_BACKUP` i `/etc/rust-chat.env` flytter den (mappen må da stå i `ReadWritePaths=` i tjenestefilen), og `av` slår den av.

Kopien ligger på samme disk som serveren. Hent den jevnlig hjem til din egen maskin:

```bash
# på serveren
sudo tar -czf kopi.tar.gz -C /var/lib/rust-chat sikkerhetskopi
sudo chown "$USER" kopi.tar.gz && chmod 600 kopi.tar.gz
# hjemme
scp bruker@chat.example.com:kopi.tar.gz .
```

Hente tilbake en dag (bytt ut datoen):

```bash
sudo systemctl stop rust-chat
sudo cp -R /var/lib/rust-chat/sikkerhetskopi/2026-12-22/. /var/lib/rust-chat/
sudo chown -R rust-chat:rust-chat /var/lib/rust-chat
sudo systemctl start rust-chat
```

Filene i `chat-filer` er harde lenker i kopien, så `cp` kan si at noen av dem allerede er den samme filen. Det er i orden.

Kopiene inneholder serverens hemmelige nøkkel og private meldinger. Ikke legg dem et sted andre kan lese.

## Alternativ: Docker

**Ikke prøvd:** `Dockerfile` er skrevet, men aldri bygd eller kjørt, fordi Docker ikke fantes der den ble laget.

```bash
docker build -t rust-chat-server .
docker run -d --name rust-chat --restart unless-stopped \
  -p 8080:8080/tcp -p 8080:8080/udp \
  -v rust-chat-data:/data -e CHAT_ADMINS=ditt-navn \
  rust-chat-server
```

- Serveren kjører som brukeren `chat` (uid 10001), og alt ligger i volumet `/data`. Kopierer du inn filer, må de eies av 10001.
- Porter publisert av Docker går utenom `ufw`. La være å publisere TCP-porten hvis den skal være stengt.
- Viser loggen Docker sin interne adresse for alle brukerne, sett `CHAT_MAX_PER_IP=0`.
