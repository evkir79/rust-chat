//! Forløp for levering: en mellommann kutter forbindelsen på valgte steder.

use std::collections::VecDeque;
use std::net::{Shutdown, TcpListener};

use super::*;
use crate::app::outbox::State;

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    /// Kutt før serveren har fått meldingen.
    Before,
    /// Serveren får meldingen, men kuttet kommer før appen får høre det.
    After,
    /// Meldingen blir borte uten at forbindelsen merker noe.
    Swallow,
}

/// Står mellom appen og serveren.
struct Proxy {
    addr: SocketAddr,
    faults: Arc<Mutex<VecDeque<Fault>>>,
    /// Later som serveren er for gammel til å kvittere.
    old: Arc<Mutex<bool>>,
}

impl Proxy {
    fn start(server: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let faults: Arc<Mutex<VecDeque<Fault>>> = Default::default();
        let old: Arc<Mutex<bool>> = Default::default();
        let (f, o) = (faults.clone(), old.clone());
        std::thread::spawn(move || {
            for app in listener.incoming().flatten() {
                let Ok(to) = TcpStream::connect(server) else {
                    continue;
                };
                let (app2, to2) = (app.try_clone().unwrap(), to.try_clone().unwrap());
                let (f1, f2, o) = (f.clone(), f.clone(), o.clone());
                std::thread::spawn(move || {
                    pipe(app, to, move |line| {
                        if line.starts_with("/kvittering") && *o.lock().unwrap() {
                            return Some(line.replace("/kvittering", "/kvitteringx"));
                        }
                        if line.starts_with("/kvittering ") {
                            let mut f = f1.lock().unwrap();
                            match f.front() {
                                Some(Fault::Before) => {
                                    f.pop_front();
                                    return None;
                                }
                                Some(Fault::Swallow) => {
                                    f.pop_front();
                                    return Some(String::new());
                                }
                                _ => {}
                            }
                        }
                        Some(line.to_string())
                    });
                });
                std::thread::spawn(move || {
                    pipe(to2, app2, move |line| {
                        let news = [
                            "{\"t\":\"receipt\",",
                            "{\"t\":\"chat\",",
                            "{\"t\":\"private\",",
                        ];
                        let about_mine = news.iter().any(|n| line.starts_with(n))
                            && (line.contains("\"nonce\"") || line.starts_with(news[0]));
                        let mut f = f2.lock().unwrap();
                        if about_mine && f.front() == Some(&Fault::After) {
                            f.pop_front();
                            return None;
                        }
                        Some(line.to_string())
                    });
                });
            }
        });
        Self { addr, faults, old }
    }

    fn fail(&self, faults: &[Fault]) {
        self.faults.lock().unwrap().extend(faults);
    }

    fn used(&self) -> bool {
        self.faults.lock().unwrap().is_empty()
    }
}

/// Sender linjene videre. `None` fra `filter` kutter begge veier.
fn pipe(from: TcpStream, mut to: TcpStream, filter: impl Fn(&str) -> Option<String>) {
    let mut read = BufReader::new(from.try_clone().unwrap());
    let mut line = String::new();
    while matches!(read.read_line(&mut line), Ok(n) if n > 0) {
        let Some(out) = filter(line.trim_end_matches('\n')) else {
            break;
        };
        if !out.is_empty() && writeln!(to, "{out}").is_err() {
            break;
        }
        line.clear();
    }
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

/// Som [`three`], men appen går gjennom mellommannen.
fn setup() -> (Server, Proxy, Rig, Peer) {
    let server = Server::start(1 << 20);
    let proxy = Proxy::start(server.addr);
    let kari = Peer::join(server.addr, &["/registrer kari hemmelig passord"]);
    let mut r = Rig::new(proxy.addr);
    r.log_in("Even", true);
    (server, proxy, r, kari)
}

fn times(peer: &Peer, kind: &str, text: &str) -> usize {
    let tag = format!("{{\"t\":\"{kind}\"");
    let seen = peer.seen.lock().unwrap();
    seen.lines()
        .filter(|l| l.starts_with(&tag) && l.contains(text))
        .count()
}

fn send(r: &mut Rig, text: &str) {
    r.write(text);
    r.key(Key::Enter);
}

/// Venter til meldingen har nådd fram, og sjekker at den bare kom én gang.
fn arrived_once(peer: &Peer, text: &str) {
    peer.wait("chat", text);
    assert_eq!(times(peer, "chat", text), 1, "{text}");
}

/// Venter til utboksen er tom og appen er inne igjen.
fn delivered(r: &mut Rig) {
    r.until("levert", |a| {
        a.connected && a.outbox.mine(&a.server).next().is_none()
    });
    r.settle();
}

fn shown(a: &ChatApp, text: &str) -> usize {
    let dms = a.chat.dms.values().flatten();
    a.chat
        .messages
        .iter()
        .chain(dms)
        .filter(|m| m.text == text)
        .count()
}

fn failed(a: &ChatApp) -> Option<String> {
    a.outbox.mine(&a.server).find_map(|o| match &o.state {
        State::Failed(why) => Some(why.clone()),
        _ => None,
    })
}

#[test]
fn a_message_survives_breaks_and_arrives_once() {
    if !alone("levering::a_message_survives_breaks_and_arrives_once") {
        return;
    }
    let (mut server, proxy, mut r, mut kari) = setup();
    for (text, faults) in [
        ("før serveren", &[Fault::Before][..]),
        ("etter serveren", &[Fault::After]),
        ("to brudd", &[Fault::Before, Fault::After]),
    ] {
        proxy.fail(faults);
        send(&mut r, text);
        assert_eq!(r.app.outbox.mine(&r.app.server).count(), 1, "{text}");
        r.until("bruddene", |_| proxy.used());
        delivered(&mut r);
        arrived_once(&kari, text);
        assert_eq!(shown(&r.app, text), 1, "{text}");
    }
    r.app.open_dm("kari");
    r.settle();
    proxy.fail(&[Fault::After]);
    send(&mut r, "privat før omstart");
    r.until("bruddet", |a| proxy.used() && !a.connected);
    // Serveren starter på nytt og har glemt id-ene, men ikke meldingen.
    server.restart();
    kari = Peer::join(server.addr, &["/logginn kari hemmelig passord", "/dm Even"]);
    delivered(&mut r);
    assert_eq!(shown(&r.app, "privat før omstart"), 1);
    assert_eq!(times(&kari, "private", "privat før omstart"), 0);
}

#[test]
fn an_unsent_message_never_goes_elsewhere_or_as_someone_else() {
    if !alone("levering::an_unsent_message_never_goes_elsewhere_or_as_someone_else") {
        return;
    }
    let (_server, proxy, mut r, mut kari) = setup();
    proxy.fail(&[Fault::Swallow]);
    send(&mut r, "bare som Even");
    r.until("sendt ut", |_| proxy.used());
    r.app.logout();
    assert!(r.app.confirm_logout, "spør før utlogging med noe usendt");
    r.app.finish_logout(false);
    r.until("utlogging", |a| a.screen == Screen::Login && !a.connected);
    r.log_in("Nora", true);
    assert_eq!(r.app.outbox.mine(&r.app.server).count(), 0);
    assert_eq!(times(&kari, "chat", "bare som Even"), 0);

    // Rommet slettes mens meldingen er på vei.
    kari.send("/join spill");
    r.until("rommet", |a| a.chat.rooms.iter().any(|x| x.name == "spill"));
    r.app.join_room("spill");
    r.until("spill", |a| a.chat.room == "spill");
    r.settle();
    proxy.fail(&[Fault::Swallow]);
    send(&mut r, "til et rom som blir borte");
    r.until("sendt ut", |_| proxy.used());
    kari.send("/slettrom");
    r.until("ikke sendt", |a| failed(a).is_some());
    r.until("lobbyen", |a| a.connected && a.chat.room == "lobby");
    r.settle();
    assert_eq!(failed(&r.app).as_deref(), Some("#spill ble slettet."));
    assert_eq!(times(&kari, "chat", "til et rom som blir borte"), 0);
}

#[test]
fn unsent_messages_survive_a_restart_of_the_app() {
    if !alone("levering::unsent_messages_survive_a_restart_of_the_app") {
        return;
    }
    let (_server, proxy, mut r, kari) = setup();
    let path = config::file("utboks.json").unwrap();
    proxy.fail(&[Fault::Swallow]);
    send(&mut r, "før omstart av appen");
    r.until("sendt ut", |_| proxy.used());
    assert!(path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    drop(r);

    let mut r = Rig::new(proxy.addr);
    r.log_in("Even", false);
    assert_eq!(
        failed(&r.app).as_deref(),
        Some("Appen ble lukket før den var bekreftet.")
    );
    let told = |m: &crate::state::Msg| m.text.contains("ikke ble sendt, i #lobby");
    assert!(r.app.chat.messages.iter().any(told));
    r.settle();
    assert_eq!(
        times(&kari, "chat", "før omstart av appen"),
        0,
        "ikke av seg selv"
    );
    let id = r.app.outbox.mine(&r.app.server).next().unwrap().id;
    r.app.outbox.retry(id, &r.app.chat.rooms);
    delivered(&mut r);
    assert_eq!(times(&kari, "chat", "før omstart av appen"), 1);
    assert!(!path.exists(), "filen ryddes bort");

    // Velger man det bort ved utlogging, er det borte fra disken også.
    proxy.fail(&[Fault::Swallow]);
    send(&mut r, "kastes");
    r.until("sendt ut", |_| proxy.used());
    assert!(path.exists());
    r.app.logout();
    r.app.finish_logout(true);
    r.until("utlogging", |a| a.screen == Screen::Login);
    assert!(!path.exists());
}

#[test]
fn a_mute_is_told_and_the_text_is_kept() {
    if !alone("levering::a_mute_is_told_and_the_text_is_kept") {
        return;
    }
    let (_server, proxy, mut r, mut kari) = setup();
    kari.send("/join spill");
    r.until("rommet", |a| a.chat.rooms.iter().any(|x| x.name == "spill"));
    r.app.join_room("spill");
    r.until("spill", |a| a.chat.room == "spill");
    kari.send("/romstum Even 5");
    kari.wait("system", "kan ikke skrive i #spill");
    r.settle();
    send(&mut r, "dempet nå");
    r.until("nei", |a| failed(a).is_some());
    assert!(failed(&r.app).unwrap().contains("kan ikke skrive"));
    kari.send("/romstum Even 0");
    kari.wait("system", "kan skrive her igjen");
    r.settle();
    let id = r.app.outbox.mine(&r.app.server).next().unwrap().id;
    r.app.outbox.retry(id, &r.app.chat.rooms);
    delivered(&mut r);
    arrived_once(&kari, "dempet nå");

    // En eldre server kvitterer ikke, og får meldingen som før.
    *proxy.old.lock().unwrap() = true;
    r.app.start_connect();
    r.until("gammel server", |a| {
        a.connected && a.chat.receipts == Some(false) && a.chat.logged_in.is_some()
    });
    r.app.join_room("spill");
    r.until("spill", |a| a.chat.room == "spill");
    r.settle();
    send(&mut r, "gammeldags");
    delivered(&mut r);
    arrived_once(&kari, "gammeldags");
}

#[test]
fn a_reply_follows_its_attachment_in_a_dm() {
    if !alone("levering::a_reply_follows_its_attachment_in_a_dm") {
        return;
    }
    // Rett på serveren: mellommannen forstår ikke opplastingen.
    let (_server, mut r, mut kari, _ola) = three(1 << 20);
    r.app.open_dm("kari");
    r.settle();
    kari.send("/msg Even spørsmål");
    r.until("spørsmålet", |a| shown(a, "spørsmål") == 1);
    let id = r.app.chat.dms["kari"].last().unwrap().extra.id;
    r.app.handle_clicks(
        &r.ctx.clone(),
        vec![crate::messages::Click::Reply(id)],
        &View::Dm("kari".into()),
    );
    let image = Arc::new(egui::ColorImage::filled([20, 20], egui::Color32::RED));
    r.step_with(vec![Input::PasteImage(image)], Vec::new());
    r.until("vedlegget", |a| !a.social.attach.staged.is_empty());
    send(&mut r, "svar med bilde");
    assert!(!r.app.drafting());
    r.until("sendt", |a| shown(a, "svar med bilde") == 1);
    let sent = r.app.chat.dms["kari"].last().unwrap();
    assert!(sent.extra.file.is_some());
    assert_eq!(sent.extra.reply.as_ref().map(|q| q.id), Some(id));
}
