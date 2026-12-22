//! Hull som er tettet: demping, private rom, styretegn, utkasting og gjetting.

use rust_chat::Hub;
use rust_chat::hub::Client;
use rust_chat::protocol::Event;

fn hub() -> Hub {
    Hub::new().with_admins(&["sjef".into()])
}

fn user(hub: &Hub, name: &str) -> Client {
    let mut c = hub.join();
    c.input(&format!("/registrer {name} hemmelig1"));
    assert_eq!(c.profile().name, name);
    c
}

fn drain(c: &mut Client) -> Vec<Event> {
    std::iter::from_fn(|| c.try_recv().map(|(_, e)| e)).collect()
}

#[test]
fn muted_users_cannot_post_through_games_or_images() {
    let hub = hub();
    let mut boss = user(&hub, "sjef");
    let mut loud = user(&hub, "kari");
    boss.input("/stum kari 10");
    drain(&mut boss);
    for line in [
        "/8ball en hel tale",
        "/roll",
        "/flip",
        "/me roper",
        "/img 1 1 ffffff",
    ] {
        let reply = format!("{:?}", loud.input(line));
        assert!(reply.contains("Du kan ikke skrive"), "{line}: {reply}");
    }
    let seen = drain(&mut boss);
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, Event::Action { .. } | Event::Image { .. })),
        "{seen:?}"
    );
}

#[test]
fn actions_are_cut_like_messages() {
    let hub = hub();
    let mut a = hub.join();
    let mut b = hub.join();
    drain(&mut b);
    a.input(&format!("/8ball {}", "a".repeat(60_000)));
    let longest = drain(&mut b)
        .iter()
        .filter_map(|e| match e {
            Event::Action { text, .. } => Some(text.chars().count()),
            _ => None,
        })
        .max();
    assert_eq!(longest, Some(rust_chat::hub::MAX_TEXT_LEN));
}

#[test]
fn leaving_the_account_leaves_the_private_room() {
    let hub = hub();
    let mut owner = user(&hub, "kari");
    owner.input("/join hemmelig");
    owner.input("/privat");
    owner.input("/loggut");
    assert_eq!(owner.room(), "lobby", "utlogget gjest ble igjen");

    let mut other = user(&hub, "ola");
    owner.input("/logginn kari hemmelig1");
    owner.input("/join hemmelig");
    assert_eq!(owner.room(), "hemmelig");
    // Å bytte konto uten å logge ut gir heller ikke tilgang.
    owner.input("/logginn ola hemmelig1");
    assert_eq!(owner.room(), "lobby");
    other.input("/join hemmelig");
    assert_eq!(other.room(), "lobby");
}

#[test]
fn control_characters_are_removed() {
    let hub = hub();
    let mut a = hub.join();
    let mut b = hub.join();
    drain(&mut b);
    a.input("hei\x1b[2J\x07\r\tder");
    let text = drain(&mut b).into_iter().find_map(|e| match e {
        Event::Chat { text, .. } => Some(text),
        _ => None,
    });
    assert_eq!(text.as_deref(), Some("hei[2J\tder"));
}

#[test]
fn a_kick_is_not_lost_when_the_client_lags_behind() {
    let hub = hub();
    let mut boss = user(&hub, "sjef");
    let mut guest = hub.join();
    let name = guest.profile().name;
    boss.input(&format!("/kast {name}"));
    // Så mye annet at beskjeden faller ut av køen før den leses.
    for _ in 0..3000 {
        boss.input("/typing");
    }
    let (_, first) = guest.try_recv().unwrap();
    assert!(matches!(first, Event::Kicked { .. }), "{first:?}");
    drain(&mut boss);
    assert!(guest.input("er jeg her ennå?").is_empty());
    assert!(
        !drain(&mut boss)
            .iter()
            .any(|e| matches!(e, Event::Chat { .. }))
    );
}

#[test]
fn one_connection_cannot_register_without_end() {
    let hub = hub();
    let mut c = hub.join();
    for i in 0..3 {
        c.input(&format!("/registrer bruker{i} hemmelig1"));
        c.input("/loggut");
    }
    let reply = format!("{:?}", c.input("/registrer bruker3 hemmelig1"));
    assert!(reply.contains("nok kontoer"), "{reply}");
    assert!(!hub.account_exists("bruker3"));
}

#[test]
fn parallel_guessing_does_not_get_past_the_wait() {
    let hub = hub();
    user(&hub, "kari");
    let guesses: Vec<_> = (0..16)
        .map(|_| {
            let mut c = hub.join();
            std::thread::spawn(move || format!("{:?}", c.input("/logginn kari feilpassord")))
        })
        .collect();
    let checked = guesses
        .into_iter()
        .map(|t| t.join().unwrap())
        .filter(|r| r.contains("Feil brukernavn eller passord"))
        .count();
    assert_eq!(checked, 5);
}
