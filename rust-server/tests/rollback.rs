//! The session's undo (`ROLLBACK`): snapshot, anchor, `can_rollback` and freezing.
//!
//! It does not check against Python (that is for the probe, `tools/servidor/`): it checks what the rule
//! promises. A policy that only depends on the request (and on the round and turn) always answers the same,
//! so going back to the anchor and answering again must give the same end of game. That catches a snapshot
//! that does not restore everything.

use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, Phase, State, create_game};
use goa2::domain::view::{self, Viewer};
use goa2::domain::wire::{Events, selection_json};
use goa2::engine::context::Key;
use goa2::engine::session::{CommandError, GameOptions, ResultType, Session};
use goa2::engine::{Player, ReqKind, Sel};
use serde_json::{Value, json};

/// FNV-1a: what decides the answer comes only from what the player sees.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// xorshift64*: decides only where to undo, and never influences the game.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) % n
    }
}

/// What a game leaves to check.
struct Played {
    /// The view with no secret (`Viewer::All`) at the end of the game.
    end: Value,
    decisions: u32,
    /// Requests with `can_rollback`.
    advertised: u32,
    rollbacks: u32,
}

#[derive(Copy, Clone, PartialEq)]
enum Mode {
    /// Without undo (training and the games without the option).
    Off,
    /// Snapshot on, nobody undoes.
    On,
    /// Snapshot on and `ROLLBACK` on one of every 3 requests that offer it.
    Rolling,
}

fn setup(red: &[&str], blue: &[&str], seed: u128) -> (Game, State) {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, &heroes, red, blue, GameType::Quick, seed).unwrap();
    st.events = Events::on();
    (game, st)
}

/// The request without what the session adds (`request_id` and `can_rollback`).
fn without_id(request: &Value) -> Value {
    let mut r = request.clone();
    let fields = r.as_object_mut().unwrap();
    fields.remove("request_id");
    fields.remove("can_rollback");
    r
}

/// Who plays in planning: the first hero with no commitment.
fn planner(st: &State) -> u8 {
    (0..st.heroes.len() as u8)
        .find(|h| !st.pending_inputs.iter().any(|(p, _)| p == h))
        .unwrap()
}

/// Plays a card (the one chosen by `pick` among those in the hand) or passes, through the session.
fn plan(game: &Game, st: &mut State, session: &mut Session, pick: impl Fn(&[String]) -> usize) {
    let hero = planner(st);
    let hand: Vec<String> = st.heroes[hero as usize]
        .hand
        .iter()
        .map(|c| game.cards[*c as usize].id.clone())
        .collect();
    let result = if hand.is_empty() {
        session.pass_turn(game, st, hero)
    } else {
        session.commit_card(game, st, hero, &hand[pick(&hand)])
    };
    result.unwrap();
}

/// Who answers and what they answer (the JSON's `selection`), for the request's `pick` option
/// (`pick` beyond the options is skipping).
fn answer(game: &Game, st: &State, pick: usize) -> (u8, Value) {
    let request = st.request.as_ref().unwrap();
    let option = request.options.get(pick).copied();
    let selection = match option {
        Some(Sel::Card(c)) if request.kind == ReqKind::UpgradePhase => {
            let owner = game.card_owner(c).unwrap();
            json!({"hero_id": game.heroes[owner as usize].id, "card_id": game.cards[c as usize].id})
        }
        Some(o) => selection_json(game, st, &o),
        None => json!("SKIP"),
    };
    let hero = match (request.player, option) {
        (Player::Hero(h), _) => h,
        (_, Some(Sel::Entity(e))) if st.hero_of(e).is_some() => st.hero_of(e).unwrap(),
        (_, Some(Sel::Card(c))) => game.card_owner(c).unwrap_or(0),
        (Player::Team(t), _) => game.heroes.iter().position(|h| h.team == t).unwrap() as u8,
        _ => 0,
    };
    (hero, selection)
}

fn play(red: &[&str], blue: &[&str], seed: u128, mode: Mode) -> Played {
    let (game, mut st) = setup(red, blue, seed);
    let options = GameOptions {
        undo: mode != Mode::Off,
    };
    let mut session = Session::new(&game, &st, options);
    let mut rng = Rng(seed as u64 | 1);
    let mut played = Played {
        end: Value::Null,
        decisions: 0,
        advertised: 0,
        rollbacks: 0,
    };
    while st.phase != Phase::GameOver {
        assert!(played.decisions < 50_000, "game with no end");
        played.decisions += 1;
        if st.phase == Phase::Planning {
            let (round, turn) = (st.round, st.turn);
            plan(&game, &mut st, &mut session, |hand| {
                fnv(&format!("{hand:?}{round}{turn}")) as usize % hand.len()
            });
            continue;
        }
        let request = session.input_request(&game, &st).unwrap();
        let live = st.request.as_ref().unwrap();
        let (can_rollback, player) = (live.can_rollback, live.player);
        let n = live.options.len() + usize::from(live.can_skip);
        assert_eq!(
            request.get("can_rollback").is_some(),
            can_rollback,
            "the JSON and the engine's request disagree"
        );
        if can_rollback {
            assert!(
                mode != Mode::Off,
                "without the option, no request offers undo"
            );
            played.advertised += 1;
        }
        if mode == Mode::Rolling && can_rollback && rng.below(3) == 0 {
            let Player::Hero(hero) = player else {
                panic!("undo is only offered to the turn's owner");
            };
            let result = session.rollback(&game, &mut st, hero).unwrap();
            assert_eq!(result.result_type, ResultType::InputNeeded);
            let back = result.input_request.unwrap();
            assert_eq!(back.get("can_rollback"), Some(&json!(true)));
            // Undo again, without playing anything: the same request, with the same id and the same table.
            let table = view::build(&game, &st, Viewer::All);
            let again = session.rollback(&game, &mut st, hero).unwrap();
            assert_eq!(again.input_request.unwrap(), back);
            assert_eq!(view::build(&game, &st, Viewer::All), table);
            played.rollbacks += 2;
            continue;
        }
        // Without the option, `ROLLBACK` is refused with Python's text.
        if let (Mode::Off, Player::Hero(h), Some(_)) = (mode, player, st.current_actor) {
            let err = session.rollback(&game, &mut st, h).unwrap_err();
            assert_eq!(err, CommandError::NoRollbackSnapshot);
            assert_eq!(err.to_string(), "No rollback snapshot available");
        }
        let key = format!("{}{}{}", without_id(&request), st.round, st.turn);
        let (hero, selection) = answer(&game, &st, fnv(&key) as usize % n);
        let id = request["request_id"].as_str().unwrap();
        session
            .submit(&game, &mut st, hero, id, &selection)
            .unwrap_or_else(|e| panic!("answer refused ({e}): {selection}"));
    }
    played.end = view::build(&game, &st, Viewer::All);
    played
}

const TABLES: [(&[&str], &[&str]); 3] = [
    (&["Arien"], &["Brogan"]),
    (&["Rowenna"], &["Misa"]),
    (&["Arien", "Rowenna"], &["Brogan", "Misa"]),
];

#[test]
fn the_photo_does_not_change_the_game() {
    for (red, blue) in TABLES {
        for seed in 1..=4 {
            let off = play(red, blue, seed, Mode::Off);
            let on = play(red, blue, seed, Mode::On);
            assert_eq!(off.advertised, 0, "off never offers undo");
            assert!(on.advertised > 0, "on offers undo");
            assert_eq!(off.decisions, on.decisions);
            assert_eq!(off.end, on.end, "{red:?} x {blue:?}, seed {seed}");
        }
    }
}

#[test]
fn rolling_back_and_answering_again_ends_the_same_game() {
    for (red, blue) in TABLES {
        for seed in 1..=4 {
            let straight = play(red, blue, seed, Mode::On);
            let rolled = play(red, blue, seed, Mode::Rolling);
            assert!(rolled.rollbacks > 0, "the test must really undo");
            assert_eq!(
                straight.end, rolled.end,
                "{red:?} x {blue:?}, seed {seed}: undo changed the end of the game"
            );
        }
    }
}

/// A frozen undo (automatic choice) denies `ROLLBACK`, does not offer `can_rollback` and
/// skips the confirm request, until the end of the hero's resolution (the engine erases the mark).
#[test]
fn a_frozen_undo_is_refused_and_not_offered() {
    let (game, mut st) = setup(&["Arien"], &["Brogan"], 3);
    let mut session = Session::new(&game, &st, GameOptions { undo: true });
    // `frozen`: I froze and the mark is still standing; `thawed`: the resolution ended and it went back to offering.
    let (mut frozen, mut thawed) = (false, false);
    let mut decisions = 0;
    while st.phase != Phase::GameOver {
        decisions += 1;
        assert!(decisions < 50_000);
        if st.phase == Phase::Planning {
            plan(&game, &mut st, &mut session, |_| 0);
            continue;
        }
        let request = session.input_request(&game, &st).unwrap();
        let offered = request.get("can_rollback").is_some();
        if frozen && !st.ctx.truthy(Key::RollbackFrozen) {
            (frozen, thawed) = (false, true);
        }
        if frozen {
            assert!(!offered, "frozen: nothing offers undo: {request}");
            assert_ne!(request["prompt"], "Confirm your action.");
        } else if thawed {
            // The resolution passed: the undo comes back on the next turn.
            if offered {
                break;
            }
        } else if offered && request["type"] != "CHOOSE_ACTION" {
            // In the middle of an action: the request that already went out keeps the `can_rollback`; the
            // `ROLLBACK` and the later requests do not have it.
            session.freeze_rollback(&mut st);
            frozen = true;
            let Player::Hero(h) = st.request.as_ref().unwrap().player else {
                panic!("action request with no owner");
            };
            let err = session.rollback(&game, &mut st, h).unwrap_err();
            assert_eq!(err.to_string(), "No rollback snapshot available");
        }
        let (hero, selection) = answer(&game, &st, 0);
        let id = request["request_id"].as_str().unwrap();
        session
            .submit(&game, &mut st, hero, id, &selection)
            .unwrap();
    }
    assert!(thawed, "the freeze ends with the resolution");
}
