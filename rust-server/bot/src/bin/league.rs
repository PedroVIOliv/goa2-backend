//! `league`: styles of the rule of thumb playing each other.
//!
//! Every pair of styles plays on the same seeds with the seats swapped (the gate's tables: the
//! heroes come from the seed, the map is `forgotten_island`, `LONG`). The output is the matrix of
//! win rates with 95% intervals and a table of how each style plays. Options: `league --help`. The
//! design is in `bot/src/generate/league.rs` and `docs/pesquisa/bot-no-rust.md`.

use goa2::data::heroes;
use goa2::domain::state::GameType;
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::league::{Bot, Entrant, Setup, Tallies, play_game};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_formats, parse_pool};
use goa2_bot::net::Net;
use goa2_bot::tensor::schema::Schemas;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const HELP: &str = "\
league [options]

  --styles A,B,...     who plays: brawler, farmer, pusher, cautious (the presets), sampled:K (a
                       style drawn once from seed K) or mixed (every hero draws its own, every
                       game). Default: brawler,farmer,pusher,cautious
  --pairs N            seeds per pair of styles; each seed plays twice, seats swapped (100)
  --first-seed N       the first seed (50000)
  --format LIST        team sizes, NvN, comma separated; one matrix per size (3v3)
  --bot NAME           thumb (the plain rule of thumb, default), classic (the material search) or
                       hybrid (the production search with the network; needs --model)
  --threads N          games at the same time (1)
  --iterations N       simulations per decision, for classic and hybrid (9)
  --max-rounds N       round cap (40)
  --pool A,B,...       the heroes the seeds draw from (the 32 official ones)
  --model FILE         the network (goa2-net-v1), for --bot hybrid
  --schemas DIR        the schemas (default: the network's folder)
  --quiet              no progress lines
";

struct Args {
    styles: Vec<Entrant>,
    pairs: u64,
    first_seed: u64,
    sizes: Vec<usize>,
    bot: Bot,
    threads: usize,
    iterations: u32,
    max_rounds: u16,
    pool: String,
    model: Option<PathBuf>,
    schemas: Option<PathBuf>,
    quiet: bool,
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, GenerateError> {
    value
        .parse()
        .map_err(|_| GenerateError::Option(format!("{flag}: {value:?} is not a valid number")))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, GenerateError> {
    let mut a = Args {
        styles: Vec::new(),
        pairs: 100,
        first_seed: 50_000,
        sizes: vec![3],
        bot: Bot::Thumb,
        threads: 1,
        iterations: 9,
        max_rounds: 40,
        pool: PRODUCTION_POOL.into(),
        model: None,
        schemas: None,
        quiet: false,
    };
    let mut styles = "brawler,farmer,pusher,cautious".to_string();
    let mut args = args;
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(None);
        }
        if arg == "--quiet" {
            a.quiet = true;
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| GenerateError::Option(format!("{arg} needs a value")))?;
        match arg.as_str() {
            "--styles" => styles = value,
            "--pairs" => a.pairs = number(&arg, &value)?,
            "--first-seed" => a.first_seed = number(&arg, &value)?,
            "--format" => a.sizes = parse_formats(&value)?,
            "--bot" => {
                a.bot = match value.as_str() {
                    "thumb" => Bot::Thumb,
                    "classic" => Bot::Classic,
                    "hybrid" => Bot::Hybrid,
                    other => {
                        return Err(GenerateError::Option(format!(
                            "--bot: {other:?} (thumb, classic or hybrid)"
                        )));
                    }
                }
            }
            "--threads" => a.threads = number(&arg, &value)?,
            "--iterations" => a.iterations = number(&arg, &value)?,
            "--max-rounds" => a.max_rounds = number(&arg, &value)?,
            "--pool" => a.pool = value,
            "--model" => a.model = Some(value.into()),
            "--schemas" => a.schemas = Some(value.into()),
            other => {
                return Err(GenerateError::Option(format!("unknown option: {other}")));
            }
        }
    }
    for text in styles.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        a.styles.push(Entrant::parse(text)?);
    }
    if a.styles.len() < 2 {
        return Err(GenerateError::Option("--styles needs at least two".into()));
    }
    Ok(Some(a))
}

/// One game of the league: the entrants on each colour, by place in `Args::styles`.
#[derive(Copy, Clone)]
struct Job {
    seed: u64,
    red: usize,
    blue: usize,
}

fn jobs(styles: usize, first_seed: u64, pairs: u64) -> Vec<Job> {
    let mut jobs = Vec::new();
    for i in 0..styles {
        for j in i + 1..styles {
            for p in 0..pairs {
                let seed = first_seed + p;
                jobs.push(Job {
                    seed,
                    red: i,
                    blue: j,
                });
                jobs.push(Job {
                    seed,
                    red: j,
                    blue: i,
                });
            }
        }
    }
    jobs
}

/// One league, one team size: the matrix and the behaviour table.
fn league(a: &Args, setup: &Setup) -> Tallies {
    let jobs = jobs(a.styles.len(), a.first_seed, a.pairs);
    let next = AtomicUsize::new(0);
    let tallies = Mutex::new(Tallies::new(&a.styles));
    let done = AtomicUsize::new(0);
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..a.threads.clamp(1, 64) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&job) = jobs.get(at) else { break };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        play_game(setup, job.seed, &a.styles[job.red], &a.styles[job.blue])
                    }))
                    .unwrap_or_else(|_| Err(GenerateError::Game("panic".into())));
                    let mut all = match tallies.lock() {
                        Ok(all) => all,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    match result {
                        Ok(game) => all.add(job.red, job.blue, &game),
                        Err(e) => {
                            all.failed += 1;
                            eprintln!("league: seed {} failed: {e}", job.seed);
                        }
                    }
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if !a.quiet && (n.is_multiple_of(200) || n == jobs.len()) {
                        eprintln!(
                            "{n}/{} games, {:.1} min",
                            jobs.len(),
                            started.elapsed().as_secs_f64() / 60.0
                        );
                    }
                }
            });
        }
    });
    match tallies.into_inner() {
        Ok(t) => t,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn real_main() -> Result<(), GenerateError> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let net = match (a.bot, &a.model) {
        (Bot::Hybrid, None) => {
            return Err(GenerateError::Option("--bot hybrid needs --model".into()));
        }
        (_, None) => None,
        (_, Some(model)) => {
            let net = Net::load(model)?;
            let dir = a
                .schemas
                .as_deref()
                .or_else(|| model.parent())
                .unwrap_or_else(|| Path::new("."));
            Some((Arc::new(net), Schemas::load(dir)?))
        }
    };
    let heroes = heroes().map_err(|e| GenerateError::Setup(e.to_string()))?;
    let pool = parse_pool(&a.pool);
    for &size in &a.sizes {
        let setup = Setup {
            bot: a.bot,
            size,
            pool: pool.clone(),
            heroes: heroes.clone(),
            map: "forgotten_island".into(),
            game_type: GameType::Long,
            iterations: a.iterations,
            max_rounds: a.max_rounds,
            max_steps: 50_000,
            net: net.clone(),
        };
        let started = Instant::now();
        let tallies = league(&a, &setup);
        println!(
            "== {size}v{size}, {} bot, {} seeds per pair, first seed {}, {:.1} min",
            match a.bot {
                Bot::Thumb => "thumb",
                Bot::Classic => "classic",
                Bot::Hybrid => "hybrid",
            },
            a.pairs,
            a.first_seed,
            started.elapsed().as_secs_f64() / 60.0
        );
        println!("{}", tallies.matrix());
        println!("{}", tallies.behaviour_table());
    }
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("league: {e}");
        std::process::exit(2);
    }
}
