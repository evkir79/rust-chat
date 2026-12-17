//! Småspill: terninger, myntkast, den magiske kula og tre på rad.

use crate::protocol::Ttt;

const EIGHT_BALL: [&str; 10] = [
    "Helt sikkert.",
    "Uten tvil.",
    "Ja!",
    "Det ser lovende ut.",
    "Spør igjen senere.",
    "Bedre å ikke si det nå.",
    "Konsentrer deg og spør igjen.",
    "Ikke regn med det.",
    "Nei.",
    "Kildene mine sier nei.",
];

/// Kaster terninger etter en spesifikasjon som `2d6`, `d20` eller `6`.
pub fn roll(spec: &str) -> Result<String, String> {
    const USAGE: &str = "Bruk f.eks. /roll 2d6 (1–20 terninger, 2–1000 sider).";
    let spec = spec.trim().to_lowercase();
    let (n, sides): (u32, u32) = match spec.split_once('d') {
        Some((n, s)) => (
            if n.is_empty() {
                1
            } else {
                n.parse().map_err(|_| USAGE)?
            },
            s.parse().map_err(|_| USAGE)?,
        ),
        None => (1, spec.parse().map_err(|_| USAGE)?),
    };
    if !(1..=20).contains(&n) || !(2..=1000).contains(&sides) {
        return Err(USAGE.into());
    }
    let rolls: Vec<u32> = (0..n).map(|_| rand::random_range(1..=sides)).collect();
    let sum: u32 = rolls.iter().sum();
    Ok(if n == 1 {
        format!("🎲 {n}d{sides}: **{sum}**")
    } else {
        let parts: Vec<String> = rolls.iter().map(u32::to_string).collect();
        format!("🎲 {n}d{sides}: {} = **{sum}**", parts.join(" + "))
    })
}

pub fn flip() -> &'static str {
    if rand::random_bool(0.5) {
        "🪙 kron"
    } else {
        "🪙 mynt"
    }
}

pub fn eight_ball() -> &'static str {
    EIGHT_BALL[rand::random_range(0..EIGHT_BALL.len())]
}

const LINES: [[usize; 3]; 8] = [
    [0, 1, 2],
    [3, 4, 5],
    [6, 7, 8],
    [0, 3, 6],
    [1, 4, 7],
    [2, 5, 8],
    [0, 4, 8],
    [2, 4, 6],
];

impl Ttt {
    /// Nytt spill der `x` begynner.
    pub fn new(x: &str, o: &str) -> Self {
        Self {
            x: x.into(),
            o: o.into(),
            board: " ".repeat(9),
            turn: x.into(),
            winner: None,
            over: false,
        }
    }

    pub fn is_player(&self, name: &str) -> bool {
        name == self.x || name == self.o
    }

    /// Setter `player` sitt merke i rute 1–9.
    pub fn play(&mut self, player: &str, cell: usize) -> Result<(), String> {
        if self.over {
            return Err("Spillet er over. Start et nytt med /ttt <navn>.".into());
        }
        if !self.is_player(player) {
            return Err("Du er ikke med i dette spillet.".into());
        }
        if player != self.turn {
            return Err(format!("Det er {} sin tur.", self.turn));
        }
        if !(1..=9).contains(&cell) {
            return Err("Velg en rute fra 1 til 9.".into());
        }
        let mut board: Vec<char> = self.board.chars().collect();
        if board[cell - 1] != ' ' {
            return Err("Den ruten er opptatt.".into());
        }
        let mark = if player == self.x { 'X' } else { 'O' };
        board[cell - 1] = mark;
        self.board = board.iter().collect();

        let won = LINES.iter().any(|l| l.iter().all(|&i| board[i] == mark));
        if won {
            self.winner = Some(player.into());
            self.over = true;
        } else if board.iter().all(|&c| c != ' ') {
            self.over = true;
        } else {
            self.turn = if player == self.x {
                self.o.clone()
            } else {
                self.x.clone()
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dice_rules() {
        assert!(roll("2d6").unwrap().starts_with("🎲 2d6: "));
        assert!(roll("d20").is_ok());
        assert!(roll("6").is_ok());
        assert!(roll("0d6").is_err());
        assert!(roll("2d1").is_err());
        assert!(roll("tull").is_err());
    }

    #[test]
    fn tic_tac_toe() {
        let mut g = Ttt::new("a", "b");
        assert!(g.play("b", 1).is_err()); // ikke b sin tur
        g.play("a", 1).unwrap();
        assert!(g.play("b", 1).is_err()); // opptatt
        g.play("b", 4).unwrap();
        g.play("a", 2).unwrap();
        g.play("b", 5).unwrap();
        g.play("a", 3).unwrap(); // øverste rad
        assert_eq!(g.winner.as_deref(), Some("a"));
        assert!(g.over);
        assert!(g.play("b", 6).is_err());
    }
}
