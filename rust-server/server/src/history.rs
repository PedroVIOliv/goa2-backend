//! `GET /games/{id}/overrides/history`: the list of decisions in the log, so the "Rewind" tab shows
//! where to go back to (`goa2/server/routes_overrides.py`).
//!
//! Each line's text (`label`) goes through the same face-down card filter as the view: whoever sees does not
//! read the name of a card that is still a secret to them. The omniscient viewer never gets
//! here. `index` is the raw position in the decision list (the space in which the rewind's `to` applies).

use goa2::domain::state::{Game, State};
use goa2::domain::visibility::card_visible_to;
use goa2::engine::overrides::{find_op, summarize};
use goa2::engine::replay::effective_indices;
use goa2::engine::session::py_repr;
use serde_json::{Map, Value, json};
use std::collections::HashSet;

/// `repr()` of a JSON value as Python would write it (`sel!r` of a choice's label).
fn py_repr_value(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => py_repr(s),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", py_repr(k), py_repr_value(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// `str()` of a JSON value (the `{hero}` and the `{d.get('to')}` of the f-string).
fn py_str(value: Option<&Value>, default: &str) -> String {
    match value {
        None => default.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => py_repr_value(v),
    }
}

/// `_card_label`: the card's name if `viewer` can see it now, otherwise "a card".
fn card_label(game: &Game, st: &State, card_id: &str, viewer: Option<u8>) -> String {
    let Some(card) = game.card_by_id(card_id) else {
        return card_id.to_string();
    };
    match card_visible_to(game, st, card, viewer) {
        Some(false) => "a card".into(),
        Some(true) => game.cards[card as usize].name.clone(),
        None => card_id.to_string(),
    }
}

/// `_decision_label`. `viewer` is the hero who looks (`None`, the spectator).
fn decision_label(game: &Game, st: &State, d: &Value, viewer: Option<u8>) -> String {
    let kind = d.get("type").and_then(Value::as_str).unwrap_or("?");
    let hero = py_str(d.get("hero"), "?");
    match kind {
        "commit" => {
            let card = d.get("card").and_then(Value::as_str).unwrap_or("");
            format!("{hero} committed {}", card_label(game, st, card, viewer))
        }
        "pass" => format!("{hero} passed"),
        "uncommit" => format!("{hero} took back a committed card"),
        "finish_planning" => format!("{hero} finished planning"),
        "input" => {
            let sel = d.get("sel").unwrap_or(&Value::Null);
            if let Some(map) = sel.as_object()
                && map.contains_key("card_id")
            {
                let mine = viewer.is_some_and(|v| {
                    map.get("hero_id").and_then(Value::as_str)
                        == Some(game.heroes[v as usize].id.as_str())
                });
                return if mine {
                    let card = map.get("card_id").and_then(Value::as_str).unwrap_or("");
                    format!("{hero} upgraded to {}", card_label(game, st, card, viewer))
                } else {
                    format!("{hero} upgraded a card")
                };
            }
            let hidden = sel.as_str().is_some_and(|s| {
                game.card_by_id(s)
                    .is_some_and(|c| card_visible_to(game, st, c, viewer) == Some(false))
            });
            let shown = if hidden {
                py_repr("a hidden card")
            } else {
                py_repr_value(sel)
            };
            format!("{hero} chose {shown}")
        }
        "rollback" => format!("{hero} rolled back their action"),
        "cheat_gold" => format!(
            "{hero} gained {} gold (cheat)",
            py_str(d.get("amount"), "None")
        ),
        "timer_timeout" => format!("Automatic decision for {hero} (timer expired)"),
        // The readable summary of the override (`summarize_op`); without it (unknown operation, arguments
        // that are not an object) only the operation name counts.
        "ov_patch" | "ov_unstick" => {
            let empty = json!({});
            let summary = d
                .get("op")
                .and_then(Value::as_str)
                .and_then(find_op)
                .and_then(|op| summarize(op, d.get("args").unwrap_or(&empty)));
            match summary {
                Some(text) => format!("Override: {text}"),
                None => format!("Override: {}", py_str(d.get("op"), "None")),
            }
        }
        "ov_rewind" => format!(
            "The table rewound the game to decision {}",
            py_str(d.get("to"), "None")
        ),
        other => other.to_string(),
    }
}

/// The response body: `{total, decisions: [{index, type, round, turn, hero_id, label,
/// superseded}]}`.
pub fn build(game: &Game, st: &State, decisions: &[Value], viewer: Option<u8>) -> Value {
    // A log with a rewind that does not resolve has no way to say what is dead: nothing is marked.
    let live: HashSet<usize> = effective_indices(decisions, decisions.len())
        .map(|v| v.into_iter().collect())
        .unwrap_or_else(|_| (0..decisions.len()).collect());
    let entries: Vec<Value> = decisions
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let kind = d.get("type").and_then(Value::as_str);
            let mut m = Map::new();
            m.insert("index".into(), json!(i));
            m.insert("type".into(), json!(py_str(d.get("type"), "?")));
            m.insert("round".into(), d.get("r").cloned().unwrap_or(Value::Null));
            m.insert("turn".into(), d.get("t").cloned().unwrap_or(Value::Null));
            m.insert(
                "hero_id".into(),
                d.get("hero").cloned().unwrap_or(Value::Null),
            );
            m.insert("label".into(), json!(decision_label(game, st, d, viewer)));
            m.insert(
                "superseded".into(),
                json!(!live.contains(&i) && kind != Some("ov_rewind")),
            );
            Value::Object(m)
        })
        .collect();
    json!({"total": decisions.len(), "decisions": entries})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_follows_python() {
        assert_eq!(py_repr_value(&json!("minion_4")), "'minion_4'");
        assert_eq!(py_repr_value(&json!(3)), "3");
        assert_eq!(py_repr_value(&json!(null)), "None");
        assert_eq!(
            py_repr_value(&json!({"q": 1, "r": -2, "s": 1})),
            "{'q': 1, 'r': -2, 's': 1}"
        );
        assert_eq!(py_repr_value(&json!(["a", true])), "['a', True]");
        assert_eq!(py_repr_value(&json!("it's")), "\"it's\"");
    }
}
