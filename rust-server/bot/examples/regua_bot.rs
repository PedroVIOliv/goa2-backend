//! Bot benchmark (B2 and B3): games per second on one core and the memory peak.
//!
//! Plays the games of the random bot from `tests/fixtures/bot/aleatorio.jsonl.gz` or, with
//! `--regra`, those of the rule of thumb from `regra-de-bolso.jsonl.gz` (the same ones that
//! `tools/conferencia/bot/regua.py` plays in Python, with the same seeds), through the whole path:
//! creates the game from the seed, plays to the end (or the recorded round cutoff) with the agent and
//! stores the list of moves. Before measuring, it checks (outside the timing) that each game's list of
//! moves is Python's (in the rule of thumb, without the rehearsal scores that the generator attaches to the
//! upgrade move).
//!
//! Usage (from the repo root; official measurement on one core):
//!   cargo build --release -p goa2-bot --example regua_bot
//!   taskset -c 5 target/release/examples/regua_bot [--regra] [--secs 10] [--sem-lances]
//!
//! `--sem-lances` plays without storing the list of moves (the `()` observer), to see how much it costs.
//! `--fork-offers` measures with the offers of the fork's filter (a skill with something to choose is
//! offered even if it changes nothing, `Game::idle_skills_hidden` off): the games are Python's, so the
//! rate compares with the older builds game for game. The check before measuring always plays them that
//! way, since Python's moves are the fork's; without the flag the measured games are today's bot's.
//! `--sem-conferir` neither reads nor checks Python's moves before measuring (the check keeps
//! a few MB of JSON): it is the memory measurement of the game alone.
//! The output brings the rates (wall and cpu time), the mean time per game of each table size,
//! how much of the time is game creation, and the resident memory peak (`VmHWM`, Linux
//! only) with what the process already occupied before the first game.

use goa2::data::HeroDef;
use goa2::domain::state::{Game, GameType, State};
use goa2_bot::moves::moves_json;
use goa2_bot::{Config, Limits, MoveLog, Outcome, RandomBot, Style, Thumb, play};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant};

struct Table {
    name: String,
    size: usize,
    map: String,
    red: Vec<String>,
    blue: Vec<String>,
    game_type: GameType,
    seed: u64,
    max_rounds: u16,
    /// The game's folder in `train/`, where Python's moves come from for the check.
    dir: String,
}

/// What `one` returns: the result, how many moves (or loop turns, with no list), the creation time and,
/// if asked, the whole game for the check.
struct Played {
    outcome: Outcome,
    moves: usize,
    created: Duration,
    kept: Option<(Game, State, MoveLog)>,
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str()
        .unwrap_or_else(|| panic!("field `{k}` missing"))
}

fn names(v: &Value, k: &str) -> Vec<String> {
    v[k].as_array()
        .unwrap_or_else(|| panic!("field `{k}` missing"))
        .iter()
        .map(|n| n.as_str().expect("name").to_string())
        .collect()
}

fn tables(root: &Path, file: &str) -> Vec<Table> {
    let file = std::fs::File::open(root.join(file)).expect("games file");
    let mut out = Vec::new();
    for line in BufReader::new(flate2::read::GzDecoder::new(file))
        .lines()
        .skip(1)
    {
        let rec: Value = serde_json::from_str(&line.expect("row")).expect("JSON");
        let red = names(&rec, "red");
        out.push(Table {
            name: text(&rec, "name").to_string(),
            size: red.len(),
            map: text(&rec, "map").to_string(),
            red,
            blue: names(&rec, "blue"),
            game_type: match text(&rec, "game_type") {
                "QUICK" => GameType::Quick,
                _ => GameType::Long,
            },
            seed: rec["world_seed"].as_u64().expect("seed"),
            max_rounds: rec["max_rounds"].as_u64().expect("rounds") as u16,
            dir: text(&rec, "dir").to_string(),
        });
    }
    out
}

/// Creates and plays a game (`thumb`: the production rule of thumb; otherwise, the random bot).
fn one(heroes: &[HeroDef], t: &Table, keep: bool, thumb: bool, fork: bool) -> Played {
    let started = Instant::now();
    let red: Vec<&str> = t.red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = t.blue.iter().map(String::as_str).collect();
    let (mut game, mut st) =
        goa2_bot::create(heroes, &t.map, &red, &blue, t.game_type, t.seed).expect("creation");
    game.idle_skills_hidden = !fork;
    let created = started.elapsed();
    let limits = Limits {
        max_rounds: Some(t.max_rounds),
        ..Limits::default()
    };
    let mut bot: Box<dyn goa2_bot::Agent> = if thumb {
        // The recorded games are Python's rule of thumb: the legacy style.
        Box::new(Thumb::new(&game, t.seed, Config::production()).with_style(Style::legacy()))
    } else {
        Box::new(RandomBot::for_game(&game, t.seed))
    };
    let bot = bot.as_mut();
    if keep {
        let mut log = MoveLog::default();
        let outcome = play(&game, &mut st, bot, limits, &mut log).expect("the game ends");
        Played {
            outcome,
            moves: log.0.len(),
            created,
            kept: Some((game, st, log)),
        }
    } else {
        let outcome = play(&game, &mut st, bot, limits, &mut ()).expect("the game ends");
        // Without the list, the number of moves is that of the loop turns minus the advances without a decision: here
        // only the rate of games and rounds matters, so the loop turns go.
        Played {
            outcome,
            moves: outcome.steps as usize,
            created,
            kept: None,
        }
    }
}

/// This thread's cpu time, from `/proc/thread-self/stat` (10 ms resolution). Outside Linux, `None`.
fn cpu_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
    let fields: Vec<&str> = stat
        .get(stat.rfind(')')? + 2..)?
        .split_whitespace()
        .collect();
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    Some(Duration::from_millis(ticks * 10))
}

/// `(VmHWM, VmRSS)` in KB, from `/proc/self/status` (Linux only).
fn memory_kb() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = |key: &str| -> Option<u64> {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    Some((kb("VmHWM:")?, kb("VmRSS:")?))
}

fn main() {
    let mut secs = 10.0f64;
    let (mut keep, mut check, mut thumb, mut fork) = (true, true, false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--secs" => secs = args.next().and_then(|s| s.parse().ok()).expect("--secs N"),
            "--sem-lances" => keep = false,
            "--sem-conferir" => check = false,
            "--regra" => thumb = true,
            "--fork-offers" => fork = true,
            other => panic!("unknown option: {other}"),
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/bot");
    let tables = tables(
        &root,
        if thumb {
            "regra-de-bolso.jsonl.gz"
        } else {
            "aleatorio.jsonl.gz"
        },
    );
    let heroes = goa2::data::heroes().expect("heroes");

    // Before measuring: each game's list of moves is Python's.
    for t in tables.iter().filter(|_| check) {
        let (game, st, log) = one(&heroes, t, true, thumb, true).kept.expect("moves");
        let theirs = std::fs::read_to_string(root.join("train").join(&t.dir).join("meta.json"))
            .expect("meta.json");
        let mut theirs: Value = serde_json::from_str(&theirs).expect("meta.json");
        // The generator attaches the rehearsal scores to the upgrade move (a fifth element): it is not part
        // of the move, it is the training target, and the `free` test checks it separately.
        for mv in theirs["moves"].as_array_mut().expect("moves") {
            mv.as_array_mut().expect("move").truncate(4);
        }
        assert_eq!(
            moves_json(&game, &st, &log.0),
            theirs["moves"],
            "{}: moves differ from Python's",
            t.name
        );
    }
    let baseline = memory_kb();

    let (wall, cpu) = (Instant::now(), cpu_time());
    let (mut games, mut rounds, mut moves) = (0u64, 0u64, 0u64);
    let mut created = Duration::ZERO;
    let mut by_size = [(0u64, Duration::ZERO); 4];
    let budget = Duration::from_secs_f64(secs);
    let mut passes = 0;
    while wall.elapsed() < budget {
        for t in &tables {
            let started = Instant::now();
            let played = one(&heroes, t, keep, thumb, fork);
            std::hint::black_box(&played.kept);
            let spent = started.elapsed();
            created += played.created;
            games += 1;
            rounds += u64::from(played.outcome.rounds);
            moves += played.moves as u64;
            let slot = &mut by_size[t.size.min(3)];
            slot.0 += 1;
            slot.1 += spent;
        }
        passes += 1;
    }
    let (wall, cpu) = (wall.elapsed(), cpu_time().zip(cpu).map(|(b, a)| b - a));
    let per = |n: u64, d: Duration| n as f64 / d.as_secs_f64();
    println!(
        "{passes} passes of {} games, {games} games in {:.2} s, moves stored: {keep}",
        tables.len(),
        wall.as_secs_f64()
    );
    println!(
        "wall clock: {:.1} games/s, {:.0} rounds/s, {:.0} {}/s",
        per(games, wall),
        per(rounds, wall),
        per(moves, wall),
        if keep { "moves" } else { "loop turns" }
    );
    if let Some(cpu) = cpu {
        println!(
            "cpu time ({:.0}% of the cpu): {:.1} games/s, {:.0} rounds/s",
            100.0 * cpu.as_secs_f64() / wall.as_secs_f64(),
            per(games, cpu),
            per(rounds, cpu)
        );
    }
    println!(
        "game creation: {:.1}% of the time ({:.2} ms per game)",
        100.0 * created.as_secs_f64() / wall.as_secs_f64(),
        1000.0 * created.as_secs_f64() / games as f64
    );
    for (size, (n, d)) in by_size.iter().enumerate().skip(1) {
        if *n > 0 {
            println!(
                "{size}v{size}: {:.2} ms per game ({n} games)",
                1000.0 * d.as_secs_f64() / *n as f64
            );
        }
    }
    if let (Some((hwm, rss)), Some((base_hwm, base_rss))) = (memory_kb(), baseline) {
        println!(
            "memory: peak (VmHWM) {:.1} MB, at the end {:.1} MB; before measuring {:.1} MB (peak {:.1} MB)",
            hwm as f64 / 1024.0,
            rss as f64 / 1024.0,
            base_rss as f64 / 1024.0,
            base_hwm as f64 / 1024.0
        );
    }
}
