//! Rust's random bot: the round cap ends a game that has no winner.

mod support;

use goa2_bot::{Limits, RandomBot, Reason, play};
use support::{heroes, start};

/// The conductor's contract with the round cap: it stops without giving a winner and leaves the game where it stopped.
#[test]
fn the_round_cap_stops_a_game_without_a_winner() {
    let heroes = heroes();
    let (game, mut st, seed) = start(
        &heroes,
        &serde_json::json!({
            "name": "teto", "world_seed": 970001, "map": "forgotten_island", "game_type": "LONG",
            "red": ["Arien"], "blue": ["Brogan"],
        }),
    );
    let mut bot = RandomBot::for_game(&game, seed);
    let limits = Limits {
        max_rounds: Some(3),
        ..Limits::default()
    };
    let outcome = play(&game, &mut st, &mut bot, limits, &mut ()).expect("plays");
    assert_eq!(outcome.reason, Reason::MaxRounds);
    assert_eq!(outcome.winner, None);
    assert_eq!(outcome.rounds, 4, "round 1 plus 3");
}
