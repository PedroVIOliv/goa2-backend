//! The server's network (B11b): `GOA2_HYBRID_VALUE_MODEL`. The digest check chain, the
//! server that refuses to start without the model, the scope, the input cap, the server's decision
//! equal to the crate's `SearchBot` with the hybrid leaf called directly (the crate's equality with
//! Python is already proven, B9 and B11a) and whole games of only hybrid bots.
//!
//! The artifact is `tests/fixtures/rede` (manifest, schemas and the production h3-b's `.goa2net`)
//! assembled in a temporary folder where the server expects it: the artifact folder and, beside
//! it, the converted file.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game};
use goa2::domain::wire::Events;
use goa2_bot::net::Net;
use goa2_bot::search::{HybridLeaf, NetValue, SearchBot, SearchBotConfig, SearchConfig};
use goa2_bot::tensor::decision::Translator;
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::{Config as ThumbConfig, Limits, Memos, MoveLog, Reason, Thumb, play};
use goa2_server::bot_spec::{BotKind, Search};
use goa2_server::brain::{BotEnv, Brain, Failure, Mind};
use goa2_server::config::Config;
use goa2_server::model::{HybridModel, weights_file};
use goa2_server::registry::Registry;
#[path = "support/net.rs"]
mod net;
use net::{Ws, http, json_of, start, ws_path};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The production h3-b model's digest (the fixture manifest's).
const DIGEST: &str = "e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37";
const SEED: u64 = 5;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/rede")
}

/// A folder only for this test, deleted at the end by exact name.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "goa2-b11b-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temporary folder");
        Dir(dir)
    }

    /// The artifact folder (`<dir>/h3-b-model`) with the manifest and the schemas, and the `.goa2net` beside it.
    fn artifact(&self) -> PathBuf {
        let model = self.0.join("h3-b-model");
        fs::create_dir_all(&model).expect("artifact folder");
        for name in [
            "manifest.json",
            "decision_schema.json",
            "stable_value_schema.json",
        ] {
            fs::copy(fixtures().join(name), model.join(name)).expect("fixture copy");
        }
        fs::copy(fixtures().join("h3-b.goa2net"), weights_file(&model)).expect("converted weights");
        model
    }

    fn spec(&self) -> String {
        format!("{}:{DIGEST}", self.0.join("h3-b-model").display())
    }

    fn config(&self) -> Config {
        Config {
            hybrid_model: Some(self.spec()),
            bot_pace: Duration::ZERO,
            create_limit_per_hour: 1000,
            ..Config::default()
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Rewrites the folder's manifest with `edit`.
fn edit_manifest(model: &Path, edit: impl FnOnce(&mut Value)) {
    let path = model.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut manifest);
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

fn load(dir: &Dir) -> Result<HybridModel, String> {
    HybridModel::load(&dir.spec(), None)
}

fn failure(result: Result<HybridModel, String>) -> String {
    match result {
        Ok(_) => panic!("the model loaded, but should have failed"),
        Err(why) => why,
    }
}

// ---- The check chain ----------------------------------------------------------------------------

#[test]
fn the_converted_net_loads_with_the_original_digest() {
    let dir = Dir::new("load");
    dir.artifact();
    let model = load(&dir).expect("the production model loads");
    assert_eq!(model.digest(), DIGEST);
    // The weights are one: the pool already has the load-proof `NetValue`.
    assert_eq!(model.pool().made(), 1);
}

#[test]
fn a_wrong_digest_is_refused() {
    let dir = Dir::new("digest");
    dir.artifact();
    let spec = format!("{}:{}", dir.0.join("h3-b-model").display(), "0".repeat(64));
    let why = failure(HybridModel::load(&spec, None));
    assert!(why.contains("digest mismatch"), "{why}");
    // Without `:`, the digest is the whole text and the path stays empty.
    let why = failure(HybridModel::load("no-colon", None));
    assert!(why.contains("path:digest"), "{why}");
}

#[test]
fn a_missing_artifact_or_converted_file_is_refused() {
    let dir = Dir::new("missing");
    let why = failure(load(&dir));
    assert!(why.contains("manifest.json"), "{why}");
    let model = dir.artifact();
    fs::remove_file(weights_file(&model)).unwrap();
    let why = failure(load(&dir));
    assert!(why.contains("h3-b-model.goa2net"), "{why}");
    assert!(why.contains("exportar_rede.py"), "{why}");
}

#[test]
fn tampered_files_are_refused() {
    // A changed schema does not match the manifest's sha256.
    let dir = Dir::new("schema");
    let model = dir.artifact();
    let mut text = fs::read(model.join("decision_schema.json")).unwrap();
    text.push(b' ');
    fs::write(model.join("decision_schema.json"), text).unwrap();
    let why = failure(load(&dir));
    assert!(why.contains("integrity hash or length mismatch"), "{why}");

    // The folder's `weights.pt` (Python's), if it exists, must also be the manifest's.
    let dir = Dir::new("weights");
    let model = dir.artifact();
    fs::write(model.join("weights.pt"), b"i am not the model").unwrap();
    let why = failure(load(&dir));
    assert!(why.contains("weights.pt"), "{why}");

    // The converted file of another model (the manifest says another `weights.pt`).
    let dir = Dir::new("other-net");
    let model = dir.artifact();
    edit_manifest(&model, |m| {
        m["files"]["weights.pt"]["sha256"] = json!("0".repeat(64));
    });
    let why = failure(load(&dir));
    assert!(why.contains("was not exported from the artifact"), "{why}");

    // An artifact of another type.
    let dir = Dir::new("kind");
    let model = dir.artifact();
    edit_manifest(&model, |m| m["artifact_kind"] = json!("OTHER"));
    let why = failure(load(&dir));
    assert!(why.contains("GEN1_POLICY_STABLE_VALUE"), "{why}");
}

#[test]
fn the_server_refuses_to_start_without_a_good_model() {
    let dir = Dir::new("start");
    // The artifact that does not exist: the registry is not born, and the reason says what is wrong.
    let why = Registry::new(dir.config())
        .err()
        .expect("without an artifact it does not start");
    assert!(why.contains("GOA2_HYBRID_VALUE_MODEL"), "{why}");
    assert!(why.contains("manifest.json"), "{why}");
    // The wrong digest.
    dir.artifact();
    let wrong = Config {
        hybrid_model: Some(format!(
            "{}:{}",
            dir.0.join("h3-b-model").display(),
            "f".repeat(64)
        )),
        ..dir.config()
    };
    let why = Registry::new(wrong)
        .err()
        .expect("a wrong digest does not start");
    assert!(why.contains("digest mismatch"), "{why}");
    // With the right model, and without the variable, it starts.
    assert!(Registry::new(dir.config()).is_ok());
    assert!(Registry::new(Config::default()).is_ok());
}

// ---- The scope -------------------------------------------------------------------------------------

fn table(kind: GameType) -> (Game, State) {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], kind, 7).expect("game");
    st.events = Events::numbers_only();
    (game, st)
}

#[test]
fn the_scope_is_the_pythons() {
    let dir = Dir::new("scope");
    let model = dir.artifact();
    let loaded = load(&dir).unwrap();
    let (long, _) = table(GameType::Long);
    assert_eq!(loaded.scope(&long), Ok(()));
    let (quick, _) = table(GameType::Quick);
    let why = loaded.scope(&quick).unwrap_err();
    assert!(why.contains("game type"), "{why}");

    // A hero outside the manifest.
    edit_manifest(&model, |m| m["supported_heroes"] = json!(["Arien"]));
    let narrow = load(&dir).unwrap();
    let why = narrow.scope(&long).unwrap_err();
    assert!(
        why.contains("unsupported required hero scope (Brogan)"),
        "{why}"
    );
}

// ---- The server's `ismcts` against the crate's `SearchBot` ---------------------------------------

fn search_settings(iterations: u32) -> Search {
    Search {
        iterations,
        horizon: 2,
        timeout_seconds: 60.0,
        ..Search::default()
    }
}

fn model_env(dir: &Dir, workers: usize, ceiling: Option<(usize, usize)>) -> BotEnv {
    dir.artifact();
    let model = HybridModel::load(&dir.spec(), ceiling).expect("the model loads");
    BotEnv {
        workers,
        hybrid: Some(Arc::new(model)),
        style: goa2_bot::Style::default(),
    }
}

/// The server's game: the search agent that `Brain::build_in` assembles, playing `rounds` rounds.
fn server_moves(kind: GameType, env: &BotEnv, iterations: u32, rounds: u16) -> (String, Reason) {
    let (game, st) = table(kind);
    server_moves_on(game, st, env, iterations, rounds)
}

/// `server_moves` on a given table. The game's text notebooks are one `Memos`, as `BotSide` makes it.
fn server_moves_on(
    game: Game,
    mut st: State,
    env: &BotEnv,
    iterations: u32,
    rounds: u16,
) -> (String, Reason) {
    let brain = Brain::build_in(
        &game,
        BotKind::Ismcts,
        &search_settings(iterations),
        SEED,
        env,
        &Memos::new(&game),
    )
    .expect("search");
    let Brain::Search(mut bot) = brain else {
        panic!("ismcts is a search");
    };
    let mut log = MoveLog::default();
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    let outcome = play(&game, &mut st, &mut *bot, limits, &mut log).expect("plays");
    assert_eq!(bot.take_failure(), None, "the bot failed on a decision");
    (format!("{:?}", log.0), outcome.reason)
}

/// The same agent assembled directly from the crate's pieces (no pool, no `ServerLeaf`): one `NetValue`
/// per leaf, as the game generator does.
fn crate_moves(
    workers: usize,
    ceiling: Option<(usize, usize)>,
    iterations: u32,
    rounds: u16,
) -> String {
    let (game, st) = table(GameType::Long);
    crate_moves_on(game, st, workers, ceiling, iterations, rounds)
}

/// `crate_moves` on a given table. The rules of thumb are assembled as the generator's agent is
/// (`Thumb::for_team_sharing` with the game's one `Memos`, `generate::agent::hybrid_bot`); a search
/// worker's leaf keeps its own table, as each Python worker process does.
fn crate_moves_on(
    game: Game,
    mut st: State,
    workers: usize,
    ceiling: Option<(usize, usize)>,
    iterations: u32,
    rounds: u16,
) -> String {
    let magnitude = SEED.to_be_bytes();
    let base = ThumbConfig {
        try_upgrades: false,
        ..ThumbConfig::production()
    };
    let memos = Memos::new(&game);
    let thumb = |config| Thumb::for_team_sharing(&game, &magnitude, config, memos.clone());
    let weights = Arc::new(Net::load(&fixtures().join("h3-b.goa2net")).expect("network"));
    let schemas = Schemas::load(&fixtures()).expect("schemas");
    let value = || {
        let net = NetValue::new(
            Arc::clone(&weights),
            Translator::new(&schemas).expect("translator"),
        )
        .expect("the network matches the schemas");
        match ceiling {
            Some((records, edges)) => net.with_ceiling(records, edges),
            None => net,
        }
    };
    let leaf = |worker: bool| {
        if worker {
            HybridLeaf::new(Thumb::for_team(&game, &magnitude, base), value())
                .restarting_from(&magnitude)
        } else {
            HybridLeaf::new(thumb(base), value())
        }
    };
    let cfg = SearchBotConfig {
        search: SearchConfig::classic(iterations, 2),
        seed: magnitude.to_vec(),
        workers,
        timeout: Some(Duration::from_secs(60)),
    };
    let mut bot = SearchBot::build(
        &game,
        cfg,
        thumb(base),
        Some(thumb(ThumbConfig {
            exact_cards: true,
            ..base
        })),
        thumb(ThumbConfig {
            try_upgrades: true,
            ..base
        }),
        leaf(false),
        || leaf(true),
    );
    let mut log = MoveLog::default();
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    play(&game, &mut st, &mut bot, limits, &mut log).expect("plays");
    assert_eq!(bot.take_failure(), None, "the bot failed on a decision");
    format!("{:?}", log.0)
}

fn same_as_the_crate(workers: usize) {
    let dir = Dir::new("same");
    let ceiling = Some((2048, 12_288));
    let env = model_env(&dir, workers, ceiling);
    let (server, reason) = server_moves(GameType::Long, &env, 6, 2);
    assert_eq!(reason, Reason::MaxRounds);
    let direct = crate_moves(workers, ceiling, 6, 2);
    assert!(server.len() > 200, "too few decisions: {server}");
    assert_eq!(server, direct, "{workers} worker(s)");
    // With the model the agent plays a different game than without it (the material leaf): the network counts.
    let (material, _) = server_moves(GameType::Long, &BotEnv::with_workers(workers), 6, 2);
    assert_ne!(
        server, material,
        "the network did not change any move in 2 rounds"
    );
}

#[test]
fn the_server_decides_like_the_crate_with_one_worker() {
    same_as_the_crate(1);
}

#[test]
fn the_server_decides_like_the_crate_with_two_workers() {
    same_as_the_crate(2);
}

#[test]
fn the_server_decides_like_the_crate_with_four_workers() {
    same_as_the_crate(4);
}

/// A 2x2 table with Whisper and Gydion, whose cards the text notebooks hold impure answers for
/// (`_PLAIN_TEXT_EFFECTS` keeps what the first step of Crimson Trail was the first time anyone asked).
fn whisper_table(seed: u128) -> (Game, State) {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) = create_game(
        board,
        &heroes,
        &["Whisper", "Arien"],
        &["Gydion", "Brogan"],
        GameType::Long,
        seed,
    )
    .expect("game");
    st.events = Events::numbers_only();
    (game, st)
}

/// B12: the server's agent decides like the generator's, move by move, on a table with Whisper and
/// Gydion: the three rules of thumb of a hero and the network's leaf drink from the game's one set of
/// text notebooks (`Thumb::for_team_sharing`, as the generator's `hybrid_bot` assembles them), not
/// from one each. No table where sharing changes a move turned up in 2 rounds (30 seeds of this one,
/// in an exploration): the notebooks are caches that only differ when the first question about a
/// card comes in another position, which is rare. So this is the tripwire of the assembly, not a
/// demonstration of a defect.
#[test]
fn the_server_decides_like_the_generator_with_the_games_text_notebooks() {
    let dir = Dir::new("memos");
    let ceiling = Some((2048, 12_288));
    let env = model_env(&dir, 1, ceiling);
    for seed in 7..11 {
        let (game, st) = whisper_table(seed);
        let (server, _) = server_moves_on(game, st, &env, 6, 2);
        let (game, st) = whisper_table(seed);
        let direct = crate_moves_on(game, st, 1, ceiling, 6, 2);
        assert!(server.len() > 200, "too few decisions: {server}");
        assert_eq!(server, direct, "seed {seed}");
    }
}

/// Eight workers: on the Mac and on the PC with all the cpus (`--ignored`).
/// The pool benchmark, by hand (`--ignored --nocapture`): the same game (the same moves, checked)
/// with the server's agent (the leaf borrows the `NetValue` from a pool) and with the directly assembled one (one
/// `NetValue` per leaf), alternating, and the median time of each.
#[test]
#[ignore = "benchmark: run by hand (docs/construcao.md)"]
fn the_pool_costs_the_same_as_a_direct_net() {
    let dir = Dir::new("ruler");
    let ceiling = Some((2048, 12_288));
    let env = model_env(&dir, 1, ceiling);
    let (mut pooled, mut direct) = (Vec::new(), Vec::new());
    for _ in 0..7 {
        let start = Instant::now();
        let (server, _) = server_moves(GameType::Long, &env, 60, 3);
        pooled.push(start.elapsed().as_secs_f64());
        let start = Instant::now();
        let crate_side = crate_moves(1, ceiling, 60, 3);
        direct.push(start.elapsed().as_secs_f64());
        assert_eq!(server, crate_side);
    }
    let median = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let (pooled, direct) = (median(&mut pooled), median(&mut direct));
    println!(
        "pool {pooled:.3} s, direct {direct:.3} s, ratio {:.3}",
        pooled / direct
    );
}

#[test]
#[ignore = "eight search threads: runs on the Mac (docs/construcao.md)"]
fn the_server_decides_like_the_crate_with_eight_workers() {
    same_as_the_crate(8);
}

#[test]
fn outside_the_scope_the_search_plays_with_the_material_leaf() {
    let dir = Dir::new("quick");
    let env = model_env(&dir, 1, None);
    let with_net = server_moves(GameType::Quick, &env, 6, 2);
    let without = server_moves(GameType::Quick, &BotEnv::with_workers(1), 6, 2);
    assert_eq!(with_net, without);
}

#[test]
fn a_position_over_the_ceiling_is_an_error_for_the_fallback() {
    let dir = Dir::new("ceiling");
    // A cap of 1 record: no position fits, and each leaf fails with the cap's reason.
    let env = model_env(&dir, 1, Some((1, 1)));
    let (game, st) = table(GameType::Long);
    let Brain::Search(mut bot) = Brain::build_in(
        &game,
        BotKind::Ismcts,
        &search_settings(6),
        SEED,
        &env,
        &Memos::new(&game),
    )
    .expect("search") else {
        panic!("ismcts is a search");
    };
    // Whoever plans first is Brogan (position 1).
    let why = bot
        .plan(&game, &st, 1)
        .expect_err("above the cap the search fails");
    let Failure::Error(text) = why else {
        panic!("{why:?}")
    };
    assert!(text.contains("leaf ceiling"), "{text}");
}

// ---- Whole games, through the server ------------------------------------------------------------

fn long_bots_body(search: &Value) -> String {
    json!({
        "map_name": "forgotten_island",
        "red_heroes": ["Arien"],
        "blue_heroes": ["Brogan"],
        "game_type": "LONG",
        "bots": {"hero_arien": {"kind": "ismcts", "search": search},
                 "hero_brogan": {"kind": "ismcts", "search": search}},
    })
    .to_string()
}

/// Reads the spectator until `GAME_OVER` (or time runs out): how many updates came.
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
            if message["view"]["phase"] == "GAME_OVER" {
                return updates;
            }
        }
    }
    panic!("the hybrid bots-only game did not end within {within:?} ({updates} updates)");
}

/// `games` LONG games of only `ismcts` bots with the network, at the same time, each to the end.
async fn hybrid_games_reach_the_end(
    games: usize,
    searches: usize,
    workers: usize,
    iterations: u32,
) {
    let dir = Dir::new("games");
    dir.artifact();
    let addr = start(Config {
        bot_searches: searches,
        search_workers: workers,
        ..dir.config()
    })
    .await;
    let timeout = knob("GOA2_B11B_TIMEOUT", 15);
    let search = json!({"iterations": iterations, "decision_timeout_seconds": timeout});
    let watchers: Vec<_> = (0..games)
        .map(|_| {
            let (status, text) = http(addr, "POST", "/games", Some(&long_bots_body(&search)), None);
            assert_eq!(status, 201, "{text}");
            let created = json_of(&text);
            let path = ws_path(
                created["game_id"].as_str().unwrap(),
                created["spectator_token"].as_str().unwrap(),
            );
            std::thread::spawn(move || {
                let mut spectator = Ws::connect(addr, &path);
                watch_to_the_end(&mut spectator, Duration::from_secs(3000))
            })
        })
        .collect();
    for watcher in watchers {
        assert!(watcher.join().expect("the spectator") > 10);
    }
}

/// A number from an environment variable, or the default.
fn knob(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// The whole game of bots with the network, by hand (`--ignored`): `GOA2_B11B_GAMES` games at the same
/// time (default 1), `GOA2_B11B_WORKERS` workers (default 2), `GOA2_B11B_SEARCHES` simultaneous
/// searches (default 2), `GOA2_B11B_ITERATIONS` simulations (default 9) and `GOA2_B11B_TIMEOUT` the deadline
/// of each decision in seconds (default 15, the maximum `POST /games` accepts). With `GOA2_B11B_LOG=1` the
/// server logs each decision (`search_wall=`) to `stderr`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a whole game with the network: minutes (docs/construcao.md)"]
async fn hybrid_games_of_bots_reach_the_end() {
    if knob("GOA2_B11B_LOG", 0) == 1 {
        goa2_server::logging::set_level(goa2_server::logging::Level::Debug);
    }
    hybrid_games_reach_the_end(
        knob("GOA2_B11B_GAMES", 1),
        knob("GOA2_B11B_SEARCHES", 2),
        knob("GOA2_B11B_WORKERS", 2),
        knob("GOA2_B11B_ITERATIONS", 9) as u32,
    )
    .await;
}
