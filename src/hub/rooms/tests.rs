use super::*;
use crate::shared::RoomMeta;

fn text(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            Event::System { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn details(events: Vec<Event>) -> RoomDetails {
    events
        .into_iter()
        .find_map(|e| match e {
            Event::RoomDetails(d) => Some(*d),
            _ => None,
        })
        .expect("ventet romdetaljer")
}

fn account(hub: &Hub, name: &str) -> Client {
    let mut c = hub.join();
    c.input(&format!("/registrer {name} passord123"));
    assert_eq!(c.profile().name, name);
    c
}

/// Sender en melding og gir tilbake id-en, hvis den ble tatt imot.
fn say(c: &mut Client, message: &str) -> Option<u64> {
    c.input(message);
    let st = c.hub.lock();
    let history = &st.rooms.get(&c.room)?.history;
    history.iter().rev().find_map(|e| match e {
        Event::Chat { text, extra, .. } if text == message => Some(extra.id),
        _ => None,
    })
}

fn new_invite(owner: &mut Client, arg: &str) -> String {
    details(owner.input(&format!("/invitasjon ny {arg}")))
        .new_code
        .expect("ventet en kode")
}

/// Eieren kari, moderatoren ola og medlemmet per i #gjeng.
fn gang(hub: &Hub) -> (Client, Client, Client) {
    let mut kari = account(hub, "kari");
    let mut ola = account(hub, "ola");
    let mut per = account(hub, "per");
    kari.input("/join gjeng");
    ola.input("/join gjeng");
    per.input("/join gjeng");
    assert!(text(&kari.input("/moderator ola")).contains("er nå moderator"));
    (kari, ola, per)
}

#[test]
fn only_the_owner_runs_the_room() {
    let hub = Hub::new();
    let (mut kari, mut ola, mut per) = gang(&hub);
    for command in [
        "/emne kapret",
        "/privat",
        "/inviter per",
        "/moderator per",
        "/moderator ola av",
        "/slettrom",
        "/invitasjon ny",
        "/invitasjon",
    ] {
        for who in [&mut ola, &mut per] {
            assert!(
                text(&who.input(command)).starts_with("Bare den"),
                "{command}"
            );
        }
    }
    let d = details(kari.input("/rominfo"));
    assert_eq!((d.owner.as_str(), d.private), ("kari", false));
    assert_eq!(d.moderators, ["ola"]);
    assert!(d.topic.is_empty());
    // Lobbyen har ingen eier, så ingen kan få moderatorer eller koder der.
    kari.input("/join lobby");
    assert!(text(&kari.input("/moderator per")).starts_with("Bare den"));
}

#[test]
fn moderators_stay_inside_their_room_and_below_the_owner() {
    let hub = Hub::new();
    let (mut kari, mut ola, mut per) = gang(&hub);
    let owners = say(&mut kari, "eierens melding").unwrap();
    let pers = say(&mut per, "noe dumt").unwrap();

    // Vanlig medlem kan ingenting mot andre.
    assert!(text(&per.input("/romstum ola 10")).starts_with("Bare eieren"));
    assert!(text(&per.input("/fjern ola")).starts_with("Bare eieren"));
    per.input(&format!("/slett {owners}"));
    assert!(say(&mut kari, "eierens melding").is_some());

    // Moderatoren kan ikke ta eieren.
    assert!(text(&ola.input("/fjern kari")).contains("kan ikke fjerne"));
    assert!(text(&ola.input("/romstum kari 10")).contains("kan ikke dempe"));
    assert!(text(&ola.input(&format!("/slett {owners}"))).contains("eieren"));

    // Men kan slette, dempe og kaste ut andre her.
    assert!(text(&ola.input(&format!("/slett {pers}"))).is_empty());
    assert!(text(&ola.input("/romstum per 5")).contains("kan ikke skrive"));
    assert!(say(&mut per, "hallo?").is_none());
    assert!(text(&per.input("/me vinker")).contains("på 5 min"));
    assert_eq!(details(ola.input("/rominfo")).muted[0].name, "per");
    assert!(details(per.input("/rominfo")).muted.is_empty());
    // Demping gjelder bare dette rommet, og følger med etter utlogging.
    per.input("/join lobby");
    assert!(say(&mut per, "her går det").is_some());
    per.input("/join gjeng");
    per.input("/loggut");
    assert!(say(&mut per, "som gjest da").is_none());
    assert!(text(&ola.input("/romstum per 0")).contains("igjen"));
    assert!(say(&mut per, "takk").is_some());

    // Moderator i et annet rom har ingenting å si her.
    let mut liv = account(&hub, "liv");
    liv.input("/join annet");
    let mut nils = account(&hub, "nils");
    nils.input("/join annet");
    liv.input("/moderator nils");
    nils.input("/join gjeng");
    let id = say(&mut ola, "olas melding").unwrap();
    nils.input(&format!("/slett {id}"));
    assert!(say(&mut ola, "olas melding").is_some());
    assert!(text(&nils.input("/fjern ola")).starts_with("Bare eieren"));
    assert!(text(&nils.input("/romstum ola 5")).starts_with("Bare eieren"));
    assert!(details(nils.input("/rominfo")).muted.is_empty());

    // Gjester kan heller ingenting, men kan kastes ut.
    let mut guest = hub.join();
    guest.input("/join gjeng");
    for command in ["/romstum ola 5", "/fjern ola", "/moderator per"] {
        assert!(text(&guest.input(command)).starts_with("Bare"), "{command}");
    }
    let name = guest.profile().name;
    assert!(text(&ola.input(&format!("/fjern {name}"))).contains("fjernet"));
    assert!(guest.input("hei igjen").is_empty());
    assert!(say(&mut guest, "hei igjen").is_none());
}

#[test]
fn losing_the_role_takes_the_powers_with_it() {
    let hub = Hub::new();
    let (mut kari, mut ola, mut per) = gang(&hub);
    kari.input("/moderator ola av");
    assert!(text(&ola.input("/fjern per")).starts_with("Bare eieren"));
    kari.input("/moderator ola");
    kari.input("/fjern ola");
    assert!(details(kari.input("/rominfo")).moderators.is_empty());
    assert!(ola.input("/romstum per 5").is_empty());
    assert!(say(&mut per, "fortsatt fri").is_some());
}

#[test]
fn invite_codes_open_private_rooms() {
    let hub = Hub::new();
    let mut kari = account(&hub, "kari");
    kari.input("/join hemmelig");
    assert!(text(&kari.input("/invitasjon ny")).contains("åpent"));
    kari.input("/privat");
    let code = new_invite(&mut kari, "2 1");
    assert_eq!(code.len(), 19);
    assert_ne!(code, new_invite(&mut kari, ""));
    {
        // Koden lagres aldri i klartekst.
        let st = hub.lock();
        let saved = serde_json::to_string(&st.shared).unwrap();
        assert!(!saved.contains(&code) && !saved.contains(&code.replace('-', "")));
    }
    let listed = details(kari.input("/rominfo"));
    assert!(listed.new_code.is_none());
    assert_eq!(listed.invites.len(), 2);
    assert_eq!(
        (listed.invites[0].uses_left, listed.invites[0].minutes_left),
        (1, 120)
    );

    let mut guest = hub.join();
    assert!(text(&guest.input(&format!("/kode {code}"))).starts_with("Logg inn"));
    assert_eq!(guest.room(), "lobby");

    let mut ola = account(&hub, "ola");
    assert!(text(&ola.input("/join hemmelig")).contains("privat"));
    // Små bokstaver og uten bindestrek går også.
    ola.input(&format!("/kode {}", code.to_lowercase().replace('-', "")));
    assert_eq!(ola.room(), "hemmelig");
    assert!(details(ola.input("/rominfo")).invites.is_empty());

    // Brukt opp: samme svar som for en kode som aldri har fantes.
    let mut per = account(&hub, "per");
    let used = text(&per.input(&format!("/kode {code}")));
    let never = text(&per.input("/kode AAAA-BBBB-CCCC-DDDD"));
    assert_eq!(used, BAD_CODE);
    assert_eq!(never, BAD_CODE);
    assert_eq!(per.room(), "lobby");
}

#[test]
fn expired_revoked_and_removed() {
    let hub = Hub::new();
    let mut kari = account(&hub, "kari");
    kari.input("/join hemmelig");
    kari.input("/privat");
    let mut ola = account(&hub, "ola");
    let mut per = account(&hub, "per");

    let old = new_invite(&mut kari, "");
    hub.lock().shared.rooms.get_mut("hemmelig").unwrap().invites[0].expires = now() - 1;
    assert_eq!(text(&ola.input(&format!("/kode {old}"))), BAD_CODE);
    assert!(details(kari.input("/rominfo")).invites.is_empty());

    let revoked = new_invite(&mut kari, "");
    let id = details(kari.input("/invitasjon")).invites[0].id;
    assert!(text(&kari.input(&format!("/invitasjon trekk {id}"))).contains("trukket"));
    assert_eq!(text(&ola.input(&format!("/kode {revoked}"))), BAD_CODE);

    // Den som er tatt ut, kommer ikke inn igjen med koden.
    let code = new_invite(&mut kari, "");
    ola.input(&format!("/kode {code}"));
    assert_eq!(ola.room(), "hemmelig");
    kari.input("/fjern ola");
    let mut again = hub.join();
    again.input("/logginn ola passord123");
    assert_eq!(text(&again.input(&format!("/kode {code}"))), BAD_CODE);
    assert!(text(&again.input("/join hemmelig")).contains("privat"));
    // Før eieren inviterer på nytt.
    kari.input("/inviter ola");
    again.input(&format!("/kode {code}"));
    assert_eq!(again.room(), "hemmelig");

    // Etter nok feil hjelper ikke engang riktig kode.
    for _ in 0..MAX_WRONG_CODES {
        assert_eq!(text(&per.input("/kode feil")), BAD_CODE);
    }
    assert!(text(&per.input(&format!("/kode {code}"))).starts_with("For mange"));
    assert_eq!(per.room(), "lobby");
}

/// Får `ears` lyd akkurat nå?
fn heard(ears: &mut MediaListener) -> bool {
    std::iter::from_fn(|| ears.try_recv()).count() > 0
}

/// Alt klienten har fått siden sist.
fn drain(c: &mut Client) -> Vec<Event> {
    std::iter::from_fn(|| c.try_recv())
        .map(|(_, e)| e)
        .collect()
}

#[test]
fn muting_silences_voice_screen_canvas_and_games() {
    let hub = Hub::new().with_admins(&["adm".to_string()]);
    let (mut kari, _ola, mut per) = gang(&hub);
    let mut adm = account(&hub, "adm");
    for (who, mute, unmute) in [
        (0, "/romstum per 5", "/romstum per 0"),
        (1, "/stum per 5", "/opphev per"),
    ] {
        per.input("/talefast");
        per.input("/join gjeng");
        per.input("/tale");
        kari.input("/tale");
        per.input("/skjerm");
        let mut ears = kari.voice_listener().unwrap();
        per.voice_frame("AAAA");
        assert!(heard(&mut ears));
        drain(&mut kari);
        drain(&mut per);
        let by = if who == 0 { &mut kari } else { &mut adm };
        by.input(mute);
        // Delingen stopper med en gang, og per får vite hvorfor.
        assert!(hub.lock().sharers_in("gjeng").is_empty(), "{mute}");
        assert!(text(&drain(&mut per)).contains("snakke"), "{mute}");
        drain(&mut kari);
        per.voice_frame("AAAA");
        assert!(!heard(&mut ears), "{mute}");
        let canvas = hub.lock().canvas_string("gjeng");
        for command in ["/skjerm", "/pixel 1 1 1", "/tøm", "/ttt kari", "/typing"] {
            per.input(command);
        }
        assert!(hub.lock().sharers_in("gjeng").is_empty());
        assert_eq!(hub.lock().canvas_string("gjeng"), canvas);
        assert!(hub.lock().rooms["gjeng"].game.is_none());
        let seen = drain(&mut kari);
        assert!(seen.is_empty(), "{mute}: {seen:?}");
        // Også når man snakker inn i rommet fra et annet.
        per.input("/join lobby");
        per.voice_frame("AAAA");
        assert!(!heard(&mut ears), "{mute}");
        let by = if who == 0 { &mut kari } else { &mut adm };
        by.input(unmute);
        per.voice_frame("AAAA");
        assert!(heard(&mut ears), "{unmute}");
        per.input("/tale av");
        kari.input("/tale av");
    }
}

#[test]
fn old_shared_files_still_load() {
    let meta: RoomMeta = serde_json::from_str(r#"{"owner":"kari","private":true}"#).unwrap();
    assert!(meta.moderators.is_empty() && meta.invites.is_empty() && meta.muted.is_empty());
}

#[test]
fn code_quota_holds_under_races_and_restarts() {
    let path = std::env::temp_dir().join(format!("rust-chat-koder-{}", rand::random::<u32>()));
    let hub = Hub::new().with_shared(&path).unwrap();
    let mut kari = account(&hub, "kari");
    kari.input("/join hemmelig");
    kari.input("/privat");
    let code = new_invite(&mut kari, "1 3");
    // Uten passordhashing, så ti kontoer går fort.
    let guests = |hub: &Hub| -> Vec<Client> {
        (0..10)
            .map(|i| {
                let name = format!("venn{i}");
                let token = hub.lock().accounts.register(&name, "-".into(), "rød");
                let mut c = hub.join();
                c.input(&format!("/token {token}"));
                c
            })
            .collect()
    };
    let mut friends = guests(&hub);
    std::thread::scope(|s| {
        for c in &mut friends[..2] {
            let code = &code;
            s.spawn(move || c.input(&format!("/kode {code}")));
        }
    });
    // Samme konto to ganger, fra to økter, teller bare én gang.
    let token = hub.lock().accounts.new_token("venn0");
    let mut again = hub.join();
    again.input(&format!("/token {token}"));
    again.input(&format!("/kode {code}"));
    assert_eq!(again.room(), "hemmelig");

    // Etter en omstart er det ett bruk igjen, og bare ett.
    let hub = Hub::new().with_shared(&path).unwrap();
    assert_eq!(hub.lock().shared.rooms["hemmelig"].invites[0].uses_left, 1);
    let mut friends = guests(&hub);
    std::thread::scope(|s| {
        for c in &mut friends[2..] {
            let code = &code;
            s.spawn(move || c.input(&format!("/kode {code}")));
        }
    });
    assert_eq!(friends.iter().filter(|c| c.room == "hemmelig").count(), 1);
    // Tre venner og eieren.
    assert_eq!(hub.lock().shared.rooms["hemmelig"].members.len(), 4);
    let hub = Hub::new().with_shared(&path).unwrap();
    assert!(!hub.lock().shared.rooms["hemmelig"].invites[0].alive(now()));
    std::fs::remove_file(path).ok();
}

#[test]
fn invite_numbers_are_never_reused() {
    let hub = Hub::new();
    let (mut kari, _ola, _per) = gang(&hub);
    kari.input("/privat");
    let newest = |c: &mut Client| {
        let d = details(c.input("/invitasjon ny"));
        d.invites.iter().map(|i| i.id).max().unwrap()
    };
    let first = newest(&mut kari);
    kari.input(&format!("/invitasjon trekk {first}"));
    let second = newest(&mut kari);
    assert_ne!(first, second);
    // Et gammelt vindu som trekker den første en gang til, rører ikke den nye.
    kari.input(&format!("/invitasjon trekk {first}"));
    assert_eq!(details(kari.input("/invitasjon")).invites.len(), 1);
}
