//! What the players of a game do, as counters: the behaviour table of the league (`league`) and of the
//! human yardstick (`human_benchmark`).
//!
//! The win rate says who wins, not how. A bot that is good against itself and horrible against
//! people plays differently from people, and these counters are where that shows: whom it picks to
//! hit (minions or heroes), how fast it levels, how often it pushes the wave, how games end.
//!
//! `Behaviour` only holds sums, so a league of thousands of games holds a few counters, never the
//! games. `Tracker` is the `Observer` that fills one game's counters, one `Behaviour` per team.

use crate::agent::{Answer, Move};
use crate::driver::{Observer, Outcome, Reason, Winner};
use goa2::domain::board::Team;
use goa2::domain::state::{EntityId, EntityKind, Game, State};
use goa2::engine::{ReqKind, Sel};

/// The rounds whose first decision records the heroes' levels ("at the start of round 3, 5, 7").
pub const LEVEL_ROUNDS: [u16; 3] = [3, 5, 7];

/// How a game ended.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    /// A team ran out of lives.
    Lives,
    /// The last wave was pushed (the wave counter ran out).
    LastPush,
    /// The wave reached the throne.
    Throne,
    /// A special win (a Wish, a Fistful of Coins).
    Other,
    /// No winner: the game passed a cap.
    Unfinished,
}

impl Ending {
    pub const ALL: [Ending; 5] = [
        Ending::Lives,
        Ending::LastPush,
        Ending::Throne,
        Ending::Other,
        Ending::Unfinished,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Ending::Lives => "lives",
            Ending::LastPush => "last push",
            Ending::Throne => "throne",
            Ending::Other => "other",
            Ending::Unfinished => "no winner",
        }
    }

    /// How the finished state of a game ended, read off the state (the engine keeps no record of
    /// the condition outside the events, and the league does not collect events).
    pub fn of(st: &State, reason: Reason) -> Ending {
        if reason != Reason::GameOver {
            Ending::Unfinished
        } else if st.individual_winner.is_some() || st.heroes.iter().any(|h| h.wish_cast_count >= 3)
        {
            Ending::Other
        } else if st.lives.contains(&0) {
            Ending::Lives
        } else if st.waves.contains(&0) {
            Ending::LastPush
        } else {
            Ending::Throne
        }
    }
}

/// Sums of what one side (or one style, over many games) did. Counts are per game or per pick;
/// the table divides.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Behaviour {
    /// Games these counters add up.
    pub games: u32,
    pub won: u32,
    /// Rounds played, over the games.
    pub rounds: u64,
    /// Enemy units picked (an attack's target, a push's, a pull's...): minions and heroes.
    pub enemy_minions: u64,
    pub enemy_heroes: u64,
    /// Sum of the heroes' levels at the first decision of each round of `LEVEL_ROUNDS`, and how
    /// many heroes were counted (games that were over by then add nothing).
    pub level_sum: [u64; 3],
    pub level_heroes: [u64; 3],
    /// Wave pushes this side made.
    pub pushes: u64,
    /// How the games ended, in the order of `Ending::ALL`.
    pub endings: [u32; 5],
}

impl Behaviour {
    pub fn merge(&mut self, other: &Behaviour) {
        self.games += other.games;
        self.won += other.won;
        self.rounds += other.rounds;
        self.enemy_minions += other.enemy_minions;
        self.enemy_heroes += other.enemy_heroes;
        for i in 0..3 {
            self.level_sum[i] += other.level_sum[i];
            self.level_heroes[i] += other.level_heroes[i];
        }
        self.pushes += other.pushes;
        for i in 0..5 {
            self.endings[i] += other.endings[i];
        }
    }

    /// The share of the enemy units picked that were minions.
    pub fn minion_share(&self) -> Option<f64> {
        let picks = self.enemy_minions + self.enemy_heroes;
        (picks > 0).then(|| self.enemy_minions as f64 / picks as f64)
    }

    /// The mean level at the start of `LEVEL_ROUNDS[i]`.
    pub fn mean_level(&self, i: usize) -> Option<f64> {
        (self.level_heroes[i] > 0).then(|| self.level_sum[i] as f64 / self.level_heroes[i] as f64)
    }

    pub fn pushes_per_game(&self) -> Option<f64> {
        (self.games > 0).then(|| self.pushes as f64 / f64::from(self.games))
    }

    pub fn rounds_per_game(&self) -> Option<f64> {
        (self.games > 0).then(|| self.rounds as f64 / f64::from(self.games))
    }
}

/// The counters of one game, one `Behaviour` per team (`Team::index`), filled by watching the
/// decisions as the conductor applies them (or, for a recorded game, as it is replayed).
#[derive(Debug)]
pub struct Tracker {
    pub sides: [Behaviour; 2],
    levels_seen: [bool; 3],
    /// Where each lane's battle zone was (its place in the lane), to see the pushes.
    zones: Vec<usize>,
    /// The heroes whose picks and levels count (by index into `Game::heroes`); all if `None`.
    only: Option<Vec<bool>>,
}

impl Tracker {
    pub fn new(game: &Game, st: &State) -> Tracker {
        Tracker {
            sides: Default::default(),
            levels_seen: [false; 3],
            zones: (0..game.board.lanes.len())
                .map(|lane| lane_place(game, st, lane))
                .collect(),
            only: None,
        }
    }

    /// A tracker that counts the picks and the levels of the heroes marked in `heroes` only (the
    /// human's hero in a recorded game); the pushes and the endings are the table's anyway.
    pub fn only(game: &Game, st: &State, heroes: Vec<bool>) -> Tracker {
        Tracker {
            only: Some(heroes),
            ..Tracker::new(game, st)
        }
    }

    fn counts(&self, hero: usize) -> bool {
        self.only
            .as_ref()
            .is_none_or(|mask| mask.get(hero).copied().unwrap_or(false))
    }

    /// A pick of unit `unit` by hero `hero`: counted if it is an enemy.
    pub fn pick(&mut self, game: &Game, st: &State, hero: u8, unit: EntityId) {
        if !self.counts(hero as usize) {
            return;
        }
        let team = game.heroes[hero as usize].team;
        let side = &mut self.sides[team.index()];
        match enemy_pick(game, st, hero, unit) {
            Some(Picked::Minion) => side.enemy_minions += 1,
            Some(Picked::Hero) => side.enemy_heroes += 1,
            None => {}
        }
    }

    /// What the state shows: the heroes' levels at the start of a round of `LEVEL_ROUNDS` and the
    /// pushes (a battle zone that moved since the last look). Call it after every decision.
    pub fn observe(&mut self, game: &Game, st: &State) {
        for (i, &round) in LEVEL_ROUNDS.iter().enumerate() {
            if !self.levels_seen[i] && st.round >= round {
                self.levels_seen[i] = true;
                for (h, g) in game.heroes.iter().enumerate() {
                    if self.counts(h) {
                        let side = &mut self.sides[g.team.index()];
                        side.level_sum[i] += u64::from(st.heroes[h].level);
                        side.level_heroes[i] += 1;
                    }
                }
            }
        }
        // The lane runs from the red throne to the blue one: a push toward the red throne is the
        // blue team's, and the other way round.
        for lane in 0..self.zones.len() {
            let now = lane_place(game, st, lane);
            match now.cmp(&self.zones[lane]) {
                std::cmp::Ordering::Less => self.sides[Team::Blue.index()].pushes += 1,
                std::cmp::Ordering::Greater => self.sides[Team::Red.index()].pushes += 1,
                std::cmp::Ordering::Equal => {}
            }
            self.zones[lane] = now;
        }
    }

    /// Closes the game: who won (`None` for no winner), how it ended (`reason`), how long it went.
    pub fn finish(&mut self, st: &State, reason: Reason, winner: Option<Team>, rounds: u16) {
        let ending = Ending::of(st, reason);
        // The push that ends the game moves no battle zone: it counts for the winner.
        if matches!(ending, Ending::LastPush | Ending::Throne)
            && let Some(team) = winner
        {
            self.sides[team.index()].pushes += 1;
        }
        let slot = Ending::ALL
            .iter()
            .position(|e| *e == ending)
            .unwrap_or_default();
        for (i, side) in self.sides.iter_mut().enumerate() {
            side.games = 1;
            side.won = u32::from(winner.is_some_and(|t| t.index() == i));
            side.rounds = u64::from(rounds);
            side.endings[slot] = 1;
        }
    }

    /// `finish` for a game the conductor played.
    pub fn finish_played(&mut self, game: &Game, st: &State, outcome: &Outcome) {
        let winner = winner_team(game, outcome.winner);
        self.finish(st, outcome.reason, winner, outcome.rounds);
    }
}

/// What an enemy unit is, for the share of minions among the picks.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    Minion,
    Hero,
}

/// What unit `unit`, picked by hero `hero`, is: an enemy minion, an enemy hero, or `None` for an
/// ally, a token or the Turret.
pub fn enemy_pick(game: &Game, st: &State, hero: u8, unit: EntityId) -> Option<Picked> {
    let team = game.heroes[hero as usize].team;
    match st.entities.get(unit as usize)?.kind {
        EntityKind::Minion { team: t, .. } if t != team => Some(Picked::Minion),
        EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h }
            if game.heroes[h as usize].team != team =>
        {
            Some(Picked::Hero)
        }
        _ => None,
    }
}

/// The team of a winner.
pub fn winner_team(game: &Game, winner: Option<Winner>) -> Option<Team> {
    match winner {
        Some(Winner::Team(t)) => Some(t),
        Some(Winner::Hero(h)) => Some(game.heroes[h as usize].team),
        None => None,
    }
}

/// Where lane `lane`'s battle zone is in the lane (0 is the red throne).
fn lane_place(game: &Game, st: &State, lane: usize) -> usize {
    game.board.lanes[lane]
        .zones
        .iter()
        .position(|z| *z == st.battle_zones[lane])
        .unwrap_or_default()
}

impl Observer for Tracker {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        if let Move::Input {
            hero,
            kind: ReqKind::SelectUnit | ReqKind::SelectUnitOrToken,
            answer: Answer::Sel(Sel::Entity(unit)),
        } = *mv
        {
            self.pick(game, st, hero, unit);
        }
        self.observe(game, st);
    }
}
