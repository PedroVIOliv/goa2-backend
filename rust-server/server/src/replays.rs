//! The replay viewer: a game's log read from disk and redone up to a position, with the
//! omniscient view (`goa2/server/routes_replays.py`).
//!
//! **Never touches the live game.** Reads `replays/<id>.jsonl`, redoes from the start with the engine
//! (`goa2::engine::replay`) on a separate thread and returns the `Viewer::All` view (`reveal_all`):
//! everyone's hands and face-down cards. That is why the routes only exist with `GOA2_REPLAY_API` or
//! `GOA2_ADMIN_TOKEN` (`config::Admin`), and the shared link, which shows the same view to someone who
//! is not an administrator, is a baked file of a game **that has already ended** (`shares.rs`).
//!
//! Python keeps up to 8 redone cursors in memory; here there is no cache: redoing costs 3 to 15
//! microseconds per decision, and a stored `State` is memory with no cap per request.

use crate::store::{self, Log};
use goa2::data::HeroDef;
use goa2::domain::board::{Board, Team};
use goa2::domain::state::{Game, State};
use goa2::domain::view::{self, Viewer};
use goa2::engine::clock::TimeControl;
use goa2::engine::replay::{self, ReplayError};
use goa2::engine::session::GameOptions;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// A JSON object that stores each value as the text that came: the key order and the large
/// numbers come out exactly as they went in. Needed because the game seed is 128 bits and
/// `serde_json`'s `Value` only stores numbers up to 64.
#[derive(Debug, Default)]
pub struct RawObject(Vec<(String, Box<RawValue>)>);

impl RawObject {
    pub fn parse(text: &str) -> Result<RawObject, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn get(&self, key: &str) -> Option<&RawValue> {
        self.0
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| &**v)
    }

    /// The value as a `Value`, for the small fields (never the seed).
    pub fn value(&self, key: &str) -> Option<Value> {
        self.get(key)
            .and_then(|v| serde_json::from_str(v.get()).ok())
    }

    pub fn push(&mut self, key: &str, value: Box<RawValue>) {
        self.0.push((key.to_string(), value));
    }
}

/// The JSON text of a value, as a `Box<RawValue>`.
pub fn raw<T: Serialize>(value: &T) -> Box<RawValue> {
    serde_json::value::to_raw_value(value).unwrap_or_else(|_| RawValue::NULL.to_owned())
}

impl<'de> Deserialize<'de> for RawObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RawObject, D::Error> {
        struct Items;
        impl<'de> Visitor<'de> for Items {
            type Value = RawObject;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<RawObject, A::Error> {
                let mut items = Vec::new();
                while let Some(entry) = map.next_entry::<String, Box<RawValue>>()? {
                    items.push(entry);
                }
                Ok(RawObject(items))
            }
        }
        deserializer.deserialize_map(Items)
    }
}

impl Serialize for RawObject {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

/// A game id that becomes a file name: Python refuses `/`, `\` and anything that starts with `.`
/// (`_replay_candidate_path`); here also the empty text and the null byte.
pub fn safe_id(id: &str) -> bool {
    !id.is_empty() && !id.contains(['/', '\\', '\0']) && !id.starts_with('.')
}

/// A game's whole log: the header as it was written and the decisions.
pub struct Loaded {
    pub header: RawObject,
    pub log: Log,
}

pub enum LoadError {
    /// There is no file.
    Missing,
    /// The file cannot be read (no header, a line that is not JSON...): 422 with the text.
    Bad(String),
}

pub fn load(path: &Path) -> Result<Loaded, LoadError> {
    if !path.is_file() {
        return Err(LoadError::Missing);
    }
    let log = store::read_log(path).map_err(LoadError::Bad)?;
    let header = RawObject::parse(&log.header).map_err(|e| LoadError::Bad(e.to_string()))?;
    Ok(Loaded { header, log })
}

/// `{index, type, r, t, hero, card, sel}` of a decision: what the viewer shows of each one.
pub fn decision_summary(index: usize, d: &Value) -> Value {
    let field = |key: &str| d.get(key).cloned().unwrap_or(Value::Null);
    json!({
        "index": index,
        "type": field("type"),
        "r": field("r"),
        "t": field("t"),
        "hero": field("hero"),
        "card": field("card"),
        "sel": field("sel"),
    })
}

/// `GET /replays/{id}`: the header and the list of **raw** decisions (with the `ov_rewind`s).
#[derive(Serialize)]
pub struct Meta<'a> {
    pub setup: &'a RawObject,
    pub decisions: Vec<Value>,
}

pub fn meta(loaded: &Loaded) -> Meta<'_> {
    Meta {
        setup: &loaded.header,
        decisions: loaded
            .log
            .decisions
            .iter()
            .enumerate()
            .map(|(i, d)| decision_summary(i, d))
            .collect(),
    }
}

/// `index_for_round_turn`: how many decisions to apply to reach the start of round `round` (and of
/// turn `turn`): the position of the first decision at that moment or after it; past the end, the
/// list's length.
pub fn index_for_round_turn(decisions: &[Value], round: i64, turn: Option<i64>) -> usize {
    let at_or_after = |d: &Value| {
        let r = d.get("r").and_then(Value::as_i64).unwrap_or(0);
        if r != round {
            return r > round;
        }
        match turn {
            None => true,
            Some(turn) => d.get("t").and_then(Value::as_i64).unwrap_or(0) >= turn,
        }
    };
    decisions
        .iter()
        .position(at_or_after)
        .unwrap_or(decisions.len())
}

/// `GET /replays`: one line per log, from newest to oldest. Reads each file as a stream (the
/// header and the line count), keeping none whole; `cap` limits how many come out.
pub fn list(dir: &Path, cap: Option<usize>) -> Vec<RawObject> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(f64, RawObject)> = Vec::new();
    for path in entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
    {
        let Some(entry) = list_entry(&path) else {
            continue;
        };
        // `created_at or 0`: absent, null or zero count as 0.
        let created = entry
            .value("created_at")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        found.push((created, entry));
    }
    // Stable and descending: a tie stays in the order the folder listed, like `sort(reverse=True)`.
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let take = cap.unwrap_or(found.len());
    found.into_iter().take(take).map(|(_, e)| e).collect()
}

fn list_entry(path: &Path) -> Option<RawObject> {
    let mut lines = BufReader::new(File::open(path).ok()?).lines();
    let header = RawObject::parse(&lines.next()?.ok()?).ok()?;
    if header.value("type").as_ref().and_then(Value::as_str) != Some("setup") {
        return None;
    }
    // `sum(1 for line in fh if line.strip())`: every non-empty line after the header, including
    // the clock telemetry.
    let mut records = 0usize;
    for line in lines {
        if !line.ok()?.trim().is_empty() {
            records += 1;
        }
    }
    let stem = path.file_stem()?.to_str()?;
    let or = |key: &str, default: Value| {
        header
            .get(key)
            .map_or_else(|| raw(&default), ToOwned::to_owned)
    };
    let mut entry = RawObject::default();
    entry.push("game_id", or("game_id", json!(stem)));
    entry.push("map", or("map", Value::Null));
    entry.push("red", or("red", json!([])));
    entry.push("blue", or("blue", json!([])));
    entry.push("player_names", or("player_names", json!({})));
    entry.push("game_type", or("game_type", Value::Null));
    entry.push("cheats", or("cheats", json!(false)));
    entry.push("seed", or("seed", Value::Null));
    entry.push("engine", or("engine", Value::Null));
    entry.push("created_at", or("created_at", Value::Null));
    entry.push("num_decisions", raw(&records));
    Some(entry)
}

/// `winner_of(state) is not None`: the game has a winner (the lone hero or the team).
pub fn has_winner(st: &State) -> bool {
    st.individual_winner.is_some() || st.winner.is_some()
}

/// The `winner` of a position's body (`winner_of`): the id of the hero who won alone, otherwise the team
/// (`RED`/`BLUE`), otherwise `null`. It is the state's field, without looking at the phase.
pub fn winner_value(game: &Game, st: &State) -> Value {
    if let Some(hero) = st.individual_winner {
        return game
            .heroes
            .get(hero as usize)
            .map_or(Value::Null, |h| json!(h.id));
    }
    match st.winner {
        None => Value::Null,
        Some(Team::Red) => json!("RED"),
        Some(Team::Blue) => json!("BLUE"),
    }
}

/// `state_body`: `{view, position, winner}` of a position. The view is the omniscient one. The replay's
/// body and the share's come out of this function, so they are equal for the same index.
pub fn state_body(
    game: &Game,
    st: &State,
    index: usize,
    total: usize,
    time_control: Option<&TimeControl>,
) -> Value {
    let mut position = Map::with_capacity(4);
    position.insert("decision_index".into(), json!(index));
    position.insert("round".into(), json!(st.round));
    position.insert("turn".into(), json!(st.turn));
    position.insert("total_decisions".into(), json!(total));
    let mut body = Map::with_capacity(3);
    let mut view = view::build(game, st, Viewer::All);
    // `build_session_from_setup`: the replay keeps the clock rules for inspection (the view's `time_control`),
    // but not the clock itself (`clock` stays null).
    if let (Some(time_control), Some(fields)) = (time_control, view.as_object_mut()) {
        fields.insert("time_control".into(), time_control.to_json());
    }
    body.insert("view".into(), view);
    body.insert("position".into(), Value::Object(position));
    body.insert("winner".into(), winner_value(game, st));
    Value::Object(body)
}

/// The requested position: `?decision=N`, `?round=R[&turn=T]` or the end of the game.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Decision(i64),
    RoundTurn { round: i64, turn: Option<i64> },
    End,
}

impl Target {
    /// `decision` beats `round`, which beats the end; the index stays between 0 and `total`.
    pub fn index(self, decisions: &[Value]) -> usize {
        let total = decisions.len();
        let wanted = match self {
            Target::Decision(n) => n,
            Target::RoundTurn { round, turn } => {
                index_for_round_turn(decisions, round, turn) as i64
            }
            Target::End => total as i64,
        };
        wanted.clamp(0, total as i64) as usize
    }
}

/// `GET /replays/{id}/state`: redoes the game up to the position and returns the body. On error, the text of
/// Python's 422.
pub fn state_at(
    loaded: &Loaded,
    target: Target,
    board: Board,
    heroes: &[HeroDef],
) -> Result<Value, String> {
    let decisions = &loaded.log.decisions;
    let index = target.index(decisions);
    // `replay::rewind(.., to, ..)` is "the game after the first `to` raw records, with the
    // `ov_rewind`s resolved": the position of Python's cursor. The session has the undo on,
    // like Python's (`create_rollback_snapshots`), so the log's `rollback` can be redone.
    let replayed = replay::rewind(
        &loaded.log.setup,
        decisions,
        index,
        board,
        heroes,
        GameOptions { undo: true },
    )
    .map_err(|e| reconstruction_failed(index, &e))?;
    Ok(state_body(
        &replayed.game,
        &replayed.st,
        index,
        decisions.len(),
        loaded.log.setup.time_control.as_ref(),
    ))
}

/// The text of the 422 of a rebuild that failed.
pub fn reconstruction_failed(cursor: usize, error: &ReplayError) -> String {
    let at = match error {
        ReplayError::Record {
            index: Some(at), ..
        } => *at,
        _ => cursor,
    };
    format!("Replay reconstruction failed at decision {at}: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_raw_object_keeps_order_and_a_128_bit_seed() {
        let text = r#"{"v":1,"seed":340282366920938463463374607431768199110,"red":["Arien"],"created_at":1765180000.5}"#;
        let object = RawObject::parse(text).unwrap();
        assert_eq!(serde_json::to_string(&object).unwrap(), text);
        assert_eq!(object.value("red").unwrap(), json!(["Arien"]));
        assert_eq!(
            object.get("seed").unwrap().get(),
            "340282366920938463463374607431768199110"
        );
        assert!(object.get("nope").is_none());
    }

    #[test]
    fn round_and_turn_find_the_first_decision_at_or_after() {
        let d = |r: i64, t: i64| json!({"type": "pass", "r": r, "t": t});
        let log = vec![d(1, 1), d(1, 1), d(1, 2), d(2, 1), d(2, 3)];
        assert_eq!(index_for_round_turn(&log, 1, None), 0);
        assert_eq!(index_for_round_turn(&log, 1, Some(2)), 2);
        assert_eq!(index_for_round_turn(&log, 2, None), 3);
        // A moment that did not happen falls on the next decision, not at the end.
        assert_eq!(index_for_round_turn(&log, 2, Some(2)), 4);
        assert_eq!(index_for_round_turn(&log, 3, None), 5);
        assert_eq!(Target::Decision(99).index(&log), 5);
        assert_eq!(Target::Decision(-4).index(&log), 0);
        assert_eq!(Target::End.index(&log), 5);
        assert_eq!(
            Target::RoundTurn {
                round: 2,
                turn: None
            }
            .index(&log),
            3
        );
    }

    #[test]
    fn ids_that_could_leave_the_folder_are_refused() {
        assert!(safe_id("abc123"));
        for bad in ["", ".hidden", "..", "a/b", "a\\b", "a\0b"] {
            assert!(!safe_id(bad), "{bad:?}");
        }
    }
}
