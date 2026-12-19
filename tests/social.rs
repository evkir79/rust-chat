//! Svar, reaksjoner, redigering, private rom, blokkering, moderering og filer.

use std::path::PathBuf;

use rust_chat::files::{Files, Limits};
use rust_chat::hub::Client;
use rust_chat::protocol::Event;
use rust_chat::{Event as E, Hub};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("rust-chat-sosial-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&p).unwrap();
        Temp(p)
    }

    fn hub(&self) -> Hub {
        let f = |n: &str| self.0.join(n);
        Hub::with_history(&f("h.jsonl"))
            .unwrap()
            .with_accounts(&f("u.json"), &f("d.jsonl"))
            .unwrap()
            .with_shared(&f("f.json"))
            .unwrap()
            .with_files(Files::open(&f("filer"), Limits::default()).unwrap())
            .with_admins(&["Sjef".into()])
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn user(hub: &Hub, name: &str) -> Client {
    let mut c = hub.join();
    c.input(&format!("/registrer {name} hemmelig1"));
    assert_eq!(c.profile().name, name);
    c
}

fn login(hub: &Hub, name: &str) -> Client {
    let mut c = hub.join();
    c.input(&format!("/logginn {name} hemmelig1"));
    assert_eq!(c.profile().name, name);
    c
}

fn drain(c: &mut Client) -> Vec<Event> {
    std::iter::from_fn(|| c.try_recv().map(|(_, e)| e)).collect()
}

fn said(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            E::System { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn history(c: &Client) -> Vec<Event> {
    c.room_snapshot()
        .into_iter()
        .find_map(|e| match e {
            E::History { events } => Some(events),
            _ => None,
        })
        .unwrap()
}

/// Id-en til meldingen med denne teksten i rommet.
fn id(c: &Client, text: &str) -> u64 {
    history(c)
        .iter()
        .rev()
        .find(|e| e.message().is_some_and(|(_, t)| t == text))
        .and_then(|e| e.extra())
        .unwrap_or_else(|| panic!("fant ikke {text}"))
        .id
}

#[test]
fn reply_edit_react_pin_and_delete_survive_restart() {
    let t = Temp::new();
    let (first, gone);
    {
        let hub = t.hub();
        let (mut even, mut kari) = (user(&hub, "Even"), user(&hub, "Kari"));
        even.input("hei");
        first = id(&even, "hei");
        kari.input(&format!("/svar {first} hei selv"));
        kari.input(&format!("/reager {first} 🦀"));
        even.input(&format!("/reager {first} 🦀 super"));
        // Bare egne meldinger kan festes av vanlige brukere.
        assert!(said(&kari.input(&format!("/fest {first}"))).contains("egne"));
        even.input(&format!("/fest {first}"));
        even.input(&format!("/rediger {first} hei alle"));
        even.input("feil");
        gone = id(&even, "feil");
        kari.input(&format!("/svar {gone} hva da?"));

        // Andres meldinger kan ikke endres.
        assert!(said(&kari.input(&format!("/rediger {first} tull"))).contains("egne"));
        assert!(said(&kari.input(&format!("/slett {first}"))).contains("egne"));
        drain(&mut kari);
        even.input(&format!("/slett {gone}"));
        let got = drain(&mut kari);
        assert!(got.contains(&E::Deleted { id: gone }));
        // Sitatet av den slettede meldingen er også borte.
        assert!(!format!("{:?}", history(&kari)).contains("feil"));
    }
    let hub = t.hub();
    let kari = login(&hub, "Kari");
    let h = history(&kari);
    assert!(!format!("{h:?}").contains("feil"));
    let hei = h.iter().find(|e| e.extra().is_some_and(|x| x.id == first));
    let hei = hei.unwrap();
    let x = hei.extra().unwrap();
    assert_eq!(hei.message().unwrap().1, "hei alle");
    assert!(x.edited && x.pinned);
    assert_eq!(x.reactions[0].names, ["Kari", "Even"]);
    assert_eq!(x.reactions[0].supers, ["Even"]);
    let quote = |e: &Event| e.extra().and_then(|x| x.reply.clone());
    assert!(h.iter().filter_map(quote).any(|q| q.id == first));
}

#[test]
fn guests_own_only_their_own_messages() {
    let hub = Hub::new();
    let (mut a, mut b) = (hub.join(), hub.join());
    a.input("/nick per");
    a.input("min");
    let m = id(&a, "min");
    a.input("/nick pål");
    b.input("/nick per");
    assert!(said(&b.input(&format!("/rediger {m} din"))).contains("egne"));
    a.input(&format!("/rediger {m} fortsatt min"));
    id(&a, "fortsatt min");
    assert!(said(&b.input(&format!("/reager {m} 👍"))).contains("Logg inn"));
}

#[test]
fn private_rooms_are_hidden_and_closed() {
    let t = Temp::new();
    let hub = t.hub();
    let (mut even, mut kari, mut ola) = (user(&hub, "Even"), user(&hub, "Kari"), user(&hub, "Ola"));
    even.input("/join plan");
    even.input("/emne Lansering");
    assert!(said(&even.input("/privat")).contains("privat"));
    even.input("hemmelig plan");
    assert!(said(&ola.input("/join plan")).contains("privat"));
    let rooms = |c: &Client| format!("{:?}", c.room_snapshot());
    assert!(!rooms(&ola).contains("plan"));
    let seen = format!("{:?}", drain(&mut ola).split_off(0));
    assert!(!seen.contains("hemmelig plan"));

    even.input("/inviter Kari");
    kari.input("/join plan");
    assert_eq!(kari.room(), "plan");
    drain(&mut ola);
    kari.input("/join lobby");
    kari.input("/join plan");
    assert!(
        !format!("{:?}", drain(&mut ola)).contains("plan"),
        "navnet lekker"
    );

    // Fjernet: økten avsluttes, og døra er stengt.
    drain(&mut kari);
    even.input("/fjern Kari");
    assert!(
        drain(&mut kari)
            .iter()
            .any(|e| matches!(e, E::Kicked { again: true, .. }))
    );
    drop(kari);
    let mut kari = login(&hub, "Kari");
    assert!(said(&kari.input("/join plan")).contains("privat"));

    // Rommet overlever omstart, med eier og emne.
    drop((even, kari, ola));
    let hub = t.hub();
    let mut even = login(&hub, "Even");
    assert!(rooms(&even).contains("Lansering"));
    even.input("/join plan");
    even.input("/slettrom");
    assert_eq!(even.room(), "lobby");
    drop(even);
    assert!(!format!("{:?}", login(&t.hub(), "Even").room_snapshot()).contains("plan"));
}

#[test]
fn blocking_and_moderation() {
    let t = Temp::new();
    let hub = t.hub();
    let (mut sjef, mut even, mut kari) =
        (user(&hub, "Sjef"), user(&hub, "Even"), user(&hub, "Kari"));
    kari.input("/blokker Even");
    assert!(said(&even.input("/msg Kari hei")).contains("kan ikke"));
    assert!(said(&even.input("/venn Kari")).contains("kan ikke"));
    kari.input("/opphevblokk Even");
    assert!(!said(&even.input("/msg Kari hei")).contains("kan ikke"));

    assert!(said(&even.input("/utesteng Kari")).contains("Bare administratorer"));
    sjef.input("/stum Even 5");
    assert!(said(&even.input("hallo")).contains("5 min"));
    assert!(said(&even.input("/me vinker")).contains("5 min"));
    sjef.input("/opphev Even");
    even.input("hallo");
    let m = id(&even, "hallo");
    sjef.input(&format!("/slett {m}"));
    assert!(!format!("{:?}", history(&even)).contains("hallo"));

    drain(&mut even);
    sjef.input("/utesteng Even");
    assert!(
        drain(&mut even)
            .iter()
            .any(|e| matches!(e, E::Kicked { again: false, .. }))
    );
    let mut again = hub.join();
    assert!(said(&again.input("/logginn Even hemmelig1")).contains("utestengt"));
}

#[test]
fn others_cannot_lock_you_out() {
    let hub = Hub::new();
    let mut even = hub.join();
    let device = even
        .input("/registrer Even hemmelig1")
        .into_iter()
        .find_map(|e| match e {
            E::LoggedIn { device, .. } => device,
            _ => None,
        })
        .expect("enhetsnøkkel");
    drop(even);
    for _ in 0..2 {
        let mut thief = hub.join();
        for _ in 0..4 {
            thief.input("/logginn Even feilpassord");
        }
    }
    // Ukjent enhet må vente, din egen slipper rett inn.
    let mut other = hub.join();
    assert!(said(&other.input("/logginn Even hemmelig1")).contains("For mange"));
    let mut mine = hub.join();
    mine.input(&format!("/enhet {device}"));
    mine.input("/logginn Even hemmelig1");
    assert_eq!(mine.profile().name, "Even");
}

#[tokio::test]
async fn files_emojis_and_soundboard() {
    let t = Temp::new();
    let hub = t.hub();
    let (mut even, mut kari) = (user(&hub, "Even"), user(&hub, "Kari"));
    let files = hub.files().unwrap().clone();
    let upload = async |c: &mut Client, name: &str, data: &[u8]| {
        let events = c.input(&format!("/fil t1 {} {name}", data.len()));
        let [E::Ticket { ticket, tag }] = events.as_slice() else {
            panic!("{events:?}")
        };
        assert_eq!(tag, "t1");
        let mut up = files.claim(ticket).unwrap();
        up.write(data).await.unwrap();
        up.finish().await.unwrap().id
    };
    let pic = upload(&mut even, "mitt bilde.png", b"abc").await;
    // Bare den som lastet opp kan dele filen.
    assert!(said(&kari.input(&format!("/vedlegg {pic} min nå"))).contains("Fant ikke"));
    even.input(&format!("/vedlegg {pic} se her"));
    let m = id(&kari, "se her");
    let h = history(&kari);
    let file = h.iter().find_map(|e| e.extra()?.file.clone()).unwrap();
    assert_eq!((file.name.as_str(), file.size), ("mitt bilde.png", 3));
    // Slettes meldingen, slettes filen.
    even.input(&format!("/slett {m}"));
    assert!(hub.files().unwrap().get(&pic).is_none());

    let crab = upload(&mut even, "krabbe.gif", b"gif").await;
    assert!(said(&even.input(&format!("/emoji ny krabbe {crab}"))).contains("lagt til"));
    kari.input("hei");
    let hei = id(&kari, "hei");
    kari.input(&format!("/reager {hei} :krabbe:"));
    assert!(format!("{:?}", history(&kari)).contains(":krabbe:"));
    assert!(said(&kari.input("/emoji slett krabbe")).contains("egne"));

    let horn = upload(&mut kari, "horn.ogg", b"lyd").await;
    kari.input(&format!("/lydtavle ny horn {horn}"));
    assert!(said(&even.input("/lydtavle horn")).contains("talekanalen"));
    kari.input("/tale");
    even.input("/tale");
    drain(&mut kari);
    even.input("/lydtavle horn");
    let heard =
        |e: &Event| matches!(e, E::Board { name, file, .. } if name == "horn" && *file == horn);
    assert!(drain(&mut kari).iter().any(heard));
    // Inngangslyden spilles av seg selv når du kommer inn.
    let mut per = user(&hub, "Per");
    per.input("/inngangslyd horn");
    per.input("/tale");
    assert!(drain(&mut kari).iter().any(heard));
}

#[test]
fn dms_polls_search_and_paging() {
    let t = Temp::new();
    let hub = t.hub();
    let (mut even, mut kari) = (user(&hub, "Even"), user(&hub, "Kari"));
    even.input("/msg Kari møtes vi klokka tre?");
    let dms = kari.input("/dm Even");
    let E::Dms { events, .. } = &dms[0] else {
        panic!()
    };
    let dm = events[0].extra().unwrap().id;
    kari.input(&format!("/svar {dm} ja!"));
    kari.input(&format!("/reager {dm} 👍"));
    even.input(&format!("/rediger {dm} møtes vi klokka fire?"));
    // En tredje person når ikke samtalen gjennom id-en.
    let mut ola = user(&hub, "Ola");
    for cmd in ["svar", "rediger", "slett"] {
        assert!(said(&ola.input(&format!("/{cmd} {dm} x"))).contains("Fant ikke"));
    }
    drop((even, kari));
    let hub = t.hub();
    let mut kari = login(&hub, "Kari");
    let text = format!("{:?}", kari.input("/dm Even"));
    assert!(text.contains("klokka fire") && !text.contains("klokka tre?\", ts"));
    assert!(text.contains("👍") && text.contains("ja!"));
    assert!(format!("{:?}", kari.input("/søkdm Even fire")).contains("fire"));

    kari.input("/avstemning Pizza eller taco? | Pizza | Taco");
    let h = history(&kari);
    let poll = h.last().unwrap().extra().unwrap().clone();
    assert_eq!(poll.reactions.len(), 2);
    let vote = format!("/reager {} {}", poll.id, poll.reactions[1].emoji);
    kari.input(&vote);
    kari.input(&vote);
    assert_eq!(
        history(&kari)
            .last()
            .unwrap()
            .extra()
            .unwrap()
            .reactions
            .len(),
        2
    );

    for i in 0..250 {
        kari.input(&format!("nummer {i}"));
    }
    let h = history(&kari);
    assert_eq!(h.len(), 100);
    let E::Older { events, more } = &kari.input(&format!("/eldre {}", h[0].extra().unwrap().id))[0]
    else {
        panic!()
    };
    assert_eq!(events.len(), 100);
    assert!(*more && events[99].message().unwrap().1 == "nummer 149");
    assert!(format!("{:?}", kari.input("/søk nummer 17")).contains("nummer 170"));
}

#[test]
fn logging_out_does_not_lift_mute_or_block() {
    let t = Temp::new();
    let hub = t.hub();
    let (mut sjef, mut kari, mut per) = (user(&hub, "Sjef"), user(&hub, "Kari"), user(&hub, "Per"));
    per.input("/msg Kari hei");
    let E::Dms { events, .. } = &kari.input("/dm Per")[0] else {
        panic!()
    };
    let dm = events[0].extra().unwrap().id;
    kari.input("/blokker Per");
    drain(&mut kari);
    // Verken redigering eller reaksjoner når den som har blokkert.
    per.input(&format!("/rediger {dm} les dette"));
    per.input(&format!("/reager {dm} 👍"));
    assert!(drain(&mut kari).is_empty());
    sjef.input("/stum Per 10");
    let hei = {
        kari.input("i rommet");
        id(&kari, "i rommet")
    };
    assert!(said(&per.input(&format!("/reager {hei} 👍"))).contains("min til"));
    per.input("/loggut");
    assert!(said(&per.input("som gjest")).contains("min til"));
    drain(&mut kari);
    per.input("/msg Kari som gjest");
    assert!(!format!("{:?}", drain(&mut kari)).contains("som gjest"));
}

#[tokio::test]
async fn shared_files_live_until_the_last_message() {
    let t = Temp::new();
    let hub = t.hub();
    let files = hub.files().unwrap();
    let mut even = user(&hub, "Even");
    let ticket = files.reserve("even", "a.png", 3).unwrap();
    let mut up = files.claim(&ticket).unwrap();
    up.write(b"abc").await.unwrap();
    let file = up.finish().await.unwrap().id;
    even.input(&format!("/vedlegg {file} en"));
    even.input(&format!("/vedlegg {file} to"));
    even.input(&format!("/slett {}", id(&even, "en")));
    assert!(files.get(&file).is_some());
    even.input(&format!("/slett {}", id(&even, "to")));
    assert!(files.get(&file).is_none());
}

#[test]
fn dm_file_is_compacted_without_losing_anything() {
    let t = Temp::new();
    let path = t.0.join("d.jsonl");
    let first;
    {
        let hub = t.hub();
        let (mut even, _kari) = (user(&hub, "Even"), user(&hub, "Kari"));
        even.input("/msg Kari en");
        even.input("/msg Kari to");
        let E::Dms { events, .. } = &even.input("/dm Kari")[0] else {
            panic!()
        };
        first = events[0].extra().unwrap().id;
        for i in 0..1100 {
            even.input(&format!("/rediger {first} en {i}"));
        }
    }
    let lines = || std::fs::read_to_string(&path).unwrap().lines().count();
    assert!(lines() > 1000);
    for _ in 0..2 {
        let hub = t.hub();
        assert_eq!(lines(), 2);
        let E::Dms { events, .. } = &login(&hub, "Even").input("/dm Kari")[0] else {
            panic!()
        };
        let texts: Vec<_> = events.iter().map(|e| e.message().unwrap().1).collect();
        assert_eq!(texts, ["en 1099", "to"]);
        assert_eq!(events[0].extra().unwrap().id, first);
    }
}
