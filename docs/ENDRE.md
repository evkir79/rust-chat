# Prøve og endre appen

## Prøv den nyeste koden

```bash
scripts/test.sh
```

Et vindu merket **TEST** åpnes, med en egen testserver og eksempelbrukere. Den ekte serveren, kontoene og innstillingene dine blir ikke rørt. `scripts/test.sh 2` åpner to vinduer, så du kan chatte med deg selv.

La det stå åpent mens du endrer koden. Når du lagrer en fil, bygges appen og åpnes på nytt. Er det en feil i koden, står forklaringen i terminalen, og den forrige versjonen blir stående.

Første bygging tar et par minutter. Etter det går det som regel på noen sekunder.

## Hvor endrer jeg hva?

| Jeg vil endre … | Fil |
|---|---|
| Farger og temaer | `app/src/theme.rs`, lista `PALETTES` |
| Skrift og størrelser | `app/src/theme.rs`, `apply` og `mono` |
| Knapper, bokser og rader | `app/src/app/widgets.rs` |
| Innloggingen | `app/src/app/login.rs` |
| Rommene og kolonnene på sidene | `app/src/app/sidebar.rs` |
| Meldingene i chatten | `app/src/messages.rs` |
| Inndatafeltet og kommandoer i appen | `app/src/app/input.rs` |
| Innstillinger og hjelp | `app/src/app/settings.rs` |
| Stripene øverst og nederst | `app/src/app/bars.rs` |
| Profilkortet | `app/src/card.rs` |
| Lyder (toner og styrke) | `app/src/sound/synth.rs` |
| Talechat, støydemping og ekkodemping | `app/src/voice.rs`, `app/src/voice/dsp.rs`, `app/src/voice/aec.rs` |
| Skjermdeling | `app/src/screen.rs` (og `app/src/app/calls.rs` for visningen) |
| Tekstene i `/hjelp` | Kommandoene: `src/commands.rs`. Taster og appens egne kommandoer: `app/src/app/settings.rs` (`help_entries`) |
| Hva serveren gjør med en kommando | `src/hub.rs` og `src/hub/` |
| Terminalklienten | `src/bin/client/` |
| Eksempelbrukerne i testen | `src/bin/demo.rs` |

**Prøv selv:** start testen, åpne `app/src/theme.rs`, finn `PALETTES`, bytt en av fargene i «rav» og lagre.

## Når du er fornøyd

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
scripts/macos-app.sh --installer
```

Den siste legger den nye versjonen i `~/Applications` på din egen Mac. Vennene dine får den først når en ny versjon lanseres (se README).

Angre alt du har endret i én fil siden sist den ble lagret i git: `git restore app/src/theme.rs`. Da forsvinner endringene for godt.
