//! `live_league`: the live server's bot playing itself, with the lock on one side and off on the other.
//!
//! `league` measures the search of the generation (`SearchConfig::production`, one `SearchBot` per
//! team, no deadline). The live server plays another one: every bot hero has its own `ismcts` agent,
//! built by `Brain::build_in` with `SearchConfig::classic`, the network as the leaf, the root-parallel
//! workers and a decision deadline. This tool plays whole games where **every seat is that agent, built
//! by the server's own code** (`live_brain` is the server's `BotSide::poke_bots` assembly: the
//! hero's seed, the game's text notebooks, `Brain::build_in`, `Brain::decide` and, when the search
//! fails, the same fallback rule of thumb), and the only thing it changes is the measurement-only
//! switch `SearchBot::without_lock` on the sides that say `:nolock`. Each side can also search with its
//! own network (`--net NAME=PATH`, a side's `+NAME`), loaded by the server's own `HybridModel::load`.
//!
//! A pair of sides plays every seed twice, seats swapped, on the heroes the seed draws (the league's
//! convention: `random.Random(seed).sample(pool, 2n)`, red first, `forgotten_island`, `LONG`). Options:
//! `live_league --help`.
//!
//! **The deadline makes the result depend on the machine.** A decision that does not finish its
//! simulations by 90% of `--timeout` plays what it has, so a slower or busier machine searches less:
//! the report says how many simulations a search really ran and how many decisions the deadline cut,
//! and a run with many cuts says as much about the machine as about the lock.

use goa2::data::{Action, HeroDef, heroes};
use goa2::domain::state::{Game, GameType, State};
use goa2::domain::wire::Events;
use goa2::engine::{ReqKind, Sel};
use goa2::py::PyRandom;
use goa2_bot::behaviour::{Behaviour, winner_team};
use goa2_bot::generate::league::{Entrant, GameResult, Tallies};
use goa2_bot::generate::nets::{parse_net_option, split_net_suffix};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_formats, parse_pool};
use goa2_bot::search::{Departures, Effort, MAX_WORKERS};
use goa2_bot::{Agent, Answer, Ask, Limits, Memos, Plan, Style, Thumb, create, play};
use goa2_server::bot_spec::{BotKind, DEFAULT_ITERATIONS, DEFAULT_TIMEOUT_SECONDS, Search};
use goa2_server::bots::{Choice, Owed, fallback_seed, game_entropy};
use goa2_server::brain::{BotEnv, Brain, Ctx, Failure, decide, fallback_thumb};
use goa2_server::model::{DEFAULT_CEILING, HybridModel, weights_file};
use serde_json::Value;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// `GOA2_SEARCH_WORKERS` of the live server on the work PC (read from the running process's environment
/// on 10/12/2026). The server's own default is 1; this PC runs it with 2.
const LIVE_WORKERS: usize = 2;

/// `SearchSettings.iterations` is validated from 1 to 1000 (`bot_spec.rs`).
const API_ITERATIONS: std::ops::RangeInclusive<u32> = 1..=1000;
/// `SearchSettings.decision_timeout_seconds`, from 0.05 to 15.
const API_TIMEOUT: std::ops::RangeInclusive<f64> = 0.05..=15.0;

const HELP: &str = "\
live_league [options]

Plays the live server's bot against itself, every seat built by the server's own code (`ismcts`:
SearchConfig::classic, the network as the leaf, root-parallel workers, a decision deadline), with the
lock off on the sides that say so. Each seed plays twice, seats swapped.

  --sides A,B,...     the sides, each live[@N][:nolock][:flat][:anyline][:nokeep][:noblock][:spread][+NAME]: `@N` its simulations per
                      decision and per worker (default --iterations), `:nolock` the lock off (the most
                      robust child is played), `:flat` the lock reads an option's mean, not its best
                      line (before 12/12), `:anyline` the lock reads the best line whatever it is, as
                      on 12/12 (now only the next step of the same action counts, since 13/12), `:nokeep` the rule of thumb does not keep the blue card
                      for later when it fast travels (before 12/12; `live:flat:nokeep` is the old
                      live bot), `:noblock` the rule of thumb does not fold the chance of a block into
                      its attacks (the three `block_*` knobs at 0: before 13/12), `:spread` the round 1 band term on (`Style::spread` 2: the style of the
                      live game of 12/12, where it made bots hold in base; off in the server now),
                      `+NAME` (always last) the network it searches with: a name given to
                      --net, in place of --model. Every pair of sides plays. Default: live,live:nolock
                      e.g. live+armA,live+h3b or live@200:nolock+armA,live@200:nolock+armB
  --pairs N           seeds per pair of sides (96)
  --first-seed N      the first seed (50000)
  --format LIST       team sizes, NvN, comma separated; one matrix per size (3v3)
  --threads N         games at the same time (1). Each decision searches on --workers threads, so a
                      machine with C cpus wants about C / workers games at the same time
  --workers N         search threads per decision, `GOA2_SEARCH_WORKERS` (2: the live server on this PC;
                      the server's own default is 1)
  --iterations N      simulations per decision and per worker (200, the server's default)
  --timeout SECONDS   the decision deadline; the search stops at 90% of it (5, the server's default)
  --max-rounds N      round cap (40)
  --model NET         the network of a side without `+NAME` (tests/fixtures/rede/h3-b.goa2net). NET is
                      either a `.goa2net` file (goa2-net-v1) with its manifest.json and schemas in the
                      same folder, or the model's artifact folder, FOLDER or FOLDER:DIGEST, as the
                      server's GOA2_HYBRID_VALUE_MODEL has it (the digest is the manifest's unless
                      given) with the converted file beside the folder, FOLDER.goa2net
  --net NAME=NET      another network that a side picks with +NAME, e.g. --net armA=runs/armA-model
                      --net h3b=tests/fixtures/rede/h3-b.goa2net --sides live+armA,live+h3b
                      (repeatable; the name is letters, digits, _ and -; NET as in --model). Each is
                      loaded once, by the server's own loader, and every network has to take the same
                      schemas, or it is an error. With a +NAME on every side, --model is not read
  --quiet             no progress lines

The report is the league's matrix (the row's win rate against the column, 95% interval, decided games)
and, per side, how much it searched: the searches (decisions that ran simulations), the mean simulations
actually completed per search (all workers added), the share of searches the deadline cut short, the
`off thumb` share, the fallbacks to the plain rule of thumb and the mean seconds per search; then how
often the network was the leaf (a line per side when a side has its own network).
";

/// One side: the live bot, with its simulations, its lock and its network.
#[derive(Clone, Debug, PartialEq)]
struct Side {
    label: String,
    iterations: u32,
    lock: bool,
    /// The lock reads an option's best line (`SearchConfig::best_line`, the live server's); `:flat`
    /// takes it off, so an option is worth its mean as before 12/12/2026.
    line: bool,
    /// The best line is read as on 12/12/2026, whatever the child below is (`Lines::Any`); `:anyline`.
    /// The server's reads only the next step of the same action (`Lines::NextStep`).
    any_line: bool,
    /// The rule of thumb spends the green card on the fast travel (`Style::keep_move`, the live
    /// server's); `:nokeep` takes it off.
    keep: bool,
    /// The rule of thumb folds the chance that the defender blocks into its attacks (`Style::block_plan`,
    /// `block_menu` and `block_target`, the server's); `:noblock` takes them off.
    blocks: bool,
    /// The round 1 band term of the rule of thumb is on (`Style::spread` at 2, the live game of 12/12's
    /// style, where it made bots hold in base); `:spread` puts it back. Off in the server's default.
    spread: bool,
    /// `+NAME`: the network it searches with, by the name `--net` gave it; `None`: `--model`'s.
    net: Option<String>,
}

/// `live[@N][:nolock][:flat][:anyline][:nokeep][:noblock][:spread][+NAME]` (the colon suffixes in any order, after the `@N`). The
/// `+NAME` comes off first, as the league's entrants do.
fn parse_side(text: &str, default_iterations: u32) -> Result<Side, String> {
    let (mut rest, net) = split_net_suffix(text);
    let (mut lock, mut line, mut keep, mut blocks, mut spread) = (true, true, true, true, false);
    let mut any_line = false;
    loop {
        if let Some(r) = rest.strip_suffix(":nolock") {
            (rest, lock) = (r, false);
        } else if let Some(r) = rest.strip_suffix(":flat") {
            (rest, line) = (r, false);
        } else if let Some(r) = rest.strip_suffix(":anyline") {
            (rest, any_line) = (r, true);
        } else if let Some(r) = rest.strip_suffix(":nokeep") {
            (rest, keep) = (r, false);
        } else if let Some(r) = rest.strip_suffix(":noblock") {
            (rest, blocks) = (r, false);
        } else if let Some(r) = rest.strip_suffix(":spread") {
            (rest, spread) = (r, true);
        } else {
            break;
        }
    }
    let (name, iterations) = match rest.rsplit_once('@') {
        Some((name, n)) => {
            let n = n
                .parse::<u32>()
                .ok()
                .filter(|n| API_ITERATIONS.contains(n))
                .ok_or_else(|| format!("{text:?}: @N takes simulations from 1 to 1000"))?;
            (name, n)
        }
        None => (rest, default_iterations),
    };
    if name != "live" {
        return Err(format!(
            "{text:?} is not a side: live[@N][:nolock][:flat][:anyline][:nokeep][:noblock][:spread][+NAME] (+NAME last)"
        ));
    }
    Ok(Side {
        label: text.to_string(),
        iterations,
        lock,
        line,
        any_line,
        keep,
        blocks,
        spread,
        net: net.map(str::to_string),
    })
}

struct Args {
    sides: Vec<Side>,
    pairs: u64,
    first_seed: u64,
    sizes: Vec<usize>,
    threads: usize,
    workers: usize,
    timeout: f64,
    max_rounds: u16,
    model: PathBuf,
    /// `--net NAME=NET`, in the order given.
    nets: Vec<(String, PathBuf)>,
    quiet: bool,
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("{flag}: {value:?} is not a valid number"))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let mut a = Args {
        sides: Vec::new(),
        pairs: 96,
        first_seed: 50_000,
        sizes: vec![3],
        threads: 1,
        workers: LIVE_WORKERS,
        timeout: DEFAULT_TIMEOUT_SECONDS,
        max_rounds: 40,
        model: PathBuf::from("tests/fixtures/rede/h3-b.goa2net"),
        nets: Vec::new(),
        quiet: false,
    };
    let (mut sides, mut iterations) = ("live,live:nolock".to_string(), DEFAULT_ITERATIONS);
    let mut args = args;
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(None);
        }
        if arg == "--quiet" {
            a.quiet = true;
            continue;
        }
        let value = args.next().ok_or_else(|| format!("{arg} needs a value"))?;
        match arg.as_str() {
            "--sides" => sides = value,
            "--pairs" => a.pairs = number(&arg, &value)?,
            "--first-seed" => a.first_seed = number(&arg, &value)?,
            "--format" => a.sizes = parse_formats(&value).map_err(|e| e.to_string())?,
            "--threads" => a.threads = number(&arg, &value)?,
            "--workers" => a.workers = number(&arg, &value)?,
            "--iterations" => iterations = number(&arg, &value)?,
            "--timeout" => a.timeout = number(&arg, &value)?,
            "--max-rounds" => a.max_rounds = number(&arg, &value)?,
            "--model" => a.model = value.into(),
            "--net" => {
                let net = parse_net_option(&value).map_err(|e| e.to_string())?;
                if a.nets.iter().any(|(name, _)| *name == net.0) {
                    return Err(format!("--net: {:?} is given twice", net.0));
                }
                a.nets.push(net);
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    if !API_ITERATIONS.contains(&iterations) {
        return Err("--iterations takes simulations from 1 to 1000".into());
    }
    if !API_TIMEOUT.contains(&a.timeout) {
        return Err("--timeout takes seconds from 0.05 to 15".into());
    }
    if !(1..=MAX_WORKERS).contains(&a.workers) {
        return Err(format!("--workers takes from 1 to {MAX_WORKERS}"));
    }
    for text in sides.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        a.sides.push(parse_side(text, iterations)?);
    }
    if a.sides.len() < 2 {
        return Err("--sides needs at least two".into());
    }
    Ok(Some(a))
}

/// What every game has in common: the server's process-wide inputs (workers, networks, deadline) and
/// the league's table.
struct Setup {
    size: usize,
    pool: Vec<String>,
    heroes: Vec<HeroDef>,
    workers: usize,
    timeout: f64,
    max_rounds: u16,
    models: Models,
}

/// The networks of a run, each loaded once and shared by `Arc`: `--model`'s, which a side without
/// `+NAME` uses (`None` when every side has its own), and the `--net`s by name.
#[derive(Clone)]
struct Models {
    default: Option<Arc<HybridModel>>,
    named: Vec<(String, Arc<HybridModel>)>,
}

/// `known` as the end of "no network named ...".
fn known_names(known: &[&str]) -> String {
    if known.is_empty() {
        "none".to_string()
    } else {
        known.join(", ")
    }
}

impl Models {
    /// The network a side searches with: its `+NAME`'s, else `--model`'s.
    fn of(&self, side: &Side) -> Result<&Arc<HybridModel>, String> {
        let found = match &side.net {
            Some(name) => self.named.iter().find(|(n, _)| n == name).map(|(_, m)| m),
            None => self.default.as_ref(),
        };
        found.ok_or_else(|| match &side.net {
            Some(name) => {
                let known: Vec<&str> = self.named.iter().map(|(n, _)| n.as_str()).collect();
                format!(
                    "{}: no network named {name:?} (--net NAME=NET; known: {})",
                    side.label,
                    known_names(&known)
                )
            }
            None => format!("{}: no --model was loaded", side.label),
        })
    }

    /// Every network with the name the user gave it (`--model`, `--net NAME`), in the order given.
    fn all(&self) -> impl Iterator<Item = (String, &Arc<HybridModel>)> {
        let model = self.default.iter().map(|m| ("--model".to_string(), m));
        model.chain(self.named.iter().map(|(n, m)| (format!("--net {n}"), m)))
    }
}

/// `--model`'s or a `--net`'s value to its network, by the server's own loader (`GOA2_HYBRID_VALUE_MODEL`,
/// `HybridModel::load`: the digest chain, the schemas, the input cap). `spec` is
/// - the model's artifact folder, `FOLDER` or `FOLDER:DIGEST` as the server's variable has it (the digest is
///   the manifest's `model_digest` unless given), with the converted file beside the folder, where the
///   server reads it (`FOLDER.goa2net`): nothing is copied; or
/// - a `.goa2net` file with its manifest and schemas in the same folder (`tests/fixtures/rede`):
///   they are assembled in a temporary folder where the server expects them (the artifact folder and,
///   beside it, the converted file), which is deleted after loading.
fn load_model(spec: &Path) -> Result<HybridModel, String> {
    let text = spec
        .to_str()
        .ok_or_else(|| format!("{}: the path is not UTF-8", spec.display()))?;
    let (path, digest) = match text.rsplit_once(':') {
        Some((dir, digest)) if Path::new(dir).is_dir() => (Path::new(dir), Some(digest)),
        _ => (spec, None),
    };
    if !path.exists() {
        return Err(format!("{}: no such file or folder", path.display()));
    }
    if path.is_dir() {
        let converted = weights_file(path);
        if !converted.exists() {
            return Err(format!(
                "{}: the server reads the converted network beside the folder, and {} is not there \
                 (the exporter writes it elsewhere: ln -s <the .goa2net> {})",
                path.display(),
                converted.display(),
                converted.display()
            ));
        }
        let digest = match digest {
            Some(digest) => digest.to_string(),
            None => manifest_digest(path)?,
        };
        let spec = format!("{}:{digest}", path.display());
        return HybridModel::load(&spec, Some(DEFAULT_CEILING));
    }
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let from = path.parent().unwrap_or_else(|| Path::new("."));
    let digest = manifest_digest(from)?;
    let tmp = std::env::temp_dir().join(format!(
        "goa2-live-league-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let dir = tmp.join("model");
    let staged = (|| -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        std::fs::create_dir_all(&dir).map_err(io)?;
        for name in [
            "manifest.json",
            "decision_schema.json",
            "stable_value_schema.json",
        ] {
            let file = from.join(name);
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            std::fs::write(dir.join(name), bytes).map_err(io)?;
        }
        std::fs::copy(path, weights_file(&dir))
            .map(drop)
            .map_err(|e| format!("{}: {e}", path.display()))
    })();
    let loaded = staged.and_then(|()| {
        HybridModel::load(
            &format!("{}:{digest}", dir.display()),
            Some(DEFAULT_CEILING),
        )
    });
    // The folder is ours (it carries this process's id and a counter): the model is in memory now.
    let _ = std::fs::remove_dir_all(&tmp);
    loaded
}

/// The `model_digest` of the `manifest.json` in `dir`.
fn manifest_digest(dir: &Path) -> Result<String, String> {
    let file = dir.join("manifest.json");
    let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let manifest: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    match manifest.get("model_digest").and_then(Value::as_str) {
        Some(digest) => Ok(digest.to_string()),
        None => Err(format!("{} has no model_digest", file.display())),
    }
}

/// Every network takes the same pair of schemas (the league's rule): `found` is each network's name and
/// its decision and value digests.
fn check_schemas(found: &[(String, (String, String))]) -> Result<(), String> {
    let Some((first, want)) = found.first() else {
        return Ok(());
    };
    match found.iter().find(|(_, have)| have != want) {
        Some((who, have)) => {
            let short = |d: &str| d.chars().take(12).collect::<String>();
            Err(format!(
                "{who}: the network was trained with other tensor schemas than {first}'s: \
                 decision {} and value {} against {} and {}",
                short(&have.0),
                short(&have.1),
                short(&want.0),
                short(&want.1)
            ))
        }
        None => Ok(()),
    }
}

/// Checks the names, then loads every network the sides need, once each, and checks that they take the
/// same schemas. An input error stops the run before any game.
fn load_models(a: &Args) -> Result<Models, String> {
    let known: Vec<&str> = a.nets.iter().map(|(n, _)| n.as_str()).collect();
    for side in &a.sides {
        if let Some(name) = &side.net
            && !known.contains(&name.as_str())
        {
            return Err(format!(
                "{}: no network named {name:?} (--net NAME=NET; known: {})",
                side.label,
                known_names(&known)
            ));
        }
    }
    if let Some(name) = known
        .iter()
        .find(|name| a.sides.iter().all(|s| s.net.as_deref() != Some(**name)))
    {
        return Err(format!("--net {name}: no side uses it (+{name})"));
    }
    // With a `+NAME` on every side `--model` is never read, so it may be absent.
    let default = if a.sides.iter().any(|s| s.net.is_none()) {
        let model = load_model(&a.model).map_err(|e| format!("--model: {e}"))?;
        Some(Arc::new(model))
    } else {
        None
    };
    let mut named = Vec::with_capacity(a.nets.len());
    for (name, path) in &a.nets {
        let model = load_model(path).map_err(|e| format!("--net {name}: {e}"))?;
        named.push((name.clone(), Arc::new(model)));
    }
    let models = Models { default, named };
    let digests: Vec<(String, (String, String))> = models
        .all()
        .map(|(who, m)| {
            let (decision, value) = m.pool().net().schema_digests();
            (who, (decision.to_string(), value.to_string()))
        })
        .collect();
    check_schemas(&digests)?;
    Ok(models)
}

/// A hero's bot as the live server builds it on the hero's first decision (`BotSide::poke_bots`):
/// `Brain::build_in` with the hero's seed, the process's workers, the side's network and the game's text
/// notebooks; `side.lock == false` then takes the lock off, `side.line == false` its best line and
/// `side.keep == false` the style's `keep_move` and `side.blocks == false` the three `block_*` knobs:
/// what the server never does; `side.spread` turns the
/// round 1 band term on, which the server's default has off.
fn live_brain(
    game: &Game,
    side: &Side,
    seed: u64,
    setup: &Setup,
    memos: &Memos,
) -> Result<Brain, String> {
    let search = Search {
        iterations: side.iterations,
        timeout_seconds: setup.timeout,
        ..Search::default()
    };
    let env = BotEnv {
        workers: setup.workers,
        hybrid: Some(Arc::clone(setup.models.of(side)?)),
        style: Style {
            keep_move: if side.keep {
                Style::default().keep_move
            } else {
                0.0
            },
            spread: if side.spread {
                2.0
            } else {
                Style::default().spread
            },
            block_plan: if side.blocks {
                Style::default().block_plan
            } else {
                0.0
            },
            block_menu: if side.blocks {
                Style::default().block_menu
            } else {
                0.0
            },
            block_target: if side.blocks {
                Style::default().block_target
            } else {
                0.0
            },
            ..Style::default()
        },
    };
    let mut brain = Brain::build_in(game, BotKind::Ismcts, &search, seed, &env, memos)
        .ok_or("`ismcts` did not build an agent")?;
    if let Brain::Search(bot) = &mut brain {
        if !side.lock {
            bot.without_lock();
        }
        if !side.line {
            bot.without_lines();
        } else if side.any_line {
            bot.with_any_line();
        }
    }
    Ok(brain)
}

/// What one side's bots did in a game (or, added up, in all of them).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
struct Stats {
    games: u32,
    effort: Effort,
    /// How far its searches went from the rule of thumb's favourites (the league's `off thumb`).
    departures: Departures,
    /// Searches that failed and were answered by the plain rule of thumb (`bounded_compute`'s fallback).
    fallbacks: u64,
    /// Time inside the bots' decisions.
    seconds: f64,
    /// Games where the side's network was the leaf (the game is within its scope), not the material score.
    network: u32,
    /// The first menu of the game (round 1, turn 1) where it offers the fast travel: how many, and of
    /// them the ones answered with a Hold, a Movement and a Fast Travel (game 44c0f0bad03c).
    opening: [u64; 4],
}

impl Stats {
    fn add(&mut self, other: &Stats) {
        self.games += other.games;
        for (mine, theirs) in self.opening.iter_mut().zip(other.opening) {
            *mine += theirs;
        }
        self.effort.decisions += other.effort.decisions;
        self.effort.simulations += other.effort.simulations;
        self.effort.cut += other.effort.cut;
        self.departures.decisions += other.departures.decisions;
        self.departures.off_thumb += other.departures.off_thumb;
        self.fallbacks += other.fallbacks;
        self.seconds += other.seconds;
        self.network += other.network;
    }
}

/// The table of one game: one bot per hero, as the server keeps them, behind the conductor's `Agent`.
struct Table {
    game: Arc<Game>,
    /// The game's text notebooks, shared by every bot and fallback of the game.
    memos: Memos,
    /// One agent per hero, by index at the table.
    brains: Vec<Brain>,
    /// Each hero's fallback rule of thumb, born on the first fallback.
    fallbacks: Vec<Option<Box<Thumb>>>,
    fallback_seeds: Vec<u64>,
    /// What each team's bots did (`Team::index`): the fallbacks and the time; the effort is read from the
    /// agents at the end.
    teams: [Stats; 2],
    /// The first failure the fallback could not cover, once.
    failure: Option<String>,
}

impl Table {
    /// `sides` are the live bots of red and blue. The seeds are the server's: `game_entropy` of the
    /// game id xor the hero's position among the bot heroes in the order of the ids.
    fn new(
        game: Arc<Game>,
        game_id: &str,
        sides: [&Side; 2],
        setup: &Setup,
    ) -> Result<Table, String> {
        let memos = Memos::new(&game);
        let mut by_id: Vec<usize> = (0..game.heroes.len()).collect();
        by_id.sort_by(|a, b| game.heroes[*a].id.cmp(&game.heroes[*b].id));
        let mut brains = Vec::with_capacity(by_id.len());
        let mut fallback_seeds = Vec::with_capacity(by_id.len());
        for (hero, def) in game.heroes.iter().enumerate() {
            let index = by_id.iter().position(|h| *h == hero).unwrap_or(0);
            let seed = game_entropy(game_id) ^ index as u64;
            let side = sides[def.team.index()];
            brains.push(live_brain(&game, side, seed, setup, &memos)?);
            fallback_seeds.push(fallback_seed(game_id, &def.id));
        }
        Ok(Table {
            fallbacks: brains.iter().map(|_| None).collect(),
            game,
            memos,
            brains,
            fallback_seeds,
            teams: [Stats::default(); 2],
            failure: None,
        })
    }

    /// The decision of the move owed (`Brain::decide`, as `bounded::run_bounded` runs it); a search that
    /// fails is answered by the hero's plain rule of thumb. `None` is the upgrade with nothing to offer.
    fn decide(&mut self, st: &State, owed: Owed, owned: Vec<u8>) -> Result<Option<Choice>, String> {
        let hero = owed.hero() as usize;
        let team = self.game.heroes[hero].team.index();
        // The copy the bot reads (`bot_view`): no events, only the request's numbers.
        let mut view = st.clone();
        view.events = Events::numbers_only();
        view.answer_forced = true;
        let ctx = Ctx {
            game: Arc::clone(&self.game),
            memos: self.memos.clone(),
            st: Arc::new(view),
            owed,
            owned,
        };
        let started = Instant::now();
        let mut result = self.brains[hero].decide(&ctx);
        if let Err(failure) = &result
            && *failure != Failure::Abstain
        {
            self.teams[team].fallbacks += 1;
            let (game, memos) = (&self.game, &self.memos);
            let seed = self.fallback_seeds[hero];
            let thumb = self.fallbacks[hero]
                .get_or_insert_with(|| fallback_thumb(game, seed, memos.clone()));
            result = decide(&mut **thumb, &ctx);
        }
        self.teams[team].seconds += started.elapsed().as_secs_f64();
        if let Ok(Choice::Option(i)) = &result
            && st.round == 1
            && st.turn == 1
            && let Some(req) = st.request.as_ref()
            && req.options.contains(&Sel::Action(Action::FastTravel))
        {
            let opening = &mut self.teams[team].opening;
            opening[0] += 1;
            match req.options.get(*i) {
                Some(Sel::Action(Action::Hold)) => opening[1] += 1,
                Some(Sel::Action(Action::Movement)) => opening[2] += 1,
                Some(Sel::Action(Action::FastTravel)) => opening[3] += 1,
                _ => {}
            }
        }
        match result {
            Ok(choice) => Ok(Some(choice)),
            Err(Failure::Abstain) => Ok(None),
            Err(failure) => Err(format!("{failure:?}")),
        }
    }

    fn fail(&mut self, why: String) {
        self.failure.get_or_insert(why);
    }

    /// What each team's bots did.
    fn stats(&self) -> [Stats; 2] {
        let mut out = self.teams;
        for (hero, brain) in self.brains.iter().enumerate() {
            if let Brain::Search(bot) = brain {
                let (e, d) = (bot.effort(), bot.departures());
                let side = &mut out[self.game.heroes[hero].team.index()];
                side.effort.decisions += e.decisions;
                side.effort.simulations += e.simulations;
                side.effort.cut += e.cut;
                side.departures.decisions += d.decisions;
                side.departures.off_thumb += d.off_thumb;
            }
        }
        out.iter_mut().for_each(|s| s.games = 1);
        out
    }
}

impl Agent for Table {
    /// A failure goes to `failure` and the move returned is a pass, which the conductor refuses with a
    /// full hand: the game stops instead of going on with an invented move.
    fn plan(&mut self, _game: &Game, st: &State, hero: u8) -> Plan {
        let owed = Owed::Plan {
            hero,
            round: st.round,
            turn: st.turn,
        };
        match self.decide(st, owed, Vec::new()) {
            Ok(Some(Choice::Card(card))) => Plan::Commit(card),
            Ok(Some(Choice::Finish)) => Plan::Finish,
            Ok(_) => Plan::Pass,
            Err(why) => {
                self.fail(why);
                Plan::Pass
            }
        }
    }

    fn answer(&mut self, _game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let request_id = String::new();
        let owed = if ask.request.kind == ReqKind::UpgradePhase {
            Owed::Upgrade {
                owner: ask.owner,
                request_id,
            }
        } else {
            Owed::Input {
                hero: ask.owner,
                request_id,
            }
        };
        match self.decide(st, owed, ask.owned.to_vec()) {
            Ok(Some(Choice::Option(i))) => ask.request.options.get(i).copied().map(Answer::Sel),
            Ok(Some(Choice::Skip)) => Some(Answer::Skip),
            Ok(Some(Choice::Upgrade { hero, card })) => Some(Answer::Upgrade { hero, card }),
            Ok(_) => None,
            Err(why) => {
                self.fail(why);
                None
            }
        }
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// One game, played.
struct Played {
    result: GameResult,
    /// What red's and blue's bots did (`Team::index`).
    teams: [Stats; 2],
}

fn names(half: &[String]) -> Vec<&str> {
    half.iter().map(String::as_str).collect()
}

/// Plays the game of `seed`: the heroes are drawn by it, `red` and `blue` are the sides on each colour.
fn play_game(setup: &Setup, seed: u64, red: &Side, blue: &Side) -> Result<Played, String> {
    let picked = PyRandom::from_int(u128::from(seed))
        .sample(&setup.pool, 2 * setup.size)
        .map_err(|e| format!("drawing the heroes: {e:?}"))?;
    let (red_half, blue_half) = picked.split_at(setup.size);
    let (red_names, blue_names) = (names(red_half), names(blue_half));
    let (game, mut st) = create(
        &setup.heroes,
        "forgotten_island",
        &red_names,
        &blue_names,
        GameType::Long,
        seed,
    )
    .map_err(|e| e.to_string())?;
    let game = Arc::new(game);
    let mut table = Table::new(
        Arc::clone(&game),
        &format!("live-league-{seed}"),
        [red, blue],
        setup,
    )?;
    let limits = Limits {
        max_steps: 50_000,
        max_rounds: Some(setup.max_rounds),
    };
    let played = play(&game, &mut st, &mut table, limits, &mut ());
    if let Some(why) = table.failure.take() {
        return Err(why);
    }
    let played = played.map_err(|e| e.to_string())?;
    let mut teams = table.stats();
    for (team, side) in teams.iter_mut().zip([red, blue]) {
        let model = setup.models.of(side)?;
        team.network = u32::from(model.scope(&game).is_ok());
    }
    Ok(Played {
        result: GameResult {
            winner: winner_team(&game, played.winner),
            rounds: played.rounds,
            sides: [Behaviour::default(), Behaviour::default()],
        },
        teams,
    })
}

/// One game of the league: the sides on each colour, by place in `Args::sides`.
#[derive(Copy, Clone)]
struct Job {
    seed: u64,
    red: usize,
    blue: usize,
}

fn jobs(sides: usize, first_seed: u64, pairs: u64) -> Vec<Job> {
    let mut jobs = Vec::new();
    for i in 0..sides {
        for j in i + 1..sides {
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

/// Everything a league has seen: the matrix's counters and each side's effort.
struct Results {
    tallies: Tallies,
    stats: Vec<Stats>,
}

/// One league, one team size.
fn league(a: &Args, setup: &Setup) -> Results {
    let entrants: Vec<Entrant> = a
        .sides
        .iter()
        .map(|s| Entrant::of(&s.label, Style::default()))
        .collect();
    let jobs = jobs(a.sides.len(), a.first_seed, a.pairs);
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let results = Mutex::new(Results {
        tallies: Tallies::new(&entrants),
        stats: vec![Stats::default(); a.sides.len()],
    });
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..a.threads.clamp(1, 64) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&job) = jobs.get(at) else { break };
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        play_game(setup, job.seed, &a.sides[job.red], &a.sides[job.blue])
                    }))
                    .unwrap_or_else(|_| Err("panic".into()));
                    let mut all = match results.lock() {
                        Ok(all) => all,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    match result {
                        Ok(game) => {
                            all.tallies.add(job.red, job.blue, &game.result);
                            all.stats[job.red].add(&game.teams[0]);
                            all.stats[job.blue].add(&game.teams[1]);
                        }
                        Err(e) => {
                            all.tallies.failed += 1;
                            eprintln!("live_league: seed {} failed: {e}", job.seed);
                        }
                    }
                    drop(all);
                    let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                    if !a.quiet && (n.is_multiple_of(10) || n == jobs.len()) {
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
    match results.into_inner() {
        Ok(r) => r,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// The effort table: one row per side.
fn effort_table(labels: &[String], stats: &[Stats], budget: usize) -> String {
    let width = labels.iter().map(String::len).max().unwrap_or(0).max(8);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:width$}  {:>6}  {:>9}  {:>11}  {:>11}  {:>9}  {:>9}  {:>8}  {:>13}",
        "side",
        "games",
        "searches",
        "sims/search",
        "timeout cut",
        "off thumb",
        "fallbacks",
        "s/search",
        "R1T1 hold/mv/ft"
    );
    for (label, s) in labels.iter().zip(stats) {
        let e = &s.effort;
        // A side that never searched has dashes, not NaN.
        let per = |total: f64, digits: usize, unit: &str| {
            if e.decisions == 0 {
                "-".to_string()
            } else {
                format!("{:.digits$}{unit}", total / e.decisions as f64)
            }
        };
        let off = match s.departures.decisions {
            0 => "-".to_string(),
            n => format!("{:.1}%", 100.0 * s.departures.off_thumb as f64 / n as f64),
        };
        // The first menu of the game with a fast travel: the share held, walked and fast travelled.
        let opening = match s.opening {
            [0, ..] => "-".to_string(),
            [n, hold, walk, fast] => {
                let share = |k: u64| (100.0 * k as f64 / n as f64).round();
                format!("{}/{}/{} of {n}", share(hold), share(walk), share(fast))
            }
        };
        let _ = writeln!(
            out,
            "{label:width$}  {:>6}  {:>9}  {:>11}  {:>11}  {off:>9}  {:>9}  {:>8}  {opening:>13}",
            s.games,
            e.decisions,
            per(e.simulations as f64, 1, ""),
            per(100.0 * e.cut as f64, 1, "%"),
            s.fallbacks,
            per(s.seconds, 2, ""),
        );
    }
    let _ = writeln!(
        out,
        "searches: decisions that ran simulations; sims/search: simulations completed per search, all workers added (the full budget is {budget}); timeout cut: the share of searches that ended before every worker did its simulations; off thumb: of the decisions where the root had a prior and more than one move, the share whose move was not among the rule of thumb's favourites (the league's column); fallbacks: failed searches answered by the plain rule of thumb; R1T1 hold/mv/ft: of the first menus of the game (round 1, turn 1) that offer the fast travel, the percent answered with a Hold, a Movement and a Fast Travel, and how many menus"
    );
    out
}

/// How often the network was the leaf. With every side on `--model` it is one line for the whole run; a
/// side with a network of its own gets a line of its own.
fn leaf_lines(sides: &[Side], stats: &[Stats]) -> String {
    if sides.iter().all(|s| s.net.is_none()) {
        // Each game is counted once by each of its two sides.
        let games = stats.iter().map(|s| s.games).sum::<u32>() / 2;
        let leaf = stats.iter().map(|s| s.network).sum::<u32>() / 2;
        return format!("the network was the leaf in {leaf} of {games} games");
    }
    let lines: Vec<String> = sides
        .iter()
        .zip(stats)
        .map(|(side, s)| {
            format!(
                "{}: the network was the leaf in {} of {} games",
                side.label, s.network, s.games
            )
        })
        .collect();
    lines.join("\n")
}

/// Which network is which, when a side picks its own: the first twelve characters of each digest.
fn networks_line(models: &Models) -> String {
    let each: Vec<String> = models
        .all()
        .map(|(who, m)| format!("{who} {}", m.digest().chars().take(12).collect::<String>()))
        .collect();
    format!("networks (model digests): {}", each.join(", "))
}

fn real_main() -> Result<(), String> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let models = load_models(&a)?;
    let heroes = heroes().map_err(|e| e.to_string())?;
    let pool = parse_pool(PRODUCTION_POOL);
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    for &size in &a.sizes {
        let setup = Setup {
            size,
            pool: pool.clone(),
            heroes: heroes.clone(),
            workers: a.workers,
            timeout: a.timeout,
            max_rounds: a.max_rounds,
            models: models.clone(),
        };
        let started = Instant::now();
        let r = league(&a, &setup);
        println!(
            "== {size}v{size}, the live server's bot (ismcts, network leaf), {} seeds per pair, first seed {}, {} workers, timeout {}s, {} games at a time on {cpus} cpus, {:.1} min",
            a.pairs,
            a.first_seed,
            a.workers,
            a.timeout,
            a.threads,
            started.elapsed().as_secs_f64() / 60.0
        );
        println!("{}", r.tallies.matrix());
        let labels: Vec<String> = a.sides.iter().map(|s| s.label.clone()).collect();
        let budget = a.workers * a.sides.iter().map(|s| s.iterations).max().unwrap_or(0) as usize;
        println!("{}", effort_table(&labels, &r.stats, budget));
        println!("{}", leaf_lines(&a.sides, &r.stats));
        if a.sides.iter().any(|s| s.net.is_some()) {
            println!("{}", networks_line(&models));
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("live_league: {e}");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    /// The fixture network, loaded once for the tests (it goes through `load_model`, as in a run).
    fn model() -> Arc<HybridModel> {
        static MODEL: OnceLock<Arc<HybridModel>> = OnceLock::new();
        Arc::clone(MODEL.get_or_init(|| {
            let net =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/rede/h3-b.goa2net");
            Arc::new(load_model(&net).expect("the fixture network loads"))
        }))
    }

    fn setup(size: usize, max_rounds: u16) -> Setup {
        Setup {
            size,
            pool: parse_pool(PRODUCTION_POOL),
            heroes: heroes().expect("heroes"),
            workers: 2,
            // Long enough that nothing is cut on a loaded machine.
            timeout: 15.0,
            max_rounds,
            models: Models {
                default: Some(model()),
                named: Vec::new(),
            },
        }
    }

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/rede")
    }

    /// The fixture's manifest and schemas in a folder of the temp dir, with `net` beside it as the server
    /// reads it (`<folder>.goa2net`): a model folder, as `GOA2_HYBRID_VALUE_MODEL` names one. `tag` keeps
    /// the tests' folders apart; `forget` removes it.
    fn artifact(tag: &str, net: &[u8]) -> PathBuf {
        let name = format!("goa2-live-league-test-{}-{tag}-model", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).expect("folder");
        for file in [
            "manifest.json",
            "decision_schema.json",
            "stable_value_schema.json",
        ] {
            std::fs::copy(fixture().join(file), dir.join(file)).expect("fixture copy");
        }
        std::fs::write(weights_file(&dir), net).expect("converted file");
        dir
    }

    fn forget(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_file(weights_file(dir));
    }

    /// The fixture network with the value head's output negated (weights and bias): the same schemas and
    /// shapes, and a leaf that scores every position the other way round (as `bot/tests/league_nets.rs`
    /// makes it). The block's CRC is redone in the header.
    fn negated() -> Vec<u8> {
        let mut bytes = std::fs::read(fixture().join("h3-b.goa2net")).expect("the network");
        let hlen = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes")) as usize;
        let header: Value = serde_json::from_slice(&bytes[12..12 + hlen]).expect("the header");
        for name in ["value_head.3.weight", "value_head.3.bias"] {
            let tensor = header["tensors"]
                .as_array()
                .expect("tensors")
                .iter()
                .find(|t| t["name"] == name)
                .expect("the tensor");
            let offset = tensor["offset"].as_u64().expect("offset") as usize;
            let count: usize = tensor["shape"]
                .as_array()
                .expect("shape")
                .iter()
                .map(|d| d.as_u64().expect("dimension") as usize)
                .product();
            for k in 0..count {
                let at = 12 + hlen + offset + 4 * k;
                let w = f32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
                bytes[at..at + 4].copy_from_slice(&(-w).to_le_bytes());
            }
        }
        let mut crc = flate2::Crc::new();
        crc.update(&bytes[12 + hlen..]);
        let old = header["blob"]["crc32"].as_str().expect("crc").to_string();
        let head = std::str::from_utf8(&bytes[12..12 + hlen])
            .expect("utf8")
            .replace(
                &format!("\"crc32\":\"{old}\""),
                &format!("\"crc32\":\"{:08x}\"", crc.sum()),
            );
        bytes[12..12 + hlen].copy_from_slice(head.as_bytes());
        bytes
    }

    fn args(list: &[&str]) -> Args {
        parse(list.iter().map(|s| s.to_string()))
            .expect("parses")
            .expect("not help")
    }

    /// Why `load_models` refuses these options.
    fn why(list: &[&str]) -> String {
        match load_models(&args(list)) {
            Ok(_) => panic!("{list:?} loaded"),
            Err(why) => why,
        }
    }

    fn sides() -> [Side; 2] {
        [
            parse_side("live@4", 200).expect("side"),
            parse_side("live@4:nolock", 200).expect("side"),
        ]
    }

    #[test]
    fn a_side_is_live_with_optional_simulations_and_lock() {
        let on = parse_side("live", 200).expect("side");
        assert_eq!((on.iterations, on.lock), (200, true));
        let off = parse_side("live@64:nolock", 200).expect("side");
        assert_eq!((off.iterations, off.lock), (64, false));
        assert_eq!(off.label, "live@64:nolock");
        assert_eq!(on.net, None);
        for bad in ["brawler", "live@0", "live@1001", "live@x", "live:lock", ""] {
            assert!(parse_side(bad, 200).is_err(), "{bad:?}");
        }
        let a = parse(
            ["--sides", "live,live:nolock", "--iterations", "50"]
                .map(String::from)
                .into_iter(),
        )
        .expect("parses")
        .expect("not help");
        // The server's own settings are the defaults; a side without `@N` takes `--iterations`.
        assert_eq!((a.workers, a.timeout, a.pairs), (2, 5.0, 96));
        assert_eq!(
            a.sides.iter().map(|s| s.iterations).collect::<Vec<_>>(),
            [50, 50]
        );
        assert!(parse(["--workers", "0"].map(String::from).into_iter()).is_err());
        assert!(parse(["--timeout", "20"].map(String::from).into_iter()).is_err());
        assert!(parse(["--sides", "live"].map(String::from).into_iter()).is_err());
    }

    /// `:flat` and `:nokeep` take off what the 12/12 fixes added (the lock's best line, the card kept
    /// for the fast travel), in any order and with `:nolock`; `live:flat:nokeep` is the live bot of
    /// the morning, and the server's side has both on.
    #[test]
    fn the_old_live_bot_is_flat_and_nokeep() {
        let flags = |text: &str| {
            let s = parse_side(text, 200).expect("side");
            (s.iterations, s.lock, s.line, s.keep, s.spread)
        };
        assert_eq!(flags("live"), (200, true, true, true, false));
        assert_eq!(flags("live:flat:nokeep"), (200, true, false, false, false));
        assert_eq!(
            flags("live@64:nokeep:flat"),
            (64, true, false, false, false)
        );
        assert_eq!(
            flags("live@64:flat:nolock"),
            (64, false, false, true, false)
        );
        assert_eq!(flags("live:nokeep+armA"), (200, true, true, false, false));
        assert_eq!(
            flags("live:spread:flat:nokeep"),
            (200, true, false, false, true)
        );
        for bad in ["live:keep", "live:nokeep@64", "live:flat+armA:nokeep"] {
            assert!(parse_side(bad, 200).is_err(), "{bad:?} parsed");
        }
    }

    /// `:anyline` reads the best line as 12/12 did; the server's side reads the next step only.
    #[test]
    fn the_twelfth_reading_is_anyline() {
        let any = |text: &str| parse_side(text, 200).expect("side").any_line;
        assert!(!any("live"));
        assert!(any("live:anyline"));
        assert!(any("live@50:nokeep:anyline+armA"));
    }

    /// `:noblock` takes off the chance of a block in the rule of thumb's attacks, in any order with the
    /// others; the server's side has it on.
    #[test]
    fn the_old_attacks_are_noblock() {
        let blocks = |text: &str| parse_side(text, 200).expect("side").blocks;
        assert!(blocks("live"));
        assert!(!blocks("live:noblock"));
        assert!(!blocks("live@50:nokeep:noblock:flat"));
        assert!(!blocks("live:noblock+armA"));
        assert!(parse_side("live:block", 200).is_err());
    }

    /// `live[@N][:nolock][+NAME]`: the name lands in the side, the label keeps the whole text, the other
    /// suffixes combine with it, and `--net` takes `NAME=NET`, once per name.
    #[test]
    fn a_side_may_name_its_network() {
        let own = parse_side("live@64:nolock+armA", 200).expect("side");
        assert_eq!(own.label, "live@64:nolock+armA");
        assert_eq!(
            (own.iterations, own.lock, own.net.as_deref()),
            (64, false, Some("armA"))
        );
        let plain = parse_side("live+arm-B_2", 200).expect("side");
        assert_eq!(
            (plain.iterations, plain.lock, plain.net.as_deref()),
            (200, true, Some("arm-B_2"))
        );
        for bad in [
            "live+",
            "+armA",
            "live+a b",
            "live+armA:nolock",
            "live+armA@9",
            "live+a+b",
            "nobody+armA",
        ] {
            assert!(parse_side(bad, 200).is_err(), "{bad:?} parsed");
        }
        let a = args(&[
            "--net",
            "armA=/x/armA-model",
            "--net",
            "armB=/x/armB-model:abc",
            "--sides",
            "live+armA,live+armB",
        ]);
        assert_eq!(
            a.nets,
            [
                ("armA".to_string(), PathBuf::from("/x/armA-model")),
                ("armB".to_string(), PathBuf::from("/x/armB-model:abc")),
            ]
        );
        assert_eq!(
            a.sides.iter().map(|s| s.net.as_deref()).collect::<Vec<_>>(),
            [Some("armA"), Some("armB")]
        );
        for bad in [
            ["--net", "armA"],
            ["--net", "=file"],
            ["--net", "armA="],
            ["--net", "a:b=file"],
        ] {
            assert!(parse(bad.map(String::from).into_iter()).is_err(), "{bad:?}");
        }
        let twice = ["--net", "a=x", "--net", "a=y"].map(String::from);
        let why = parse(twice.into_iter()).err().expect("given twice");
        assert!(why.contains("twice"), "{why}");
    }

    /// Every error a network can meet is a message, before any game: a name nobody gave, a `--net` that no
    /// side uses, a path that is not there, a converted file that is missing or is not a network, a digest
    /// that does not match, a network exported from another model, schemas that differ between networks.
    #[test]
    fn a_bad_network_is_an_input_error() {
        let fix = fixture().join("h3-b.goa2net");
        let fix = fix.to_str().expect("utf8");
        let text = why(&["--sides", "live,live+nope"]);
        assert!(text.contains("nope") && text.contains("none"), "{text}");
        let net = format!("armA={fix}");
        let text = why(&["--net", &net, "--sides", "live,live+nope"]);
        assert!(text.contains("nope") && text.contains("armA"), "{text}");
        let text = why(&["--net", &net, "--sides", "live,live:nolock"]);
        assert!(
            text.contains("--net armA") && text.contains("no side"),
            "{text}"
        );
        let text = why(&[
            "--model",
            fix,
            "--net",
            "armA=/nonexistent/armA-model",
            "--sides",
            "live+armA,live",
        ]);
        assert!(
            text.contains("--net armA") && text.contains("/nonexistent/armA-model"),
            "{text}"
        );
        let text = why(&["--model", "/nonexistent/x.goa2net"]);
        assert!(
            text.contains("--model") && text.contains("/nonexistent/x.goa2net"),
            "{text}"
        );

        // The model folder: the manifest's digest by default, or the one given, as the server's variable.
        let net = std::fs::read(fixture().join("h3-b.goa2net")).expect("the network");
        let dir = artifact("folder", &net);
        let digest = manifest_digest(&dir).expect("digest");
        let folder = dir.to_str().expect("utf8").to_string();
        let model = load_model(&dir).expect("the folder loads");
        assert_eq!(model.digest(), digest);
        let model = load_model(Path::new(&format!("{folder}:{digest}"))).expect("with its digest");
        assert_eq!(model.digest(), digest);
        let wrong = format!("{folder}:{}", "0".repeat(64));
        let text = why(&[
            "--net",
            &format!("x={wrong}"),
            "--sides",
            "live+x,live:nolock+x",
        ]);
        assert!(
            text.contains("--net x") && text.contains("digest mismatch"),
            "{text}"
        );
        // The converted file of another model: the digest the file says is not the manifest's.
        let mut manifest: Value =
            serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).expect("manifest"))
                .expect("JSON");
        manifest["model_digest"] = Value::from("0".repeat(64));
        std::fs::write(dir.join("manifest.json"), manifest.to_string()).expect("written");
        let text = why(&[
            "--net",
            &format!("x={folder}"),
            "--sides",
            "live+x,live:nolock+x",
        ]);
        assert!(text.contains("was not exported from"), "{text}");
        // A converted file that is not a network, and no converted file.
        std::fs::write(weights_file(&dir), b"not a network").expect("written");
        let text = why(&[
            "--net",
            &format!("x={folder}"),
            "--sides",
            "live+x,live:nolock+x",
        ]);
        assert!(text.contains("-folder-model.goa2net"), "{text}");
        std::fs::remove_file(weights_file(&dir)).expect("removed");
        let text = why(&[
            "--net",
            &format!("x={folder}"),
            "--sides",
            "live+x,live:nolock+x",
        ]);
        assert!(text.contains("-folder-model.goa2net"), "{text}");
        forget(&dir);

        // The fixture's file form is the same network as its folder form.
        let by_file = load_model(Path::new(fix)).expect("the file form loads");
        assert_eq!(by_file.digest(), digest);

        let d = |s: &str| s.to_string();
        let found = |who: &str, decision: &str, value: &str| (d(who), (d(decision), d(value)));
        assert!(check_schemas(&[]).is_ok());
        let same = [found("--model", "d1", "v1"), found("--net a", "d1", "v1")];
        assert!(check_schemas(&same).is_ok());
        for other in [found("--net a", "d2", "v1"), found("--net a", "d1", "v2")] {
            let text =
                check_schemas(&[found("--model", "d1", "v1"), other]).expect_err("other schemas");
            assert!(
                text.contains("--net a") && text.contains("--model's"),
                "{text}"
            );
        }
    }

    /// A side with a network of its own searches with it: the negated copy of `h3-b` scores every leaf the
    /// other way round, so a bot that really evaluates with it plays other games (with the lock off, where
    /// the leaf decides), and each side keeps its own network whichever colour it plays.
    #[test]
    fn each_side_searches_with_its_own_network() {
        let dir = artifact("neg", &negated());
        let net = Arc::new(load_model(&dir).expect("the negated network loads"));
        forget(&dir);
        let mut setup = setup(1, 3);
        setup.models.named.push(("neg".into(), Arc::clone(&net)));
        let (h3, neg) = (
            parse_side("live@4:nolock", 200).expect("side"),
            parse_side("live@4:nolock+neg", 200).expect("side"),
        );
        let models = &setup.models;
        assert!(Arc::ptr_eq(models.of(&neg).expect("neg"), &net));
        let default = models.default.as_ref().expect("the default");
        assert!(Arc::ptr_eq(models.of(&h3).expect("default"), default));
        let unknown = parse_side("live+other", 200).expect("side");
        assert!(models.of(&unknown).is_err());

        let games = |red: &Side, blue: &Side| -> String {
            [50_000_u64, 50_001, 50_002, 50_003]
                .iter()
                .map(|&seed| {
                    let g = play_game(&setup, seed, red, blue).expect("a game");
                    let teams = g
                        .teams
                        .map(|t| (t.effort, t.departures, t.fallbacks, t.network));
                    format!("{:?} {} {teams:?}", g.result.winner, g.result.rounds)
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let (hh, hn, nh, nn) = (
            games(&h3, &h3),
            games(&h3, &neg),
            games(&neg, &h3),
            games(&neg, &neg),
        );
        assert_ne!(hh, hn, "the blue side ignored its network");
        assert_ne!(hh, nh, "the red side ignored its network");
        assert_ne!(nn, hn, "the red side searched with the blue side's network");
        assert_ne!(nn, nh, "the blue side searched with the red side's network");
    }

    #[test]
    fn the_leaf_lines_are_one_for_the_run_or_one_per_side() {
        let side = |text: &str| parse_side(text, 200).expect("side");
        let stats = [
            Stats {
                games: 4,
                network: 4,
                ..Stats::default()
            },
            Stats {
                games: 4,
                network: 3,
                ..Stats::default()
            },
        ];
        // No side of its own: the line of before, for the games of the run (each counted by both sides).
        let plain = [side("live"), side("live:nolock")];
        assert_eq!(
            leaf_lines(&plain, &stats),
            "the network was the leaf in 3 of 4 games"
        );
        let own = [side("live+armA"), side("live+h3b")];
        assert_eq!(
            leaf_lines(&own, &stats),
            "live+armA: the network was the leaf in 4 of 4 games\n\
             live+h3b: the network was the leaf in 3 of 4 games"
        );
        let mixed = [side("live"), side("live+armA")];
        assert!(leaf_lines(&mixed, &stats).starts_with("live: "));
    }

    #[test]
    fn the_lock_switch_changes_the_lock_and_nothing_else() {
        let setup = setup(1, 1);
        let (game, _) = create(
            &setup.heroes,
            "forgotten_island",
            &["Arien"],
            &["Brogan"],
            GameType::Long,
            7,
        )
        .expect("game");
        let memos = Memos::new(&game);
        let [on, off] = sides();
        let build = |side: &Side| match live_brain(&game, side, 9, &setup, &memos).expect("brain") {
            Brain::Search(bot) => bot,
            _ => panic!("the live bot is a search"),
        };
        let (locked, unlocked) = (build(&on), build(&off));
        // The same bot the server builds: `SearchConfig::classic` with the lock, the settings' workers and deadline.
        assert_eq!(
            locked.search_config(),
            &goa2_bot::search::SearchConfig::classic(4, 2)
        );
        assert_eq!(locked.workers(), 2);
        assert_eq!(
            unlocked.search_config(),
            &goa2_bot::search::SearchConfig::classic(4, 2).without_lock()
        );
        assert_eq!(unlocked.workers(), 2);
    }

    #[test]
    fn a_short_game_gives_each_side_its_own_effort_and_its_own_lock() {
        let setup = setup(1, 1);
        let [on, off] = sides();
        let played = play_game(&setup, 50_000, &on, &off).expect("the game plays");
        for team in played.teams {
            let e = team.effort;
            assert_eq!(team.games, 1);
            assert_eq!(
                team.network, 1,
                "the fixture's heroes are within the network's scope"
            );
            assert!(e.decisions > 0, "the bots searched");
            // 2 workers at 4 simulations: at most 8 a search, and a search runs at least one.
            assert!(
                (e.decisions..=8 * e.decisions).contains(&e.simulations),
                "{e:?}"
            );
            assert!(e.cut <= e.decisions);
            assert_eq!(team.fallbacks, 0);
        }
        // Each side's table is built with its own lock.
        let game = {
            let picked = PyRandom::from_int(50_000)
                .sample(&setup.pool, 2)
                .expect("heroes");
            let (red, blue) = (picked[0].as_str(), picked[1].as_str());
            create(
                &setup.heroes,
                "forgotten_island",
                &[red],
                &[blue],
                GameType::Long,
                50_000,
            )
            .expect("game")
            .0
        };
        let table =
            Table::new(Arc::new(game), "live-league-50000", [&on, &off], &setup).expect("table");
        let locks: Vec<bool> = table
            .brains
            .iter()
            .map(|b| match b {
                Brain::Search(bot) => bot.search_config().evidence_z.is_some(),
                _ => panic!("the live bot is a search"),
            })
            .collect();
        assert_eq!(locks, [true, false]);
    }

    #[test]
    fn the_report_has_its_columns() {
        let stats = [
            Stats {
                games: 192,
                effort: Effort {
                    decisions: 1000,
                    simulations: 372_500,
                    cut: 381,
                },
                departures: Departures {
                    decisions: 800,
                    off_thumb: 100,
                },
                fallbacks: 2,
                seconds: 1930.0,
                network: 192,
                opening: [20, 2, 4, 14],
            },
            Stats::default(),
        ];
        let table = effort_table(&["live".into(), "live:nolock".into()], &stats, 400);
        let mut lines = table.lines();
        let header = lines.next().expect("header");
        for column in [
            "side",
            "games",
            "searches",
            "sims/search",
            "timeout cut",
            "off thumb",
            "fallbacks",
            "s/search",
            "R1T1 hold/mv/ft",
        ] {
            assert!(header.contains(column), "{column} in {header:?}");
        }
        let row: Vec<&str> = lines.next().expect("row").split_whitespace().collect();
        assert_eq!(
            row,
            [
                "live", "192", "1000", "372.5", "38.1%", "12.5%", "2", "1.93", "10/20/70", "of",
                "20"
            ]
        );
        // A side that never searched has dashes, not NaN.
        let empty: Vec<&str> = lines.next().expect("row").split_whitespace().collect();
        assert_eq!(
            empty,
            ["live:nolock", "0", "0", "-", "-", "-", "0", "-", "-"]
        );
        assert!(table.contains("the full budget is 400"));
    }
}
