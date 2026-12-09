//! `human_benchmark`: the human yardstick. What would a bot pick where a person picked?
//!
//! Reads recorded games (the server's replay `.jsonl`, or gzipped as `.jsonl.gz`, rules version
//! 12), redoes each one and, at
//! every decision a person made, asks the bots what they would pick. Prints the agreement by kind
//! of request next to the chance level, and a behaviour table with the person's row next to the
//! bots'. The design is in `bot/src/human.rs`; options: `human_benchmark --help`.

use flate2::read::GzDecoder;
use goa2::data::heroes;
use goa2::domain::state::GameType;
use goa2_bot::behaviour::Behaviour;
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::league::{Bot, Setup, behaviour_table, play_game};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_formats, parse_pool};
use goa2_bot::human::{Report, Spec, parse_spec, replay_game};
use goa2_bot::net::Net;
use goa2_bot::tensor::schema::Schemas;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const HELP: &str = "\
human_benchmark REPLAY.jsonl[.gz]|FOLDER ... [options]

  --bot LIST         the bots to ask, comma separated: thumb[:STYLE] (the rule of thumb in a
                     style: brawler, farmer, pusher, cautious, sampled:K, mixed), classic[:STYLE]
                     (the material search) or hybrid[:STYLE] (the production search with the
                     network; needs --model). Default: thumb:brawler
  --iterations N     simulations per decision, for classic and hybrid (9)
  --model FILE       the network (goa2-net-v1), for hybrid
  --schemas DIR      the schemas (default: the network's folder)
  --play N           also let every bot play N games of its own (both sides, seeds from
                     --first-seed) for the whole-game columns of the behaviour table (0)
  --first-seed N     the first seed of those games (50000)
  --format NvN       the team size of those games (3v3)
  --pool A,B,...     the heroes those games draw from (the 32 official ones)
";

struct Args {
    paths: Vec<PathBuf>,
    bots: String,
    iterations: u32,
    model: Option<PathBuf>,
    schemas: Option<PathBuf>,
    play: u64,
    first_seed: u64,
    size: usize,
    pool: String,
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, GenerateError> {
    value
        .parse()
        .map_err(|_| GenerateError::Option(format!("{flag}: {value:?} is not a valid number")))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, GenerateError> {
    let mut a = Args {
        paths: Vec::new(),
        bots: "thumb:brawler".into(),
        iterations: 9,
        model: None,
        schemas: None,
        play: 0,
        first_seed: 50_000,
        size: 3,
        pool: PRODUCTION_POOL.into(),
    };
    let mut args = args;
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(None);
        }
        if !arg.starts_with("--") {
            a.paths.push(arg.into());
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| GenerateError::Option(format!("{arg} needs a value")))?;
        match arg.as_str() {
            "--bot" => a.bots = value,
            "--iterations" => a.iterations = number(&arg, &value)?,
            "--model" => a.model = Some(value.into()),
            "--schemas" => a.schemas = Some(value.into()),
            "--play" => a.play = number(&arg, &value)?,
            "--first-seed" => a.first_seed = number(&arg, &value)?,
            "--format" => a.size = parse_formats(&value)?.first().copied().unwrap_or(3),
            "--pool" => a.pool = value,
            other => return Err(GenerateError::Option(format!("unknown option: {other}"))),
        }
    }
    if a.paths.is_empty() {
        return Err(GenerateError::Option(
            "give at least one replay or folder".into(),
        ));
    }
    Ok(Some(a))
}

/// The `.jsonl` files of the paths: a file as it is, a folder's own files sorted by name.
/// `.jsonl`, or `.jsonl.gz`.
fn is_replay(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with(".jsonl") || name.ends_with(".jsonl.gz")
}

/// The replay's text, gunzipped when the file is.
fn read_replay(path: &Path) -> std::io::Result<String> {
    if path.extension().is_some_and(|x| x == "gz") {
        let mut text = String::new();
        GzDecoder::new(std::fs::File::open(path)?).read_to_string(&mut text)?;
        Ok(text)
    } else {
        std::fs::read_to_string(path)
    }
}

fn replay_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, GenerateError> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut inside: Vec<PathBuf> = std::fs::read_dir(path)?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| is_replay(p))
                .collect();
            inside.sort();
            files.extend(inside);
        } else {
            files.push(path.clone());
        }
    }
    Ok(files)
}

fn real_main() -> Result<(), GenerateError> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let net = match &a.model {
        None => None,
        Some(model) => {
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
    let template = Setup {
        bot: Bot::Thumb,
        size: a.size,
        pool: parse_pool(&a.pool),
        heroes: heroes.clone(),
        map: "forgotten_island".into(),
        game_type: GameType::Long,
        iterations: a.iterations,
        max_rounds: 40,
        max_steps: 50_000,
        net,
    };
    let specs: Vec<Spec> = a
        .bots
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| parse_spec(t, &template).map_err(GenerateError::Option))
        .collect::<Result<_, _>>()?;
    let mut report = Report::new(&specs);
    let files = replay_files(&a.paths)?;
    for file in &files {
        let text = read_replay(file)?;
        if let Err(e) = replay_game(&mut report, &text, &specs, &heroes) {
            eprintln!("human_benchmark: {}: {e}", file.display());
        }
    }
    println!("== {} replays, bots: {}", files.len(), a.bots);
    println!("{}", report.agreement_table());
    let mut rows: Vec<(String, Behaviour)> = vec![
        ("human".to_string(), report.human),
        ("bots in those games".to_string(), report.others),
    ];
    for (spec, picks) in specs.iter().zip(&report.bots) {
        rows.push((format!("{} (same requests)", spec.label), *picks));
    }
    for spec in &specs {
        if a.play == 0 {
            break;
        }
        let mut own = Behaviour::default();
        for p in 0..a.play {
            let game = play_game(&spec.setup, a.first_seed + p, &spec.entrant, &spec.entrant)?;
            own.merge(&game.sides[0]);
            own.merge(&game.sides[1]);
        }
        rows.push((format!("{} (own games)", spec.label), own));
    }
    println!("{}", behaviour_table(&rows));
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("human_benchmark: {e}");
        std::process::exit(2);
    }
}
