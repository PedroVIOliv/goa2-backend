//! The game clock (F6) checked against Python, step by step, **without waiting real
//! time**.
//!
//! The games in `tests/fixtures/relogio/*.jsonl.gz` were recorded by the reference engine
//! (`tools/servidor/gravar_relogio.py`): Python's time is a variable, the messages go through the real
//! handlers of `ws.py` and through the clock coordinator (`time_control.py`), and the random
//! choices come from a scripted, recorded draw. Here each one is redone by the game
//! task (`Live`), with the **same time** injected (`Live::with_time_source`) and the same draw
//! (`Live::with_chooser`); at each step it compares:
//! - the answer to the author (or the `ERROR`), field by field;
//! - each recipient's `STATE_UPDATE` by the CRC-32 of the bytes, **with `time_control` and `clock`
//!   in the view** (the time is the same, so the clock comes out byte-for-byte equal);
//! - the state summary (`digest`) and the lines the step put in the decision log (`timer_timeout`,
//!   `clock`, `clock_turn`);
//! - the instant the single deadline expires, and the state and the active clock after the step.
//!
//! Two known differences are accepted, and only those: Rust's messages are turned back into production's form for
//! the texts and fields of Pedro's pull requests #81 and #67 (`tests/common/production.rs`); the fixtures are not touched.
//!
//! Then come the tests Python has no way to record: the clock **survives the rewind** (Python's
//! defect 2) and the restart, the pause by consensus, and the refusal of the undo after an
//! automatic decision.

use flate2::Crc;
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game, digest};
use goa2::domain::wire::Events;
use goa2::engine::clock::TimeControl;
use goa2::engine::replay::{RULES_VERSION, Setup};
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, GameLog, Live, Out, Seat};
use goa2_server::store::{Meta, Store};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

#[path = "../../tests/common/production.rs"]
mod production;

/// A folder only for this test, deleted at the end by exact name.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f6-{name}-{}", std::process::id()));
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
        "{}/../tests/fixtures/relogio/{name}.jsonl.gz",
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

fn crc_pair(message: &Value) -> Value {
    let raw = serde_json::to_vec(message).unwrap();
    let canonical = serde_json::to_vec(&sorted(message)).unwrap();
    json!([crc(&raw), crc(&canonical)])
}

/// The `request_id` of a `TIMER_EXPIRED` event.
fn blank_event(event: &mut Value) {
    if let Some(id) = event
        .get_mut("metadata")
        .and_then(|m| m.get_mut("request_id"))
        .filter(|id| !id.is_null())
    {
        *id = json!("ID");
    }
}

/// Python's drawn ids become `"ID"` (the recorder's `blank`): the request, the swap requests,
/// the `request_id` of the clock notices and the clock's active request in the view.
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
    if let Some(events) = message.get_mut("events").and_then(Value::as_array_mut) {
        events.iter_mut().for_each(blank_event);
    }
    if let Some(active) = message
        .get_mut("view")
        .and_then(|v| v.get_mut("clock"))
        .and_then(|c| c.get_mut("active"))
        .and_then(|a| a.get_mut("request_id"))
        .filter(|id| !id.is_null())
    {
        *active = json!("ID");
    }
    message
}

/// Replaces with `"ID"` the drawn ids of 32 hexadecimal digits inside a text (the `ERROR` of a
/// `request_id` that is not the open request's says which one it is).
fn blank_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        let run = bytes[i..]
            .iter()
            .take_while(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            .count();
        if run >= 32 && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            out.push_str("ID");
            i += run;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

/// The log records with the `request_id` replaced by `"ID"`.
fn blank_records(records: Vec<Value>) -> Vec<Value> {
    records
        .into_iter()
        .map(|mut r| {
            if let Some(id) = r.get_mut("request_id").filter(|id| !id.is_null()) {
                *id = json!("ID");
            }
            r
        })
        .collect()
}

/// The scripted draw: each call takes from the step's `[index, size]` queue and checks the size.
type Script = Arc<Mutex<VecDeque<(usize, usize)>>>;

struct Rig {
    live: Live,
    heroes: Vec<String>,
    time: Arc<AtomicI64>,
    script: Script,
    /// One socket per hero (in table order) and, last, the spectator's.
    rx: Vec<mpsc::Receiver<Out>>,
    latest: Vec<Value>,
    log: PathBuf,
    seen: usize,
    _dir: Dir,
}

fn names(setup: &Value, key: &str) -> Vec<String> {
    setup[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().into())
        .collect()
}

impl Rig {
    fn new(name: &str, head: &Value) -> Rig {
        let setup = &head["setup"];
        let (red, blue) = (names(setup, "red"), names(setup, "blue"));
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
        let hero_ids = names(head, "heroes");
        let table: Vec<String> = game.heroes.iter().map(|h| h.id.to_string()).collect();
        assert_eq!(table, hero_ids, "the table order is the recorder's");
        // The starting level (Emmitt at 8 plays two cards): the recorder sets it the same way.
        if let Some(levels) = setup.get("levels").and_then(Value::as_object) {
            for (hero, level) in levels {
                let at = table
                    .iter()
                    .position(|h| h == hero)
                    .expect("the table's hero");
                st.heroes[at].level = level.as_u64().expect("level") as u8;
            }
        }
        let config = TimeControl::validate(&setup["time_control"]).expect("valid time_control");

        let dir = Dir::new(name);
        let store = Store {
            replays: dir.0.join("replays"),
            games: dir.0.join("games"),
        };
        fs::create_dir_all(&store.replays).expect("log folder");
        let id = format!("relogio-{name}");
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
            bot_specs: Map::new(),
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
            time_control: Some(config.clone()),
        };
        // The log header (the rewind redoes the game from it).
        let header =
            goa2_server::store::setup_line(&id, &log_setup, &Map::new(), 0.0).expect("log header");
        goa2_server::store::create_log(&store.log_path(&id), &header).expect("log file");
        let gamelog = GameLog::new(&store, meta, log_setup, Arc::new(all), 0, None);

        let time = Arc::new(AtomicI64::new(0));
        let script: Script = Arc::new(Mutex::new(VecDeque::new()));
        let clock_time = Arc::clone(&time);
        let pick_script = Arc::clone(&script);
        let live = Live::new(
            id.clone(),
            game,
            st,
            Map::new(),
            None,
            GameOptions { undo: true },
        )
        .with_log(gamelog)
        .with_player_tokens(
            hero_ids
                .iter()
                .map(|h| (h.clone(), format!("token_{h}")))
                .collect(),
        )
        .with_time_source(Arc::new(move || clock_time.load(Ordering::SeqCst)))
        .with_clock(config, None)
        .with_chooser(Box::new(move |n| {
            let (i, size) = pick_script
                .lock()
                .unwrap()
                .pop_front()
                .expect("Rust drew more times than Python");
            assert_eq!(n, size, "the size of the drawn list");
            i
        }));

        let mut rig = Rig {
            live,
            heroes: hero_ids,
            time,
            script,
            rx: Vec::new(),
            latest: Vec::new(),
            log: store.log_path(&id),
            seen: 1,
            _dir: dir,
        };
        for i in 0..=rig.heroes.len() {
            let (tx, rx) = mpsc::channel(8192);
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
                if message["type"] == "STATE_UPDATE" {
                    self.latest[i] = message.clone();
                }
                got.push(message);
            }
            all.push(got);
        }
        all
    }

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

    /// The fixture's message with Rust's `request_id` in place of `CURRENT`.
    fn translate(&self, seat: usize, msg: &Value) -> Value {
        let mut msg = msg.clone();
        if msg["request_id"].as_str() == Some("CURRENT") {
            let found = std::iter::once(&self.latest[seat])
                .chain(self.latest.iter())
                .find_map(|u| u["input_request"]["request_id"].as_str());
            if let Some(found) = found {
                msg["request_id"] = json!(found);
            }
        }
        msg
    }

    fn at(&self, ms: i64) {
        self.time.store(ms, Ordering::SeqCst);
    }

    fn say(&mut self, seat: usize, msg: &Value) {
        self.live.handle(Cmd::Text {
            conn: seat as u64 + 1,
            text: msg.to_string(),
        });
    }
}

/// Redoes the fixture's `steps` on Rust's game and checks each one. Returns how many automatic
/// decisions (`timer_timeout`) the log gained.
fn run_steps(rig: &mut Rig, name: &str, steps: &[Value]) -> usize {
    let mut automatic = 0;
    for step in steps {
        let n = step["n"].as_u64().unwrap();
        let kind = step["kind"].as_str().unwrap();
        let at = |what: &str| format!("{name} step {n} ({kind}): {what}");
        rig.at(step["at"].as_i64().unwrap());
        *rig.script.lock().unwrap() = step["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c[0].as_u64().unwrap() as usize,
                    c[1].as_u64().unwrap() as usize,
                )
            })
            .collect();

        let got;
        let mut author = None;
        if kind == "deadline" {
            rig.live.on_deadline();
            got = rig.drain();
        } else {
            let hero = step["hero"].as_str().unwrap();
            let seat = rig.heroes.iter().position(|h| h == hero).unwrap();
            let msg = rig.translate(seat, &step["msg"]);
            rig.say(seat, &msg);
            got = rig.drain();
            author = Some(seat);
        }
        assert!(
            rig.script.lock().unwrap().is_empty(),
            "{}",
            at("Python drew more times than Rust")
        );

        let who: Vec<String> = rig
            .heroes
            .iter()
            .cloned()
            .chain(["spectator".into()])
            .collect();
        match author {
            Some(seat) if step["raised"] == true => {
                let mut reply = got[seat][0].clone();
                let mut want = step["reply"].clone();
                for message in [&mut reply, &mut want] {
                    if let Some(detail) = message["detail"].as_str().map(blank_text) {
                        message["detail"] = json!(detail);
                    }
                }
                assert_eq!(reply, want, "{}", at("reply"));
                if let Some(updates) = step.get("updates") {
                    // Error raised after clock notices: everyone sees the notices.
                    for (i, w) in who.iter().enumerate() {
                        let count = if i == seat { 2 } else { 1 };
                        assert_eq!(got[i].len(), count, "{}", at(&format!("messages of {w}")));
                        let seen = blank_ids(got[i].last().unwrap());
                        assert_eq!(
                            crc_pair(&seen),
                            updates[w],
                            "{}",
                            at(&format!("CRC de {w}"))
                        );
                    }
                } else {
                    for (i, other) in got.iter().enumerate() {
                        let count = usize::from(i == seat);
                        assert_eq!(
                            other.len(),
                            count,
                            "{}",
                            at("the error only goes to the author")
                        );
                    }
                }
            }
            _ => {
                if let Some(seat) = author {
                    let reply = blank_ids(&got[seat][0]);
                    assert_eq!(&reply, &step["reply"], "{}", at("reply"));
                }
                let updates = step["updates"].as_object().unwrap();
                for (i, w) in who.iter().enumerate() {
                    let messages = &got[i];
                    let want = if Some(i) == author { 2 } else { 1 };
                    assert_eq!(messages.len(), want, "{}", at(&format!("messages of {w}")));
                    let update = messages.last().unwrap();
                    assert_eq!(update["type"], "STATE_UPDATE", "{}", at(w));
                    let seen = blank_ids(update);
                    if let Some(full) = step.get("full").and_then(|f| f.get(w)) {
                        assert_eq!(&seen, full, "{}", at(&format!("STATE_UPDATE de {w}")));
                    }
                    assert_eq!(
                        crc_pair(&seen),
                        updates[w],
                        "{}",
                        at(&format!("CRC of {w}'s STATE_UPDATE (record with --full)"))
                    );
                }
            }
        }

        assert_eq!(
            digest(&rig.live.game, &rig.live.st),
            step["digest"],
            "{}",
            at("state summary")
        );
        let logged = blank_records(rig.new_log_records());
        assert_eq!(
            Value::Array(logged.clone()),
            step["log"],
            "{}",
            at("log records")
        );
        automatic += logged
            .iter()
            .filter(|r| r["type"] == "timer_timeout")
            .count();
        assert_eq!(
            rig.live.clock_due_at(),
            step["due"].as_i64(),
            "{}",
            at("the armed deadline")
        );
        let clock = rig.live.clock().expect("clock");
        assert_eq!(
            clock.status.name(),
            step["clock"]["status"],
            "{}",
            at("status")
        );
        assert_eq!(
            clock.active_kind.map(|k| k.name()),
            step["clock"]["kind"].as_str(),
            "{}",
            at("active clock")
        );
    }
    automatic
}

fn replay_fixture(name: &str) {
    let lines = fixture(name);
    let mut rig = Rig::new(name, &lines[0]);
    let automatic = run_steps(&mut rig, name, &lines[1..]);
    assert!(
        automatic > 0 || name == "so-aviso",
        "{name}: no automatic decision"
    );
}

#[test]
fn one_against_one_matches_python() {
    replay_fixture("um-contra-um");
}

#[test]
fn two_against_two_with_suspension_matches_python() {
    replay_fixture("dois-contra-dois");
}

#[test]
fn an_advisory_clock_decides_nothing_and_matches_python() {
    replay_fixture("so-aviso");
}

#[test]
fn a_zero_time_match_matches_python() {
    replay_fixture("tempo-zero");
}

/// Emmitt at level 8 (two cards per turn) against Brogan: deadline expired on the first and on the
/// second card, `FINISH_PLANNING` and `UNCOMMIT_CARD`, step by step against Python.
#[test]
fn emmitt_with_two_cards_matches_python() {
    replay_fixture("emmitt-contra-brogan");
}

// ---- What Python has no way to record ------------------------------------------------------------

/// Creating a 1 versus 1 game with this `time_control`, as the recorder would set it up.
fn head_1v1(config: Value) -> Value {
    json!({
        "setup": {
            "map": "forgotten_island", "red": ["Arien"], "blue": ["Brogan"],
            "game_type": "QUICK", "cheats": false, "seed": 7, "time_control": config,
        },
        "heroes": ["hero_arien", "hero_brogan"],
    })
}

fn long_clock() -> Value {
    json!({
        "planning_allowance_seconds": 100, "resolution_allowance_seconds": 100,
        "initiative_bonus_seconds": 0, "response_grant_seconds": 10,
        "initial_time_bank_seconds": 30, "time_bank_increment_seconds": 5,
        "max_time_bank_seconds": 60, "upgrade_allowance_seconds": 30,
        "automatic_turn_limit": 0, "enforce_timeouts": true,
    })
}

impl Rig {
    /// The first card in the hero's hand, in his last view.
    fn first_card(&self, seat: usize) -> String {
        self.latest[seat]["view"]["teams"]
            .as_object()
            .unwrap()
            .values()
            .flat_map(|t| t["heroes"].as_array().unwrap())
            .find(|h| h["id"] == self.heroes[seat])
            .unwrap()["hand"][0]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// Everybody marks ready, one at a time, `gap` ms apart.
    fn ready_all(&mut self, start: i64, gap: i64) {
        for seat in 0..self.heroes.len() {
            self.at(start + gap * seat as i64);
            self.say(seat, &json!({"type": "SET_READY", "ready": true}));
            self.drain();
        }
    }

    fn commit(&mut self, seat: usize, at: i64) -> Vec<Vec<Value>> {
        self.at(at);
        let card = self.first_card(seat);
        self.say(seat, &json!({"type": "COMMIT_CARD", "card_id": card}));
        self.drain()
    }

    fn player(&self, hero: &str) -> goa2::engine::clock::PlayerClock {
        self.live
            .clock()
            .expect("clock")
            .player(hero)
            .expect("clock's player")
            .clone()
    }

    /// `proposer` opens a proposal at `at`; returns its id and what the proposer received.
    fn propose(&mut self, proposer: usize, proposal: &Value, at: i64) -> (String, Vec<Value>) {
        self.at(at);
        self.say(proposer, proposal);
        let got = self.drain();
        let id = got[proposer]
            .iter()
            .find(|m| m["type"] == "OVERRIDE_PROPOSED")
            .unwrap_or_else(|| panic!("no proposal: {:?}", got[proposer]))["proposal_id"]
            .as_str()
            .unwrap()
            .to_string();
        (id, got[proposer].clone())
    }

    /// `seat` votes yes at `at`; returns what `watcher` received.
    fn vote(&mut self, seat: usize, id: &str, at: i64, watcher: usize) -> Vec<Value> {
        self.at(at);
        self.say(
            seat,
            &json!({"type": "VOTE_OVERRIDE", "proposal_id": id, "approve": true}),
        );
        self.drain()[watcher].clone()
    }
}

/// Python's defect 2, the opposite: the clock **stays the same** after the rewind, and the
/// proposal's negotiation is charged to nobody.
#[test]
fn the_clock_survives_a_rewind_and_an_open_proposal_stops_it() {
    let mut rig = Rig::new("rewind", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 100_000);

    // Arien confirms at 11 s (spent 10 s of planning) and Brogan at 31 s (spent 30 s).
    rig.commit(0, 11_000);
    rig.commit(1, 31_000);
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 70_000);
    let revision = rig.live.clock().unwrap().revision;

    // Going back to after Arien's card (decision 0). The proposal stays open 60 s: no
    // clock runs in that time.
    let (id, seen) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 1}),
        40_000,
    );
    assert!(
        seen.iter().all(|m| m["type"] != "OVERRIDE_RESOLVED"),
        "{seen:?}"
    );
    assert_eq!(rig.live.clock().unwrap().active_kind, None, "open proposal");
    let seen = rig.vote(1, &id, 100_000, 0);
    let resolved = seen
        .iter()
        .find(|m| m["type"] == "OVERRIDE_RESOLVED")
        .unwrap_or_else(|| panic!("the proposal was not resolved: {seen:?}"));
    assert_eq!(resolved["outcome"], "applied", "{resolved}");

    // The game went back to planning, with Brogan without a card; the clock is the same (it was not
    // recreated: Python recreates it and goes back to waiting for the players) and the 60 s were not charged.
    assert_eq!(rig.live.st.phase, goa2::domain::state::Phase::Planning);
    let clock = rig.live.clock().unwrap();
    assert_eq!(clock.status.name(), "RUNNING");
    assert!(clock.revision > revision);
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 70_000);
    assert_eq!(
        rig.live.clock().unwrap().active_hero_ids,
        ["hero_brogan"],
        "only Brogan went back to thinking"
    );
    // And his clock starts running again from the instant of the resolution.
    rig.commit(1, 105_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 65_000);
}

#[test]
fn a_rewind_to_an_earlier_turn_keeps_the_bank_and_refills_only_the_turn_pools() {
    let lines = fixture("um-contra-um");
    let mut rig = Rig::new("rewind-turno", &lines[0]);
    // 25 Python steps: some turn changes, banks already moved by the time spent and by
    // each turn's increment.
    run_steps(&mut rig, "rewind-turno", &lines[1..=25]);
    let before_turn = {
        let c = rig.live.clock().unwrap();
        (c.turn_round, c.turn_number)
    };
    assert_ne!(before_turn, (1, 1), "the script changed turn");
    let banks_before: Vec<i64> = ["hero_arien", "hero_brogan"]
        .iter()
        .map(|h| rig.player(h).time_bank_ms)
        .collect();
    let revision = rig.live.clock().unwrap().revision;
    let at = lines[25]["at"].as_i64().unwrap() + 5_000;

    // Both vote to go back to the start of the game (decision 0 is the first confirmed card).
    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 0}),
        at,
    );
    let seen = rig.vote(1, &id, at + 1_000, 0);
    let resolved = seen
        .iter()
        .find(|m| m["type"] == "OVERRIDE_RESOLVED")
        .unwrap_or_else(|| panic!("the proposal was not resolved: {seen:?}"));
    assert_eq!(resolved["outcome"], "applied", "{resolved}");
    assert_eq!((rig.live.st.round, rig.live.st.turn), (1, 1));

    let clock = rig.live.clock().unwrap();
    assert_eq!(
        clock.status.name(),
        "RUNNING",
        "the clock was not recreated"
    );
    assert_eq!((clock.turn_round, clock.turn_number), (1, 1));
    assert!(clock.revision > revision);
    assert_eq!(clock.consecutive_automatic_turns, 0);
    for (i, hero) in ["hero_arien", "hero_brogan"].iter().enumerate() {
        let p = rig.player(hero);
        // The turn time comes back full (the table will play it again) and the bank stays the same:
        // it neither goes back to the initial nor gains a turn increment.
        assert_eq!(p.planning_allowance_ms, 6_000, "{hero}");
        assert_eq!(p.resolution_allowance_ms, 8_000, "{hero}");
        assert_eq!(p.time_bank_ms, banks_before[i], "{hero}");
    }
}

/// The `pause` family: after the vote the clock freezes (nobody is charged) and only comes back when everyone
/// marks ready; meanwhile no other proposal opens.
#[test]
fn a_pause_vote_freezes_the_clock_until_everyone_is_ready() {
    let mut rig = Rig::new("pause", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);

    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "pause"}),
        11_000,
    );
    // Open proposal: time does not run.
    assert_eq!(rig.live.clock().unwrap().active_kind, None);
    let seen = rig.vote(1, &id, 12_000, 0);
    assert!(
        seen.iter()
            .any(|m| m["type"] == "OVERRIDE_RESOLVED" && m["outcome"] == "applied"),
        "{seen:?}"
    );
    assert_eq!(rig.live.clock().unwrap().status.name(), "PAUSED");
    assert_eq!(
        rig.live.clock_due_at(),
        None,
        "no deadline armed while paused"
    );
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);

    // Paused, a new proposal is refused.
    rig.at(30_000);
    rig.say(1, &json!({"type": "PROPOSE_OVERRIDE", "family": "pause"}));
    let got = rig.drain();
    assert_eq!(
        got[1][0]["detail"],
        "The match is paused; every player must ready up to resume"
    );

    // Two minutes later everyone marks ready: the clock comes back from where it stopped.
    rig.ready_all(150_000, 1_000);
    assert_eq!(rig.live.clock().unwrap().status.name(), "RUNNING");
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    rig.commit(0, 159_000);
    assert_eq!(
        rig.player("hero_arien").planning_allowance_ms,
        90_000 - 8_000
    );
}

/// An approved `patch` override with the clock running: the vote charges nobody (the clock
/// stops on opening), the operation counts and the clock runs again; the `ov_patch` stays in the log.
#[test]
fn a_patch_vote_charges_nobody_and_the_clock_runs_again() {
    let mut rig = Rig::new("patch", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    rig.commit(0, 11_000);
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 90_000);
    rig.new_log_records();

    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold",
                "args": {"hero_id": "hero_brogan", "value": 11}}),
        20_000,
    );
    assert_eq!(rig.live.clock().unwrap().active_kind, None, "open proposal");
    // The table spends 60 s voting: Brogan does not pay for it.
    let seen = rig.vote(1, &id, 80_000, 0);
    let resolved = seen
        .iter()
        .find(|m| m["type"] == "OVERRIDE_RESOLVED")
        .unwrap_or_else(|| panic!("the proposal was not resolved: {seen:?}"));
    assert_eq!(resolved["outcome"], "applied", "{resolved}");
    assert_eq!(rig.live.st.heroes[1].gold, 11);
    assert_eq!(
        rig.player("hero_brogan").planning_allowance_ms,
        100_000 - 19_000
    );
    assert!(
        rig.live.clock().unwrap().active_kind.is_some(),
        "the clock runs again"
    );
    let logged = rig.new_log_records();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0]["type"], "ov_patch");
    assert_eq!(logged[0]["op"], "set_gold");
    assert_eq!(logged[0]["hero"], "hero_arien");
    assert_eq!(logged[0]["voters"], json!(["hero_arien", "hero_brogan"]));
}

/// With the game paused only `reveal_player` can be proposed (the table recovers a seat without
/// anybody marking ready); the link goes to the players and the game stays paused.
#[test]
fn a_player_link_can_be_revealed_while_the_match_is_paused() {
    let mut rig = Rig::new("reveal", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "pause"}),
        11_000,
    );
    rig.vote(1, &id, 12_000, 0);
    assert_eq!(rig.live.clock().unwrap().status.name(), "PAUSED");

    // A `patch` operation is refused on entry; revealing the link is not.
    rig.at(20_000);
    rig.say(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold",
                "args": {"hero_id": "hero_arien", "value": 1}}),
    );
    let got = rig.drain();
    assert_eq!(
        got[0][0]["detail"],
        "The match is paused; every player must ready up to resume"
    );
    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "reveal_player",
                "args": {"hero_id": "hero_brogan"}}),
        21_000,
    );
    rig.at(22_000);
    rig.say(
        1,
        &json!({"type": "VOTE_OVERRIDE", "proposal_id": id, "approve": true}),
    );
    let got = rig.drain();
    for (seat, received) in got.iter().take(2).enumerate() {
        let links: Vec<&Value> = received
            .iter()
            .filter(|m| m["type"] == "PLAYER_LINK_REVEALED")
            .collect();
        assert_eq!(links.len(), 1, "player {seat}: {received:?}");
        assert_eq!(links[0]["hero_id"], "hero_brogan");
        assert_eq!(links[0]["token"], "token_hero_brogan");
    }
    assert!(
        got[2].iter().all(|m| m["type"] != "PLAYER_LINK_REVEALED"),
        "the spectator does not receive the token: {:?}",
        got[2]
    );
    assert_eq!(rig.live.clock().unwrap().status.name(), "PAUSED");
}

/// Emmitt's ultimate plays two cards: confirming the first does not close planning, so
/// his deadline keeps running. Expired with nothing confirmed, Python confirms a
/// drawn card and closes planning right after (`_apply_planning_timeout`); expired with the
/// first confirmed, it only closes.
#[test]
fn emmitt_with_the_second_card_open_keeps_the_planning_clock_running() {
    for commits_first in [false, true] {
        let head = json!({
            "setup": {
                "map": "forgotten_island", "red": ["Emmitt"], "blue": ["Brogan"],
                "game_type": "QUICK", "cheats": false, "seed": 7, "time_control": long_clock(),
            },
            "heroes": ["hero_emmitt", "hero_brogan"],
        });
        let mut rig = Rig::new("emmitt", &head);
        rig.live.st.heroes[0].level = 8;
        rig.ready_all(1_000, 0);
        if commits_first {
            rig.commit(0, 2_000);
            assert!(
                !rig.player("hero_emmitt").planning_complete,
                "the second card is open"
            );
        }
        rig.commit(1, 3_000);
        rig.new_log_records();
        if !commits_first {
            let hand = rig.live.st.heroes[0].hand.len();
            rig.script.lock().unwrap().push_back((0, hand));
        }
        rig.at(1_000_000);
        rig.live.on_deadline();
        rig.drain();
        let actions: Vec<String> = rig
            .new_log_records()
            .iter()
            .filter(|r| r["type"] == "timer_timeout")
            .map(|r| r["action"].as_str().unwrap().to_string())
            .collect();
        let expected: &[&str] = if commits_first {
            &["finish_planning"]
        } else {
            &["commit", "finish_planning"]
        };
        assert_eq!(actions, expected, "commits_first = {commits_first}");
        assert_ne!(rig.live.st.phase, goa2::domain::state::Phase::Planning);
    }
}
