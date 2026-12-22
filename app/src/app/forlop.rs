//! Sammensatte forløp: hele appen uten vindu, mot en ekte server, styrt med
//! tastetrykk. Hvert forløp kjøres i en egen prosess med egen innstillingsmappe,
//! så eierens innlogging aldri røres.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::App as _;
use eframe::egui::{Event as Input, Key, Modifiers};
use rust_chat::files::{Files, Limits};
use rust_chat::{Hub, config, tcp};

use super::*;

mod levering;

/// Hvor lenge det ventes på noe som skal skje. Romslig: passordene hashes uten
/// optimalisering, og byggemaskinene er trege. Et grønt forløp venter aldri så lenge.
const WAIT: Duration = Duration::from_secs(60);

/// Kjører forløpet i en ny prosess. Sant når vi er den prosessen.
fn alone(name: &str) -> bool {
    if std::env::var("RUST_CHAT_FLOW").as_deref() == Ok(name) {
        return true;
    }
    // Kolon er ikke lov i mappenavn på Windows.
    let folder = name.replace("::", "-");
    let dir =
        std::env::temp_dir().join(format!("rust-chat-forlop-{}-{folder}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([&format!("app::forlop::{name}"), "--exact", "--nocapture"])
        .env("RUST_CHAT_FLOW", name)
        .env("XDG_CONFIG_HOME", &dir)
        .env("APPDATA", &dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

struct Server {
    rt: tokio::runtime::Runtime,
    hub: Hub,
    addr: SocketAddr,
    dir: PathBuf,
    max_file: u64,
    accepting: tokio::task::JoinHandle<anyhow::Result<()>>,
}

impl Server {
    fn start(max_file: u64) -> Self {
        let dir = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join("server");
        std::fs::create_dir_all(&dir).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (hub, addr, accepting) = serve(&rt, &dir, "127.0.0.1:0".parse().unwrap(), max_file);
        Self {
            rt,
            hub,
            addr,
            dir,
            max_file,
            accepting,
        }
    }

    /// Ryddig avslutning, og så en ny server på samme adresse.
    fn restart(&mut self) {
        self.rt.block_on(self.hub.shutdown());
        // Porten er ikke ledig før den gamle lytteren er sluppet.
        self.rt.block_on(&mut self.accepting).unwrap().unwrap();
        let (hub, _, accepting) = serve(&self.rt, &self.dir, self.addr, self.max_file);
        (self.hub, self.accepting) = (hub, accepting);
    }
}

fn serve(
    rt: &tokio::runtime::Runtime,
    dir: &std::path::Path,
    at: SocketAddr,
    max_file: u64,
) -> (Hub, SocketAddr, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let limits = Limits {
        max_file,
        ..Default::default()
    };
    let hub = Hub::new()
        .with_accounts(&dir.join("brukere.json"), &dir.join("dm.jsonl"))
        .unwrap()
        .with_files(Files::open(&dir.join("filer"), limits).unwrap());
    let listener = rt.block_on(tokio::net::TcpListener::bind(at)).unwrap();
    let addr = listener.local_addr().unwrap();
    let accepting = rt.spawn(tcp::run(listener, hub.clone()));
    (hub, addr, accepting)
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// En annen bruker, rett på ledningen. Alt serveren sender blir tatt vare på.
struct Peer {
    out: TcpStream,
    seen: Arc<Mutex<String>>,
}

impl Peer {
    fn join(at: SocketAddr, lines: &[&str]) -> Self {
        let out = TcpStream::connect(at).unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let (read, into) = (out.try_clone().unwrap(), seen.clone());
        std::thread::spawn(move || {
            let mut read = BufReader::new(read);
            let mut line = String::new();
            while matches!(read.read_line(&mut line), Ok(n) if n > 0) {
                into.lock().unwrap().push_str(&line);
                line.clear();
            }
        });
        let mut peer = Self { out, seen };
        peer.send("/json");
        for l in lines {
            peer.send(l);
            // Neste steg i forløpet regner med at kontoen finnes og er inne.
            if l.starts_with("/logginn") || l.starts_with("/registrer") {
                peer.wait("logged_in", "");
            }
        }
        peer
    }

    fn send(&mut self, line: &str) {
        writeln!(self.out, "{line}").unwrap();
    }

    /// Venter til hen har fått en slik melding.
    fn wait(&self, kind: &str, text: &str) {
        let start = Instant::now();
        while !self.got(kind, text) {
            assert!(start.elapsed() < WAIT, "fikk aldri {kind} {text:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Meldingene hen har fått, av typen `kind` («chat» eller «private»).
    fn got(&self, kind: &str, text: &str) -> bool {
        let tag = format!("\"t\":\"{kind}\"");
        self.seen
            .lock()
            .unwrap()
            .lines()
            .any(|l| l.to_lowercase().contains(&tag) && l.contains(text))
    }
}

struct Rig {
    ctx: egui::Context,
    app: ChatApp,
    frame: eframe::Frame,
    time: f64,
}

impl Rig {
    fn new(at: SocketAddr) -> Self {
        config::set_setting("oppdatering", "av");
        config::set_setting("lyd", "0");
        config::set_setting("varsler-tips", "vist");
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = ChatApp::new(&cc);
        app.server = at.to_string();
        Self {
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            time: 1.0,
        }
    }

    fn step_with(
        &mut self,
        mut events: Vec<Input>,
        dropped: Vec<Arc<dyn egui::DroppedFile + Send + Sync>>,
    ) {
        self.time += 1.0 / 60.0;
        let modifiers = events
            .iter()
            .find_map(|e| match e {
                Input::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        // Slik eframe melder fra om hvilke taster som holdes.
        events.insert(0, Input::ModifiersChanged(modifiers));
        let size = egui::vec2(1240.0, 780.0);
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(self.time),
            focused: true,
            events,
            dropped_files: dropped,
            ..Default::default()
        };
        let v = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        v.focused = Some(true);
        let ctx = self.ctx.clone();
        let mut out = ctx.run_ui(raw, |ui| {
            let c = ui.ctx().clone();
            self.app.logic(&c, &mut self.frame);
            self.app.ui(ui, &mut self.frame);
        });
        out.textures_delta.clear();
    }

    fn step(&mut self) {
        self.step_with(Vec::new(), Vec::new());
    }

    /// Noen bilder til, med tid for nettet innimellom.
    fn settle(&mut self) {
        for _ in 0..25 {
            std::thread::sleep(Duration::from_millis(10));
            self.step();
        }
    }

    fn until(&mut self, what: &str, mut ok: impl FnMut(&ChatApp) -> bool) {
        let start = Instant::now();
        while !ok(&self.app) {
            assert!(start.elapsed() < WAIT, "ventet forgjeves på {what}");
            std::thread::sleep(Duration::from_millis(10));
            self.step();
        }
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        let event = |pressed| Input::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.step_with(vec![event(true)], Vec::new());
        self.step_with(vec![event(false)], Vec::new());
    }

    fn key(&mut self, key: Key) {
        self.press(Modifiers::NONE, key);
    }

    fn cmd(&mut self, key: Key) {
        self.press(Modifiers::COMMAND, key);
    }

    fn write(&mut self, text: &str) {
        self.step_with(vec![Input::Text(text.into())], Vec::new());
    }

    fn drop_file(&mut self, name: &str, contents: &[u8]) {
        let path = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap()).join(name);
        std::fs::write(&path, contents).unwrap();
        self.step_with(Vec::new(), vec![Arc::new(Dropped(path))]);
    }

    fn typing_here(&self) -> bool {
        self.ctx.memory(|m| m.has_focus(Id::unique("chat-input")))
    }

    fn log_in(&mut self, name: &str, register: bool) {
        self.app.auth = if register {
            Auth::Register
        } else {
            Auth::Login
        };
        self.app.name = name.into();
        self.app.password = "hemmelig passord".into();
        self.app.submit_login();
        self.until("innlogging", |a| {
            a.screen == Screen::Main && a.chat.room == "lobby" && a.chat.logged_in.is_some()
        });
        self.app.comfort.welcome = false;
        self.app.focus_input = true;
        self.settle();
    }
}

/// Server, appen innlogget som Even, Kari i lobbyen og Ola i #annet.
fn three(max_file: u64) -> (Server, Rig, Peer, Peer) {
    let server = Server::start(max_file);
    let kari = Peer::join(server.addr, &["/registrer kari hemmelig passord"]);
    let ola = Peer::join(server.addr, &["/join annet"]);
    let mut r = Rig::new(server.addr);
    r.log_in("Even", true);
    r.until("rommene", |a| {
        a.chat.rooms.iter().any(|r| r.name == "annet")
    });
    (server, r, kari, ola)
}

#[test]
fn a_draft_never_follows_to_another_room() {
    if !alone("a_draft_never_follows_to_another_room") {
        return;
    }
    let (_server, mut r, kari, ola) = three(1 << 20);
    r.write("bare til lobbyen");
    let down = |pressed| Input::Key {
        key: Key::ArrowDown,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::ALT,
    };
    // Enter rett etter Alt+pil, før serveren har rukket å svare.
    let enter = Input::Key {
        key: Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    r.step_with(vec![down(true), enter], Vec::new());
    r.until("annet", |a| a.chat.room == "annet");
    r.settle();
    assert!(!ola.got("chat", "bare til lobbyen"), "sendt til feil rom");
    r.press(Modifiers::ALT, Key::ArrowUp);
    r.until("lobbyen", |a| a.chat.room == "lobby");
    r.settle();
    assert_eq!(r.app.input, "bare til lobbyen");
    assert!(r.typing_here());
    r.key(Key::Enter);
    r.settle();
    kari.wait("chat", "bare til lobbyen");
}

#[test]
fn what_is_written_to_a_person_stays_with_that_person() {
    if !alone("what_is_written_to_a_person_stays_with_that_person") {
        return;
    }
    let (_server, mut r, kari, _ola) = three(1 << 20);
    r.app.open_dm("kari");
    r.settle();
    // En fil sluppet på vennesiden skal ikke ta med seg utkastet ut i rommet.
    r.write("hemmelig en");
    r.cmd(Key::F);
    r.drop_file("notat.txt", b"hei");
    for _ in 0..4 {
        r.settle();
    }
    assert!(
        !kari.got("chat", "hemmelig en"),
        "DM-utkast havnet i rommet"
    );
    assert!(!kari.got("chat", "notat.txt"), "filen havnet i rommet");
    r.app.open_dm("kari");
    r.settle();
    assert_eq!(r.app.input, "hemmelig en");
    r.key(Key::Enter);
    r.settle();
    kari.wait("private", "hemmelig en");
    // `/me` i en samtale skal ikke rope det ut i rommet.
    r.write("/me hvisker");
    r.key(Key::Enter);
    r.settle();
    assert!(!kari.got("action", "hvisker"));
    assert_eq!(r.app.input, "/me hvisker");
}

#[test]
fn a_server_restart_loses_and_misdirects_nothing() {
    if !alone("a_server_restart_loses_and_misdirects_nothing") {
        return;
    }
    let (mut server, mut r, _kari, _ola) = three(1 << 20);
    r.app.open_dm("kari");
    r.settle();
    r.write("hemmelig to");
    server.restart();
    r.until("bruddet", |a| !a.connected);
    let kari = Peer::join(server.addr, &["/logginn kari hemmelig passord"]);
    // Kommandoer med tekst i blir heller ikke borte mens vi er frakoblet.
    let draft = std::mem::replace(&mut r.app.input, "/msg kari hemmelig tre".into());
    r.key(Key::Enter);
    assert_eq!(r.app.input, "/msg kari hemmelig tre");
    r.app.input = draft;
    // En utålmodig bruker trykker Enter helt til appen er inne igjen.
    let start = Instant::now();
    while !(r.app.connected && r.app.chat.logged_in.is_some() && r.app.chat.view_is_dm()) {
        assert!(start.elapsed() < WAIT, "kom aldri inn igjen");
        r.key(Key::Enter);
        std::thread::sleep(Duration::from_millis(10));
    }
    r.settle();
    r.key(Key::Enter);
    r.settle();
    assert!(!kari.got("chat", "hemmelig to"), "DM havnet i rommet");
    kari.wait("private", "hemmelig to");
}

#[test]
fn a_refused_upload_gives_the_text_back() {
    if !alone("a_refused_upload_gives_the_text_back") {
        return;
    }
    let (_server, mut r, mut kari, _ola) = three(10);
    kari.send("hei fra kari");
    r.until("hilsenen", |a| {
        a.chat.messages.iter().any(|m| m.text == "hei fra kari")
    });
    let last = r.app.chat.messages.iter().rev();
    let id = last.map(|m| m.extra.id).find(|id| *id > 0).unwrap();
    r.app.handle_clicks(
        &r.ctx.clone(),
        vec![crate::messages::Click::Reply(id)],
        &View::Room,
    );
    let image = Arc::new(egui::ColorImage::filled([20, 20], egui::Color32::RED));
    r.step_with(vec![Input::PasteImage(image)], Vec::new());
    r.until("vedlegget", |a| !a.social.attach.staged.is_empty());
    r.write("se på denne");
    r.key(Key::Enter);
    r.until("nei fra serveren", |a| {
        a.chat
            .messages
            .iter()
            .any(|m| m.text.starts_with("Fikk ikke delt"))
    });
    r.settle();
    assert_eq!(r.app.input, "se på denne");
    assert_eq!(r.app.social.attach.staged.len(), 1);
    assert!(r.app.drafting(), "svaret ble borte");
}

#[test]
fn shortcuts_do_not_throw_away_work() {
    if !alone("shortcuts_do_not_throw_away_work") {
        return;
    }
    let (_server, mut r, _kari, _ola) = three(1 << 20);
    r.cmd(Key::P);
    r.app.editor.as_mut().unwrap().card.bio = "halvskrevet".into();
    r.cmd(Key::P);
    r.cmd(Key::E);
    assert_eq!(r.app.editor.as_ref().unwrap().card.bio, "halvskrevet");
    assert!(!r.app.social_open());
    r.key(Key::Escape);
    assert!(r.app.editor.is_none());
    r.settle();
    assert!(r.typing_here());
    // Opptaket skal ikke gå videre uten at man ser det.
    r.app.start_recording();
    // Vent på lyd, ikke på klokka: under et halvt sekund blir ingen melding.
    r.until("lyd på opptaket", |a| a.recorded_secs() > 0.6);
    r.cmd(Key::F);
    r.settle();
    assert!(!r.app.recording(), "tar fortsatt opp på vennesiden");
    r.app.chat.view = View::Room;
    r.settle();
    assert_eq!(r.app.social.attach.staged.len(), 1);
}

#[test]
fn escape_leaves_the_cursor_in_the_field() {
    if !alone("escape_leaves_the_cursor_in_the_field") {
        return;
    }
    let (_server, mut r, _kari, _ola) = three(1 << 20);
    let check = |r: &mut Rig, what: &str| {
        r.settle();
        assert!(r.typing_here(), "fokus borte etter {what}");
    };
    r.write("/h");
    r.key(Key::Escape);
    check(&mut r, "forslag");
    assert_eq!(r.app.input, "/h");
    r.app.input.clear();
    for (key, what) in [
        (Key::K, "palett"),
        (Key::Comma, "innstillinger"),
        (Key::E, "velger"),
    ] {
        r.cmd(key);
        r.settle();
        assert!(r.app.modal_open(), "{what}");
        r.key(Key::Escape);
        r.settle();
        assert!(!r.app.modal_open(), "{what}");
        check(&mut r, what);
    }
    r.write("til rommet");
    r.key(Key::Enter);
    r.settle();
    r.key(Key::ArrowUp);
    assert!(r.app.social.editing());
    r.key(Key::Escape);
    check(&mut r, "redigering");
    assert!(!r.app.social.editing() && r.app.input.is_empty());
    r.app.start_recording();
    r.key(Key::Escape);
    check(&mut r, "opptak");
    assert!(!r.app.recording());
    let image = Arc::new(egui::ColorImage::filled([20, 20], egui::Color32::RED));
    r.step_with(vec![Input::PasteImage(image)], Vec::new());
    r.until("vedlegget", |a| !a.social.attach.staged.is_empty());
    r.write("tekst");
    r.key(Key::Escape);
    check(&mut r, "vedlegg");
    assert!(r.app.social.attach.staged.is_empty());
    assert_eq!(r.app.input, "tekst");
}

#[test]
fn sent_history_stays_in_its_conversation() {
    if !alone("sent_history_stays_in_its_conversation") {
        return;
    }
    let (_server, mut r, _kari, _ola) = three(1 << 20);
    r.write("til rommet");
    r.key(Key::Enter);
    r.app.open_dm("kari");
    r.settle();
    r.write("bare til kari");
    r.key(Key::Enter);
    r.settle();
    r.app.chat.view = View::Room;
    r.settle();
    r.cmd(Key::ArrowUp);
    r.settle();
    assert_eq!(r.app.input, "til rommet");
    r.app.open_dm("kari");
    r.settle();
    r.cmd(Key::ArrowUp);
    r.settle();
    assert_eq!(r.app.input, "bare til kari");
}

#[test]
fn nothing_follows_to_the_next_user() {
    if !alone("nothing_follows_to_the_next_user") {
        return;
    }
    let (_server, mut r, _kari, _ola) = three(1 << 20);
    r.app.open_dm("kari");
    r.settle();
    r.write("hemmelig utkast");
    let image = Arc::new(egui::ColorImage::filled([20, 20], egui::Color32::RED));
    r.step_with(vec![Input::PasteImage(image)], Vec::new());
    r.until("vedlegget", |a| !a.social.attach.staged.is_empty());
    r.app.open_editor();
    r.app.show_card = Some("kari".into());
    r.app.add_friend = "nils".into();
    r.app.logout();
    r.until("utlogging", |a| a.screen == Screen::Login && !a.connected);
    r.log_in("Nora", true);
    assert!(r.app.editor.is_none() && r.app.show_card.is_none() && !r.app.modal_open());
    assert!(r.app.input.is_empty() && r.app.add_friend.is_empty());
    assert!(r.app.history.is_empty() && r.app.histories.is_empty());
    assert!(r.app.social.attach.staged.is_empty());
    assert!(r.app.chat.dms.is_empty() && r.app.chat.news.is_empty());
    r.app.open_dm("kari");
    r.settle();
    assert!(r.app.input.is_empty() && r.app.social.attach.staged.is_empty());
}

#[test]
fn replies_edits_and_history_keep_the_text() {
    if !alone("replies_edits_and_history_keep_the_text") {
        return;
    }
    let (_server, mut r, mut kari, ola) = three(1 << 20);
    kari.send("hei fra kari");
    r.until("hilsenen", |a| {
        a.chat.messages.iter().any(|m| m.text == "hei fra kari")
    });
    // Svar med bilde, og en tur innom et annet rom før det sendes.
    let id = r
        .app
        .chat
        .messages
        .iter()
        .find(|m| m.text == "hei fra kari")
        .unwrap()
        .extra
        .id;
    r.app.handle_clicks(
        &r.ctx.clone(),
        vec![crate::messages::Click::Reply(id)],
        &View::Room,
    );
    let image = Arc::new(egui::ColorImage::filled([20, 20], egui::Color32::RED));
    r.step_with(vec![Input::PasteImage(image)], Vec::new());
    r.until("vedlegget", |a| !a.social.attach.staged.is_empty());
    r.write("svar med bilde");
    r.press(Modifiers::ALT, Key::ArrowDown);
    r.until("annet", |a| a.chat.room == "annet");
    r.settle();
    assert!(r.app.input.is_empty() && !r.app.drafting());
    assert!(r.app.social.attach.staged.is_empty());
    r.cmd(Key::Num1);
    r.until("lobbyen", |a| a.chat.room == "lobby");
    r.settle();
    assert_eq!(r.app.input, "svar med bilde");
    assert!(r.app.drafting() && r.typing_here());
    r.key(Key::Enter);
    r.until("sendt", |a| {
        a.chat.messages.iter().any(|m| m.extra.file.is_some())
    });
    let sent = r
        .app
        .chat
        .messages
        .iter()
        .find(|m| m.extra.file.is_some())
        .unwrap();
    assert_eq!(sent.text, "svar med bilde");
    assert_eq!(sent.extra.reply.as_ref().map(|q| q.id), Some(id));
    assert!(!ola.got("chat", "svar med bilde"));
    // Redigering avbrytes av rombytte, og det man holdt på å skrive kommer tilbake.
    r.key(Key::ArrowUp);
    assert!(r.app.social.editing());
    r.press(Modifiers::ALT, Key::ArrowDown);
    r.until("annet", |a| a.chat.room == "annet");
    r.settle();
    assert!(!r.app.social.editing() && r.app.input.is_empty());
    r.cmd(Key::Num1);
    r.until("lobbyen", |a| a.chat.room == "lobby");
    r.settle();
    assert!(r.app.input.is_empty());
    // Å bla i det man har sendt skal ikke spise det som sto i feltet.
    r.write("sendt før");
    r.key(Key::Enter);
    r.write("halvferdig");
    r.cmd(Key::ArrowUp);
    assert_eq!(r.app.input, "sendt før");
    r.cmd(Key::ArrowDown);
    assert_eq!(r.app.input, "halvferdig");
    r.cmd(Key::ArrowUp);
    r.press(Modifiers::ALT, Key::ArrowDown);
    r.until("annet", |a| a.chat.room == "annet");
    r.settle();
    r.cmd(Key::Num1);
    r.until("lobbyen", |a| a.chat.room == "lobby");
    r.settle();
    assert_eq!(r.app.input, "halvferdig");
}
