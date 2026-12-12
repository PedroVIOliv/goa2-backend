//! `evolve`: styles of the rule of thumb that get better by selection.
//!
//! A population of styles (the four presets and sampled ones) plays generation after generation.
//! In every game each hero is dealt a style of the population at random, so a game can have one
//! style or six. A style's fitness is the share of its heroes' games that their team won (an
//! unfinished game is half), over every generation it lived through: a survivor keeps its count,
//! so its fitness sharpens with age, and a child starts from nothing. The better half survives; the other half is replaced by children of
//! two survivors (each knob from one of them, sometimes nudged within its range). Every generation
//! the fittest style (the champion) plays each preset alone on held-out seeds, seats swapped: that
//! is the measure, not the fitness. Options: `evolve --help`.
//!
//! **Paired fitness** (`--fitness paired`). The teammates' styles add noise to a hero's result, so
//! per seed one hero is picked (one whose style is not the reference already), the table is played
//! as dealt (game A) and again with that hero playing the reference style (game B), and the style
//! gets `(A - B + 1) / 2`, where A and B are 1 for a win, 0.5 for no winner and 0 for a loss, from
//! that hero's team. The same number of games as `team`, half of them as pairs.
//!
//! **Exploiters** (`--exploiters K`). A second population whose only fitness is its win rate against
//! the current champion (a team of one exploiter against a team of the champion, seats swapped),
//! bred the same way. The best one found so far also plays the champion on the held-out seeds.
//!
//! **Noise check** (`--noise-check`). The population of generation 0 is evaluated twice, on two
//! disjoint ranges of seeds, with each fitness; the Spearman rank correlation between the two
//! evaluations says which fitness is less noisy.
//!
//! **Memory.** Counters only: a game's result is added and dropped.

use goa2::data::heroes;
use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2::py::PyRandom;
use goa2_bot::Style;
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::league::{Bot, Entrant, Setup, play_game, wilson};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_formats, parse_pool};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

const HELP: &str = "\
evolve [options]

  --population N     styles per generation, the four presets first, the rest sampled (8)
  --generations N    generations (10)
  --games N          games per generation (600): every hero dealt a style at random; with
                     --fitness paired, N / 2 pairs of games
  --fitness MODE     team: a style's fitness is its heroes' share of wins (default); paired: one
                     hero per seed plays the dealt table and then the reference in its place
  --reference STYLE  the style the swapped hero plays in a paired game: a preset, sampled:K or
                     file:PATH (brawler)
  --exploiters K     a second population of K styles (0 or at least 2) whose only fitness is its
                     win rate against the champion (0)
  --exploiter-games N  games per generation of the exploiters against the champion (as --games)
  --noise-check      does not evolve: evaluates the population of generation 0 twice on disjoint
                     seeds with each fitness and prints the Spearman rank correlation
  --eval-pairs N     held-out seeds per opponent for the champion, each played twice (100)
  --eval-seed N      the first held-out seed (900000)
  --first-seed N     the first seed of generation 0; generation g starts at N + g * games (100000)
  --mutation F       a nudge's size, as a share of the knob's range (0.15)
  --seed N           the evolution's own draws: dealing and breeding (1)
  --format LIST      team sizes, NvN, comma separated; games and the measure cycle through them (3v3)
  --threads N        games at the same time (1)
  --max-rounds N     round cap (40)
  --pool A,B,...     the heroes the seeds draw from (the 32 official ones)
  --out DIR          writes gen-NN.json (population and fitness), champion.json and, with
                     exploiters, exploiter.json there; with --noise-check, noise-check.json
";

const PRESETS: [&str; 4] = ["brawler", "farmer", "pusher", "cautious"];
/// How often a child's knob is nudged.
const NUDGE_CHANCE: f64 = 0.3;
/// The exploiters' seeds start this far above the generation's own, so the champion is not tried
/// on the games it was picked on.
const EXPLOIT_SEEDS: u64 = 1_000_000_000;
/// Salts of the generators that breed the two populations and sample the exploiters.
const BREED_SALT: u128 = 0xB4EED;
const EXPLOIT_BREED_SALT: u128 = 0xE8B10;
const EXPLOIT_START_SALT: u128 = 0xE8B1_05EED;

/// What a style's fitness counts.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Fitness {
    Team,
    Paired,
}

impl Fitness {
    fn name(self) -> &'static str {
        match self {
            Fitness::Team => "team",
            Fitness::Paired => "paired",
        }
    }
}

struct Args {
    population: usize,
    generations: usize,
    games: u64,
    fitness: Fitness,
    reference_name: String,
    reference: Style,
    exploiters: usize,
    exploiter_games: Option<u64>,
    noise_check: bool,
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

impl Args {
    /// What one evaluation plays under `fitness`: `games` games, or half as many pairs of games.
    fn units(&self, fitness: Fitness) -> u64 {
        match fitness {
            Fitness::Team => self.games,
            Fitness::Paired => self.games / 2,
        }
    }

    fn exploiter_games(&self) -> u64 {
        self.exploiter_games.unwrap_or(self.games)
    }
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, GenerateError> {
    value
        .parse()
        .map_err(|_| GenerateError::Option(format!("{flag}: {value:?} is not a valid number")))
}

/// The one style an entrant text names (`mixed` has none).
fn reference_style(text: &str) -> Result<Style, GenerateError> {
    Entrant::parse(text)?.fixed().copied().ok_or_else(|| {
        GenerateError::Option(format!("--reference: {text:?} is not one fixed style"))
    })
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Args>, GenerateError> {
    let mut a = Args {
        population: 8,
        generations: 10,
        games: 600,
        fitness: Fitness::Team,
        reference_name: "brawler".into(),
        reference: Style::default(),
        exploiters: 0,
        exploiter_games: None,
        noise_check: false,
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
        if arg == "--noise-check" {
            a.noise_check = true;
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| GenerateError::Option(format!("{arg} needs a value")))?;
        match arg.as_str() {
            "--population" => a.population = number(&arg, &value)?,
            "--generations" => a.generations = number(&arg, &value)?,
            "--games" => a.games = number(&arg, &value)?,
            "--fitness" => {
                a.fitness = match value.as_str() {
                    "team" => Fitness::Team,
                    "paired" => Fitness::Paired,
                    other => {
                        return Err(GenerateError::Option(format!(
                            "--fitness: {other:?} (team or paired)"
                        )));
                    }
                }
            }
            "--reference" => {
                a.reference = reference_style(&value)?;
                a.reference_name = value;
            }
            "--exploiters" => a.exploiters = number(&arg, &value)?,
            "--exploiter-games" => a.exploiter_games = Some(number(&arg, &value)?),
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
    if a.exploiters == 1 {
        return Err(GenerateError::Option(
            "--exploiters needs 0 or at least 2 (one cannot breed)".into(),
        ));
    }
    if a.games < 2 {
        return Err(GenerateError::Option("--games needs at least 2".into()));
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

/// One game's winner (`Some(None)`: no winner), a panic turned into an error and a failure into
/// `None`.
fn game(setup: &Setup, seed: u64, red: &Entrant, blue: &Entrant) -> Option<Option<Team>> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        play_game(setup, seed, red, blue)
    }))
    .unwrap_or_else(|_| Err(GenerateError::Game("panic".into())));
    result
        .map_err(|e| eprintln!("evolve: seed {seed} failed: {e}"))
        .ok()
        .map(|g| g.winner)
}

/// 1 for a win, 0.5 for no winner, 0 for a loss, from `team`'s side.
fn share(winner: Option<Team>, team: Team) -> f64 {
    match winner {
        Some(w) if w == team => 1.0,
        Some(_) => 0.0,
        None => 0.5,
    }
}

/// The paired sample of a style: its hero's result in the dealt game (`with`) and in the same game
/// with the reference in its place (`without`), as `(with - without + 1) / 2`, from 0 to 1.
fn paired_sample(with: f64, without: f64) -> f64 {
    (with - without + 1.0) / 2.0
}

/// One member of the population.
#[derive(Clone)]
struct Member {
    label: String,
    style: Style,
    /// What it earned (a game won by its heroes, an unfinished game half; a paired sample; a game
    /// won against the champion) and how many times, over every generation it lived through.
    score: f64,
    slots: u32,
}

impl Member {
    fn new(label: String, style: Style) -> Member {
        Member {
            label,
            style,
            score: 0.0,
            slots: 0,
        }
    }

    /// `None` before anything was counted for it.
    fn fitness(&self) -> Option<f64> {
        (self.slots > 0).then(|| self.score / f64::from(self.slots))
    }
}

/// A member's fitness under the run's mode. In a paired run a member that plays the reference style
/// is never the one swapped, and swapping it would change nothing: its sample is 0.5 by definition.
fn fitness_of(a: &Args, m: &Member) -> Option<f64> {
    if a.fitness == Fitness::Paired && m.style == a.reference {
        return Some(0.5);
    }
    m.fitness()
}

/// The members from the fittest to the weakest; a tie goes to the lower index.
fn ranking(pop: &[Member], fit: impl Fn(&Member) -> f64) -> Vec<usize> {
    let mut order: Vec<usize> = (0..pop.len()).collect();
    order.sort_by(|&x, &y| fit(&pop[y]).total_cmp(&fit(&pop[x])).then(x.cmp(&y)));
    order
}

/// The members dealt to the heroes of the game of `seed` (red first), and the generator that dealt
/// them: the paired fitness goes on drawing from it.
fn deal(evolution_seed: u64, seed: u64, heroes: usize, members: usize) -> (Vec<usize>, PyRandom) {
    let mut rng = PyRandom::from_int(u128::from(evolution_seed) << 64 | u128::from(seed));
    let dealt = (0..heroes)
        .map(|_| rng.randbelow(members as u32) as usize)
        .collect();
    (dealt, rng)
}

/// The hero a paired sample swaps: drawn among the heroes that do not play the reference already
/// (swapping those changes nothing), or among all of them if every one does. One draw either way.
fn pick_hero(rng: &mut PyRandom, table: &[Style], reference: &Style) -> usize {
    let free: Vec<usize> = (0..table.len())
        .filter(|&h| table[h] != *reference)
        .collect();
    if free.is_empty() {
        rng.randbelow(table.len() as u32) as usize
    } else {
        free[rng.randbelow(free.len() as u32) as usize]
    }
}

/// What one unit of an evaluation gives: the `(member, sample)` pairs and the games that failed
/// (a unit with a failed game gives no sample).
struct Unit {
    samples: Vec<(usize, f64)>,
    failed: usize,
}

/// One unit of an evaluation, the game (or pair of games) of `seed` with the members dealt from it.
fn unit(a: &Args, setups: &[Setup], styles: &[Style], fitness: Fitness, seed: u64) -> Unit {
    let none = |failed| Unit {
        samples: Vec::new(),
        failed,
    };
    let setup = &setups[(seed % setups.len() as u64) as usize];
    let (dealt, mut rng) = deal(a.seed, seed, 2 * setup.size, styles.len());
    let table: Vec<Style> = dealt.iter().map(|&m| styles[m]).collect();
    let team_of = |hero: usize| {
        if hero < setup.size {
            Team::Red
        } else {
            Team::Blue
        }
    };
    let played = Entrant::dealt("table", table.clone());
    let Some(winner) = game(setup, seed, &played, &played) else {
        return none(1);
    };
    match fitness {
        Fitness::Team => Unit {
            samples: dealt
                .iter()
                .enumerate()
                .map(|(hero, &m)| (m, share(winner, team_of(hero))))
                .collect(),
            failed: 0,
        },
        Fitness::Paired => {
            let hero = pick_hero(&mut rng, &table, &a.reference);
            let mut swapped = table;
            swapped[hero] = a.reference;
            let swapped = Entrant::dealt("swapped", swapped);
            let Some(without) = game(setup, seed, &swapped, &swapped) else {
                return none(1);
            };
            let team = team_of(hero);
            Unit {
                samples: vec![(
                    dealt[hero],
                    paired_sample(share(winner, team), share(without, team)),
                )],
                failed: 0,
            }
        }
    }
}

/// What an evaluation counted: per member the samples' sum and how many there are.
#[derive(Clone, Debug, PartialEq)]
struct Tally {
    score: Vec<f64>,
    slots: Vec<u32>,
    failed: usize,
}

/// `units` units from seed `first` on, every one with the members dealt from its seed.
fn evaluate(
    a: &Args,
    setups: &[Setup],
    styles: &[Style],
    fitness: Fitness,
    first: u64,
    units: u64,
) -> Tally {
    let seeds: Vec<u64> = (first..first + units).collect();
    let units = parallel(&seeds, a.threads, |&seed| {
        unit(a, setups, styles, fitness, seed)
    });
    let mut tally = Tally {
        score: vec![0.0; styles.len()],
        slots: vec![0; styles.len()],
        failed: 0,
    };
    for u in units {
        tally.failed += u.failed;
        for (m, sample) in u.samples {
            tally.score[m] += sample;
            tally.slots[m] += 1;
        }
    }
    tally
}

fn styles_of(pop: &[Member]) -> Vec<Style> {
    pop.iter().map(|m| m.style).collect()
}

/// Plays one generation: every game deals each hero a member at random, and each member's count
/// grows. Returns the failed games.
fn generation(a: &Args, setups: &[Setup], pop: &mut [Member], g: usize) -> usize {
    let first = a.first_seed + g as u64 * a.games;
    let tally = evaluate(
        a,
        setups,
        &styles_of(pop),
        a.fitness,
        first,
        a.units(a.fitness),
    );
    for (m, member) in pop.iter_mut().enumerate() {
        member.score += tally.score[m];
        member.slots += tally.slots[m];
    }
    tally.failed
}

/// The best exploiter found so far and how it did against the champion of its generation.
#[derive(Clone)]
struct Best {
    label: String,
    style: Style,
    generation: usize,
    rate: f64,
    games: u32,
}

/// The second population: styles that only try to beat the champion.
struct Exploiters {
    pop: Vec<Member>,
    best: Option<Best>,
}

impl Exploiters {
    fn new(a: &Args) -> Exploiters {
        let mut rng = PyRandom::from_int(u128::from(a.seed) << 64 | EXPLOIT_START_SALT);
        let pop = (0..a.exploiters)
            .map(|i| Member::new(format!("x0-{i}"), Style::sampled(&mut rng)))
            .collect();
        Exploiters { pop, best: None }
    }

    /// Plays every exploiter alone against the champion alone, seats swapped. The counts start from
    /// nothing every generation, because the champion changes. Returns the failed games and the
    /// members from the best to the worst; the best of the run so far is kept.
    fn play(
        &mut self,
        a: &Args,
        setups: &[Setup],
        champion: &Style,
        g: usize,
    ) -> (usize, Vec<usize>) {
        for m in &mut self.pop {
            m.score = 0.0;
            m.slots = 0;
        }
        let k = self.pop.len();
        let champion = Entrant::of("champion", *champion);
        let entrants: Vec<Entrant> = self
            .pop
            .iter()
            .map(|m| Entrant::of(&m.label, m.style))
            .collect();
        let pairs = a.exploiter_games() / 2;
        let first = a.first_seed + EXPLOIT_SEEDS + g as u64 * pairs;
        // Seed `j` goes to exploiter `j % k` and to format `(j / k) % formats`, so that every
        // exploiter plays every format, whatever `k` and the number of formats share.
        let jobs: Vec<(usize, &Setup, u64)> = (0..pairs)
            .map(|j| {
                let setup = &setups[((j / k as u64) % setups.len() as u64) as usize];
                ((j % k as u64) as usize, setup, first + j)
            })
            .collect();
        let results = parallel(&jobs, a.threads, |&(e, setup, seed)| {
            let red = game(setup, seed, &entrants[e], &champion).map(|w| share(w, Team::Red));
            let blue = game(setup, seed, &champion, &entrants[e]).map(|w| share(w, Team::Blue));
            (e, [red, blue])
        });
        let mut failed = 0;
        for (e, games) in results {
            for result in games {
                match result {
                    Some(s) => {
                        self.pop[e].score += s;
                        self.pop[e].slots += 1;
                    }
                    None => failed += 1,
                }
            }
        }
        let order = ranking(&self.pop, |m| m.fitness().unwrap_or(0.0));
        let top = &self.pop[order[0]];
        if let Some(rate) = top.fitness()
            && self.best.as_ref().is_none_or(|b| rate > b.rate)
        {
            self.best = Some(Best {
                label: top.label.clone(),
                style: top.style,
                generation: g,
                rate,
                games: top.slots,
            });
        }
        (failed, order)
    }
}

/// The champion alone against each preset alone, and against the best exploiter if there is one,
/// on the held-out seeds, seats swapped: won, lost and unfinished, from the champion's side, per
/// opponent (the presets first).
fn measure(
    a: &Args,
    setups: &[Setup],
    champion: &Style,
    exploiter: Option<&Style>,
) -> Vec<(u32, u32, u32)> {
    let me = Entrant::of("champion", *champion);
    let opponents: Vec<Entrant> = PRESETS
        .iter()
        .filter_map(|p| Style::preset(p).map(|style| Entrant::of(p, style)))
        .chain(exploiter.map(|style| Entrant::of("exploiter", *style)))
        .collect();
    let mut jobs = Vec::new();
    for (p, _) in opponents.iter().enumerate() {
        for setup in 0..setups.len() {
            for i in 0..a.eval_pairs {
                jobs.push((p, setup, a.eval_seed + i, true));
                jobs.push((p, setup, a.eval_seed + i, false));
            }
        }
    }
    let results = parallel(&jobs, a.threads, |&(p, s, seed, red)| {
        let (r, b) = if red {
            (&me, &opponents[p])
        } else {
            (&opponents[p], &me)
        };
        let mine = if red { Team::Red } else { Team::Blue };
        game(&setups[s], seed, r, b).map(|w| w.map(|w| w == mine))
    });
    let mut tally = vec![(0, 0, 0); opponents.len()];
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

/// The next population: the better half stays, children of two survivors fill the rest, named
/// `{prefix}{g + 1}-{n}`. `salt` tells apart the generators of the two populations.
fn breed(
    a: &Args,
    pop: &[Member],
    order: &[usize],
    g: usize,
    (salt, prefix): (u128, &str),
) -> Vec<Member> {
    let keep = (pop.len() / 2).max(1);
    let survivors: Vec<Member> = order[..keep].iter().map(|&m| pop[m].clone()).collect();
    let mut rng = PyRandom::from_int(u128::from(a.seed) << 64 | (salt << 16) | g as u128);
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
            let label = format!("{prefix}{}-{}", g + 1, next.len());
            next.push(Member::new(label, style));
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

/// The ranks of `values` from 1, a tie sharing the mean of its places.
fn ranks(values: &[f64]) -> Vec<f64> {
    let mut order: Vec<usize> = (0..values.len()).collect();
    order.sort_by(|&x, &y| values[x].total_cmp(&values[y]));
    let mut ranks = vec![0.0; values.len()];
    let mut i = 0;
    while i < order.len() {
        let mut j = i;
        while j + 1 < order.len() && values[order[j + 1]] == values[order[i]] {
            j += 1;
        }
        for &k in &order[i..=j] {
            ranks[k] = (i + j) as f64 / 2.0 + 1.0;
        }
        i = j + 1;
    }
    ranks
}

/// The Spearman rank correlation of two series (the Pearson of their ranks); `None` for fewer than
/// two points or a series that is all ties.
fn spearman(x: &[f64], y: &[f64]) -> Option<f64> {
    if x.len() != y.len() || x.len() < 2 {
        return None;
    }
    let (rx, ry) = (ranks(x), ranks(y));
    let n = rx.len() as f64;
    let (mx, my) = (rx.iter().sum::<f64>() / n, ry.iter().sum::<f64>() / n);
    let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
    for (a, b) in rx.iter().zip(&ry) {
        xy += (a - mx) * (b - my);
        xx += (a - mx) * (a - mx);
        yy += (b - my) * (b - my);
    }
    let both = (xx * yy).sqrt();
    (both > 0.0).then(|| xy / both)
}

/// One fitness in the noise check: the population evaluated twice.
struct Noise {
    fitness: Fitness,
    /// Each member's fitness in the two evaluations; `None` where it was never counted.
    evaluations: [Vec<Option<f64>>; 2],
    /// The Spearman correlation between them, over the members that do not play the reference
    /// (in a paired run those are never swapped, so every fitness is compared on the same members).
    rho: Option<f64>,
    compared: usize,
    failed: usize,
}

/// The same population evaluated twice with `fitness`, on two disjoint ranges of `games` seeds
/// each, at the same number of games.
fn noise(a: &Args, setups: &[Setup], styles: &[Style], fitness: Fitness) -> Noise {
    let mut failed = 0;
    let evaluations = [0, 1].map(|k| {
        let first = a.first_seed + k * a.games;
        let tally = evaluate(a, setups, styles, fitness, first, a.units(fitness));
        failed += tally.failed;
        (0..styles.len())
            .map(|m| (tally.slots[m] > 0).then(|| tally.score[m] / f64::from(tally.slots[m])))
            .collect::<Vec<_>>()
    });
    let (x, y): (Vec<f64>, Vec<f64>) = (0..styles.len())
        .filter(|&m| styles[m] != a.reference)
        .filter_map(|m| Some((evaluations[0][m]?, evaluations[1][m]?)))
        .unzip();
    Noise {
        fitness,
        rho: spearman(&x, &y),
        compared: x.len(),
        evaluations,
        failed,
    }
}

fn setups(a: &Args) -> Result<Vec<Setup>, GenerateError> {
    let heroes = heroes().map_err(|e| GenerateError::Setup(e.to_string()))?;
    let pool = parse_pool(&a.pool);
    Ok(a.sizes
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
        .collect())
}

/// Generation 0: the four presets and sampled styles.
fn initial_population(a: &Args) -> Vec<Member> {
    let mut rng = PyRandom::from_int(u128::from(a.seed) << 64 | 0x5EED);
    let mut pop: Vec<Member> = PRESETS
        .iter()
        .filter_map(|&p| Style::preset(p).map(|style| Member::new(p.into(), style)))
        .collect();
    while pop.len() < a.population {
        let label = format!("sampled-{}", pop.len());
        pop.push(Member::new(label, Style::sampled(&mut rng)));
    }
    pop
}

fn write(a: &Args, name: &str, json: &serde_json::Value) -> Result<(), GenerateError> {
    let Some(dir) = &a.out else { return Ok(()) };
    let fail = |e: std::io::Error| GenerateError::Option(format!("--out {}: {e}", dir.display()));
    std::fs::create_dir_all(dir).map_err(fail)?;
    let text = serde_json::to_string_pretty(json).unwrap_or_default();
    std::fs::write(dir.join(name), text + "\n").map_err(fail)
}

/// `name 57% [51-63] +2 open`: the champion's rate against one opponent.
fn rate_text(name: &str, (won, lost, open): (u32, u32, u32)) -> String {
    let (lo, hi) = wilson(won as usize, (won + lost) as usize);
    let rate = f64::from(won) / f64::from((won + lost).max(1));
    let open = if open > 0 {
        format!(" +{open} open")
    } else {
        String::new()
    };
    format!(
        "{name} {:.0}% [{:.0}-{:.0}]{open}",
        100.0 * rate,
        100.0 * lo,
        100.0 * hi
    )
}

fn members_json(
    pop: &[Member],
    order: &[usize],
    fit: impl Fn(&Member) -> Option<f64>,
) -> Vec<serde_json::Value> {
    order
        .iter()
        .map(|&m| {
            serde_json::json!({
                "label": pop[m].label,
                "fitness": fit(&pop[m]),
                "heroes": pop[m].slots,
                "style": pop[m].style.to_json(),
            })
        })
        .collect()
}

/// The noise check: the table and the correlations.
fn noise_check(a: &Args, setups: &[Setup]) -> Result<(), GenerateError> {
    let pop = initial_population(a);
    let styles = styles_of(&pop);
    println!(
        "noise check: population {}, {} games per evaluation (paired: {} pairs), seeds {}.. and {}.., format {:?}, reference {}",
        pop.len(),
        a.games,
        a.units(Fitness::Paired),
        a.first_seed,
        a.first_seed + a.games,
        a.sizes,
        a.reference_name
    );
    let started = Instant::now();
    let modes = [Fitness::Team, Fitness::Paired].map(|f| noise(a, setups, &styles, f));
    let cell = |v: Option<f64>| v.map_or_else(|| "-".to_string(), |v| format!("{v:.3}"));
    println!(
        "{:14} {:>8} {:>8}  {:>8} {:>8}",
        "member", "team 1", "team 2", "paired 1", "paired 2"
    );
    for (m, member) in pop.iter().enumerate() {
        println!(
            "{:14} {:>8} {:>8}  {:>8} {:>8}",
            member.label,
            cell(modes[0].evaluations[0][m]),
            cell(modes[0].evaluations[1][m]),
            cell(modes[1].evaluations[0][m]),
            cell(modes[1].evaluations[1][m]),
        );
    }
    for n in &modes {
        println!(
            "{}: Spearman {} over {} members, {} failed games",
            n.fitness.name(),
            n.rho.map_or_else(|| "-".to_string(), |r| format!("{r:.3}")),
            n.compared,
            n.failed
        );
    }
    println!(
        "(higher means less noise; the members that play the reference are left out; {:.1} min)",
        started.elapsed().as_secs_f64() / 60.0
    );
    write(
        a,
        "noise-check.json",
        &serde_json::json!({
            "games": a.games,
            "reference": a.reference_name,
            "members": pop.iter().map(|m| &m.label).collect::<Vec<_>>(),
            "modes": modes.iter().map(|n| serde_json::json!({
                "fitness": n.fitness.name(),
                "first": n.evaluations[0],
                "second": n.evaluations[1],
                "spearman": n.rho,
                "compared": n.compared,
                "failed": n.failed,
            })).collect::<Vec<_>>(),
        }),
    )
}

fn run(a: &Args) -> Result<(), GenerateError> {
    let setups = setups(a)?;
    if a.noise_check {
        return noise_check(a, &setups);
    }
    let mut pop = initial_population(a);
    let mut exploiters = (a.exploiters > 0).then(|| Exploiters::new(a));
    println!(
        "evolve: population {}, {} games per generation ({} fitness), {} held-out seeds per opponent, format {:?}{}",
        a.population,
        a.games,
        a.fitness.name(),
        a.eval_pairs,
        a.sizes,
        if a.exploiters > 0 {
            format!(", {} exploiters", a.exploiters)
        } else {
            String::new()
        }
    );
    for g in 0..a.generations {
        let started = Instant::now();
        let mut failed = generation(a, &setups, &mut pop, g);
        let fit = |m: &Member| fitness_of(a, m).unwrap_or(0.0);
        let order = ranking(&pop, fit);
        let champion = pop[order[0]].clone();
        let exploited = exploiters.as_mut().map(|x| {
            let (lost, order) = x.play(a, &setups, &champion.style, g);
            failed += lost;
            order
        });
        let best = exploiters.as_ref().and_then(|x| x.best.clone());
        let tally = measure(a, &setups, &champion.style, best.as_ref().map(|b| &b.style));
        let mut names: Vec<&str> = PRESETS.to_vec();
        if best.is_some() {
            names.push("exploiter");
        }
        let rates: Vec<String> = names
            .iter()
            .zip(&tally)
            .map(|(n, &t)| rate_text(n, t))
            .collect();
        let worst = tally[..PRESETS.len()]
            .iter()
            .map(|&(w, l, _)| f64::from(w) / f64::from((w + l).max(1)))
            .fold(1.0, f64::min);
        let ranked: Vec<String> = order
            .iter()
            .map(|&m| format!("{} {:.3} ({})", pop[m].label, fit(&pop[m]), pop[m].slots))
            .collect();
        let exploit_text = match (&exploiters, &exploited) {
            (Some(x), Some(order)) => {
                let top = &x.pop[order[0]];
                let (lo, hi) = wilson(top.score.round() as usize, top.slots as usize);
                let so_far = x.best.as_ref().map_or_else(String::new, |b| {
                    format!(
                        ", best so far {} {:.0}% (gen {})",
                        b.label,
                        100.0 * b.rate,
                        b.generation
                    )
                });
                format!(
                    " | exploiters: best {} {:.0}% [{:.0}-{:.0}] of {} games against the champion{so_far}",
                    top.label,
                    100.0 * top.fitness().unwrap_or(0.0),
                    100.0 * lo,
                    100.0 * hi,
                    top.slots
                )
            }
            _ => String::new(),
        };
        println!(
            "gen {g:2}: champion {} | vs {} | worst {:.0}% | fitness {}{exploit_text} | {failed} failed | {:.1} min",
            champion.label,
            rates.join(", "),
            100.0 * worst,
            ranked.join(", "),
            started.elapsed().as_secs_f64() / 60.0
        );
        let versus = |name: &str, &(w, l, u): &(u32, u32, u32)| serde_json::json!({"preset": name, "won": w, "lost": l, "unfinished": u});
        let mut json = serde_json::json!({
            "generation": g,
            "fitness_mode": a.fitness.name(),
            "champion_vs_presets": PRESETS.iter().zip(&tally).map(|(p, t)| versus(p, t)).collect::<Vec<_>>(),
            "members": members_json(&pop, &order, |m| fitness_of(a, m)),
        });
        if let (Some(x), Some(order), Some(best)) = (&exploiters, &exploited, &best) {
            json["champion_vs_exploiter"] = serde_json::json!({
                "label": best.label,
                "generation": best.generation,
                "won": tally[PRESETS.len()].0,
                "lost": tally[PRESETS.len()].1,
                "unfinished": tally[PRESETS.len()].2,
            });
            json["exploiters"] = members_json(&x.pop, order, Member::fitness).into();
            json["best_exploiter"] = serde_json::json!({
                "label": best.label,
                "generation": best.generation,
                "rate": best.rate,
                "games": best.games,
                "style": best.style.to_json(),
            });
        }
        write(a, &format!("gen-{g:02}.json"), &json)?;
        write(a, "champion.json", &champion.style.to_json())?;
        if let Some(best) = &best {
            write(a, "exploiter.json", &best.style.to_json())?;
        }
        if g + 1 == a.generations {
            println!(
                "champion {}: {}",
                champion.label,
                differences(&champion.style)
            );
            if let Some(best) = &best {
                println!(
                    "best exploiter {} (gen {}, {:.0}% against the champion of its day): {}",
                    best.label,
                    best.generation,
                    100.0 * best.rate,
                    differences(&best.style)
                );
            }
        } else {
            pop = breed(a, &pop, &order, g, (BREED_SALT, "g"));
            if let (Some(x), Some(order)) = (exploiters.as_mut(), exploited) {
                x.pop = breed(a, &x.pop, &order, g, (EXPLOIT_BREED_SALT, "x"));
            }
        }
    }
    Ok(())
}

fn real_main() -> Result<(), GenerateError> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    run(&a)
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("evolve: {e}");
        std::process::exit(2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(extra: &[&str]) -> Args {
        let base = ["--format", "2v2", "--eval-pairs", "1"];
        parse(base.iter().chain(extra).map(|s| s.to_string()))
            .expect("options")
            .expect("not --help")
    }

    fn table(styles: &[Style]) -> Vec<Style> {
        styles.to_vec()
    }

    /// `1` for a win, a half for no winner, `0` for a loss, and the sample is the difference.
    #[test]
    fn the_paired_sample_is_the_difference_of_the_two_games() {
        let (win, half, loss) = (1.0, 0.5, 0.0);
        assert_eq!(paired_sample(win, win), 0.5);
        assert_eq!(paired_sample(loss, loss), 0.5);
        assert_eq!(paired_sample(half, half), 0.5);
        assert_eq!(paired_sample(win, loss), 1.0);
        assert_eq!(paired_sample(loss, win), 0.0);
        assert_eq!(paired_sample(half, loss), 0.75);
        assert_eq!(paired_sample(win, half), 0.75);
        assert_eq!(share(Some(Team::Red), Team::Red), 1.0);
        assert_eq!(share(Some(Team::Red), Team::Blue), 0.0);
        assert_eq!(share(None, Team::Blue), 0.5);
    }

    /// The swapped hero is one that does not play the reference already, whatever the draw; if
    /// every hero does, any one.
    #[test]
    fn the_swapped_hero_is_not_one_that_plays_the_reference() {
        let (reference, farmer) = (Style::default(), Style::farmer());
        let only = table(&[reference, reference, farmer, reference]);
        for seed in 0..20 {
            let mut rng = PyRandom::from_int(seed);
            assert_eq!(pick_hero(&mut rng, &only, &reference), 2);
        }
        let all = table(&[reference; 4]);
        let picked: Vec<usize> = (0..40)
            .map(|seed| pick_hero(&mut PyRandom::from_int(seed), &all, &reference))
            .collect();
        assert!(picked.iter().all(|&h| h < 4));
        assert!(picked.iter().any(|&h| h != picked[0]), "always the same");
        // One draw either way, so the generator is left in the same place.
        let (mut x, mut y) = (PyRandom::from_int(5), PyRandom::from_int(5));
        pick_hero(&mut x, &only, &reference);
        pick_hero(&mut y, &all, &reference);
        assert_eq!(x.random(), y.random());
    }

    /// Dealing is a function of the evolution's seed and the game's, and the team fitness deals
    /// the same table the paired one does.
    #[test]
    fn the_table_of_a_seed_is_the_same_in_both_modes() {
        let (a, mut rng_a) = deal(1, 777, 4, 8);
        let (b, mut rng_b) = deal(1, 777, 4, 8);
        assert_eq!(a, b);
        assert_eq!(rng_a.random(), rng_b.random());
        assert_ne!(a, deal(2, 777, 4, 8).0);
        assert_ne!(a, deal(1, 778, 4, 8).0);
    }

    /// A paired sample of one seed is the one worked by hand: the dealt game against the same game
    /// with the swapped hero on the reference style. A population that plays only the reference
    /// swaps nothing: both games are one game and every sample is 0.5.
    #[test]
    fn a_paired_sample_swaps_one_hero_for_the_reference() {
        let a = args(&["--fitness", "paired", "--games", "2"]);
        let setups = setups(&a).expect("setups");
        let styles = [Style::farmer(), Style::pusher(), Style::cautious()];
        for seed in [31_000_u64, 31_001, 31_002] {
            let got = evaluate(&a, &setups, &styles, Fitness::Paired, seed, 1);
            let (dealt, mut rng) = deal(a.seed, seed, 4, styles.len());
            let table: Vec<Style> = dealt.iter().map(|&m| styles[m]).collect();
            let hero = pick_hero(&mut rng, &table, &a.reference);
            let mut swapped = table.clone();
            swapped[hero] = a.reference;
            let play = |t: Vec<Style>| {
                let t = Entrant::dealt("t", t);
                play_game(&setups[0], seed, &t, &t).expect("a game").winner
            };
            let team = if hero < 2 { Team::Red } else { Team::Blue };
            let want = paired_sample(share(play(table), team), share(play(swapped), team));
            assert_eq!(got.failed, 0);
            assert_eq!(got.slots.iter().sum::<u32>(), 1, "one sample per pair");
            assert_eq!(got.slots[dealt[hero]], 1);
            assert_eq!(got.score[dealt[hero]], want, "seed {seed}");
        }
        let only_reference = [Style::default(); 2];
        let got = evaluate(&a, &setups, &only_reference, Fitness::Paired, 31_000, 3);
        assert_eq!(got.slots.iter().sum::<u32>(), 3);
        assert_eq!(got.score.iter().sum::<f64>(), 1.5, "A and B are one game");
    }

    /// Both fitnesses play the number of games `--games` says: `games` for the team, `games / 2`
    /// pairs for the paired one. A team sample is one per hero.
    #[test]
    fn both_fitnesses_play_the_same_number_of_games() {
        let a = args(&["--games", "7"]);
        assert_eq!((a.units(Fitness::Team), a.units(Fitness::Paired)), (7, 3));
        let setups = setups(&a).expect("setups");
        let styles = [Style::default(), Style::farmer(), Style::pusher()];
        let team = evaluate(&a, &setups, &styles, Fitness::Team, 32_000, 3);
        assert_eq!(team.slots.iter().sum::<u32>(), 3 * 4, "four heroes a game");
        let paired = evaluate(&a, &setups, &styles, Fitness::Paired, 32_000, 3);
        assert_eq!(paired.slots.iter().sum::<u32>(), 3, "one sample a pair");
        assert!(paired.score.iter().all(|&s| (0.0..=3.0).contains(&s)));
        assert!(parse(["--games", "1"].map(String::from).into_iter()).is_err());
    }

    /// In a paired run the member that plays the reference has fitness 0.5 by definition: it is
    /// never swapped, and a member without a count would otherwise rank last and die.
    #[test]
    fn the_reference_member_has_fitness_one_half_in_a_paired_run() {
        let reference = Member::new("brawler".into(), Style::default());
        let farmer = Member::new("farmer".into(), Style::farmer());
        let paired = args(&["--fitness", "paired"]);
        let team = args(&[]);
        assert_eq!(fitness_of(&paired, &reference), Some(0.5));
        assert_eq!(fitness_of(&paired, &farmer), None);
        assert_eq!(fitness_of(&team, &reference), None);
        let other = args(&["--fitness", "paired", "--reference", "farmer"]);
        assert_eq!(fitness_of(&other, &farmer), Some(0.5));
        assert!(parse(["--reference", "mixed"].map(String::from).into_iter()).is_err());
        assert!(parse(["--fitness", "both"].map(String::from).into_iter()).is_err());
    }

    /// The evaluations are the same on one thread and on several, in both modes.
    #[test]
    fn an_evaluation_is_the_same_whatever_the_threads() {
        let styles = [Style::default(), Style::farmer(), Style::cautious()];
        for fitness in [Fitness::Team, Fitness::Paired] {
            let one = args(&["--threads", "1"]);
            let many = args(&["--threads", "4"]);
            let setups = setups(&one).expect("setups");
            let a = evaluate(&one, &setups, &styles, fitness, 33_000, 6);
            let b = evaluate(&many, &setups, &styles, fitness, 33_000, 6);
            assert_eq!(a, b, "{fitness:?}");
        }
    }

    /// The exploiters' counts are the games they played: every exploiter plays its seeds twice
    /// (both seats), the sums are the ones worked by hand, and a second round starts from nothing.
    #[test]
    fn the_exploiters_count_their_games_against_the_champion() {
        let a = args(&["--exploiters", "2", "--exploiter-games", "4"]);
        let setups = setups(&a).expect("setups");
        let champion = Style::default();
        let mut x = Exploiters::new(&a);
        assert_eq!(x.pop.len(), 2);
        let (failed, order) = x.play(&a, &setups, &champion, 0);
        assert_eq!(failed, 0);
        let mut by_hand = [0.0_f64; 2];
        let first = a.first_seed + EXPLOIT_SEEDS;
        for j in 0..2_u64 {
            let (e, seed) = ((j % 2) as usize, first + j);
            let (me, them) = (
                Entrant::of("x", x.pop[e].style),
                Entrant::of("champion", champion),
            );
            let red = play_game(&setups[0], seed, &me, &them).expect("a game");
            let blue = play_game(&setups[0], seed, &them, &me).expect("a game");
            by_hand[e] += share(red.winner, Team::Red) + share(blue.winner, Team::Blue);
        }
        for e in 0..2 {
            assert_eq!(x.pop[e].slots, 2, "one seed, both seats");
            assert_eq!(x.pop[e].score, by_hand[e], "exploiter {e}");
        }
        assert_eq!(order.len(), 2);
        assert!(x.pop[order[0]].fitness() >= x.pop[order[1]].fitness());
        let best = x.best.clone().expect("a best exploiter");
        assert_eq!(best.rate, x.pop[order[0]].fitness().expect("a rate"));
        assert_eq!(best.games, 2);
        // The counts do not carry over, and a worse round does not replace the best.
        x.play(&a, &setups, &champion, 1);
        assert!(x.pop.iter().all(|m| m.slots == 2), "counts start over");
        assert!(x.best.as_ref().expect("kept").rate >= best.rate);
    }

    /// The exploiters breed like the main population, with their own names and draws; two of them
    /// are enough, and one is refused.
    #[test]
    fn the_exploiters_breed_apart_from_the_population() {
        let a = args(&["--exploiters", "2"]);
        assert!(parse(["--exploiters", "1"].map(String::from).into_iter()).is_err());
        let mut x = Exploiters::new(&a);
        x.pop[0].score = 3.0;
        x.pop[0].slots = 4;
        let next = breed(&a, &x.pop, &[0, 1], 0, (EXPLOIT_BREED_SALT, "x"));
        assert_eq!(next.len(), 2);
        assert_eq!(next[0].label, "x0-0", "the survivor stays");
        assert_eq!(
            next[1].label, "x1-1",
            "a child is named after the next generation"
        );
        assert_ne!(next[1].style, x.pop[0].style);
        let pop = initial_population(&a);
        let main = breed(&a, &pop, &[0, 1, 2, 3, 4, 5, 6, 7], 0, (BREED_SALT, "g"));
        assert_eq!(main.len(), pop.len());
        assert_eq!(main[0].label, "brawler");
        assert_eq!(main[4].label, "g1-4");
    }

    /// The ranks share a tie's places; the correlation is 1 for the same order, -1 for the
    /// opposite one and nothing for a series that never changes.
    #[test]
    fn the_rank_correlation_is_spearman() {
        assert_eq!(ranks(&[10.0, 30.0, 20.0, 30.0]), vec![1.0, 3.5, 2.0, 3.5]);
        let up = [1.0, 2.0, 3.0, 4.0, 5.0];
        assert_eq!(spearman(&up, &[10.0, 20.0, 35.0, 36.0, 90.0]), Some(1.0));
        assert_eq!(spearman(&up, &[9.0, 7.0, 5.0, 3.0, 1.0]), Some(-1.0));
        assert_eq!(spearman(&up, &[2.0; 5]), None);
        assert_eq!(spearman(&up[..1], &up[..1]), None);
        // 1,2,3,4,5 against 2,1,4,3,5: d² = 1+1+1+1+0 = 4, so 1 - 6 * 4 / (5 * 24) = 0.8.
        let rho = spearman(&up, &[2.0, 1.0, 4.0, 3.0, 5.0]).expect("a correlation");
        assert!((rho - 0.8).abs() < 1e-12, "{rho}");
    }

    /// The noise check evaluates the same population twice on two seed ranges; the correlation is
    /// between -1 and 1 and the reference member is left out of it.
    #[test]
    fn the_noise_check_compares_two_evaluations_of_one_population() {
        let a = args(&["--games", "8", "--population", "5", "--threads", "2"]);
        let setups = setups(&a).expect("setups");
        let styles = styles_of(&initial_population(&a));
        for fitness in [Fitness::Team, Fitness::Paired] {
            let n = noise(&a, &setups, &styles, fitness);
            assert_eq!(n.failed, 0);
            assert!(n.compared < styles.len(), "the reference is left out");
            if let Some(rho) = n.rho {
                assert!((-1.0..=1.0).contains(&rho), "{rho}");
            }
            let again = noise(&a, &setups, &styles, fitness);
            assert_eq!(n.evaluations, again.evaluations, "the same seeds");
        }
    }

    fn read(dir: &std::path::Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// A whole small run with paired fitness and exploiters writes the same files on one thread and
    /// on several, and the old fields of `gen-NN.json` and `champion.json` are all there.
    #[test]
    fn a_run_is_the_same_whatever_the_threads() {
        let root = std::env::temp_dir().join(format!("evolve-test-{}", std::process::id()));
        let mut dirs = Vec::new();
        for threads in ["1", "3"] {
            let dir = root.join(format!("threads-{threads}"));
            let a = args(&[
                "--population",
                "4",
                "--generations",
                "2",
                "--games",
                "6",
                "--fitness",
                "paired",
                "--exploiters",
                "2",
                "--exploiter-games",
                "4",
                "--threads",
                threads,
                "--out",
                dir.to_str().expect("a path"),
            ]);
            run(&a).expect("a run");
            dirs.push(dir);
        }
        for name in [
            "gen-00.json",
            "gen-01.json",
            "champion.json",
            "exploiter.json",
        ] {
            assert_eq!(read(&dirs[0], name), read(&dirs[1], name), "{name}");
        }
        let last: serde_json::Value =
            serde_json::from_str(&read(&dirs[0], "gen-01.json")).expect("json");
        for key in ["generation", "champion_vs_presets", "members"] {
            assert!(last.get(key).is_some(), "{key}");
        }
        assert_eq!(
            last["champion_vs_presets"].as_array().map(Vec::len),
            Some(4)
        );
        assert_eq!(last["members"].as_array().map(Vec::len), Some(4));
        assert_eq!(last["exploiters"].as_array().map(Vec::len), Some(2));
        assert!(last["champion_vs_exploiter"]["won"].is_u64());
        assert!(last["best_exploiter"]["rate"].is_f64());
        let champion: serde_json::Value =
            serde_json::from_str(&read(&dirs[0], "champion.json")).expect("json");
        assert!(Style::from_json(&champion).is_ok());
        for dir in &dirs {
            for name in [
                "gen-00.json",
                "gen-01.json",
                "champion.json",
                "exploiter.json",
            ] {
                let _ = std::fs::remove_file(dir.join(name));
            }
            let _ = std::fs::remove_dir(dir);
        }
        let _ = std::fs::remove_dir(&root);
    }
}
