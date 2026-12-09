//! B10: the generator plays and records whole games (`goa2_bot::generate`), with the production agent
//! (the hybrid search, the real network) and B6's recorder.
//!
//! The decision-by-decision check with Python is in `tools/conferencia/bot/conferir_geracao.py`
//! (it needs the Python generator run on the same seeds). Here we prove what does not depend on
//! it: the game comes out published and readable, the format is what training reads, the same seed gives the
//! same game with any number of threads, the resume skips what is done, the
//! broken game is recorded without stopping the run, and the cut one is not published.

mod support;

use goa2::domain::state::GameType;
use goa2_bot::generate::Shared;
use goa2_bot::generate::arena::{Opponent, Pairing, Variant, play_pairing};
use goa2_bot::generate::plan::{GameSpec, PlanOptions, parse_pool, plan_games};
use goa2_bot::generate::run::{RunOptions, Summary, run};
use goa2_bot::net::Net;
use goa2_bot::npz::{Array, Data, read_npz};
use goa2_bot::record::split_rows;
use goa2_bot::tensor::schema::Schemas;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use support::{fixtures, heroes};

/// A temporary folder only for this proof, deleted on exit (only what the test created).
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("goa2-gerar-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temporary folder");
        Scratch(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn shared(max_rounds: u16, iterations: u32) -> Shared {
    let rede = fixtures().join("../rede");
    let net = Net::load(&rede.join("h3-b.goa2net")).expect("network");
    Shared {
        model_digest: net.source().model_digest.clone(),
        net: Arc::new(net),
        schemas: Schemas::load(&rede).expect("schemas"),
        heroes: heroes(),
        namespace: "gen1-npz-v1".into(),
        iterations,
        map: "forgotten_island".into(),
        game_type: GameType::Long,
        max_rounds,
        max_steps: 50_000,
        generation_id: "gen1-npz-v1:teste".into(),
        source_revision: "teste".into(),
        dirty_tree_hash: "clean".into(),
    }
}

/// The 1v1 games of seeds `first..first + games` (the two 7-round ones of seeds 104
/// and 105 play in seconds).
fn plan(out: &Path, first: u64, games: u64) -> Vec<GameSpec> {
    plan_sized(out, first, games, 1)
}

fn plan_sized(out: &Path, first: u64, games: u64, size: usize) -> Vec<GameSpec> {
    plan_games(&PlanOptions {
        out: out.to_path_buf(),
        games,
        validation_games: 0,
        first_seed: first,
        formats: vec![size],
        pool: parse_pool(goa2_bot::generate::plan::PRODUCTION_POOL),
        namespace: "gen1-npz-v1".into(),
    })
    .expect("plan")
}

fn options(threads: usize, out: &Path) -> RunOptions {
    RunOptions {
        threads,
        failures: Some(out.join("falhas.jsonl")),
    }
}

fn run_quietly(shared: &Shared, games: &[GameSpec], opts: &RunOptions) -> Summary {
    run(shared, games, opts, &|_| {})
}

fn meta_of(dir: &Path) -> Value {
    let text = fs::read_to_string(dir.join("meta.json")).expect("meta.json");
    serde_json::from_str(&text).expect("JSON")
}

/// All the `.npz` files of a game, in name order, read.
fn chunks(dir: &Path) -> Vec<(String, Vec<(String, Array)>)> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("folder")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".npz"))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|n| {
            let bytes = fs::read(dir.join(&n)).expect("npz");
            let arrays = read_npz(&bytes).expect("reads the npz");
            (n, arrays)
        })
        .collect()
}

/// The folders of an output (the published and the hidden ones) in `train/`.
fn entries(out: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(out.join("train"))
        .map(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[test]
fn a_game_is_published_in_the_format_the_training_reads() {
    let shared = shared(40, 9);
    let out = Scratch::new("publishes");
    let games = plan(out.path(), 104, 1);
    let summary = run_quietly(&shared, &games, &options(1, out.path()));
    assert_eq!((summary.played, summary.failed, summary.cut), (1, 0, 0));
    // The folder published and none hidden.
    assert_eq!(entries(out.path()), ["0000104-1v1"]);
    let dir = out.path().join("train/0000104-1v1");
    let meta = meta_of(&dir);
    let keys: Vec<&str> = meta
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "red",
            "blue",
            "split",
            "world_seed",
            "moves",
            "format",
            "game_id",
            "game",
            "winner",
            "rounds",
            "policy_rows",
            "value_rows",
            "policy_chunks",
            "value_chunks",
            "boundaries",
            "decision_schema_digest",
            "value_schema_digest"
        ]
    );
    assert_eq!(meta["format"], "goa2-gen1-npz-v1");
    assert_eq!(meta["split"], "training");
    assert!(matches!(meta["winner"].as_str(), Some("RED" | "BLUE")));
    assert_eq!(meta["game_id"], meta["game"]["game_id"]);
    assert_eq!(meta["game"]["generation_id"], "gen1-npz-v1:teste");
    assert_eq!(
        meta["game"]["source_model_digest"],
        "e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37"
    );
    // The schema digests are the network's (the training reader checks them).
    assert_eq!(
        meta["decision_schema_digest"],
        "2621c42428d9b48279aeb5ac0bc1bd60edd32ae04f28ac995c8756d78187f0a3"
    );
    assert_eq!(
        meta["value_schema_digest"],
        "842328b1cd43866ff7db2bd0ddbb3fd3d8ea9f94923b08204f89dd73b59d466c"
    );

    // The `meta.json` counts are those of the chunks, with 64 rows per chunk (the last, the remainder).
    let all = chunks(&dir);
    for (head, rows_key, chunks_key) in [
        ("policy", "policy_rows", "policy_chunks"),
        ("value", "value_rows", "value_chunks"),
    ] {
        let rows = meta[rows_key].as_u64().expect("rows") as usize;
        let files: Vec<_> = all.iter().filter(|(n, _)| n.starts_with(head)).collect();
        assert_eq!(files.len() as u64, meta[chunks_key].as_u64().expect("n"));
        assert_eq!(files.len(), rows.div_ceil(64), "{head}");
        let mut counted = 0;
        for (n, arrays) in &files {
            let split = split_rows(arrays).unwrap_or_else(|e| panic!("{n}: {e}"));
            counted += split.len();
            if head == "policy" {
                for row in split {
                    let (_, targets) = row
                        .iter()
                        .find(|(k, _)| k == "policy_targets")
                        .expect("target");
                    let Data::F32(p) = &targets.data else {
                        panic!("the target is float32");
                    };
                    let sum: f32 = p.iter().sum();
                    assert!((sum - 1.0).abs() < 1e-5, "{n}: sum {sum}");
                    assert!(p.iter().all(|x| (0.0..=1.0).contains(x)));
                }
            }
        }
        assert_eq!(counted, rows, "{head}");
    }

    // The list of moves: one entry per decision, and the rehearsed upgrade carries the score in fifth place.
    let moves = meta["moves"].as_array().expect("moves");
    assert!(moves.len() >= meta["policy_rows"].as_u64().expect("n") as usize);
    let upgrades: Vec<_> = moves.iter().filter(|m| m[2] == "UPGRADE_PHASE").collect();
    assert!(!upgrades.is_empty(), "a 7-round game has upgrades");
    assert!(
        upgrades
            .iter()
            .all(|m| m.as_array().is_some_and(|l| l.len() == 5))
    );
}

#[test]
fn the_same_seed_gives_the_same_game_in_any_number_of_threads_and_resumes() {
    let shared = shared(40, 9);
    let one = Scratch::new("one");
    let two = Scratch::new("two");
    let games_one = plan(one.path(), 104, 2);
    let games_two = plan(two.path(), 104, 2);
    let a = run_quietly(&shared, &games_one, &options(1, one.path()));
    let b = run_quietly(&shared, &games_two, &options(2, two.path()));
    assert_eq!((a.played, b.played), (2, 2), "{a:?} {b:?}");
    assert_eq!(entries(one.path()), entries(two.path()));
    for name in entries(one.path()) {
        let (x, y) = (
            one.path().join("train").join(&name),
            two.path().join("train").join(&name),
        );
        assert_eq!(
            fs::read(x.join("meta.json")).expect("meta"),
            fs::read(y.join("meta.json")).expect("meta"),
            "{name}: meta.json"
        );
        assert_eq!(chunks(&x), chunks(&y), "{name}: tensors");
    }
    // Resume: no game that is done gets redone.
    let again = run_quietly(&shared, &games_one, &options(2, one.path()));
    assert_eq!((again.skipped, again.played, again.failed), (2, 0, 0));
}

#[test]
fn a_broken_game_is_recorded_and_the_run_goes_on() {
    let shared = shared(40, 9);
    let out = Scratch::new("broken");
    let mut games = plan(out.path(), 104, 2);
    // The first uses a hero that does not exist: `create` refuses, the game breaks.
    games[0].red = vec!["Ninguem".into()];
    let summary = run_quietly(&shared, &games, &options(1, out.path()));
    assert_eq!((summary.played, summary.failed), (1, 1), "{summary:?}");
    assert_eq!(entries(out.path()), ["0000105-1v1"]);
    let ledger = fs::read_to_string(out.path().join("falhas.jsonl")).expect("ledger");
    let lines: Vec<Value> = ledger
        .lines()
        .map(|l| serde_json::from_str(l).expect("row"))
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["seed"], 104);
    assert!(
        lines[0]["error"]
            .as_str()
            .is_some_and(|e| e.contains("Ninguem")),
        "{}",
        lines[0]
    );
}

#[test]
fn a_search_that_fails_discards_the_game_without_leaving_a_folder() {
    // More simulations than the tree's cap: the first search refuses the configuration.
    let shared = shared(40, 10_000_000);
    let out = Scratch::new("search");
    let games = plan(out.path(), 104, 1);
    let summary = run_quietly(&shared, &games, &options(1, out.path()));
    assert_eq!((summary.played, summary.failed), (0, 1), "{summary:?}");
    assert!(entries(out.path()).is_empty(), "{:?}", entries(out.path()));
    let ledger = fs::read_to_string(out.path().join("falhas.jsonl")).expect("ledger");
    assert!(ledger.contains("search"), "{ledger}");
}

#[test]
fn a_game_cut_by_the_round_ceiling_is_not_published() {
    let shared = shared(1, 9);
    let out = Scratch::new("cut");
    let games = plan(out.path(), 104, 1);
    let summary = run_quietly(&shared, &games, &options(1, out.path()));
    assert_eq!((summary.played, summary.failed, summary.cut), (0, 0, 1));
    assert!(entries(out.path()).is_empty(), "{:?}", entries(out.path()));
}

/// Seed 400031 in 3v3 (Min, NebKher and Sabina against Razzle, Garrus and Emmitt) reaches a
/// position with NebKher's topology split and Emmitt's radius aura at the same time: measuring the
/// aura goes through the topology, which asks whether the target is immune to NebKher, which measures the aura again.
/// Without the `is_immune_to_actor` guard the question repeated until it blew the thread's stack and
/// brought down the whole process (Python raises `RecursionError`). The game has to finish.
#[test]
fn the_topology_and_the_radius_aura_do_not_ask_each_other_forever() {
    let shared = shared(40, 9);
    let out = Scratch::new("aura");
    let games = plan_sized(out.path(), 400_031, 1, 3);
    assert_eq!(games[0].red, ["Min", "NebKher", "Sabina"]);
    assert_eq!(games[0].blue, ["Razzle", "Garrus", "Emmitt"]);
    let summary = run_quietly(&shared, &games, &options(1, out.path()));
    assert_eq!((summary.played, summary.failed, summary.cut), (1, 0, 0));
}

/// The gate and the strength yardstick play one pair (the agent on each side) against the plain rule of
/// thumb and against the classic material search, and the result is coherent: the winner, and
/// whether it was the agent.
#[test]
fn the_arena_plays_a_pair_against_the_rule_of_thumb_and_against_the_classic_search() {
    let shared = shared(8, 3);
    let pool = parse_pool("Arien,Brogan,Min,Wasp");
    for opponent in [Opponent::Thumb, Opponent::Classic] {
        for agent_red in [true, false] {
            let pairing = Pairing {
                seed: 50_000,
                agent_red,
            };
            let game = play_pairing(&shared, &pool, 1, Variant::Production, opponent, pairing)
                .unwrap_or_else(|e| panic!("{opponent:?} {agent_red}: {e}"));
            assert_eq!(game.heroes.len(), 2);
            let agent_team = if agent_red { "RED" } else { "BLUE" };
            assert_eq!(
                game.agent_won,
                game.winner.map(|winner| winner == agent_team),
                "{opponent:?} {agent_red}"
            );
        }
    }
}
