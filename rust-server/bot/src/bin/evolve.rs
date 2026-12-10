//! `evolve`: styles of the rule of thumb that get better by selection.
//!
//! A population of styles (the four presets and sampled ones) plays generation after generation.
//! In every game each hero is dealt a style of the population at random, so a game can have one
//! style or six. A style's fitness is the share of its heroes' games that their team won (an
//! unfinished game is half). The better half survives; the other half is replaced by children of
//! two survivors (each knob from one of them, sometimes nudged within its range). Every generation
//! the fittest style (the champion) plays each preset alone on held-out seeds, seats swapped: that
//! is the measure, not the fitness. Options: `evolve --help`.
//!
//! **Memory.** Counters only: a game's result is added and dropped.

use goa2::data::heroes;
use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2::py::PyRandom;
use goa2_bot::Style;
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::league::{Bot, Entrant, GameResult, Setup, play_game, wilson};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_formats, parse_pool};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const HELP: &str = "\
evolve [options]

  --population N     styles per generation, the four presets first, the rest sampled (8)
  --generations N    generations (10)
  --games N          games per generation, every hero dealt a style at random (600)
  --eval-pairs N     held-out seeds per preset for the champion, each played twice (100)
  --eval-seed N      the first held-out seed (900000)
  --first-seed N     the first seed of generation 0; generation g starts at N + g * games (100000)
  --mutation F       a nudge's size, as a share of the knob's range (0.15)
  --seed N           the evolution's own draws: dealing and breeding (1)
  --format LIST      team sizes, NvN, comma separated; games and the measure cycle through them (3v3)
  --threads N        games at the same time (1)
  --max-rounds N     round cap (40)
  --pool A,B,...     the heroes the seeds draw from (the 32 official ones)
  --out DIR          writes gen-NN.json (population and fitness) and champion.json there
";

const PRESETS: [&str; 4] = ["brawler", "farmer", "pusher", "cautious"];
/// How often a child's knob is nudged.
const NUDGE_CHANCE: f64 = 0.3;

struct Args {
    population: usize,
    generations: usize,
    games: u64,
    eval_pairs: u64,
    eval_seed: u64,
    first_seed: u64,
    mutation: f64,
    seed: u64,
    sizes: Vec<usize>,
    threads: usize,
    max_rounds: u16,
    pool: String,
    out: Option<PathBuf>,
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, GenerateError> {
    value
        .parse()
        .map_err(|_| GenerateError::Option(format!("{flag}: {value:?} is not a valid number")))
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, GenerateError> {
    let mut a = Args {
        population: 8,
        generations: 10,
        games: 600,
        eval_pairs: 100,
        eval_seed: 900_000,
        first_seed: 100_000,
        mutation: 0.15,
        seed: 1,
        sizes: vec![3],
        threads: 1,
        max_rounds: 40,
        pool: PRODUCTION_POOL.into(),
        out: None,
    };
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(None);
        }
        let value = args
            .next()
            .ok_or_else(|| GenerateError::Option(format!("{arg} needs a value")))?;
        match arg.as_str() {
            "--population" => a.population = number(&arg, &value)?,
            "--generations" => a.generations = number(&arg, &value)?,
            "--games" => a.games = number(&arg, &value)?,
            "--eval-pairs" => a.eval_pairs = number(&arg, &value)?,
            "--eval-seed" => a.eval_seed = number(&arg, &value)?,
            "--first-seed" => a.first_seed = number(&arg, &value)?,
            "--mutation" => a.mutation = number(&arg, &value)?,
            "--seed" => a.seed = number(&arg, &value)?,
            "--format" => a.sizes = parse_formats(&value)?,
            "--threads" => a.threads = number(&arg, &value)?,
            "--max-rounds" => a.max_rounds = number(&arg, &value)?,
            "--pool" => a.pool = value,
            "--out" => a.out = Some(value.into()),
            other => return Err(GenerateError::Option(format!("unknown option: {other}"))),
        }
    }
    if a.population < 4 {
        return Err(GenerateError::Option(
            "--population needs at least 4".into(),
        ));
    }
    Ok(Some(a))
}

/// Runs `run` on every job, `threads` at a time; the results come back in the jobs' order, so a
/// run is the same whatever the threads.
fn parallel<J: Sync, R: Send>(jobs: &[J], threads: usize, run: impl Fn(&J) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let out = Mutex::new(Vec::with_capacity(jobs.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads.clamp(1, 64) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(at) else { break };
                    let result = run(job);
                    match out.lock() {
                        Ok(mut out) => out.push((at, result)),
                        Err(poisoned) => poisoned.into_inner().push((at, result)),
                    }
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap_or_else(|p| p.into_inner());
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, r)| r).collect()
}

/// One game, a panic turned into an error.
fn game(setup: &Setup, seed: u64, red: &Entrant, blue: &Entrant) -> Option<GameResult> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        play_game(setup, seed, red, blue)
    }))
    .unwrap_or_else(|_| Err(GenerateError::Game("panic".into())));
    result
        .map_err(|e| eprintln!("evolve: seed {seed} failed: {e}"))
        .ok()
}

/// One member of the population.
#[derive(Clone)]
struct Member {
    label: String,
    style: Style,
}

/// Plays one generation: every game deals each hero a member at random. Returns each member's
/// fitness (`None` if no hero was dealt it) and the failed games.
fn generation(a: &Args, setups: &[Setup], pop: &[Member], g: usize) -> (Vec<Option<f64>>, usize) {
    let seeds: Vec<u64> = (0..a.games)
        .map(|i| a.first_seed + g as u64 * a.games + i)
        .collect();
    let results = parallel(&seeds, a.threads, |&seed| {
        let setup = &setups[(seed % setups.len() as u64) as usize];
        let mut rng = PyRandom::from_int(u128::from(a.seed) << 64 | u128::from(seed));
        let dealt: Vec<usize> = (0..2 * setup.size)
            .map(|_| rng.randbelow(pop.len() as u32) as usize)
            .collect();
        let table = Entrant::dealt("table", dealt.iter().map(|&m| pop[m].style).collect());
        (setup.size, dealt, game(setup, seed, &table, &table))
    });
    let mut score = vec![0.0; pop.len()];
    let mut slots = vec![0u32; pop.len()];
    let mut failed = 0;
    for (size, dealt, result) in results {
        let Some(result) = result else {
            failed += 1;
            continue;
        };
        for (hero, &m) in dealt.iter().enumerate() {
            let team = if hero < size { Team::Red } else { Team::Blue };
            score[m] += match result.winner {
                Some(w) if w == team => 1.0,
                Some(_) => 0.0,
                None => 0.5,
            };
            slots[m] += 1;
        }
    }
    let fitness = score
        .iter()
        .zip(&slots)
        .map(|(&s, &n)| (n > 0).then(|| s / f64::from(n)))
        .collect();
    (fitness, failed)
}

/// The champion alone against each preset alone, on the held-out seeds, seats swapped: won, lost
/// and unfinished, from the champion's side, per preset.
fn measure(a: &Args, setups: &[Setup], champion: &Style) -> Vec<(u32, u32, u32)> {
    let me = Entrant::of("champion", *champion);
    let presets: Vec<Entrant> = PRESETS
        .iter()
        .filter_map(|p| Entrant::parse(p).ok())
        .collect();
    let mut jobs = Vec::new();
    for (p, _) in presets.iter().enumerate() {
        for setup in 0..setups.len() {
            for i in 0..a.eval_pairs {
                jobs.push((p, setup, a.eval_seed + i, true));
                jobs.push((p, setup, a.eval_seed + i, false));
            }
        }
    }
    let results = parallel(&jobs, a.threads, |&(p, s, seed, red)| {
        let (r, b) = if red {
            (&me, &presets[p])
        } else {
            (&presets[p], &me)
        };
        let mine = if red { Team::Red } else { Team::Blue };
        game(&setups[s], seed, r, b).map(|g| g.winner.map(|w| w == mine))
    });
    let mut tally = vec![(0, 0, 0); presets.len()];
    for (&(p, ..), result) in jobs.iter().zip(results) {
        match result {
            Some(Some(true)) => tally[p].0 += 1,
            Some(Some(false)) => tally[p].1 += 1,
            Some(None) => tally[p].2 += 1,
            None => {}
        }
    }
    tally
}

/// The next population: the better half stays, children of two survivors fill the rest.
fn breed(a: &Args, pop: &[Member], order: &[usize], g: usize) -> Vec<Member> {
    let keep = pop.len() / 2;
    let survivors: Vec<Member> = order[..keep].iter().map(|&m| pop[m].clone()).collect();
    let mut rng = PyRandom::from_int(u128::from(a.seed) << 64 | (0xB4EED << 16) | g as u128);
    let mut next = survivors.clone();
    while next.len() < pop.len() {
        let x = survivors[rng.randbelow(keep as u32) as usize]
            .style
            .values();
        let y = survivors[rng.randbelow(keep as u32) as usize]
            .style
            .values();
        let values: Vec<f64> = Style::KNOBS
            .iter()
            .enumerate()
            .map(|(k, &(_, _, lo, hi))| {
                let mut v = if rng.random() < 0.5 { x[k] } else { y[k] };
                if rng.random() < NUDGE_CHANCE {
                    v += (2.0 * rng.random() - 1.0) * a.mutation * (hi - lo);
                }
                v.clamp(lo, hi)
            })
            .collect();
        if let Some(style) = Style::from_values(&values) {
            let label = format!("g{}-{}", g + 1, next.len());
            next.push(Member { label, style });
        }
    }
    next
}

/// The knobs where `style` differs from the default.
fn differences(style: &Style) -> String {
    let base = Style::default().values();
    Style::KNOBS
        .iter()
        .zip(style.values())
        .zip(base)
        .filter(|((_, v), b)| (v - b).abs() > 1e-9)
        .map(|((k, v), b)| format!("{} {b:.2}->{v:.2}", k.0))
        .collect::<Vec<_>>()
        .join(", ")
}

fn write(a: &Args, name: &str, json: &serde_json::Value) -> Result<(), GenerateError> {
    let Some(dir) = &a.out else { return Ok(()) };
    let fail = |e: std::io::Error| GenerateError::Option(format!("--out {}: {e}", dir.display()));
    std::fs::create_dir_all(dir).map_err(fail)?;
    let text = serde_json::to_string_pretty(json).unwrap_or_default();
    std::fs::write(dir.join(name), text + "\n").map_err(fail)
}

fn real_main() -> Result<(), GenerateError> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let heroes = heroes().map_err(|e| GenerateError::Setup(e.to_string()))?;
    let pool = parse_pool(&a.pool);
    let setups: Vec<Setup> = a
        .sizes
        .iter()
        .map(|&size| Setup {
            bot: Bot::Thumb,
            size,
            pool: pool.clone(),
            heroes: heroes.clone(),
            map: "forgotten_island".into(),
            game_type: GameType::Long,
            iterations: 9,
            max_rounds: a.max_rounds,
            max_steps: 50_000,
            net: None,
        })
        .collect();
    let mut rng = PyRandom::from_int(u128::from(a.seed) << 64 | 0x5EED);
    let mut pop: Vec<Member> = PRESETS
        .iter()
        .filter_map(|&p| {
            Style::preset(p).map(|style| Member {
                label: p.into(),
                style,
            })
        })
        .collect();
    while pop.len() < a.population {
        let label = format!("sampled-{}", pop.len());
        pop.push(Member {
            label,
            style: Style::sampled(&mut rng),
        });
    }
    println!(
        "evolve: population {}, {} games per generation, {} held-out seeds per preset, format {:?}",
        a.population, a.games, a.eval_pairs, a.sizes
    );
    for g in 0..a.generations {
        let started = Instant::now();
        let (fitness, failed) = generation(&a, &setups, &pop, g);
        let mut order: Vec<usize> = (0..pop.len()).collect();
        let fit = |m: usize| fitness[m].unwrap_or(0.0);
        order.sort_by(|&x, &y| fit(y).total_cmp(&fit(x)).then(x.cmp(&y)));
        let champion = &pop[order[0]];
        let tally = measure(&a, &setups, &champion.style);
        let rates: Vec<String> = PRESETS
            .iter()
            .zip(&tally)
            .map(|(p, &(w, l, u))| {
                let (lo, hi) = wilson(w as usize, (w + l) as usize);
                let rate = f64::from(w) / f64::from((w + l).max(1));
                let open = if u > 0 {
                    format!(" +{u} open")
                } else {
                    String::new()
                };
                format!(
                    "{p} {:.0}% [{:.0}-{:.0}]{open}",
                    100.0 * rate,
                    100.0 * lo,
                    100.0 * hi
                )
            })
            .collect();
        let worst = tally
            .iter()
            .map(|&(w, l, _)| f64::from(w) / f64::from((w + l).max(1)))
            .fold(1.0, f64::min);
        let ranked: Vec<String> = order
            .iter()
            .map(|&m| format!("{} {:.3}", pop[m].label, fit(m)))
            .collect();
        println!(
            "gen {g:2}: champion {} | vs {} | worst {:.0}% | fitness {} | {failed} failed | {:.1} min",
            champion.label,
            rates.join(", "),
            100.0 * worst,
            ranked.join(", "),
            started.elapsed().as_secs_f64() / 60.0
        );
        let members: Vec<serde_json::Value> = order
            .iter()
            .map(|&m| {
                serde_json::json!({
                    "label": pop[m].label,
                    "fitness": fitness[m],
                    "style": pop[m].style.to_json(),
                })
            })
            .collect();
        write(
            &a,
            &format!("gen-{g:02}.json"),
            &serde_json::json!({
                "generation": g,
                "champion_vs_presets": PRESETS.iter().zip(&tally).map(|(p, &(w, l, u))| {
                    serde_json::json!({"preset": p, "won": w, "lost": l, "unfinished": u})
                }).collect::<Vec<_>>(),
                "members": members,
            }),
        )?;
        write(&a, "champion.json", &champion.style.to_json())?;
        if g + 1 == a.generations {
            println!(
                "champion {}: {}",
                champion.label,
                differences(&champion.style)
            );
        } else {
            pop = breed(&a, &pop, &order, g);
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("evolve: {e}");
        std::process::exit(2);
    }
}
