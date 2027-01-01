//! The creation limiter's window and sweep checked against Python (batch E of the sweep): `Limiter` against
//! `CreationLimiter` (`server/rate_limit.py`) walking a whole day of creations on a fake clock.
//!
//! `tests/fixtures/limite-janela.json` was recorded by `tools/servidor/gravar_limite_janela.py`: for each
//! creation, the IP, the second (counted from the start), what `retry_after` answered (`null` when it may create, and
//! then Python spends) and how many IPs the limiter was counting afterwards. Here the same list goes through
//! `begin_at` (the check) and `spend`, and the answer and the count must be the same at every step: the old hits that
//! expire, the IP that is forgotten when all its hits are old, and the sweep by size (it doubles its threshold) and by time.

use goa2_server::rate_limit::Limiter;
use serde_json::Value;
use std::fs;
use std::time::{Duration, Instant};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_window_and_the_sweep_match_python() {
    let path = format!(
        "{}/../tests/fixtures/limite-janela.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let fixture: Value = serde_json::from_str(&fs::read_to_string(&path).expect(&path)).unwrap();
    let limit = fixture["limit"].as_u64().unwrap() as usize;
    let window = Duration::from_secs(fixture["window_seconds"].as_u64().unwrap());
    let limiter = Limiter::with_window(limit, window);
    let start = Instant::now();
    let events = fixture["events"].as_array().unwrap();
    let mut refused = 0;
    for (i, event) in events.iter().enumerate() {
        let at = start + Duration::from_secs(event[0].as_u64().unwrap());
        let ip = event[1].as_str().unwrap();
        let wait = event[2].as_u64();
        let answer = match limiter.begin_at(ip, at).await {
            Ok(budget) => {
                budget.spend();
                None
            }
            Err(seconds) => {
                refused += 1;
                Some(seconds)
            }
        };
        assert_eq!(answer, wait, "event {i} ({ip} at second {})", event[0]);
        assert_eq!(
            limiter.tracked_ips().await,
            event[3].as_u64().unwrap() as usize,
            "IPs counted after event {i} ({ip} at second {})",
            event[0]
        );
    }
    assert!(refused > 100, "the recording must have refusals: {refused}");
}
