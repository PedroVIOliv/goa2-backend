//! The net-effect rehearsal the offer filter and the blunder detectors use (`probe::skill_does_something`).
//!
//! A skill the rehearsal calls idle is played for real, on copies of live positions and with random
//! answers, and the game the players see (`view::build` for everyone) must come out as it was.

mod support;

use goa2::data::Action;
use goa2::domain::state::{Game, GameType, State};
use goa2::domain::view::{self, Viewer};
use goa2::engine::{Halt, ReqKind, Sel, process_stack_until, submit_input};
use goa2_bot::agent::{Answer, Move};
use goa2_bot::driver::Observer;
use goa2_bot::{Config, Limits, Thumb, blunder, play};
use serde_json::Value;

/// A tiny generator, so the test needs no dependency and repeats.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// What the players see, with the parts that follow from whose turn it is left out.
fn seen_by_all(game: &Game, st: &State) -> Value {
    let mut v = view::build(game, st, Viewer::All);
    if let Some(map) = v.as_object_mut() {
        for key in ["current_actor", "phase", "unresolved_cards", "card_guess"] {
            map.remove(key);
        }
    }
    v
}

/// Plays skill `Skill` of the open request for real on a copy, answering at random, and returns
/// the game the players see after the whole action. `None` if the action did not end in 60 answers.
fn play_skill(game: &Game, st: &State, dice: &mut Dice) -> Option<Value> {
    play_skill_first(game, st, None, dice)
}

/// `play_skill` with the first question of the skill answered `first` (when it is offered), the rest at random.
fn play_skill_first(
    game: &Game,
    st: &State,
    mut first: Option<Sel>,
    dice: &mut Dice,
) -> Option<Value> {
    let depth = st.stack.len();
    let mut s = st.clone();
    submit_input(&mut s, Sel::Action(Action::Skill)).ok()?;
    for _ in 0..60 {
        match process_stack_until(game, &mut s, |st, _| st.stack.len() < depth) {
            Halt::Stopped | Halt::Empty => return Some(seen_by_all(game, &s)),
            Halt::Asked => {
                let request = s.request.clone()?;
                let mut answers: Vec<Sel> = request.options.clone();
                if request.can_skip {
                    answers.push(Sel::Choice(goa2::engine::Choice::Skip));
                }
                let pick = match first.take() {
                    Some(sel) if answers.contains(&sel) => sel,
                    _ => *answers.get(dice.below(answers.len()))?,
                };
                submit_input(&mut s, pick).ok()?;
            }
        }
    }
    None
}

struct Idle<'a> {
    heroes: &'a mut Vec<(u64, u64)>,
    dice: Dice,
}

impl Observer for Idle<'_> {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let Move::Input {
            hero,
            kind: ReqKind::ChooseAction,
            answer: Answer::Sel(Sel::Action(Action::Skill)),
        } = *mv
        else {
            return;
        };
        let top = st
            .stack
            .last()
            .map(|f| matches!(f.step, goa2::engine::steps::Step::ResolveCard { .. }));
        if top != Some(true) {
            return;
        }
        let before = seen_by_all(game, st);
        let idle = blunder::skill_idle(game, st, hero);
        let (skills, idles) = self.heroes.last_mut().expect("a game");
        *skills += 1;
        if !idle {
            return;
        }
        *idles += 1;
        for _ in 0..6 {
            if let Some(after) = play_skill(game, st, &mut self.dice) {
                assert_eq!(
                    after, before,
                    "a skill the rehearsal calls idle changed the game (round {} turn {}, {})",
                    st.round, st.turn, game.heroes[hero as usize].id
                );
            }
        }
    }
}

/// The soundness of the net-effect rehearsal: a skill it calls idle, played for real six times with random
/// answers (targets, hexes, cards, options), leaves the game the players see exactly as it was.
#[test]
fn a_skill_called_idle_changes_nothing_however_it_is_played() {
    let heroes = support::heroes();
    let mut counts: Vec<(u64, u64)> = Vec::new();
    for (seed, table) in [
        (
            31_u64,
            (
                ["Bain", "Dodger", "Brogan"],
                ["Swift", "Ursafar", "Takahide"],
            ),
        ),
        (
            32,
            (
                ["Rowenna", "Xargatha", "Sabina"],
                ["Garrus", "Whisper", "Wasp"],
            ),
        ),
        (
            33,
            (["Arien", "Dodger", "Misa"], ["Bain", "Brogan", "Garrus"]),
        ),
        (
            34,
            (
                ["Hanu", "Silverarrow", "Snorri"],
                ["Min", "Tali", "NebKher"],
            ),
        ),
        // The twelve heroes the tables above leave out.
        (
            35,
            (
                ["Brynn", "Cutter", "Emmitt"],
                ["Gydion", "Ignatia", "Mortimer"],
            ),
        ),
        (
            36,
            (
                ["Mrak", "Razzle", "Tigerclaw"],
                ["Trinkets", "Widget", "Wuk"],
            ),
        ),
    ] {
        let (mut game, mut st) = goa2_bot::create(
            &heroes,
            "forgotten_island",
            &table.0,
            &table.1,
            GameType::Long,
            seed,
        )
        .expect("a game");
        // With the filter that hides idle skills the bots do not play them: this test needs them played.
        game.idle_skills_hidden = false;
        let mut thumb = Thumb::new(&game, seed, Config::production());
        counts.push((0, 0));
        let mut observer = Idle {
            heroes: &mut counts,
            dice: Dice(0x9E37_79B9_7F4A_7C15 ^ seed),
        };
        let limits = Limits {
            max_rounds: Some(5),
            ..Limits::default()
        };
        play(&game, &mut st, &mut thumb, limits, &mut observer).expect("the game");
    }
    let (skills, idles) = counts.iter().fold((0, 0), |(a, b), (s, i)| (a + s, b + i));
    println!("{skills} skills played, {idles} of them idle");
    assert!(skills >= 20, "skills played: {skills}");
    // The point of the test is the idle ones: there have to be some, or it proves nothing.
    assert!(idles >= 1, "idle skills among {skills}: {idles}");
}

/// Takes the state of the first skill that `hero` chooses in round `round`, turn `turn`.
struct Capture {
    hero: &'static str,
    round: u16,
    turn: u8,
    found: Option<State>,
}

impl Observer for Capture {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let Move::Input {
            hero,
            kind: ReqKind::ChooseAction,
            answer: Answer::Sel(Sel::Action(Action::Skill)),
        } = *mv
        else {
            return;
        };
        let on_menu = matches!(
            st.stack.last().map(|f| &f.step),
            Some(goa2::engine::steps::Step::ResolveCard { .. })
        );
        if on_menu
            && self.found.is_none()
            && game.heroes[hero as usize].id == self.hero
            && (st.round, st.turn) == (self.round, self.turn)
        {
            self.found = Some(st.clone());
        }
    }
}

/// The false "idle" of seed 34 (12/12): Tali's Snowstorm, round 3 turn 4, Hanu, Silverarrow and Snorri
/// against Min, Tali and NebKher. "Choose a direction" is a labelled "choose one" question, and inside the
/// net-effect rehearsal the offer filter narrowed it to the first direction that does not abort (north-east,
/// where nobody can move), so the rehearsal only ever tried that one. Another direction moves Silverarrow.
#[test]
fn a_direction_that_moves_an_enemy_makes_snowstorm_worth_playing() {
    let heroes = support::heroes();
    let seed = 34;
    let (mut game, mut st) = goa2_bot::create(
        &heroes,
        "forgotten_island",
        &["Hanu", "Silverarrow", "Snorri"],
        &["Min", "Tali", "NebKher"],
        GameType::Long,
        seed,
    )
    .expect("a game");
    game.idle_skills_hidden = false;
    // The style the game was found with: the green card knob (`keep_move`, later the same day) plays
    // another game.
    let style = goa2_bot::style::Style {
        keep_move: 0.0,
        ..goa2_bot::style::Style::default()
    };
    let mut thumb = Thumb::new(&game, seed, Config::production()).with_style(style);
    let mut capture = Capture {
        hero: "hero_tali",
        round: 3,
        turn: 4,
        found: None,
    };
    let limits = Limits {
        max_rounds: Some(4),
        ..Limits::default()
    };
    play(&game, &mut st, &mut thumb, limits, &mut capture).expect("the game");
    let st = capture
        .found
        .expect("Tali plays a skill in round 3, turn 4");
    let tali = game
        .heroes
        .iter()
        .position(|h| h.id == "hero_tali")
        .unwrap() as u8;
    let card = st.heroes[tali as usize].current.expect("a card");
    assert_eq!(game.cards[card as usize].id, "snowstorm");

    // Played for real, one direction at a time: some leave the game as it was, some move an enemy.
    let before = seen_by_all(&game, &st);
    let mut dice = Dice(7);
    let moves: Vec<bool> = (0..6)
        .map(|direction| {
            let after = play_skill_first(&game, &st, Some(Sel::Int(direction)), &mut dice)
                .expect("the skill ends");
            after != before
        })
        .collect();
    assert!(
        moves.iter().any(|m| *m),
        "no direction moves anybody: {moves:?}"
    );
    assert!(
        moves.iter().any(|m| !*m),
        "every direction moves somebody: {moves:?}"
    );
    assert!(
        !blunder::skill_idle(&game, &st, tali),
        "directions: {moves:?}"
    );
}

/// What a hero cannot see stays out of the verdict: the rehearsal of a skill gives the same answer when the
/// cards in the hands of the enemy heroes are swapped for others of the same hero (same sizes), in every skill
/// a rule-of-thumb game plays.
#[test]
fn the_verdict_on_a_skill_does_not_read_hidden_cards() {
    let heroes = support::heroes();
    let (mut checked, mut idle) = (0, 0);
    for (seed, table) in [
        (
            41_u64,
            (
                ["Dodger", "Whisper", "Rowenna"],
                ["Bain", "Brogan", "Takahide"],
            ),
        ),
        (
            42,
            (
                ["Garrus", "Swift", "Xargatha"],
                ["Ursafar", "Sabina", "Min"],
            ),
        ),
        (
            43,
            (["Wasp", "Misa", "Arien"], ["Dodger", "Hanu", "Snorri"]),
        ),
    ] {
        let (mut game, mut st) = goa2_bot::create(
            &heroes,
            "forgotten_island",
            &table.0,
            &table.1,
            GameType::Long,
            seed,
        )
        .expect("a game");
        // The bots must still play the idle skills for the test to see some.
        game.idle_skills_hidden = false;
        let mut thumb = Thumb::new(&game, seed, Config::production());
        let mut observer = Hidden {
            checked: 0,
            idle: 0,
        };
        let limits = Limits {
            max_rounds: Some(6),
            ..Limits::default()
        };
        play(&game, &mut st, &mut thumb, limits, &mut observer).expect("the game");
        checked += observer.checked;
        idle += observer.idle;
    }
    println!("{checked} skills checked with the enemy hands swapped, {idle} idle");
    assert!(checked >= 20, "skills checked: {checked}");
    assert!(idle >= 1, "idle skills among them: {idle}");
}

struct Hidden {
    checked: u32,
    idle: u32,
}

/// `st` with, in each enemy of `hero`, a card of the hand and a card of the discard pile traded.
fn swap_enemy_hands(game: &Game, st: &State, hero: u8) -> State {
    let mut other = st.clone();
    let team = game.heroes[hero as usize].team;
    for h in 0..game.heroes.len() {
        if game.heroes[h].team == team {
            continue;
        }
        let hs = &mut other.heroes[h];
        if let (Some(&a), Some(&b)) = (hs.hand.first(), hs.discard.first()) {
            hs.hand[0] = b;
            hs.discard[0] = a;
            other.cards[a as usize].set_state(goa2::data::CardState::Discard);
            other.cards[b as usize].set_state(goa2::data::CardState::Hand);
        }
    }
    other
}

impl Observer for Hidden {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let Move::Input {
            hero,
            kind: ReqKind::ChooseAction,
            answer: Answer::Sel(Sel::Action(Action::Skill)),
        } = *mv
        else {
            return;
        };
        let real = blunder::skill_idle(game, st, hero);
        let swapped = swap_enemy_hands(game, st, hero);
        assert_eq!(
            blunder::skill_idle(game, &swapped, hero),
            real,
            "round {} turn {}: the verdict changed with the enemy hands",
            st.round,
            st.turn
        );
        self.checked += 1;
        self.idle += u32::from(real);
    }
}
