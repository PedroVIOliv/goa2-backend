//! Migrates replay logs recorded under the fork's rules (version 12) to production's rules (version 11).
//!
//! The engine now follows production's question sequence. The fork never asked some questions
//! (NebKher's "Laugh diabolically?", a repeat that could do nothing), so a log of the fork has no
//! answer where production asks. The tool redoes the log with the bot-only offer filter on for every
//! seat (which is what the fork's rules amounted to) and, wherever the engine asks a question the
//! filter narrowed to a single option that the fork never asked (`Request::forced`), writes an `input`
//! record with that option in front of the record that follows. Everything else is copied as it is:
//! an answer is accepted whatever was offered, so the old answers still fit production's wider offers.
//!
//! * The header gets `"rules_version": 11`.
//! * An `ov_rewind` keeps its meaning: its `to` (a count of decisions) is moved to where the same
//!   state sits in the new list. The inserted answers sit in front of the record they precede, so a
//!   rewind to "after the first N decisions" lands before them.
//! * An inserted answer is `automatic` when its hero answered with `automatic: true` somewhere in the
//!   log (a bot seat); a human seat's answer is an ordinary input.
//! * A record that already answers the forced question (a `YES`/`NO` from the same hero, written while
//!   the question still existed) is taken as its answer: nothing is inserted.
//! * The input is never touched: the output goes to `<out-dir>/<same file name>`, and the tool refuses
//!   to write over a file that exists.
//!
//! A record that does not replay stops the migration of that file with the record's position and the
//! reason (the file is not written): the log needs a decision, not a guess. The digest of the
//! migrated log must equal the old one (`digest_log --check`).
//!
//! Usage: `migrate_log <out-dir> <log.jsonl[.gz]>...`

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::Phase;
use goa2::domain::wire::selection_json;
use goa2::engine::Player;
use goa2::engine::replay::{self, BotSeats, Replayed, Setup, is_decision};
use goa2::engine::session::GameOptions;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;

const TO: u32 = 11;

fn read_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if path.extension().is_some_and(|e| e == "gz") {
        let mut text = String::new();
        GzDecoder::new(bytes.as_slice())
            .read_to_string(&mut text)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(text)
    } else {
        String::from_utf8(bytes).map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn write_text(path: &Path, text: &str) -> Result<(), String> {
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if path.extension().is_some_and(|e| e == "gz") {
        let mut gz = GzEncoder::new(file, Compression::best());
        gz.write_all(text.as_bytes())
            .and_then(|()| gz.finish().map(drop))
            .map_err(|e| format!("{}: {e}", path.display()))
    } else {
        let mut file = file;
        file.write_all(text.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Applies one record to the game (the dispatch of `digest_log`, without the events).
fn apply(r: &mut Replayed, record: &Value) -> Result<(), String> {
    let Replayed { game, st, session } = r;
    let kind = record.get("type").and_then(Value::as_str).unwrap_or("?");
    let hero = || -> Result<u8, String> {
        let id = record
            .get("hero")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{kind}: no hero"))?;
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
    result.map(drop).map_err(|e| format!("{kind}: {e}"))
}

/// The game at the start, with the offer filter on for every seat (the fork's rules narrowed for
/// whoever was asked) and the forced questions left open, to be answered by a record.
fn fresh(setup: &Setup) -> Result<Replayed, String> {
    let board = Board::builtin(&setup.map).map_err(|e| e.to_string())?;
    let all = heroes().map_err(|e| e.to_string())?;
    replay::build_tracking(
        setup,
        board,
        &all,
        GameOptions { undo: true },
        0,
        BotSeats {
            tracks_reveals: false,
            offer_filter: u16::MAX,
            human_offer_filter: 0,
        },
    )
    .map_err(|e| e.to_string())
}

fn kind_of(record: &Value) -> &str {
    record.get("type").and_then(Value::as_str).unwrap_or("?")
}

/// The answer the engine's forced question asks for: `Some((hero id, the option as the wire writes it))`.
fn forced_answer(r: &Replayed) -> Result<Option<(String, Value)>, String> {
    let Some(request) = r.st.request.as_ref().filter(|q| q.forced) else {
        return Ok(None);
    };
    let Player::Hero(h) = request.player else {
        return Err("a forced question for no hero".into());
    };
    let option = request
        .options
        .first()
        .ok_or("a forced question with no option")?;
    Ok(Some((
        r.game.heroes[h as usize].id.clone(),
        selection_json(&r.game, &r.st, option),
    )))
}

fn migrate(path: &Path, out_dir: &Path) -> Result<String, String> {
    let text = read_text(path)?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().ok_or("empty log")?;
    let header: Value = serde_json::from_str(first).map_err(|e| format!("header: {e}"))?;
    let from = header
        .get("rules_version")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if from != 12 {
        return Err(format!(
            "the log is rules version {from}: this tool migrates version 12"
        ));
    }
    // The header is rewritten as text: its `seed` is a 128-bit number that a `Value` would round.
    let header_text = first.replacen(
        &format!("\"rules_version\":{from}"),
        &format!("\"rules_version\":{TO}"),
        1,
    );
    if header_text == first {
        return Err("the header has no `\"rules_version\":12` to rewrite".into());
    }
    let setup = Setup::parse(&header_text).map_err(|e| e.to_string())?;
    let raw: Vec<Value> = lines
        .enumerate()
        .map(|(n, l)| serde_json::from_str(l).map_err(|e| format!("line {}: {e}", n + 2)))
        .collect::<Result<_, _>>()?;
    // Heroes that answered with `automatic: true`: the bot seats.
    let bots: HashSet<&str> = raw
        .iter()
        .filter(|r| r.get("automatic").and_then(Value::as_bool) == Some(true))
        .filter_map(|r| r.get("hero").and_then(Value::as_str))
        .collect();

    // The output, record by record (the clock telemetry stays where it was); `starts[d]` is the output
    // decision count in front of raw decision `d`'s group (its inserted answers and itself).
    let mut out: Vec<Value> = Vec::new();
    let mut out_decisions = 0usize; // decisions in `out`
    let mut starts: Vec<usize> = Vec::new(); // per raw decision
    let mut group_of: Vec<(usize, usize)> = Vec::new(); // per raw decision: range of `out` indices
    let mut raw_decisions: Vec<Value> = Vec::new(); // raw decisions seen so far (for effective_indices)
    let mut game = fresh(&setup)?;
    let mut inserted = 0usize;
    let mut last_ts = header.get("ts").cloned().unwrap_or(json!(0));
    for rec in &raw {
        if !is_decision(rec) {
            out.push(rec.clone());
            continue;
        }
        let d = raw_decisions.len();
        let group_start = out.len();
        starts.push(out_decisions);
        let at = |why: String| format!("decision {d} ({}): {why}", kind_of(rec));
        if kind_of(rec) == "ov_rewind" {
            let to = rec
                .get("to")
                .and_then(Value::as_u64)
                .and_then(|t| usize::try_from(t).ok())
                .filter(|t| *t <= d)
                .ok_or_else(|| at("ov_rewind without a usable target".into()))?;
            let mut moved = rec.clone();
            // `starts[to]`: where the group of raw decision `to` begins (for `to == d`, this record).
            moved["to"] = json!(starts[to]);
            raw_decisions.push(rec.clone());
            out.push(moved.clone());
            group_of.push((group_start, out.len()));
            out_decisions += 1;
            // The live game is now the state after the first `to` raw decisions, migrated: redo it.
            let live = replay::effective_indices(&raw_decisions, raw_decisions.len())
                .map_err(|e| at(e.to_string()))?;
            game = fresh(&setup)?;
            for k in live {
                let (a, b) = group_of[k];
                for rec in out[a..b].iter().filter(|r| is_decision(r)) {
                    if kind_of(rec) != "ov_rewind" {
                        apply(&mut game, rec)
                            .map_err(|e| at(format!("redoing after the rewind: {e}")))?;
                    }
                }
            }
            continue;
        }
        // Answers for the forced questions open in front of this record.
        let mut guard = 0;
        while let Some((hero, sel)) = forced_answer(&game).map_err(&at)? {
            guard += 1;
            if guard > 16 {
                return Err(at("more than 16 forced questions in a row".into()));
            }
            // A `YES`/`NO` from the same hero, written while the question still existed, is its answer.
            let answers_it = kind_of(rec) == "input"
                && rec.get("hero").and_then(Value::as_str) == Some(hero.as_str())
                && matches!(rec.get("sel").and_then(Value::as_str), Some("YES" | "NO"));
            if answers_it {
                break;
            }
            let mut m = Map::new();
            m.insert("type".into(), json!("input"));
            m.insert("r".into(), json!(game.st.round));
            m.insert("t".into(), json!(game.st.turn));
            m.insert("hero".into(), json!(hero));
            m.insert("sel".into(), sel);
            if bots.contains(hero.as_str()) {
                m.insert("automatic".into(), json!(true));
            }
            m.insert(
                "ts".into(),
                rec.get("ts").cloned().unwrap_or(last_ts.clone()),
            );
            let answer = Value::Object(m);
            apply(&mut game, &answer).map_err(|e| at(format!("inserted answer: {e}")))?;
            out.push(answer.clone());
            out_decisions += 1;
            inserted += 1;
        }
        apply(&mut game, rec).map_err(&at)?;
        if let Some(ts) = rec.get("ts") {
            last_ts = ts.clone();
        }
        raw_decisions.push(rec.clone());
        out.push(rec.clone());
        group_of.push((group_start, out.len()));
        out_decisions += 1;
    }
    // After the last record the fork's game would have gone on to its next real question.
    let mut guard = 0;
    while let Some((hero, sel)) = forced_answer(&game)? {
        guard += 1;
        if guard > 16 {
            return Err("more than 16 forced questions in a row at the end".into());
        }
        let mut m = Map::new();
        m.insert("type".into(), json!("input"));
        m.insert("r".into(), json!(game.st.round));
        m.insert("t".into(), json!(game.st.turn));
        m.insert("hero".into(), json!(hero));
        m.insert("sel".into(), sel);
        if bots.contains(hero.as_str()) {
            m.insert("automatic".into(), json!(true));
        }
        m.insert("ts".into(), last_ts.clone());
        let answer = Value::Object(m);
        apply(&mut game, &answer).map_err(|e| format!("end of the log, inserted answer: {e}"))?;
        out.push(answer);
        inserted += 1;
    }
    let mut body = header_text;
    for rec in &out {
        body.push('\n');
        body.push_str(&rec.to_string());
    }
    body.push('\n');
    let name = path.file_name().ok_or("no file name")?;
    let target = out_dir.join(name);
    if target == path {
        return Err("the output would overwrite the input".into());
    }
    write_text(&target, &body)?;
    Ok(format!(
        "{}: {} decisions in, {} out ({} answers inserted)",
        path.display(),
        raw_decisions.len(),
        out_decisions,
        inserted
    ))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((out_dir, files)) = args.split_first().filter(|(_, f)| !f.is_empty()) else {
        eprintln!("usage: migrate_log <out-dir> <log.jsonl[.gz]>...");
        return ExitCode::from(2);
    };
    let out_dir = Path::new(out_dir);
    if let Err(e) = std::fs::create_dir_all(out_dir) {
        eprintln!("{}: {e}", out_dir.display());
        return ExitCode::from(2);
    }
    let mut failed = false;
    for file in files {
        match migrate(Path::new(file), out_dir) {
            Ok(line) => println!("{line}"),
            Err(why) => {
                eprintln!("{file}: NOT migrated: {why}");
                failed = true;
            }
        }
    }
    ExitCode::from(u8::from(failed))
}
