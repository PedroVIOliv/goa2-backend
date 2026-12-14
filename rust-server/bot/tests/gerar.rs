//! B10: the generator plays and records whole games (`goa2_bot::generate`), with the production agent
//! (the hybrid search, the real network) and B6's recorder.
//!
//! The decision-by-decision check with Python is in `tools/conferencia/bot/conferir_geracao.py`
//! (it needs the Python generator run on the same seeds). Here we prove what does not depend on
//! it: the game comes out published and readable, the format is what training reads, the same seed gives the
//! same game with any number of threads, the resume skips what is done, the
//! broken game is recorded without stopping the run, and the cut one is not published.

mod support;

use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2_bot::generate::Shared;
use goa2_bot::generate::agent::{FullPlan, StylePool, Variety};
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
        variety: Variety::default(),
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

/// The styles, the imagined enemies and the full search all on: 4 presets, a sampled style, 16 simulations on a
/// quarter of the decisions.
fn variety(share: f64) -> Variety {
    Variety {
        styles: Some(
            StylePool::parse("--styles", "brawler,farmer,pusher,cautious,sampled:3").expect("pool"),
        ),
        imagine: Some(
            StylePool::parse("--imagine", "brawler,farmer,pusher,cautious").expect("pool"),
        ),
        full: Some(FullPlan::new(share, 16).expect("a plan")),
        net_prior: None,
    }
}

fn varied(iterations: u32, variety: Variety) -> Shared {
    Shared {
        variety,
        ..shared(40, iterations)
    }
}

/// The `moves` of a game that carry the rehearsal's score: the upgrades that became a policy row.
fn upgrade_rows(meta: &Value) -> usize {
    meta["moves"]
        .as_array()
        .expect("moves")
        .iter()
        .filter(|m| m[2] == "UPGRADE_PHASE" && m.as_array().is_some_and(|l| l.len() == 5))
        .count()
}

/// The `policy_targets` of every row of a game, in order.
fn targets(dir: &Path) -> Vec<Vec<f32>> {
    let mut out = Vec::new();
    for (name, arrays) in chunks(dir) {
        if !name.starts_with("policy") {
            continue;
        }
        for row in split_rows(&arrays).expect("rows") {
            let (_, t) = row
                .iter()
                .find(|(k, _)| k == "policy_targets")
                .expect("target");
            let Data::F32(p) = &t.data else {
                panic!("the target is float32");
            };
            out.push(p.clone());
        }
    }
    out
}

#[test]
fn a_varied_generation_gives_the_same_games_in_any_number_of_threads() {
    let shared = varied(9, variety(0.25));
    let one = Scratch::new("varied-one");
    let four = Scratch::new("varied-four");
    let a = run_quietly(&shared, &plan(one.path(), 104, 4), &options(1, one.path()));
    let b = run_quietly(
        &shared,
        &plan(four.path(), 104, 4),
        &options(4, four.path()),
    );
    assert_eq!((a.played, b.played), (4, 4), "{a:?} {b:?}");
    assert_eq!(entries(one.path()), entries(four.path()));
    for name in entries(one.path()) {
        let (x, y) = (
            one.path().join("train").join(&name),
            four.path().join("train").join(&name),
        );
        // The same bytes: the dealt styles, the draws of the full decisions and their counts in `meta.json`.
        assert_eq!(
            fs::read(x.join("meta.json")).expect("meta"),
            fs::read(y.join("meta.json")).expect("meta"),
            "{name}: meta.json"
        );
        assert_eq!(chunks(&x), chunks(&y), "{name}: tensors");
    }
}

#[test]
fn the_full_search_decides_which_move_rows_exist_and_what_they_aim_at() {
    let out = Scratch::new("full");
    let games = plan(out.path(), 104, 1);
    let summary = run_quietly(&varied(9, variety(0.25)), &games, &options(1, out.path()));
    assert_eq!((summary.played, summary.failed, summary.cut), (1, 0, 0));
    let dir = out.path().join("train/0000104-1v1");
    let meta = meta_of(&dir);
    let full = &meta["full_search"];
    assert_eq!(
        (&full["share"], &full["iterations"]),
        (&Value::from(0.25), &Value::from(16))
    );
    let (decisions, drawn, rows) = (
        full["decisions"].as_u64().expect("n"),
        full["full"].as_u64().expect("n"),
        full["full_rows"].as_u64().expect("n"),
    );
    // Some decisions are full, not all, and each one is a move row; the others of the policy head
    // are the upgrades the rule of thumb rehearsed.
    assert!(drawn > 0 && drawn < decisions, "{drawn} of {decisions}");
    assert_eq!(rows, drawn);
    let policy = meta["policy_rows"].as_u64().expect("n");
    assert_eq!(policy, rows + upgrade_rows(&meta) as u64);
    // The list of moves still has every decision, and the value rows are as many as ever.
    assert!(meta["moves"].as_array().expect("moves").len() as u64 > policy);
    assert!(meta["value_rows"].as_u64().expect("n") > policy);
    // The trainer asks for a sum of one, and the full rows are visits, not the move played.
    let all = targets(&dir);
    assert_eq!(all.len() as u64, policy);
    assert!(
        all.iter()
            .all(|p| (p.iter().sum::<f32>() - 1.0).abs() < 1e-6)
    );
    assert!(
        all.iter()
            .any(|p| p.iter().filter(|&&x| x > 0.0).count() > 1),
        "no row spread over two moves"
    );

    // With every decision full, every decision that searched is a row.
    let all_full = Scratch::new("all-full");
    let games = plan(all_full.path(), 104, 1);
    run_quietly(
        &varied(9, variety(1.0)),
        &games,
        &options(1, all_full.path()),
    );
    let meta = meta_of(&all_full.path().join("train/0000104-1v1"));
    let full = &meta["full_search"];
    assert_eq!(full["full"], full["decisions"]);
    assert_eq!(full["full_rows"], full["full"]);
    assert_eq!(
        meta["policy_rows"].as_u64().expect("n"),
        full["full_rows"].as_u64().expect("n") + upgrade_rows(&meta) as u64
    );
}

#[test]
fn the_dealt_styles_and_the_imagined_pool_are_in_the_meta_in_the_order_of_the_table() {
    let heroes = heroes();
    let out = Scratch::new("styles");
    let games = plan_sized(out.path(), 5, 1, 2);
    let spec = &games[0];
    let (game, _) = goa2_bot::create(
        &heroes,
        "forgotten_island",
        &spec.red.iter().map(String::as_str).collect::<Vec<_>>(),
        &spec.blue.iter().map(String::as_str).collect::<Vec<_>>(),
        GameType::Long,
        spec.seed,
    )
    .expect("game");
    // The deal goes by place at the table: red first, as `Game::heroes` has it.
    let teams: Vec<Team> = game.heroes.iter().map(|h| h.team).collect();
    assert_eq!(teams, [Team::Red, Team::Red, Team::Blue, Team::Blue]);

    let varied = varied(3, variety(0.25));
    let summary = run_quietly(&varied, &games, &options(1, out.path()));
    assert_eq!((summary.played, summary.failed), (1, 0));
    let meta = meta_of(&spec.dir);
    let pool = ["brawler", "farmer", "pusher", "cautious", "sampled:3"];
    assert_eq!(meta["styles"]["pool"], serde_json::json!(pool));
    assert_eq!(
        meta["imagine"],
        serde_json::json!(["brawler", "farmer", "pusher", "cautious"])
    );
    let pool_of = varied.variety.styles.as_ref().expect("a pool");
    let dealt = varied.variety.dealt(spec.seed, 4);
    let labels = |team: &str| -> Vec<String> {
        meta["styles"][team]
            .as_array()
            .expect("list")
            .iter()
            .map(|l| l.as_str().expect("text").to_string())
            .collect()
    };
    let wanted = |places: &[usize]| -> Vec<String> {
        places
            .iter()
            .map(|&at| pool_of.labels[at].clone())
            .collect()
    };
    assert_eq!(labels("red"), wanted(&dealt[..2]));
    assert_eq!(labels("blue"), wanted(&dealt[2..]));
    // A varied game is another generator's, with another identity.
    let plain = shared(40, 3);
    assert_ne!(
        varied.generator_config_id(),
        plain.generator_config_id(),
        "the variety is part of the identity"
    );
    assert_ne!(
        meta["game"]["generator_config_id"],
        plain.generator_config_id()
    );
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

/// `--net-prior`: the weight is in `meta.json` and in the generator's identity only when on, the same games come
/// out with any number of threads, and the policy rows differ from the games without it (the moves played are
/// the targets).
#[test]
fn the_net_prior_is_recorded_and_changes_the_games_only_when_on() {
    let prior = |w: Option<f64>| Shared {
        variety: Variety {
            net_prior: w,
            ..Variety::default()
        },
        ..shared(40, 9)
    };
    let run_with = |name: &str, shared: &Shared, threads: usize| {
        let out = Scratch::new(name);
        let games = plan(out.path(), 104, 2);
        let summary = run_quietly(shared, &games, &options(threads, out.path()));
        assert_eq!(
            (summary.played, summary.failed, summary.cut),
            (2, 0, 0),
            "{name}"
        );
        out
    };
    let off = run_with("prior-off", &prior(None), 1);
    let on = run_with("prior-on", &prior(Some(0.5)), 1);
    let on_threads = run_with("prior-on-threads", &prior(Some(0.5)), 2);
    let games = entries(off.path());
    assert_eq!(games.len(), 2);
    let mut differing = 0;
    for name in &games {
        let dir = |out: &Scratch| out.path().join("train").join(name);
        let (a, b) = (meta_of(&dir(&off)), meta_of(&dir(&on)));
        assert!(a.get("net_prior").is_none(), "off: no key at all");
        assert_eq!(b["net_prior"], 0.5);
        assert_ne!(
            a["game"]["generator_config_id"], b["game"]["generator_config_id"],
            "the generator is another one"
        );
        assert_eq!(
            fs::read(dir(&on).join("meta.json")).expect("meta"),
            fs::read(dir(&on_threads).join("meta.json")).expect("meta"),
            "{name}: meta.json on one thread and on two"
        );
        assert_eq!(
            chunks(&dir(&on)),
            chunks(&dir(&on_threads)),
            "{name}: tensors"
        );
        differing += usize::from(a["moves"] != b["moves"]);
    }
    assert!(differing > 0, "the prior changed no game");
    // Another weight is another generator, and the weight is still checked.
    assert_ne!(
        prior(Some(0.5)).generator_config_id(),
        prior(Some(1.0)).generator_config_id()
    );
    assert_ne!(
        prior(None).generator_config_id(),
        prior(Some(1.0)).generator_config_id()
    );
}
