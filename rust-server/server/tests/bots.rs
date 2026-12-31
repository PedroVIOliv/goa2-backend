//! The bots (F13): creation with `bots`, a game of only bots to the end, the bot's move as an ordinary
//! command (discarded if old, with `automatic` in the log, clock and pause), and the bot's failures
//! (panic, error) that do not take the game down. The parity check against Python is the probe
//! `tools/servidor/sonda_bots.py`.
//!
//! The real games (REST and WebSocket) come from the server on a port, spoken to by the minimal client
//! of `support/net.rs`; the failures come from a `Live` built directly, with the bot's policy swapped.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2::engine::clock::TimeControl;
use goa2::engine::session::GameOptions;
use goa2::py::PyRandom;
use goa2_server::bot_spec::{BotKind, BotSpec};
use goa2_server::bots::{self, Choice, Task};
use goa2_server::config::Config;
use goa2_server::live::{self, BotSide, Cmd, Live, Out, Seat};
use goa2_server::registry::{NewGame, Registry};
use goa2_server::store::Store;
#[path = "support/net.rs"]
mod net;
use net::{Ws, http, json_of, start, ws_path};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// A folder only for this test, deleted at the end by exact name.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f13-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Dir(dir)
    }

    fn config(&self) -> Config {
        Config {
            store: Some(Store {
                replays: self.0.join("replays"),
                games: self.0.join("games"),
            }),
            bot_pace: Duration::ZERO,
            ..Config::default()
        }
    }

    fn log(&self, id: &str) -> Vec<Value> {
        let text = fs::read_to_string(self.0.join("replays").join(format!("{id}.jsonl")))
            .expect("the game's log");
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn meta(&self, id: &str) -> Value {
        let text = fs::read_to_string(self.0.join("games").join(format!("{id}.meta.json")))
            .expect("the game's meta");
        serde_json::from_str(&text).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn random_bot() -> BotSpec {
    BotSpec::new(BotKind::Random)
}

fn body(red: &[&str], blue: &[&str], bots: Value) -> String {
    json!({
        "map_name": "forgotten_island",
        "red_heroes": red,
        "blue_heroes": blue,
        "game_type": "QUICK",
        "bots": bots,
    })
    .to_string()
}

/// The view of a `STATE_UPDATE`/`GAME_STATE`: the phase the game is in.
fn phase(message: &Value) -> Option<&str> {
    message["view"]["phase"].as_str()
}

/// Reads the spectator until the game ends (or time runs out): how many updates came.
fn watch_to_the_end(spectator: &mut Ws, within: Duration) -> usize {
    let deadline = Instant::now() + within;
    let mut updates = 0;
    while Instant::now() < deadline {
        let Some(next) = spectator.try_next() else {
            continue;
        };
        let message = next.expect("the server does not close the spectator");
        if message["type"] == "STATE_UPDATE" {
            updates += 1;
            if phase(&message) == Some("GAME_OVER") {
                return updates;
            }
        }
    }
    panic!("the bots-only game did not end within {within:?} ({updates} updates)");
}

// ---- Creation -------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn creation_validates_bots_like_the_reference() {
    let addr = start(Config {
        create_limit_per_hour: 1000,
        ..Config::default()
    })
    .await;
    let post = |b: String| http(addr, "POST", "/games", Some(&b), None);

    // Without bots, or with `bots` empty or null: the usual game.
    assert_eq!(post(body(&["Arien"], &["Brogan"], Value::Null)).0, 201);
    assert_eq!(post(body(&["Arien"], &["Brogan"], json!({}))).0, 201);
    // A random bot.
    let (status, text) = post(body(
        &["Arien"],
        &["Brogan"],
        json!({"hero_brogan": {"kind": "random"}}),
    ));
    assert_eq!(
        (
            status,
            json_of(&text)["player_tokens"].as_array().map(Vec::len)
        ),
        (201, Some(2))
    );

    // A hero that is not at the table: 400, ids in order, written the way Python writes the list.
    let (status, text) = post(body(
        &["Arien"],
        &["Brogan"],
        json!({"hero_zzz": {"kind": "random"}, "hero_aaa": {"kind": "random"}}),
    ));
    assert_eq!(status, 400, "{text}");
    assert_eq!(
        json_of(&text)["detail"],
        "bot_specs references hero(s) not in the game roster: ['hero_aaa', 'hero_zzz']"
    );

    // `heuristic` and the classic `ismcts` (with or without `search`) are created, as in Python.
    for bots in [
        json!({"hero_brogan": {"kind": "heuristic"}}),
        json!({"hero_brogan": {"kind": "ismcts"}}),
        json!({"hero_brogan": {"kind": "ismcts", "search": {"iterations": 8, "horizon": 1,
                "decision_timeout_seconds": 2.5, "leaf_mode": "bounded_continuation"}}}),
        json!({"hero_brogan": {"kind": "heuristic"}, "hero_arien": {"kind": "ismcts"}}),
    ] {
        let (status, text) = post(body(&["Arien"], &["Brogan"], bots));
        assert_eq!(status, 201, "{text}");
    }
    // What Python creates and this server does not yet play is refused with a clear text, after
    // all the validation: the learned search (`artifact`, B11b) and the leaf's immediate edge.
    let digest = "a".repeat(64);
    for (search, what) in [
        (
            json!({"policy_source": "learned", "artifact": {"reference": "m/x", "digest": digest}}),
            "a learned search ('artifact')",
        ),
        (json!({"leaf_mode": "immediate"}), "leaf_mode 'immediate'"),
    ] {
        let (status, text) = post(body(
            &["Arien"],
            &["Brogan"],
            json!({"hero_brogan": {"kind": "ismcts", "search": search}}),
        ));
        assert_eq!(status, 400, "{text}");
        let detail = json_of(&text)["detail"].as_str().unwrap().to_string();
        assert!(
            detail.contains("'ismcts'")
                && detail.contains(what)
                && detail.contains("does not play"),
            "{detail}"
        );
    }
    // The hero check comes before the type check (Python's order: the hero is from `create_game`).
    let (_, text) = post(body(
        &["Arien"],
        &["Brogan"],
        json!({"hero_zzz": {"kind": "heuristic"}}),
    ));
    assert!(
        json_of(&text)["detail"]
            .as_str()
            .unwrap()
            .starts_with("bot_specs references")
    );

    // The wrong format is 422, in Pydantic's format.
    let (status, text) = post(body(
        &["Arien"],
        &["Brogan"],
        json!({"hero_brogan": {"kind": "foo"}}),
    ));
    assert_eq!(status, 422);
    let error = &json_of(&text)["detail"][0];
    assert_eq!(error["type"], "literal_error");
    assert_eq!(error["loc"], json!(["body", "bots", "hero_brogan", "kind"]));
    let (status, _) = post(body(&["Arien"], &["Brogan"], json!(5)));
    assert_eq!(status, 422);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bot_specs_are_saved_in_the_meta_file() {
    let dir = Dir::new("meta");
    let addr = start(dir.config()).await;
    let (status, text) = http(
        addr,
        "POST",
        "/games",
        Some(&body(
            &["Arien"],
            &["Brogan"],
            json!({"hero_brogan": {"kind": "random"}}),
        )),
        None,
    );
    assert_eq!(status, 201, "{text}");
    let id = json_of(&text)["game_id"].as_str().unwrap().to_string();
    assert_eq!(
        dir.meta(&id)["bot_specs"],
        json!({"hero_brogan": {"kind": "random", "search": null}})
    );
    // Without bots the key does not even appear: the `meta.json` is the usual one.
    let (_, text) = http(
        addr,
        "POST",
        "/games",
        Some(&body(&["Arien"], &["Brogan"], Value::Null)),
        None,
    );
    let plain = json_of(&text)["game_id"].as_str().unwrap().to_string();
    assert!(dir.meta(&plain).get("bot_specs").is_none());
}

// ---- A game of only bots --------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_game_of_random_bots_reaches_the_end_with_a_spectator_watching() {
    let dir = Dir::new("allbots");
    let addr = start(dir.config()).await;
    let (status, text) = http(
        addr,
        "POST",
        "/games",
        Some(&body(
            &["Arien"],
            &["Brogan"],
            json!({"hero_arien": {"kind": "random"}, "hero_brogan": {"kind": "random"}}),
        )),
        None,
    );
    assert_eq!(status, 201, "{text}");
    let created = json_of(&text);
    let id = created["game_id"].as_str().unwrap().to_string();
    let mut spectator = Ws::connect(
        addr,
        &ws_path(&id, created["spectator_token"].as_str().unwrap()),
    );
    let updates = watch_to_the_end(&mut spectator, Duration::from_secs(120));
    assert!(updates > 10, "{updates} updates");

    // The log: every request answer is `automatic`; card and pass, not.
    let log = dir.log(&id);
    let inputs: Vec<&Value> = log.iter().filter(|r| r["type"] == "input").collect();
    assert!(!inputs.is_empty());
    assert!(inputs.iter().all(|r| r["automatic"] == true), "{inputs:?}");
    for r in log
        .iter()
        .filter(|r| r["type"] == "commit" || r["type"] == "pass")
    {
        assert!(r.get("automatic").is_none(), "{r}");
    }
    // The key order is Python's: type, r, t, hero, sel, automatic.
    let keys: Vec<&String> = inputs[0].as_object().unwrap().keys().collect();
    assert_eq!(keys[..5], ["type", "r", "t", "hero", "sel"]);
    assert_eq!(keys[5], "automatic");
}

/// Creates a 1x1 game of only bots, leaves a spectator watching to the end and returns the log.
async fn bots_only_game(name: &str, bots: Value, config: impl FnOnce(&mut Config)) -> Vec<Value> {
    let dir = Dir::new(name);
    let mut cfg = dir.config();
    config(&mut cfg);
    let addr = start(cfg).await;
    let (status, text) = http(
        addr,
        "POST",
        "/games",
        Some(&body(&["Arien"], &["Brogan"], bots)),
        None,
    );
    assert_eq!(status, 201, "{text}");
    let created = json_of(&text);
    let id = created["game_id"].as_str().unwrap().to_string();
    let mut spectator = Ws::connect(
        addr,
        &ws_path(&id, created["spectator_token"].as_str().unwrap()),
    );
    let updates = watch_to_the_end(&mut spectator, Duration::from_secs(180));
    assert!(updates > 10, "{updates} updates");
    dir.log(&id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_game_of_heuristic_bots_reaches_the_end() {
    let log = bots_only_game(
        "hbots",
        json!({"hero_arien": {"kind": "heuristic"}, "hero_brogan": {"kind": "heuristic"}}),
        |_| {},
    )
    .await;
    let inputs: Vec<&Value> = log.iter().filter(|r| r["type"] == "input").collect();
    assert!(!inputs.is_empty());
    assert!(inputs.iter().all(|r| r["automatic"] == true));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_game_of_ismcts_bots_reaches_the_end_with_two_workers() {
    let search = json!({"iterations": 4, "horizon": 1, "decision_timeout_seconds": 15});
    let log = bots_only_game(
        "sbots",
        json!({"hero_arien": {"kind": "ismcts", "search": search},
               "hero_brogan": {"kind": "ismcts", "search": search}}),
        |c| c.search_workers = 2,
    )
    .await;
    assert!(log.iter().any(|r| r["type"] == "commit"));
}

/// The B11a memory proof, by hand (`--ignored`, under `/usr/bin/time -v` on Linux or `-l` on
/// macOS): eight `ismcts`-only games at the same time, with the default search, two workers and
/// eight simultaneous searches, each to the end. The process peak comes from `time`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "heavy: the memory proof of the eight games (docs/construcao.md)"]
async fn eight_ismcts_games_at_once_reach_the_end() {
    let addr = start(Config {
        create_limit_per_hour: 1000,
        bot_searches: 8,
        search_workers: 2,
        bot_pace: Duration::ZERO,
        ..Config::default()
    })
    .await;
    let bots = json!({"hero_arien": {"kind": "ismcts"}, "hero_brogan": {"kind": "ismcts"}});
    let watchers: Vec<_> = (0..8)
        .map(|_| {
            let (status, text) = http(
                addr,
                "POST",
                "/games",
                Some(&body(&["Arien"], &["Brogan"], bots.clone())),
                None,
            );
            assert_eq!(status, 201, "{text}");
            let created = json_of(&text);
            let path = ws_path(
                created["game_id"].as_str().unwrap(),
                created["spectator_token"].as_str().unwrap(),
            );
            std::thread::spawn(move || {
                let mut spectator = Ws::connect(addr, &path);
                watch_to_the_end(&mut spectator, Duration::from_secs(1800))
            })
        })
        .collect();
    for watcher in watchers {
        assert!(watcher.join().expect("the spectator") > 10);
    }
}

// ---- The bot's move ------------------------------------------------------------------------------

fn table_with_bot(
    policy: bots::Policy,
    bot_hero: u8,
    pace: Duration,
    permits: std::sync::Arc<tokio::sync::Semaphore>,
) -> (
    Live,
    mpsc::Receiver<Out>,
    mpsc::Sender<Cmd>,
    mpsc::Receiver<Cmd>,
) {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Quick, 7).expect("game");
    st.events = Events::on();
    let side = BotSide::new(&game, "g1", &[bot_hero], pace, permits).with_policy(policy);
    let mut live = Live::new(
        "g1".into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions::default(),
    )
    .with_bots(side);
    let (tx, rx) = mpsc::channel(64);
    live.bind_bots(tx.downgrade());
    let (out, out_rx) = mpsc::channel(4096);
    live.handle(Cmd::Join {
        seat: Seat::Hero(1 - bot_hero),
        conn: 1,
        tx: out,
    });
    (live, out_rx, tx, rx)
}

fn drain(rx: &mut mpsc::Receiver<Out>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(item) = rx.try_recv() {
        if let Out::Text(text) = item {
            out.push(serde_json::from_slice(&text).expect("JSON do servidor"));
        }
    }
    out
}

/// The next command the bot sent back to the game.
async fn next_answer(rx: &mut mpsc::Receiver<Cmd>) -> bots::Answer {
    match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
        Ok(Some(Cmd::Bot(answer))) => answer,
        other => panic!(
            "expected the bot's answer, got {:?}",
            other.map(|c| c.is_some())
        ),
    }
}

fn permits(n: usize) -> std::sync::Arc<tokio::sync::Semaphore> {
    bots::permits(n)
}

#[tokio::test]
async fn the_bot_answers_through_the_command_queue_and_the_game_applies_it() {
    let (mut live, mut out, _tx, mut rx) =
        table_with_bot(bots::random, 1, Duration::ZERO, permits(1));
    drain(&mut out);
    live.handle(Cmd::Poke);
    // Nothing changed yet: the bot decides outside, and the game did not wait.
    assert!(drain(&mut out).is_empty());
    let answer = next_answer(&mut rx).await;
    assert!(matches!(answer.outcome, Ok(Choice::Card(_))));
    live.handle(Cmd::Bot(answer));
    // The human (hero 0, connected) sees the bot's move as a `STATE_UPDATE`, never an
    // `ACTION_RESULT`.
    let seen = drain(&mut out);
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0]["type"], "STATE_UPDATE");
}

#[tokio::test]
async fn a_stale_answer_is_dropped_without_a_word() {
    let (mut live, mut out, _tx, mut rx) =
        table_with_bot(bots::random, 1, Duration::ZERO, permits(1));
    drain(&mut out);
    live.handle(Cmd::Poke);
    let answer = next_answer(&mut rx).await;

    // Another ticket (the `Job` is not the one the game expects).
    let mut wrong_ticket = bots::Answer {
        outcome: answer.outcome.clone(),
        owed: answer.owed.clone(),
        rng: None,
        ..answer
    };
    wrong_ticket.ticket += 7;
    live.handle(Cmd::Bot(wrong_ticket));
    assert!(drain(&mut out).is_empty());
}

#[tokio::test]
async fn an_answer_for_a_move_that_is_no_longer_owed_is_dropped() {
    let (mut live, mut out, _tx, mut rx) =
        table_with_bot(bots::random, 1, Duration::ZERO, permits(1));
    drain(&mut out);
    live.handle(Cmd::Poke);
    let mut answer = next_answer(&mut rx).await;
    // The owed move is already another (the round moved on, the request changed): the answer does not count.
    answer.owed = match answer.owed {
        bots::Owed::Plan { hero, round, turn } => bots::Owed::Plan {
            hero,
            round: round + 1,
            turn,
        },
        other => other,
    };
    live.handle(Cmd::Bot(answer));
    assert!(drain(&mut out).is_empty());
}

fn panicking(_: &mut PyRandom, _: &Task) -> Result<Choice, String> {
    panic!("o bot quebrou")
}

fn failing(_: &mut PyRandom, _: &Task) -> Result<Choice, String> {
    Err("the bot did not know".into())
}

#[tokio::test]
async fn a_panic_or_an_error_of_the_bot_stops_the_bots_not_the_game() {
    for policy in [panicking as bots::Policy, failing] {
        let (mut live, mut out, _tx, mut rx) =
            table_with_bot(policy, 1, Duration::ZERO, permits(1));
        drain(&mut out);
        live.handle(Cmd::Poke);
        let answer = next_answer(&mut rx).await;
        assert!(answer.outcome.is_err());
        live.handle(Cmd::Bot(answer));
        // Nothing was applied and no other task went out: the bot stopped, without a loop.
        assert!(drain(&mut out).is_empty());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), rx.recv())
                .await
                .is_err(),
            "the bot cannot insist by itself"
        );
        // The game goes on serving, and the next outside command gives the turn to the bot again.
        live.handle(Cmd::Text {
            conn: 1,
            text: json!({"type": "GET_VIEW"}).to_string(),
        });
        let seen = drain(&mut out);
        assert!(seen.iter().any(|m| m["type"] == "STATE_UPDATE"), "{seen:?}");
        let again = next_answer(&mut rx).await;
        assert!(again.outcome.is_err());
    }
}

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn slow(rng: &mut PyRandom, task: &Task) -> Result<Choice, String> {
    let now = NOW.fetch_add(1, Ordering::SeqCst) + 1;
    PEAK.fetch_max(now, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(80));
    NOW.fetch_sub(1, Ordering::SeqCst);
    bots::random(rng, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_process_wide_cap_limits_simultaneous_decisions() {
    let shared = permits(2);
    let mut tables: Vec<_> = (0..5)
        .map(|_| table_with_bot(slow, 1, Duration::ZERO, shared.clone()))
        .collect();
    for (live, _, _, _) in &mut tables {
        live.handle(Cmd::Poke);
    }
    for (_, _, _, rx) in &mut tables {
        let answer = next_answer(rx).await;
        assert!(answer.outcome.is_ok());
    }
    let peak = PEAK.load(Ordering::SeqCst);
    assert!(
        peak <= 2,
        "{peak} decisions at the same time with the cap at 2"
    );
    assert!(peak >= 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_a_human_at_the_table_the_bot_waits_between_moves() {
    // Two bots and a human who does not play: the bots' two cards come out one at a time, with the pause.
    let pace = Duration::from_millis(400);
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) = create_game(
        board,
        &heroes,
        &["Arien", "Wasp"],
        &["Brogan"],
        GameType::Quick,
        7,
    )
    .expect("game");
    st.events = Events::on();
    let side = BotSide::new(&game, "g2", &[1, 2], pace, permits(2));
    let mut live = Live::new(
        "g2".into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions::default(),
    )
    .with_bots(side);
    let (tx, rx) = mpsc::channel(64);
    live.bind_bots(tx.downgrade());
    let (out, mut out_rx) = mpsc::channel(4096);
    live.handle(Cmd::Join {
        seat: Seat::Hero(0),
        conn: 1,
        tx: out,
    });
    drain(&mut out_rx);
    let started = Instant::now();
    tokio::spawn(live::run(live, rx));
    tx.send(Cmd::Poke).await.unwrap();

    let mut moments = Vec::new();
    while moments.len() < 2 && started.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        for message in drain(&mut out_rx) {
            if message["type"] == "STATE_UPDATE" {
                moments.push(started.elapsed());
            }
        }
    }
    assert_eq!(moments.len(), 2, "{moments:?}");
    assert!(moments[0] < Duration::from_millis(300), "{moments:?}");
    assert!(
        moments[1] - moments[0] >= Duration::from_millis(350),
        "the 400 ms pause was not respected: {moments:?}"
    );
}

// ---- Clock --------------------------------------------------------------------------------------

fn timed(seconds: i64) -> TimeControl {
    TimeControl::validate(&json!({
        "planning_allowance_seconds": seconds, "resolution_allowance_seconds": seconds,
        "initiative_bonus_seconds": 0, "response_grant_seconds": seconds,
        "initial_time_bank_seconds": 5, "time_bank_increment_seconds": 0,
        "max_time_bank_seconds": 5, "upgrade_allowance_seconds": seconds,
        // Advisory: bots' moves are not human ones, so enforced clocks would suspend a table of bots.
        "automatic_turn_limit": 0, "enforce_timeouts": false,
    }))
    .expect("valid time_control")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bots_ready_up_on_a_timed_game_and_play_once_the_clock_runs() {
    let dir = Dir::new("timed");
    let id = {
        let registry = Registry::new(dir.config()).expect("registry");
        let created = registry
            .create(NewGame {
                map_name: "forgotten_island".into(),
                red: vec!["Arien".into()],
                blue: vec!["Brogan".into()],
                game_type: GameType::Quick,
                cheats_enabled: false,
                player_names: vec![],
                time_control: Some(timed(60)),
                bots: vec![("hero_brogan".into(), random_bot())],
            })
            .await
            .expect("create");
        created.game_id
    };
    // A new registry over the same disk: the game comes back with the bots that `meta.json` kept.
    let registry = Registry::new(dir.config()).expect("registry");
    let tx = registry.game(&id).await.expect("the game comes back");
    let conn = registry.next_conn_id();
    let (out, mut out_rx) = mpsc::channel(4096);
    tx.send(Cmd::Join {
        seat: Seat::Hero(0),
        conn,
        tx: out,
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let first = drain(&mut out_rx);
    let clock = |v: &[Value]| {
        v.iter()
            .rev()
            .find_map(|m| m["view"]["clock"]["status"].as_str().map(str::to_string))
    };
    // The bot already marked "ready" (on the return) and the clock waits only for the human; without a clock running,
    // no bot plays.
    assert_eq!(
        clock(&first).as_deref(),
        Some("WAITING_FOR_PLAYERS"),
        "{first:?}"
    );
    assert!(
        !dir.log(&id)
            .iter()
            .any(|r| r["type"] == "commit" || r["type"] == "pass"),
        "the bot played with the clock stopped"
    );

    tx.send(Cmd::Text {
        conn,
        text: json!({"type": "SET_READY", "ready": true}).to_string(),
    })
    .await
    .unwrap();
    // The human is the last to get ready: the clock runs and the bot plays its planning.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut moved = false;
    while Instant::now() < deadline && !moved {
        tokio::time::sleep(Duration::from_millis(50)).await;
        moved = dir
            .log(&id)
            .iter()
            .any(|r| (r["type"] == "commit" || r["type"] == "pass") && r["hero"] == "hero_brogan");
    }
    assert!(moved, "the bot did not play after the clock ran");
    let seen = drain(&mut out_rx);
    assert!(
        seen.iter().any(|m| m["type"] == "READY_UPDATED"),
        "{seen:?}"
    );
    assert_eq!(clock(&seen).as_deref(), Some("RUNNING"), "{seen:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timed_game_of_bots_starts_its_own_clock_and_finishes() {
    let dir = Dir::new("timedbots");
    let registry = Registry::new(dir.config()).expect("registry");
    let created = registry
        .create(NewGame {
            map_name: "forgotten_island".into(),
            red: vec!["Arien".into()],
            blue: vec!["Brogan".into()],
            game_type: GameType::Quick,
            cheats_enabled: false,
            player_names: vec![],
            time_control: Some(timed(600)),
            bots: vec![
                ("hero_arien".into(), random_bot()),
                ("hero_brogan".into(), random_bot()),
            ],
        })
        .await
        .expect("create");
    let tx = registry.game(&created.game_id).await.expect("starts");
    let (out, mut out_rx) = mpsc::channel(65_536);
    tx.send(Cmd::Join {
        seat: Seat::Spectator,
        conn: registry.next_conn_id(),
        tx: out,
    })
    .await
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut over = false;
    let mut last = Value::Null;
    while Instant::now() < deadline && !over {
        tokio::time::sleep(Duration::from_millis(100)).await;
        for m in drain(&mut out_rx) {
            over |= phase(&m) == Some("GAME_OVER");
            last = m;
        }
    }
    let log = dir.log(&created.game_id);
    assert!(
        over,
        "the bots game with a clock did not end: {} lines in the log, last {:?}; clock {:?} phase {:?}",
        log.len(),
        log.last(),
        last["view"]["clock"],
        last["view"]["phase"]
    );
    assert!(
        dir.log(&created.game_id)
            .iter()
            .any(|r| r["type"] == "clock")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_spectator_slows_the_bots_instead_of_being_dropped() {
    let registry = Registry::new(Config::default()).expect("registry");
    let created = registry
        .create(NewGame {
            map_name: "forgotten_island".into(),
            red: vec!["Arien".into()],
            blue: vec!["Brogan".into()],
            game_type: GameType::Quick,
            cheats_enabled: false,
            player_names: vec![],
            time_control: None,
            bots: vec![
                ("hero_arien".into(), random_bot()),
                ("hero_brogan".into(), random_bot()),
            ],
        })
        .await
        .expect("create");
    let tx = registry.game(&created.game_id).await.expect("starts");
    // The server's output queue (8 messages) and a reader that takes 3 ms per message: the bots
    // play hundreds of times per second, and without waiting for the client the queue would fill and the connection
    // would be closed.
    let (out, mut out_rx) = mpsc::channel(8);
    tx.send(Cmd::Join {
        seat: Seat::Spectator,
        conn: registry.next_conn_id(),
        tx: out,
    })
    .await
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut updates = 0;
    let mut over = false;
    while Instant::now() < deadline && !over {
        match tokio::time::timeout(Duration::from_secs(5), out_rx.recv()).await {
            Ok(Some(Out::Text(text))) => {
                let message: Value = serde_json::from_slice(&text).unwrap();
                if message["type"] == "STATE_UPDATE" {
                    updates += 1;
                    over = phase(&message) == Some("GAME_OVER");
                }
                tokio::time::sleep(Duration::from_millis(3)).await;
            }
            Ok(Some(Out::Close(code, why))) => {
                panic!("the slow connection was closed: {code} {why}")
            }
            Ok(None) => {
                panic!("the server dropped the slow connection after {updates} updates")
            }
            Err(_) => panic!("the game stopped after {updates} updates"),
        }
    }
    assert!(over, "the game did not end ({updates} updates)");
}
