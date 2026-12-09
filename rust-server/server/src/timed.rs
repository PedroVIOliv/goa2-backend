//! The clock of a timed game, on the server side: the clock state beside the `State`
//! (never inside it, never recreated by the rewind), the time source, the draw of the automatic
//! choices and the deadline the game task waits for in the `select!`.
//!
//! The computation and the coordinator belong to the engine (`goa2::engine::clock`), pure. Here lives only what belongs to the
//! process: reading the time, keeping the deadline as an `Instant` and the draw.

use goa2::engine::clock::{Clock, TimeControl};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The time in milliseconds since 1970 (Python's `time.time_ns() // 1_000_000`). The tests
/// swap this function for one that advances when they say so (`Live::with_time_source`).
pub type NowMs = Arc<dyn Fn() -> i64 + Send + Sync>;

/// The wall clock.
pub fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// The draw of the automatic choices: `n` options, returns an index. The tests put one that
/// always answers the same.
pub type Pick = Box<dyn FnMut(usize) -> usize + Send>;

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The real draw: the system's randomness seeds a small generator (`splitmix64`). The
/// automatic choice is nobody's secret, so it does not need more than that.
pub fn system_pick() -> Pick {
    let seed = crate::ids::random_u128().map_or_else(
        |_| u64::try_from(wall_ms()).unwrap_or(1),
        |s| (s as u64) ^ ((s >> 64) as u64),
    );
    let mut state = seed;
    Box::new(move |n| {
        if n <= 1 {
            0
        } else {
            (splitmix(&mut state) % n as u64) as usize
        }
    })
}

/// The clock and everything the game task needs from it.
pub struct TimedGame {
    pub config: TimeControl,
    /// `time_control` as it goes in the view (`model_dump(mode="json")`): does not change in the game.
    pub config_json: Value,
    pub clock: Clock,
    pub pick: Pick,
    /// When the next active player runs out of time (ms since 1970); `None` if nothing acts on
    /// it (notice-only game, idle, paused, waiting). It is the clock's only deadline.
    pub due_at_ms: Option<i64>,
    /// The same deadline on the process clock, which is what the task's `select!` waits for.
    pub deadline: Option<Instant>,
}

impl TimedGame {
    pub fn new(config: TimeControl, clock: Clock) -> TimedGame {
        TimedGame {
            config_json: config.to_json(),
            config,
            clock,
            pick: system_pick(),
            due_at_ms: None,
            deadline: None,
        }
    }

    /// Recomputes the deadline from the clock state, at instant `at` (ms). `Instant::now()` only
    /// enters here, never in the engine.
    pub fn arm(&mut self, at: i64) {
        self.due_at_ms = self.clock.ms_until_next_exhaustion().map(|ms| {
            self.clock
                .last_settled_at_ms
                .unwrap_or(at)
                .saturating_add(ms)
        });
        self.deadline = self.due_at_ms.map(|due| {
            let wait = u64::try_from(due.saturating_sub(at)).unwrap_or(0);
            Instant::now() + Duration::from_millis(wait)
        });
    }

    /// The deadline expired: by the process clock (the task woke) or by the injected time (test).
    pub fn is_due(&self, now_ms: i64) -> bool {
        self.due_at_ms
            .is_some_and(|due| now_ms >= due || self.deadline.is_some_and(|d| Instant::now() >= d))
    }
}
