//! The list of moves in the generator's `meta.json` format (`moves`).
//!
//! Reference: `_HeuristicChoiceRecorder.record_decision` in `automata/training/native_generation.py`:
//! `["PLANNING", hero, "COMMIT" | "FINISH" | "PASS", card or null]` and
//! `["INPUT", hero, request type, selection]`, where the selection is the option's `selection_value`,
//! `"SKIP"` or, in the upgrade, `{"hero_id": ..., "card_id": ...}`.

use crate::agent::{Answer, Move, Plan};
use goa2::domain::state::{Game, State};
use goa2::domain::wire::selection_json;
use serde_json::{Value, json};

/// A move as `meta.json` writes it. `st` only serves to give names to the units (the minions' and tokens'
/// ids do not change during the game, so the final state serves).
pub fn move_json(game: &Game, st: &State, mv: &Move) -> Value {
    match *mv {
        Move::Plan { hero, plan } => {
            let (kind, card) = match plan {
                Plan::Commit(c) => ("COMMIT", Some(game.cards[c as usize].id.as_str())),
                Plan::Finish => ("FINISH", None),
                Plan::Pass => ("PASS", None),
            };
            json!(["PLANNING", game.heroes[hero as usize].id, kind, card])
        }
        Move::Input { hero, kind, answer } => {
            let selection = match answer {
                Answer::Sel(sel) => selection_json(game, st, &sel),
                Answer::Skip => json!("SKIP"),
                Answer::Upgrade { hero, card } => json!({
                    "hero_id": game.heroes[hero as usize].id,
                    "card_id": game.cards[card as usize].id,
                }),
            };
            json!([
                "INPUT",
                game.heroes[hero as usize].id,
                kind.name(),
                selection
            ])
        }
    }
}

/// The whole list.
pub fn moves_json(game: &Game, st: &State, moves: &[Move]) -> Value {
    Value::Array(moves.iter().map(|m| move_json(game, st, m)).collect())
}
