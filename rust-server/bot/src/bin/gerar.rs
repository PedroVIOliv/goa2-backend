//! `gerar`: the production game generator (B10), `gen1_selfplay_npz.py --hybrid` in Rust.
//!
//! Plays bot-against-bot games (the hybrid search over the rule of thumb, the network judging where the
//! continuation stops) and writes `policy-*.npz`, `value-*.npz` and `meta.json` in
//! `<out>/train/<seed>-<n>v<n>/` (and `<out>/validation/`), the format that
//! `train_gen1_npz.py` reads unchanged. Usage and options: `gerar --help`. Full recipe in
//! `docs/construcao.md`.

use goa2::domain::state::GameType;
use goa2_bot::generate::agent::{FullPlan, StylePool, Variety, check_net_prior};
use goa2_bot::generate::plan::{PlanOptions, parse_formats, parse_pool, plan_games};
use goa2_bot::generate::run::{RunOptions, run};
use goa2_bot::generate::{GenerateError, Shared};
use goa2_bot::net::Net;
use goa2_bot::tensor::schema::Schemas;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const HELP: &str = "\
gerar --out FOLDER --model FILE.goa2net [options]

  --out FOLDER             where to record (train/ and validation/ inside); a game whose folder is ready is not redone
  --model FILE             the network (goa2-net-v1 format, from tools/conferencia/bot/exportar_rede.py)
  --schemas FOLDER         decision_schema.json and stable_value_schema.json (default: the network's folder)
  --games N                training games (100)
  --validation-games N     validation games (10)
  --first-seed N           offset in the two seed ranges (0)
  --threads N              games at the same time, in the same process (1)
  --iterations N           simulations per decision (9, production's)
  --styles POOL            deal each hero of each game a style from POOL (A,B,...: brawler, farmer, pusher, cautious,
                           sampled:K or file:PATH, as in `league`), from the game's seed; the dealt styles go in
                           meta.json. Without it every hero plays today's style
  --imagine POOL           in the search, imagine the enemy heroes with styles drawn from POOL (same syntax) in every
                           simulation, instead of the style they play
  --full-share P           playout cap randomization: with probability P (from the game's seed and the decision's
  --full-iterations N      index) a search decision runs N simulations without the lock, and only those decisions
                           (and the upgrades, which are not a search) become policy rows, with the visits of the
                           root as the target; the others run --iterations with the lock, and their value rows stay.
                           The two go together. P, N and the counts go in meta.json
  --net-prior W            in every search (the --full-share ones too) the root's prior is (1 - W) * the rule of
                           thumb's + W * the policy head of --model, W in (0, 1]: the search that makes a policy
                           row's target then reads the policy it trains. Only the root's prior. W goes in
                           meta.json and in the generator's identity
  --formats 3v3,3v3,2v2    formats, in a cycle (3v3,3v3,2v2)
  --pool A,B,...           heroes to draw from (the 11 of Python's default; `todos` is the 32 official ones)
  --map NAME               map (forgotten_island)
  --game-type LONG|QUICK   game type (LONG)
  --max-rounds N           round cap per game (40)
  --namespace TEXT         namespace of the seeds and of the identity (gen1-npz-v1)
  --source-revision TEXT   the revision that the games' identity declares (GOA2_SOURCE_REVISION or goa2-bot-<version>)
  --dirty-tree-hash TEXT   likewise, the dirty tree's hash (GOA2_DIRTY_TREE_HASH or clean)
  --plan                   only shows the plan's games and exits
";

/// The heroes of `DEFAULT_POOL` in `run_native_pool.py`.
const DEFAULT_POOL: &str =
    "Min,Wasp,Tigerclaw,Garrus,Brogan,Silverarrow,Swift,Xargatha,Gydion,Misa,Wuk";

struct Args {
    out: Option<PathBuf>,
    model: Option<PathBuf>,
    schemas: Option<PathBuf>,
    games: u64,
    validation_games: u64,
    first_seed: u64,
    threads: usize,
    iterations: u32,
    styles: Option<String>,
    imagine: Option<String>,
    full_share: Option<f64>,
    full_iterations: Option<u32>,
    net_prior: Option<f64>,
    formats: String,
    pool: String,
    map: String,
    game_type: GameType,
    max_rounds: u16,
    namespace: String,
    source_revision: Option<String>,
    dirty_tree_hash: Option<String>,
    plan_only: bool,
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, GenerateError> {
    value
        .parse()
        .map_err(|_| GenerateError::Option(format!("{flag}: {value:?} is not a valid number")))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, GenerateError> {
    let mut a = Args {
        out: None,
        model: None,
        schemas: None,
        games: 100,
        validation_games: 10,
        first_seed: 0,
        threads: 1,
        iterations: 9,
        styles: None,
        imagine: None,
        full_share: None,
        full_iterations: None,
        net_prior: None,
        formats: "3v3,3v3,2v2".into(),
        pool: DEFAULT_POOL.into(),
        map: "forgotten_island".into(),
        game_type: GameType::Long,
        max_rounds: 40,
        namespace: "gen1-npz-v1".into(),
        source_revision: None,
        dirty_tree_hash: None,
        plan_only: false,
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f.to_string(), Some(v.to_string())),
            None => (arg, None),
        };
        match flag.as_str() {
            "--help" | "-h" => return Ok(None),
            "--plan" => {
                a.plan_only = true;
                continue;
            }
            _ => {}
        }
        let value = match inline {
            Some(v) => v,
            None => args
                .next()
                .ok_or_else(|| GenerateError::Option(format!("{flag} takes a value")))?,
        };
        match flag.as_str() {
            "--out" => a.out = Some(value.into()),
            "--model" => a.model = Some(value.into()),
            "--schemas" => a.schemas = Some(value.into()),
            "--games" => a.games = number(&flag, &value)?,
            "--validation-games" => a.validation_games = number(&flag, &value)?,
            "--first-seed" => a.first_seed = number(&flag, &value)?,
            "--threads" => a.threads = number(&flag, &value)?,
            "--iterations" => a.iterations = number(&flag, &value)?,
            "--styles" => a.styles = Some(value),
            "--imagine" => a.imagine = Some(value),
            "--full-share" => a.full_share = Some(number(&flag, &value)?),
            "--full-iterations" => a.full_iterations = Some(number(&flag, &value)?),
            "--net-prior" => a.net_prior = Some(number(&flag, &value)?),
            "--formats" => a.formats = value,
            "--pool" => a.pool = value,
            "--map" => a.map = value,
            "--game-type" => {
                a.game_type = match value.as_str() {
                    "LONG" => GameType::Long,
                    "QUICK" => GameType::Quick,
                    other => {
                        return Err(GenerateError::Option(format!(
                            "--game-type: {other:?} (LONG ou QUICK)"
                        )));
                    }
                }
            }
            "--max-rounds" => a.max_rounds = number(&flag, &value)?,
            "--namespace" => a.namespace = value,
            "--source-revision" => a.source_revision = Some(value),
            "--dirty-tree-hash" => a.dirty_tree_hash = Some(value),
            other => {
                return Err(GenerateError::Option(format!("unknown option: {other}")));
            }
        }
    }
    Ok(Some(a))
}

fn real_main() -> Result<(), GenerateError> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let need = |what: &str, v: &Option<PathBuf>| {
        v.clone()
            .ok_or_else(|| GenerateError::Option(format!("missing {what}")))
    };
    let out = need("--out", &a.out)?;
    let model = need("--model", &a.model)?;
    if a.iterations == 0 {
        return Err(GenerateError::Option(
            "--iterations must be positive".into(),
        ));
    }
    if a.max_rounds == 0 {
        return Err(GenerateError::Option(
            "--max-rounds must be positive".into(),
        ));
    }
    let variety = Variety {
        styles: a
            .styles
            .as_deref()
            .map(|t| StylePool::parse("--styles", t))
            .transpose()?,
        imagine: a
            .imagine
            .as_deref()
            .map(|t| StylePool::parse("--imagine", t))
            .transpose()?,
        full: match (a.full_share, a.full_iterations) {
            (Some(share), Some(iterations)) => Some(FullPlan::new(share, iterations)?),
            (None, None) => None,
            _ => {
                return Err(GenerateError::Option(
                    "--full-share and --full-iterations go together".into(),
                ));
            }
        },
        net_prior: a.net_prior.map(check_net_prior).transpose()?,
    };
    let plan = plan_games(&PlanOptions {
        out: out.clone(),
        games: a.games,
        validation_games: a.validation_games,
        first_seed: a.first_seed,
        formats: parse_formats(&a.formats)?,
        pool: parse_pool(&a.pool),
        namespace: a.namespace.clone(),
    })?;
    let heroes = goa2::data::heroes().map_err(|e| GenerateError::Setup(e.to_string()))?;
    for hero in parse_pool(&a.pool) {
        if !heroes.iter().any(|h| h.name == hero) {
            return Err(GenerateError::Option(format!(
                "hero {hero} does not exist in this engine (the test ones are not ported)"
            )));
        }
    }
    goa2::domain::board::Board::builtin(&a.map)
        .map_err(|e| GenerateError::Option(format!("--map: {e}")))?;
    if a.plan_only {
        for g in &plan {
            println!(
                "{} {} {}: {} against {}",
                g.purpose.split(),
                g.dir.display(),
                if g.dir.exists() { "(ready)" } else { "" },
                g.red.join(","),
                g.blue.join(",")
            );
        }
        return Ok(());
    }
    std::fs::create_dir_all(&out)?;
    let net = Net::load(&model)?;
    let schema_dir: &Path = a
        .schemas
        .as_deref()
        .or_else(|| model.parent())
        .unwrap_or_else(|| Path::new("."));
    let schemas = Schemas::load(schema_dir)?;
    let out_name = out
        .file_name()
        .map_or_else(|| "out".into(), |n| n.to_string_lossy().into_owned());
    let shared = Shared {
        model_digest: net.source().model_digest.clone(),
        net: Arc::new(net),
        schemas,
        heroes,
        iterations: a.iterations,
        map: a.map.clone(),
        game_type: a.game_type,
        max_rounds: a.max_rounds,
        max_steps: 50_000,
        generation_id: format!("{}:{out_name}", a.namespace),
        source_revision: a
            .source_revision
            .or_else(|| std::env::var("GOA2_SOURCE_REVISION").ok())
            .unwrap_or_else(|| format!("goa2-bot-{}", env!("CARGO_PKG_VERSION"))),
        dirty_tree_hash: a
            .dirty_tree_hash
            .or_else(|| std::env::var("GOA2_DIRTY_TREE_HASH").ok())
            .unwrap_or_else(|| "clean".into()),
        namespace: a.namespace,
        variety,
    };
    let todo = plan.iter().filter(|g| !g.dir.exists()).count();
    println!(
        "{todo} games to play with {} threads -> {}",
        a.threads,
        out.display()
    );
    if !shared.variety.is_off() {
        println!("varied: {}", shared.variety.summary());
    }
    let summary = run(
        &shared,
        &plan,
        &RunOptions {
            threads: a.threads,
            failures: Some(out.join("falhas.jsonl")),
        },
        &|line| println!("{line}"),
    );
    println!(
        "done: {} played, {} failed, {} cut ({} already done) in {:.2} h; red {} blue {}, {} rounds, {} policy and {} value rows",
        summary.played,
        summary.failed,
        summary.cut,
        summary.skipped,
        summary.hours,
        summary.red_wins,
        summary.blue_wins,
        summary.rounds,
        summary.policy_rows,
        summary.value_rows
    );
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("gerar: {e}");
        std::process::exit(2);
    }
}
