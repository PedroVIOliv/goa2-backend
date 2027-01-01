//! Digest of a replay log: the final state and the whole event stream.
//!
//! It redoes the log decision by decision (as `replay::apply` does) and keeps what each command
//! put out: the events, in order. The output is one line of JSON per file: the number of
//! decisions, the number of events, a hash of the event stream, the final state's `digest` and the
//! open request's kind, player and prompt. The hash covers every event's JSON, in order. A log
//! that stops replaying gets the digest of the state before the failing record, and `stopped` says
//! which record and why.
//!
//! The migration of a log to another rules version (`migrate_log`) keeps the final state and the
//! event stream, so the digest of the migrated log has to equal the old one's.
//!
//! Usage: `digest_log <log.jsonl[.gz]>...` (`--check <digests.json>` compares with a file
//! written by an earlier run and exits with an error on any difference).
//!
//! The dispatch below handles the record types that a played game has (`commit`, `pass`,
//! `uncommit`, `input`, `rollback`, `ov_rewind`); another type is an error, not a guess.

use flate2::read::GzDecoder;
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{Phase, digest};
use goa2::engine::replay::{self, Replayed, Setup, is_decision};
use goa2::engine::session::GameOptions;
use serde_json::{Value, json};
use std::io::Read;
use std::process::ExitCode;

/// FNV-1a over bytes: a fixed, dependency-free hash for the event stream.
struct Fnv(u64);

impl Fnv {
    fn new() -> Fnv {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn read_text(path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if path.ends_with(".gz") {
        let mut text = String::new();
        GzDecoder::new(bytes.as_slice())
            .read_to_string(&mut text)
            .map_err(|e| format!("{path}: {e}"))?;
        Ok(text)
    } else {
        String::from_utf8(bytes).map_err(|e| format!("{path}: {e}"))
    }
}

/// Applies one record and returns the events it put out.
fn apply(r: &mut Replayed, record: &Value) -> Result<Vec<Value>, String> {
    let Replayed { game, st, session } = r;
    let kind = record.get("type").and_then(Value::as_str).unwrap_or("?");
    let hero_id = record.get("hero").and_then(Value::as_str);
    let hero = || -> Result<u8, String> {
        let id = hero_id.ok_or_else(|| format!("{kind}: no hero"))?;
        game.heroes
            .iter()
            .position(|h| h.id == id)
            .map(|h| h as u8)
            .ok_or_else(|| format!("{kind}: hero {id} not found"))
    };
    let result = match kind {
        "commit" => {
            let card = record
                .get("card")
                .and_then(Value::as_str)
                .ok_or("commit: no card")?;
            session.commit_card(game, st, hero()?, card)
        }
        "pass" => session.pass_turn(game, st, hero()?),
        "uncommit" => session.uncommit_card(game, st, hero()?),
        "rollback" => session.rollback(game, st, hero()?),
        "input" => {
            let automatic = record
                .get("automatic")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let h = hero()?;
            if automatic && st.phase == Phase::Resolution {
                session.freeze_rollback(st);
            }
            let selection = record.get("sel").unwrap_or(&Value::Null);
            session.advance(game, st, h, selection)
        }
        other => return Err(format!("record type {other:?} is not handled by this tool")),
    };
    result.map(|r| r.events).map_err(|e| format!("{kind}: {e}"))
}

/// `want` is the earlier digest of the same log, when there is one (`--check`): a log that used to
/// stop replaying is judged by its prefix (it can go further now).
fn run(path: &str, want: Option<&Value>) -> Result<Value, String> {
    let text = read_text(path)?;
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
    let live = replay::effective_indices(&decisions, decisions.len()).map_err(|e| e.to_string())?;
    let mut r = replay::build(
        &setup,
        board,
        &all,
        GameOptions { undo: true },
        replay::count_rewinds(&decisions),
    )
    .map_err(|e| e.to_string())?;
    let (mut events, mut hash) = (0usize, Fnv::new());
    // A log that stops replaying is not fatal: the digest is of the state before the record that
    // fails, and the output says which record and why.
    let mut stopped = Value::Null;
    let old_prefix = want.filter(|w| !w["stopped"].is_null());
    let mut prefix_matches = false;
    for i in live {
        match apply(&mut r, &decisions[i]) {
            Ok(out) => {
                for event in out {
                    events += 1;
                    hash.write(event.to_string().as_bytes());
                    hash.write(b"\n");
                }
            }
            Err(why) => {
                stopped = json!({"decision": i, "why": why});
                break;
            }
        }
        if let Some(w) = old_prefix.filter(|_| !prefix_matches) {
            prefix_matches = w["events"] == json!(events)
                && w["events_hash"] == json!(format!("{:016x}", hash.0))
                && w["digest"] == digest(&r.game, &r.st);
        }
    }
    let request = r.session.input_request(&r.game, &r.st);
    let asked = request.as_ref().map(|q| {
        json!({
            "type": q.get("type"),
            "player": q.get("player_id"),
            "prompt": q.get("prompt"),
        })
    });
    Ok(json!({
        "file": std::path::Path::new(path).file_name().and_then(|n| n.to_str()),
        "decisions": decisions.len(),
        "rewinds": replay::count_rewinds(&decisions),
        "events": events,
        "events_hash": format!("{:016x}", hash.0),
        "digest": digest(&r.game, &r.st),
        "asked": asked,
        "stopped": stopped,
        "prefix_matches_the_old_digest": prefix_matches,
    }))
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let check = args
        .iter()
        .position(|a| a == "--check")
        .map(|i| {
            args.remove(i);
            args.remove(i)
        })
        .filter(|_| !args.is_empty());
    if args.is_empty() {
        eprintln!("usage: digest_log [--check <digests.json>] <log.jsonl[.gz]>...");
        return ExitCode::from(2);
    }
    let expected: Vec<Value> = match &check {
        None => Vec::new(),
        Some(path) => match read_text(path)
            .and_then(|t| serde_json::from_str(&t).map_err(|e| format!("{path}: {e}")))
        {
            Ok(v) => v,
            Err(why) => {
                eprintln!("digest_log: {why}");
                return ExitCode::FAILURE;
            }
        },
    };
    let name = |p: &str| {
        std::path::Path::new(p)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    };
    let mut out = Vec::new();
    for path in &args {
        let want = expected
            .iter()
            .find(|e| e["file"].as_str().map(str::to_string) == name(path));
        match run(path, want) {
            Ok(v) => out.push(v),
            Err(why) => {
                eprintln!("digest_log: {why}");
                return ExitCode::FAILURE;
            }
        }
    }
    if check.is_some() {
        let mut bad = 0;
        for got in &out {
            let want = expected.iter().find(|e| e["file"] == got["file"]);
            let same = want.is_some_and(|w| {
                if w["stopped"].is_null() {
                    ["events", "events_hash", "digest", "stopped"]
                        .iter()
                        .all(|k| w[*k] == got[*k])
                } else {
                    got["prefix_matches_the_old_digest"] == json!(true)
                }
            });
            println!("{} {}", if same { "ok  " } else { "FAIL" }, got["file"]);
            bad += usize::from(!same);
        }
        return if bad == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    println!("{}", Value::Array(out));
    ExitCode::SUCCESS
}
