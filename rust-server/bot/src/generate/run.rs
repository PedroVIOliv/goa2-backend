//! The generator's loop: the threads, the resume and the record of the broken games.
//!
//! Reference: the `main` of `gen1_selfplay_npz.py` (the list of games without the folder already done, the
//! process pool, each game's line, the `FAILED` that does not stop the night).
//!
//! - **Threads**: `threads` games at the same time, in the same process; the games come out of a
//!   queue in order (the index only moves forward) and each thread plays one at a time from start to
//!   finish. The network's weights are a single copy.
//! - **Resume**: a game whose folder already exists is done and is not redone (the folder only appears,
//!   renamed, with the game finished). The hidden ones (`.<name>.<pid>-<n>`) of a run that
//!   died do not count and can be deleted by hand.
//! - **Broken game**: an error or panic in a game (the search failed, the conductor refused, the
//!   recording did not fit) becomes a line in `falhas.jsonl` (seed, folder, error) and the run
//!   goes on; the game comes back in the next resume. A cut game (went past `--max-rounds`)
//!   is neither an error nor published; it also comes back in the resume, as in Python.

use crate::generate::game::{Played, play_game};
use crate::generate::plan::GameSpec;
use crate::generate::{GenerateError, Shared};
use serde_json::json;
use std::fs::OpenOptions;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// The thread cap (each one holds a whole game).
pub const MAX_THREADS: usize = 256;

/// How the loop runs.
#[derive(Clone, Debug)]
pub struct RunOptions {
    pub threads: usize,
    /// Where the broken games are recorded (`falhas.jsonl`, one JSON line per game).
    pub failures: Option<PathBuf>,
}

/// A run's summary.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Games that the plan already had done (the resume skips them).
    pub skipped: usize,
    pub played: usize,
    pub failed: usize,
    pub cut: usize,
    pub red_wins: usize,
    pub blue_wins: usize,
    pub rounds: u64,
    pub policy_rows: u64,
    pub value_rows: u64,
    pub hours: f64,
}

#[derive(Default)]
struct Totals {
    summary: Summary,
    finished: usize,
}

/// Plays the games of `games` that do not have a folder yet. `log` receives one line per game.
pub fn run(
    shared: &Shared,
    games: &[GameSpec],
    opts: &RunOptions,
    log: &(dyn Fn(&str) + Sync),
) -> Summary {
    let todo: Vec<&GameSpec> = games.iter().filter(|g| !g.dir.exists()).collect();
    let skipped = games.len() - todo.len();
    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let totals = Mutex::new(Totals {
        summary: Summary {
            skipped,
            ..Summary::default()
        },
        finished: 0,
    });
    let ledger = Mutex::new(());
    let threads = opts.threads.clamp(1, MAX_THREADS).min(todo.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(spec) = todo.get(at) else { break };
                    let begun = Instant::now();
                    let result = catch_unwind(AssertUnwindSafe(|| play_game(shared, spec)))
                        .unwrap_or_else(|payload| {
                            Err(GenerateError::Game(format!("panic: {}", panic_text(&payload))))
                        });
                    let minutes = begun.elapsed().as_secs_f64() / 60.0;
                    let name = game_name(spec);
                    let text = {
                        let mut t = match totals.lock() {
                            Ok(t) => t,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        t.finished += 1;
                        let text = match &result {
                            Ok(Played::Published {
                                published,
                                winner,
                                rounds,
                                ..
                            }) => {
                                let s = &mut t.summary;
                                s.played += 1;
                                s.rounds += u64::from(*rounds);
                                s.policy_rows += published.policy_rows as u64;
                                s.value_rows += published.value_rows as u64;
                                if *winner == "RED" {
                                    s.red_wins += 1;
                                } else {
                                    s.blue_wins += 1;
                                }
                                format!(
                                    "{name}: game_over {winner} in {rounds} rounds, {} policy and {} value rows, {minutes:.1} min",
                                    published.policy_rows, published.value_rows
                                )
                            }
                            Ok(Played::Cut { reason, rounds }) => {
                                t.summary.cut += 1;
                                format!("{name}: cut ({reason}) at round {rounds}, {minutes:.1} min")
                            }
                            Err(e) => {
                                t.summary.failed += 1;
                                format!("{name}: FAILED {e}")
                            }
                        };
                        let hours = started.elapsed().as_secs_f64() / 3600.0;
                        let done = t.summary.played as f64;
                        format!(
                            "[{}/{} {:.1}/h] {text}",
                            t.finished,
                            todo.len(),
                            done / hours.max(1e-9)
                        )
                    };
                    log(&text);
                    if let (Err(e), Some(path)) = (&result, &opts.failures) {
                        let _guard = ledger.lock();
                        let line = json!({"seed": spec.seed, "game": name, "error": e.to_string()});
                        if let Ok(mut file) =
                            OpenOptions::new().create(true).append(true).open(path)
                        {
                            let _ = writeln!(file, "{line}");
                        }
                    }
                }
            });
        }
    });
    let mut summary = match totals.into_inner() {
        Ok(t) => t.summary,
        Err(poisoned) => poisoned.into_inner().summary,
    };
    summary.hours = started.elapsed().as_secs_f64() / 3600.0;
    summary
}

/// `train/0005002-2v2`, the name that the line and the record use.
fn game_name(spec: &GameSpec) -> String {
    let leaf = spec
        .dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    format!("{}/{}", spec.purpose.folder(), leaf.unwrap_or_default())
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "panic without a message".into())
}
