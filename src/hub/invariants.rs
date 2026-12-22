//! Tilfeldige handlinger fra flere brukere, med fast frø. Etter hvert steg
//! sjekkes reglene som alltid skal gjelde for tilgang, demping og opprydding.

use std::collections::BTreeMap;

use super::*;

const ROOMS: [&str; 3] = [LOBBY, "hytta", "stua"];
const ACCOUNTS: [&str; 4] = ["adm", "kari", "ola", "per"];
const SLOTS: usize = 6;

/// Liten og forutsigbar tilfeldighet (xorshift), så en feil kan kjøres igjen.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// En klient slik økta i `session.rs` holder den.
struct Sim {
    client: Client,
    ears: Option<MediaListener>,
    eyes: Option<(u64, MediaListener)>,
    /// Siste talelista per rom og siste delingsliste klienten har fått.
    voice: BTreeMap<String, usize>,
    screens: Option<usize>,
}

impl Sim {
    fn new(mut client: Client, stays: bool) -> Self {
        client.input("/uleste");
        if stays {
            client.input("/talefast");
        }
        let mut sim = Self {
            client,
            ears: None,
            eyes: None,
            voice: BTreeMap::new(),
            screens: None,
        };
        for e in sim.client.room_snapshot() {
            sim.note(&e);
        }
        sim
    }

    fn sync(&mut self) {
        self.client.sync_voice(&mut self.ears);
        let now = self.client.watching();
        if now != self.eyes.as_ref().map(|(id, _)| *id) {
            self.eyes = now.map(|id| (id, self.client.screen_listener(id)));
        }
    }

    fn note(&mut self, event: &Event) {
        match event {
            Event::Voice { room, members } => {
                self.voice.insert(room.clone(), members.len());
            }
            Event::Screens { sharers } => self.screens = Some(sharers.len()),
            // Utlogging av kontoen lager en ny venneliste: ingenting å huske.
            _ => {}
        }
    }
}

struct World {
    hub: Hub,
    tokens: Vec<String>,
    slots: Vec<Sim>,
    /// Utkastede økter som ikke har rukket å lukke seg ennå.
    ghosts: Vec<Sim>,
    dice: Dice,
    log: Vec<String>,
}

impl World {
    fn new(seed: u64) -> Self {
        let hub = Hub::new().with_admins(&["adm".to_string()]);
        let tokens = ACCOUNTS
            .iter()
            .map(|n| hub.lock().accounts.register(n, "-".into(), "rød"))
            .collect();
        let mut world = Self {
            hub,
            tokens,
            slots: Vec::new(),
            ghosts: Vec::new(),
            dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            log: Vec::new(),
        };
        for i in 0..SLOTS {
            let sim = world.connect(i);
            world.slots.push(sim);
        }
        world
    }

    fn connect(&mut self, slot: usize) -> Sim {
        let mut client = self.hub.join();
        if slot < ACCOUNTS.len() {
            client.input(&format!("/token {}", self.tokens[slot]));
        }
        let stays = self.dice.below(4) > 0;
        Sim::new(client, stays)
    }

    /// Har `account` lov til å vite noe om rommet akkurat nå?
    fn allowed(&self, account: Option<&str>) -> [bool; 3] {
        let st = self.hub.lock();
        ROOMS.map(|r| st.shared.may_enter(r, account))
    }

    /// En tilfeldig handling. Tallet foran er hvor ofte den velges.
    fn command(&mut self, kicked: bool) -> String {
        const ACTIONS: [(usize, &str); 40] = [
            // Det en utkastet økt kan rekke å sende står først.
            (6, "SAY"),
            (10, "VOICE"),
            (8, "TILE"),
            (2, "/me TAG"),
            (8, "/skjerm"),
            (8, "/tale"),
            (2, "/pixel XY 1"),
            (1, "/typing"),
            (14, "/join ROOM"),
            (1, "/tale av"),
            (1, "/skjerm av"),
            (10, "SE"),
            (2, "/emne TAG"),
            (3, "/privat"),
            (3, "/inviter NAME"),
            (3, "/invitasjon ny 1 2"),
            (3, "KODE"),
            (2, "/moderator NAME"),
            (1, "/moderator NAME av"),
            (3, "/romstum NAME MIN"),
            (3, "/fjern NAME"),
            (1, "/slettrom"),
            (1, "/loggut"),
            (6, "TOKEN"),
            (1, "DROP"),
            (1, "/stum NAME 5"),
            (2, "/opphev NAME"),
            (1, "/kast NAME"),
            (1, "/ttt NAME"),
            (2, "/ttt NUM"),
            (1, "/ttt slutt"),
            (1, "/tøm"),
            (1, "/rominfo"),
            (1, "/uleste"),
            (1, "/talefast"),
            (1, "/søk ~"),
            (1, "/eldre 18446744073709551615"),
            (1, "/festet"),
            (1, "/liste"),
            (1, "/rom"),
        ];
        let d = &mut self.dice;
        let usable = if kicked { 8 } else { ACTIONS.len() };
        let total = ACTIONS[..usable].iter().map(|a| a.0).sum();
        let mut pick = d.below(total);
        let mut action = "";
        for (weight, what) in &ACTIONS[..usable] {
            if pick < *weight {
                action = what;
                break;
            }
            pick -= weight;
        }
        let name = if d.below(5) == 0 {
            format!("gjest-{}", 1 + d.below(12))
        } else {
            ACCOUNTS[d.below(4)].to_string()
        };
        action
            .replace("NAME", &name)
            .replace("ROOM", ROOMS[d.below(3)])
            .replace("MIN", &(d.below(2) * 5).to_string())
            .replace("XY", &format!("{} {}", d.below(9), d.below(9)))
            .replace("NUM", &(1 + d.below(9)).to_string())
    }

    /// Ett steg. Gir en beskrivelse av den første regelen som ble brutt.
    fn step(&mut self, codes: &mut Vec<String>) -> Result<(), String> {
        let ghost = !self.ghosts.is_empty() && self.dice.below(6) == 0;
        let at = self
            .dice
            .below(if ghost { self.ghosts.len() } else { SLOTS });
        let mut command = self.command(ghost);
        let sim = if ghost {
            &self.ghosts[at]
        } else {
            &self.slots[at]
        };
        let (me, account, last, room) = (
            sim.client.id,
            sim.client.account.clone(),
            sim.client.last_account.clone(),
            sim.client.room.clone(),
        );
        let seat = sim.client.seat().map(|s| s.room.clone());
        let k = ROOMS.iter().position(|r| *r == room).unwrap_or(0);
        let tag = format!("~{k}~");
        command = match command.as_str() {
            "SAY" => format!("hei {tag}"),
            "TOKEN" => format!("/token {}", self.tokens[self.dice.below(4)]),
            "SE" => {
                // Helst en som faktisk deler der man står.
                let st = self.hub.lock();
                let name = st
                    .sharers_in(&room)
                    .first()
                    .map_or_else(|| "kari".to_string(), |s| s.name.clone());
                format!("/skjerm se {name}")
            }
            "KODE" if !codes.is_empty() => {
                format!("/kode {}", codes[self.dice.below(codes.len())])
            }
            c => c.replace("TAG", &tag),
        };
        self.log.push(format!(
            "{}{at} id={me} {account:?} #{room} tale={seat:?}: {command}",
            if ghost { "spøkelse " } else { "" }
        ));

        // Hva den som handler har lov til, før steget.
        let target = if command == "VOICE" {
            seat.clone().unwrap_or_else(|| room.clone())
        } else {
            room.clone()
        };
        let (owns, moderates, muted, meta_before, room_before) = {
            let st = self.hub.lock();
            let meta = st.shared.rooms.get(&room);
            let me_ = account.as_deref();
            let owns = me_.is_some_and(|a| st.is_admin(a) || meta.is_some_and(|m| m.owner == a));
            let moderates =
                owns || me_.is_some_and(|a| meta.is_some_and(|m| m.moderators.contains(a)));
            let muted = last.as_deref().is_some_and(|a| {
                st.accounts.get(a).is_some_and(|x| x.muted_until > now())
                    || st
                        .shared
                        .rooms
                        .get(&target)
                        .is_some_and(|m| m.muted.get(a).is_some_and(|u| *u > now()))
            });
            let room_state = st
                .rooms
                .get(&target)
                .map(|r| (r.history.len(), format!("{:?}", r.game), r.canvas.clone()));
            (
                owns,
                moderates,
                muted,
                serde_json::to_string(&st.shared.rooms).unwrap(),
                room_state,
            )
        };
        let before: Vec<[bool; 3]> = self
            .slots
            .iter()
            .map(|s| self.allowed(s.client.account.as_deref()))
            .collect();

        // Selve handlingen.
        let mut replies = Vec::new();
        if command == "DROP" {
            let fresh = self.connect(at);
            drop(std::mem::replace(&mut self.slots[at], fresh));
            let st = self.hub.lock();
            if st.users.contains_key(&me) || st.users.values().any(|u| u.watching == Some(me)) {
                return Err("noe ligger igjen etter frakobling".into());
            }
        } else {
            let sim = if ghost {
                &mut self.ghosts[at]
            } else {
                &mut self.slots[at]
            };
            match command.as_str() {
                "VOICE" => sim.client.voice_frame(&format!("~{}~", {
                    ROOMS.iter().position(|r| *r == target).unwrap_or(0)
                })),
                "TILE" => sim.client.screen_tile(&format!("{} 100 0 0 AAAA", 100 + k)),
                c => replies = sim.client.input(c),
            }
            sim.sync();
        }
        for e in &replies {
            if let Event::RoomDetails(d) = e
                && let Some(code) = &d.new_code
            {
                codes.push(code.clone());
            }
        }

        // Ingen uten rett får gjort noe.
        let meta_after = serde_json::to_string(&self.hub.lock().shared.rooms).unwrap();
        let word = command.split(' ').next().unwrap_or("");
        let owner_only = [
            "/emne",
            "/privat",
            "/inviter",
            "/moderator",
            "/invitasjon",
            "/slettrom",
        ];
        if owner_only.contains(&word) && !owns && meta_before != meta_after {
            return Err("romstyring uten å eie rommet".into());
        }
        if ["/romstum", "/fjern"].contains(&word) && !moderates && meta_before != meta_after {
            return Err("moderering uten å være moderator".into());
        }
        // Den dempede får ikke endret noe andre ser i rommet.
        let content =
            !command.starts_with('/') || ["/me", "/pixel", "/ttt", "/tøm"].contains(&word);
        if muted && content && !["VOICE", "TILE", "DROP"].contains(&command.as_str()) {
            let st = self.hub.lock();
            let after = st
                .rooms
                .get(&target)
                .map(|r| (r.history.len(), format!("{:?}", r.game), r.canvas.clone()));
            if after != room_before {
                return Err("dempet bruker endret rommet".into());
            }
        }

        // Hva som faktisk kom fram.
        let silent = muted || ghost;
        let after: Vec<[bool; 3]> = self
            .slots
            .iter()
            .map(|s| self.allowed(s.client.account.as_deref()))
            .collect();
        let shapes = command == "VOICE" || command == "TILE" || !command.starts_with('/');
        let mut kicked = Vec::new();
        for i in 0..SLOTS {
            let sim = &mut self.slots[i];
            // Svarene til den som handlet teller for listene den ser.
            if i == at && !ghost && command != "DROP" {
                replies.iter().for_each(|e| sim.note(e));
            }
            let ok: [bool; 3] = std::array::from_fn(|r| {
                after[i][r] || (!shapes && command != "DROP" && before[i][r])
            });
            let mut got = Vec::new();
            while let Some((own, e)) = sim.client.try_recv() {
                let end = matches!(e, Event::Kicked { .. });
                got.push((own, e));
                if end {
                    kicked.push(i);
                    break;
                }
            }
            sim.sync();
            let eyes = sim.eyes.as_mut().map(|(_, l)| l);
            for l in sim.ears.as_mut().into_iter().chain(eyes) {
                while let Some(e) = l.try_recv() {
                    if l.live.as_ref().is_none_or(|x| x.load(Ordering::Relaxed)) {
                        got.push((false, e));
                    }
                }
            }
            for (own, e) in got {
                sim.note(&e);
                check_access(&e, &ok).map_err(|why| format!("klient {i}: {why}: {e:?}"))?;
                let spoken = matches!(
                    e,
                    Event::Chat { .. }
                        | Event::Action { .. }
                        | Event::Audio { .. }
                        | Event::Screen { .. }
                        | Event::Typing { .. }
                        | Event::Pixel { .. }
                        | Event::Image { .. }
                        | Event::Activity { .. }
                );
                if silent && spoken && !own && command != "DROP" {
                    return Err(format!(
                        "klient {i} fikk {e:?} fra en dempet eller utkastet"
                    ));
                }
            }
        }
        self.check_structure()?;
        self.check_lists(&kicked)?;
        for i in kicked {
            let fresh = self.connect(i);
            let old = std::mem::replace(&mut self.slots[i], fresh);
            if self.dice.below(2) == 0 {
                self.ghosts.push(old);
                if self.ghosts.len() > 3 {
                    self.ghosts.remove(0);
                }
            }
        }
        // Nye tilkoblinger lager hendelser; tøm før neste steg.
        for sim in &mut self.slots {
            while let Some((_, e)) = sim.client.try_recv() {
                sim.note(&e);
            }
        }
        Ok(())
    }

    fn check_structure(&self) -> Result<(), String> {
        let st = self.hub.lock();
        for (id, u) in &st.users {
            let account = u.account.as_deref();
            if u.kicked.is_some() && (u.voice.is_some() || u.sharing || u.watching.is_some()) {
                return Err(format!("utkastet {id} har fortsatt tale eller skjerm"));
            }
            if let Some(s) = &u.voice {
                if !s.live() || !st.rooms.contains_key(&s.room) {
                    return Err(format!("{id} har et dødt sete i #{}", s.room));
                }
                if !st.shared.may_enter(&s.room, account) {
                    return Err(format!("{id} har sete i #{} uten tilgang", s.room));
                }
            }
            if u.sharing {
                let muted = account.is_some_and(|a| {
                    st.accounts.get(a).is_some_and(|x| x.muted_until > now())
                        || st
                            .shared
                            .rooms
                            .get(&u.room)
                            .is_some_and(|m| m.muted.get(a).is_some_and(|t| *t > now()))
                });
                if account.is_none() || muted {
                    return Err(format!("{id} deler skjerm uten lov"));
                }
            }
            if let Some(w) = u.watching
                && !st
                    .users
                    .get(&w)
                    .is_some_and(|s| s.sharing && s.room == u.room)
            {
                return Err(format!("{id} ser på en deling som ikke finnes her"));
            }
        }
        for sim in self.slots.iter().chain(&self.ghosts) {
            let seat = st.users.get(&sim.client.id).map(|u| u.voice.is_some());
            if seat != Some(sim.client.in_voice()) {
                return Err(format!("{} og serveren er uenige om talen", sim.client.id));
            }
        }
        if st.users.len() != SLOTS + self.ghosts.len() {
            return Err("brukere ligger igjen".into());
        }
        Ok(())
    }

    /// Listene klientene har fått skal stemme med dem som faktisk er der.
    fn check_lists(&self, kicked: &[usize]) -> Result<(), String> {
        let st = self.hub.lock();
        for (i, sim) in self.slots.iter().enumerate() {
            if kicked.contains(&i) {
                continue;
            }
            let room = &sim.client.room;
            let seat = sim.client.seat().map(|s| s.room.clone());
            for r in [Some(room.clone()), seat].into_iter().flatten() {
                if !st.rooms.contains_key(&r) {
                    continue;
                }
                let real = st.voice_in(&r).len();
                if sim.voice.get(&r).copied().unwrap_or(0) != real {
                    return Err(format!(
                        "klient {i} tror {:?} er i talen i #{r}, det er {real}",
                        sim.voice.get(&r)
                    ));
                }
            }
            let real = st.sharers_in(room).len();
            if sim.screens.unwrap_or(0) != real {
                return Err(format!(
                    "klient {i} tror {:?} deler i #{room}, det er {real}",
                    sim.screens
                ));
            }
        }
        Ok(())
    }
}

/// Ingenting fra et rom man ikke slipper inn i.
fn check_access(event: &Event, ok: &[bool; 3]) -> Result<(), &'static str> {
    let room = |name: &str| ROOMS.iter().position(|r| *r == name).is_none_or(|i| ok[i]);
    let fine = match event {
        Event::Activity { room: r, .. } => room(r),
        Event::Voice { room: r, members } => members.is_empty() || room(r),
        Event::VoiceEnded { .. } | Event::Kicked { .. } => true,
        Event::RoomDetails(d) => room(&d.room),
        Event::Rooms { rooms } => rooms.iter().all(|r| !r.private || room(&r.name)),
        Event::Screen { w, .. } => ok[usize::from(*w - 100)],
        e => {
            let json = serde_json::to_string(e).unwrap_or_default();
            (0..ROOMS.len()).all(|i| ok[i] || !json.contains(&format!("~{i}~")))
        }
    };
    if fine { Ok(()) } else { Err("lekkasje") }
}

fn run(seed: u64, steps: usize) -> Result<(), String> {
    let mut world = World::new(seed);
    let mut codes = Vec::new();
    for step in 0..steps {
        if let Err(why) = world.step(&mut codes) {
            let from = world.log.len().saturating_sub(12);
            return Err(format!(
                "frø {seed}, steg {step}: {why}\n{}",
                world.log[from..].join("\n")
            ));
        }
    }
    Ok(())
}

#[test]
fn random_actions_keep_the_rules() {
    for seed in 1..=40 {
        if let Err(e) = run(seed, 1500) {
            panic!("{e}");
        }
    }
}

/// Mange på en gang: den siste lista som går ut skal alltid være riktig.
#[test]
fn lists_end_up_right_when_many_change_at_once() {
    let hub = Hub::new();
    let mut eye = hub.join();
    let mut clients: Vec<Client> = (0..8).map(|_| hub.join()).collect();
    for round in 0..600 {
        std::thread::scope(|s| {
            for c in &mut clients {
                s.spawn(move || {
                    let in_voice = c.in_voice();
                    c.input(if in_voice { "/tale av" } else { "/tale" });
                });
            }
        });
        let mut last = None;
        while let Some((_, e)) = eye.try_recv() {
            if let Event::Voice { members, .. } = e {
                last = Some(members.len());
            }
        }
        let real = hub.lock().voice_in(LOBBY).len();
        assert_eq!(last, Some(real), "runde {round}");
    }
}

/// Det som sies etter at rommet ble privat, skal aldri nå gjesten som kastes ut.
#[test]
fn nothing_slips_out_while_a_room_turns_private() {
    for round in 0..200 {
        let hub = Hub::new();
        hub.lock().accounts.register("kari", "-".into(), "rød");
        let token = hub.lock().accounts.new_token("kari");
        let (mut owner, mut friend) = (hub.join(), hub.join());
        owner.input(&format!("/token {token}"));
        friend.input(&format!("/token {token}"));
        owner.input("/join hytta");
        friend.input("/join hytta");
        // Mange gjester: de kastes ut en etter en.
        let mut guests: Vec<Client> = (0..20).map(|_| hub.join()).collect();
        for g in &mut guests {
            g.input("/join hytta");
        }
        std::thread::scope(|s| {
            s.spawn(|| {
                while !hub.lock().shared.rooms["hytta"].private {
                    std::hint::spin_loop();
                }
                friend.input("hemmelig");
            });
            owner.input("/privat");
        });
        for guest in &mut guests {
            while let Some((_, e)) = guest.try_recv() {
                match e {
                    Event::Kicked { .. } => break,
                    Event::Chat { text, .. } => panic!("runde {round}: gjesten fikk «{text}»"),
                    _ => {}
                }
            }
        }
    }
}

#[test]
fn deleted_room_is_not_brought_back_by_a_pixel() {
    for round in 0..3000 {
        let hub = Hub::new();
        let token = hub.lock().accounts.register("kari", "-".into(), "rød");
        let mut owner = hub.join();
        owner.input(&format!("/token {token}"));
        owner.input("/join hytta");
        let mut guest = hub.join();
        guest.input("/join hytta");
        let go = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            s.spawn(|| {
                go.wait();
                for i in 0..30 {
                    guest.input(&format!("/pixel {i} 1 1"));
                }
            });
            go.wait();
            owner.input("/slettrom");
        });
        assert!(!hub.lock().rooms.contains_key("hytta"), "runde {round}");
    }
}

/// En økt som kastes ut midt i `/tale` eller `/skjerm` skal ikke ende med plassen.
#[test]
fn a_session_thrown_out_mid_command_keeps_nothing() {
    for round in 0..2000 {
        let hub = Hub::new();
        let owner_key = hub.lock().accounts.register("kari", "-".into(), "rød");
        let other_key = hub.lock().accounts.register("ola", "-".into(), "rød");
        let (mut owner, mut other) = (hub.join(), hub.join());
        owner.input(&format!("/token {owner_key}"));
        other.input(&format!("/token {other_key}"));
        owner.input("/join hytta");
        other.input("/join hytta");
        let go = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            s.spawn(|| {
                go.wait();
                for command in ["/tale", "/skjerm"].into_iter().cycle().take(20) {
                    other.input(command);
                    other.input(&format!("{command} av"));
                    other.input(command);
                }
            });
            go.wait();
            owner.input("/fjern ola");
        });
        let st = hub.lock();
        let u = &st.users[&other.id];
        assert!(u.voice.is_none() && !u.sharing, "runde {round}");
    }
}
