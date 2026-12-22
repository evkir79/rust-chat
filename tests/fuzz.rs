//! Tusenvis av halvgale linjer rett inn i [`Hub`]. Ingenting skal krasje.
//! Fast frø, så en feil kan gjentas.

use rust_chat::Hub;
use rust_chat::commands::ALL;
use rust_chat::files::{Files, Limits};
use rust_chat::hub::Client;

/// xorshift64*: liten og lik hver gang.
struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

/// Kommandoer som ikke står i lista appen viser.
const HIDDEN: [&str; 24] = [
    "/typing",
    "/pixel",
    "/img",
    "/key",
    "/pubkey",
    "/canvas",
    "/enhet",
    "/token",
    "/svar",
    "/rediger",
    "/slett",
    "/reager",
    "/fest",
    "/eldre",
    "/søkdm",
    "/fil",
    "/vedlegg",
    "/dmvedlegg",
    "/kort",
    "/avatarbilde",
    "/bannerbilde",
    "/serverinfo",
    "/skjerm",
    "/",
];

const WORDS: [&str; 40] = [
    "",
    " ",
    "kari",
    "ola",
    "sjef",
    "gjest-1",
    "claude",
    "@kari",
    "lobby",
    "#Spill",
    "0",
    "1",
    "9",
    "-1",
    "65535",
    "18446744073709551615",
    "99999999999999999999999999",
    "d",
    "0d0",
    "20d1000",
    "|",
    "a|b|c",
    "svar:",
    "svar:1",
    "ny",
    "slett",
    "se",
    "av",
    "super",
    ":a:",
    "1️⃣",
    "æøå",
    "İ",
    "\u{2028}",
    "\u{0}\u{1b}[31m",
    "#ff8800",
    "👨‍👩‍👧‍👦",
    "e2e:ikke-kryptert",
    "0123456789abcdef0123456789abcdef",
    "\t",
];

fn line(random: &mut Random, ids: &[u64]) -> String {
    let mut line = match random.below(10) {
        0 => String::new(),
        1 => "/".into(),
        2..5 => random.pick(&HIDDEN).into(),
        _ => ALL[random.below(ALL.len())].name.to_string(),
    };
    // Registrering hasher passord, og det tar for lang tid til å gjøres tusen ganger.
    if line == "/registrer" {
        line = "/registrer kort x".into();
    }
    for _ in 0..random.below(5) {
        if random.below(8) > 0 {
            line.push(' ');
        }
        if !ids.is_empty() && random.below(6) == 0 {
            line.push_str(&ids[random.below(ids.len())].to_string());
        } else {
            line.push_str(random.pick(&WORDS));
        }
    }
    if random.below(200) == 0 {
        line.push_str(&random.pick(&WORDS).repeat(3000));
    }
    line
}

fn collect_ids(client: &mut Client, ids: &mut Vec<u64>) {
    while let Some((_, event)) = client.try_recv() {
        if let Some(extra) = event.extra() {
            ids.push(extra.id);
        }
    }
    let excess = ids.len().saturating_sub(50);
    ids.drain(..excess);
}

#[test]
fn thousands_of_odd_lines_do_not_crash() {
    let dir = std::env::temp_dir().join(format!("rust-chat-fuzz-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let files = Files::open(&dir.join("filer"), Limits::default()).unwrap();
    let hub = Hub::new().with_files(files).with_admins(&["sjef".into()]);
    let mut clients: Vec<Client> = (0..4).map(|_| hub.join()).collect();
    for (client, name) in clients.iter_mut().zip(["sjef", "kari", "ola"]) {
        client.input(&format!("/registrer {name} hemmelig1"));
    }
    let mut random = Random(0x5EED_CAFE_F00D);
    let mut ids = Vec::new();
    for n in 0..20_000 {
        let who = random.below(clients.len());
        let text = line(&mut random, &ids);
        clients[who].input(&text);
        match random.below(50) {
            0 => clients[who].voice_frame(&text),
            1 => clients[who].screen_tile(random.pick(&WORDS)),
            2 => clients[who].screen_tile("64 64 0 0 AAAA"),
            3 if n % 7 == 0 => clients[who] = hub.join(),
            _ => {}
        }
        if n % 20 == 0 {
            collect_ids(&mut clients[who], &mut ids);
        }
    }
    drop(clients);
    assert_eq!(hub.user_count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
