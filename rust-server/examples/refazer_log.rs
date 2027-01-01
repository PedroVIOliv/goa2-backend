//! Redoes a game from a decision log (`replays/<id>.jsonl`, Python's format) and
//! prints the state where it ends: the engine's `digest` and the open request.
//!
//! It is the Rust side of the crossed log (`tools/servidor/cruzar_log.py`): a log recorded by Python must
//! be redone here to the same state, and one recorded by the Rust server, in Python.
//!
//! Usage: `refazer_log <log.jsonl>`; the output is a line of JSON.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::digest;
use goa2::engine::replay::{self, Setup, is_decision};
use goa2::engine::session::GameOptions;
use serde_json::{Value, json};
use std::process::ExitCode;

fn run(path: &str) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().ok_or("empty log")?;
    let setup = Setup::parse(first).map_err(|e| e.to_string())?;
    let mut decisions = Vec::new();
    for (n, line) in lines.enumerate() {
        let record: Value =
            serde_json::from_str(line).map_err(|e| format!("line {}: {e}", n + 2))?;
        if is_decision(&record) {
            decisions.push(record);
        }
    }
    let board = Board::builtin(&setup.map).map_err(|e| e.to_string())?;
    let all = heroes().map_err(|e| e.to_string())?;
    let r = replay::restore(&setup, &decisions, board, &all, GameOptions { undo: true })
        .map_err(|e| e.to_string())?;
    let mut request = r
        .session
        .input_request(&r.game, &r.st)
        .unwrap_or(Value::Null);
    // The `request_id` is drawn in each engine and `can_rollback` is a mark of the live server: only the
    // request's content counts.
    if let Value::Object(map) = &mut request {
        map.remove("request_id");
        map.remove("can_rollback");
    }
    Ok(json!({
        "decisions": decisions.len(),
        "rewinds": replay::count_rewinds(&decisions),
        "digest": digest(&r.game, &r.st),
        "request": request,
    }))
}

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: refazer_log <log.jsonl>");
        return ExitCode::from(2);
    };
    match run(&path) {
        Ok(out) => {
            println!("{out}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("refazer_log: {why}");
            ExitCode::FAILURE
        }
    }
}
