//! Systemvarsler, og appen i bakgrunnen.

use super::outbox::{Shown, Wire};
use super::*;

impl ChatApp {
    pub(super) fn show_note(&self, note: &varsel::Note) {
        let show = match config::setting("varsler").as_deref() {
            Some("av") => false,
            Some("alle") => true,
            _ => note.personal,
        };
        if show && (self.shot.is_none() || std::env::var_os("RUST_CHAT_VARSEL_TEST").is_some()) {
            varsel::show(note);
        }
    }

    /// Svar skrevet rett i et varsel, og klikk på det.
    pub(super) fn answer_notes(&mut self, ctx: &egui::Context) {
        use varsel::About;
        for a in varsel::answers() {
            let Some(text) = a.reply else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                match a.about {
                    About::Dm { name, .. } => self.open_dm(&name),
                    About::Room { room, .. } => {
                        self.join_room(&room);
                        self.chat.view = View::Room;
                    }
                    About::Friends => self.chat.view = View::Friends,
                }
                continue;
            };
            let text = text
                .trim()
                .replace('\n', &rust_chat::protocol::NEWLINE.to_string());
            if text.is_empty() {
                continue;
            }
            if !self.connected || self.chat.me.is_none() {
                // Si fra der brukeren ser det, så svaret ikke bare forsvinner.
                varsel::show(&varsel::Note {
                    title: "Svaret ble ikke sendt".into(),
                    body: format!("Ingen forbindelse: {text}"),
                    about: a.about,
                    personal: true,
                });
                continue;
            }
            let shown = Shown {
                text: text.clone(),
                ..Default::default()
            };
            match a.about {
                About::Dm { name, .. } => {
                    let line = format!("/msg {name} {text}");
                    self.post(format!("@{}", lower(&name)), Wire::Line(line), shown);
                }
                About::Room { room, id } => {
                    self.join_room(&room);
                    let line = reply_line(id, text);
                    self.post(format!("#{}", lower(&room)), Wire::Line(line), shown);
                }
                About::Friends => {}
            }
        }
    }

    /// Lukker man vinduet mens man er innlogget, lever appen videre og gir varsler.
    /// Cmd+Q og /avslutt avslutter den.
    pub(super) fn keep_running(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && !self.quitting
            && self.screen == Screen::Main
            && varsel::hide_app()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
    }
}

/// Ser brukeren på vinduet nå?
pub(super) fn in_use(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let v = i.viewport();
        i.focused
            && v.focused != Some(false)
            && v.minimized != Some(true)
            && v.visible() != Some(false)
    })
}

/// Linjen for et svar fra et varsel i et rom. `/me` og bilder har ingen id å
/// svare på (0, eller bare hele sekunder i varselet fra et annet rom), så der
/// sendes teksten som den er i stedet for å gå tapt.
fn reply_line(id: u64, text: String) -> String {
    // Tekst med skråstrek først ville blitt kjørt som en kommando.
    if id.is_multiple_of(1_000_000) && !text.starts_with('/') {
        text
    } else {
        format!("/svar {id} {text}")
    }
}

#[cfg(test)]
mod tests {
    use super::reply_line;

    #[test]
    fn a_reply_to_something_without_an_id_is_still_sent() {
        assert_eq!(reply_line(0, "hei".into()), "hei");
        assert_eq!(reply_line(7_000_000, "hei".into()), "hei");
        assert_eq!(reply_line(7_000_001, "hei".into()), "/svar 7000001 hei");
        assert_eq!(reply_line(0, "/slettrom".into()), "/svar 0 /slettrom");
    }
}
