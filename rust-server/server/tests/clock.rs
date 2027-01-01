//! The game clock (F6), **without waiting real time**: the time is injected (`Live::with_time_source`).
//!
//! The clock **survives the rewind** and the restart, the pause by consensus, and the
//! refusal of the undo after an automatic decision.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2::engine::clock::TimeControl;
use goa2::engine::replay::{RULES_VERSION, Setup};
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, GameLog, Live, Out, Seat};
use goa2_server::store::{Meta, Store};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::fs;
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

/// The clock **stays the same** after the rewind, the turn starts again with its full time, and the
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
    // recreated) and the turn has its full time, which the 60 s were not taken from.
    assert_eq!(rig.live.st.phase, goa2::domain::state::Phase::Planning);
    let clock = rig.live.clock().unwrap();
    assert_eq!(clock.status.name(), "RUNNING");
    assert!(clock.revision > revision);
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 100_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 100_000);
    assert_eq!(
        rig.live.clock().unwrap().active_hero_ids,
        ["hero_brogan"],
        "only Brogan went back to thinking"
    );
    // The turn played again counts as automatic if nobody plays it (the suspension).
    assert!(!rig.live.clock().unwrap().human_action_seen_this_turn);
    // And his clock starts running again from the instant of the resolution.
    rig.commit(1, 105_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 95_000);
}

/// Going back inside the turn being played, after the clock chose a card for somebody: he chooses
/// again, with the turn's time. Left locked, and no clock running, an absent player stopped the table.
#[test]
fn a_rewind_inside_the_turn_frees_whoever_the_clock_played_for() {
    let mut rig = Rig::new("rewind-locked", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    rig.commit(0, 11_000);
    let hand = rig.live.st.heroes[1].hand.len();
    rig.script.lock().unwrap().push_back((0, hand));
    // 100 s of planning and 30 s of bank.
    rig.at(131_000);
    rig.live.on_deadline();
    rig.drain();
    assert!(rig.player("hero_brogan").planning_locked_by_timeout);

    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 1}),
        140_000,
    );
    rig.vote(1, &id, 141_000, 0);
    assert_eq!(rig.live.st.phase, goa2::domain::state::Phase::Planning);
    let brogan = rig.player("hero_brogan");
    assert!(!brogan.planning_locked_by_timeout);
    assert_eq!(
        (brogan.planning_allowance_ms, brogan.time_bank_ms),
        (100_000, 0),
        "the turn's time comes back, the bank does not"
    );
    assert_eq!(rig.live.clock().unwrap().active_hero_ids, ["hero_brogan"]);
    assert_eq!(rig.live.clock_due_at(), Some(241_000));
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

/// Python's `prepare_timed_mutation`: a proposal that passes while the clock is stopped is lost, and
/// only whoever sent the last message hears why.
#[test]
fn a_proposal_that_passes_on_a_stopped_clock_is_refused() {
    let mut rig = Rig::new("stopped-vote", &head_1v1(long_clock()));
    let gold = json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold",
                      "args": {"hero_id": "hero_brogan", "value": 11}});
    // Nobody is ready. Twice: the lost proposal does not stay open.
    for at in [1_000, 2_000] {
        let (id, _) = rig.propose(0, &gold, at);
        rig.at(at + 500);
        rig.say(
            1,
            &json!({"type": "VOTE_OVERRIDE", "proposal_id": id, "approve": true}),
        );
        let got = rig.drain();
        assert_eq!(
            got[1].last().unwrap()["detail"],
            "Waiting for every player to be ready before starting the timed match"
        );
        for seen in &got {
            assert!(
                seen.iter()
                    .all(|m| m["type"] != "OVERRIDE_RESOLVED" && m["type"] != "STATE_UPDATE"),
                "{seen:?}"
            );
        }
    }
    assert_eq!(rig.live.st.heroes[1].gold, 0);
}

/// A finished game that the rewind reopens runs again, and the log says so.
#[test]
fn a_rewind_resumes_the_clock_of_a_finished_game() {
    let mut rig = Rig::new("finished-rewind", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_life_counters",
                "args": {"team": "RED", "value": 0}}),
        2_000,
    );
    rig.vote(1, &id, 3_000, 0);
    assert_eq!(rig.live.clock().unwrap().status.name(), "FINISHED");
    rig.new_log_records();

    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 0}),
        4_000,
    );
    rig.vote(1, &id, 5_000, 0);
    assert_eq!(rig.live.clock().unwrap().status.name(), "RUNNING");
    let logged = rig.new_log_records();
    assert!(
        logged
            .iter()
            .any(|r| r["type"] == "clock" && r["event"] == "RESUMED"),
        "{logged:?}"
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
