//! Romvinduet (alt om ett rom, med knapper for det man har lov til), vinduet for
//! invitasjonskoder og rommene man har festet øverst i lista.

use std::collections::{BTreeMap, HashMap, HashSet};

use rust_chat::protocol::{RoomDetails, RoomInfo, short_time};

use super::*;
use crate::state::Chat;

/// Hvor lenge en ny kode kan vare: det brukeren ser, og timer.
const LIFETIMES: [(&str, u32); 3] = [("1 time", 1), ("1 døgn", 24), ("7 døgn", 168)];
/// Hvor mange som kan bruke den.
const USES: [u32; 3] = [1, 10, 100];
/// Kommandoer som kom etter v0.7.1.
const NEWER: [&str; 6] = [
    "rominfo",
    "invitasjon",
    "kode",
    "moderator",
    "romstum",
    "serverinfo",
];

fn needs_newer(command: &str) -> String {
    format!("Serveren er for gammel til /{command}. Den må oppdateres først.")
}

/// Svaret brukeren får på `/rominfo` fra en eldre server.
pub(super) fn old_server() -> String {
    needs_newer("rominfo")
}

/// En eldre server svarer «Ukjent kommando» på det appen nyere har. Si heller
/// hva som må til.
pub(super) fn too_old(text: &str) -> Option<String> {
    let rest = text.strip_prefix("Ukjent kommando /")?;
    let name = rest.split_once('.').map_or(rest, |(name, _)| name);
    NEWER.contains(&name).then(|| needs_newer(name))
}

/// Romvinduet mens det er åpent.
pub(super) struct RoomWindow {
    room: String,
    /// Emnet slik det står i feltet. `None` til vi har fått det fra serveren.
    topic: Option<String>,
    invite: String,
    lifetime: usize,
    uses: usize,
    /// Koden som nettopp ble laget. Serveren sender den bare én gang.
    code: Option<String>,
    confirm_delete: bool,
    /// Venter på svar etter et knappetrykk.
    waiting: bool,
    status: String,
}

impl RoomWindow {
    fn new(room: String) -> Self {
        Self {
            room,
            topic: None,
            invite: String::new(),
            lifetime: 1,
            uses: 1,
            code: None,
            confirm_delete: false,
            waiting: true,
            status: String::new(),
        }
    }
}

/// Vinduet der man limer inn en invitasjonskode.
#[derive(Default)]
pub(super) struct CodeWindow {
    code: String,
    /// Rommet vi var i da koden ble sendt.
    sent_from: Option<String>,
    status: String,
}

impl Chat {
    /// Er rommet jeg er i, mitt (eller er jeg administrator)?
    pub(super) fn owns(&self) -> bool {
        self.admin
            || self.rooms.iter().any(|r| {
                r.name == self.room
                    && !r.owner.is_empty()
                    && r.owner.eq_ignore_ascii_case(self.my_name())
            })
    }

    /// Romlista slik den står i kolonnen: de festede øverst, ellers som serveren sa.
    pub(super) fn ordered_rooms(&self) -> Vec<RoomInfo> {
        let mut rooms = self.rooms.clone();
        rooms.sort_by_key(|r| !self.pinned_rooms.contains(&r.name));
        rooms
    }
}

/// Festede rom, per server.
fn pinned_all() -> HashMap<String, HashSet<String>> {
    config::setting("festede-rom")
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub(super) fn pinned_rooms(server: &str) -> HashSet<String> {
    pinned_all().remove(server).unwrap_or_default()
}

/// Hva man kan gjøre med en person i rommet.
#[derive(Default, PartialEq, Debug)]
struct Allowed {
    moderator: bool,
    mute: bool,
    remove: bool,
}

/// Samme regler som serveren håndhever, så vi ikke viser knapper som får nei.
fn allowed(d: &RoomDetails, me: &str, admin: bool, name: &str) -> Allowed {
    let is = |a: &str| a.eq_ignore_ascii_case(name);
    let owner = admin || (!d.owner.is_empty() && d.owner.eq_ignore_ascii_case(me));
    let moderator = d.moderators.iter().any(|m| m.eq_ignore_ascii_case(me));
    if d.owner.is_empty() || is(me) || is(&d.owner) || name == rust_chat::bot::BOT_NAME {
        return Allowed::default();
    }
    let may = owner || (moderator && !d.moderators.iter().any(|m| is(m)));
    Allowed {
        moderator: owner,
        mute: may,
        remove: may,
    }
}

/// Alle vinduet skal vise: medlemmer, moderatorer, dempede og de som er her.
fn people(d: &RoomDetails, here: &[String]) -> Vec<String> {
    let mut all = BTreeMap::new();
    let names = std::iter::once(&d.owner)
        .chain(&d.moderators)
        .chain(&d.members)
        .chain(d.muted.iter().map(|m| &m.name))
        .chain(here);
    for n in names {
        if !n.is_empty() && n != rust_chat::bot::BOT_NAME {
            all.entry(lower(n)).or_insert_with(|| n.clone());
        }
    }
    all.into_values().collect()
}

impl ChatApp {
    /// Åpner vinduet for et rom. Kommandoene gjelder rommet man er i, så vi går
    /// dit først.
    pub(super) fn open_room_window(&mut self, room: &str) {
        if room != self.chat.room {
            self.net.send(format!("/join {room}"));
        }
        self.chat.view = View::Room;
        self.chat.room_details = None;
        self.chat.last_system = None;
        self.net.send("/rominfo");
        self.room_window = Some(RoomWindow::new(room.to_string()));
    }

    pub(super) fn open_code_window(&mut self) {
        self.code_window = Some(CodeWindow::default());
    }

    pub(super) fn toggle_room_pin(&mut self, room: &str) {
        if !self.chat.pinned_rooms.remove(room) {
            self.chat.pinned_rooms.insert(room.to_string());
        }
        let mut all = pinned_all();
        all.insert(self.server.clone(), self.chat.pinned_rooms.clone());
        if let Ok(json) = serde_json::to_string(&all) {
            config::set_setting("festede-rom", &json);
        }
    }

    pub(super) fn room_modals(&mut self, ctx: &egui::Context) {
        self.room_modal(ctx);
        self.code_modal(ctx);
    }

    fn room_modal(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.room_window.take() else {
            return;
        };
        ctx.memory_mut(|m| m.surrender_focus(Id::unique("chat-input")));
        let c = p();
        if w.waiting
            && let Some(text) = self.chat.last_system.take()
        {
            w.status = if text == old_server() {
                "Serveren er for gammel til dette vinduet.".into()
            } else {
                text
            };
            w.waiting = false;
        }
        let details = self
            .chat
            .room_details
            .as_deref()
            .filter(|d| d.room == w.room)
            .cloned();
        if let Some(d) = &details {
            // Tatt ut av rommet, eller gått et annet sted: vinduet gjelder ikke lenger.
            if self.chat.room != w.room {
                return;
            }
            if w.topic.is_none() {
                w.topic = Some(d.topic.clone());
            }
            if d.new_code.is_some() {
                w.code = d.new_code.clone();
            }
        }
        let mut send: Vec<String> = Vec::new();
        let mut close = false;
        // Kommandoer som endrer noe, etterfulgt av et nytt øyeblikksbilde.
        let act = |send: &mut Vec<String>, cmd: String| {
            send.push(cmd);
            send.push("/rominfo".into());
        };
        let height = (ctx.content_rect().height() - 150.0).max(160.0);
        let title = format!("om #{}", w.room);
        let shut = window(ctx, "rom", &title, "esc lukker", 460.0, |ui| {
            let Some(d) = &details else {
                let text = if w.status.is_empty() {
                    "henter …"
                } else {
                    &w.status
                };
                ui.label(RichText::new(text).color(c.dim));
                return;
            };
            let me = self.chat.my_name().to_string();
            let owner = !d.owner.is_empty() && self.chat.owns();
            let moderates = owner || self.chat.moderates();
            egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let kind = match (d.owner.is_empty(), d.private) {
                        (true, _) => "åpent for alle, uten eier".to_string(),
                        (false, true) => format!("privat · eier: {}", d.owner),
                        (false, false) => format!("åpent for alle · eier: {}", d.owner),
                    };
                    ui.label(RichText::new(kind).color(c.dim));
                    if owner {
                        let text = if d.private {
                            "gjør åpent for alle"
                        } else {
                            "gjør privat"
                        };
                        if tbtn(ui, text, false).clicked() {
                            act(&mut send, "/privat".into());
                        }
                    }

                    if owner {
                        // Ledeteksten sier alt «emne», så eieren trenger ingen overskrift.
                        ui.add_space(10.0);
                        let topic = w.topic.get_or_insert_default();
                        let field = prompt(ui, "emne", topic, "hva handler rommet om?", false);
                        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        ui.add_space(4.0);
                        if tbtn(ui, "lagre emnet", *topic != d.topic).clicked() || enter {
                            act(&mut send, format!("/emne {}", topic.trim()));
                        }
                    } else {
                        section(ui, "emne");
                        if d.topic.is_empty() {
                            ui.label(RichText::new("ikke satt").color(c.faint));
                        } else {
                            ui.label(RichText::new(&d.topic).color(c.text));
                        }
                    }

                    section(ui, if d.private { "medlemmer" } else { "folk" });
                    let here: Vec<String> =
                        self.chat.users.iter().map(|u| u.name.clone()).collect();
                    for name in people(d, &here) {
                        let is = |a: &String| a.eq_ignore_ascii_case(&name);
                        let muted = d.muted.iter().find(|m| is(&m.name));
                        let may = allowed(d, &me, self.chat.admin, &name);
                        let moderator = d.moderators.iter().any(is);
                        ui.horizontal_wrapped(|ui| {
                            let present = here.iter().any(is);
                            ui.label(
                                RichText::new(if present { "●" } else { "○" }).color(if present {
                                    c.ok
                                } else {
                                    c.faint
                                }),
                            );
                            ui.label(RichText::new(&name).color(c.text));
                            if is(&d.owner) {
                                ui.label(RichText::new("eier").small().color(c.accent));
                            } else if moderator {
                                ui.label(RichText::new("moderator").small().color(c.accent));
                            }
                            if let Some(m) = muted {
                                let left = format!("dempet {}", short_time(m.minutes));
                                ui.label(RichText::new(left).small().color(c.hot));
                            }
                        });
                        if !(may.moderator || may.mute || may.remove) {
                            continue;
                        }
                        // Gjester har ingen konto: de kan bare tas ut.
                        let guest = self
                            .chat
                            .cards
                            .get(&lower(&name))
                            .is_some_and(|k| !k.registered);
                        ui.horizontal_wrapped(|ui| {
                            ui.add_space(16.0);
                            if may.moderator && !guest {
                                let (text, how) = if moderator {
                                    ("fjern som moderator", " av")
                                } else {
                                    ("gjør til moderator", "")
                                };
                                if tbtn(ui, text, false).clicked() {
                                    act(&mut send, format!("/moderator {name}{how}"));
                                }
                            }
                            if may.mute && !guest {
                                let (text, min) = if muted.is_some() {
                                    ("opphev demping", 0)
                                } else {
                                    ("demp i 10 min", 10)
                                };
                                if tbtn(ui, text, false).clicked() {
                                    act(&mut send, format!("/romstum {name} {min}"));
                                }
                            }
                            if may.remove && tbtn(ui, "ta ut av rommet", false).clicked() {
                                act(&mut send, format!("/fjern {name}"));
                            }
                        });
                    }
                    if owner {
                        ui.add_space(6.0);
                        prompt(ui, "inviter", &mut w.invite, "brukernavn", false);
                        ui.add_space(4.0);
                        let name = w.invite.trim().trim_start_matches('@').to_string();
                        if tbtn(ui, "inviter", false).clicked()
                            && !name.is_empty()
                            && !name.contains(' ')
                        {
                            act(&mut send, format!("/inviter {name}"));
                            w.invite.clear();
                        }
                    }

                    if owner && d.private {
                        section(ui, "invitasjonskoder");
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("varer").color(c.faint));
                            for (i, (text, _)) in LIFETIMES.iter().enumerate() {
                                if tbtn(ui, text, w.lifetime == i).clicked() {
                                    w.lifetime = i;
                                }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("bruk ").color(c.faint));
                            for (i, n) in USES.iter().enumerate() {
                                if tbtn(ui, &n.to_string(), w.uses == i).clicked() {
                                    w.uses = i;
                                }
                            }
                        });
                        if tbtn(ui, "lag kode", false).clicked() {
                            send.push(format!(
                                "/invitasjon ny {} {}",
                                LIFETIMES[w.lifetime].1, USES[w.uses]
                            ));
                        }
                        if let Some(code) = &w.code {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(code).font(mono(16.0)).color(c.accent));
                                if tbtn(ui, "kopier", true).clicked() {
                                    ui.ctx().copy_text(code.clone());
                                    w.status = "Koden er kopiert.".into();
                                }
                            });
                            ui.label(
                                RichText::new(
                                    "Koden vises bare nå. Send den til den du vil ha med.",
                                )
                                .small()
                                .color(c.faint),
                            );
                        }
                        for i in &d.invites {
                            ui.horizontal_wrapped(|ui| {
                                let text = format!(
                                    "nr. {}: {} bruk igjen, {}",
                                    i.id,
                                    i.uses_left,
                                    short_time(i.minutes_left)
                                );
                                ui.label(RichText::new(text).small().color(c.dim));
                                if tbtn(ui, "trekk tilbake", false).clicked() {
                                    send.push(format!("/invitasjon trekk {}", i.id));
                                    w.code = None;
                                }
                            });
                        }
                    }

                    section(ui, "festede meldinger");
                    if d.pinned.is_empty() {
                        ui.label(RichText::new("ingen").color(c.faint));
                    }
                    for event in d.pinned.iter().rev() {
                        let (Some((from, text)), Some(x)) = (event.message(), event.extra()) else {
                            continue;
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&from.name).color(theme::named(&from.color)));
                            ui.label(
                                RichText::new(crate::messages::plain(text, 160)).color(c.text),
                            );
                            if moderates && tbtn(ui, "løsne", false).clicked() {
                                act(&mut send, format!("/fest {}", x.id));
                            }
                        });
                    }

                    if owner {
                        section(ui, "slett rommet");
                        if w.confirm_delete {
                            let text = "Slette rommet og alle meldingene? Det kan ikke angres.";
                            match confirm(ui, text, "slett rommet") {
                                Some(true) => {
                                    send.push("/slettrom".into());
                                    close = true;
                                }
                                Some(false) => w.confirm_delete = false,
                                None => {}
                            }
                        } else if tbtn(ui, "slett rommet …", false).clicked() {
                            w.confirm_delete = true;
                        }
                    }
                });
            if !w.status.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(&w.status).small().color(c.accent));
            }
        });
        if !send.is_empty() {
            self.chat.last_system = None;
            w.waiting = true;
            w.status.clear();
        }
        for line in send {
            self.net.send(line);
        }
        if shut || close {
            self.focus_input = true;
        } else {
            self.room_window = Some(w);
        }
    }

    fn code_modal(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.code_window.take() else {
            return;
        };
        ctx.memory_mut(|m| m.surrender_focus(Id::unique("chat-input")));
        let c = p();
        if let Some(from) = &w.sent_from {
            // Vi ble flyttet til rommet: koden virket.
            if *from != self.chat.room {
                self.chat.view = View::Room;
                self.focus_input = true;
                return;
            }
            if let Some(text) = self.chat.last_system.take() {
                w.status = text;
            }
        }
        let logged_in = self.chat.logged_in.is_some();
        let mut go = false;
        let shut = window(ctx, "kode", "invitasjonskode", "esc lukker", 400.0, |ui| {
            if !logged_in {
                ui.label(RichText::new("Logg inn for å bruke en invitasjonskode.").color(c.dim));
                return;
            }
            let field = prompt(ui, "kode", &mut w.code, "lim inn her", false);
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if w.sent_from.is_none() && w.code.is_empty() {
                field.request_focus();
            }
            ui.add_space(8.0);
            go = tbtn(ui, "bli med", true).clicked() || enter;
            if !w.status.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(&w.status).color(c.hot));
            }
        });
        let code: String = w.code.split_whitespace().take(8).collect();
        if go && !code.is_empty() {
            self.chat.last_system = None;
            w.status.clear();
            w.sent_from = Some(self.chat.room.clone());
            self.net.send(format!("/kode {code}"));
        }
        if shut {
            self.focus_input = true;
        } else {
            self.code_window = Some(w);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_follow_the_rules_of_the_server() {
        let d = RoomDetails {
            owner: "Kari".into(),
            moderators: vec!["Ola".into(), "Liv".into()],
            members: vec!["Per".into()],
            ..Default::default()
        };
        let all = Allowed {
            moderator: true,
            mute: true,
            remove: true,
        };
        let some = Allowed {
            moderator: false,
            mute: true,
            remove: true,
        };
        assert_eq!(allowed(&d, "kari", false, "Ola"), all);
        assert_eq!(allowed(&d, "ola", false, "Per"), some);
        for (me, other) in [
            ("ola", "Kari"),
            ("ola", "Liv"),
            ("per", "Ola"),
            ("kari", "kari"),
        ] {
            assert_eq!(
                allowed(&d, me, false, other),
                Allowed::default(),
                "{me} {other}"
            );
        }
        assert_eq!(people(&d, &["per".into()]), ["Kari", "Liv", "Ola", "Per"]);
    }

    #[test]
    fn pinned_rooms_come_first() {
        let room = |name: &str| RoomInfo {
            name: name.into(),
            ..Default::default()
        };
        let chat = Chat {
            rooms: vec![room("lobby"), room("a"), room("b")],
            pinned_rooms: ["b".to_string()].into(),
            ..Default::default()
        };
        let names: Vec<String> = chat.ordered_rooms().into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["b", "lobby", "a"]);
    }
}

#[cfg(test)]
mod old_server_tests {
    use super::*;

    #[test]
    fn an_old_server_is_explained_only_for_commands_it_lacks() {
        let answer = |c| format!("Ukjent kommando /{c}. Skriv /hjelp for å se kommandoene.");
        assert_eq!(too_old(&answer("rominfo")), Some(old_server()));
        assert!(
            too_old(&answer("kode"))
                .unwrap()
                .contains("for gammel til /kode")
        );
        assert_eq!(too_old(&answer("tullball")), None);
        assert_eq!(too_old("Kari kom inn"), None);
    }
}
