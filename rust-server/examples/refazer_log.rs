//! Refaz uma partida a partir de um log de decisões (`replays/<id>.jsonl`, o formato do Python) e
//! imprime o estado em que ela termina: o `digest` do motor e o pedido em aberto.
//!
//! É o lado Rust do log cruzado (`tools/servidor/cruzar_log.py`): um log gravado pelo Python tem de
//! se refazer aqui no mesmo estado, e um gravado pelo servidor Rust, no Python.
//!
//! Uso: `refazer_log <log.jsonl>`; a saída é uma linha de JSON.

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
    let first = lines.next().ok_or("log vazio")?;
    let setup = Setup::parse(first).map_err(|e| e.to_string())?;
    let mut decisions = Vec::new();
    for (n, line) in lines.enumerate() {
        let record: Value =
            serde_json::from_str(line).map_err(|e| format!("linha {}: {e}", n + 2))?;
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
    // O `request_id` é sorteado em cada motor e `can_rollback` é marca do servidor ao vivo: só o
    // conteúdo do pedido conta.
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
        eprintln!("uso: refazer_log <log.jsonl>");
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
