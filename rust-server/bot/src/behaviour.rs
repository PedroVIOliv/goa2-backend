//! What the players of a game do, as counters: the behaviour table of the league (`league`) and of the
//! human yardstick (`human_benchmark`).
//!
//! The win rate says who wins, not how. A bot that is good against itself and horrible against
//! humans plays differently from humans, and these counters are where that shows: whom it picks to
//! hit (minions or heroes), how fast it levels, how often it pushes the wave, how games end.
//!
//! `Behaviour` only holds sums, so a league of thousands of games holds a few counters, never the
//! games. `Tracker` is the `Observer` that fills one game's counters, one `Behaviour` per team.

use crate::agent::{Answer, Move, Plan};
use crate::answer::option_int;
use crate::block;
use crate::blunder::{self, Better};
use crate::driver::{Observer, Outcome, Reason, Winner};
use crate::flanks::{BANDS, Flanks};
use crate::knowledge;
use crate::thumb::hero_positions;
use goa2::data::Action;
use goa2::domain::board::Team;
use goa2::domain::state::{CardId, EntityId, EntityKind, Game, State};
use goa2::engine::context::{Key, Val};
use goa2::engine::steps::Step;
use goa2::engine::{Choice, Player, ReqKind, Sel};

/// The rounds whose first decision records the heroes' levels ("at the start of round 3, 5, 7").
pub const LEVEL_ROUNDS: [u16; 3] = [3, 5, 7];

/// The turns of a round whose card commits are counted (`Behaviour::commits`).
pub const TURNS: usize = 4;

/// An attack on a hero that the attacker could expect to be blocked: its estimate of the block chance
/// (`block::block_chance`) is at least this (`Behaviour::likely_attacks`).
pub const LIKELY_BLOCK: f64 = 0.7;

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
    /// Search decisions where the root had a prior and more than one legal move (0 for the plain rule
    /// of thumb), and of them the ones whose move was not among the rule of thumb's favourites
    /// (`search::Departures`).
    pub search_decisions: u64,
    pub off_thumb: u64,
    /// Cards committed in each turn of the round (turns 1 to 4), and of them the attack cards (gold
    /// and red): the owner's "spends all its attacks in the first turns".
    pub commits: [u64; TURNS],
    pub attack_commits: [u64; TURNS],
    /// The blunder notebook's P: an attack card with nothing to hit, spent on a plain move, with a
    /// better card in the hand (`blunder::aimless_attack`).
    pub aimless_moves: u64,
    /// The notebook's S: a skill played that changes nothing (`blunder::skill_idle`).
    pub idle_skills: u64,
    /// The notebook's R1, over the teams of two or more heroes: how many bands of the battle zone the
    /// team's heroes stood in at the end of round 1 (`Flanks::covered`), summed; how many teams that
    /// adds up; and how many bands the teams could have covered (their heroes, at most `BANDS`).
    pub bands: u64,
    pub band_teams: u64,
    pub bands_possible: u64,
    /// The notebook's J: the turns a hero ended on a jungle tile that no tile outside the jungle
    /// touches (`Flanks::is_pocket`), a hero each turn.
    pub pocket_turns: u64,
    /// Round 1, turn 1, where the card's menu offers the fast travel (a hero far from the fight): the
    /// menus, and of them the ones answered with a Hold, a Movement and a Fast Travel (game
    /// 44c0f0bad03c: three of five bots held in base).
    pub opening_menus: u64,
    pub opening_holds: u64,
    pub opening_walks: u64,
    pub opening_fast_travels: u64,
    /// Attacks that reached an enemy hero's reaction window (the defender chose a card or passed), and
    /// of them the ones the defender blocked.
    pub hero_attacks: u64,
    pub hero_blocked: u64,
    /// Of those attacks, the ones the attacker could expect to be blocked (`LIKELY_BLOCK` or more by
    /// `block::block_chance`: the defender's hand size, the decks the public supports), and how many were.
    pub likely_attacks: u64,
    pub likely_blocked: u64,
    /// The estimates added up, in thousandths, over the `chance_n` attacks that had one.
    pub chance_milli: u64,
    pub chance_n: u64,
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
        self.search_decisions += other.search_decisions;
        self.off_thumb += other.off_thumb;
        for t in 0..TURNS {
            self.commits[t] += other.commits[t];
            self.attack_commits[t] += other.attack_commits[t];
        }
        self.aimless_moves += other.aimless_moves;
        self.idle_skills += other.idle_skills;
        self.bands += other.bands;
        self.band_teams += other.band_teams;
        self.bands_possible += other.bands_possible;
        self.pocket_turns += other.pocket_turns;
        self.opening_menus += other.opening_menus;
        self.opening_holds += other.opening_holds;
        self.opening_walks += other.opening_walks;
        self.opening_fast_travels += other.opening_fast_travels;
        self.hero_attacks += other.hero_attacks;
        self.hero_blocked += other.hero_blocked;
        self.likely_attacks += other.likely_attacks;
        self.likely_blocked += other.likely_blocked;
        self.chance_milli += other.chance_milli;
        self.chance_n += other.chance_n;
    }

    /// Attacks on enemy heroes per game.
    pub fn hero_attacks_per_game(&self) -> Option<f64> {
        (self.games > 0).then(|| self.hero_attacks as f64 / f64::from(self.games))
    }

    /// The share of the attacks on heroes that the defender blocked.
    pub fn blocked_share(&self) -> Option<f64> {
        (self.hero_attacks > 0).then(|| self.hero_blocked as f64 / self.hero_attacks as f64)
    }

    /// Attacks per game on a hero the attacker could expect to block them (`LIKELY_BLOCK`).
    pub fn likely_per_game(&self) -> Option<f64> {
        (self.games > 0).then(|| self.likely_attacks as f64 / f64::from(self.games))
    }

    /// The mean of the attacker's block estimates (what it could expect, against `blocked_share`).
    pub fn mean_chance(&self) -> Option<f64> {
        (self.chance_n > 0).then(|| self.chance_milli as f64 / 1000.0 / self.chance_n as f64)
    }

    /// The shares of the round 1, turn 1 menus with a fast travel answered with a Hold, a Movement and
    /// a Fast Travel, in that order (`None`: no such menu).
    pub fn opening_shares(&self) -> Option<[f64; 3]> {
        (self.opening_menus > 0).then(|| {
            [
                self.opening_holds,
                self.opening_walks,
                self.opening_fast_travels,
            ]
            .map(|n| n as f64 / self.opening_menus as f64)
        })
    }

    /// P per game: attack cards with nothing to hit spent on a move while a better card was in hand.
    pub fn aimless_per_game(&self) -> Option<f64> {
        (self.games > 0).then(|| self.aimless_moves as f64 / f64::from(self.games))
    }

    /// S per game: skills played that changed nothing.
    pub fn idle_per_game(&self) -> Option<f64> {
        (self.games > 0).then(|| self.idle_skills as f64 / f64::from(self.games))
    }

    /// R1: the bands a team covers at the end of round 1, on the mean.
    pub fn bands_per_team(&self) -> Option<f64> {
        (self.band_teams > 0).then(|| self.bands as f64 / self.band_teams as f64)
    }

    /// R1: the share of the bands the teams could have covered that they did.
    pub fn bands_share(&self) -> Option<f64> {
        (self.bands_possible > 0).then(|| self.bands as f64 / self.bands_possible as f64)
    }

    /// J: turns ended on a jungle pocket, per game.
    pub fn pocket_per_game(&self) -> Option<f64> {
        (self.games > 0).then(|| self.pocket_turns as f64 / f64::from(self.games))
    }

    /// The share of the cards committed in turn `t` (0 is the first) that were attack cards.
    pub fn attack_share(&self, t: usize) -> Option<f64> {
        (self.commits[t] > 0).then(|| self.attack_commits[t] as f64 / self.commits[t] as f64)
    }

    /// The share of the search decisions that played a move off the rule of thumb's favourites.
    pub fn off_thumb_share(&self) -> Option<f64> {
        (self.search_decisions > 0).then(|| self.off_thumb as f64 / self.search_decisions as f64)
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
    /// The heroes whose card in play was committed as an attack with nothing to hit and a better card
    /// in the hand (a bit per hero): spent on a plain move, it is a P.
    aimless: u16,
    /// The skill being resolved, to see whether it ends up changing anything.
    skill: Option<Box<Skill>>,
    /// The bands of the battle zone and the jungle's pockets (`flanks.rs`).
    flanks: Flanks,
    /// The (round, turn) of the last observation: when it changes, the turn that ended is read.
    turn_seen: (u16, u8),
    /// Whether the bands of round 1 were counted.
    bands_seen: bool,
    /// What the detectors saw, in order, for whoever wants to print it (`blunders`); `None` in the
    /// league, where only the counters are kept.
    pub notes: Option<Vec<Note>>,
    /// The attack on a hero whose defender just answered: settled (blocked or not) once the engine has
    /// resolved it, at the next decision.
    pending: Option<Strike>,
    /// The last attack chosen from a card's menu: who chose it and what else the menu offered
    /// (`Strike::ALT_MOVE`, `Strike::ALT_SKILL`).
    menu: Option<(u8, u8)>,
    /// Every attack on a hero, in order, for whoever wants to tabulate them (`strikes`); `None` in the
    /// league, where only the counters are kept.
    pub strikes: Option<Vec<Strike>>,
    /// Every card menu that offered an attack, with what it reached and what was chosen (kept with
    /// `strikes`).
    pub menus: Option<Vec<AttackMenu>>,
}

/// A card's menu that offered an attack (`Tracker::menus`): what the attack reached, what else the
/// menu offered, and whether the attack was chosen.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AttackMenu {
    pub hero: u8,
    pub round: u16,
    pub turn: u8,
    pub chose: bool,
    /// `Strike::ALT_MOVE`, `Strike::ALT_SKILL`.
    pub alt: u8,
    pub reach: block::Reach,
}

/// An attack that reached an enemy hero's reaction window: what the attacker could tell of the
/// defense, what the defense really was, and how it ended (`Tracker::strikes`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Strike {
    pub attacker: u8,
    pub defender: u8,
    pub round: u16,
    pub turn: u8,
    /// The attack action of the card (not an attack that a card's text makes).
    pub basic: bool,
    /// What the attack needs from a defense card: the attack less the minions' modifier.
    pub needed: i32,
    /// The cards in the defender's hand.
    pub hand: u8,
    /// The attacker's estimate of the block chance (`block::block_chance`, public knowledge only);
    /// `None`: the decks are not known.
    pub chance: Option<f64>,
    /// The truth: the defender holds a card that reaches `needed`.
    pub able: bool,
    /// The defender answered with a card (not a pass).
    pub used: bool,
    /// What else the attacker's menu offered, if the attack was chosen from one (`ALT_MOVE`, `ALT_SKILL`).
    pub alt: u8,
    /// Whether the attack came from a menu at all (a card's text can attack without one).
    pub menu: bool,
    /// The engine's verdict: the attack was blocked.
    pub blocked: bool,
}

impl Strike {
    /// The attacker's menu also offered a move (or a fast travel).
    pub const ALT_MOVE: u8 = 1;
    /// The attacker's menu also offered a skill.
    pub const ALT_SKILL: u8 = 2;

    /// The attacker could expect a block (`LIKELY_BLOCK`).
    pub fn likely(&self) -> bool {
        self.chance.is_some_and(|c| c >= LIKELY_BLOCK)
    }
}

/// A skill in the middle of its resolution: who plays it with which card, how high the stack was at
/// its menu (the card's cycle sits above that height until it ends) and the game as it was when it began.
#[derive(Debug)]
struct Skill {
    hero: u8,
    card: Option<CardId>,
    depth: usize,
    from: State,
    offered: bool,
}

/// A decision the blunder detectors flagged (`Tracker::notes`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// An attack card committed with nothing to hit: what the hand held that was better (empty: nothing).
    Aimless {
        hero: u8,
        card: CardId,
        round: u16,
        turn: u8,
        better: Vec<(CardId, Better)>,
    },
    /// P: that card was spent on a plain move.
    PlainMove {
        hero: u8,
        card: CardId,
        round: u16,
        turn: u8,
    },
    /// S: a skill with no effect was played. `offered`: the engine's menu offered the skill (a recorded
    /// game redone with a newer offer filter may no longer offer what its bot picked).
    IdleSkill {
        hero: u8,
        card: CardId,
        round: u16,
        turn: u8,
        offered: bool,
    },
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
            aimless: 0,
            skill: None,
            flanks: Flanks::new(game),
            turn_seen: (st.round, st.turn),
            bands_seen: false,
            notes: None,
            pending: None,
            menu: None,
            strikes: None,
            menus: None,
        }
    }

    /// The same tracker, also keeping every attack on a hero and every menu that offered one
    /// (`strikes`, `menus`).
    pub fn with_strikes(mut self) -> Tracker {
        self.strikes = Some(Vec::new());
        self.menus = Some(Vec::new());
        self
    }

    /// The same tracker, also keeping a `Note` for each decision the detectors flag.
    pub fn with_notes(mut self) -> Tracker {
        self.notes = Some(Vec::new());
        self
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

    /// A card committed in planning: the turn's counts, and whether it is an attack with nothing to hit.
    fn commit(&mut self, game: &Game, st: &State, hero: u8, card: CardId) {
        if !self.counts(hero as usize) {
            return;
        }
        let side = &mut self.sides[game.heroes[hero as usize].team.index()];
        let attack = blunder::is_attack_card(game, card);
        if let Some(t) = usize::from(st.turn).checked_sub(1).filter(|t| *t < TURNS) {
            side.commits[t] += 1;
            side.attack_commits[t] += u64::from(attack);
        }
        let bit = 1u16 << hero;
        self.aimless &= !bit;
        if !attack {
            return;
        }
        let Some(better) = blunder::aimless_attack(game, st, hero, card) else {
            return;
        };
        if !better.is_empty() {
            self.aimless |= bit;
        }
        if let Some(notes) = self.notes.as_mut() {
            notes.push(Note::Aimless {
                hero,
                card,
                round: st.round,
                turn: st.turn,
                better,
            });
        }
    }

    /// An action chosen from the card's menu: a skill that does nothing is an S, and the move that
    /// spends an aimless attack card is a P.
    fn action(&mut self, game: &Game, st: &State, hero: u8, action: Action) {
        if !self.counts(hero as usize) {
            return;
        }
        let turn_menu =
            matches!(st.stack.last(), Some(f) if matches!(f.step, Step::ResolveCard { .. }));
        let offered = st
            .request
            .as_ref()
            .is_some_and(|r| r.options.contains(&Sel::Action(Action::Skill)));
        if turn_menu
            && st.round == 1
            && st.turn == 1
            && st
                .request
                .as_ref()
                .is_some_and(|r| r.options.contains(&Sel::Action(Action::FastTravel)))
        {
            let side = &mut self.sides[game.heroes[hero as usize].team.index()];
            side.opening_menus += 1;
            match action {
                Action::Hold => side.opening_holds += 1,
                Action::Movement => side.opening_walks += 1,
                Action::FastTravel => side.opening_fast_travels += 1,
                _ => {}
            }
        }
        match action {
            Action::Skill if blunder::skill_idle(game, st, hero) => {
                self.idle_skill(game, st, hero, offered);
            }
            // A skill with something to do: watch it, a target chosen badly may still waste it.
            Action::Skill if turn_menu => {
                self.skill = Some(Box::new(Skill {
                    hero,
                    card: st.heroes[hero as usize].current,
                    depth: st.stack.len(),
                    from: st.clone(),
                    offered,
                }));
            }
            Action::Movement if turn_menu && self.aimless & (1 << hero) != 0 => {
                let side = &mut self.sides[game.heroes[hero as usize].team.index()];
                side.aimless_moves += 1;
                let card = st.heroes[hero as usize].current;
                if let (Some(card), Some(notes)) = (card, self.notes.as_mut()) {
                    notes.push(Note::PlainMove {
                        hero,
                        card,
                        round: st.round,
                        turn: st.turn,
                    });
                }
            }
            _ => {}
        }
        // The card's menu came up: that hero's commit is settled.
        if turn_menu {
            self.aimless &= !(1 << hero);
        }
    }

    /// The input of a hero that the strike counters read: an attack chosen from a card's menu (what else
    /// the menu offered) and a defender's answer in the reaction window (the attack that reached it).
    /// Call it for every hero's input, before the engine applies it; `settle` closes the attack once
    /// the engine has.
    pub fn strike_input(&mut self, game: &Game, st: &State, hero: u8, kind: ReqKind, answer: Sel) {
        match (kind, answer) {
            (ReqKind::ChooseAction, answer) => self.attack_menu(game, st, hero, answer),
            (ReqKind::SelectCardOrPass, answer) => self.defended(game, st, hero, answer),
            _ => {}
        }
    }

    /// A card's menu that offers an attack: what else it offers, and (with the log on) what the attack
    /// reaches and whether it was chosen.
    fn attack_menu(&mut self, game: &Game, st: &State, hero: u8, answer: Sel) {
        let Some(req) = st.request.as_ref() else {
            return;
        };
        let Some(at) = req
            .options
            .iter()
            .position(|o| *o == Sel::Action(Action::Attack))
        else {
            return;
        };
        let offered = |a: Action| req.options.contains(&Sel::Action(a));
        let mut alt = 0;
        if offered(Action::Movement) || offered(Action::FastTravel) {
            alt |= Strike::ALT_MOVE;
        }
        if offered(Action::Skill) {
            alt |= Strike::ALT_SKILL;
        }
        let chose = answer == Sel::Action(Action::Attack);
        if chose {
            self.menu = Some((hero, alt));
        }
        let (Some(menus), Some(card), Some(value)) = (
            self.menus.as_mut(),
            st.heroes[hero as usize].current,
            option_int(req, at, "value"),
        ) else {
            return;
        };
        let range = goa2::effects::compute_card_stats(game, st, st.hero_entity(hero), card).range;
        menus.push(AttackMenu {
            hero,
            round: st.round,
            turn: st.turn,
            chose,
            alt,
            reach: block::attack_reach(game, st, hero, value, range),
        });
    }

    /// `defender` answers an attack's reaction window with `answer` (a card or a pass).
    fn defended(&mut self, game: &Game, st: &State, defender: u8, answer: Sel) {
        self.settle(game, st);
        let attacker = st
            .ctx
            .entity(Key::AttackerId)
            .and_then(|e| st.hero_of(e))
            .filter(|&a| game.heroes[a as usize].team != game.heroes[defender as usize].team);
        let Some(attacker) = attacker.filter(|&a| self.counts(a as usize)) else {
            return;
        };
        let Some(attack) = st
            .ctx
            .some(Key::AttackDamage)
            .and_then(Val::int)
            .map(|a| a as i32)
        else {
            return;
        };
        let target = st.hero_entity(defender);
        let needed = block::defense_needed(game, st, target, attack);
        let loadouts = knowledge::public_loadouts(game, st, defender);
        let (alt, menu) = match self.menu {
            Some((hero, alt)) if hero == attacker => (alt, true),
            _ => (0, false),
        };
        self.pending = Some(Strike {
            attacker,
            defender,
            round: st.round,
            turn: st.turn,
            basic: st.ctx.truthy(Key::AttackIsBasic),
            needed,
            hand: st.heroes[defender as usize].hand.len() as u8,
            chance: block::block_chance(game, st, defender, needed, loadouts.as_deref()),
            able: block::can_block(game, st, defender, needed),
            used: matches!(answer, Sel::Card(_)),
            alt,
            menu,
            blocked: false,
        });
    }

    /// Closes the attack that is waiting for the engine's verdict, if there is one: the engine has
    /// applied the defender's answer, and the context holds whether the block held.
    pub fn settle(&mut self, game: &Game, st: &State) {
        let Some(mut strike) = self.pending.take() else {
            return;
        };
        let Some(blocked) = st.ctx.some(Key::BlockSucceeded).map(Val::truthy) else {
            return;
        };
        strike.blocked = blocked;
        let side = &mut self.sides[game.heroes[strike.attacker as usize].team.index()];
        side.hero_attacks += 1;
        side.hero_blocked += u64::from(blocked);
        if let Some(chance) = strike.chance {
            side.chance_milli += (1000.0 * chance).round() as u64;
            side.chance_n += 1;
        }
        if strike.likely() {
            side.likely_attacks += 1;
            side.likely_blocked += u64::from(blocked);
        }
        if let Some(log) = self.strikes.as_mut() {
            log.push(strike);
        }
    }

    /// An S: the skill of `hero`'s card in play changed nothing.
    fn idle_skill(&mut self, game: &Game, st: &State, hero: u8, offered: bool) {
        self.skill = None;
        self.sides[game.heroes[hero as usize].team.index()].idle_skills += 1;
        let card = st.heroes[hero as usize].current;
        if let (Some(card), Some(notes)) = (card, self.notes.as_mut()) {
            notes.push(Note::IdleSkill {
                hero,
                card,
                round: st.round,
                turn: st.turn,
                offered,
            });
        }
    }

    /// The hero who plays the skill in `self.skill` answers one of its questions: if that answer leaves
    /// the game as it was when the skill began, the skill was wasted (Get Over Here on the unit that is
    /// already adjacent while another one could have been pulled). The skill is over when the stack gets
    /// lower than it was at the menu (the card's steps are above that height) or the card is not in play.
    fn follow(&mut self, game: &Game, st: &State, mv: &Move) {
        let Some(skill) = self.skill.as_deref() else {
            return;
        };
        let running =
            st.stack.len() >= skill.depth && st.heroes[skill.hero as usize].current == skill.card;
        if !running {
            self.skill = None;
            return;
        }
        let Move::Input { hero, answer, .. } = *mv else {
            return;
        };
        let sel = match answer {
            Answer::Sel(sel) => sel,
            Answer::Skip => Sel::Choice(Choice::Skip),
            Answer::Upgrade { .. } => return,
        };
        let own =
            hero == skill.hero && matches!(&st.request, Some(r) if r.player == Player::Hero(hero));
        // The menu's step was popped when it answered: the whole action runs down to one below it.
        let idle = own && blunder::answer_idle(game, st, hero, sel, &skill.from, skill.depth - 1);
        if idle {
            let offered = skill.offered;
            self.idle_skill(game, st, hero, offered);
        }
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

    /// What the state shows: the heroes' levels at the start of a round of `LEVEL_ROUNDS`, the
    /// pushes (a battle zone that moved since the last look), where the heroes ended each turn and
    /// the bands the teams covered at the end of round 1. Call it at every decision.
    pub fn observe(&mut self, game: &Game, st: &State) {
        if (st.round, st.turn) != self.turn_seen {
            // The turn that just ended left the heroes where they stand now.
            self.turn_seen = (st.round, st.turn);
            for (h, g) in game.heroes.iter().enumerate() {
                if self.counts(h)
                    && hero_positions(game, st, h as u8)
                        .iter()
                        .any(|&t| self.flanks.is_pocket(t))
                {
                    self.sides[g.team.index()].pocket_turns += 1;
                }
            }
        }
        if !self.bands_seen && st.round >= 2 {
            self.bands_seen = true;
            for team in [Team::Red, Team::Blue] {
                let heroes = game.heroes.iter().filter(|g| g.team == team).count();
                if heroes >= 2 {
                    let side = &mut self.sides[team.index()];
                    side.bands += u64::from(self.flanks.covered(game, st, team));
                    side.band_teams += 1;
                    side.bands_possible += heroes.min(usize::from(BANDS)) as u64;
                }
            }
        }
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
    pub fn finish(
        &mut self,
        game: &Game,
        st: &State,
        reason: Reason,
        winner: Option<Team>,
        rounds: u16,
    ) {
        self.settle(game, st);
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
        self.finish(game, st, outcome.reason, winner, outcome.rounds);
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
        self.settle(game, st);
        if self.skill.is_some() {
            self.follow(game, st, mv);
        }
        if let Move::Input {
            hero,
            kind,
            answer: Answer::Sel(sel),
        } = *mv
        {
            self.strike_input(game, st, hero, kind, sel);
        }
        match *mv {
            Move::Input {
                hero,
                kind: ReqKind::SelectUnit | ReqKind::SelectUnitOrToken,
                answer: Answer::Sel(Sel::Entity(unit)),
            } => self.pick(game, st, hero, unit),
            Move::Input {
                hero,
                kind: ReqKind::ChooseAction,
                answer: Answer::Sel(Sel::Action(action)),
            } => self.action(game, st, hero, action),
            Move::Plan {
                hero,
                plan: Plan::Commit(card),
            } => self.commit(game, st, hero, card),
            _ => {}
        }
        self.observe(game, st);
    }
}
