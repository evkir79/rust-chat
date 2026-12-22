//! Utboksen: det man har sendt, men ikke fått bekreftet. Meldingen vises med en
//! gang, sendes på nytt etter et brudd, og blir stående som «ikke sendt» om den
//! ikke kommer fram. Den sendes bare der den ble skrevet, og bare som den som
//! skrev den.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rust_chat::protocol::{Event, RoomInfo};

use super::*;

mod store;

/// Så lenge prøver vi før meldingen regnes som ikke sendt.
pub const GIVE_UP: Duration = Duration::from_secs(30);
/// Så lenge venter vi på svar før linjen sendes en gang til.
const RESEND: Duration = Duration::from_secs(8);
/// En bekreftet melding blir stående så lenge, om den ekte ikke har kommet.
const LINGER: Duration = Duration::from_secs(3);
/// Serveren tar høyst 15 linjer på 5 sekunder og kaster resten. Utboksen holder
/// seg godt under, så det som har hopet seg opp under et brudd, ikke blir borte.
const BURST: usize = 8;
const BURST_WINDOW: Duration = Duration::from_secs(5);

/// Det som vises mens meldingen er på vei.
#[derive(Default)]
pub struct Shown {
    pub text: String,
    /// Navn og tekst i meldingen det svares på.
    pub reply: Option<(String, String)>,
    /// Navnet på vedlegget.
    pub file: Option<String>,
}

pub enum Wire {
    Line(String),
    /// Kryptert melding som venter på nøkkelen til mottakeren.
    Sealed {
        to: String,
        text: String,
        asked: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Sent(Instant),
    Confirmed(Instant),
    Failed(String),
}

pub struct Out {
    pub id: u64,
    server: String,
    /// Kontoen (små bokstaver), `None` for en gjest.
    account: Option<String>,
    /// `#rom` eller `@navn` (små bokstaver).
    pub place: String,
    /// Hvem som eide rommet da meldingen ble skrevet.
    room_owner: String,
    wire: Wire,
    pub shown: Shown,
    pub ts: i64,
    since: Instant,
    /// Har linjen vært sendt?
    tried: bool,
    pub state: State,
    /// Skrevet for å krypteres: skal aldri på disken.
    secret: bool,
}

/// Hvordan det står til akkurat nå.
pub struct Now<'a> {
    pub at: Instant,
    pub server: &'a str,
    /// Kontoen vi er logget inn på (små bokstaver).
    pub account: Option<String>,
    pub connected: bool,
    /// Kan serveren kvittere? `None` til den har svart.
    pub receipts: Option<bool>,
    /// Rommet det er trygt å sende til.
    pub room: Option<&'a str>,
    pub rooms: &'a [RoomInfo],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Send(String),
    /// Ga opp: stedet og hvorfor.
    Failed(String, String),
}

#[derive(Default)]
pub struct Outbox {
    items: Vec<Out>,
    /// Kontoen man sist var logget inn på. Står gjennom brudd, så det man
    /// skriver mens innloggingen gjentas, får riktig eier.
    pub account: Option<String>,
    last_id: u64,
    /// Når de siste linjene ble sendt, se [`BURST`].
    sent: VecDeque<Instant>,
    /// Filen det usendte lagres i. `None`: bare i minnet.
    store: Option<PathBuf>,
    /// Id-ene som ligger i filen nå.
    stored: Vec<u64>,
    /// Det ligger meldinger fra forrige gang her, som vi ikke har sagt fra om.
    restored: bool,
}

fn owner_of<'a>(rooms: &'a [RoomInfo], place: &str) -> Option<&'a str> {
    let name = place.strip_prefix('#')?;
    rooms.iter().find(|r| r.name == name).map(|r| &*r.owner)
}

impl Outbox {
    pub fn push(
        &mut self,
        server: &str,
        place: String,
        wire: Wire,
        shown: Shown,
        rooms: &[RoomInfo],
    ) {
        let micros = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.as_micros() as u64);
        self.last_id = micros.max(self.last_id + 1);
        self.items.push(Out {
            id: self.last_id,
            server: server.into(),
            account: self.account.clone(),
            secret: matches!(wire, Wire::Sealed { .. }),
            room_owner: owner_of(rooms, &place).unwrap_or_default().into(),
            place,
            wire,
            shown,
            ts: chrono::Local::now().timestamp(),
            since: Instant::now(),
            tried: false,
            state: State::Waiting,
        });
    }

    /// Legger inn en melding i en bestemt tilstand, for skjermbilder.
    pub(super) fn stage(
        &mut self,
        server: &str,
        place: String,
        shown: Shown,
        rooms: &[RoomInfo],
        state: State,
    ) {
        self.push(server, place, Wire::Line(String::new()), shown, rooms);
        if let Some(o) = self.items.last_mut() {
            o.state = state;
        }
    }

    /// Det denne brukeren har liggende på denne serveren.
    pub fn mine<'a>(&'a self, server: &'a str) -> impl Iterator<Item = &'a Out> {
        self.items
            .iter()
            .filter(move |o| o.server == server && o.account == self.account)
    }

    /// Noe skjer av seg selv senere, så vinduet må våkne.
    pub fn busy(&self) -> bool {
        self.items
            .iter()
            .any(|o| !matches!(o.state, State::Failed(_)))
    }

    /// Sender det som kan sendes, og gir opp det som har ventet for lenge.
    pub fn tick(
        &mut self,
        now: &Now,
        mut seal: impl FnMut(&str, &str) -> Option<String>,
    ) -> Vec<Step> {
        let age = |since: Instant| now.at.saturating_duration_since(since);
        self.items
            .retain(|o| !matches!(o.state, State::Confirmed(t) if age(t) >= LINGER));
        let mut steps = Vec::new();
        let mut sent_plain = Vec::new();
        let current = &self.account;
        for o in &mut self.items {
            if !matches!(o.state, State::Waiting | State::Sent(_)) {
                continue;
            }
            if age(o.since) >= GIVE_UP {
                let why = if now.connected {
                    "Fikk ikke svar fra serveren."
                } else {
                    "Ingen forbindelse."
                };
                o.state = State::Failed(why.into());
                // En annens melding skal det ikke sies noe om.
                if o.account == *current && o.server == now.server {
                    steps.push(Step::Failed(o.place.clone(), why.into()));
                }
                continue;
            }
            if matches!(o.state, State::Sent(t) if age(t) >= RESEND) {
                o.state = State::Waiting;
            }
            let Some(receipts) = now.receipts else {
                continue;
            };
            if o.state != State::Waiting
                || !now.connected
                || o.server != now.server
                || o.account != now.account
            {
                continue;
            }
            if let Some(room) = o.place.strip_prefix('#') {
                if now.room != Some(room) {
                    continue;
                }
                // Et rom med eier som er borte og laget på nytt, er ikke samme rom.
                match owner_of(now.rooms, &o.place) {
                    _ if o.room_owner.is_empty() => {}
                    None => continue,
                    Some(owner) if owner.eq_ignore_ascii_case(&o.room_owner) => {}
                    Some(_) => {
                        let why = format!("#{room} er slettet eller har fått ny eier.");
                        o.state = State::Failed(why.clone());
                        steps.push(Step::Failed(o.place.clone(), why));
                        continue;
                    }
                }
            }
            if let Wire::Sealed { to, text, asked } = &mut o.wire {
                match seal(to, text) {
                    Some(line) => o.wire = Wire::Line(line),
                    None => {
                        if !std::mem::replace(asked, true) {
                            steps.push(Step::Send(format!("/pubkey {to}")));
                        }
                        continue;
                    }
                }
            }
            let Wire::Line(line) = &o.wire else { continue };
            // De senere må vente like lenge, så rekkefølgen holdes.
            while self.sent.front().is_some_and(|t| age(*t) >= BURST_WINDOW) {
                self.sent.pop_front();
            }
            if self.sent.len() >= BURST && (receipts || !o.tried) {
                continue;
            }
            if receipts {
                steps.push(Step::Send(format!(
                    "/kvittering {} {} {line}",
                    o.id, o.place
                )));
                o.state = State::Sent(now.at);
                o.tried = true;
                self.sent.push_back(now.at);
            } else if o.tried {
                let why = "Det er ukjent om den kom fram.";
                o.state = State::Failed(why.into());
                steps.push(Step::Failed(o.place.clone(), why.into()));
            } else {
                // En eldre server kvitterer ikke: send som før.
                steps.push(Step::Send(line.clone()));
                sent_plain.push(o.id);
                self.sent.push_back(now.at);
            }
        }
        self.items.retain(|o| !sent_plain.contains(&o.id));
        steps
    }

    pub fn disconnected(&mut self) {
        // Grensen gjelder per tilkobling.
        self.sent.clear();
        for o in &mut self.items {
            if let Wire::Sealed { asked, .. } = &mut o.wire {
                *asked = false;
            }
            if !matches!(o.state, State::Waiting | State::Sent(_)) {
                continue;
            }
            // En gjest er en ny bruker etterpå, så serveren kan ikke se at den
            // har fått meldingen før.
            o.state = if o.account.is_none() && o.tried {
                State::Failed("Forbindelsen falt. Det er ukjent om den kom fram.".into())
            } else {
                State::Waiting
            };
        }
    }

    /// Meldingen har kommet tilbake fra serveren.
    pub fn delivered(&mut self, id: u64) {
        if id != 0 {
            self.items.retain(|o| o.id != id);
        }
    }

    /// Kvitteringen. Gir stedet hvis meldingen ikke ble sendt.
    pub fn receipt(&mut self, id: u64, error: Option<&str>, at: Instant) -> Option<String> {
        let o = self.items.iter_mut().find(|o| o.id == id)?;
        match error {
            Some(why) => {
                o.state = State::Failed(why.into());
                Some(o.place.clone())
            }
            None => {
                // `/me` kommer tilbake uten merkelapp, så den fjernes med en gang.
                if o.shown.text.starts_with("/me ") {
                    self.delivered(id);
                } else {
                    o.state = State::Confirmed(at);
                }
                None
            }
        }
    }

    /// Man er satt ut av rommet, eller det er borte.
    pub fn fail_room(&mut self, room: &str, why: &str) -> bool {
        let place = format!("#{room}");
        let mut any = false;
        for o in &mut self.items {
            if o.account == self.account
                && o.place == place
                && matches!(o.state, State::Waiting | State::Sent(_))
            {
                o.state = State::Failed(why.into());
                any = true;
            }
        }
        any
    }

    pub fn retry(&mut self, id: u64, rooms: &[RoomInfo]) {
        if let Some(o) = self.items.iter_mut().find(|o| o.id == id) {
            o.since = Instant::now();
            o.state = State::Waiting;
            if let Some(owner) = owner_of(rooms, &o.place) {
                o.room_owner = owner.into();
            }
            if let Wire::Sealed { asked, .. } = &mut o.wire {
                *asked = false;
            }
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|o| o.id != id);
    }
}

impl ChatApp {
    /// Sender en melding til `place` gjennom utboksen.
    pub(super) fn post(&mut self, place: String, wire: Wire, shown: Shown) {
        self.outbox
            .push(&self.server, place, wire, shown, &self.chat.rooms);
        self.social.to_bottom = true;
        // Med en gang, så linjen går foran et rombytte rett etterpå.
        self.flush_outbox();
    }

    pub(super) fn flush_outbox(&mut self) {
        if self.outbox.busy() {
            self.run_outbox();
        }
        self.outbox.save();
    }

    fn run_outbox(&mut self) {
        // `seal` trenger hele chatten, så det tick ellers leser, kopieres ut.
        let room = self.room_ready().then(|| self.chat.room.clone());
        let rooms = self.chat.rooms.clone();
        let now = Now {
            at: Instant::now(),
            server: &self.server,
            account: self.chat.logged_in.as_deref().map(lower),
            connected: self.connected,
            receipts: self.chat.receipts,
            room: room.as_deref(),
            rooms: &rooms,
        };
        let chat = &mut self.chat;
        let steps = self.outbox.tick(&now, |to, text| chat.seal(to, text));
        for step in steps {
            match step {
                Step::Send(line) => self.net.send(line),
                Step::Failed(place, why) => self.not_sent(&place, &why),
            }
        }
    }

    /// Står meldingen et annet sted enn der man er, må det sies her.
    fn not_sent(&mut self, place: &str, why: &str) {
        sound::play(Sound::Error);
        if self.chat.place(&self.chat.view) != place {
            self.chat.system(format!(
                "Ikke sendt til {place}: {why} Det du skrev er tatt vare på."
            ));
        }
    }

    /// Kvitteringer, og egne meldinger som kommer tilbake. Sant hvis hendelsen
    /// er ferdig behandlet.
    pub(super) fn take_receipt(&mut self, event: &Event) -> bool {
        let messages = |events: &[Event]| {
            let ids = events.iter().filter_map(|e| e.extra()).map(|x| x.nonce);
            ids.collect::<Vec<_>>()
        };
        match event {
            Event::Receipts => self.chat.receipts = Some(true),
            // En eldre server kjenner ikke kommandoen.
            Event::System { text, .. } if text.starts_with("Ukjent kommando /kvittering") => {
                self.chat.receipts = Some(false);
            }
            Event::Receipt { id, error } => {
                let at = Instant::now();
                if let Some(place) = self.outbox.receipt(*id, error.as_deref(), at) {
                    self.not_sent(&place, error.as_deref().unwrap_or_default());
                }
            }
            Event::LoggedIn { name, .. } => {
                self.outbox.account = Some(lower(name));
                return false;
            }
            Event::LoggedOut => {
                self.outbox.account = None;
                return false;
            }
            Event::History { events } | Event::Older { events, .. } | Event::Dms { events, .. } => {
                for id in messages(events) {
                    self.outbox.delivered(id);
                }
                return false;
            }
            other => {
                if let Some(x) = other.extra() {
                    self.outbox.delivered(x.nonce);
                }
                return false;
            }
        }
        true
    }

    /// Meldingene som er på vei eller ikke kom fram, nederst i loggen.
    pub(super) fn outbox_rows(&mut self, ui: &mut egui::Ui, view: &View) {
        let here = self.chat.place(view);
        let rooms = &self.chat.rooms;
        // Er rommet borte, vises det man ikke fikk sendt der man er nå.
        let gone = |o: &Out| {
            *view == View::Room
                && !rooms.is_empty()
                && matches!(o.state, State::Failed(_))
                && o.place.starts_with('#')
                && owner_of(rooms, &o.place).is_none()
        };
        let rows: Vec<messages::Outgoing> = self
            .outbox
            .mine(&self.server)
            .filter(|o| o.place == here || gone(o))
            .map(|o| messages::Outgoing {
                id: o.id,
                ts: o.ts,
                shown: &o.shown,
                failed: match &o.state {
                    State::Failed(why) => Some(why.as_str()),
                    _ => None,
                },
                confirmed: matches!(o.state, State::Confirmed(_)),
                elsewhere: (o.place != here).then_some(o.place.as_str()),
                encrypted: o.secret,
            })
            .collect();
        if rows.is_empty() {
            return;
        }
        let msgs = match view {
            View::Dm(peer) => self.chat.dms.get(peer).map_or(&[][..], Vec::as_slice),
            _ => &self.chat.messages,
        };
        let Some(click) = messages::outgoing(ui, &self.chat, msgs.last(), &rows) else {
            return;
        };
        match click {
            (id, messages::OutClick::Retry) => {
                self.outbox.retry(id, &self.chat.rooms);
                self.flush_outbox();
            }
            (id, messages::OutClick::Remove) => self.outbox.remove(id),
            (_, messages::OutClick::Copy(text)) => ui
                .ctx()
                .copy_text(text.replace(rust_chat::protocol::NEWLINE, "\n")),
        }
        self.focus_input = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now<'a>(at: Instant, receipts: Option<bool>, room: Option<&'a str>) -> Now<'a> {
        Now {
            at,
            server: "s",
            account: Some("even".into()),
            connected: true,
            receipts,
            room,
            rooms: &[],
        }
    }

    fn boxed(place: &str, text: &str) -> Outbox {
        let mut b = Outbox {
            account: Some("even".into()),
            ..Default::default()
        };
        let shown = Shown {
            text: text.into(),
            ..Default::default()
        };
        b.push("s", place.into(), Wire::Line(text.into()), shown, &[]);
        b
    }

    #[test]
    fn a_pile_is_sent_no_faster_than_the_server_takes_it() {
        for receipts in [false, true] {
            let mut b = boxed("@kari", "/msg kari 0");
            for n in 1..20 {
                let line = Wire::Line(format!("/msg kari {n}"));
                b.push("s", "@kari".into(), line, Shown::default(), &[]);
            }
            let t = Instant::now();
            let tick = |b: &mut Outbox, at| b.tick(&now(at, Some(receipts), None), |_, _| None);
            let first = tick(&mut b, t);
            assert_eq!(first.len(), BURST);
            assert!(tick(&mut b, t + BURST_WINDOW / 2).is_empty());
            if !receipts {
                let next = tick(&mut b, t + BURST_WINDOW);
                assert_eq!(next[0], Step::Send(format!("/msg kari {BURST}")));
                assert_eq!(b.mine("s").count(), 20 - 2 * BURST);
            }
        }
    }

    #[test]
    fn waits_for_the_right_place_and_gives_up() {
        let mut b = boxed("#lobby", "hei");
        let t = Instant::now();
        let id = b.items[0].id;
        assert!(b.tick(&now(t, None, Some("lobby")), |_, _| None).is_empty());
        assert!(
            b.tick(&now(t, Some(true), Some("annet")), |_, _| None)
                .is_empty()
        );
        let other = Now {
            account: Some("nora".into()),
            ..now(t, Some(true), Some("lobby"))
        };
        assert!(b.tick(&other, |_, _| None).is_empty());
        let line = Step::Send(format!("/kvittering {id} #lobby hei"));
        let steps = b.tick(&now(t, Some(true), Some("lobby")), |_, _| None);
        assert_eq!(steps, [line]);
        assert!(
            b.tick(&now(t, Some(true), Some("lobby")), |_, _| None)
                .is_empty()
        );
        assert_eq!(
            b.tick(&now(t + RESEND, Some(true), Some("lobby")), |_, _| None)
                .len(),
            1
        );
        let late = b.tick(&now(t + GIVE_UP, Some(true), Some("lobby")), |_, _| None);
        assert!(matches!(late[..], [Step::Failed(..)]));
        assert!(!b.busy());
    }

    #[test]
    fn an_old_server_gets_the_line_as_before_but_never_twice() {
        let mut b = boxed("@kari", "/msg kari hei");
        let t = Instant::now();
        let steps = b.tick(&now(t, Some(false), None), |_, _| None);
        assert_eq!(steps, [Step::Send("/msg kari hei".into())]);
        assert_eq!(b.mine("s").count(), 0);

        let mut b = boxed("@kari", "/msg kari hei");
        b.tick(&now(t, Some(true), None), |_, _| None);
        b.disconnected();
        let steps = b.tick(&now(t, Some(false), None), |_, _| None);
        assert!(matches!(steps[..], [Step::Failed(..)]));
    }
}
