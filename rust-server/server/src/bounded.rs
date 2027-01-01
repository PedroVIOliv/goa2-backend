//! The costly bot decision, with a cap (`goa2/server/bounded_compute.py`).
//!
//! Only `ismcts` is bounded (`is_bounded_compute_agent`); `heuristic` and `random` decide directly.
//! A decision of `ismcts`:
//!
//! 1. waits for a slot from the process's `GOA2_BOT_SEARCHES` for up to `PROD_QUEUE_TIMEOUT_SECONDS`
//!    (1 s); with no slot, it **falls back** to the rule of thumb (`fallback=queue_timeout`);
//! 2. searches on a separate thread, with the `search` deadline (`decision_timeout_seconds`); the search stops
//!    by itself at 90% of it and returns what it simulated, and if no simulation finished the error is the deadline
//!    (`fallback=search_timeout source=internal_deadline`); if the thread does not even return in time, the
//!    decision falls back (`fallback=search_timeout`) and the abandoned search receives the request to stop: its
//!    result, when it arrives, is discarded (`late_completion`);
//! 3. a move that does not fit the request falls back (`fallback=invalid_decision`) and any other error,
//!    including a panic, also does (`fallback=error`).
//!
//! The fallback is the simple rule of thumb (`HeuristicAgent(seed)`, `game_entropy ^ sha1(hero_id)`),
//! decided on the spot, **without** a slot. If it also fails, the bot stops (`heuristic fallback also failed`).
//! The log lines have Python's text, and the metrics (`BoundedComputeMetrics`) are the process's.
//!
//! What Python does not do and holds here: the abandoned search **stops** (the stop request wakes it
//! every 8 simulator steps), instead of continuing to the end on the thread; and the game that closes in the
//! middle of a search stops it the same way, without waiting for the answer.

use crate::bots::Choice;
use crate::brain::{Brain, Ctx, Failure, decide, fallback_thumb};
use crate::live::panic_message;
use crate::logging::{self, Level};
use goa2_bot::Thumb;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// `PROD_QUEUE_TIMEOUT_SECONDS`: how long a decision waits for a slot before falling back.
pub const QUEUE_TIMEOUT: Duration = Duration::from_secs(1);

/// The two deadlines of a bounded decision.
#[derive(Copy, Clone, Debug)]
pub struct Bounds {
    /// The wait for the slot.
    pub queue: Duration,
    /// The search's deadline (`decision_timeout_seconds` of `search`).
    pub search: Duration,
}

/// `BoundedComputeMetrics`, for the whole process.
struct Metrics {
    total_calls: AtomicU64,
    fallback_queue_timeout: AtomicU64,
    fallback_search_timeout: AtomicU64,
    fallback_error: AtomicU64,
    fallback_invalid_decision: AtomicU64,
    queue_wait_micros: AtomicU64,
    search_micros: AtomicU64,
    queue_depth: AtomicUsize,
    peak_queue_depth: AtomicUsize,
    late_completions: AtomicU64,
}

static METRICS: Metrics = Metrics {
    total_calls: AtomicU64::new(0),
    fallback_queue_timeout: AtomicU64::new(0),
    fallback_search_timeout: AtomicU64::new(0),
    fallback_error: AtomicU64::new(0),
    fallback_invalid_decision: AtomicU64::new(0),
    queue_wait_micros: AtomicU64::new(0),
    search_micros: AtomicU64::new(0),
    queue_depth: AtomicUsize::new(0),
    peak_queue_depth: AtomicUsize::new(0),
    late_completions: AtomicU64::new(0),
};

/// A snapshot of the metrics (the same names as Python, times in seconds).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub total_calls: u64,
    pub fallback_queue_timeout: u64,
    pub fallback_search_timeout: u64,
    pub fallback_error: u64,
    pub fallback_invalid_decision: u64,
    pub total_queue_wait_seconds: f64,
    pub total_search_seconds: f64,
    pub current_queue_depth: usize,
    pub peak_queue_depth: usize,
    pub late_completions: u64,
}

pub fn metrics() -> Snapshot {
    let m = &METRICS;
    let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
    Snapshot {
        total_calls: get(&m.total_calls),
        fallback_queue_timeout: get(&m.fallback_queue_timeout),
        fallback_search_timeout: get(&m.fallback_search_timeout),
        fallback_error: get(&m.fallback_error),
        fallback_invalid_decision: get(&m.fallback_invalid_decision),
        total_queue_wait_seconds: get(&m.queue_wait_micros) as f64 / 1e6,
        total_search_seconds: get(&m.search_micros) as f64 / 1e6,
        current_queue_depth: m.queue_depth.load(Ordering::Relaxed),
        peak_queue_depth: m.peak_queue_depth.load(Ordering::Relaxed),
        late_completions: get(&m.late_completions),
    }
}

/// `reset_bounded_compute_metrics`.
pub fn reset_metrics() {
    let m = &METRICS;
    for a in [
        &m.total_calls,
        &m.fallback_queue_timeout,
        &m.fallback_search_timeout,
        &m.fallback_error,
        &m.fallback_invalid_decision,
        &m.queue_wait_micros,
        &m.search_micros,
        &m.late_completions,
    ] {
        a.store(0, Ordering::Relaxed);
    }
    m.peak_queue_depth
        .store(m.queue_depth.load(Ordering::Relaxed), Ordering::Relaxed);
}

fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

fn add_time(counter: &AtomicU64, t: Duration) {
    counter.fetch_add(
        u64::try_from(t.as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

fn say(level: Level, message: &str) {
    logging::emit(level, message);
}

/// What a decision takes to the thread and brings back.
pub struct Play {
    pub ctx: Ctx,
    pub brain: Box<Brain>,
    /// The hero's fallback agent, if it was already born (born on the first fallback).
    pub fallback: Option<Box<Thumb>>,
    pub fallback_seed: u64,
    /// This decision's stop request (the game closed, the rewind swapped it, the deadline passed).
    pub cancel: Arc<AtomicBool>,
    pub game_id: String,
    /// The id of the hero who decides, as Python writes it in the log (`owner=`).
    pub owner: String,
    /// `Some` only in `ismcts`: `heuristic` decides directly.
    pub bounds: Option<Bounds>,
}

/// What comes back from a decision. The agent comes back with it, for the hero's next move; `None` if the
/// thread was lost (the server rebuilds it from the seed).
pub struct Finished {
    pub brain: Option<Box<Brain>>,
    pub fallback: Option<Box<Thumb>>,
    pub outcome: Result<Choice, String>,
}

/// The reason for a failure, as the text the server logs when stopping the bots.
fn describe(failure: Failure, owner: &str) -> String {
    match failure {
        Failure::Deadline => "the search deadline passed with no simulation done".into(),
        Failure::Cancelled => "the decision was cancelled".into(),
        Failure::Illegal(why) => format!("illegal bot decision for '{owner}': {why}"),
        Failure::Error(why) => why,
        Failure::Abstain => "the bot has nothing to offer now".into(),
    }
}

/// The decision on the thread: the agent decides, and its panic becomes an error (the game goes on).
fn compute(brain: &mut Brain, ctx: &Ctx, cancel: &Arc<AtomicBool>) -> Result<Choice, Failure> {
    brain.set_cancel(cancel);
    let decided = catch_unwind(AssertUnwindSafe(|| brain.decide(ctx)));
    if let Some(warning) = brain.take_warning() {
        say(Level::Warning, &warning);
    }
    match decided {
        Ok(result) => result,
        Err(payload) => Err(Failure::Error(format!(
            "the bot panicked: {}",
            panic_message(payload.as_ref())
        ))),
    }
}

/// `heuristic` and `random`: decide directly, after a slot and with no deadline or fallback.
pub async fn run_plain(permits: Arc<Semaphore>, play: Play) -> Finished {
    let Play {
        ctx,
        mut brain,
        fallback,
        cancel,
        owner,
        ..
    } = play;
    let Ok(permit) = permits.acquire_owned().await else {
        return Finished {
            brain: Some(brain),
            fallback,
            outcome: Err("the bot limit was closed".into()),
        };
    };
    let joined = tokio::task::spawn_blocking(move || {
        // The slot comes back when the decision ends, with or without a panic.
        let _permit = permit;
        let result = compute(&mut brain, &ctx, &cancel);
        (brain, result)
    })
    .await;
    match joined {
        Ok((brain, result)) => Finished {
            brain: Some(brain),
            fallback,
            outcome: result.map_err(|f| describe(f, &owner)),
        },
        Err(e) => Finished {
            brain: None,
            fallback,
            outcome: Err(format!("the bot thread failed: {e}")),
        },
    }
}

/// The simple rule of thumb decides in place of the search (`_fallback_inspect`). No slot: Python does not
/// ask for one either.
async fn fall_back(
    ctx: Ctx,
    fallback: Option<Box<Thumb>>,
    seed: u64,
    game_id: &str,
    owner: &str,
    reason: &str,
) -> (Option<Box<Thumb>>, Result<Choice, String>) {
    let joined = tokio::task::spawn_blocking(move || {
        let mut thumb =
            fallback.unwrap_or_else(|| fallback_thumb(&ctx.game, seed, ctx.memos.clone()));
        let decided = catch_unwind(AssertUnwindSafe(|| decide(&mut *thumb, &ctx)));
        (thumb, decided)
    })
    .await;
    let failed = |why: String| {
        say(
            Level::Error,
            &format!(
                "ismcts: heuristic fallback also failed game={game_id} owner={owner} \
                 reason={reason}\n{why}"
            ),
        );
        why
    };
    match joined {
        Ok((thumb, Ok(Ok(choice)))) => (Some(thumb), Ok(choice)),
        Ok((thumb, Ok(Err(failure)))) => (Some(thumb), Err(failed(describe(failure, owner)))),
        Ok((thumb, Err(payload))) => (
            Some(thumb),
            Err(failed(format!(
                "the fallback panicked: {}",
                panic_message(payload.as_ref())
            ))),
        ),
        Err(e) => (
            None,
            Err(failed(format!("the fallback thread failed: {e}"))),
        ),
    }
}

/// `bounded_inspect_next_decision` for a search agent.
pub async fn run_bounded(permits: Arc<Semaphore>, play: Play) -> Finished {
    let Play {
        ctx,
        mut brain,
        fallback,
        fallback_seed,
        cancel,
        game_id,
        owner,
        bounds,
    } = play;
    let bounds = bounds.unwrap_or(Bounds {
        queue: QUEUE_TIMEOUT,
        search: Duration::from_secs(5),
    });
    let m = &METRICS;
    bump(&m.total_calls);
    let depth = m.queue_depth.fetch_add(1, Ordering::Relaxed) + 1;
    m.peak_queue_depth.fetch_max(depth, Ordering::Relaxed);
    let queued = Instant::now();
    let acquired = tokio::time::timeout(bounds.queue, permits.acquire_owned()).await;
    m.queue_depth.fetch_sub(1, Ordering::Relaxed);
    let queue_wait = queued.elapsed();
    add_time(&m.queue_wait_micros, queue_wait);

    let permit = match acquired {
        Err(_) => {
            bump(&m.fallback_queue_timeout);
            say(
                Level::Info,
                &format!(
                    "ismcts: fallback=queue_timeout game={game_id} owner={owner} \
                     queue_wait={:.3}s",
                    queue_wait.as_secs_f64()
                ),
            );
            let (fallback, outcome) = fall_back(
                ctx,
                fallback,
                fallback_seed,
                &game_id,
                &owner,
                "queue_timeout",
            )
            .await;
            return Finished {
                brain: Some(brain),
                fallback,
                outcome,
            };
        }
        Ok(Err(_)) => {
            return Finished {
                brain: Some(brain),
                fallback,
                outcome: Err("the bot limit was closed".into()),
            };
        }
        Ok(Ok(permit)) => permit,
    };
    // The game closed while waiting for the slot: nothing to compute.
    if cancel.load(Ordering::Relaxed) {
        return Finished {
            brain: Some(brain),
            fallback,
            outcome: Err(describe(Failure::Cancelled, &owner)),
        };
    }

    let started = Instant::now();
    let (job_ctx, job_cancel) = (ctx.clone(), Arc::clone(&cancel));
    let mut handle = tokio::task::spawn_blocking(move || {
        // The slot stays with the thread until it ends, even abandoned: it is the cap on searches.
        let _permit = permit;
        let result = compute(&mut brain, &job_ctx, &job_cancel);
        (brain, result)
    });
    let timeout = bounds.search.as_secs_f64();
    let wall = |t: Instant| t.elapsed().as_secs_f64();

    match tokio::time::timeout(bounds.search, &mut handle).await {
        // The thread returned in time.
        Ok(Ok((brain, result))) => {
            let search_wall = started.elapsed();
            add_time(&m.search_micros, search_wall);
            let reason = match result {
                Ok(choice) => {
                    say(
                        Level::Debug,
                        &format!(
                            "ismcts: ok game={game_id} owner={owner} queue_wait={:.3}s \
                             search_wall={:.3}s",
                            queue_wait.as_secs_f64(),
                            search_wall.as_secs_f64()
                        ),
                    );
                    return Finished {
                        brain: Some(brain),
                        fallback,
                        outcome: Ok(choice),
                    };
                }
                Err(Failure::Cancelled) => {
                    return Finished {
                        brain: Some(brain),
                        fallback,
                        outcome: Err(describe(Failure::Cancelled, &owner)),
                    };
                }
                Err(Failure::Abstain) => {
                    return Finished {
                        brain: Some(brain),
                        fallback,
                        outcome: Err(describe(Failure::Abstain, &owner)),
                    };
                }
                Err(Failure::Deadline) => {
                    bump(&m.fallback_search_timeout);
                    say(
                        Level::Info,
                        &format!(
                            "ismcts: fallback=search_timeout source=internal_deadline \
                             game={game_id} owner={owner} search_wait={:.3}s timeout={timeout:.3}s",
                            search_wall.as_secs_f64()
                        ),
                    );
                    "internal_deadline"
                }
                Err(Failure::Illegal(why)) => {
                    bump(&m.fallback_invalid_decision);
                    say(
                        Level::Warning,
                        &format!(
                            "ismcts: fallback=invalid_decision game={game_id} owner={owner} \
                             reason={why} search_wall={:.3}s",
                            search_wall.as_secs_f64()
                        ),
                    );
                    "invalid_decision"
                }
                Err(Failure::Error(why)) => {
                    bump(&m.fallback_error);
                    say(
                        Level::Error,
                        &format!(
                            "ismcts: fallback=error game={game_id} owner={owner} \
                             search_wall={:.3}s\n{why}",
                            search_wall.as_secs_f64()
                        ),
                    );
                    "error"
                }
            };
            let (fallback, outcome) =
                fall_back(ctx, fallback, fallback_seed, &game_id, &owner, reason).await;
            Finished {
                brain: Some(brain),
                fallback,
                outcome,
            }
        }
        // The thread was lost (the decision's `catch_unwind` does not catch this): the agent went with it.
        Ok(Err(joined)) => {
            let search_wall = started.elapsed();
            add_time(&m.search_micros, search_wall);
            bump(&m.fallback_error);
            say(
                Level::Error,
                &format!(
                    "ismcts: fallback=error game={game_id} owner={owner} search_wall={:.3}s\n\
                     the search thread failed: {joined}",
                    search_wall.as_secs_f64()
                ),
            );
            let (fallback, outcome) =
                fall_back(ctx, fallback, fallback_seed, &game_id, &owner, "error").await;
            Finished {
                brain: None,
                fallback,
                outcome,
            }
        }
        // The deadline passed and the thread is still searching: the decision falls back, the search receives the request to stop and
        // its result, when it comes, is discarded.
        Err(_) => {
            bump(&m.fallback_search_timeout);
            say(
                Level::Info,
                &format!(
                    "ismcts: fallback=search_timeout game={game_id} owner={owner} \
                     search_wait={:.3}s timeout={timeout:.3}s",
                    wall(started)
                ),
            );
            cancel.store(true, Ordering::Relaxed);
            let fell = fall_back(
                ctx,
                fallback,
                fallback_seed,
                &game_id,
                &owner,
                "search_timeout",
            );
            let (fell, late) = tokio::join!(fell, &mut handle);
            bump(&m.late_completions);
            say(
                Level::Info,
                &format!(
                    "ismcts: late_completion (dropped) game={game_id} owner={owner} \
                     search_wall={:.3}s",
                    wall(started)
                ),
            );
            let (fallback, outcome) = fell;
            Finished {
                brain: late.ok().map(|(brain, _)| brain),
                fallback,
                outcome,
            }
        }
    }
}
