//! Planning and the pre-game (F11) checked against Python: `UNCOMMIT_CARD`, `FINISH_PLANNING`,
//! `STARTING_POSITION` and `CHEATS_GOLD`, message by message.
//!
//! The games in `tests/fixtures/prejogo/*.jsonl.gz` were recorded by the reference engine
//! (`tools/servidor/gravar_prejogo.py`, which passes each message through the real handlers of
//! `ws.py`). Here each one is redone by the game task (`Live::handle`), with a socket per
//! hero and one for the spectator, and at each message it compares:
//! - the answer to the author (or the `ERROR`), field by field;
//! - each recipient's `STATE_UPDATE` by the CRC-32 of the bytes (the raw one, in key order, and the
//!   canonical one), and that the **raised** error sends nothing to anyone but the author;
//! - the state summary (`digest`);
//! - the records the message put in the decision log (in Python's format).
//!
//! Python's drawn ids (`request_id`, swap request `id`) are replaced by `"ID"`
//! on both sides; what the client sends carries Rust's id (`CURRENT` and `REQ:k`).
//!
//! One known difference is accepted, and only that one: Rust's effects are turned back into production's form for
//! the two fields of Pedro's pull request #67 (`tests/common/production.rs`); the fixtures are not touched.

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
        let dir = std::env::temp_dir().join(format!("goa2-f11-{name}-{}", std::process::id()));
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
    let path = format!(
        "{}/../tests/fixtures/prejogo/{name}.jsonl.gz",
        env!("CARGO_MANIFEST_DIR")
    );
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

/// Python's drawn ids become `"ID"` (the recorder's `without_request_id`).
fn blank_ids(message: &Value) -> Value {
    let mut message = message.clone();
    if let Some(request) = message
        .get_mut("input_request")
        .and_then(Value::as_object_mut)
    {
        request.insert("request_id".into(), json!("ID"));
    }
    let requests = message
        .get_mut("view")
        .and_then(|v| v.get_mut("starting_position"))
        .and_then(|p| p.get_mut("requests"))
        .and_then(Value::as_array_mut);
    for request in requests.into_iter().flatten() {
        if let Some(id) = request.get_mut("id") {
            *id = json!("ID");
        }
    }
    message
}

struct Rig {
    live: Live,
    heroes: Vec<String>,
    /// One socket per hero (in table order) and, last, the spectator's.
    rx: Vec<mpsc::Receiver<Out>>,
    /// Each recipient's last `STATE_UPDATE`.
    latest: Vec<Value>,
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
        let id = format!("prejogo-{name}");
        // The log is only appended to (the header belongs to whoever creates the game): the file already exists.
        fs::write(store.log_path(&id), "").expect("log file");
        let meta = Meta {
            version: 1,
            game_id: id.clone(),
            heroes: hero_ids.clone(),
            player_tokens: Map::new(),
            spectator_token: String::new(),
            hero_names: Map::new(),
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
        let live = Live::new(
            id.clone(),
            game,
            st,
            Map::new(),
            None,
            GameOptions { undo: true },
        )
        .with_log(gamelog);

        let mut rig = Rig {
            live,
            heroes: hero_ids,
            rx: Vec::new(),
            latest: Vec::new(),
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

    /// Everything each recipient received since the last time; keeps the last `STATE_UPDATE`.
    fn drain(&mut self) -> Vec<Vec<Value>> {
        let mut all = Vec::new();
        for (i, rx) in self.rx.iter_mut().enumerate() {
            let mut got = Vec::new();
            while let Ok(item) = rx.try_recv() {
                let Out::Text(text) = item else {
                    panic!("connection closed: {item:?}");
                };
                let mut message: Value = serde_json::from_slice(&text).unwrap();
                production::production_fields(&mut message);
                if message["type"] == "STATE_UPDATE" {
                    self.latest[i] = message.clone();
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

    /// The fixture's message with Rust's ids in place of `CURRENT` and `REQ:k`.
    fn translate(&self, seat: usize, msg: &Value) -> Value {
        let mut msg = msg.clone();
        let Some(id) = msg["request_id"].as_str().map(str::to_owned) else {
            return msg;
        };
        let mine = &self.latest[seat];
        let found = if id == "CURRENT" {
            // Whoever answers sees the request; a team leader or another sees the request through the author.
            std::iter::once(mine)
                .chain(self.latest.iter())
                .find_map(|u| u["input_request"]["request_id"].as_str())
        } else if let Some(k) = id.strip_prefix("REQ:") {
            let k: usize = k.parse().unwrap();
            mine["view"]["starting_position"]["requests"][k]["id"].as_str()
        } else {
            None
        };
        if let Some(found) = found {
            msg["request_id"] = json!(found);
        }
        msg
    }
}

/// What each Python `ERROR` whose text comes from `pydantic` has different (Rust says the reason
/// in other words): only the type is checked.
fn pydantic_text(detail: &str) -> bool {
    detail.contains("validation error for")
}

fn replay_fixture(name: &str) {
    let lines = fixture(name);
    let mut rig = Rig::new(name, &lines[0]);
    let mut applied = 0;
    for step in &lines[1..] {
        let n = step["n"].as_u64().unwrap();
        let hero = step["hero"].as_str().unwrap();
        let seat = rig.heroes.iter().position(|h| h == hero).unwrap();
        let at = |what: &str| {
            format!(
                "{name} message {n} ({} of {hero}): {what}",
                step["msg"]["type"]
            )
        };
        let msg = rig.translate(seat, &step["msg"]);
        rig.live.handle(Cmd::Text {
            conn: seat as u64 + 1,
            text: msg.to_string(),
        });
        let got = rig.drain();
        let mut reply = got[seat][0].clone();
        let expected = &step["reply"];

        // The answer to the author.
        if step["raised"] == true {
            assert_eq!(reply["type"], "ERROR", "{}", at("reply"));
            let want = expected["detail"].as_str().unwrap();
            if !pydantic_text(want) {
                assert_eq!(&reply, expected, "{}", at("reply"));
            }
            for (i, other) in got.iter().enumerate() {
                let count = if i == seat { 1 } else { 0 };
                assert_eq!(
                    other.len(),
                    count,
                    "{}",
                    at("the raised error only goes to the author")
                );
            }
        } else {
            reply = blank_ids(&reply);
            assert_eq!(&reply, expected, "{}", at("reply"));
            // After it, each recipient's `STATE_UPDATE`, in the same state.
            let updates = step["updates"].as_object().unwrap();
            for (i, who) in rig
                .heroes
                .iter()
                .cloned()
                .chain(["spectator".into()])
                .enumerate()
            {
                let messages = &got[i];
                let update = messages
                    .last()
                    .unwrap_or_else(|| panic!("{}", at("no update")));
                assert_eq!(update["type"], "STATE_UPDATE", "{}", at(&who));
                assert_eq!(
                    messages.len(),
                    if i == seat { 2 } else { 1 },
                    "{}",
                    at(&format!("messages of {who}"))
                );
                let seen = blank_ids(update);
                if let Some(want) = step.get("full").and_then(|f| f.get(&who)) {
                    assert_eq!(&seen, want, "{}", at(&format!("STATE_UPDATE de {who}")));
                }
                assert_eq!(
                    crc_pair(&seen),
                    updates[&who],
                    "{}",
                    at(&format!(
                        "CRC of {who}'s STATE_UPDATE (record with a larger --full to see the field)"
                    ))
                );
            }
        }

        // The state and the log.
        assert_eq!(
            digest(&rig.live.game, &rig.live.st),
            step["digest"],
            "{}",
            at("state summary")
        );
        let logged = rig.new_log_records();
        assert_eq!(Value::Array(logged), step["log"], "{}", at("log records"));
        applied += step["log"].as_array().unwrap().len();
    }
    assert!(applied > 0, "{name}: no record checked");
}

#[test]
fn two_against_two_with_cheats_matches_python() {
    replay_fixture("dois-contra-dois");
}

#[test]
fn without_cheats_matches_python() {
    replay_fixture("sem-trapaca");
}

#[test]
fn three_against_three_starting_walk_matches_python() {
    replay_fixture("tres-contra-tres");
}

/// Razzle (the multi-piece hero) at the table, with Arien against Brogan and Misa: the initial
/// position per piece, the confirmed card, the first turn and the second planning.
#[test]
fn razzle_on_the_table_matches_python() {
    replay_fixture("razzle-na-mesa");
}
