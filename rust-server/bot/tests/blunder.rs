//! The blunder detectors (`goa2_bot::blunder`, `behaviour::Tracker`) and the net-effect rehearsal the
//! offer filter uses (`probe::skill_does_something`).
//!
//! Two kinds of test. The replays of the games against humans (`tests/fixtures/replays`) are redone to
//! the exact decisions of `docs/pesquisa/blunder-notebook.md` and the detectors have to find them. And
//! a skill the rehearsal calls idle is played for real, on copies of live positions and with random
//! answers, and the game the players see (`view::build` for everyone) must come out as it was.

mod support;

use flate2::read::GzDecoder;
use goa2::data::Action;
use goa2::domain::state::{Game, GameType, State};
use goa2::domain::view::{self, Viewer};
use goa2::engine::replay;
use goa2::engine::session::{GameOptions, selection_from_json};
use goa2::engine::{Halt, ReqKind, Sel, process_stack_until, submit_input};
use goa2_bot::agent::{Answer, Move, Plan};
use goa2_bot::behaviour::{Behaviour, Note, Tracker};
use goa2_bot::driver::Observer;
use goa2_bot::{Config, Limits, Thumb, blunder, play};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;

fn replay_text(name: &str) -> String {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "tests",
        "fixtures",
        "replays",
        &format!("{name}.jsonl.gz"),
    ]
    .iter()
    .collect();
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut text = String::new();
    GzDecoder::new(file)
        .read_to_string(&mut text)
        .expect("a gzip file");
    text
}

/// What the detectors saw in a recorded game, hero by hero (the bot seats), as the game went.
struct Seen {
    game: Game,
    notes: Vec<Note>,
    counts: Behaviour,
}

impl Seen {
    fn hero(&self, id: &str) -> u8 {
        self.game
            .heroes
            .iter()
            .position(|h| h.id == id)
            .unwrap_or_else(|| panic!("no hero {id}")) as u8
    }

    fn card_id(&self, note: &Note) -> String {
        match note {
            Note::Aimless { card, .. }
            | Note::PlainMove { card, .. }
            | Note::IdleSkill { card, .. } => self.game.cards[*card as usize].id.clone(),
        }
    }

    /// The (round, turn) of each S of `hero` with `card`.
    fn idle(&self, hero: &str, card: &str) -> Vec<(u16, u8)> {
        let h = self.hero(hero);
        self.notes
            .iter()
            .filter_map(|n| match n {
                Note::IdleSkill {
                    hero, round, turn, ..
                } if *hero == h && self.card_id(n) == card => Some((*round, *turn)),
                _ => None,
            })
            .collect()
    }
}

fn to_move(game: &Game, st: &State, record: &Value, hero: u8) -> Option<Move> {
    match record.get("type").and_then(Value::as_str)? {
        "commit" => {
            let id = record.get("card")?.as_str()?;
            let card = st.heroes[hero as usize]
                .hand
                .iter()
                .copied()
                .find(|c| game.cards[*c as usize].id == id)?;
            Some(Move::Plan {
                hero,
                plan: Plan::Commit(card),
            })
        }
        "input" => Some(Move::Input {
            hero,
            kind: st.request.as_ref()?.kind,
            answer: Answer::Sel(selection_from_json(game, st, hero, record.get("sel")?)?),
        }),
        _ => None,
    }
}

/// Redoes a recorded game with the offer filter on for every seat and runs the detectors on the decisions of
/// the heroes in `bots`. `at` is called before each of their decisions with the game, the state it is
/// made on and the record.
fn watch(name: &str, bots: &[&str], mut at: impl FnMut(&Game, &State, &Value, u8)) -> Seen {
    let heroes = support::heroes();
    let text = replay_text(name);
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let setup = replay::Setup::parse(lines.next().expect("a setup")).expect("setup");
    let records: Vec<Value> = lines
        .map(|l| serde_json::from_str(l).expect("a record"))
        .collect();
    let board = goa2::domain::board::Board::builtin(&setup.map).expect("map");
    let seats = replay::BotSeats {
        tracks_reveals: true,
        offer_filter: u16::MAX,
        human_offer_filter: 0,
    };
    let mut r =
        replay::build_tracking(&setup, board, &heroes, GameOptions { undo: true }, 0, seats)
            .expect("the game");
    let mask: Vec<bool> = r
        .game
        .heroes
        .iter()
        .map(|g| bots.contains(&g.id.as_str()))
        .collect();
    assert!(
        mask.iter().any(|b| *b),
        "{name}: none of {bots:?} is at the table"
    );
    let mut tracker = Tracker::only(&r.game, &r.st, mask.clone()).with_notes();
    let decisions: Vec<&Value> = records.iter().filter(|x| replay::is_decision(x)).collect();
    let owned: Vec<Value> = decisions.iter().map(|x| (*x).clone()).collect();
    let order = replay::effective_indices(&owned, owned.len()).expect("the order");
    for record in order.iter().map(|&i| decisions[i]) {
        let id = record.get("hero").and_then(Value::as_str).unwrap_or("");
        if let Some(h) = r
            .game
            .heroes
            .iter()
            .position(|g| g.id == id)
            .map(|h| h as u8)
            && mask[h as usize]
        {
            at(&r.game, &r.st, record, h);
            if let Some(mv) = to_move(&r.game, &r.st, record, h) {
                tracker.decision(&r.game, &r.st, &mv);
            }
        }
        replay::apply(&mut r, record).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    let mut counts = Behaviour::default();
    tracker.sides.iter().for_each(|s| counts.merge(s));
    Seen {
        game: r.game,
        notes: tracker.notes.unwrap_or_default(),
        counts,
    }
}

const BOTS_34BFF: [&str; 5] = [
    "hero_ursafar",
    "hero_swift",
    "hero_bain",
    "hero_brogan",
    "hero_dodger",
];

/// Game 34bff6e70583: every skill that did nothing in the notebook is found, at its round and turn
/// (Get Over Here 1/4, 2/1, 5/3 and 7/3; Darker Ritual 5/1 and 7/1; Death Trap 1/2, 2/3, 4/3 and 5/3).
#[test]
fn the_idle_skills_of_game_34bff_are_found() {
    let seen = watch("34bff6e70583", &BOTS_34BFF, |_, _, _, _| {});
    let expect = |hero: &str, card: &str, turns: &[(u16, u8)]| {
        let found = seen.idle(hero, card);
        for turn in turns {
            assert!(
                found.contains(turn),
                "{hero} {card}: {turn:?} not in {found:?}"
            );
        }
    };
    expect(
        "hero_bain",
        "get_over_here",
        &[(1, 4), (2, 1), (5, 3), (7, 3)],
    );
    expect("hero_dodger", "darker_ritual", &[(5, 1), (7, 1)]);
    expect(
        "hero_dodger",
        "death_trap",
        &[(1, 2), (2, 3), (4, 3), (5, 3)],
    );
    assert!(seen.counts.idle_skills >= 10, "{}", seen.counts.idle_skills);
}

/// The attack cards spent on a plain move with a better card in hand (P), in the four games: the
/// notebook's own list is found, and the counts add up to what the notes show.
#[test]
fn the_aimless_attacks_of_the_games_against_humans_are_found() {
    let games: [(&str, &[&str]); 4] = [
        ("34bff6e70583", &BOTS_34BFF),
        (
            "41e5a8172cbe",
            &["hero_brogan", "hero_rowenna", "hero_xargatha"],
        ),
        (
            "9d432a79c6de",
            &["hero_takahide", "hero_garrus", "hero_whisper"],
        ),
        (
            "945212ee020c",
            &["hero_brogan", "hero_rowenna", "hero_sabina"],
        ),
    ];
    let mut total = 0;
    for (name, bots) in games {
        let seen = watch(name, bots, |_, _, _, _| {});
        let plain = seen
            .notes
            .iter()
            .filter(|n| matches!(n, Note::PlainMove { .. }))
            .count() as u64;
        assert_eq!(plain, seen.counts.aimless_moves, "{name}");
        total += plain;
        // A game of this length has a whole round of cards committed in each of the four turns.
        assert!(
            seen.counts.commits.iter().all(|c| *c >= 5),
            "{name}: {:?}",
            seen.counts.commits
        );
        assert!(seen.counts.attack_commits.iter().sum::<u64>() > 0, "{name}");
    }
    assert!(total >= 12, "P in the four games: {total}");
    // The ones the notebook names, in game 34bff (Ursafar's Claws that Catch and Brogan's Onslaught).
    let seen = watch("34bff6e70583", &BOTS_34BFF, |_, _, _, _| {});
    let spent = |hero: &str, card: &str, round: u16, turn: u8| {
        let h = seen.hero(hero);
        seen.notes.iter().any(|n| {
            matches!(n, Note::PlainMove { hero, round: r, turn: t, .. }
                if *hero == h && (*r, *t) == (round, turn) && seen.card_id(n) == card)
        })
    };
    assert!(spent("hero_ursafar", "claws_that_catch", 1, 3));
    assert!(spent("hero_brogan", "onslaught", 1, 4));
    assert!(spent("hero_dodger", "dread_razor", 2, 2));
}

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

/// A skill a bot played in a recorded game: who, when, with which card, whether the engine's menu
/// (with the offer filter of today) offers it, and whether the rehearsal calls it idle.
#[derive(Debug)]
struct Pick {
    hero: String,
    round: u16,
    turn: u8,
    card: String,
    offered: bool,
    idle: bool,
}

fn skill_picks(name: &str, bots: &[&str]) -> Vec<Pick> {
    let mut picks = Vec::new();
    watch(name, bots, |game, st, record, hero| {
        let Some(request) = st
            .request
            .as_ref()
            .filter(|r| r.kind == ReqKind::ChooseAction)
        else {
            return;
        };
        let chosen = record
            .get("sel")
            .and_then(|sel| selection_from_json(game, st, hero, sel));
        if chosen != Some(Sel::Action(Action::Skill)) {
            return;
        }
        picks.push(Pick {
            hero: game.heroes[hero as usize].id.clone(),
            round: st.round,
            turn: st.turn,
            card: st.heroes[hero as usize]
                .current
                .map(|c| game.cards[c as usize].id.clone())
                .unwrap_or_default(),
            offered: request.options.contains(&Sel::Action(Action::Skill)),
            idle: blunder::skill_idle(game, st, hero),
        });
    });
    picks
}

/// The skills of the notebook that did nothing are not on the bot's menu any more, at the exact decision
/// of the real game (the recorded answer is still accepted: only the offer changes); the skills that were
/// useful, and Get Over Here with another unit to pull, still are.
#[test]
fn the_skills_that_did_nothing_are_not_offered_where_they_were_played() {
    let picks = skill_picks("34bff6e70583", &BOTS_34BFF);
    let at = |hero: &str, card: &str, round: u16, turn: u8| -> &Pick {
        picks
            .iter()
            .find(|p| p.hero == hero && p.card == card && (p.round, p.turn) == (round, turn))
            .unwrap_or_else(|| panic!("{hero} {card} {round}/{turn} was not played"))
    };
    // Get Over Here on an adjacent unit, with nothing else to pull (the pull moves zero hexes).
    for (round, turn) in [(5, 3), (7, 3)] {
        assert!(!at("hero_bain", "get_over_here", round, turn).offered);
    }
    // Darker Ritual with its coin condition false.
    for (round, turn) in [(5, 1), (7, 1)] {
        assert!(!at("hero_dodger", "darker_ritual", round, turn).offered);
    }
    // Death Trap with nobody to hit.
    for (round, turn) in [(1, 2), (2, 3), (4, 3), (5, 3)] {
        assert!(!at("hero_dodger", "death_trap", round, turn).offered);
    }
    // Another unit could be pulled (two hexes away): the skill stays, the blunder was the target.
    for (round, turn) in [(1, 4), (2, 1)] {
        assert!(at("hero_bain", "get_over_here", round, turn).offered);
    }
    // And a skill with a real effect stays on the menu: Bain pulling a hero three hexes away, Ursafar's roar.
    assert!(at("hero_bain", "get_over_here", 3, 2).offered);
    assert!(at("hero_ursafar", "angry_roar", 1, 2).offered);
}

/// In the four games against humans, the engine's menu agrees with the rehearsal on every skill a bot
/// played: it is offered exactly when the skill does something. The useful ones are all still there.
#[test]
fn the_menu_keeps_every_useful_skill_the_bots_played() {
    let games: [(&str, &[&str]); 4] = [
        ("34bff6e70583", &BOTS_34BFF),
        (
            "41e5a8172cbe",
            &["hero_brogan", "hero_rowenna", "hero_xargatha"],
        ),
        (
            "9d432a79c6de",
            &["hero_takahide", "hero_garrus", "hero_whisper"],
        ),
        (
            "945212ee020c",
            &["hero_brogan", "hero_rowenna", "hero_sabina"],
        ),
    ];
    let (mut offered, mut hidden) = (0, 0);
    for (name, bots) in games {
        for pick in skill_picks(name, bots) {
            assert_eq!(pick.offered, !pick.idle, "{name}: {pick:?}");
            if pick.offered {
                offered += 1;
            } else {
                hidden += 1;
            }
        }
    }
    assert!(offered >= 30, "useful skills played: {offered}");
    assert!(hidden >= 10, "skills hidden by the filter: {hidden}");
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
