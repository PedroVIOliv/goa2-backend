//! The age-based cleanup checked against Python (batch C of the sweep): `Registry::sweep_at` against
//! what Python's `GameRegistry` leaves standing after `expire_unjoined_games`,
//! `cleanup_stale_games`, `unload_idle_finished_games` and `cleanup_old_replays`.
//!
//! `tests/fixtures/limpeza.json` was recorded by `tools/servidor/gravar_limpeza.py` (Python's real
//! cleanup, over games and replays with assembled ages). Each scenario says how to set up the
//! game (opened or not, with a move or not, age of the file, of the log and of creation, held by a
//! bug report or link, spectator connected) and what was left: the token is still valid (`registered`),
//! the game's file (`save`, the `meta.json` here) and the log (`replay`).
//!
//! Two intentional differences, each with the reason in the code below (`by_design`).

use goa2::domain::state::GameType;
use goa2_server::config::Config;
use goa2_server::registry::{NewGame, Registry};
use goa2_server::store::{self, Meta, Store};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

/// A folder only for this test, deleted at the end by exact name.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-limpeza-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Dir(dir)
    }

    fn store(&self) -> Store {
        Store {
            replays: self.0.join("replays"),
            games: self.0.join("games"),
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn game() -> NewGame {
    NewGame {
        map_name: "forgotten_island".into(),
        red: vec!["Arien".into()],
        blue: vec!["Brogan".into()],
        game_type: GameType::Long,
        cheats_enabled: false,
        player_names: vec![],
        time_control: None,
        bots: Vec::new(),
    }
}

/// Sets a file's write time `hours` hours in the past.
fn age(path: &Path, hours: f64) {
    let when = SystemTime::now() - Duration::from_secs_f64(hours * HOUR as f64);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

/// What Rust does on purpose differently from Python: `(round, scenario) -> (registered, save,
/// replay)`, with the reason.
fn by_design(run: &str, scenario: &str) -> Option<(bool, bool, bool, &'static str)> {
    match (run, scenario) {
        // The log is the game in Rust (the state is redone from it): deleting it with the game alive would
        // lose it. Python, which keeps the game in `save`, deletes the old replay anyway.
        ("partida-dura-mais-que-o-replay", "viva-replay-velho") => Some((
            true,
            true,
            true,
            "the log of a game that still exists is never deleted by the replay deadline",
        )),
        // `GOA2_GAME_TTL_DAYS=0` in Python makes every game with an age go past the limit (deletes everything
        // every hour); in Rust `0` turns off the deadline (see `Config::game_ttl`).
        ("ttl-zero", "fresca") => Some((true, true, true, "`0` turns off the deadline in Rust")),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_age_cleanup_matches_python() {
    let path = format!(
        "{}/../tests/fixtures/limpeza.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let runs: Vec<Value> = serde_json::from_str(&fs::read_to_string(&path).expect(&path)).unwrap();
    let mut checked = 0;
    for run in &runs {
        let run_name = run["name"].as_str().unwrap();
        // Unloading from memory (finished and idle game) needs `Stats::touch`, which only the
        // crate reaches: its test is `the_sweep_unloads_only_finished_games_with_nobody_connected`
        // (`server/src/registry.rs`), with the same rules that this round recorded from Python (finished
        // and idle for over 1 h leaves; with a player, spectator or open vote, or running, it stays).
        if run_name == "descarga" {
            continue;
        }
        let dir = Dir::new(run_name);
        let store = dir.store();
        let game_ttl = match run["env"]["GOA2_GAME_TTL_DAYS"].as_str() {
            None => Some(Duration::from_secs(5 * DAY)),
            Some("0") => None,
            Some(days) => Some(Duration::from_secs(days.parse::<u64>().unwrap() * DAY)),
        };
        let reg = Registry::new(Config {
            store: Some(store.clone()),
            share_dir: Some(dir.0.join("shares")),
            bug_report_dir: Some(dir.0.join("bug_reports")),
            test_seed: Some(5),
            game_ttl,
            replay_ttl: Some(Duration::from_secs(30 * DAY)),
            ..Config::default()
        })
        .expect("registry");
        fs::create_dir_all(dir.0.join("shares")).unwrap();
        fs::create_dir_all(dir.0.join("bug_reports")).unwrap();
        fs::create_dir_all(&store.replays).unwrap();

        // Each scenario becomes the Rust game's id (or, in an orphan, the file name).
        let mut ids = Vec::new();
        let mut tokens: Vec<Option<String>> = Vec::new();
        let mut keep_alive = Vec::new();
        for (n, sc) in run["scenarios"].as_array().unwrap().iter().enumerate() {
            let n = n + 1;
            let id;
            let mut token = None;
            if sc["orphan"].as_bool() == Some(true) {
                id = format!("orfao{n:02}");
                let log = store.log_path(&id);
                fs::write(&log, "{\"type\":\"setup\"}\n").unwrap();
                age(&log, sc["replay_h"].as_f64().unwrap());
            } else {
                let created = reg.create(game()).await.expect("create");
                id = created.game_id.clone();
                token = Some(created.player_tokens[0].1.clone());
                let (meta_path, log_path) = (store.meta_path(&id), store.log_path(&id));
                if sc["decisions"].as_bool() == Some(true) {
                    let line = json!({"type": "commit", "r": 1, "t": 1, "hero": "hero_arien", "card": "x"});
                    store::append_line(&log_path, &line.to_string()).unwrap();
                }
                let mut meta = Meta::read(&meta_path).unwrap();
                meta.joined = sc["joined"].as_bool().unwrap_or(true);
                meta.created_at =
                    store::now_secs() - sc["created_h"].as_f64().unwrap() * HOUR as f64;
                meta.write(&meta_path).unwrap();
                match sc["save_h"].as_f64() {
                    Some(h) => age(&meta_path, h),
                    None => fs::remove_file(&meta_path).unwrap(),
                }
                age(&log_path, sc["replay_h"].as_f64().unwrap());
                if sc["spectator"].as_bool() == Some(true) {
                    let tx = reg.game(&id).await.expect("starts");
                    let (out, rx) = tokio::sync::mpsc::channel(8);
                    tx.send(goa2_server::live::Cmd::Join {
                        seat: goa2_server::live::Seat::Spectator,
                        conn: 1,
                        tx: out,
                    })
                    .await
                    .unwrap();
                    keep_alive.push((tx, rx));
                    // Gives the task time to count the connection.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                // The game's and log's file clock was set after the task touched them.
            }
            match sc["pin"].as_str() {
                Some(kind @ ("report" | "resolved")) => {
                    let report = json!({
                        "id": format!("br_{n:08}"), "game_id": id, "title": "t", "description": "d",
                        "reporter_hero": null, "decision_index": 0, "round": 1, "turn": 1,
                        "status": if kind == "report" { "open" } else { "resolved" },
                        "created_at": 1.0, "resolved_at": null
                    });
                    fs::write(
                        dir.0.join("bug_reports").join(format!("br_{n:08}.json")),
                        report.to_string(),
                    )
                    .unwrap();
                }
                Some("share") => {
                    let share = dir.0.join("shares").join(format!("tok{n:08}"));
                    fs::create_dir_all(&share).unwrap();
                    fs::write(
                        share.join("meta.json"),
                        json!({"token": format!("tok{n:08}"), "game_id": id, "total_decisions": 0})
                            .to_string(),
                    )
                    .unwrap();
                }
                _ => {}
            }
            ids.push(id);
            tokens.push(token);
        }
        reg.sweep_at(store::now_secs()).await;

        for ((sc, id), token) in run["scenarios"]
            .as_array()
            .unwrap()
            .iter()
            .zip(&ids)
            .zip(&tokens)
        {
            let name = sc["name"].as_str().unwrap();
            let want = &sc["expected"];
            let mut expected = (
                want["registered"].as_bool().unwrap(),
                want["save"].as_bool().unwrap(),
                want["replay"].as_bool().unwrap(),
            );
            if let Some((r, s, l, _why)) = by_design(run_name, name) {
                expected = (r, s, l);
            }
            let got = (
                token
                    .as_deref()
                    .is_some_and(|t| reg.resolve_token(t).is_some()),
                store.meta_path(id).exists(),
                store.log_path(id).exists(),
            );
            assert_eq!(
                got, expected,
                "{run_name} / {name}: (registered, save, replay)"
            );
            checked += 1;
        }
        drop(keep_alive);
    }
    assert_eq!(checked, 22);
}
