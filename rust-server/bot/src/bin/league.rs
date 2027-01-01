//! `league`: styles of the rule of thumb playing each other.
//!
//! Every pair of styles plays on the same seeds with the seats swapped (the gate's tables: the
//! heroes come from the seed, the map is `forgotten_island`, `LONG`). The output is the matrix of
//! win rates with 95% intervals and a table of how each style plays. Options: `league --help`. The
//! design is in `bot/src/generate/league.rs` and `docs/pesquisa/bot-no-rust.md`.
//!
//! A style can carry its own search: `brawler@64` (64 simulations), `brawler@64:nolock` (and no lock),
//! `brawler:imagine` (the enemies imagined with styles drawn from `--imagine`), and, for `--bot hybrid`,
//! its own network: `brawler@9+armA` (`--net armA=FILE`), so two networks can play each other, and the
//! root's prior mixed with that network's policy head: `brawler@32:nolock:prior=0.5+armA`.

use goa2::data::heroes;
use goa2::domain::state::GameType;
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::agent::StylePool;
use goa2_bot::generate::league::{Bot, Entrant, Setup, Tallies, play_game};
use goa2_bot::generate::nets::{load_all, parse_net_option};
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
                       style drawn once from seed K), file:PATH (a style JSON, as evolve writes)
                       or mixed (every hero draws its own, every game). Each can end in a search
                       suffix, STYLE[@N][:nolock][:imagine][:prior=W][:cut=R][+NET], for --bot classic and hybrid (an
                       error with thumb); the row keeps the suffix as its label:
                         @N        N simulations per decision (1 to 4096) instead of --iterations
                         :nolock   the lock off: the most robust child is played, with no deference
                                   to the rule of thumb's favourite
                         :imagine  the enemy heroes are imagined, in every simulation, with a style
                                   drawn from --imagine instead of the team's own (allies and the
                                   root's prior keep the team's style)
                         :prior=W  (hybrid only) the root's prior is (1 - W) * the rule of thumb's +
                                   W * the policy head of this entrant's network, W from 0 to 1 (0 is
                                   off). Only the root: inside the tree the rule of thumb's scores stay.
                                   The lock's favourites are the mix's; `off thumb` still counts moves
                                   off the rule of thumb's own favourites
                         :cut=R    the rounds the rule of thumb plays after the tree before the leaf
                                   scores the position, 0 to 8 (every search plays 2); 0 scores
                                   the next stable position right after the tree
                         +NET      (hybrid only, always last) the network this entrant evaluates with:
                                   a name given to --net, in place of --model. The row's label keeps
                                   it, and @N, :nolock, :imagine, :prior and :cut combine with it
                       e.g. brawler@9,brawler@64:nolock,brawler:imagine,brawler@9:nolock+armA,
                       brawler@32:nolock:prior=0.5+armB. A
                       suffix wins over --iterations. (A `+` that is not followed by a name, as in
                       file:style+2.json, stays in the style.)
                       Default: brawler,farmer,pusher,cautious
  --pairs N            seeds per pair of styles; each seed plays twice, seats swapped (100)
  --first-seed N       the first seed (50000)
  --format LIST        team sizes, NvN, comma separated; one matrix per size (3v3)
  --bot NAME           thumb (the plain rule of thumb, default), classic (the material search) or
                       hybrid (the production search with the network; needs --model)
  --threads N          games at the same time (1)
  --iterations N       simulations per decision, for classic and hybrid (9), unless a style says @N
  --imagine A,B,...    the pool a :imagine style draws each enemy hero's style from, one draw per
                       enemy hero per simulation, from the search's own seeded generator: the
                       presets, sampled:K or file:PATH (default: brawler,farmer,pusher,cautious)
  --max-rounds N       round cap (40)
  --pool A,B,...       the heroes the seeds draw from (the 32 official ones)
  --model FILE         the network (goa2-net-v1), for --bot hybrid: the one an entrant without +NET
                       uses (it may be left out when every entrant has a +NET)
  --net NAME=FILE      another network (goa2-net-v1) that an entrant picks with +NAME, e.g.
                       --net armA=a.goa2net --net armB=b.goa2net --styles brawler@9+armA,brawler@9+armB
                       (repeatable; the name is letters, digits, _ and -). Each file is loaded once
                       and every network has to take the same schemas, or it is an error. For --bot hybrid
  --schemas DIR        the schemas, one pair for every network (default: the --model's folder, else the
                       first --net's)
  --quiet              no progress lines

The behaviour table gets an `off thumb` column when a style searched: of its search decisions
where the root had a prior and more than one legal move, the share whose move was not among the
rule of thumb's favourites (a root settled without simulation counts as on the rule of thumb).

The table also counts blunders, per game and entrant, for every style (`bot/examples/blunders.rs`
prints the same per decision for recorded games): `P/game`, an attack card (gold or red) spent on a
plain move with no attack target while the hand held a card that moved farther or had a skill that
does something; `S/game`, a skill that resolved with no effect on the game; `bands`, how many of the
battle zone's three bands (across the lane) a team of two or more heroes has a hero in at the end of
round 1, on the mean; `pocket/g`, the turns per game a hero ended in a jungle pocket (a jungle tile no
tile outside the jungle touches); `atk T1..T4`, the share of the cards committed in each turn of the
round that were attack cards.
";

struct Args {
    styles: Vec<Entrant>,
    pairs: u64,
    first_seed: u64,
    sizes: Vec<usize>,
    bot: Bot,
    threads: usize,
    iterations: u32,
    /// `--imagine`, as the text of its styles.
    imagine: Option<String>,
    max_rounds: u16,
    pool: String,
    model: Option<PathBuf>,
    /// `--net NAME=FILE`, in the order given.
    nets: Vec<(String, PathBuf)>,
    schemas: Option<PathBuf>,
    quiet: bool,
}

const DEFAULT_IMAGINE: &str = "brawler,farmer,pusher,cautious";

/// The non-empty, trimmed items of a comma separated list.
fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|t| !t.is_empty())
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
        imagine: None,
        max_rounds: 40,
        pool: PRODUCTION_POOL.into(),
        model: None,
        nets: Vec::new(),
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
            "--imagine" => a.imagine = Some(value),
            "--max-rounds" => a.max_rounds = number(&arg, &value)?,
            "--pool" => a.pool = value,
            "--model" => a.model = Some(value.into()),
            "--net" => {
                let net = parse_net_option(&value)?;
                if a.nets.iter().any(|(name, _)| *name == net.0) {
                    return Err(GenerateError::Option(format!(
                        "--net: {:?} is given twice",
                        net.0
                    )));
                }
                a.nets.push(net);
            }
            "--schemas" => a.schemas = Some(value.into()),
            other => {
                return Err(GenerateError::Option(format!("unknown option: {other}")));
            }
        }
    }
    let pool =
        StylePool::parse("--imagine", a.imagine.as_deref().unwrap_or(DEFAULT_IMAGINE))?.styles;
    for text in split(&styles) {
        a.styles.push(Entrant::parse(text)?.imagining(&pool));
    }
    if a.styles.len() < 2 {
        return Err(GenerateError::Option("--styles needs at least two".into()));
    }
    if a.bot != Bot::Hybrid {
        if let Some((name, _)) = a.nets.first() {
            return Err(GenerateError::Option(format!(
                "--net {name}: a network belongs to --bot hybrid"
            )));
        }
        if let Some(e) = a
            .styles
            .iter()
            .find(|e| e.tweaks.net.is_some() || e.tweaks.net_prior.is_some())
        {
            return Err(GenerateError::Option(format!(
                "{}: +NET and :prior use the network of a hybrid search, and --bot {} has none",
                e.label,
                if a.bot == Bot::Thumb {
                    "thumb"
                } else {
                    "classic"
                }
            )));
        }
    }
    if a.bot == Bot::Thumb
        && let Some(e) = a.styles.iter().find(|e| !e.tweaks.is_default())
    {
        return Err(GenerateError::Option(format!(
            "{}: @N, :nolock, :imagine and :prior change a search, and --bot thumb has none",
            e.label
        )));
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

/// The league's networks: `--model`, which an entrant without `+NET` uses, and the `--net`s by name.
type Loaded = (Option<(Arc<Net>, Schemas)>, Vec<(String, Arc<Net>)>);

/// Loads every network once, with the one pair of schemas, and checks that each one takes them.
fn load_nets(a: &Args) -> Result<Loaded, GenerateError> {
    let every_entrant_has_one = a.styles.iter().all(|e| e.tweaks.net.is_some());
    if a.bot == Bot::Hybrid && a.model.is_none() && !every_entrant_has_one {
        return Err(GenerateError::Option(
            "--bot hybrid needs --model, or a +NET on every entrant".into(),
        ));
    }
    let Some(first) = a
        .model
        .as_deref()
        .or(a.nets.first().map(|(_, p)| p.as_path()))
    else {
        return Ok((None, Vec::new()));
    };
    let dir = a
        .schemas
        .as_deref()
        .or_else(|| first.parent())
        .unwrap_or_else(|| Path::new("."));
    let schemas = Schemas::load(dir)?;
    let paths: Vec<&Path> = a
        .model
        .iter()
        .map(PathBuf::as_path)
        .chain(a.nets.iter().map(|(_, p)| p.as_path()))
        .collect();
    let mut loaded = load_all(&paths, &schemas)?.into_iter();
    let model = a.model.as_ref().and_then(|_| loaded.next());
    let named: Vec<(String, Arc<Net>)> = a
        .nets
        .iter()
        .map(|(name, _)| name.clone())
        .zip(loaded)
        .collect();
    // With no --model every entrant names its own network (checked above), so the default is never read:
    // the first one only carries the schemas.
    let default = model.or_else(|| named.first().map(|(_, net)| Arc::clone(net)));
    Ok((default.map(|net| (net, schemas)), named))
}

fn real_main() -> Result<(), GenerateError> {
    let Some(mut a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let (net, named) = load_nets(&a)?;
    a.styles = a
        .styles
        .into_iter()
        .map(|e| e.using(&named))
        .collect::<Result<_, _>>()?;
    if let Some((name, _)) = named.iter().find(|(name, _)| {
        a.styles
            .iter()
            .all(|e| e.tweaks.net.as_ref().is_none_or(|n| n.name != *name))
    }) {
        return Err(GenerateError::Option(format!(
            "--net {name}: no entrant uses it (+{name})"
        )));
    }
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
