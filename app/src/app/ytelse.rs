//! Målinger uten vindu: hele appen kjøres med `Context::run_ui`, så tid per
//! bilde og antall bilder i ro kan måles på nytt når som helst. De rører
//! innstillingene, så de trenger en egen mappe og kjøres bare når man ber om det:
//!
//! `XDG_CONFIG_HOME=$(mktemp -d) cargo test -p rust-chat-app --profile prove ytelse -- --ignored --nocapture --test-threads=1`

use std::time::{Duration, Instant};

use eframe::App as _;
use rust_chat::protocol::{Event, Extra, Quote, Reaction};
use rust_chat::{Profile, config};

use super::*;

struct Rig {
    ctx: egui::Context,
    app: ChatApp,
    frame: eframe::Frame,
    time: f64,
    focused: bool,
}

/// Et bilde i testen: tiden det tok, og hvor lenge egui kan vente til neste.
struct Step {
    took: Duration,
    wait: Duration,
}

fn who(i: usize) -> Profile {
    let name = ["Even", "Kari", "Ola", "Nora"][i % 4];
    Profile {
        name: name.into(),
        color: "cyan".into(),
    }
}

fn say(i: usize) -> Event {
    let mut extra = Extra {
        id: 1_700_000_000_000_000 + i as u64 * 60_000_000,
        ..Default::default()
    };
    if i.is_multiple_of(17) {
        extra.reply = Some(Quote {
            id: extra.id.saturating_sub(600_000_000),
            name: "Kari".into(),
            text: "noe som ble sagt **tidligere** i dag".into(),
        });
    }
    if i.is_multiple_of(11) {
        extra.reactions = vec![Reaction {
            emoji: "👍".into(),
            names: vec!["Kari".into(), "Ola".into()],
            ..Default::default()
        }];
    }
    let text = match i % 5 {
        0 => format!("kort {i}"),
        1 => format!("melding {i} med **fet** tekst og https://rust-lang.org/learn i"),
        2 => format!(
            "en lengre melding {i} som må brytes over flere linjer fordi den sier veldig mye \
             om `kode`, @Even og alt mulig annet, og så litt til for sikkerhets skyld"
        ),
        3 => format!("> sitat\nog et svar {i}"),
        _ => format!("ja {i}"),
    };
    Event::Chat {
        from: who(i / 3),
        text,
        ts: 1_700_000_000 + i as i64 * 60,
        extra,
    }
}

/// Som `say`, men hver 50. melding har et lite bilde.
fn history(n: usize) -> Vec<Event> {
    (0..n)
        .map(|i| {
            if i % 50 == 25 {
                Event::Image {
                    from: who(i / 3),
                    w: 40,
                    h: 24,
                    data: "a0".repeat(40 * 24 * 3),
                    ts: 1_700_000_000 + i as i64 * 60,
                }
            } else {
                say(i)
            }
        })
        .collect()
}

impl Rig {
    fn new() -> Option<Self> {
        let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") else {
            eprintln!("Hoppet over: sett XDG_CONFIG_HOME til en tom mappe.");
            return None;
        };
        assert!(!std::path::Path::new(&dir).ends_with(".config"));
        // Ingen oppdateringssjekk mot GitHub fra en test.
        config::set_setting("oppdatering", "av");
        config::set_setting("lyd", "0");
        config::set_setting("varsler-tips", "vist");
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let start = Instant::now();
        let app = ChatApp::new(&cc);
        println!("ChatApp::new: {:?}", start.elapsed());
        Some(Self {
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            time: 1.0,
            focused: true,
        })
    }

    /// Inne i et rom med `n` meldinger.
    fn room(n: usize) -> Option<Self> {
        let mut r = Self::new()?;
        r.app.screen = Screen::Main;
        r.app.connected = true;
        r.app.chat.logged_in = Some("Even".into());
        let now = 0.0;
        r.app.chat.on_event(
            Event::Me {
                profile: who(0),
                room: "lobby".into(),
            },
            now,
        );
        r.app.chat.on_event(
            Event::Users {
                users: (0..4).map(who).collect(),
            },
            now,
        );
        r.app
            .chat
            .on_event(Event::History { events: history(n) }, now);
        Some(r)
    }

    fn input(&self, events: Vec<egui::Event>, width: f32) -> egui::RawInput {
        let size = egui::vec2(width, 780.0);
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(self.time),
            focused: self.focused,
            events,
            ..Default::default()
        };
        let v = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
        v.focused = Some(self.focused);
        v.native_pixels_per_point = Some(2.0);
        raw
    }

    fn step_with(&mut self, events: Vec<egui::Event>, width: f32) -> Step {
        let raw = self.input(events, width);
        let start = Instant::now();
        let ctx = self.ctx.clone();
        let mut out = ctx.run_ui(raw, |ui| {
            let c = ui.ctx().clone();
            self.app.logic(&c, &mut self.frame);
            self.app.ui(ui, &mut self.frame);
        });
        let wait = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        out.textures_delta.clear();
        Step {
            took: start.elapsed(),
            wait,
        }
    }

    fn step(&mut self) -> Step {
        self.time += 1.0 / 60.0;
        self.step_with(Vec::new(), 1240.0)
    }

    /// Median, 90-prosentil og verste tid over `n` bilder.
    fn sample(&mut self, n: usize) -> String {
        spread((0..n).map(|_| self.step().took).collect())
    }

    /// Hvor mange bilder appen ber om på ti sekunder når ingen rører den.
    fn idle(&mut self, what: &str) {
        for _ in 0..90 {
            self.step();
        }
        let end = self.time + 10.0;
        let (mut frames, mut busy) = (0, Duration::ZERO);
        let mut causes = std::collections::BTreeSet::new();
        loop {
            let s = self.step_with(Vec::new(), 1240.0);
            frames += 1;
            busy += s.took;
            for c in self.ctx.repaint_causes() {
                causes.insert(format!("{}:{}", c.file, c.line));
            }
            let wait = s.wait.as_secs_f64().max(1.0 / 60.0);
            if wait > end - self.time {
                break;
            }
            self.time += wait;
        }
        let causes: Vec<_> = causes.into_iter().collect();
        println!(
            "{what}: {frames} bilder på 10 s, {:.0} ms regnetid, av {}",
            busy.as_secs_f64() * 1000.0,
            causes.join(" ")
        );
    }
}

fn spread(mut t: Vec<Duration>) -> String {
    t.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!(
        "median {:.2} ms, p90 {:.2} ms, verst {:.2} ms",
        ms(t[t.len() / 2]),
        ms(t[t.len() * 9 / 10]),
        ms(t[t.len() - 1])
    )
}

#[test]
#[ignore = "måling"]
fn idle() {
    let Some(mut r) = Rig::room(300) else { return };
    r.idle("rom, i bruk");
    r.focused = false;
    r.idle("rom, i bakgrunnen");
    r.focused = true;
    r.app.chat.on_event(
        Event::Typing {
            name: "Kari".into(),
        },
        r.time,
    );
    r.idle("rom, noen begynte å skrive");
    let mut card = rust_chat::protocol::Card {
        effect: "snø".into(),
        frame: "ild".into(),
        ..Default::default()
    };
    card.status = "her".into();
    r.app.chat.cards.insert(
        "kari".into(),
        CardInfo {
            name: "Kari".into(),
            color: "cyan".into(),
            card,
            registered: true,
            online: true,
        },
    );
    r.app.chat.view = View::Dm("kari".into());
    r.idle("samtale med animert kort, i bruk");
    r.focused = false;
    r.idle("samtale med animert kort, i bakgrunnen");
    r.focused = true;
    r.app.screen = Screen::Login;
    r.app.connected = false;
    r.idle("innlogging");
}

#[test]
#[ignore = "måling"]
fn long_room() {
    for n in [300, 3000, 5000, 20000] {
        let Some(mut r) = Rig::room(n) else { return };
        let first = r.step().took;
        for _ in 0..5 {
            r.step();
        }
        println!("{n} meldinger: første bilde {first:?}");
        println!("  nederst:      {}", r.sample(60));
        // Rull godt opp og stå der.
        let at = egui::pos2(600.0, 400.0);
        let wheel = vec![
            egui::Event::PointerMoved(at),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 4000.0),
                modifiers: Default::default(),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ];
        r.step_with(wheel, 1240.0);
        for _ in 0..40 {
            r.step();
        }
        println!("  rullet opp:   {}", r.sample(60));
        // Dra i vindusbredden: alle høyder må måles på nytt.
        let drag = (0..10)
            .map(|i| {
                r.time += 1.0 / 60.0;
                r.step_with(Vec::new(), 1240.0 - 7.0 * i as f32).took
            })
            .collect();
        println!("  breddeendring: {}", spread(drag));
        r.time += 0.3;
        let after = r.step_with(Vec::new(), 1177.0).took;
        println!("  når den står: {after:?}");
    }
}

/// 200 meldinger i sekundet, altså drøyt tre per bilde.
#[test]
#[ignore = "måling"]
fn flood() {
    for n in [300, 3000] {
        let Some(mut r) = Rig::room(n) else { return };
        for _ in 0..5 {
            r.step();
        }
        let mut next = n;
        let mut times = Vec::new();
        for f in 0..300 {
            for _ in 0..(if f % 3 == 0 { 4 } else { 3 }) {
                next += 1;
                r.app.chat.on_event(say(next), r.time);
            }
            times.push(r.step().took);
        }
        println!("flom inn i {n} meldinger: {}", spread(times));
    }
}
