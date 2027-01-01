//! A defect the step loop finds comes back as an `EngineError` all the way up to the session,
//! instead of panicking (`docs/pesquisa/bot-no-rust.md`, section 6.1).

use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game};
use goa2::engine::session::{CommandError, GameOptions, Session};
use goa2::engine::steps::Step;
use goa2::engine::{Frame, MAX_STEPS_PER_RUN, Player, try_process_stack, try_process_stack_until};
use goa2::error::EngineError;
use serde_json::json;

fn table() -> (Game, State) {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Quick, 1).unwrap()
}

/// `n` steps that do nothing: a stack that is long, not a loop that never ends.
fn quiet(n: usize) -> Vec<Frame> {
    (0..n).map(|_| Frame::from(Step::LogMessage)).collect()
}

#[test]
fn a_stack_past_the_step_cap_is_an_engine_error() {
    let (game, mut st) = table();
    st.stack.extend(quiet(MAX_STEPS_PER_RUN));
    assert_eq!(try_process_stack(&game, &mut st), Ok(()));
    assert!(st.stack.is_empty());

    st.stack.extend(quiet(MAX_STEPS_PER_RUN + 1));
    assert_eq!(
        try_process_stack(&game, &mut st),
        Err(EngineError::StackLoop)
    );
    // The same cap on the run that stops before a step.
    st.stack.clear();
    st.stack.extend(quiet(MAX_STEPS_PER_RUN + 1));
    assert_eq!(
        try_process_stack_until(&game, &mut st, |_, _| false),
        Err(EngineError::StackLoop)
    );
}

#[test]
fn the_session_returns_the_engine_error_instead_of_panicking() {
    let (game, mut st) = table();
    let mut session = Session::new(&game, &st, GameOptions::default());
    for hero in 0..2u8 {
        let card = st.heroes[hero as usize].hand[0];
        let id = game.cards[card as usize].id.clone();
        session.commit_card(&game, &mut st, hero, &id).unwrap();
    }
    // Resolution: the first to act is asked for an action. The junk goes right under the step that
    // is waiting, so it runs as soon as the answer is taken.
    let Player::Hero(actor) = st.request.as_ref().unwrap().player else {
        panic!("a hero acts first");
    };
    let top = st.stack.len() - 1;
    st.stack.splice(top..top, quiet(MAX_STEPS_PER_RUN + 1));
    assert_eq!(
        session.advance(&game, &mut st, actor, &json!("HOLD")).err(),
        Some(CommandError::Engine(EngineError::StackLoop))
    );
}
