//! Varsler fra operativsystemet når vinduet ikke er i bruk.
//!
//! På Mac har varslet et svarfelt, og appen lever videre i bakgrunnen når vinduet
//! lukkes (se [`hide_app`]). macOS gir bare varsler til en ekte `.app`, så fra
//! `cargo run` vises ingen. Windows og Linux får enkle varsler uten svarfelt.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, mpsc};

use eframe::egui;

/// Hva varslet gjelder, så et svar eller klikk havner riktig.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum About {
    /// Privat melding fra denne personen. Krypterte kan ikke besvares fra varslet,
    /// for svaret ville gått ukryptert.
    Dm {
        name: String,
        sealed: bool,
    },
    /// En melding i rommet, med id.
    Room {
        room: String,
        id: u64,
    },
    Friends,
}

#[derive(Clone, Debug)]
pub struct Note {
    pub title: String,
    pub body: String,
    /// Leses bare på Mac, der man kan svare på og klikke på varslet.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub about: About,
    /// Gjelder meg spesielt: DM, nevning eller venneforespørsel.
    pub personal: bool,
}

/// Brukeren gjorde noe med et varsel. `reply` er teksten i svarfeltet.
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub about: About,
    pub reply: Option<String>,
}

struct Inbox {
    tx: mpsc::Sender<Answer>,
    rx: Mutex<mpsc::Receiver<Answer>>,
    ctx: egui::Context,
}

static INBOX: OnceLock<Inbox> = OnceLock::new();
/// Har systemet sagt nei til varsler?
static DENIED: AtomicBool = AtomicBool::new(false);

pub const DENIED_HELP: &str = "Varsler er slått av for Rust Chat i macOS. Slå dem på i Systeminnstillinger → Varslinger → Rust Chat, og start appen på nytt.";

pub fn denied() -> bool {
    DENIED.load(Ordering::Relaxed)
}

/// Kalles én gang ved oppstart, på hovedtråden.
pub fn start(ctx: &egui::Context) {
    let (tx, rx) = mpsc::channel();
    let _ = INBOX.set(Inbox {
        tx,
        rx: Mutex::new(rx),
        ctx: ctx.clone(),
    });
    system::start();
}

/// Svar og klikk siden sist.
pub fn answers() -> Vec<Answer> {
    INBOX.get().map_or_else(Vec::new, |i| {
        let rx = i.rx.lock().unwrap_or_else(|e| e.into_inner());
        rx.try_iter().collect()
    })
}

pub fn show(note: &Note) {
    if std::env::var_os("RUST_CHAT_VARSEL_TEST").is_some() {
        eprintln!("varsel: {note:?}");
    }
    system::show(note);
}

/// Fjerner varslene som ligger i varslingssenteret.
pub fn clear() {
    system::clear();
}

pub use system::hide_app;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl About {
    /// Som tekst, så det kan følge med varslet og leses ut av svaret.
    fn encode(&self) -> String {
        match self {
            About::Dm { name, sealed } => format!("dm {} {name}", u8::from(*sealed)),
            About::Room { room, id } => format!("rom {id} {room}"),
            About::Friends => "venner".into(),
        }
    }

    fn decode(s: &str) -> Option<Self> {
        let mut parts = s.splitn(3, ' ');
        match parts.next()? {
            "dm" => Some(About::Dm {
                sealed: parts.next()? == "1",
                name: parts.next()?.into(),
            }),
            "rom" => Some(About::Room {
                id: parts.next()?.parse().ok()?,
                room: parts.next()?.into(),
            }),
            "venner" => Some(About::Friends),
            _ => None,
        }
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn answered(about: &str, reply: Option<String>) {
    if let (Some(inbox), Some(about)) = (INBOX.get(), About::decode(about)) {
        let _ = inbox.tx.send(Answer { about, reply });
        inbox.ctx.request_repaint();
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    use block2::{DynBlock, RcBlock};
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{ClassType, MainThreadMarker, define_class, msg_send};
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{
        NSActivityOptions, NSArray, NSBundle, NSError, NSProcessInfo, NSSet, NSString,
    };
    use objc2_user_notifications::*;

    use super::{About, Note, answered};

    const REPLY: &str = "svar";
    /// Varsler med svarfelt har denne kategorien.
    const CAN_REPLY: &str = "kan-svare";

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "RustChatVarsler"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// Vis varslet også om appen regnes som aktiv. Vi spør bare når vinduet ikke brukes.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _note: &UNNotification,
                done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                done.call((UNNotificationPresentationOptions::Banner
                    | UNNotificationPresentationOptions::List,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn received(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                done: &DynBlock<dyn Fn()>,
            ) {
                let id = response.notification().request().identifier().to_string();
                let text = response
                    .downcast_ref::<UNTextInputNotificationResponse>()
                    .map(|r| r.userText().to_string());
                // Løpenummeret foran gjør hvert varsel unikt.
                if let Some((_, about)) = id.split_once(' ') {
                    answered(about, text);
                }
                done.call(());
            }
        }
    );

    /// Varslingssenteret, hvis vi er en ekte `.app`. Ellers krasjer kallet til macOS.
    fn center() -> Option<Retained<UNUserNotificationCenter>> {
        static BUNDLED: OnceLock<bool> = OnceLock::new();
        BUNDLED
            .get_or_init(|| {
                let b = NSBundle::mainBundle();
                b.bundleIdentifier().is_some() && b.bundlePath().to_string().ends_with(".app")
            })
            .then(UNUserNotificationCenter::currentNotificationCenter)
    }

    pub fn start() {
        // macOS bremser apper som ikke synes («App Nap»), og da ville varsler kommet sent.
        // Maskinen får fortsatt sove.
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            &NSString::from_str("Tar imot meldinger"),
        );
        std::mem::forget(activity); // gjelder så lenge appen kjører

        let Some(center) = center() else { return };
        let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::class(), new] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        std::mem::forget(delegate); // senteret holder bare en svak peker

        let reply = UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
            &NSString::from_str(REPLY),
            &NSString::from_str("Svar"),
            UNNotificationActionOptions::empty(),
            &NSString::from_str("Send"),
            &NSString::from_str("Skriv et svar"),
        );
        let reply: Retained<UNNotificationAction> = reply.into_super();
        let category =
            UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                &NSString::from_str(CAN_REPLY),
                &NSArray::from_retained_slice(&[reply]),
                &NSArray::new(),
                UNNotificationCategoryOptions::empty(),
            );
        center.setNotificationCategories(&NSSet::from_retained_slice(&[category]));
        let answer = RcBlock::new(|ok: Bool, error: *mut NSError| {
            if !ok.as_bool() {
                super::DENIED.store(true, Ordering::Relaxed);
                if let Some(i) = super::INBOX.get() {
                    i.ctx.request_repaint();
                }
                let why = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
                eprintln!("Varsler er slått av i macOS. {}", why.unwrap_or_default());
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Badge,
            &answer,
        );
    }

    pub fn show(note: &Note) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let Some(center) = center() else { return };
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&note.title));
        content.setBody(&NSString::from_str(&note.body));
        let about = note.about.encode();
        let group = match &note.about {
            About::Room { room, .. } => format!("rom {room}"),
            _ => about.clone(),
        };
        content.setThreadIdentifier(&NSString::from_str(&group));
        if !matches!(note.about, About::Friends | About::Dm { sealed: true, .. }) {
            content.setCategoryIdentifier(&NSString::from_str(CAN_REPLY));
        }
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let id = format!("{}-{n} {about}", std::process::id());
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&id),
            &content,
            None,
        );
        let done = RcBlock::new(|error: *mut NSError| {
            if let Some(e) = unsafe { error.as_ref() } {
                eprintln!("Varslet ble ikke vist: {}", e.localizedDescription());
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }

    pub fn clear() {
        if let Some(c) = center() {
            c.removeAllDeliveredNotifications();
        }
    }

    /// Skjuler hele appen, som Cmd+H. Et klikk i Docken eller på et varsel viser den igjen.
    pub fn hide_app() -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        NSApplication::sharedApplication(mtm).hide(None);
        true
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use super::Note;

    pub fn start() {}

    pub fn show(note: &Note) {
        let (title, body) = (note.title.clone(), note.body.clone());
        // Kallet kan vente på systemet, så det får sin egen tråd.
        std::thread::spawn(move || {
            let _ = notify_rust::Notification::new()
                .appname("Rust Chat")
                .summary(&title)
                .body(&body)
                .show();
        });
    }

    pub fn clear() {}

    /// Her avslutter krysset appen som vanlig. Minimer den for å få varsler.
    pub fn hide_app() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_survives_the_round_trip() {
        for a in [
            About::Dm {
                name: "Kari".into(),
                sealed: true,
            },
            About::Room {
                room: "spill".into(),
                id: 1_797_630_690_816_179,
            },
            About::Friends,
        ] {
            assert_eq!(About::decode(&a.encode()), Some(a));
        }
        assert_eq!(About::decode("rom x"), None);
    }
}
