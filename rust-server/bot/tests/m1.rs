//! Bot M1: B0's games (rule of thumb and search) redone by the conductor, following the recorded
//! moves, and at each decision the recorded options (raw order, including the planning hand and the
//! `UPGRADE_PHASE` offers) compared with Rust's.
//!
//! Python records, per decision, what the agent saw (`hand`, `opts`, `skip`, or each hero's
//! pairs in the upgrade) and what it answered. The `Tape` plays the answers and flags the first difference
//! in the offer with the decision number; at the end Rust's list of moves has to be the `meta.json`'s.

mod support;

use goa2_bot::moves::moves_json;
use goa2_bot::tape::Tape;
use goa2_bot::{Limits, MoveLog, Reason, play};
use serde_json::Value;
use support::{first_difference, heroes, lines, meta, recorded, start};

/// Redoes each game of a fixture through the conductor, guided by the recorded moves.
fn follow(file: &str) -> (usize, usize) {
    let heroes = heroes();
    let recorded_games = lines(file);
    assert_eq!(recorded_games[0]["type"], "header", "{file}");
    let (mut games, mut decisions) = (0, 0);
    for rec in &recorded_games[1..] {
        let name = rec["name"].as_str().expect("name");
        let (game, mut st, _) = start(&heroes, rec);
        let mut tape = Tape::new(
            rec["decisions"]
                .as_array()
                .expect("decisions")
                .iter()
                .map(recorded)
                .collect(),
        );
        let mut log = MoveLog::default();
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        let outcome = play(&game, &mut st, &mut tape, limits, &mut log);
        assert!(
            tape.mismatches.is_empty(),
            "{file} {name}: Rust offered what Python did not see:\n{}",
            tape.mismatches.join("\n")
        );
        let outcome = outcome.unwrap_or_else(|e| panic!("{file} {name}: {e}"));
        assert_eq!(tape.played(), tape.len(), "{file} {name}: decisions played");

        // Rust's list of moves is the `meta.json`'s (without the upgrade rehearsal's scores).
        let mine = moves_json(&game, &st, &log.0);
        let theirs: Vec<Value> = meta(rec["dir"].as_str().expect("folder"))["moves"]
            .as_array()
            .expect("moves")
            .iter()
            .map(|m| Value::Array(m.as_array().expect("move")[..4].to_vec()))
            .collect();
        if let Some(diff) = first_difference(mine.as_array().expect("list"), &theirs) {
            panic!("{file} {name}: {diff}");
        }

        // The end: a game finished with a winner, or cut by the round cap, as in Python.
        let ended = rec["winner"].is_string();
        assert_eq!(
            outcome.reason,
            if ended {
                Reason::GameOver
            } else {
                Reason::MaxRounds
            },
            "{file} {name}"
        );
        assert_eq!(
            u64::from(outcome.rounds),
            rec["rounds"].as_u64().expect("rounds"),
            "{file} {name}"
        );
        games += 1;
        decisions += tape.len();
    }
    (games, decisions)
}

#[test]
fn the_rule_of_thumb_games_replay_with_the_recorded_offers() {
    let (games, decisions) = follow("regra-de-bolso.jsonl.gz");
    assert_eq!(games, 16);
    eprintln!("rule of thumb: {games} games, {decisions} decisions");
}

#[test]
fn the_search_games_with_the_network_replay_with_the_recorded_offers() {
    let (games, decisions) = follow("busca-rede.jsonl.gz");
    assert_eq!(games, 5);
    eprintln!("search with the network: {games} games, {decisions} decisions");
}

#[test]
fn the_search_games_with_the_material_leaf_replay_with_the_recorded_offers() {
    let (games, decisions) = follow("busca-material.jsonl.gz");
    assert_eq!(games, 5);
    eprintln!("search with the material score: {games} games, {decisions} decisions");
}
