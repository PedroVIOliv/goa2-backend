//! B4: the translation of the position to the network's tensors, bit by bit against what Python recorded.
//!
//! Each B0 game that has an `.npz` is redone by the conductor, following the recorded moves. At each
//! decision that Python recorded (with 2 or more candidates) the translator builds the move head's row
//! and it is compared, tensor by tensor, with the next row of `policy-*.npz`; at each stable
//! boundary the tracker finds, the value row of each hero who decided is
//! compared with the next of `value-*.npz`. A difference flags the game, the decision, the tensor, the
//! index (and the schema column) and where it must come from: the view, the topology (the map), the
//! request's numbers or the translation itself.

mod support;

use goa2::domain::state::{Game, State};
use goa2::domain::wire::Events;
use goa2::engine::ReqKind;
use goa2_bot::agent::{Answer, Move, Plan};
use goa2_bot::npz::{Array, Data, read_npz};
use goa2_bot::record::{Row, split_rows};
use goa2_bot::tape::Tape;
use goa2_bot::tensor::boundary::Tracker;
use goa2_bot::tensor::decision::{Decision, Head, Translator};
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::tensor::translate::{Snap, Translated};
use goa2_bot::{Limits, Observer, play};
use serde_json::Value;
use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};
use support::{fixtures, heroes, lines, meta, recorded, start};

fn schemas() -> Schemas {
    Schemas::load(&fixtures().join("../rede")).expect("schemas")
}

fn train_dir(dir: &str) -> PathBuf {
    fixtures().join("train").join(dir)
}

/// The recorded rows of a head (`policy` or `value`), in order, without the padding.
fn recorded_rows(dir: &str, head: &str) -> Vec<Row> {
    let mut files: Vec<PathBuf> = fs::read_dir(train_dir(dir))
        .expect("folder")
        .map(|e| e.expect("entry").path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(head) && n.ends_with(".npz"))
        })
        .collect();
    files.sort();
    let mut rows = Vec::new();
    for file in files {
        let arrays = read_npz(&fs::read(&file).expect("npz")).expect("zip");
        rows.extend(split_rows(&arrays).expect("rows"));
    }
    rows
}

/// Where a difference in that tensor must come from, for whoever investigates.
fn origin(key: &str) -> &'static str {
    let kind = key.split('/').nth(1).unwrap_or("");
    match key.split('/').next() {
        Some("t") => match kind {
            "TILE" | "ZONE" | "LANE" => "topology (the map) or the board view",
            _ => "the player's view",
        },
        Some("r") => match kind {
            "HEX_ADJACENT" | "TILE_IN_ZONE" | "ZONE_ADJACENT" | "ZONE_IN_LANE" => {
                "the topology (the map)"
            }
            "UNIT_TO_UNIT" => "the topology (neighborhood columns) or the view (positions)",
            _ => "the player's view",
        },
        Some("d") => "the request's numbers or the context translation",
        Some("c") => "the request's numbers, the view or the candidates' translation",
        Some("v") => "the boundary context's translation",
        _ => "the translation",
    }
}

/// The schema column that an index of a `[1, n, w]` tensor reads, if it can be known.
fn column(schemas: &Schemas, head: Head, key: &str, col: usize) -> String {
    let parts: Vec<&str> = key.split('/').collect();
    let record = match (parts.as_slice(), head) {
        (["t", kind, _], Head::Policy) => schemas.decision.tokens.iter().find(|r| r.kind == *kind),
        (["t", kind, _], Head::Value) => schemas.value.tokens.iter().find(|r| r.kind == *kind),
        (["r", kind, _], Head::Policy) => schemas
            .decision
            .relationships
            .iter()
            .find(|r| r.kind == *kind),
        (["r", kind, _], Head::Value) => {
            schemas.value.relationships.iter().find(|r| r.kind == *kind)
        }
        (["c", _], _) => None,
        _ => None,
    };
    let Some(record) = record else {
        return format!("column {col}");
    };
    let name = match parts.last().copied() {
        Some("numeric" | "numeric_valid") => {
            let numeric = record.numeric.len();
            if col < numeric {
                record.numeric[col].source.clone()
            } else {
                let mut left = col - numeric;
                let mut out = format!("hash+{left}");
                for h in &record.hashed {
                    if left < h.dimension {
                        out = format!("{} (hash, position {left})", h.source);
                        break;
                    }
                    left -= h.dimension;
                }
                out
            }
        }
        Some("categorical") => record
            .categorical
            .get(col)
            .map_or_else(|| format!("{col}"), |c| c.source.clone()),
        Some("references" | "reference_valid" | "reference_kind_indices") => record
            .references
            .get(col)
            .map_or_else(|| format!("{col}"), |c| c.source.clone()),
        _ => format!("{col}"),
    };
    format!("column {col} ({name})")
}

fn bits(a: &Array) -> Vec<u64> {
    match &a.data {
        Data::F32(v) => v.iter().map(|x| u64::from(x.to_bits())).collect(),
        Data::I64(v) => v.iter().map(|&x| x as u64).collect(),
        Data::Bool(v) => v.iter().map(|&x| u64::from(x)).collect(),
    }
}

fn show(a: &Array, i: usize) -> String {
    match &a.data {
        Data::F32(v) => format!("{} ({:#010x})", v[i], v[i].to_bits()),
        Data::I64(v) => v[i].to_string(),
        Data::Bool(v) => v[i].to_string(),
    }
}

/// The first difference between the translated row and the recorded one (`policy_targets` is a target, not a translation).
fn diff(schemas: &Schemas, head: Head, mine: &Row, theirs: &Row) -> Option<String> {
    let theirs: Vec<&(String, Array)> = theirs
        .iter()
        .filter(|(k, _)| k != "policy_targets")
        .collect();
    let names = |r: &[&(String, Array)]| r.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
    let mine: Vec<&(String, Array)> = mine.iter().collect();
    if names(&mine) != names(&theirs) {
        let (a, b) = (names(&mine), names(&theirs));
        let at = a
            .iter()
            .zip(&b)
            .position(|(x, y)| x != y)
            .unwrap_or(a.len().min(b.len()));
        return Some(format!(
            "the keys differ at position {at}: Rust {:?}, Python {:?}",
            a.get(at),
            b.get(at)
        ));
    }
    for ((key, a), (_, b)) in mine.iter().zip(&theirs) {
        if a.shape != b.shape {
            return Some(format!(
                "{key}: shape {:?} in Rust, {:?} in Python [{}]",
                a.shape,
                b.shape,
                origin(key)
            ));
        }
        let (x, y) = (bits(a), bits(b));
        if let Some(i) = x.iter().zip(&y).position(|(p, q)| p != q) {
            let width = a.shape.iter().skip(2).product::<usize>().max(1);
            let (row, col) = (i / width, i % width);
            return Some(format!(
                "{key}[0, {row}, {col}] {}: Rust {}, Python {} [probable origin: {}]",
                column(schemas, head, key, col),
                show(a, i),
                show(b, i),
                origin(key)
            ));
        }
    }
    None
}

/// The decision that Python records as a move row, if this move is one (`_HeuristicChoiceRecorder`):
/// the planning pass does not, the upgrade only when the rehearsal's score goes in the move (`note` has 5
/// fields), and a request without options does not.
fn decision_of<'a>(st: &'a State, mv: &Move, note: Option<&Value>) -> Option<Decision<'a>> {
    Some(match *mv {
        Move::Plan {
            plan: Plan::Pass, ..
        } => return None,
        Move::Plan { hero, .. } => Decision::Planning { hero },
        Move::Input {
            kind: ReqKind::UpgradePhase,
            answer: Answer::Upgrade { hero, .. },
            ..
        } => {
            if note.and_then(Value::as_array).is_none_or(|m| m.len() < 5) {
                return None;
            }
            Decision::Upgrade { hero }
        }
        Move::Input { hero, .. } => match st.request.as_ref() {
            Some(request) if !request.options.is_empty() => Decision::Input {
                owner: hero,
                request,
            },
            _ => return None,
        },
    })
}

/// Where two translated positions start to differ (table, row and column), for the message.
fn first_difference(a: &Translated, b: &Translated) -> String {
    use goa2_bot::net::Table;
    let table = |what: String, x: &Table, y: &Table| -> Option<String> {
        if x == y {
            return None;
        }
        if x.rows != y.rows {
            return Some(format!("{what}: {} rows against {}", x.rows, y.rows));
        }
        let at = |u: &[f32], v: &[f32]| {
            u.iter()
                .zip(v)
                .position(|(p, q)| p.to_bits() != q.to_bits())
        };
        if let Some(i) = at(&x.numeric, &y.numeric) {
            let width = x.numeric.len() / x.rows.max(1);
            return Some(format!(
                "{what}: row {}, numeric column {}: {} against {}",
                i / width.max(1),
                i % width.max(1),
                x.numeric[i],
                y.numeric[i]
            ));
        }
        if let Some(i) = x.valid.iter().zip(&y.valid).position(|(p, q)| p != q) {
            return Some(format!("{what}: validity mark {i}"));
        }
        let i = x
            .categorical
            .iter()
            .zip(&y.categorical)
            .position(|(p, q)| p != q);
        Some(format!("{what}: categorical column {i:?}"))
    };
    for (k, (x, y)) in a.position.tokens.iter().zip(&b.position.tokens).enumerate() {
        if let Some(d) = table(format!("piece {k}"), x, y) {
            return d;
        }
    }
    for (k, (x, y)) in a.position.edges.iter().zip(&b.position.edges).enumerate() {
        if let Some(d) = table(format!("edge {k}"), &x.table, &y.table) {
            return d;
        }
        if x != y {
            return format!("edge {k}: endpoints");
        }
    }
    if let Some(d) = table("context".into(), &a.position.context, &b.position.context) {
        return d;
    }
    for (k, (x, y)) in a.token_refs.iter().zip(&b.token_refs).enumerate() {
        if x != y {
            return format!("piece {k} references");
        }
    }
    for (k, (x, y)) in a.edge_refs.iter().zip(&b.edge_refs).enumerate() {
        if x != y {
            return format!("edge {k} references");
        }
    }
    "something else".into()
}

/// What accumulates in a game: the expected rows and what the translator found.
struct Conference<'a> {
    name: String,
    schemas: &'a Schemas,
    translator: &'a mut Translator,
    tracker: Option<Tracker>,
    out: Translated,
    /// The same value position through the JSON view path, the reference of the direct read.
    json_out: Translated,
    policy: Vec<Row>,
    value: Vec<Row>,
    /// Are there recorded rows to compare? In the games that only have a `meta.json` the test translates everything
    /// (no error, no `panic`) and only checks the row count that the `meta.json` keeps.
    compare: bool,
    /// The `meta.json["moves"]`: where Python noted the score of each rehearsed upgrade.
    notes: Vec<Value>,
    /// How many candidates a decision needs to have a row: the rule of thumb records from
    /// 2 (`len(legal) < 2` does not record); the search records every root, the single-option one too.
    min_candidates: usize,
    decisions: usize,
    policy_done: usize,
    value_done: usize,
    /// The value positions that the direct read and the JSON view translated.
    direct_equal: usize,
    arrays: usize,
    errors: Vec<String>,
}

impl Conference<'_> {
    fn fail(&mut self, text: String) {
        if self.errors.len() < 3 {
            self.errors.push(format!("{}: {text}", self.name));
        }
    }

    fn policy_row(&mut self, game: &Game, st: &State, mv: &Move) {
        let n = self.decisions;
        let Some(decision) = decision_of(st, mv, self.notes.get(n)) else {
            return;
        };
        let result = self.translator.policy(game, st, decision, &mut self.out);
        if let Err(e) = result {
            self.fail(format!("decision {n}: {e}"));
            return;
        }
        if self.out.position.candidates.table.rows < self.min_candidates {
            return;
        }
        let row = match self.translator.to_row(Head::Policy, &self.out) {
            Ok(row) => row,
            Err(e) => return self.fail(format!("decision {n}: {e}")),
        };
        if self.compare {
            let Some(theirs) = self.policy.get(self.policy_done) else {
                self.fail(format!("decision {n}: Rust translates one more move row"));
                return;
            };
            self.arrays += row.len();
            if let Some(why) = diff(self.schemas, Head::Policy, &row, theirs) {
                let at = self.policy_done;
                self.fail(format!("decision {n} (move row {at}, {mv:?}): {why}"));
            }
        }
        self.policy_done += 1;
    }

    fn values(&mut self, game: &Game, st: &State) {
        let Some(tracker) = self.tracker.as_mut() else {
            return;
        };
        let mut found: Vec<(goa2_bot::tensor::boundary::Boundary, Vec<u8>)> = Vec::new();
        let _ = tracker.observe::<()>(game, st, |boundary, viewers| {
            found.push((boundary, viewers.to_vec()));
            Ok(())
        });
        for (boundary, viewers) in found {
            for viewer in viewers {
                let k = self.value_done;
                self.value_done += 1;
                if let Err(e) = self
                    .translator
                    .value(game, st, &boundary, viewer, &mut self.out)
                {
                    self.fail(format!("boundary {boundary:?}, hero {viewer}: {e}"));
                    continue;
                }
                // The direct read of the `State` has to give the same position as the JSON view, at every
                // boundary of every game (besides the Python tensors, checked right below).
                match self
                    .translator
                    .value_json(game, st, &boundary, viewer, &mut self.json_out)
                {
                    Err(e) => {
                        self.fail(format!("boundary {boundary:?}, hero {viewer} (JSON): {e}"));
                    }
                    Ok(()) if self.out != self.json_out => self.fail(format!(
                        "boundary {boundary:?}, hero {viewer}: the direct read differs from the JSON view ({})",
                        first_difference(&self.out, &self.json_out)
                    )),
                    Ok(()) => self.direct_equal += 1,
                }
                let mut row = match self.translator.to_row(Head::Value, &self.out) {
                    Ok(row) => row,
                    Err(e) => {
                        self.fail(format!("{e}"));
                        continue;
                    }
                };
                let red = game.heroes[viewer as usize].team.name() == "RED";
                row.push((
                    "red".into(),
                    Array::new(vec![1], Data::Bool(vec![red])).expect("red"),
                ));
                if !self.compare {
                    continue;
                }
                let Some(theirs) = self.value.get(k) else {
                    self.fail(format!(
                        "boundary {boundary:?}: Rust translates one more value row"
                    ));
                    continue;
                };
                self.arrays += row.len();
                if let Some(why) = diff(self.schemas, Head::Value, &row, theirs) {
                    self.fail(format!(
                        "value row {k} (boundary {boundary:?}, hero {}): {why}",
                        game.heroes[viewer as usize].id
                    ));
                }
            }
        }
    }
}

impl Observer for Conference<'_> {
    const WATCH: bool = true;

    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let hero = match *mv {
            Move::Plan { hero, .. } | Move::Input { hero, .. } => hero,
        };
        if let Some(t) = self.tracker.as_mut() {
            t.viewer(hero);
        }
        self.policy_row(game, st, mv);
        self.decisions += 1;
    }

    fn step(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }

    fn settled(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }
}

/// Totals of a pass through the game files.
#[derive(Default, Debug)]
struct Totals {
    games: usize,
    policy: usize,
    value: usize,
    /// Value positions in which the direct read of the `State` gave the same as the JSON view.
    direct: usize,
    decisions: usize,
    arrays: usize,
    /// Games with only `meta.json`: translated whole, checked only by the row count.
    counted_only: usize,
}

fn conference(
    file: &str,
    only: Option<&str>,
    min_candidates: usize,
    totals: &mut Totals,
    translator: &mut Translator,
) {
    let heroes = heroes();
    let schemas = schemas();
    for rec in &lines(file)[1..] {
        let dir = rec["dir"].as_str().expect("folder");
        if only.is_some_and(|o| o != dir) {
            continue;
        }
        let compare = train_dir(dir).join("value-00000.npz").exists();
        let name = format!("{file} {dir}");
        let (game, mut st, _) = start(&heroes, rec);
        // The request only carries each option's numbers with the switch on (M3).
        st.events = Events::numbers_only();
        let mut tape = Tape::new(
            rec["decisions"]
                .as_array()
                .expect("decisions")
                .iter()
                .map(recorded)
                .collect(),
        );
        let meta = meta(dir);
        let (policy, value) = if compare {
            (recorded_rows(dir, "policy"), recorded_rows(dir, "value"))
        } else {
            (Vec::new(), Vec::new())
        };
        let policy_rows = meta["policy_rows"].as_u64().unwrap() as usize;
        let value_rows = meta["value_rows"].as_u64().unwrap() as usize;
        if compare {
            assert_eq!(policy.len(), policy_rows, "{name}");
            assert_eq!(value.len(), value_rows, "{name}");
        }
        let mut run = Conference {
            name: name.clone(),
            schemas: &schemas,
            tracker: Some(Tracker::new(&st)),
            out: translator.blank(Head::Policy),
            json_out: translator.blank(Head::Policy),
            policy,
            value,
            compare,
            notes: meta["moves"].as_array().cloned().unwrap_or_default(),
            min_candidates,
            decisions: 0,
            policy_done: 0,
            value_done: 0,
            direct_equal: 0,
            arrays: 0,
            errors: Vec::new(),
            translator,
        };
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        play(&game, &mut st, &mut tape, limits, &mut run).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            tape.mismatches.is_empty(),
            "{name}: {}",
            tape.mismatches.join("\n")
        );
        if run.policy_done != policy_rows {
            run.fail(format!(
                "Rust translated {} move rows, Python recorded {policy_rows}",
                run.policy_done
            ));
        }
        if run.value_done != value_rows {
            run.fail(format!(
                "Rust translated {} value rows, Python recorded {value_rows}",
                run.value_done
            ));
        }
        assert!(run.errors.is_empty(), "{}", run.errors.join("\n"));
        assert_eq!(run.direct_equal, run.value_done, "{name}");
        totals.games += 1;
        totals.direct += run.direct_equal;
        totals.policy += run.policy_done;
        totals.value += run.value_done;
        totals.decisions += run.decisions;
        totals.arrays += run.arrays;
        totals.counted_only += usize::from(!compare);
    }
}

#[test]
fn heuristic_games_translate_bit_for_bit() {
    let mut translator = Translator::new(&schemas()).expect("translator");
    let mut totals = Totals::default();
    conference(
        "regra-de-bolso.jsonl.gz",
        None,
        2,
        &mut totals,
        &mut translator,
    );
    eprintln!("rule of thumb: {totals:?}");
    // 7 with `.npz` (bit by bit) and 9 with only `meta.json` (translated and counted).
    assert_eq!(totals.games, 16);
    assert_eq!(totals.counted_only, 9);
    assert_eq!(totals.direct, totals.value);
}

#[test]
fn search_games_translate_bit_for_bit() {
    let mut translator = Translator::new(&schemas()).expect("translator");
    let mut totals = Totals::default();
    for file in ["busca-rede.jsonl.gz", "busca-material.jsonl.gz"] {
        conference(file, None, 1, &mut totals, &mut translator);
    }
    eprintln!("search: {totals:?}");
    // 2 with `.npz` (bit by bit) and 8 with only `meta.json` (translated and counted).
    assert_eq!(totals.games, 10);
    assert_eq!(totals.counted_only, 8);
    assert_eq!(totals.direct, totals.value);
}

/// The test sees: a single element changed (one bit) in any tensor of a recorded row is
/// found, with the tensor's name in the message. Without this, "no difference" could be just the test
/// not looking at a tensor.
#[test]
fn a_single_changed_element_is_found_in_every_array() {
    let schemas = schemas();
    for (head, file) in [(Head::Policy, "policy"), (Head::Value, "value")] {
        let rows = recorded_rows("0990001-1v1", file);
        let row: Row = rows[3]
            .iter()
            .filter(|(k, _)| k != "policy_targets")
            .cloned()
            .collect();
        assert!(diff(&schemas, head, &row, &row).is_none());
        let mut changed = 0;
        for k in 0..row.len() {
            if row[k].1.is_empty() {
                continue;
            }
            let mut mutated = row.clone();
            match &mut mutated[k].1.data {
                Data::F32(v) => v[0] = f32::from_bits(v[0].to_bits() ^ 1),
                Data::I64(v) => v[0] ^= 1,
                Data::Bool(v) => v[0] = !v[0],
            }
            let why = diff(&schemas, head, &mutated, &row)
                .unwrap_or_else(|| panic!("{file}: the change in {} went through", row[k].0));
            assert!(why.starts_with(&row[k].0), "{why}");
            changed += 1;
        }
        assert!(changed > 60, "{file}: only {changed} tensors with elements");
        eprintln!("{file}: {changed} tensors, one bit flipped in each, all found");
    }
}

// ---------------------------------------------------------------------------------------------
// The benchmark: translations per second and allocations per translation, on the same positions as the check.
// ---------------------------------------------------------------------------------------------

/// Counts the allocations (only the benchmark reads it; the rest of the test does not turn it on).
struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: it only forwards to the system allocator and counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

#[derive(Default)]
struct Cost {
    calls: usize,
    time: Duration,
    allocations: usize,
}

impl Cost {
    fn time_it<T>(&mut self, f: impl FnOnce() -> T) -> T {
        let before = ALLOCATIONS.load(Relaxed);
        let t = Instant::now();
        let out = f();
        self.time += t.elapsed();
        self.allocations += ALLOCATIONS.load(Relaxed) - before;
        self.calls += 1;
        out
    }

    fn add(&mut self, other: &Cost) {
        self.calls += other.calls;
        self.time += other.time;
        self.allocations += other.allocations;
    }

    fn show(&self, what: &str) -> String {
        let secs = self.time.as_secs_f64();
        format!(
            "{what}: {} translations, {:.1} per second, {:.1} us each, {:.1} allocations each",
            self.calls,
            self.calls as f64 / secs,
            1e6 * secs / self.calls as f64,
            self.allocations as f64 / self.calls as f64
        )
    }
}

/// Times only each row's translation (the rest of the conductor stays out).
struct Ruler<'a> {
    translator: &'a mut Translator,
    tracker: Tracker,
    out: Translated,
    json_out: Translated,
    notes: Vec<Value>,
    decisions: usize,
    policy: Cost,
    value: Cost,
    /// The value through the JSON view (the path from before the direct read).
    value_json: Cost,
    /// Only the player's view (`view.rs`'s JSON), the part that allocates per call.
    view: Cost,
}

impl Ruler<'_> {
    fn values(&mut self, game: &Game, st: &State) {
        let mut found = Vec::new();
        let _ = self.tracker.observe::<()>(game, st, |boundary, viewers| {
            found.push((boundary, viewers.to_vec()));
            Ok(())
        });
        for (boundary, viewers) in found {
            for viewer in viewers {
                let (t, out) = (&mut *self.translator, &mut self.out);
                self.value
                    .time_it(|| t.value(game, st, &boundary, viewer, out))
                    .expect("value");
                let (t, out) = (&mut *self.translator, &mut self.json_out);
                self.value_json
                    .time_it(|| t.value_json(game, st, &boundary, viewer, out))
                    .expect("value as JSON");
            }
        }
    }
}

impl Observer for Ruler<'_> {
    const WATCH: bool = true;

    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let hero = match *mv {
            Move::Plan { hero, .. } | Move::Input { hero, .. } => hero,
        };
        self.tracker.viewer(hero);
        if let Some(decision) = decision_of(st, mv, self.notes.get(self.decisions)) {
            self.view.time_it(|| Snap::new(game, st, hero));
            let (t, out) = (&mut *self.translator, &mut self.out);
            self.policy
                .time_it(|| t.policy(game, st, decision, out))
                .expect("move");
        }
        self.decisions += 1;
    }

    fn step(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }

    fn settled(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }
}

/// `cargo test --release -p goa2-bot --test traducao translation_ruler -- --ignored --nocapture`
#[test]
#[ignore = "benchmark: runs alone, on one core"]
fn translation_ruler() {
    let heroes = heroes();
    let mut translator = Translator::new(&schemas()).expect("translator");
    let games: Vec<Value> = lines("regra-de-bolso.jsonl.gz")
        .into_iter()
        .skip(1)
        .filter(|rec| {
            train_dir(rec["dir"].as_str().expect("folder"))
                .join("value-00000.npz")
                .exists()
        })
        .collect();
    for pass in 0..4 {
        let (mut policy, mut value, mut value_json, mut view) = (
            Cost::default(),
            Cost::default(),
            Cost::default(),
            Cost::default(),
        );
        for rec in &games {
            let dir = rec["dir"].as_str().expect("folder");
            let (game, mut st, _) = start(&heroes, rec);
            st.events = Events::numbers_only();
            let mut tape = Tape::new(
                rec["decisions"]
                    .as_array()
                    .expect("decisions")
                    .iter()
                    .map(recorded)
                    .collect(),
            );
            let mut ruler = Ruler {
                tracker: Tracker::new(&st),
                out: translator.blank(Head::Policy),
                json_out: translator.blank(Head::Policy),
                notes: meta(dir)["moves"].as_array().cloned().unwrap_or_default(),
                decisions: 0,
                policy: Cost::default(),
                value: Cost::default(),
                value_json: Cost::default(),
                view: Cost::default(),
                translator: &mut translator,
            };
            let limits = Limits {
                max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
                ..Limits::default()
            };
            play(&game, &mut st, &mut tape, limits, &mut ruler).expect("game");
            policy.add(&ruler.policy);
            value.add(&ruler.value);
            value_json.add(&ruler.value_json);
            view.add(&ruler.view);
        }
        eprintln!("pass {pass}");
        eprintln!("  {}", policy.show("move"));
        eprintln!("  {}", value.show("value (direct read)"));
        eprintln!("  {}", value_json.show("value (JSON view)"));
        eprintln!("  {}", view.show("just the view (one per move)"));
    }
}
