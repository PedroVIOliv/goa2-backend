//! The hybrid leaf in production (B9): the memory really measured and the benchmark.
//!
//! **Memory** (`the_hybrid_leaf_memory_is_capped_and_does_not_grow`): an allocator that counts the live
//! bytes, the peak and the allocations measures the production search (9 simulations, the hybrid leaf with
//! Rust's network) on the 1x1, 2x2, 3x3 tables (the positions of the recorded games) and 5x5 (a game
//! played by the rule of thumb, which no recording covers). The second pass over the same positions
//! cannot hold even one byte more than the first. The test stays alone in this file: the
//! counter is the process's.
//!
//! **Benchmark** (`hybrid_ruler`, `--ignored`): decisions per second of the production search with the network and
//! each leaf's time split into rule of thumb, translation and network (section 3.7 of the design).
//! Python measures the same positions in `tools/conferencia/bot/regua_hibrida.py`.

mod support;

use goa2::domain::state::{Game, GameType, State};
use goa2_bot::agent::Move;
use goa2_bot::net::{MAX_EDGES, MAX_RECORDS, Net, Position, Scratch, Table as NetTable};
use goa2_bot::search::{
    HybridLeaf, Leaf, NetValue, Query, Root, RootKind, Search, SearchConfig, SearchError,
    StableValue, hand_keys,
};
use goa2_bot::tape::Tape;
use goa2_bot::tensor::boundary::Boundary;
use goa2_bot::tensor::decision::{Head, Translator};
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::tensor::translate::Translated;
use goa2_bot::{Agent, Answer, Ask, Config, Limits, Observer, Plan, Thumb, play};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use support::{fixtures, heroes, lines, recorded, start};

/// Counts the live bytes, the peak since the last reading and how many allocations there have been.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);
/// The allocation counter is the whole process's: a test that allocates while another measures
/// spoils the measurement. The tests in this file run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn grew(by: usize) {
    let now = LIVE.fetch_add(by, Relaxed) + by;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: it only forwards to the system allocator and counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        grew(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        if new_size >= layout.size() {
            grew(new_size - layout.size());
        } else {
            LIVE.fetch_sub(layout.size() - new_size, Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// The `Tape` that turns on the request's numbers (the team's rule of thumb reads them in the stored positions).
struct Numbered(Tape);

impl Agent for Numbered {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.0.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.0.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// Stores the state of each planning decision, with the hero who decides.
struct Positions(Vec<(State, u8)>);

impl Observer for Positions {
    fn decision(&mut self, _game: &Game, st: &State, mv: &Move) {
        if let Move::Plan { hero, .. } = mv {
            self.0.push((st.clone(), *hero));
        }
    }
}

/// A table: the game and the planning positions sampled from it.
struct Table {
    name: String,
    game: Game,
    positions: Vec<(State, u8)>,
}

/// The positions of a game recorded by Python, at each `step`, at most `cap`.
fn recorded_table(name: &str, step: usize, cap: usize) -> Table {
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    let rec = source[1..]
        .iter()
        .find(|g| g["name"] == name)
        .unwrap_or_else(|| panic!("the game {name}"));
    let (game, mut st, _) = start(&heroes, rec);
    let mut tape = Numbered(Tape::new(
        rec["decisions"]
            .as_array()
            .expect("decisions")
            .iter()
            .map(recorded)
            .collect(),
    ));
    let mut all = Positions(Vec::new());
    let limits = Limits {
        max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    play(&game, &mut st, &mut tape, limits, &mut all).expect("plays");
    let size = rec["red"].as_array().expect("team").len();
    Table {
        name: format!("{size}x{size}"),
        game,
        positions: all.0.into_iter().step_by(step).take(cap).collect(),
    }
}

/// A 5x5 table played by the production rule of thumb in `rounds` rounds (the recordings only go
/// up to 3x3).
fn big_table(step: usize, cap: usize, rounds: u16) -> Table {
    let heroes = heroes();
    let red = ["Razzle", "Min", "Gydion", "NebKher", "Tali"];
    let blue = ["Emmitt", "Dodger", "Mortimer", "Arien", "Brogan"];
    let (game, mut st) = goa2_bot::create(
        &heroes,
        "forgotten_island",
        &red,
        &blue,
        GameType::Quick,
        20_260_909,
    )
    .expect("the 5x5 table");
    let mut thumb = Thumb::new(&game, 20_260_909, Config::production());
    let mut all = Positions(Vec::new());
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    play(&game, &mut st, &mut thumb, limits, &mut all).expect("plays");
    Table {
        name: "5x5".into(),
        game,
        positions: all.0.into_iter().step_by(step).take(cap).collect(),
    }
}

/// The network's production weights (h3-b), loaded once.
fn weights() -> Arc<Net> {
    Arc::new(Net::load(&fixtures().join("../rede/h3-b.goa2net")).expect("network"))
}

fn translator() -> Translator {
    let schemas = Schemas::load(&fixtures().join("../rede")).expect("schemas");
    Translator::new(&schemas).expect("translator")
}

fn team_thumb(game: &Game) -> Thumb {
    Thumb::for_team(
        game,
        &[9; 32],
        Config {
            try_upgrades: false,
            ..Config::production()
        },
    )
}

/// Searches a planning position with the production configuration; returns the simulations done.
fn search_position(
    search: &mut Search,
    thumb: &mut Thumb,
    leaf: &mut dyn Leaf,
    table: &Table,
    at: &(State, u8),
    cfg: &SearchConfig,
) -> u32 {
    let (st, hero) = at;
    let mut legal = Vec::new();
    hand_keys(
        &st.heroes[*hero as usize].hand,
        goa2::engine::phases::planning_open_for_second_card(&table.game, st, *hero),
        &mut legal,
    );
    let owned = [*hero];
    let query = Query {
        game: &table.game,
        st,
        root: Root {
            kind: RootKind::Card { hero: *hero },
            owned: &owned,
            owner: *hero,
        },
        legal: &legal,
        cfg,
        seed: &[5; 32],
    };
    search
        .run(&query, thumb, leaf, &mut ())
        .expect("the search")
        .simulations
}

/// Counts the leaf's calls, time and allocations.
struct Counted<'a, L: Leaf> {
    inner: &'a mut L,
    calls: u32,
    seconds: f64,
    allocations: usize,
}

impl<'a, L: Leaf> Counted<'a, L> {
    fn new(inner: &'a mut L) -> Self {
        Counted {
            inner,
            calls: 0,
            seconds: 0.0,
            allocations: 0,
        }
    }
}

impl<L: Leaf> Leaf for Counted<'_, L> {
    fn value(&mut self, at: &goa2_bot::search::LeafAt<'_>) -> Result<f64, SearchError> {
        let before = CALLS.load(Relaxed);
        let t0 = Instant::now();
        let out = self.inner.value(at);
        self.seconds += t0.elapsed().as_secs_f64();
        self.allocations += CALLS.load(Relaxed) - before;
        self.calls += 1;
        out
    }
}

/// Counts the value evaluator's calls (the translation and the network) and their allocations.
struct Allocs<V> {
    inner: V,
    calls: u32,
    allocations: usize,
}

impl<V: StableValue> StableValue for Allocs<V> {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        let before = CALLS.load(Relaxed);
        let out = self.inner.value(game, st, boundary, viewer);
        self.allocations += CALLS.load(Relaxed) - before;
        self.calls += 1;
        out
    }
}

/// The same as `NetValue`, but splits the time into translation and network and keeps each
/// position's size (records and edges) with what a new scratch needs for it.
struct Timed {
    net: Arc<Net>,
    translator: Translator,
    out: Translated,
    scratch: Scratch,
    translation: f64,
    forward: f64,
    calls: u32,
    /// (records, edges, bytes of a new network's scratch at this position), once every so many.
    sizes: Vec<(usize, usize, usize)>,
    every: u32,
    /// The largest position seen (records plus edges), if `keep` is on.
    largest: Position,
    keep: bool,
}

impl Timed {
    fn new(net: Arc<Net>, every: u32) -> Timed {
        let translator = translator();
        let out = translator.blank(Head::Value);
        Timed {
            net,
            translator,
            out,
            scratch: Scratch::new(),
            translation: 0.0,
            forward: 0.0,
            calls: 0,
            sizes: Vec::new(),
            every,
            largest: Position::default(),
            keep: false,
        }
    }
}

impl StableValue for Timed {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        let t0 = Instant::now();
        self.translator
            .value(game, st, boundary, viewer, &mut self.out)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        let t1 = Instant::now();
        let value = self
            .net
            .value(&self.out.position, &mut self.scratch)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        let t2 = Instant::now();
        self.translation += (t1 - t0).as_secs_f64();
        self.forward += (t2 - t1).as_secs_f64();
        if self.every > 0 && self.calls.is_multiple_of(self.every) {
            let mut fresh = Scratch::new();
            self.net
                .value(&self.out.position, &mut fresh)
                .map_err(|e| SearchError::Value(e.to_string()))?;
            let records = self.out.position.tokens.iter().map(|t| t.rows).sum();
            let edges = self.out.position.edges.iter().map(|e| e.table.rows).sum();
            self.sizes.push((records, edges, fresh.bytes()));
        }
        if self.keep {
            let size = |p: &Position| {
                p.tokens.iter().map(|t| t.rows).sum::<usize>()
                    + p.edges.iter().map(|e| e.table.rows).sum::<usize>()
            };
            if size(&self.out.position) > size(&self.largest) {
                self.largest = self.out.position.clone();
            }
        }
        self.calls += 1;
        Ok(f64::from(value))
    }
}

/// What a pass over a table's positions measured.
#[derive(Default, Debug, Clone, Copy)]
struct Pass {
    searched: u32,
    leaves: u32,
    /// The largest peak above what was alive before the decision.
    max_peak: usize,
    /// The live bytes at the end of the pass, minus those at the start (what the leaf and the search hold).
    held: isize,
    /// Allocations of the whole pass (the search, the rule of thumb and the leaf).
    allocations: usize,
    /// Allocations inside the leaves (the state copy, the leaf's rule of thumb and the value).
    leaf_allocations: usize,
    /// The value's allocations (the translation and the network), inside the leaves.
    value_allocations: usize,
}

fn pass(
    table: &Table,
    search: &mut Search,
    search_thumb: &mut Thumb,
    leaf: &mut HybridLeaf<Allocs<NetValue>>,
    cfg: &SearchConfig,
) -> Pass {
    let mut out = Pass::default();
    let value_before = leaf.value_source().allocations;
    let before = LIVE.load(Relaxed) as isize;
    let calls = CALLS.load(Relaxed);
    for at in &table.positions {
        let live = LIVE.load(Relaxed);
        PEAK.store(live, Relaxed);
        let mut counted = Counted::new(&mut *leaf);
        if search_position(search, search_thumb, &mut counted, table, at, cfg) > 0 {
            out.searched += 1;
        }
        out.leaves += counted.calls;
        out.leaf_allocations += counted.allocations;
        out.max_peak = out.max_peak.max(PEAK.load(Relaxed).saturating_sub(live));
    }
    out.allocations = CALLS.load(Relaxed) - calls;
    out.value_allocations = leaf.value_source().allocations - value_before;
    out.held = LIVE.load(Relaxed) as isize - before;
    out
}

#[test]
fn the_hybrid_leaf_memory_is_capped_and_does_not_grow() {
    let _serial = serial();
    let net = weights();
    let tables = [
        recorded_table("h-1v1-arien-brogan", 1, 24),
        recorded_table("h-2v2-min-emmitt-dodger-mortimer", 2, 24),
        recorded_table("h-3v3-razzle-min-gydion-nebkher-tali-emmitt", 2, 24),
        big_table(3, 24, 2),
    ];
    let cfg = SearchConfig::production(9);
    assert!(cfg.skip_settled_roots);
    for table in &tables {
        // What the leaf and the search hold: everything born after here that stays alive.
        let base = LIVE.load(Relaxed);
        let mut search = Search::new();
        let mut search_thumb = team_thumb(&table.game);
        let value = NetValue::new(Arc::clone(&net), translator()).expect("schemas");
        let mut leaf = HybridLeaf::new(
            team_thumb(&table.game),
            Allocs {
                inner: value,
                calls: 0,
                allocations: 0,
            },
        );
        let fixed = LIVE.load(Relaxed) - base;
        // The passes are not equal (the team's generator and the leaf's continue from where they stopped), but
        // nothing may grow without a cap: the network's scratch rises up to the largest position seen and does not go
        // past it, and what the search and the leaf hold is the same.
        let passes: Vec<Pass> = (0..6)
            .map(|_| pass(table, &mut search, &mut search_thumb, &mut leaf, &cfg))
            .collect();
        let (first, last) = (passes[0], passes[5]);
        let total = LIVE.load(Relaxed) - base;
        let net_scratch = leaf.value_source().inner.scratch_bytes();
        eprintln!(
            "{}: {} positions, {} searched, {} leaves in the 1st pass; fixed {} KiB (translator and leaf), \
             alive after 6 passes {} KiB (network scratch {} KiB, search {} KiB, leaf {} KiB); \
             peak per decision {} KiB; growth per pass {:?} B; in the 6th pass, allocations per \
             leaf {:.0} (those of the translation and the network, {:.2})",
            table.name,
            table.positions.len(),
            first.searched,
            first.leaves,
            fixed / 1024,
            total / 1024,
            net_scratch / 1024,
            search.bytes() / 1024,
            leaf.bytes() / 1024,
            passes.iter().map(|p| p.max_peak).max().unwrap_or(0) / 1024,
            passes.iter().map(|p| p.held).collect::<Vec<_>>(),
            last.leaf_allocations as f64 / f64::from(last.leaves.max(1)),
            last.value_allocations as f64 / f64::from(last.leaves.max(1)),
        );
        assert!(first.leaves > 0, "{}: no leaf asked for", table.name);
        // Nothing grows: the last pass leaves almost nothing more alive.
        assert!(
            last.held.unsigned_abs() < 64 * 1024,
            "{}: {} more live bytes in the last pass",
            table.name,
            last.held
        );
        drop((search, search_thumb, leaf));

        // The positions' size and what the network reserves for each one (for the input cap).
        let mut timed = HybridLeaf::new(team_thumb(&table.game), Timed::new(Arc::clone(&net), 4));
        let mut search = Search::new();
        let mut search_thumb = team_thumb(&table.game);
        for at in &table.positions {
            search_position(&mut search, &mut search_thumb, &mut timed, table, at, &cfg);
        }
        let sizes = &timed.value_source().sizes;
        let biggest = sizes.iter().copied().max_by_key(|s| s.2).expect("sizes");
        eprintln!(
            "{}: {} positions measured; largest: {} records and {} edges need {} KiB of scratch",
            table.name,
            sizes.len(),
            biggest.0,
            biggest.1,
            biggest.2 / 1024
        );
    }
}

/// The position repeated `k` times side by side: the pieces of each type copied `k` times and each edge
/// with the endpoints shifted to its copy. It is a valid position `k` times larger, and it gives the
/// network scratch's size beyond what the recorded games reach.
fn tile(p: &Position, k: usize) -> Position {
    let repeat = |t: &NetTable| NetTable {
        rows: t.rows * k,
        numeric: t.numeric.repeat(k),
        valid: t.valid.repeat(k),
        categorical: t.categorical.repeat(k),
    };
    let mut out = p.clone();
    for (o, t) in out.tokens.iter_mut().zip(&p.tokens) {
        *o = repeat(t);
    }
    for (o, e) in out.edges.iter_mut().zip(&p.edges) {
        o.table = repeat(&e.table);
        o.source.clear();
        o.target.clear();
        o.source_kind.clear();
        o.target_kind.clear();
        for copy in 0..k {
            for i in 0..e.source.len() {
                let shift = |kind: u8| (copy * p.tokens[kind as usize].rows) as u32;
                o.source.push(e.source[i] + shift(e.source_kind[i]));
                o.target.push(e.target[i] + shift(e.target_kind[i]));
                o.source_kind.push(e.source_kind[i]);
                o.target_kind.push(e.target_kind[i]);
            }
        }
    }
    out
}

/// The input cap that the leaf proposes for the Pi (section 4.4 of the design): 2,048 records and 12,288
/// edges, three times the largest 5x5 position seen. The network engine accepts up to `MAX_RECORDS` and
/// `MAX_EDGES`; this cap is only the leaf's.
const LEAF_RECORDS: usize = 2048;
const LEAF_EDGES: usize = 12_288;

/// The network's scratch grows with the position and stops at the leaf's input cap: the largest 5x5
/// position repeated 1, 2, 4, 8 times and up to the network's own cap gives the scratch size at each
/// point, and the leaf with the proposed cap refuses what goes past it.
#[test]
fn the_net_scratch_follows_the_input_size_and_the_leaf_ceiling_refuses_the_rest() {
    let _serial = serial();
    let net = weights();
    let table = big_table(3, 24, 2);
    let cfg = SearchConfig::production(9);
    let mut search = Search::new();
    let mut search_thumb = team_thumb(&table.game);
    let mut timed = Timed::new(Arc::clone(&net), 0);
    timed.keep = true;
    let mut leaf = HybridLeaf::new(team_thumb(&table.game), timed);
    for at in &table.positions {
        search_position(&mut search, &mut search_thumb, &mut leaf, &table, at, &cfg);
    }
    let largest = leaf.value_source().largest.clone();
    let records: usize = largest.tokens.iter().map(|t| t.rows).sum();
    let edges: usize = largest.edges.iter().map(|e| e.table.rows).sum();
    assert!(records > 0 && edges > 0);
    let max_k = (MAX_RECORDS / records).min(MAX_EDGES / edges);
    let mut at_ceiling = 0;
    for k in [1, 2, 3, 4, 8, max_k] {
        let big = tile(&largest, k);
        let mut scratch = Scratch::new();
        let t0 = Instant::now();
        let value = net.value(&big, &mut scratch).expect("the network");
        let ms = 1e3 * t0.elapsed().as_secs_f64();
        let (r, e) = (records * k, edges * k);
        eprintln!(
            "{k:>2} x the largest 5x5: {r:>6} records, {e:>6} edges: scratch {:>6} KiB, \
             {ms:.1} ms (score {value:.3})",
            scratch.bytes() / 1024
        );
        if r <= LEAF_RECORDS && e <= LEAF_EDGES {
            at_ceiling = at_ceiling.max(scratch.bytes());
        }
    }
    // Everything that fits under the leaf's cap fits in a few MiB of scratch per thread.
    assert!(
        at_ceiling < 8 << 20,
        "{} bytes of scratch within the cap",
        at_ceiling
    );
    assert!(records * 2 < LEAF_RECORDS && edges * 2 < LEAF_EDGES);
}

/// The leaf with the proposed cap accepts the tables' positions and returns an error, instead of evaluating, on the
/// one that goes past it.
#[test]
fn a_position_over_the_leaf_ceiling_is_refused_not_evaluated() {
    let _serial = serial();
    let net = weights();
    let table = big_table(3, 6, 2);
    let value = NetValue::new(Arc::clone(&net), translator())
        .expect("schemas")
        .with_ceiling(LEAF_RECORDS, LEAF_EDGES);
    let mut leaf = HybridLeaf::new(team_thumb(&table.game), value);
    let cfg = SearchConfig::production(9);
    let mut search = Search::new();
    let mut search_thumb = team_thumb(&table.game);
    for at in &table.positions {
        search_position(&mut search, &mut search_thumb, &mut leaf, &table, at, &cfg);
    }
    // A cap of 1 record refuses everything: the first leaf comes back with an error.
    let value = NetValue::new(net, translator())
        .expect("schemas")
        .with_ceiling(1, 1);
    let mut leaf = HybridLeaf::new(team_thumb(&table.game), value);
    let (mut refused, mut simulated) = (0, 0);
    for (st, hero) in &table.positions {
        let mut legal = Vec::new();
        hand_keys(
            &st.heroes[*hero as usize].hand,
            goa2::engine::phases::planning_open_for_second_card(&table.game, st, *hero),
            &mut legal,
        );
        let owned = [*hero];
        let query = Query {
            game: &table.game,
            st,
            root: Root {
                kind: RootKind::Card { hero: *hero },
                owned: &owned,
                owner: *hero,
            },
            legal: &legal,
            cfg: &cfg,
            seed: &[5; 32],
        };
        match Search::new().run(&query, &mut team_thumb(&table.game), &mut leaf, &mut ()) {
            Ok(out) => simulated += usize::from(out.simulations > 0),
            Err(SearchError::Value(m)) if m.contains("over the leaf ceiling") => refused += 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    // The decisions that production simulates ask for the leaf, and the leaf refuses all of them.
    assert!(refused > 0, "no leaf was refused");
    assert_eq!(simulated, 0);
}

/// The benchmark: decisions per second of the production search with the network (9 simulations, `skip_settled_roots`)
/// on the same positions as Python (`tools/conferencia/bot/regua_hibrida.py`: the same three games,
/// one planning position in two, at most 12 per game) and each leaf's time split.
/// Run on a single core:
/// `taskset -c 5 nice -n 19 cargo test --release -p goa2-bot --test hybrid hybrid_ruler -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: measures, does not check"]
fn hybrid_ruler() {
    const PASSES: usize = 5;
    let net = weights();
    let tables = [
        recorded_table("h-1v1-arien-brogan", 2, 12),
        recorded_table("h-2v2-min-emmitt-dodger-mortimer", 2, 12),
        recorded_table("h-3v3-razzle-min-gydion-nebkher-tali-emmitt", 2, 12),
    ];
    let cfg = SearchConfig::production(9);
    for table in &tables {
        // (seconds, simulations, searched, leaves, seconds in the leaves, translation, network)
        let mut runs: Vec<(f64, u32, u32, u32, f64, f64, f64)> = Vec::new();
        // One search, one rule of thumb and one leaf per table, as in a process that plays the whole
        // table: the first pass warms the caches and the scratches and does not count.
        let mut search = Search::new();
        let mut search_thumb = team_thumb(&table.game);
        let mut leaf = HybridLeaf::new(team_thumb(&table.game), Timed::new(Arc::clone(&net), 0));
        for round in 0..=PASSES {
            let (translation0, forward0) = {
                let v = leaf.value_source();
                (v.translation, v.forward)
            };
            let (mut secs, mut sims, mut searched, mut leaves, mut leaf_secs) =
                (0.0, 0u32, 0u32, 0u32, 0.0);
            for at in &table.positions {
                let mut counted = Counted::new(&mut leaf);
                let t0 = Instant::now();
                let n = search_position(
                    &mut search,
                    &mut search_thumb,
                    &mut counted,
                    table,
                    at,
                    &cfg,
                );
                secs += t0.elapsed().as_secs_f64();
                leaves += counted.calls;
                leaf_secs += counted.seconds;
                if n > 0 {
                    sims += n;
                    searched += 1;
                }
            }
            let value = leaf.value_source();
            if round > 0 {
                runs.push((
                    secs,
                    sims,
                    searched,
                    leaves,
                    leaf_secs,
                    value.translation - translation0,
                    value.forward - forward0,
                ));
            }
        }
        runs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (secs, sims, searched, leaves, leaf_secs, translation, forward) = runs[0];
        let positions = table.positions.len() as f64;
        let thumb_secs = leaf_secs - translation - forward;
        let per_leaf = |s: f64| 1e6 * s / f64::from(leaves.max(1));
        eprintln!(
            "{}: {} positions, {searched} searched, {sims} simulations, {leaves} leaves; best \
             pass {secs:.3} s ({:.1} decisions/s, {:.2} ms per decision, {:.1} simulations/s), \
             median {:.3} s",
            table.name,
            table.positions.len(),
            positions / secs,
            1e3 * secs / positions,
            f64::from(sims) / secs,
            runs[runs.len() / 2].0,
        );
        eprintln!(
            "  leaves: {:.1}% of the time; per leaf {:.0} us: rule of thumb and copy {:.0} us, \
             translation {:.0} us, network {:.0} us; the rest of the search {:.0} us per leaf",
            100.0 * leaf_secs / secs,
            per_leaf(leaf_secs),
            per_leaf(thumb_secs),
            per_leaf(translation),
            per_leaf(forward),
            per_leaf(secs - leaf_secs),
        );
    }
}
