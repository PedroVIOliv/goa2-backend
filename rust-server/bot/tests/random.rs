//! Rust's random bot plays **from the seed alone** and the list of moves comes out equal to
//! Python's, move by move (`tests/fixtures/bot/aleatorio.jsonl.gz`, recorded by
//! `tools/conferencia/bot/gravar_aleatorio.py`).
//!
//! It proves together: the creation of the game from the seed, the loop and the conductor (`play`), the `RandomBot` and the
//! order of the draws (each generator has to have spent the same 32-bit words as Python).

mod support;

use goa2::domain::board::Team;
use goa2_bot::moves::moves_json;
use goa2_bot::{Limits, MoveLog, RandomBot, Reason, Winner, play};
use serde_json::Value;
use support::{first_difference, heroes, lines, meta, start};

#[test]
fn random_games_from_the_seed_alone_equal_the_python_ones() {
    let heroes = heroes();
    let recorded = lines("aleatorio.jsonl.gz");
    assert!(recorded.len() > 1, "no recorded games");
    assert_eq!(recorded[0]["type"], "header");
    let mut played = 0;
    let mut moves_total = 0;
    for rec in &recorded[1..] {
        let name = rec["name"].as_str().expect("name");
        let (game, mut st, seed) = start(&heroes, rec);
        let mut bot = RandomBot::for_game(&game, seed);
        let mut log = MoveLog::default();
        let limits = Limits {
            max_rounds: Some(rec["max_rounds"].as_u64().expect("rounds") as u16),
            ..Limits::default()
        };
        let outcome = play(&game, &mut st, &mut bot, limits, &mut log)
            .unwrap_or_else(|e| panic!("{name}: {e}"));

        let mine = moves_json(&game, &st, &log.0);
        let mine = mine.as_array().expect("list");
        let theirs = meta(rec["dir"].as_str().expect("folder"));
        let theirs = theirs["moves"].as_array().expect("moves");
        if let Some(diff) = first_difference(mine, theirs) {
            panic!("{name}: {diff}");
        }
        assert_eq!(
            mine.len() as u64,
            rec["decisions"].as_u64().expect("n"),
            "{name}"
        );

        // The result: how the game ended, who won and in which round.
        assert_eq!(outcome.reason, Reason::GameOver, "{name}");
        assert_eq!(rec["reason"], "game_over", "{name}");
        assert_eq!(
            u64::from(outcome.rounds),
            rec["rounds"].as_u64().expect("r"),
            "{name}"
        );
        assert_eq!(
            u64::from(outcome.turns),
            rec["turns"].as_u64().expect("t"),
            "{name}"
        );
        let winner = match outcome.winner {
            Some(Winner::Team(Team::Red)) => "RED".to_string(),
            Some(Winner::Team(Team::Blue)) => "BLUE".to_string(),
            Some(Winner::Hero(h)) => game.heroes[h as usize].id.clone(),
            None => panic!("{name}: game ended without a winner"),
        };
        assert_eq!(Value::from(winner), rec["winner"], "{name}");

        // The same order of draws: each hero spent the same words of the generator.
        let words: Vec<u64> = (0..game.heroes.len() as u8)
            .map(|h| bot.words_drawn(h))
            .collect();
        let recorded_words: Vec<u64> = rec["words"]
            .as_array()
            .expect("words")
            .iter()
            .map(|w| w.as_u64().expect("n"))
            .collect();
        assert_eq!(words, recorded_words, "{name}: draw words per hero");
        played += 1;
        moves_total += mine.len();
    }
    eprintln!("{played} random games equal to Python's, {moves_total} moves");
    assert!(played >= 8);
}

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
