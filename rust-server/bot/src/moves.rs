//! A lista de lances no formato do `meta.json` do gerador (`moves`).
//!
//! Referência: `_HeuristicChoiceRecorder.record_decision` em `automata/training/native_generation.py`:
//! `["PLANNING", herói, "COMMIT" | "FINISH" | "PASS", carta ou null]` e
//! `["INPUT", herói, tipo do pedido, seleção]`, em que a seleção é o `selection_value` da opção,
//! `"SKIP"` ou, no upgrade, `{"hero_id": ..., "card_id": ...}`.

use crate::agent::{Answer, Move, Plan};
use goa2::domain::state::{Game, State};
use goa2::domain::wire::selection_json;
use serde_json::{Value, json};

/// Um lance como o `meta.json` o escreve. `st` serve só para dar nome às unidades (os ids dos
/// lacaios e das fichas não mudam durante a partida, então o estado final serve).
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

/// A lista inteira.
pub fn moves_json(game: &Game, st: &State, moves: &[Move]) -> Value {
    Value::Array(moves.iter().map(|m| move_json(game, st, m)).collect())
}
