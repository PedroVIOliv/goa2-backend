//! Bot M3: the request's numbers (`Request::context` and `Request::option_info`) have their own switch,
//! separate from event collection.
//!
//! The same recorded game is redone with the switch off (the default, like training and the search), with only
//! the numbers (`Events::numbers_only`, what the rule of thumb uses) and with everything on (the live
//! game). Off, the request is born without numbers; with only them, it is born with the same ones as the live game and
//! still nobody collects events; and the three games have the same moves.

mod support;

use goa2::domain::state::{Game, State};
use goa2::domain::wire::Events;
use goa2_bot::tape::Tape;
use goa2_bot::{Limits, Move, MoveLog, Observer, play};
use support::{heroes, lines, recorded, start};

/// Stores, per request decision, what the request carried of numbers, and the moves.
#[derive(Default)]
struct Numbers {
    per_request: Vec<String>,
    moves: MoveLog,
}

impl Observer for Numbers {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        if let Some(r) = st.request.as_ref() {
            self.per_request
                .push(format!("{:?} {:?}", r.context, r.option_info));
        }
        self.moves.decision(game, st, mv);
    }
}

fn run(events: Events) -> (Numbers, bool) {
    let heroes = heroes();
    let games = lines("regra-de-bolso.jsonl.gz");
    let rec = &games[1];
    let (game, mut st, _) = start(&heroes, rec);
    st.events = events;
    let mut tape = Tape::new(
        rec["decisions"]
            .as_array()
            .expect("decisions")
            .iter()
            .map(recorded)
            .collect(),
    );
    let mut seen = Numbers::default();
    let limits = Limits {
        max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    play(&game, &mut st, &mut tape, limits, &mut seen).expect("game");
    assert!(tape.mismatches.is_empty(), "{}", tape.mismatches.join("\n"));
    // `take_events` only returns something to whoever collects.
    let collected = !st.take_events().is_empty();
    (seen, collected)
}

#[test]
fn numbers_have_their_own_switch() {
    let (off, off_events) = run(Events::default());
    let (only, only_events) = run(Events::numbers_only());
    let (live, live_events) = run(Events::on());

    // Off, no request carries a number; nobody collects events.
    assert!(!off_events);
    assert!(
        off.per_request.iter().all(|r| r == "[] []"),
        "request with a number with the switch off"
    );
    // With only the numbers, the request carries the same ones as the live game and no event is collected.
    assert!(!only_events, "the numbers switch collected an event");
    assert!(live_events, "the live game stopped collecting events");
    assert!(
        only.per_request.iter().any(|r| r != "[] []"),
        "the game has no request with a number"
    );
    assert_eq!(only.per_request, live.per_request);
    assert_eq!(off.per_request.len(), only.per_request.len());
    // And the three play the same moves.
    assert_eq!(off.moves.0, only.moves.0);
    assert_eq!(off.moves.0, live.moves.0);
}
