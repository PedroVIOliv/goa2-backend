//! Speed benchmark, Rust side: the Python benchmark's games, move by move.
//!
//! Rust does not draw: it redoes the answers recorded by `tools/regua/record_answers.py`, which are
//! the same games that `tools/regua/python_random_games.py` measures. Outside the measured time, each
//! game is prepared once: the answers become Rust `Sel`s, checking the request type and
//! the number of options and, at the end, the winner, the round and the state's final summary; the game stops
//! at the first "not ported". In the measurement, the engine only applies the prepared answers, without
//! checking anything. Games/s and rounds/s only come out with all the games complete.
//!
//! Usage (from the repo root; official measurement on one core, with the idle sibling thread):
//!   cargo build --release --example regua
//!   taskset -c 5 target/release/examples/regua [--secs 5] [--events] [--diag] [file]
//!
//! `--events` measures with event collection on, as in the live game: the events are built
//! and carried at each decision. Without it, collection is off, as in training.
//!
//! `--diag` measures, instead of the benchmark, the cost of copying the state, of listing the options and of applying
//! a decision, at each decision point of the games.
//!
//! `--mesa` swaps the recorded games for 2v2 and 3v3 tables of heroes drawn by seed (the
//! ready ones), on 4 maps (2 one-lane, 2 two-lane), played with random answers of
//! fixed seed: they are the same on every run, as long as the engine does not change behavior
//! (each table's line carries a summary of the final state to check that). The usual benchmark
//! only plays Arien against Brogan; training plays tables with all the heroes, and this is where
//! the costs of topology, multi-piece heroes, the spellbook etc. show up. It checks nothing
//! against Python (the tables have no recording). `--diag` and `--events` apply in both modes.

use goa2::domain::board::Board;
use goa2::domain::state::{CardId, Game, GameType, Phase, State, create_game, digest};
use goa2::domain::wire::{Events, selection_json};
use goa2::engine::{Choice, ReqKind, Sel, process_stack, submit_input};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::{Duration, Instant};

const DEFAULT_FILE: &str = "tests/fixtures/regua/arien-brogan.jsonl.gz";

/// An answer already in Rust's type.
enum Answer {
    Commit(u8, CardId),
    Pass(u8),
    /// Finish planning after the first card (only the drawn tables do this, for Emmitt).
    Finish(u8),
    Input(Sel),
}

/// A game ready to measure.
struct Prepared {
    seed: u64,
    game: Game,
    start: State,
    /// The answers Rust can apply (all of them, if the game is complete).
    answers: Vec<Answer>,
    total: usize,
    complete: bool,
    /// Round where Rust stopped (the last, if complete) and Python's.
    round: u16,
    py_rounds: u64,
    stop: String,
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a Value, String> {
    v.get(k).ok_or_else(|| format!("field `{k}` missing"))
}

fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    field(v, k)?
        .as_str()
        .ok_or_else(|| format!("field `{k}` is not text"))
}

fn names(v: &Value, k: &str) -> Result<Vec<String>, String> {
    let list = field(v, k)?
        .as_array()
        .ok_or_else(|| format!("field `{k}` is not a list"))?;
    list.iter()
        .map(|n| {
            n.as_str()
                .map(String::from)
                .ok_or_else(|| format!("`{k}` with an item that is not text"))
        })
        .collect()
}

/// Runs the stack to the next decision (an open request or planning) or the end.
fn advance(game: &Game, st: &mut State) -> Result<(), String> {
    while st.phase != Phase::Planning && st.request.is_none() && st.phase != Phase::GameOver {
        if st.stack.is_empty() {
            return Err("empty stack with no decision".into());
        }
        process_stack(game, st);
    }
    Ok(())
}

fn apply(game: &Game, st: &mut State, a: &Answer) -> Result<(), String> {
    let planning = match a {
        Answer::Input(sel) => submit_input(st, *sel).map(|()| false),
        Answer::Commit(h, c) => goa2::engine::phases::commit_card(game, st, *h, *c).map(|()| true),
        Answer::Pass(h) => goa2::engine::phases::pass_turn(game, st, *h).map(|()| true),
        Answer::Finish(h) => goa2::engine::phases::finish_planning(game, st, *h).map(|()| true),
    }
    .map_err(|e| e.to_string())?;
    if !planning || st.phase != Phase::Planning {
        process_stack(game, st);
    }
    Ok(())
}

/// Converts the recorded answer `d` to Rust, at the current decision point, checking the type of the
/// request and the number of options.
fn resolve(game: &Game, st: &State, d: &Value) -> Result<Answer, String> {
    let d = d.as_array().ok_or("decision that is not a list")?;
    let kind = d
        .first()
        .and_then(Value::as_str)
        .ok_or("decision with no type")?;
    if kind == "P" {
        if st.phase != Phase::Planning {
            return Err(format!("python plans, rust is at {:?}", st.phase));
        }
        let hid = d
            .get(1)
            .and_then(Value::as_str)
            .ok_or("planning with no hero")?;
        let h = game
            .heroes
            .iter()
            .position(|g| g.id == hid)
            .ok_or_else(|| format!("hero {hid} does not exist"))? as u8;
        let hand = &st.heroes[h as usize].hand;
        if Some(hand.len() as u64) != d.get(3).and_then(Value::as_u64) {
            return Err(format!(
                "hand of {hid} with {} cards, python {:?}",
                hand.len(),
                d.get(3)
            ));
        }
        return match d.get(2).and_then(Value::as_str) {
            None => Ok(Answer::Pass(h)),
            Some(cid) => {
                let c = hand
                    .iter()
                    .copied()
                    .find(|c| game.cards[*c as usize].id == cid);
                c.map(|c| Answer::Commit(h, c))
                    .ok_or_else(|| format!("card {cid} not in {hid}'s hand"))
            }
        };
    }
    let req = st
        .request
        .as_ref()
        .ok_or_else(|| format!("python asks for {kind} and rust has no request"))?;
    if req.kind.name() != kind {
        return Err(format!(
            "python asks for {kind}, rust asks for {}",
            req.kind.name()
        ));
    }
    let answer = d.get(2).ok_or("request with no answer")?;
    if req.kind == ReqKind::UpgradePhase {
        let cid = answer
            .get("card_id")
            .and_then(Value::as_str)
            .ok_or("upgrade with no card")?;
        let sel = req
            .options
            .iter()
            .find(|o| matches!(o, Sel::Card(c) if game.cards[*c as usize].id == cid));
        return sel
            .cloned()
            .map(Answer::Input)
            .ok_or_else(|| format!("upgrade {cid} outside the options"));
    }
    if Some(req.options.len() as u64) != d.get(1).and_then(Value::as_u64) {
        return Err(format!(
            "{kind}: rust offers {} options, python {:?}",
            req.options.len(),
            d.get(1)
        ));
    }
    if let Some(o) = req
        .options
        .iter()
        .find(|o| selection_json(game, st, o) == *answer)
    {
        return Ok(Answer::Input(*o));
    }
    if answer == "SKIP" && req.can_skip {
        return Ok(Answer::Input(Sel::Choice(Choice::Skip)));
    }
    Err(format!("{kind}: answer {answer} outside the options"))
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// Prepares a game: redoes it checking to the end or to the first "not ported". A difference
/// with Python is an error: the benchmark does not measure another game.
fn prepare(heroes: &[goa2::data::HeroDef], rec: &Value) -> Result<Prepared, String> {
    let seed = field(rec, "seed")?.as_u64().ok_or("seed is not a number")?;
    let board = Board::builtin(text(rec, "map")?).map_err(|e| e.to_string())?;
    let game_type = if text(rec, "game_type")? == "QUICK" {
        GameType::Quick
    } else {
        GameType::Long
    };
    let (red, blue) = (names(rec, "red")?, names(rec, "blue")?);
    let red: Vec<&str> = red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = blue.iter().map(String::as_str).collect();
    let (game, start) = create_game(board, heroes, &red, &blue, game_type, seed as u128)
        .map_err(|e| e.to_string())?;
    let decisions = field(rec, "decisions")?
        .as_array()
        .ok_or("`decisions` is not a list")?;
    let py_rounds = field(rec, "rounds")?
        .as_u64()
        .ok_or("`rounds` is not a number")?;

    let mut st = start.clone();
    let mut answers = Vec::with_capacity(decisions.len());
    let mut stop = String::new();
    for (i, d) in decisions.iter().enumerate() {
        let step = catch_unwind(AssertUnwindSafe(|| -> Result<Answer, String> {
            advance(&game, &mut st)?;
            let a = resolve(&game, &st, d)?;
            apply(&game, &mut st, &a)?;
            Ok(a)
        }));
        match step {
            Ok(Ok(a)) => answers.push(a),
            Ok(Err(e)) => return Err(format!("seed {seed}, decision {i}: {e}")),
            Err(panic) => {
                let msg = panic_message(panic);
                if !msg.starts_with("not ported") {
                    return Err(format!("seed {seed}, decision {i}: panic: {msg}"));
                }
                stop = msg;
                break;
            }
        }
    }
    let mut complete = false;
    if answers.len() == decisions.len() {
        match catch_unwind(AssertUnwindSafe(|| advance(&game, &mut st))) {
            Ok(r) => r.map_err(|e| format!("seed {seed}, after the last decision: {e}"))?,
            Err(panic) => stop = panic_message(panic),
        }
        if stop.is_empty() {
            let winner = st.winner.map(|t| t.name());
            let fin = digest(&game, &st);
            if st.phase != Phase::GameOver
                || json!(winner) != rec["winner"]
                || u64::from(st.round) != py_rounds
                || fin != *field(rec, "final")?
            {
                return Err(format!(
                    "seed {seed}: different end\n  rust:   {:?} {winner:?} {fin}\n  python: {} {}",
                    st.phase, rec["winner"], rec["final"]
                ));
            }
            complete = true;
            stop = "same end of game (winner, round and final summary)".into();
        }
    }
    Ok(Prepared {
        seed,
        game,
        start,
        answers,
        total: decisions.len(),
        complete,
        round: st.round,
        py_rounds,
        stop,
    })
}

/// xorshift64*: the draw of the tables, with no dependency (the same as `tests/random_games.rs`).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// The table benchmark's maps: two one-lane and two two-lane.
const TABLE_MAPS: [&str; 4] = [
    "forgotten_island",
    "vexing_cliffs_v2",
    "magma_and_ice",
    "across_the_river",
];
/// Heroes per team.
const TABLE_SIZES: [usize; 2] = [2, 3];
/// Tables per map and size (3 seeds: 24 games, ~100 thousand decisions).
const TABLES_PER_KIND: u64 = 3;
/// Cap on a table's decisions: a long game has a few thousand.
const TABLE_CAP: usize = 100_000;

/// A random decision: in planning, the first hero still to play plays a card from the hand (or
/// passes, or finishes, if it is the second); outside it, one of the request's options (or skip).
fn pick_answer(game: &Game, st: &State, rng: &mut Rng) -> Result<Answer, String> {
    if st.phase == Phase::Planning {
        let hero = (0..st.heroes.len() as u8)
            .find(|h| {
                !st.pending_inputs.iter().any(|(p, _)| p == h)
                    || goa2::engine::phases::planning_open_for_second_card(game, st, *h)
            })
            .ok_or("planning with no hero left to play")?;
        let hand = &st.heroes[hero as usize].hand;
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        return Ok(if second && rng.below(3) == 0 {
            Answer::Finish(hero)
        } else if hand.is_empty() {
            Answer::Pass(hero)
        } else {
            Answer::Commit(hero, hand[rng.below(hand.len())])
        });
    }
    let req = st.request.as_ref().ok_or("no request outside planning")?;
    let n = req.options.len() + usize::from(req.can_skip);
    if n == 0 {
        return Err(format!("request with no option: {:?}", req.kind));
    }
    Ok(Answer::Input(
        req.options
            .get(rng.below(n))
            .copied()
            .unwrap_or(Sel::Choice(Choice::Skip)),
    ))
}

/// A table: draws the heroes from the seed, plays the game with random answers to the end and
/// keeps the answers, as `prepare` does with the recorded ones. The second part is the table's line.
fn prepare_table(
    heroes: &[goa2::data::HeroDef],
    pool: &[&str],
    map: &str,
    size: usize,
    seed: u64,
) -> Result<(Prepared, String), String> {
    let mut rng = Rng::new(seed);
    let mut drawn = pool.to_vec();
    for i in 0..2 * size {
        let j = i + rng.below(drawn.len() - i);
        drawn.swap(i, j);
    }
    let (red, blue) = drawn[..2 * size].split_at(size);
    let board = Board::builtin(map).map_err(|e| e.to_string())?;
    let (game, start) = create_game(board, heroes, red, blue, GameType::Long, seed as u128)
        .map_err(|e| format!("mesa {map} {red:?} x {blue:?}: {e}"))?;
    let mut st = start.clone();
    let mut answers = Vec::new();
    let played = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        loop {
            advance(&game, &mut st)?;
            if st.phase == Phase::GameOver {
                return Ok(());
            }
            if answers.len() >= TABLE_CAP {
                return Err(format!("more than {TABLE_CAP} decisions"));
            }
            let a = pick_answer(&game, &st, &mut rng)?;
            apply(&game, &mut st, &a)?;
            answers.push(a);
        }
    }));
    let at = format!("table {map} {size}x{size} seed {seed} {red:?} x {blue:?}");
    match played {
        Ok(r) => r.map_err(|e| format!("{at}: {e}"))?,
        Err(panic) => return Err(format!("{at}: panic: {}", panic_message(panic))),
    }
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&digest(&game, &st).to_string(), &mut hasher);
    let line = format!(
        "{at}: {} decisions, round {}, winner {:?}, summary {:016x}",
        answers.len(),
        st.round,
        st.winner.map(|t| t.name()),
        std::hash::Hasher::finish(&hasher)
    );
    let total = answers.len();
    Ok((
        Prepared {
            seed,
            game,
            start,
            answers,
            total,
            complete: true,
            round: st.round,
            py_rounds: 0,
            stop: String::new(),
        },
        line,
    ))
}

/// The tables of the table benchmark (`--mesa`), with each one's line.
fn prepare_tables(heroes: &[goa2::data::HeroDef]) -> Result<Vec<(Prepared, String)>, String> {
    let mut pool = Vec::new();
    for h in heroes {
        if goa2::effects::hero_is_ready(h).map_err(|e| e.to_string())? {
            pool.push(h.name.as_str());
        }
    }
    let mut tables = Vec::new();
    for map in TABLE_MAPS {
        for size in TABLE_SIZES {
            for _ in 0..TABLES_PER_KIND {
                let seed = 1_000 + tables.len() as u64;
                tables.push(prepare_table(heroes, &pool, map, size, seed)?);
            }
        }
    }
    Ok(tables)
}

/// The measured path: only the engine, applying the prepared answers. With collection on, the
/// events are carried at each decision, as the server does at each command.
fn run(p: &Prepared, st: &mut State) -> Result<(), String> {
    for a in &p.answers {
        advance(&p.game, st)?;
        black_box(st.take_events());
        apply(&p.game, st, a)?;
    }
    if p.complete {
        advance(&p.game, st)?;
        black_box(st.take_events());
    }
    Ok(())
}

/// CPU time of this thread, from `/proc/thread-self/stat` (10 ms resolution). Outside Linux,
/// `None`.
fn cpu_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
    let fields: Vec<&str> = stat
        .get(stat.rfind(')')? + 2..)?
        .split_whitespace()
        .collect();
    // utime and stime (fields 14 and 15), in USER_HZ, which in Linux's /proc is always 100.
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    Some(Duration::from_millis(ticks * 10))
}

/// A benchmark line: the rates for a time per pass.
fn rates(name: &str, games: &[Prepared], per_pass: Duration) {
    let secs = per_pass.as_secs_f64();
    let decisions: usize = games.iter().map(|p| p.answers.len()).sum();
    let mut line = format!("{name}: {:.0} decisions/s", decisions as f64 / secs);
    if games.iter().all(|p| p.complete) {
        let rounds: f64 = games.iter().map(|p| f64::from(p.round)).sum();
        line += &format!(
            ", {:.1} games/s, {:.0} rounds/s",
            games.len() as f64 / secs,
            rounds / secs
        );
    }
    println!("{line}");
}

fn measure(games: &[Prepared], secs: f64, events: bool) -> Result<(), String> {
    let mut passes: Vec<Duration> = Vec::new();
    let (wall, cpu) = (Instant::now(), cpu_time());
    while passes.iter().sum::<Duration>().as_secs_f64() < secs {
        let mut pass = Duration::ZERO;
        for p in games {
            let mut st = p.start.clone();
            if events {
                st.events = Events::on();
            }
            let t0 = Instant::now();
            run(p, &mut st)?;
            pass += t0.elapsed();
            black_box(&st);
        }
        passes.push(pass);
    }
    let (wall, cpu) = (wall.elapsed(), cpu_time().zip(cpu).map(|(b, a)| b - a));
    let n = passes.len() as u32;
    let total: Duration = passes.iter().sum();
    passes.sort();
    println!(
        "{n} passes, {:.2} s measured, event collection {}",
        total.as_secs_f64(),
        if events { "on" } else { "off" }
    );
    rates("wall clock, all passes", games, total / n);
    rates("wall clock, median pass", games, passes[passes.len() / 2]);
    rates("wall clock, best pass", games, passes[0]);
    if let Some(cpu) = cpu {
        // The CPU time also covers the copies of the initial state, outside the measured time.
        let share = 100.0 * cpu.as_secs_f64() / wall.as_secs_f64();
        rates(
            &format!("cpu time ({share:.0}% of the cpu)"),
            games,
            cpu / n,
        );
    }
    if !games.iter().all(|p| p.complete) {
        let done = games.iter().filter(|p| p.complete).count();
        println!(
            "games/s and rounds/s: only with complete games ({done} of {} now)",
            games.len()
        );
    }
    Ok(())
}

/// Mean and maximum, in ns.
fn summary(name: &str, v: &[Duration]) {
    if v.is_empty() {
        println!("{name}: no cases");
        return;
    }
    let mean = v.iter().sum::<Duration>().as_nanos() / v.len() as u128;
    let max = v.iter().max().map_or(0, Duration::as_nanos);
    println!("{name}: mean {mean} ns, max {max} ns, {} cases", v.len());
}

/// Counts bytes and blocks requested from the allocator, only while `COUNTING` is on (in `--diag`):
/// outside it, the cost is one flag read per allocation.
struct CountingAlloc;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BLOCKS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Relaxed) {
            ALLOC_BYTES.fetch_add(layout.size(), Relaxed);
            ALLOC_BLOCKS.fetch_add(1, Relaxed);
        }
        // SAFETY: forwards to the system allocator the same request, under the same contract.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System.alloc` with this `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

/// Runs `f` counting bytes and blocks requested from the allocator.
fn counted<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    ALLOC_BYTES.store(0, Relaxed);
    ALLOC_BLOCKS.store(0, Relaxed);
    COUNTING.store(true, Relaxed);
    let out = f();
    COUNTING.store(false, Relaxed);
    (out, ALLOC_BYTES.load(Relaxed), ALLOC_BLOCKS.load(Relaxed))
}

/// Blocks and bytes that copying each field of the state requests from the allocator (an empty field requests none).
fn field_heap(st: &State) -> Vec<(&'static str, usize, usize)> {
    macro_rules! fields {
        ($($name:literal => $e:expr),* $(,)?) => {
            vec![$({
                let (v, bytes, n) = counted(|| $e);
                drop(black_box(v));
                ($name, n, bytes)
            }),*]
        };
    }
    fields![
        "waves" => st.waves.clone(),
        "battle_zones" => st.battle_zones.clone(),
        "entities" => st.entities.clone(),
        "pos" => st.pos.clone(),
        "occupant" => st.occupant.clone(),
        "heroes" => st.heroes.clone(),
        "cards" => st.cards.clone(),
        "minions" => st.minions.clone(),
        "token_pool" => st.token_pool.clone(),
        "last_turn_positions" => st.last_turn_positions.clone(),
        "stack" => st.stack.clone(),
        "ctx" => st.ctx.clone(),
        "request" => st.request.clone(),
        "pending_inputs" => st.pending_inputs.clone(),
        "unresolved" => st.unresolved.clone(),
        "active_effects" => st.active_effects.clone(),
        "heroes_defeated_this_round" => st.heroes_defeated_this_round.clone(),
        "card_guess" => st.card_guess.clone(),
        "pending_upgrades" => st.pending_upgrades.clone(),
        "upgrade_reveal" => st.upgrade_reveal.clone(),
        "events" => st.events.clone(),
    ]
}

/// Cost of copying the state, of listing the options and of applying a decision, at each
/// decision point of each game.
fn diagnose(games: &[Prepared]) -> Result<(), String> {
    let (mut copy, mut list, mut apply_t) = (Vec::new(), Vec::new(), Vec::new());
    let (mut heap, mut blocks, mut heap_max, mut mismatched) = (0, 0, 0, 0);
    let (mut apply_bytes, mut apply_blocks) = (0, 0);
    let mut per_field: Vec<(&'static str, usize, usize)> = Vec::new();
    for p in games {
        let mut st = p.start.clone();
        for a in &p.answers {
            advance(&p.game, &mut st)?;
            // The `State`'s heap is what a copy requests from the allocator.
            let (twin, bytes, n) = counted(|| st.clone());
            (heap, blocks, heap_max) = (heap + bytes, blocks + n, heap_max.max(bytes));
            drop(twin);
            for (i, (name, n, bytes)) in field_heap(&st).into_iter().enumerate() {
                match per_field.get_mut(i) {
                    Some(f) => (f.1, f.2) = (f.1 + n, f.2 + bytes),
                    None => per_field.push((name, n, bytes)),
                }
            }
            // Allocations of a decision, on a copy (counting is not part of the apply time).
            let mut trial = st.clone();
            let (r, bytes, n) = counted(|| {
                apply(&p.game, &mut trial, a)?;
                advance(&p.game, &mut trial)
            });
            r?;
            (apply_bytes, apply_blocks) = (apply_bytes + bytes, apply_blocks + n);
            let t0 = Instant::now();
            drop(black_box(st.clone()));
            copy.push(t0.elapsed());
            if let (Some(req), Answer::Input(_)) = (&st.request, a) {
                // Without the request, the top step runs again and generates it again, on a copy
                // (like Python, which runs the starting step at every answer).
                let mut trial = st.clone();
                trial.request = None;
                let t0 = Instant::now();
                process_stack(&p.game, &mut trial);
                list.push(t0.elapsed());
                mismatched += usize::from(
                    trial
                        .request
                        .as_ref()
                        .is_none_or(|r| r.options.len() != req.options.len()),
                );
            }
            let t0 = Instant::now();
            apply(&p.game, &mut st, a)?;
            advance(&p.game, &mut st)?;
            apply_t.push(t0.elapsed());
        }
    }
    let points = copy.len().max(1);
    println!(
        "State: {} bytes in place; on the heap, mean {} bytes in {} blocks, max {heap_max} bytes",
        size_of::<State>(),
        heap / points,
        blocks / points
    );
    println!("heap per field (mean per decision point):");
    for (name, n, bytes) in &per_field {
        println!(
            "  {name}: {:.2} blocks, {:.0} bytes",
            *n as f64 / points as f64,
            *bytes as f64 / points as f64
        );
    }
    summary("copy the state (clone and drop)", &copy);
    summary("list the options (generate the request again)", &list);
    summary(
        "apply a decision (up to the next decision, its listing included)",
        &apply_t,
    );
    println!(
        "allocations when applying a decision: mean {} blocks, {} bytes",
        apply_blocks / points,
        apply_bytes / points
    );
    if mismatched > 0 {
        println!("warning: {mismatched} requests generated again with another number of options");
    }
    Ok(())
}

/// The recorded games, one by one: only one stays in memory as JSON at a time.
fn read_records(path: &Path) -> Result<impl Iterator<Item = Result<Value, String>>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reader: Box<dyn BufRead> = if path.extension().is_some_and(|e| e == "gz") {
        Box::new(BufReader::new(flate2::read::GzDecoder::new(file)))
    } else {
        Box::new(BufReader::new(file))
    };
    let name = path.display().to_string();
    Ok(reader.lines().enumerate().map(move |(i, line)| {
        let line = line.map_err(|e| format!("{name}: line {}: {e}", i + 1))?;
        serde_json::from_str(&line).map_err(|e| format!("{name}: line {}: {e}", i + 1))
    }))
}

/// The "not ported" panic is the expected end of the preparation: it does not dirty the output.
fn quiet_not_ported() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .unwrap_or("");
        if !msg.starts_with("not ported") {
            default(info);
        }
    }));
}

fn main_inner() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (mut secs, mut diag, mut file) = (5.0, false, DEFAULT_FILE.to_string());
    let (mut events, mut mesa) = (false, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--diag" => diag = true,
            "--mesa" => mesa = true,
            "--events" => events = true,
            "--secs" => {
                secs = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or("--secs needs a number")?
            }
            _ if a.starts_with("--") => return Err(format!("unknown option {a}")),
            _ => file = a,
        }
    }
    quiet_not_ported();
    let heroes = goa2::data::heroes().map_err(|e| e.to_string())?;
    let mut games = Vec::new();
    if mesa {
        for (p, line) in prepare_tables(&heroes)? {
            println!("{line}");
            games.push(p);
        }
        let decisions: usize = games.iter().map(|p| p.answers.len()).sum();
        println!(
            "tables: {} complete games, {decisions} decisions",
            games.len()
        );
    } else {
        for rec in read_records(Path::new(&file))? {
            games.push(prepare(&heroes, &rec?)?);
        }
        let (covered, total): (usize, usize) = games
            .iter()
            .fold((0, 0), |(c, t), p| (c + p.answers.len(), t + p.total));
        for p in &games {
            println!(
                "seed {}: {} of {} decisions, round {} of {}; {}",
                p.seed,
                p.answers.len(),
                p.total,
                p.round,
                p.py_rounds,
                p.stop
            );
        }
        println!(
            "coverage: {covered} of {total} decisions ({:.1}%), {} of {} complete games",
            100.0 * covered as f64 / total.max(1) as f64,
            games.iter().filter(|p| p.complete).count(),
            games.len()
        );
    }
    if diag {
        diagnose(&games)
    } else {
        measure(&games, secs, events)
    }
}

fn main() {
    if let Err(e) = main_inner() {
        eprintln!("benchmark: {e}");
        std::process::exit(1);
    }
}
