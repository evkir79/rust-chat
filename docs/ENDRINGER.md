# Endringer

## v0.8.0 (2026-12-22)

### Nytt

- **Uleste per rom.** Rom med nye meldinger er merket i sidepanelet, og nye meldinger får en strek i loggen. Du kan hoppe til nyeste melding.
- **Romvindu.** Høyreklikk et rom, eller klikk navnet øverst, for å se og endre emne, medlemmer, moderatorer, invitasjonskoder og festede meldinger. Rom kan festes i sidepanelet.
- **Invitasjonskoder til private rom.** Eieren lager en kode i romvinduet eller med `/invitasjon ny`, og den som har koden skriver `/kode <kode>`. Hver kode har tidsfrist og et tak på antall bruk.
- **Moderatorer.** Eieren kan gjøre andre til moderatorer (`/moderator`). De kan slette andres meldinger, dempe (`/romstum`) og ta ut folk i det rommet.
- **Demp et rom for deg selv** ved å høyreklikke på det.
- **Bedre tale:** valg av mikrofon og høyttaler, støydemping, trykk for å snakke, justerbar følsomhet og mikrofontest.
- **Tale på tvers av rom.** Du blir i talen når du bytter rom eller åpner en privat samtale.
- **Ekkodemping** (av som standard). Den er bare prøvd på syntetisk lyd, ikke med ekte lyd fra høyttaler og mikrofon.
- **Skjermdeling av et vindu.** Du kan dele et enkelt vindu i stedet for hele skjermen. Før du deler, ser du forhåndsbilder og velger mellom skarp tekst og jevn bevegelse. Opptil fire kan dele i samme rom.
- **Talemeldinger.** Knappen med ● ved meldingsfeltet tar opp en talemelding som sendes som vedlegg.
- **Bilder.** Lim inn et bilde fra utklippstavla og se forhåndsvisningen før du sender. Opplastinger står i kø, og du kan avbryte dem. Bilder kan vises stort.
- **Kvittering på meldinger.** En melding vises som «sendes …» til serveren har den. Ryker forbindelsen, sendes den på nytt uten å bli dobbel. Går det ikke, står den som «ikke sendt» med «prøv igjen». Det som ikke er bekreftet, er der også etter at appen har vært lukket, og sendes da bare om du ber om det. Krypterte meldinger lagres ikke.
- **Utkast** blir liggende når du bytter rom eller samtale, og klikk på et sitat hopper til meldingen det svarer på.
- **Oppdateringsvarsel.** Appen ser etter ny versjon ved oppstart og to ganger i døgnet. `/oppdatering` sjekker med en gang.
- **Innstillingsvindu** (Ctrl/Cmd+,) og **hjelpevindu** (`/hjelp`).
- **Terminalklienten** har nå svar, reaksjoner, avstemninger, filer, søk, eldre meldinger og beskjed når det finnes ny versjon.
- **Serveren** tar en sikkerhetskopi hver dag og beholder de siste sju. Den har `/serverinfo` for administratorer, grenser på antall tilkoblinger, og avslutter ryddig ved Ctrl+C.

### Bedre

- **Nye lydeffekter.** Lydene er laget på nytt som myke, rolige toner med jevn styrke. Mange varsler på rad gir ikke lenger en lyd for hvert, og høye lydfiler fra andre dempes.
- **Nytt appikon:** R-en fra logoen. `/ikon` har fortsatt sju farger å velge mellom. Logoen på innloggingen står ikke lenger skjevt.
- **Hurtigtaster.** Alt+↑ og Alt+↓ bytter rom, Ctrl/Cmd+1–9 går til rom 1–9, og Ctrl/Cmd+↑ og ↓ blar i det du har sendt.
- **Tekststørrelse.** Ctrl/Cmd+plus og minus endrer størrelsen på teksten, og vanlig størrelse gjenopprettes med Ctrl/Cmd+0. Appen husker vindusstørrelsen.
- **Innlogging og velkomst.** Feil vises ved feltet de gjelder, og nye brukere får fire forslag til hva de kan begynne med.
- **Lange samtaler** tegnes raskere, særlig når du endrer bredden på vinduet.
- **Pil opp i tomt felt** redigerer den siste meldingen din.
- **Skjermdeling på treg linje.** Talen kommer fram før skjermbildene, og den som ser på får det nyeste bildet. Den som ser på, kan zoome og bruke fullskjerm.

### Rettet

- Et slettet privat rom kunne komme tilbake som et åpent rom etter en sen melding.
- Dempede kunne skrive med noen av kommandoene, og man kunne bli værende i et privat rom etter å ha logget ut.
- Flere passordforsøk samtidig slapp unna ventetiden.
- `/me` og bilder kunne skjule eldre uleste meldinger.
- Tekst du skrev, går ikke tapt eller havner i feil rom når du bytter rom, mister forbindelsen eller logger ut.
- Svar fra varselet på `/me` og bilder går ikke tapt.
- Alt+piltaster bytter rom uten å åpne mikrofonen.
- Lange animerte bilder har en øvre grense for antall bilder.
- Filnavn fra andre personer blir renset før de lagres på serveren.

## v0.7.1 (2026-12-19)

- Systemvarsler med svar på Mac. Appen lever videre i bakgrunnen.

## v0.7.0 (2026-12-19)

- Skjermdeling, lydeffekter, ventetid etter feil passord, tilbake til rommet etter brudd.
- Demo (`scripts/demo.sh`).
- Svar, reaksjoner, redigering, søk og festing. Filer, egne emojier, klistremerker og lydtavle.
- Private rom og moderering. Rammer, navnestiler, temaer og appikon.
- Serveridentitet: klienten husker serverens fingeravtrykk.

## v0.6.1 (2026-12-17)

- Rød stripe øverst mens appen ikke er koblet til. Den forklarer feilen, teller ned til neste forsøk og har knappene «prøv nå» og «bytt server».

## v0.6.0 (2026-12-17)

- Talechat per rom.
- Offentlig server som standard, med valg av offentlig, lokal eller annen server ved innlogging.
- Alle kommandoene virker i appen. Forslagsliste over feltet.

## v0.5.0 (2026-12-17)

- Appen fikk utseendet «terminal-noir»: fosforfarger, IRC-logg, profilkort i ASCII og kommandopalett (Ctrl+K).

## v0.4.1 og tidligere

- v0.4.1: appen henger ikke lenger ved feil innlogging, og får en stripe når serveren er for gammel.
- v0.4.0: skrivebordsapp i egui, venner, egne profilkort og Mac-app.
- v0.3.3 og tidligere: versjonsnummer i klienten, faste brukere med passord, lagrede DM-er, rom, historikk, spill, bilder, tegnebrett og Claude-boten.
