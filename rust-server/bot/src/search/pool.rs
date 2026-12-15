//! The network shared among the live server's search threads (B11b).
//!
//! The weights (`Net`) and the schemas (`Schemas`) are read only and load **once per process**.
//! What each evaluation spends in memory (the translator with its caches, the translated position and the
//! network's scratch) belongs to **whoever is evaluating**: one `NetValue` per active search thread,
//! not one per game nor per hero. The `NetValue`s stay in a list that the threads borrow per
//! evaluation (`PooledNet`): how many exist is the largest number of threads that evaluated at the same
//! time (on the server, `GOA2_BOT_SEARCHES × (1 + workers)` in the worst case), and it does not grow with the
//! number of games, bots or decisions. Each one has the input cap
//! (`NetValue::with_ceiling`), so each one's scratch also has a cap.
//!
//! The loan costs an uncontended `Mutex` per leaf (about 20 ns, against the network's ~2 ms).

use super::SearchError;
use super::hybrid::{NetValue, StableValue};
use crate::net::Net;
use crate::tensor::boundary::Boundary;
use crate::tensor::decision::Translator;
use crate::tensor::schema::Schemas;
use goa2::domain::state::{Game, State};
use std::sync::{Arc, Mutex};

/// How many idle `NetValue`s the list keeps. Past that, the one that comes back is dropped: the peak of
/// simultaneous threads does not leave memory parked forever.
const KEEP: usize = 64;

/// A process's weights and schemas, and the lendable `NetValue`s.
pub struct NetPool {
    net: Arc<Net>,
    schemas: Schemas,
    ceiling: Option<(usize, usize)>,
    free: Mutex<Vec<NetValue>>,
    /// How many `NetValue`s have been made (the peak-of-threads count).
    made: std::sync::atomic::AtomicUsize,
}

impl NetPool {
    /// Checks that the schemas are those the network was trained with (a test `NetValue`).
    /// `ceiling`: the input cap of each evaluation (records and edges), or `None` for the network's
    /// own.
    pub fn new(
        net: Arc<Net>,
        schemas: Schemas,
        ceiling: Option<(usize, usize)>,
    ) -> Result<NetPool, SearchError> {
        let pool = NetPool {
            net,
            schemas,
            ceiling,
            free: Mutex::new(Vec::new()),
            made: std::sync::atomic::AtomicUsize::new(0),
        };
        let first = pool.make()?;
        pool.give(first);
        Ok(pool)
    }

    fn make(&self) -> Result<NetValue, SearchError> {
        let translator = Translator::new(&self.schemas)
            .map_err(|e| SearchError::Value(format!("the tensor schemas do not build: {e}")))?;
        let mut value = NetValue::new(Arc::clone(&self.net), translator)?;
        if let Some((records, edges)) = self.ceiling {
            value = value.with_ceiling(records, edges);
        }
        self.made.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(value)
    }

    fn take(&self) -> Result<NetValue, SearchError> {
        let reused = self.free.lock().map_or(None, |mut free| free.pop());
        match reused {
            Some(value) => Ok(value),
            None => self.make(),
        }
    }

    fn give(&self, value: NetValue) {
        if let Ok(mut free) = self.free.lock()
            && free.len() < KEEP
        {
            free.push(value);
        }
    }

    /// The network (the weights).
    pub fn net(&self) -> &Arc<Net> {
        &self.net
    }

    /// How many `NetValue`s the pool has made: the largest number of evaluations at the same time.
    pub fn made(&self) -> usize {
        self.made.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The network scratch bytes that the idle `NetValue`s hold now.
    pub fn idle_scratch_bytes(&self) -> usize {
        self.free
            .lock()
            .map_or(0, |free| free.iter().map(NetValue::scratch_bytes).sum())
    }
}

/// The leaf that borrows a `NetValue` from the pool at each evaluation.
#[derive(Clone)]
pub struct PooledNet {
    pool: Arc<NetPool>,
}

impl PooledNet {
    pub fn new(pool: Arc<NetPool>) -> PooledNet {
        PooledNet { pool }
    }
}

impl StableValue for PooledNet {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        // Returns the `NetValue` even if the computation panics: the guard's `Drop` puts it back.
        struct Lease<'a> {
            pool: &'a NetPool,
            value: Option<NetValue>,
        }
        impl Drop for Lease<'_> {
            fn drop(&mut self) {
                if let Some(value) = self.value.take() {
                    self.pool.give(value);
                }
            }
        }
        let mut lease = Lease {
            pool: &self.pool,
            value: Some(self.pool.take()?),
        };
        match lease.value.as_mut() {
            Some(value) => value.value(game, st, boundary, viewer),
            None => Err(SearchError::Internal("a net lease without a net")),
        }
    }
}
