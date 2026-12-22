//! Alle kommandoene, med forklaring. Deles av skrivebordsappen og terminalklienten:
//! forslagsmenyen, Tab-fullføring og `/hjelp`. Her ligger også emoji-snarveiene.

pub struct Cmd {
    pub name: &'static str,
    /// Hva som skal skrives etter kommandoen, f.eks. `<navn>`. Tom hvis ingenting.
    pub args: &'static str,
    pub help: &'static str,
    pub group: &'static str,
}

impl Cmd {
    /// Kommandoer uten argumenter kjøres med en gang de velges i menyen.
    pub fn instant(&self) -> bool {
        self.args.is_empty()
    }

    pub fn usage(&self) -> String {
        if self.args.is_empty() {
            self.name.to_string()
        } else {
            format!("{} {}", self.name, self.args)
        }
    }
}

const fn cmd(
    name: &'static str,
    args: &'static str,
    help: &'static str,
    group: &'static str,
) -> Cmd {
    Cmd {
        name,
        args,
        help,
        group,
    }
}

pub const GROUPS: [&str; 8] = [
    "Chat", "Konto", "Venner", "Rom", "Profil", "Moro", "Admin", "Annet",
];

pub const ALL: [Cmd; 65] = [
    cmd(
        "/dm",
        "<navn>",
        "åpne en lagret samtale (Esc lukker)",
        "Chat",
    ),
    cmd(
        "/registrer",
        "<navn> <passord>",
        "lag en fast bruker",
        "Konto",
    ),
    cmd(
        "/logginn",
        "<navn> <passord>",
        "logg inn på brukeren din",
        "Konto",
    ),
    cmd("/msg", "<navn> <tekst>", "privat melding", "Chat"),
    cmd(
        "/emsg",
        "<navn> <tekst>",
        "kryptert privat melding 🔒",
        "Chat",
    ),
    cmd("/me", "<handling>", "f.eks. /me danser", "Chat"),
    cmd(
        "/bilde",
        "<fil>",
        "del et bilde (eller dra filen inn)",
        "Chat",
    ),
    cmd("/fil", "<sti>", "send en fil (logg inn først)", "Chat"),
    cmd("/søk", "<tekst>", "søk i meldingene i rommet", "Chat"),
    cmd("/festet", "", "vis de festede meldingene", "Chat"),
    cmd(
        "/avstemning",
        "<spørsmål | valg | valg>",
        "start en avstemning i rommet",
        "Chat",
    ),
    cmd(
        "/join",
        "<rom>",
        "gå til et rom (lages hvis det ikke finnes)",
        "Rom",
    ),
    cmd("/loggut", "", "logg ut (og glem innloggingen her)", "Konto"),
    cmd("/rom", "", "vis alle rom", "Rom"),
    cmd("/tale", "[av]", "bli med i talen i rommet (i appen)", "Rom"),
    cmd(
        "/skjerm",
        "[av]",
        "del skjermen din med rommet (i appen)",
        "Rom",
    ),
    cmd("/liste", "", "vis hvem som er her", "Rom"),
    cmd("/emne", "<tekst>", "sett emnet i rommet", "Rom"),
    cmd("/privat", "", "gjør rommet privat eller åpent", "Rom"),
    cmd(
        "/inviter",
        "<navn>",
        "slipp noen inn i et privat rom",
        "Rom",
    ),
    cmd("/fjern", "<navn>", "send noen ut av rommet", "Rom"),
    cmd("/rominfo", "", "vis alt om rommet", "Rom"),
    cmd(
        "/moderator",
        "<navn> [av]",
        "gi eller ta fra noen ansvar i rommet",
        "Rom",
    ),
    cmd(
        "/romstum",
        "<navn> <min>",
        "demp noen i dette rommet (0 opphever)",
        "Rom",
    ),
    cmd(
        "/invitasjon",
        "[ny|trekk]",
        "invitasjonskoder til et privat rom",
        "Rom",
    ),
    cmd("/kode", "<kode>", "bli med med en invitasjonskode", "Rom"),
    cmd("/slettrom", "", "slett rommet (bare eieren)", "Rom"),
    cmd("/nick", "<navn>", "bytt navn", "Profil"),
    cmd("/farge", "<farge>", "bytt farge på navnet ditt", "Profil"),
    cmd("/tema", "<navn>", "bytt farger på hele chatten", "Profil"),
    cmd("/profil", "[navn]", "vis et profilkort", "Profil"),
    cmd(
        "/status",
        "<tekst>",
        "kort tekst under navnet ditt",
        "Profil",
    ),
    cmd("/bio", "<tekst>", "om deg, på profilkortet", "Profil"),
    cmd(
        "/avatar",
        "<emoji>",
        "emoji i stedet for forbokstaven",
        "Profil",
    ),
    cmd(
        "/banner",
        "<design>",
        "solnedgang, hav, skog, neon, galakse …",
        "Profil",
    ),
    cmd("/aksent", "<#hex>", "aksentfarge på profilkortet", "Profil"),
    cmd(
        "/effekt",
        "<effekt>",
        "stjerner, bobler, snø, konfetti",
        "Profil",
    ),
    cmd(
        "/ramme",
        "<ramme>",
        "puls, flamme, glitch, regnbue, radar, krone",
        "Profil",
    ),
    cmd(
        "/skrivestil",
        "<stil>",
        "slange, puls, blokk, bølge, radar",
        "Profil",
    ),
    cmd(
        "/navnestil",
        "<stil>",
        "overgang, glød, regnbue, bølge",
        "Profil",
    ),
    cmd(
        "/aksent2",
        "<#hex>",
        "andre aksentfarge: fargeovergang på kortet",
        "Profil",
    ),
    cmd(
        "/inngangslyd",
        "<lyd>",
        "lyd som spilles når du kommer inn i talen",
        "Profil",
    ),
    cmd("/venn", "", "vis vennene dine", "Venner"),
    cmd(
        "/venn",
        "<navn>",
        "send eller godta en venneforespørsel",
        "Venner",
    ),
    cmd("/uvenn", "<navn>", "fjern en venn eller avslå", "Venner"),
    cmd("/blokker", "<navn>", "skjul og avvis en bruker", "Venner"),
    cmd(
        "/opphevblokk",
        "<navn>",
        "slutt å blokkere en bruker",
        "Venner",
    ),
    cmd("/roll", "[2d6]", "kast terninger", "Moro"),
    cmd("/flip", "", "kast mynt", "Moro"),
    cmd("/8ball", "<spørsmål>", "spør den magiske kula", "Moro"),
    cmd("/ttt", "<navn>", "utfordre noen til tre på rad", "Moro"),
    cmd("/tegn", "", "åpne tegnebrettet", "Moro"),
    cmd("/tøm", "", "tøm tegnebrettet", "Moro"),
    cmd(
        "/lydtavle",
        "<lyd>",
        "spill en lyd fra lydtavla i talen",
        "Moro",
    ),
    cmd("/nøkkel", "", "vis krypteringsnøkler", "Annet"),
    cmd("/hjelp", "", "vis denne lista", "Annet"),
    cmd("/avslutt", "", "lukk chatten", "Annet"),
    cmd("/ttt", "slutt", "avslutt tre på rad", "Moro"),
    cmd("/ttt", "<1-9>", "sett merke i en rute", "Moro"),
    cmd("/dm", "", "vis samtalene dine", "Chat"),
    cmd("/kast", "<navn>", "kast ut en bruker (admin)", "Admin"),
    cmd(
        "/utesteng",
        "<navn>",
        "steng ute en bruker (admin)",
        "Admin",
    ),
    cmd(
        "/opphev",
        "<navn>",
        "opphev utestenging eller demping (admin)",
        "Admin",
    ),
    cmd(
        "/serverinfo",
        "",
        "vis hvordan serveren har det (admin)",
        "Admin",
    ),
    cmd(
        "/stum",
        "<navn> <min>",
        "demp en bruker på hele serveren i antall minutter (admin)",
        "Admin",
    ),
];

/// Kommandoene som passer til det som er skrevet, f.eks. `/n` → `/nick`, `/nøkkel`.
/// Tom når menyen ikke skal vises.
pub fn matching(input: &str) -> Vec<&'static Cmd> {
    if !input.starts_with('/') || input.contains(' ') {
        return Vec::new();
    }
    let typed = input.to_lowercase();
    let mut seen = Vec::new();
    ALL.iter()
        .filter(|c| c.name.starts_with(&typed))
        // Vis hver kommando bare én gang i menyen.
        .filter(|c| {
            let new = !seen.contains(&c.name);
            seen.push(c.name);
            new
        })
        .collect()
}

/// `/hjelp` som ryddige linjer, gruppert.
pub fn help_lines() -> Vec<String> {
    let width = ALL
        .iter()
        .map(|c| c.usage().chars().count())
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    for group in GROUPS {
        out.push(group.to_string());
        for c in ALL.iter().filter(|c| c.group == group) {
            out.push(format!("  {:<width$}  {}", c.usage(), c.help));
        }
    }
    out.push("Skriv @claude for å spørre boten, og @navn for å nevne noen.".into());
    out.push("Tips: skriv / for å få opp menyen, Tab fullfører navn.".into());
    out
}

/// `:navn:` blir til emoji før meldingen sendes.
pub const EMOJI: [(&str, &str); 24] = [
    (":fire:", "🔥"),
    (":rust:", "🦀"),
    (":krabbe:", "🦀"),
    (":heart:", "❤️"),
    (":hjerte:", "❤️"),
    (":smile:", "😄"),
    (":lol:", "😂"),
    (":wink:", "😉"),
    (":cool:", "😎"),
    (":think:", "🤔"),
    (":cry:", "😢"),
    (":wow:", "😮"),
    (":+1:", "👍"),
    (":-1:", "👎"),
    (":clap:", "👏"),
    (":wave:", "👋"),
    (":party:", "🎉"),
    (":rocket:", "🚀"),
    (":star:", "⭐"),
    (":skull:", "💀"),
    (":eyes:", "👀"),
    (":100:", "💯"),
    (":coffee:", "☕"),
    (":pizza:", "🍕"),
];

pub fn emojify(text: &str) -> String {
    if !text.contains(':') {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (code, emoji) in EMOJI {
        out = out.replace(code, emoji);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_filters() {
        let names: Vec<_> = matching("/n").iter().map(|c| c.name).collect();
        assert_eq!(names, ["/nick", "/navnestil", "/nøkkel"]);
        let names: Vec<_> = matching("/l").iter().map(|c| c.name).collect();
        assert_eq!(names, ["/logginn", "/loggut", "/liste", "/lydtavle"]);
        assert_eq!(matching("/").len(), 61);
        assert!(matching("/nick even").is_empty());
        assert!(matching("hei").is_empty());
    }

    #[test]
    fn every_group_is_listed() {
        for c in &ALL {
            assert!(GROUPS.contains(&c.group), "{} mangler gruppe", c.name);
        }
        assert!(ALL.iter().any(|c| c.name == "/stum" && c.group == "Admin"));
        assert!(ALL.iter().all(|c| c.name != "/svar"));
    }

    #[test]
    fn emoji_shortcuts() {
        assert_eq!(emojify("hei :wave: :rust:"), "hei 👋 🦀");
        assert_eq!(emojify("ingen kolon"), "ingen kolon");
    }
}
