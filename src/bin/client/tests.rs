//! Skjermtester, og en prøve av filoverføringen mot en ekte server.

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use rust_chat::protocol::{
    Attachment, Event as E, Extra, Quote, Reaction, RoomInfo, encode_image, now,
};
use rust_chat::{Hub, Profile};

use crate::app::{App, Entry};
use crate::select::Key;
use crate::ui;

fn render(app: &mut App, w: u16, h: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal.draw(|f| ui::draw(f, app)).unwrap();
    app.after_draw();
    let buf = terminal.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn p(name: &str, color: &str) -> Profile {
    Profile {
        name: name.into(),
        color: color.into(),
    }
}

fn chat(from: &str, text: &str, extra: Extra) -> E {
    E::Chat {
        from: p(from, "rosa"),
        text: text.into(),
        ts: now(),
        extra,
    }
}

fn id(id: u64) -> Extra {
    Extra {
        id,
        ..Default::default()
    }
}

fn reaction(emoji: &str, names: &[&str]) -> Reaction {
    Reaction {
        emoji: emoji.into(),
        names: names.iter().map(|n| n.to_string()).collect(),
        ..Default::default()
    }
}

fn empty_app() -> App {
    let mut app = App::new("127.0.0.1:8080".into());
    app.intro_done = true;
    app.on_event(
        E::Me {
            profile: p("even", "blå"),
            room: "lobby".into(),
        },
        true,
    );
    app.entries.clear();
    app
}

fn demo_app() -> App {
    let mut app = empty_app();
    for e in [
        E::Users {
            users: vec![p("even", "blå"), p("kari", "rosa"), p("ola", "grønn")],
        },
        E::Rooms {
            rooms: vec![
                RoomInfo {
                    name: "lobby".into(),
                    users: 3,
                    ..Default::default()
                },
                RoomInfo {
                    name: "spill".into(),
                    users: 1,
                    ..Default::default()
                },
            ],
        },
        E::System {
            text: "kari kom inn".into(),
            ts: now(),
        },
        chat("kari", "hei alle sammen! :fire:", id(1)),
        chat("even", "heisann **kari**", id(2)),
        E::Action {
            from: p("ola", "grønn"),
            text: "kaster 🎲 2d6: 3 + 4 = **7**".into(),
            ts: now(),
        },
        chat("ola", "@even se her", id(3)),
        E::Typing {
            name: "kari".into(),
        },
    ] {
        app.on_event(e, true);
    }
    app.input = "skriver…".into();
    app
}

fn rich_app() -> App {
    let mut app = empty_app();
    let reply = Extra {
        reply: Some(Quote {
            id: 1,
            name: "even".into(),
            text: "hvem vinner? ||jeg vet".into(),
        }),
        reactions: vec![reaction("👍", &["even", "ola"])],
        edited: true,
        pinned: true,
        ..id(10)
    };
    app.on_event(chat("kari", "slutten: ||alle dør||", reply), true);
    app.on_event(
        chat(
            "ola",
            "📊 **Mat?**\u{2028}1️⃣ pizza\u{2028}2️⃣ taco",
            Extra {
                reactions: vec![reaction("1️⃣", &["even", "kari"]), reaction("2️⃣", &[])],
                ..id(11)
            },
        ),
        true,
    );
    let file = Extra {
        file: Some(Attachment {
            id: "0".repeat(32),
            name: "referat.pdf".into(),
            size: 1_500_000,
        }),
        ..id(12)
    };
    app.on_event(chat("kari", "📎 referat.pdf", file), true);
    app
}

fn press(app: &mut App, code: KeyCode) -> Key {
    app.select_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn ctrl_up(app: &mut App) -> Key {
    app.select_key(KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL))
}

#[test]
fn draws_logo_messages_and_users() {
    let screen = render(&mut demo_app(), 100, 30);
    println!("{screen}");
    assert!(screen.contains("██████╗ ██╗   ██╗"));
    assert!(screen.contains("kari  hei alle sammen! :fire:"));
    assert!(screen.contains("▸ even  heisann kari"));
    assert!(screen.contains("✦ ola kaster"));
    assert!(screen.contains("★ ola  @even se her"));
    assert!(screen.contains("her (3)"));
    assert!(screen.contains("▸ #lobby"));
    assert!(screen.contains("● even (deg)"));
    assert!(screen.contains("kari skriver"));
    assert!(screen.contains("✎ even"));
}

#[test]
fn slash_opens_command_menu() {
    let mut app = demo_app();
    app.input = "/".into();
    app.menu_index = 1;
    let screen = render(&mut app, 100, 30);
    println!("{screen}");
    assert!(screen.contains("kommandoer"));
    assert!(screen.contains("/msg <navn> <tekst>"));
    assert!(screen.contains("privat melding"));
    // Filtrering: /fa gir bare /farge.
    app.input = "/fa".into();
    assert_eq!(app.menu().len(), 1);
    assert!(render(&mut app, 100, 30).contains("/farge <farge>"));
}

#[test]
fn small_terminal_uses_compact_logo() {
    let screen = render(&mut demo_app(), 50, 14);
    println!("{screen}");
    assert!(screen.contains("▲ RUST CHAT"));
    assert!(!screen.contains("██"));
}

#[test]
fn draws_replies_reactions_polls_files_and_spoilers() {
    let mut app = rich_app();
    let screen = render(&mut app, 100, 30);
    println!("{screen}");
    assert!(screen.contains("┌ even: hvem vinner?"));
    assert!(screen.contains("slutten: ▒▒▒▒ ▒▒▒ (redigert) 📌"));
    assert!(!screen.contains("alle dør") && !screen.contains("jeg vet"));
    assert!(screen.contains("👍"));
    assert!(screen.contains("[1] pizza  ■■ 2 (din)"));
    assert!(screen.contains("[2] taco   0"));
    assert!(screen.contains("referat.pdf · 1,4 MB"));
    assert_eq!(screen.matches("referat.pdf").count(), 1);

    // Velger man meldingen, vises det skjulte.
    for _ in 0..3 {
        ctrl_up(&mut app);
    }
    let screen = render(&mut app, 100, 30);
    println!("{screen}");
    assert!(screen.contains("slutten: alle dør"));
    assert!(screen.contains("▌"));
    assert!(screen.contains("s svar"));
    assert!(screen.contains("f fest"));
    assert!(!screen.contains("e rediger"), "ikke min melding");
}

#[test]
fn update_and_delete_change_the_message_in_place() {
    let mut app = demo_app();
    let edited = Extra {
        edited: true,
        ..id(1)
    };
    app.on_event(
        E::Update {
            event: Box::new(chat("kari", "hei dere", edited)),
        },
        true,
    );
    let screen = render(&mut app, 100, 30);
    assert!(screen.contains("kari  hei dere (redigert)"));
    assert!(!screen.contains("hei alle sammen"));
    // Meldingen står der den sto.
    assert!(screen.find("hei dere").unwrap() < screen.find("heisann").unwrap());
    app.on_event(E::Deleted { id: 1 }, true);
    assert!(!render(&mut app, 100, 30).contains("hei dere"));
}

#[test]
fn keys_act_on_the_selected_message() {
    let mut app = rich_app();
    app.input.clear();
    assert_eq!(
        press(&mut app, KeyCode::Up),
        Key::Ignored,
        "pil = historikk"
    );
    assert_eq!(press(&mut app, KeyCode::Char('s')), Key::Ignored);

    ctrl_up(&mut app);
    assert_eq!(
        press(&mut app, KeyCode::Char('f')),
        Key::Send("/fest 12".into())
    );
    assert!(
        matches!(press(&mut app, KeyCode::Char('l')), Key::Download(f) if f.name == "referat.pdf")
    );
    press(&mut app, KeyCode::Char('x'));
    assert!(render(&mut app, 100, 30).contains("Slette meldingen?"));
    assert_eq!(press(&mut app, KeyCode::Char('n')), Key::Used);
    press(&mut app, KeyCode::Char('x'));
    assert_eq!(
        press(&mut app, KeyCode::Char('j')),
        Key::Send("/slett 12".into())
    );

    ctrl_up(&mut app);
    press(&mut app, KeyCode::Up);
    assert_eq!(
        press(&mut app, KeyCode::Char('2')),
        Key::Send("/reager 11 2️⃣".into())
    );
    assert_eq!(
        press(&mut app, KeyCode::Char('9')),
        Key::Used,
        "ikke noe valg"
    );
    press(&mut app, KeyCode::Char('r'));
    assert_eq!(
        press(&mut app, KeyCode::Char('1')),
        Key::Send("/reager 11 👍".into())
    );
    assert!(
        matches!(press(&mut app, KeyCode::Char('k')), Key::Copy(t) if t.contains("taco") && t.contains('\n'))
    );

    press(&mut app, KeyCode::Char('s'));
    assert!(render(&mut app, 100, 30).contains("svarer ola"));
    assert_eq!(app.submit_draft("ja :fire:"), Some("/svar 11 ja 🔥".into()));
    assert!(app.draft.is_none());

    // Redigering av egen melding fyller feltet, og Esc tømmer det igjen.
    app.on_event(chat("even", "skrivefiel", id(20)), true);
    ctrl_up(&mut app);
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(app.input, "skrivefiel");
    assert_eq!(
        app.submit_draft("skrivefeil"),
        Some("/rediger 20 skrivefeil".into())
    );
    ctrl_up(&mut app);
    press(&mut app, KeyCode::Char('e'));
    assert_eq!(press(&mut app, KeyCode::Esc), Key::Used);
    assert!(app.draft.is_none() && app.input.is_empty());
    assert_eq!(
        press(&mut app, KeyCode::Esc),
        Key::Ignored,
        "Esc avslutter som før"
    );
}

#[test]
fn replies_to_encrypted_messages_are_never_sent_in_clear() {
    let mut app = empty_app();
    let kari = rust_chat::e2e::Identity::new();
    let sealed = kari.seal(&app.identity.public(), "hemmelig");
    app.on_event(
        E::Private {
            from: p("kari", "rosa"),
            to: "even".into(),
            text: sealed,
            ts: now(),
            extra: id(5),
        },
        true,
    );
    ctrl_up(&mut app);
    press(&mut app, KeyCode::Char('s'));
    assert_eq!(app.submit_draft("svar"), None, "nøkkelen mangler");
    assert!(app.draft.is_some());
    app.keys.insert("kari".into(), kari.public());
    let line = app.submit_draft("svar").unwrap();
    let body = line.strip_prefix("/svar 5 ").unwrap();
    assert_eq!(
        kari.open(body, Some(&app.identity.public())).as_deref(),
        Some("svar")
    );
}

#[test]
fn older_messages_are_fetched_at_the_top() {
    let mut app = empty_app();
    let events = (101..=200)
        .map(|i| chat("kari", &format!("nr {i}"), id(i)))
        .collect();
    app.on_event(E::History { events }, false);
    render(&mut app, 100, 30);
    assert_eq!(app.want_older(), None, "ikke øverst ennå");
    app.scroll_up(usize::MAX);
    assert_eq!(app.want_older(), Some("/eldre 101".into()));
    assert_eq!(app.want_older(), None, "bare én gang");
    let at = render(&mut app, 100, 30);
    let events = (1..=100)
        .map(|i| chat("kari", &format!("nr {i}"), id(i)))
        .collect();
    app.on_event(
        E::Older {
            events,
            more: false,
        },
        false,
    );
    assert_eq!(app.entries.len(), 201);
    assert_eq!(app.entries[0].id(), 1);
    // Man blir stående der man var.
    let after = render(&mut app, 100, 30);
    assert!(at.contains("nr 101") && after.contains("nr 101"));
    app.scroll_up(usize::MAX);
    assert_eq!(app.want_older(), None);
}

#[test]
fn selection_scrolls_into_view_and_clicks_select() {
    let mut app = empty_app();
    for i in 1..=60 {
        app.on_event(chat("kari", &format!("nr {i}"), id(i)), true);
    }
    for _ in 0..40 {
        ctrl_up(&mut app);
        render(&mut app, 100, 30);
    }
    assert!(render(&mut app, 100, 30).contains("▌"));
    assert_eq!(app.selected.as_ref().map(|s| s.id), Some(21));

    let log = ui::layout(ratatui::layout::Rect::new(0, 0, 100, 30), &app).log;
    press(&mut app, KeyCode::Esc);
    render(&mut app, 100, 30);
    assert!(app.click_log(log, log.x + 5, log.bottom() - 2));
    assert_eq!(app.selected.as_ref().map(|s| s.id), Some(60));
}

#[test]
fn search_results_get_their_own_panel() {
    let mut app = demo_app();
    app.on_event(
        E::Found {
            title: "«hei» i #lobby".into(),
            events: vec![chat("kari", "||hemmelig|| hei", id(1))],
        },
        true,
    );
    let screen = render(&mut app, 100, 30);
    println!("{screen}");
    assert!(screen.contains("«hei» i #lobby · 1 treff"));
    assert!(screen.contains("▒▒▒▒▒▒▒▒ hei"));
    assert!(!screen.contains("heisann"));
    press(&mut app, KeyCode::Esc);
    assert!(render(&mut app, 100, 30).contains("heisann"));
}

#[test]
fn text_from_others_cannot_control_the_terminal() {
    let mut app = empty_app();
    let evil = "\x1b]0;tittel\x07\x1b[2Jboo\u{9b}31m\r";
    let extra = Extra {
        reply: Some(Quote {
            id: 1,
            name: evil.into(),
            text: evil.into(),
        }),
        reactions: vec![reaction(evil, &["x"])],
        file: Some(Attachment {
            id: "0".repeat(32),
            name: evil.into(),
            size: 1,
        }),
        ..id(2)
    };
    for e in [
        chat(evil, evil, extra),
        E::System {
            text: evil.into(),
            ts: now(),
        },
        E::Image {
            from: p(evil, evil),
            w: 1,
            h: 1,
            data: encode_image(&[[1, 2, 3]]),
            ts: now(),
        },
    ] {
        app.on_server_line(&serde_json::to_string(&e).unwrap());
    }
    app.system(evil);
    assert!(!format!("{:?}", app.entries).contains("\\u{1b}"));
    assert!(matches!(&app.entries[0], Entry::Chat { from, .. } if !from.name.contains('\r')));
    assert!(
        !render(&mut app, 100, 30)
            .chars()
            .any(|c| c.is_control() && c != '\n')
    );
}

/// Klient mot ekte server: registrer, last opp, del og last ned igjen.
#[tokio::test]
async fn files_go_up_and_come_down_again() {
    use crate::transfer::{Update, download};
    use rust_chat::net::{Link, connect};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    use tokio::time::{Duration, timeout};

    let dir = std::env::temp_dir().join(format!("rust-chat-klient-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let downloads = dir.join("ned");
    std::fs::create_dir_all(&downloads).unwrap();
    let files = rust_chat::files::Files::open(&dir.join("filer"), Default::default()).unwrap();
    let hub = Hub::new().with_files(files);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    tokio::spawn(rust_chat::tcp::run(listener, hub));

    let Link {
        reader,
        mut writer,
        label,
        ..
    } = connect(&format!("tcp://{addr}")).await.unwrap();
    let mut lines = reader.lines();
    let mut app = App::new(label);
    app.intro_done = true;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();

    let source = dir.join("notat med mellomrom.txt");
    std::fs::write(&source, "innhold ".repeat(40_000)).unwrap();
    assert_eq!(app.share_file(source.to_str().unwrap()), None, "gjest");

    writer
        .write_all(b"/registrer filtest hemmelig123\n")
        .await
        .unwrap();
    let mut asked = false;
    let shared = timeout(Duration::from_secs(20), async {
        loop {
            tokio::select! {
                line = lines.next_line() => {
                    let effect = app.on_server_line(&line.unwrap().unwrap());
                    if app.logged_in.is_some() && !asked {
                        asked = true;
                        let line = app.share_file(source.to_str().unwrap()).unwrap();
                        writer.write_all(format!("{line}\n").as_bytes()).await.unwrap();
                    }
                    if let Some((tag, ticket)) = effect.ticket {
                        app.start_upload(&tag, ticket, &tx);
                    }
                    let shared = app.entries.iter().find_map(|e| e.extra()?.file.clone());
                    if let Some(file) = shared {
                        break file;
                    }
                }
                Some(update) = rx.recv() => {
                    assert!(!matches!(update, Update::Failed { .. }));
                    if let Some(line) = app.on_transfer(update) {
                        writer.write_all(format!("{line}\n").as_bytes()).await.unwrap();
                    }
                }
            }
        }
    })
    .await
    .expect("filen ble ikke delt");

    for expected in ["notat med mellomrom.txt", "notat med mellomrom (2).txt"] {
        let path = download(&app.server, &shared.id, &shared.name, &downloads, |_| {})
            .await
            .unwrap();
        assert_eq!(path, downloads.join(expected));
        assert_eq!(
            std::fs::read(path).unwrap(),
            std::fs::read(&source).unwrap()
        );
    }
    assert_eq!(
        std::fs::read_dir(&downloads).unwrap().count(),
        2,
        "ingen .del igjen"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
