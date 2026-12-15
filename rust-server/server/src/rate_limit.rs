//! The game creation limit per IP (`server/rate_limit.py`): a sliding window in
//! memory, and the client's IP as uvicorn sees it behind a proxy.
//!
//! Same as Python: `GOA2_CREATE_LIMIT_PER_HOUR` creations per hour per IP (default 5), the count only
//! advances when the game was **created** (a request refused for map or hero does not spend), and the
//! check comes before the other validations. In Python the check and the spend have no `await`
//! in between, so simultaneous requests do not all pass the cap; here the same comes from the async lock
//! that `Limiter::begin` hands over along with the `Budget`.
//!
//! **Memory cap.** Each IP keeps at most `limit` instants, and Python's sweep
//! (`_maybe_sweep`: every 1,024 IPs, or once per window) throws out the expired IPs; only IPs that created a game enter the
//! map.

use axum::http::HeaderMap;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, MutexGuard};

/// `DEFAULT_CREATE_LIMIT_PER_HOUR`.
pub const DEFAULT_PER_HOUR: usize = 5;
/// `WINDOW_SECONDS`.
pub const WINDOW: Duration = Duration::from_secs(3600);
/// `CreationLimiter.SWEEP_MIN`.
const SWEEP_MIN: usize = 1024;

struct Inner {
    hits: HashMap<String, VecDeque<Instant>>,
    sweep_at_size: usize,
    last_sweep: Instant,
}

pub struct Limiter {
    limit: usize,
    window: Duration,
    inner: Mutex<Inner>,
}

/// An IP's turn: holds the limiter's lock until `spend` (or until it is dropped without spending).
pub struct Budget<'a> {
    guard: MutexGuard<'a, Inner>,
    limiter: &'a Limiter,
    ip: String,
    now: Instant,
}

impl Limiter {
    pub fn new(limit: usize) -> Limiter {
        Limiter::with_window(limit, WINDOW)
    }

    pub fn with_window(limit: usize, window: Duration) -> Limiter {
        Limiter {
            limit: limit.max(1),
            window,
            inner: Mutex::new(Inner {
                hits: HashMap::new(),
                sweep_at_size: SWEEP_MIN,
                last_sweep: Instant::now(),
            }),
        }
    }

    /// `check_creation_budget`: `Err(seconds)` if the IP already spent the window's creations.
    pub async fn begin(&self, ip: &str) -> Result<Budget<'_>, u64> {
        self.begin_at(ip, Instant::now()).await
    }

    /// `begin` with the given instant (the tests advance the clock without waiting).
    pub async fn begin_at(&self, ip: &str, now: Instant) -> Result<Budget<'_>, u64> {
        let mut guard = self.inner.lock().await;
        if let Some(wait) = self.retry_after(&mut guard, ip, now) {
            return Err(wait);
        }
        Ok(Budget {
            guard,
            limiter: self,
            ip: ip.to_string(),
            now,
        })
    }

    /// `retry_after`: seconds until the IP can create again, or `None` if it can now.
    fn retry_after(&self, inner: &mut Inner, ip: &str, now: Instant) -> Option<u64> {
        let hits = inner.hits.get_mut(ip)?;
        while hits.front().is_some_and(|t| *t + self.window <= now) {
            hits.pop_front();
        }
        let Some(first) = hits.front() else {
            inner.hits.remove(ip);
            return None;
        };
        if hits.len() < self.limit {
            return None;
        }
        let left = (*first + self.window).saturating_duration_since(now);
        // `max(1, ceil(...))`.
        Some(left.as_secs() + u64::from(left.subsec_nanos() > 0)).map(|s| s.max(1))
    }

    /// How many IPs the window is counting.
    pub async fn tracked_ips(&self) -> usize {
        self.inner.lock().await.hits.len()
    }
}

impl Budget<'_> {
    /// `spend_creation_budget`: the game was created.
    pub fn spend(mut self) {
        let Budget { limiter, now, .. } = self;
        let ip = std::mem::take(&mut self.ip);
        let inner = &mut *self.guard;
        if !inner.hits.contains_key(&ip) {
            limiter.maybe_sweep(inner, now);
        }
        let hits = inner.hits.entry(ip).or_default();
        if hits.len() >= limiter.limit {
            hits.pop_front();
        }
        hits.push_back(now);
    }
}

impl Limiter {
    /// `_maybe_sweep`: removes the IPs with no creation within the window.
    fn maybe_sweep(&self, inner: &mut Inner, now: Instant) {
        if inner.hits.len() < inner.sweep_at_size
            && now.saturating_duration_since(inner.last_sweep) < self.window
        {
            return;
        }
        let window = self.window;
        inner
            .hits
            .retain(|_, hits| hits.back().is_some_and(|t| *t + window > now));
        inner.sweep_at_size = SWEEP_MIN.max(2 * inner.hits.len());
        inner.last_sweep = now;
    }
}

/// `Too many games created from your network; try again in N minutes`.
pub fn too_many_text(wait: u64) -> String {
    let minutes = wait.div_ceil(60);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    format!("Too many games created from your network; try again in {minutes} {unit}")
}

/// The client's IP like Python's `request.client.host` behind uvicorn's
/// `ProxyHeadersMiddleware`: the `X-Forwarded-For` only counts if whoever talks to the server is in `trusted`
/// (`FORWARDED_ALLOW_IPS`, the same name and default as uvicorn; `*` trusts everyone). With `*` the
/// first in the list counts; otherwise, the first from right to left that is not trusted. Without a
/// connection address (a test that does not bind the server to a socket), `unknown`, like Python.
///
/// ponytail: only exact IPs and `*`; uvicorn also accepts networks (CIDR). Add when a real
/// proxy asks for it.
pub fn client_ip(peer: Option<SocketAddr>, headers: &HeaderMap, trusted: &[String]) -> String {
    let Some(peer) = peer else {
        return "unknown".into();
    };
    let host = peer.ip().to_canonical().to_string();
    let all = trusted.iter().any(|t| t == "*");
    if !all && !trusted.contains(&host) {
        return host;
    }
    let Some(forwarded) = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .filter(|v| !v.trim().is_empty())
    else {
        return host;
    };
    let hosts: Vec<&str> = forwarded.split(',').map(str::trim).collect();
    if all {
        return hosts[0].to_string();
    }
    hosts
        .iter()
        .rev()
        .find(|h| !trusted.iter().any(|t| t == **h))
        .unwrap_or(&hosts[0])
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_window_slides_and_only_a_spent_creation_counts() {
        let limiter = Limiter::with_window(2, Duration::from_secs(100));
        let t0 = Instant::now();
        // Spending two.
        for i in 0..2 {
            let budget = limiter
                .begin_at("1.1.1.1", t0 + Duration::from_secs(i))
                .await;
            budget.map_err(|_| ()).expect("fits").spend();
        }
        // One that does not spend (the validation refused) does not count.
        let wait = limiter
            .begin_at("1.1.1.1", t0 + Duration::from_secs(10))
            .await
            .err()
            .expect("exhausted");
        assert_eq!(
            wait, 90,
            "100 s from the first creation minus the 10 that passed"
        );
        // Another IP is not affected.
        drop(
            limiter
                .begin_at("2.2.2.2", t0)
                .await
                .map_err(|_| ())
                .expect("another ip"),
        );
        assert_eq!(
            limiter.tracked_ips().await,
            1,
            "whoever did not spend does not enter the map"
        );
        // The first leaves the window and a slot opens.
        let budget = limiter
            .begin_at("1.1.1.1", t0 + Duration::from_secs(101))
            .await;
        assert!(budget.is_ok());
    }

    #[tokio::test]
    async fn the_sweep_drops_expired_ips() {
        let limiter = Limiter::with_window(1, Duration::from_secs(10));
        let t0 = Instant::now();
        for n in 0..SWEEP_MIN {
            let ip = format!("10.0.{}.{}", n / 256, n % 256);
            limiter
                .begin_at(&ip, t0)
                .await
                .map_err(|_| ())
                .unwrap()
                .spend();
        }
        assert_eq!(limiter.tracked_ips().await, SWEEP_MIN);
        // A window later, the next new IP sweeps the expired ones.
        let later = t0 + Duration::from_secs(11);
        limiter
            .begin_at("9.9.9.9", later)
            .await
            .map_err(|_| ())
            .unwrap()
            .spend();
        assert_eq!(limiter.tracked_ips().await, 1);
    }

    #[test]
    fn the_message_matches_the_python_one() {
        assert_eq!(
            too_many_text(1),
            "Too many games created from your network; try again in 1 minute"
        );
        assert_eq!(
            too_many_text(61),
            "Too many games created from your network; try again in 2 minutes"
        );
        assert_eq!(
            too_many_text(3600),
            "Too many games created from your network; try again in 60 minutes"
        );
    }

    #[test]
    fn forwarded_for_only_counts_behind_a_trusted_proxy() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "203.0.113.9, 10.0.0.5".parse().unwrap());
        let peer = |ip: &str| Some(SocketAddr::new(ip.parse().unwrap(), 1234));
        let trusted = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Whoever talks to the server is not trusted: the header is ignored.
        assert_eq!(
            client_ip(peer("198.51.100.1"), &headers, &trusted(&["127.0.0.1"])),
            "198.51.100.1"
        );
        // Trusted: the first from the right that is not trusted.
        assert_eq!(
            client_ip(
                peer("127.0.0.1"),
                &headers,
                &trusted(&["127.0.0.1", "10.0.0.5"])
            ),
            "203.0.113.9"
        );
        assert_eq!(
            client_ip(peer("127.0.0.1"), &headers, &trusted(&["127.0.0.1"])),
            "10.0.0.5"
        );
        // `*`: the first in the list.
        assert_eq!(
            client_ip(peer("192.0.2.7"), &headers, &trusted(&["*"])),
            "203.0.113.9"
        );
        // No header or no address.
        assert_eq!(
            client_ip(peer("127.0.0.1"), &HeaderMap::new(), &trusted(&["*"])),
            "127.0.0.1"
        );
        assert_eq!(client_ip(None, &headers, &trusted(&["*"])), "unknown");
        // IPv4 inside IPv6 becomes IPv4.
        assert_eq!(
            client_ip(peer("::ffff:192.0.2.7"), &HeaderMap::new(), &[]),
            "192.0.2.7"
        );
    }
}
