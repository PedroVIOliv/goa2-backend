//! The overrides (F7) checked against Python: `patch`, `unstick` and `reveal_player`, message by
//! message, with the 19 operations.
//!
//! The games in `tests/fixtures/overrides/*.jsonl.gz` were recorded by the reference engine
//! (`tools/servidor/gravar_overrides.py`, which passes each message through `ws.py`'s real handler).
//! Here each one is redone by the game task (`Live::handle`), with a socket per
//! hero and one for the spectator, and at each step it compares:
//! - what **each recipient** received, in order: the protocol messages (`OVERRIDE_PROPOSED`,
//!   `_UPDATED`, `_RESOLVED`, `PLAYER_LINK_REVEALED`, `ERROR`) field by field, and each `STATE_UPDATE`
//!   by the CRC-32 of the bytes (the raw one, in key order, and the canonical one);
//! - the state summary (`digest`);
//! - the records the step put in the decision log (in Python's format).
//!
//! Python's drawn ids (`request_id`, `proposal_id`) and the proposal's deadline (`expires_at`)
//! are replaced by fixed marks on both sides.
//!
//! Two known differences are accepted, and only those: Rust's messages are turned back into production's form for
//! the texts and fields of Pedro's pull requests #81 and #67 (`tests/common/production.rs`); the fixtures are not touched.

use flate2::Crc;
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game, digest};
use goa2::domain::wire::Events;
use goa2::engine::replay::{RULES_VERSION, Setup};
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, GameLog, Live, Out, Seat};
use goa2_server::store::{Meta, Store};
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

#[path = "../../tests/common/production.rs"]
mod production;

/// A folder only for this test, deleted at the end by exact name.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f7-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> Vec<Value> {
    // `GOA2_OVERRIDES_FIXTURES` points to another folder (a recording with `--full`, for debugging).
    let dir = std::env::var("GOA2_OVERRIDES_FIXTURES")
        .unwrap_or_else(|_| format!("{}/../tests/fixtures/overrides", env!("CARGO_MANIFEST_DIR")));
    let path = format!("{dir}/{name}.jsonl.gz");
    let file = fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    BufReader::new(flate2::read::GzDecoder::new(file))
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect()
}

/// The JSON with the keys sorted at every level (the recorder's canonical bytes).
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k.clone(), sorted(v)))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

fn crc(bytes: &[u8]) -> u32 {
    let mut c = Crc::new();
    c.update(bytes);
    c.sum()
}

/// `[raw CRC, canonical CRC]` of the message.
fn crc_pair(message: &Value) -> Value {
    let raw = serde_json::to_vec(message).unwrap();
    let canonical = serde_json::to_vec(&sorted(message)).unwrap();
    json!([crc(&raw), crc(&canonical)])
}

/// The request's `request_id` becomes `"ID"` (the recorder's `without_request_id`).
fn blank_ids(message: &Value) -> Value {
    let mut message = message.clone();
    if let Some(request) = message
        .get_mut("input_request")
        .and_then(Value::as_object_mut)
    {
        request.insert("request_id".into(), json!("ID"));
    }
    message
}

/// What the recorder stores of a received message: the CRC of a `STATE_UPDATE` (and the whole message,
/// to show the field that differs) or the protocol message with the ids and the deadline fixed.
fn shape(message: &Value, with_full: bool) -> Value {
    if message["type"] == "STATE_UPDATE" {
        let blank = blank_ids(message);
        let mut item = json!({"crc": crc_pair(&blank)});
        if with_full {
            item["full"] = blank;
        }
        return item;
    }
    let mut out = message.clone();
    if let Some(m) = out.as_object_mut() {
        if m.contains_key("proposal_id") {
            m.insert("proposal_id".into(), json!("ID"));
        }
        if m.contains_key("expires_at") {
            m.insert("expires_at".into(), json!("T"));
        }
    }
    json!({"msg": out})
}

/// An `OVERRIDE_RESOLVED` that refuses an effect payload (`invalid_args`) says why in Pydantic's words,
/// which Rust cannot reproduce: only the prefix (`Invalid effect payload:`) is compared, and the code.
fn prefix_only(message: &mut Value) {
    const PREFIX: &str = "Invalid effect payload:";
    let reason = &mut message["msg"]["reason"];
    if reason["code"] == "invalid_args"
        && let Some(text) = reason["message"].as_str()
        && text.starts_with(PREFIX)
    {
        reason["message"] = json!(PREFIX);
    }
}

/// The first paths where two JSONs differ, with both values (truncated).
fn json_diff(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    if out.len() >= 12 || a == b {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    Some(w) => json_diff(&format!("{path}.{k}"), v, w, out),
                    None => out.push(format!("{path}.{k}: only in Rust")),
                }
            }
            for k in y.keys().filter(|k| !x.contains_key(*k)) {
                out.push(format!("{path}.{k}: only in Python"));
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                json_diff(&format!("{path}[{i}]"), v, w, out);
            }
        }
        _ => {
            let cut = |v: &Value| v.to_string().chars().take(160).collect::<String>();
            out.push(format!("{path}: Rust {} | Python {}", cut(a), cut(b)));
        }
    }
}

struct Rig {
    live: Live,
    heroes: Vec<String>,
    /// One socket per hero (in table order) and, last, the spectator's.
    rx: Vec<mpsc::Receiver<Out>>,
    /// Each recipient's last `STATE_UPDATE`.
    latest: Vec<Value>,
    /// The id of the open proposal (the most recent `OVERRIDE_PROPOSED` without a `RESOLVED`).
    open: Option<String>,
    log: PathBuf,
    seen: usize,
    _dir: Dir,
}

impl Rig {
    fn new(name: &str, head: &Value) -> Rig {
        let setup = &head["setup"];
        let names = |k: &str| -> Vec<String> {
            setup[k]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().into())
                .collect()
        };
        let (red, blue) = (names("red"), names("blue"));
        let all = heroes().expect("embedded data");
        let board = Board::builtin(setup["map"].as_str().unwrap()).expect("embedded map");
        let game_type = if setup["game_type"] == "QUICK" {
            GameType::Quick
        } else {
            GameType::Long
        };
        let seed = setup["seed"].as_u64().unwrap() as u128;
        let (mut game, mut st) = create_game(
            board,
            &all,
            &red.iter().map(String::as_str).collect::<Vec<_>>(),
            &blue.iter().map(String::as_str).collect::<Vec<_>>(),
            game_type,
            seed,
        )
        .expect("game");
        game.cheats_enabled = setup["cheats"].as_bool().unwrap();
        st.events = Events::on();
        let hero_ids: Vec<String> = head["heroes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into())
            .collect();
        let table: Vec<String> = game.heroes.iter().map(|h| h.id.to_string()).collect();
        assert_eq!(table, hero_ids, "the table order is the recorder's");

        let dir = Dir::new(name);
        let store = Store {
            replays: dir.0.join("replays"),
            games: dir.0.join("games"),
        };
        fs::create_dir_all(&store.replays).expect("log folder");
        let id = format!("overrides-{name}");
        // The log is only appended to (the header belongs to whoever creates the game): the file already exists.
        fs::write(store.log_path(&id), "").expect("log file");
        let hero_names = head["hero_names"].as_object().cloned().unwrap_or_default();
        let meta = Meta {
            version: 1,
            game_id: id.clone(),
            heroes: hero_ids.clone(),
            player_tokens: Map::new(),
            spectator_token: String::new(),
            hero_names: hero_names.clone(),
            created_at: 0.0,
            joined: false,
            undo: true,
            swaps: None,
            clock: None,
            bot_specs: serde_json::Map::new(),
        };
        let log_setup = Setup {
            map: setup["map"].as_str().unwrap().into(),
            red,
            blue,
            game_type,
            cheats: game.cheats_enabled,
            seed,
            tie_breaker: None,
            rules_version: RULES_VERSION,
            time_control: None,
        };
        let gamelog = GameLog::new(&store, meta, log_setup, Arc::new(all), 0, None);
        let tokens = hero_ids
            .iter()
            .map(|h| (h.clone(), format!("token_{h}")))
            .collect();
        let live = Live::new(
            id.clone(),
            game,
            st,
            hero_names,
            None,
            GameOptions { undo: true },
        )
        .with_log(gamelog)
        .with_player_tokens(tokens);

        let mut rig = Rig {
            live,
            heroes: hero_ids,
            rx: Vec::new(),
            latest: Vec::new(),
            open: None,
            log: store.log_path(&id),
            seen: 0,
            _dir: dir,
        };
        for i in 0..=rig.heroes.len() {
            let (tx, rx) = mpsc::channel(4096);
            let seat = match rig.heroes.get(i) {
                Some(_) => Seat::Hero(i as u8),
                None => Seat::Spectator,
            };
            rig.live.handle(Cmd::Join {
                seat,
                conn: i as u64 + 1,
                tx,
            });
            rig.rx.push(rx);
            rig.latest.push(Value::Null);
        }
        rig.drain();
        rig
    }

    /// Everything each recipient received since the last time; keeps the last `STATE_UPDATE` and the
    /// open proposal.
    fn drain(&mut self) -> Vec<Vec<Value>> {
        let mut all = Vec::new();
        for (i, rx) in self.rx.iter_mut().enumerate() {
            let mut got = Vec::new();
            while let Ok(item) = rx.try_recv() {
                let Out::Text(text) = item else {
                    panic!("connection closed: {item:?}");
                };
                let mut message: Value = serde_json::from_slice(&text).unwrap();
                production::production_message(&mut message, &self.live.game, &self.live.st);
                match message["type"].as_str() {
                    Some("STATE_UPDATE") => self.latest[i] = message.clone(),
                    Some("OVERRIDE_PROPOSED") => {
                        self.open = message["proposal_id"].as_str().map(str::to_owned)
                    }
                    Some("OVERRIDE_RESOLVED") => self.open = None,
                    _ => {}
                }
                got.push(message);
            }
            all.push(got);
        }
        all
    }

    /// The records the log gained since the last call, without the `ts`.
    fn new_log_records(&mut self) -> Vec<Value> {
        let text = fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let records = lines[self.seen..]
            .iter()
            .map(|l| {
                let mut r: Value = serde_json::from_str(l).unwrap();
                r.as_object_mut().unwrap().remove("ts");
                r
            })
            .collect();
        self.seen = lines.len();
        records
    }

    /// The fixture's message with Rust's ids in place of `CURRENT` and `OPEN`.
    fn translate(&self, seat: usize, msg: &Value) -> Value {
        let mut msg = msg.clone();
        if msg["proposal_id"] == "OPEN" {
            msg["proposal_id"] = json!(self.open.as_deref().unwrap_or("no-proposal"));
        }
        if msg["request_id"] == "CURRENT" {
            // Whoever answers sees the request; a team leader or another sees the request through the author.
            let mine = &self.latest[seat];
            let found = std::iter::once(mine)
                .chain(self.latest.iter())
                .find_map(|u| u["input_request"]["request_id"].as_str());
            if let Some(found) = found {
                msg["request_id"] = json!(found);
            }
        }
        msg
    }
}

/// `[type, text]` of the request that a message (`ACTION_RESULT` or `STATE_UPDATE`) carries.
fn asked(message: &Value) -> Value {
    let request = &message["input_request"];
    json!([request["type"], request["prompt"]])
}

/// A malformed answer to a selection request (`kind: "torta"`, recorded by `OvTable.torta`).
///
/// Python accepts any `selection` and asks again (`INPUT_NEEDED`, same request); Rust
/// refuses it with `ERROR "Invalid selection"` and the state stays (intentional difference, section 7 of
/// `docs/pesquisa/servidor-rust.md`). It holds: (1) the same error, or the same output, in both; (2) Rust
/// refuses what Python re-asks, touching neither state nor log; (3) the answer that Python's `int()` or
/// `Hex` understands as a choice would advance the step only in Python: in `SELECT_NUMBER` Rust reads it
/// as `int()` does (`true`, `1.5`, `"1"`) and advances the same; in the other types Rust refuses it, and the right choice
/// (`resync`) takes both games to the same place, with Python's log swapping the malformed selection for the right one.
fn replay_torta(rig: &mut Rig, step: &Value, seat: usize, name: &str) {
    let (n, label) = (step["n"].as_u64().unwrap(), step["label"].as_str().unwrap());
    let at = |what: &str| format!("{name} step {n} (malformed answer `{label}`): {what}");
    let msg = rig.translate(seat, &step["msg"]);
    rig.live.handle(Cmd::Text {
        conn: seat as u64 + 1,
        text: msg.to_string(),
    });
    let got = rig.drain();
    let sender = &got[seat];
    let refused = sender
        .iter()
        .find(|m| m["type"] == "ERROR")
        .map(|m| m["detail"].as_str().unwrap_or_default().to_string());
    let result = sender.iter().find(|m| m["type"] == "ACTION_RESULT");
    let want = &step["outcome"];
    let mut logged = rig.new_log_records();
    let mut expected_log = step["log"].clone();
    match (want["type"].as_str().unwrap(), refused, result) {
        ("ERROR", Some(detail), _) => {
            assert_eq!(
                detail,
                want["detail"].as_str().unwrap(),
                "{}",
                at("error text")
            );
            assert_eq!(Value::Array(logged), step["log"], "{}", at("log"));
        }
        ("ACTION_RESULT", None, Some(result)) => {
            assert_eq!(
                result["result_type"],
                want["result_type"],
                "{}",
                at("result_type")
            );
            assert_eq!(asked(result), want["next"], "{}", at("next request"));
            assert_eq!(Value::Array(logged), step["log"], "{}", at("log"));
        }
        ("ACTION_RESULT", Some(detail), _) => {
            // The number Rust reads as Python's `int()` does (`true`, `1.5`, `"1"`): it does not refuse.
            assert!(
                step["asked"][0] != "SELECT_NUMBER" || step.get("resync").is_none(),
                "{}",
                at(&format!("Rust refused ({detail}) what `int()` accepts"))
            );
            assert_eq!(detail, "Invalid selection", "{}", at("Rust should refuse"));
            assert!(
                logged.is_empty(),
                "{}",
                at("Rust refused and should not log")
            );
            if step.get("resync").is_some() {
                let again = rig.translate(
                    seat,
                    &json!({"type": "SUBMIT_INPUT", "request_id": "CURRENT", "selection": step["resync"]}),
                );
                rig.live.handle(Cmd::Text {
                    conn: seat as u64 + 1,
                    text: again.to_string(),
                });
                let got = rig.drain();
                let result = got[seat]
                    .iter()
                    .find(|m| m["type"] == "ACTION_RESULT")
                    .unwrap_or_else(|| {
                        panic!("{}", at("the right choice should advance the step"))
                    });
                assert_eq!(
                    result["result_type"],
                    want["result_type"],
                    "{}",
                    at("result_type")
                );
                assert_eq!(asked(result), want["next"], "{}", at("next request"));
                logged = rig.new_log_records();
                expected_log[0]["sel"] = step["resync"].clone();
                assert_eq!(Value::Array(logged), expected_log, "{}", at("log"));
            } else {
                // Re-asked the same request: Python kept the malformed answer in the log, Rust did not.
                assert_eq!(
                    want["next"],
                    step["asked"],
                    "{}",
                    at("Python advanced without `resync`")
                );
            }
        }
        (kind, refused, _) => panic!("{}", at(&format!("Python {kind}, Rust {refused:?}"))),
    }
    assert_eq!(
        digest(&rig.live.game, &rig.live.st),
        step["digest"],
        "{}",
        at("state summary")
    );
}

fn replay_fixture(name: &str) {
    let lines = fixture(name);
    let mut rig = Rig::new(name, &lines[0]);
    let mut logged_total = 0;
    for step in &lines[1..] {
        let n = step["n"].as_u64().unwrap();
        let hero = step["hero"].as_str().unwrap();
        let seat = rig.heroes.iter().position(|h| h == hero).unwrap();
        let at = |what: &str| {
            format!(
                "{name} step {n} ({} of {hero}): {what}",
                step["msg"]["type"]
            )
        };
        if step["kind"] == "torta" {
            replay_torta(&mut rig, step, seat, name);
            logged_total += 1;
            continue;
        }
        let msg = rig.translate(seat, &step["msg"]);
        rig.live.handle(Cmd::Text {
            conn: seat as u64 + 1,
            text: msg.to_string(),
        });
        let got = rig.drain();

        if step["kind"] == "ov" {
            let recv = step["recv"].as_object().unwrap();
            let who = |i: usize| -> String {
                rig.heroes
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| "spectator".into())
            };
            for (i, messages) in got.iter().enumerate() {
                let name_i = who(i);
                let want = recv
                    .get(&name_i)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let seen: Vec<Value> = messages
                    .iter()
                    .zip(0..)
                    .map(|(m, k)| {
                        let with_full = want.get(k).is_some_and(|w| w.get("full").is_some());
                        shape(m, with_full)
                    })
                    .collect();
                // With the recorded `full`, the difference shows up field by field before the CRC.
                for (k, w) in want.iter().enumerate() {
                    if let (Some(full), Some(have)) =
                        (w.get("full"), seen.get(k).and_then(|h| h.get("full")))
                        && have != full
                    {
                        let mut diffs = Vec::new();
                        json_diff("", have, full, &mut diffs);
                        panic!(
                            "{}\n{}",
                            at(&format!("STATE_UPDATE de {name_i}")),
                            diffs.join("\n")
                        );
                    }
                }
                let strip = |items: &[Value]| -> Vec<Value> {
                    items
                        .iter()
                        .map(|v| {
                            let mut v = v.clone();
                            if let Some(o) = v.as_object_mut() {
                                o.remove("full");
                            }
                            prefix_only(&mut v);
                            v
                        })
                        .collect()
                };
                assert_eq!(
                    strip(&seen),
                    strip(&want),
                    "{}",
                    at(&format!(
                        "messages of {name_i} (record with a larger --full to see the field)"
                    ))
                );
            }
        }

        // The request that stayed open (`next`, when the script records it): type, text and ids.
        if let Some(want) = step.get("next") {
            let seen = got
                .iter()
                .flatten()
                .map(|m| &m["input_request"])
                .find(|r| !r.is_null())
                .map_or(Value::Null, |r| {
                    let ids: Vec<&Value> = r["options"].as_array().map_or_else(Vec::new, |o| {
                        o.iter().map(|o| o.get("id").unwrap_or(o)).collect()
                    });
                    json!([r["type"], r["prompt"], ids])
                });
            assert_eq!(&seen, want, "{}", at("the request that stayed open"));
        }

        // The state and the log.
        assert_eq!(
            digest(&rig.live.game, &rig.live.st),
            step["digest"],
            "{}",
            at("state summary")
        );
        let logged = rig.new_log_records();
        logged_total += logged.len();
        assert_eq!(Value::Array(logged), step["log"], "{}", at("log records"));
    }
    assert!(logged_total > 0, "{name}: no record checked");
}

#[test]
fn values_and_board_overrides_match_python() {
    replay_fixture("valores-e-tabuleiro");
}

#[test]
fn flow_and_card_overrides_match_python() {
    replay_fixture("fluxo-e-cartas");
}

#[test]
fn item_overrides_match_python() {
    replay_fixture("itens");
}

#[test]
fn multi_piece_hero_overrides_match_python() {
    replay_fixture("pecas-razzle");
}

#[test]
fn voting_with_four_players_matches_python() {
    replay_fixture("votacao-2x2");
}

#[test]
fn full_effect_overrides_match_python() {
    replay_fixture("efeitos-completos");
}

#[test]
fn effects_with_free_ids_foreign_sources_and_closing_steps_match_python() {
    replay_fixture("free-effects");
}

#[test]
fn passives_granted_by_an_effect_match_python() {
    replay_fixture("passive-grants");
}

#[test]
fn upgrade_without_options_matches_python() {
    replay_fixture("melhoria-sem-opcoes");
}

#[test]
fn abort_with_the_combat_already_on_the_stack_matches_python() {
    replay_fixture("aborto-combate");
}

#[test]
fn repeat_by_a_multi_piece_hero_with_every_piece_barred_matches_python() {
    replay_fixture("repeticao-razzle-negada");
}

#[test]
fn repeat_by_a_multi_piece_hero_with_a_free_piece_matches_python() {
    replay_fixture("repeticao-razzle-livre");
}

#[test]
fn repeat_by_a_multi_piece_hero_without_pieces_matches_python() {
    replay_fixture("repeticao-razzle-sem-pecas");
}

#[test]
fn lane_bound_respawn_redone_by_overrides_matches_python() {
    replay_fixture("necromancia-refeita");
}

#[test]
fn crooked_answers_to_a_number_and_a_unit_request_match_python() {
    replay_fixture("torta-machado-corpo-a-corpo");
}

#[test]
fn crooked_answers_to_a_card_request_match_python() {
    replay_fixture("torta-machado-a-distancia");
}

#[test]
fn crooked_answers_to_a_hex_request_match_python() {
    replay_fixture("torta-movimento");
}

#[test]
fn a_stat_effect_with_a_floor_matches_python() {
    replay_fixture("efeitos-piso");
}

#[test]
fn every_affects_filter_of_stat_and_target_effects_matches_python() {
    replay_fixture("efeitos-filtros");
}

#[test]
fn numbers_answered_as_decimals_and_padded_text_match_python() {
    for fixture in [
        "torta-numero-decimal",
        "torta-numero-decimal-inteiro",
        "torta-numero-texto-com-espacos",
    ] {
        replay_fixture(fixture);
    }
}
