//! The search's memory (B8, item 5): the tree has a cap, the allocations are reused between
//! decisions and nothing grows with the number of decisions.
//!
//! An allocator that counts the live bytes and the peak measures the real search, not the count the search
//! makes of itself. The position is the recorded 3v3 game's (the heaviest: six heroes, 32 simulations of 2
//! rounds per decision, in all the decisions, not only those production simulates). The test has to
//! stay alone in this file: the counter is the process's.

mod support;

use goa2::domain::state::{Game, State};
use goa2_bot::search::{
    Key, Material, Query, Root, RootKind, Search, SearchConfig, hand_keys, request_keys,
};
use goa2_bot::tape::Tape;
use goa2_bot::{Agent, Answer, Ask, Config, Limits, MoveLog, Plan, Thumb, play};
use serde_json::Value;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use support::{heroes, lines, recorded, start};

/// Counts the live bytes and the peak since the last peak reading.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(by: usize) {
    let now = LIVE.fetch_add(by, Relaxed) + by;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: it only forwards to the system allocator and counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        grew(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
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

/// What a pass through the game measured.
#[derive(Default, Debug, Clone, Copy)]
struct Pass {
    decisions: u32,
    max_nodes: usize,
    /// The largest peak above what was alive before the decision (the tree, the workspaces and each simulation's
    /// drawn world).
    max_peak: usize,
    /// What the search holds between decisions (the tree and the workspaces), at the end of the pass.
    held: usize,
    /// The live bytes at the end of the pass, minus those at the start.
    live_growth: isize,
}

struct Measure<'a> {
    tape: Tape,
    decisions: &'a [Value],
    thumb: Thumb,
    search: &'a mut Search,
    cfg: SearchConfig,
    pass: Pass,
}

impl Measure<'_> {
    fn search_decision(&mut self, game: &Game, st: &State, root: Root<'_>, legal: &[Key]) {
        let live = LIVE.load(Relaxed);
        PEAK.store(live, Relaxed);
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg: &self.cfg,
            seed: &[7; 32],
        };
        self.search
            .run(&query, &mut self.thumb, &mut Material, &mut ())
            .expect("the search");
        let peak = PEAK.load(Relaxed).saturating_sub(live);
        self.pass.decisions += 1;
        self.pass.max_peak = self.pass.max_peak.max(peak);
        let (nodes, _) = self.search.tree_size();
        assert!(
            nodes <= self.cfg.iterations as usize + 1,
            "{nodes} nodes for {} simulations",
            self.cfg.iterations
        );
        self.pass.max_nodes = self.pass.max_nodes.max(nodes);
    }
}

impl Agent for Measure<'_> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let decisions = self.decisions;
        let rec = &decisions[self.tape.played()];
        if rec["tipo"] == "search" && rec["kind"] == "CARD" {
            let mut legal = Vec::new();
            hand_keys(
                &st.heroes[hero as usize].hand,
                goa2::engine::phases::planning_open_for_second_card(game, st, hero),
                &mut legal,
            );
            let owned = [hero];
            let root = Root {
                kind: RootKind::Card { hero },
                owned: &owned,
                owner: hero,
            };
            self.search_decision(game, st, root, &legal);
        }
        self.tape.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let decisions = self.decisions;
        let rec = &decisions[self.tape.played()];
        if rec["tipo"] == "search" && rec["kind"] == "INPUT" {
            let mut legal = Vec::new();
            request_keys(ask.request, &mut legal);
            let root = Root {
                kind: RootKind::Input {
                    kind: ask.request.kind,
                    player: ask.request.player,
                },
                owned: ask.owned,
                owner: ask.owner,
            };
            self.search_decision(game, st, root, &legal);
        }
        self.tape.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// A pass through game `rec` with the same `search` (its allocations come from the previous pass).
fn pass(rec: &Value, search: &mut Search, iterations: u32) -> Pass {
    let (game, mut st, _) = start(&heroes(), rec);
    let decisions = rec["decisions"].as_array().expect("decisions");
    let config = Config {
        try_upgrades: false,
        ..Config::production()
    };
    let mut cfg = SearchConfig::production(iterations);
    cfg.skip_settled_roots = false;
    let mut measure = Measure {
        tape: Tape::new(decisions.iter().map(recorded).collect()),
        decisions,
        thumb: Thumb::for_team(&game, &[3; 32], config),
        search,
        cfg,
        pass: Pass::default(),
    };
    let limits = Limits {
        max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    let mut log = MoveLog::default();
    let before = LIVE.load(Relaxed);
    play(&game, &mut st, &mut measure, limits, &mut log).expect("the game");
    let mut out = measure.pass;
    drop(measure.thumb);
    out.held = measure.search.bytes();
    out.live_growth = LIVE.load(Relaxed) as isize - before as isize;
    out
}

#[test]
fn the_search_memory_is_capped_and_does_not_grow_with_the_decisions() {
    let games = lines("busca-material.jsonl.gz");
    let rec = games[1..]
        .iter()
        .find(|g| g["name"].as_str().is_some_and(|n| n.starts_with("m-3v3")))
        .expect("the 3v3 game");
    let mut search = Search::new();
    // 32 simulations in 3v3 (the section 3.7 measurement), three passes through the same game.
    let first = pass(rec, &mut search, 32);
    let second = pass(rec, &mut search, 32);
    let third = pass(rec, &mut search, 32);
    let (_, tree_bytes) = search.tree_size();
    eprintln!(
        "memory: {} decisions of 32 simulations in 3v3: at most {} nodes ({tree_bytes} bytes of \
         tree), peak of {} KiB above what was alive, the search holds {} KiB between the \
         decisions; passes: {first:?} {second:?} {third:?}",
        first.decisions,
        first.max_nodes,
        first.max_peak / 1024,
        first.held / 1024,
    );
    assert!(first.decisions > 100, "only {} decisions", first.decisions);
    assert_eq!(first.decisions, second.decisions);
    // The cap: 33 nodes, and the search holds no more than 64 KiB between decisions.
    assert!(first.max_nodes <= 33);
    assert!(first.held <= 64 * 1024, "{} bytes", first.held);
    // Nothing grows: the next two passes ask for the same and nothing stays alive beyond that.
    assert_eq!(first.held, second.held);
    assert_eq!(second.held, third.held);
    assert_eq!(second.max_peak, third.max_peak);
    assert_eq!(second.live_growth, third.live_growth);
    assert!(
        second.live_growth.unsigned_abs() < 64 * 1024,
        "{} more live bytes",
        second.live_growth
    );
}
