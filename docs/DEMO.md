# Vise fram Rust Chat

En gjennomgang på rundt fem minutter. Den trenger ikke internett.

```bash
scripts/demo.sh
```

Skriptet starter en egen demoserver på maskinen og åpner to vinduer, Even og Kari. Det rører ikke den ekte serveren, kontoene eller innstillingene dine. Ola og Mia er skriptede eksempelbrukere; si det hvis noen spør.

## Før du begynner

- Kjør `scripts/demo.sh` én gang på forhånd. Første bygging tar noen minutter.
- macOS spør om tilgang til mikrofon og skjermopptak. Gi tilgang i god tid, og start demoen på nytt etterpå. Startes demoen fra Terminal, kan det være Terminal som står i lista.
- Bruk hodetelefoner. To vinduer på samme maskin gir ellers ekko når begge er i talekanalen.
- Slå på «Ikke forstyrr», så private varsler ikke vises når du deler skjermen.

## Rekkefølge

1. **Chat.** Skriv en melding i Evens vindu og se den komme i Karis. Skriv `/` for å vise forslagene. Hold pekeren over en melding for å svare, reagere eller redigere.
2. **Filer og emojier.** Dra et bilde inn i vinduet. Ctrl+E åpner velgeren: legg til en egen emoji med «+ legg til» og bruk den med en gang. Hold Shift for en superreaksjon.
3. **Profilkort.** Klikk på Kari, og trykk Ctrl/Cmd+P for å endre ditt eget kort.
4. **Uttrykket.** Cmd+K åpner kommandopaletten. Bytt fosforfarge der eller nederst til høyre.
5. **Tale.** Trykk «bli med i tale» i begge vinduene. «lyder» åpner lydtavla.
6. **Skjermdeling.** Trykk «del skjermen» i Evens vindu, velg kvalitet og skjerm, og trykk «se på» i Karis. Vis stripen øverst med antall seere. «Større» fyller vinduet.
7. **Spill.** Skriv `/ttt Kari`, og klikk i brettet.

## Tall du kan vise til

Målt på utviklermaskinen, og de kan gjentas med kommandoene i README:

- 500 samtidige klienter: 618 000 leveringer i sekundet, median 12 ms, p99 19 ms
- Skjermdeling av en skjerm på 3440×1440: rundt 40 ms per bilde fra fangst til ferdig bilde hos seeren, uten nettet

## Ærlige svar på vanlige spørsmål

- **Er alt ende-til-ende-kryptert?** Nei. `/emsg` er det. Vanlig chat, tale og skjermdeling er kryptert på veien over QUIC, men serveren kan lese dem. Over vanlig TCP er de ikke kryptert.
- **Kan klienten vite at den snakker med riktig server?** Ja, fra andre gang. Den husker serverens fingeravtrykk første gang den kobler til over QUIC, og stopper med en advarsel hvis det endrer seg. Den første tilkoblingen må den stole på, og vanlig TCP har ingen slik sjekk.
- **Hvor kjører den offentlige serveren?** På én Mac, gjennom en gratis tunnel. Den er nede når maskinen er av. En ekte lansering trenger en leid server.
- **Hvorfor advarer Windows og Mac?** Programmene er ikke signert. Det krever betalte utviklersertifikater.
- **Koster noe av dette penger for brukeren?** Nei. Det Discord tar betalt for i Nitro (store filer, egne og animerte emojier, klistremerker, profilrammer, temaer, lydtavle, lange meldinger) er gratis for alle her.
- **Hva mangler?** Mobil, ekkodemping, video fra kamera og skjermdeling fra Linux.
