//! The `SearchBot`: the search agent (`ISMCTSAgent` with the `ISMCTSStrategy` and, with several
//! workers, the `RootParallelStrategy`) over B8's `Search`.
//!
//! Reference: `automata/agents/ismcts_agent.py`, `search/ismcts/strategy.py`,
//! `search/ismcts/root_parallel.py` and the assembly in `goa2/server/bot_factory.py`
//! (`agent_for_spec`). What the agent decides and how:
//!
//! - **planning** (`choose_planning`): an empty hand, passes without searching; otherwise the root is the hero's
//!   card (`RootTarget.card`, only they are a MAX node) and the moves are the hand, plus the "I'm done" in the
//!   second card's window;
//! - **request** (`choose_input`): the `UPGRADE_PHASE` and what has no option are never searched: the
//!   upgrade is a real decision, rehearsed on a copy (`decision_policy`), and the rest refuses
//!   (`ValueError`); any other request is the search root (`RootTarget.input`), the owner and the bot
//!   heroes who can answer (`owned`) given by whoever asks;
//! - **the search** runs with the environment, continuation and prior rule of thumb (`policy`), the
//!   root's prior may have its own (`root_prior`, `exact_cards`), the leaf (`Leaf`) gives the score and the lock
//!   (`evidence_z`) chooses the move. **The three instances of the rule of thumb belong to the caller**: the
//!   server builds those of `agent_for_spec`, the generation (B10) builds those of `_hybrid_agent`.
//!
//! **Several workers** (`GOA2_SEARCH_WORKERS`, `root_parallel.py`): each one searches the same root
//! with its own seed (those drawn by the agent generator's `getrandbits(63)`, one per worker at
//! each decision of two moves or more), its own rule of thumb born from it and its own search state,
//! all in **threads** that share the `Game` and the `State` by reference (no `pickle`, no copy
//! beyond each simulation's). The visits and the two sums of each option are added in the workers'
//! order, and the move comes out of the same `choose_root_action` over the sums. All search up to the
//! same deadline (`_DEADLINE_FRACTION`, 90% of the decision's deadline).
//!
//! **Memory.** Each worker is a `Search` (a tree of at most `simulations + 1` nodes and
//! reused workspaces), two rules of thumb and a leaf: everything capped and nothing grows with the
//! number of decisions. The number of workers has a cap (`MAX_WORKERS`).

use super::lock::{self, Stat};
use super::{
    Control, Key, Leaf, Query, Root, RootKind, Search, SearchConfig, SearchError, Thumbs,
    hand_keys, request_keys,
};
use crate::agent::{Agent, Answer, Ask, Plan};
use crate::thumb::Thumb;
use goa2::domain::state::{Game, State};
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::{Player, ReqKind};
use goa2::py::PyRandom;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

/// The cap of workers per decision (Python has none; each is a thread with its own tree, rule
/// of thumb and leaf, and the server runs up to `GOA2_BOT_SEARCHES` decisions at the same time).
pub const MAX_WORKERS: usize = 16;

/// The workers search up to this fraction of the decision's deadline (`_DEADLINE_FRACTION` and the `0.9` of
/// `search()`): the rest is the margin to deliver the answer.
pub const DEADLINE_FRACTION: f64 = 0.9;

/// Why the agent did not decide. The server translates each one into Python's fallback
/// (`bounded_compute.py`): `Deadline` is `search_timeout`, `Illegal` is `invalid_decision`,
/// `Cancelled` discards the result, and the rest is `error`.
#[derive(Clone, Debug, PartialEq)]
pub enum BotError {
    /// The search failed (Python's `SearchProgressionError` and company, the deadline with no
    /// complete simulation, the stop request).
    Search(SearchError),
    /// The agent refused the question (the `ValueError`s of `ISMCTSAgent.choose_input`: whoever asks
    /// is not an owner, or the request has no option and is not the upgrade).
    Refused(&'static str),
    /// The answer the agent gave does not suit the request (`IllegalBotDecisionError`).
    Illegal(&'static str),
    /// No worker completed a simulation (`RuntimeError` of `root_parallel.py`), with each one's
    /// reasons.
    Workers(String),
}

impl fmt::Display for BotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BotError::Search(e) => write!(f, "{e}"),
            BotError::Refused(why) => write!(f, "the agent refused the question: {why}"),
            BotError::Illegal(why) => write!(f, "illegal decision: {why}"),
            BotError::Workers(why) => {
                write!(f, "root-parallel search completed no simulation: {why}")
            }
        }
    }
}

impl std::error::Error for BotError {}

impl From<SearchError> for BotError {
    fn from(e: SearchError) -> BotError {
        BotError::Search(e)
    }
}

/// How the agent searches.
#[derive(Clone, Debug)]
pub struct SearchBotConfig {
    /// The search configuration (`SearchConfig::classic` on the server, `production` in the generation).
    pub search: SearchConfig,
    /// `SearchConfig.seed` in bytes, most significant first: the search generator is born from it at
    /// each decision and the workers' seed generator, once.
    pub seed: Vec<u8>,
    /// How many threads search each decision: 1 is the `ISMCTSStrategy` (the search runs on the thread of whoever
    /// asks), 2 or more the `RootParallelStrategy`. If it exceeds `MAX_WORKERS`, it stays at the cap.
    pub workers: usize,
    /// `decision_timeout_seconds`: the search stops at 90% of it and returns what it simulated. `None`: no
    /// deadline (the generation).
    pub timeout: Option<Duration>,
}

/// A worker of the parallel search: what one decision of it uses and leaves for the next.
struct Worker<L> {
    search: Search,
    policy: Thumb,
    root_prior: Option<Thumb>,
    leaf: L,
}

/// What a worker returns: the statistics of each root option and its prior, or why
/// it did not come out.
type WorkerResult = Result<(Vec<Option<Stat>>, Vec<f64>), String>;

impl<L: Leaf + Send> Worker<L> {
    /// `_search_root`: an independent search of the same root with the worker's seed. The rule of
    /// thumb is born again from it (`HeuristicAgent(seed=seed)` at each decision).
    fn run(&mut self, query: &Query<'_>, seed: u64, control: Control<'_>) -> WorkerResult {
        if control.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err("no time left when the worker started".into());
        }
        let bytes = seed.to_be_bytes();
        self.leaf.restart();
        self.policy.reseed_team(&bytes);
        if let Some(root) = self.root_prior.as_mut() {
            root.reseed_team(&bytes);
        }
        let query = Query {
            seed: &bytes,
            ..*query
        };
        let thumbs = Thumbs {
            policy: &mut self.policy,
            root: self.root_prior.as_mut(),
        };
        match self
            .search
            .run_with(&query, thumbs, &mut self.leaf, &mut (), control)
        {
            Ok(_) => Ok((
                self.search.root_stats().to_vec(),
                self.search.priors().to_vec(),
            )),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The search agent. Generic over the leaf: the server uses `Material`, the generator the network leaf.
pub struct SearchBot<L: Leaf + Send> {
    cfg: SearchBotConfig,
    /// The environment, continuation and prior rule of thumb (Python's `environment_policy`).
    policy: Thumb,
    /// The rule of thumb only for the root's prior (`root_prior`): `None` uses `policy`.
    root_prior: Option<Thumb>,
    /// The rule of thumb for what the agent decides without search: the upgrade (`decision_policy`).
    decision: Thumb,
    leaf: L,
    search: Search,
    /// The workers, when `workers > 1`.
    workers: Vec<Worker<L>>,
    /// The workers' seed generator (`RootParallelStrategy._rng`).
    seeds: PyRandom,
    /// The stop request of the closed game, if someone gave one.
    cancel: Option<Arc<AtomicBool>>,
    /// What the last decision found worth a warning (`root_parallel`'s `logger.warning`).
    warning: Option<String>,
    /// The error of the last decision by the `Agent` (which has no way to return it).
    failure: Option<BotError>,
}

impl<L: Leaf + Clone + Send> SearchBot<L> {
    /// Builds the agent with a leaf that can be copied: each worker of the parallel search gets a copy.
    /// `policy`, `root_prior` and `decision` are the three instances of the rule of thumb (each with the
    /// caller's generator and configuration); with `workers > 1` each worker gets its own, with
    /// the same configuration.
    pub fn new(
        game: &Game,
        cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
    ) -> SearchBot<L> {
        let copy = leaf.clone();
        SearchBot::build(game, cfg, policy, root_prior, decision, leaf, move || {
            copy.clone()
        })
    }
}

impl<L: Leaf + Send> SearchBot<L> {
    /// `build` of a single thread (`workers == 1`, the search on the thread of whoever asks), for the leaf
    /// that cannot be copied and does not need one per worker: it is the generator's agent (B10).
    pub fn single(
        cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
    ) -> SearchBot<L> {
        SearchBot::assemble(
            SearchBotConfig { workers: 1, ..cfg },
            policy,
            root_prior,
            decision,
            leaf,
            Vec::new(),
        )
    }

    /// The scores of the last upgrade rehearsed by `decision`'s rule of thumb (the hero and the lives
    /// ahead of each card offered), or `None` if the last was drawn: the generator records them in the
    /// move and as the target of the move row (`_record_upgrade`).
    pub fn upgrade_scores(&self) -> Option<&(u8, Vec<(goa2::domain::state::CardId, f64)>)> {
        self.decision.upgrade_scores()
    }

    /// `new` for the leaf that cannot be copied (a network that loads weights, for example): `worker_leaf`
    /// gives each worker's leaf, called once per worker (none with `workers == 1`).
    pub fn build(
        game: &Game,
        mut cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
        mut worker_leaf: impl FnMut() -> L,
    ) -> SearchBot<L> {
        cfg.workers = cfg.workers.clamp(1, MAX_WORKERS);
        let workers = if cfg.workers > 1 {
            (0..cfg.workers)
                .map(|_| Worker {
                    search: Search::new(),
                    policy: Thumb::for_team(game, &[0], policy.config),
                    root_prior: root_prior
                        .as_ref()
                        .map(|r| Thumb::for_team(game, &[0], r.config)),
                    leaf: worker_leaf(),
                })
                .collect()
        } else {
            Vec::new()
        };
        SearchBot::assemble(cfg, policy, root_prior, decision, leaf, workers)
    }

    fn assemble(
        cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
        workers: Vec<Worker<L>>,
    ) -> SearchBot<L> {
        SearchBot {
            seeds: PyRandom::from_magnitude_be(&cfg.seed),
            cfg,
            policy,
            root_prior,
            decision,
            leaf,
            search: Search::new(),
            workers,
            cancel: None,
            warning: None,
            failure: None,
        }
    }

    /// Gives (or takes away) the stop request: on, the search in progress ends with `Cancelled`.
    pub fn set_cancel(&mut self, cancel: Option<Arc<AtomicBool>>) {
        self.cancel = cancel;
    }

    /// Changes the decision's deadline (`decision_timeout_seconds`).
    pub fn set_timeout(&mut self, timeout: Option<Duration>) {
        self.cfg.timeout = timeout;
    }

    /// The real workers (1 is the search on the thread of whoever asks).
    pub fn workers(&self) -> usize {
        self.cfg.workers
    }

    /// The last decision's warning (the workers that failed or were late), once.
    pub fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }

    /// The error of the last decision made by the `Agent` (which returns a move, not a `Result`), once.
    /// Whoever plays a whole game with the agent checks after each game.
    pub fn take_failure(&mut self) -> Option<BotError> {
        self.failure.take()
    }

    /// The bytes the agent holds (the trees and the workspaces, the reserved capacity).
    pub fn bytes(&self) -> usize {
        self.search.bytes() + self.workers.iter().map(|w| w.search.bytes()).sum::<usize>()
    }

    /// `choose_planning`: the card `hero` confirms, or the "I'm done" in the second card's window.
    pub fn decide_plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, BotError> {
        self.warning = None;
        let hand = &st.heroes[hero as usize].hand;
        if hand.is_empty() {
            return Ok(Plan::Pass);
        }
        let mut legal = Vec::with_capacity(hand.len() + 1);
        hand_keys(
            hand,
            planning_open_for_second_card(game, st, hero),
            &mut legal,
        );
        let owned = [hero];
        let root = Root {
            kind: RootKind::Card { hero },
            owned: &owned,
            owner: hero,
        };
        let at = self.select(game, st, root, &legal)?;
        match legal[at] {
            Key::Card(card) => Ok(Plan::Commit(card)),
            Key::Finish => Ok(Plan::Finish),
            _ => Err(BotError::Illegal("a planning key that is not a card")),
        }
    }

    /// `choose_input`: the answer to the open request. `Ok(None)` only in the upgrade, when the rule of
    /// thumb has nothing to offer right now (the conductor advances the stack and asks again).
    pub fn decide_answer(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
    ) -> Result<Option<Answer>, BotError> {
        self.warning = None;
        let req = ask.request;
        if ask.owned.is_empty() {
            return Err(BotError::Refused("owned_hero_ids must be non-empty"));
        }
        if !ask.owned.contains(&ask.owner) {
            return Err(BotError::Refused(
                "decision owner must be in owned_hero_ids",
            ));
        }
        let owner_team = game.heroes.get(ask.owner as usize).map(|h| h.team);
        let addressed = match req.player {
            Player::Hero(h) => {
                if !ask.owned.contains(&h) {
                    return Err(BotError::Refused(
                        "the bot does not control the hero addressed by this request",
                    ));
                }
                game.heroes.get(h as usize).map(|g| g.team)
            }
            Player::Team(team) => {
                if !ask
                    .owned
                    .iter()
                    .any(|&h| game.heroes.get(h as usize).map(|g| g.team) == Some(team))
                {
                    return Err(BotError::Refused(
                        "the bot is not an eligible responder for the team-scoped request",
                    ));
                }
                Some(team)
            }
            Player::Simultaneous => None,
        };
        if addressed.is_some() && owner_team != addressed {
            return Err(BotError::Refused(
                "the decision owner is not on the request's addressed team",
            ));
        }
        // The requests the search does not branch on: only the global one (the upgrade) has an answer, and it comes from
        // `decision_policy`, without search. A hero or team request without an option is an error by whoever
        // calls or by the engine.
        if req.options.is_empty() || req.kind == ReqKind::UpgradePhase {
            if req.player == Player::Simultaneous {
                return Ok(self.decision_answer(game, st, ask));
            }
            return Err(BotError::Refused(
                "a non-branchable request addressed to a hero or team has no options",
            ));
        }
        let mut legal = Vec::with_capacity(req.options.len() + 1);
        request_keys(req, &mut legal);
        let root = Root {
            kind: RootKind::Input {
                kind: req.kind,
                player: req.player,
            },
            owned: ask.owned,
            owner: ask.owner,
        };
        let at = self.select(game, st, root, &legal)?;
        match legal[at] {
            Key::Skip => Ok(Some(Answer::Skip)),
            Key::Finish => Err(BotError::Illegal("a planning key at a request")),
            key => Ok(key.selection().map(Answer::Sel)),
        }
    }

    /// The answer from `decision_policy` (the rule of thumb with the upgrade rehearsals), over the request
    /// that only shows the bot heroes (`ask.owned`).
    fn decision_answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.decision.answer(game, st, ask)
    }

    /// Chooses the root move: the single-thread search, or the parallel one. Returns the index in `legal`.
    fn select(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
    ) -> Result<usize, BotError> {
        if self.workers.is_empty() || legal.len() < 2 {
            return self.select_alone(game, st, root, legal);
        }
        self.select_parallel(game, st, root, legal)
    }

    /// `ISMCTSStrategy.select`: the search on the thread of whoever asks, with the agent's rule of thumb.
    fn select_alone(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
    ) -> Result<usize, BotError> {
        let SearchBot {
            cfg,
            policy,
            root_prior,
            leaf,
            search,
            cancel,
            ..
        } = self;
        let control = control(cfg.timeout, cancel.as_ref());
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg: &cfg.search,
            seed: &cfg.seed,
        };
        let thumbs = Thumbs {
            policy,
            root: root_prior.as_mut(),
        };
        let outcome = search.run_with(&query, thumbs, leaf, &mut (), control)?;
        Ok(outcome.selected)
    }

    /// `RootParallelStrategy.select`: one search per worker, summed, and the lock over the sum.
    fn select_parallel(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
    ) -> Result<usize, BotError> {
        let control = control(self.cfg.timeout, self.cancel.as_ref());
        let seeds: Vec<u64> = (0..self.workers.len())
            .map(|_| {
                self.seeds
                    .getrandbits_u128(63)
                    .map_or(0, |bits| bits as u64)
            })
            .collect();
        let cfg = &self.cfg.search;
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg,
            // Each worker swaps the seed for its own.
            seed: &[],
        };
        let results: Vec<WorkerResult> = thread::scope(|scope| {
            let spawned: Vec<_> = self
                .workers
                .iter_mut()
                .zip(&seeds)
                .enumerate()
                .map(|(i, (worker, &seed))| {
                    thread::Builder::new()
                        .name(format!("goa2-search-{i}"))
                        .spawn_scoped(scope, move || worker.run(&query, seed, control))
                })
                .collect();
            spawned
                .into_iter()
                .map(|spawn| match spawn {
                    Err(e) => Err(format!("the worker thread did not start: {e}")),
                    Ok(handle) => handle.join().unwrap_or_else(|payload| {
                        Err(format!("the worker panicked: {}", panic_text(&payload)))
                    }),
                })
                .collect()
        });

        // Sums in the workers' order, as Python sums the futures in the order of sending.
        let mut merged: Vec<Option<Stat>> = vec![None; legal.len()];
        let mut priors: Vec<f64> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut visits = 0u64;
        for result in results {
            let (stats, worker_priors) = match result {
                Ok(ok) => ok,
                Err(why) => {
                    errors.push(why);
                    continue;
                }
            };
            if priors.is_empty() {
                priors = worker_priors;
            }
            for (slot, stat) in merged.iter_mut().zip(&stats) {
                let Some(stat) = stat else { continue };
                visits += u64::from(stat.visits);
                *slot = Some(match *slot {
                    None => *stat,
                    Some(sum) => Stat {
                        visits: sum.visits + stat.visits,
                        total: sum.total + stat.total,
                        total_sq: sum.total_sq + stat.total_sq,
                    },
                });
            }
        }
        if visits == 0 {
            // The stop request outweighs the workers' reason.
            if self
                .cancel
                .as_deref()
                .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            {
                return Err(SearchError::Cancelled.into());
            }
            return Err(BotError::Workers(errors.join("; ")));
        }
        if !errors.is_empty() {
            self.warning = Some(format!("root-parallel search: {}", errors.join("; ")));
        }
        let defense = matches!(
            root.kind,
            RootKind::Input {
                kind: ReqKind::SelectCardOrPass,
                ..
            }
        );
        let chosen = match self.cfg.search.evidence_z {
            Some(z) if !priors.is_empty() => lock::choose(
                &merged,
                &priors,
                z,
                defense,
                legal.iter().position(|k| k.is_pass()),
            ),
            _ => lock::robust(&merged).unwrap_or(0),
        };
        Ok(chosen)
    }
}

/// A decision's `Control`: the deadline (90% of the decision's deadline, counted from here) and the stop
/// request.
fn control(timeout: Option<Duration>, cancel: Option<&Arc<AtomicBool>>) -> Control<'_> {
    Control {
        deadline: timeout.map(|t| Instant::now() + t.mul_f64(DEADLINE_FRACTION)),
        cancel: cancel.map(|c| &**c),
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "panic without a message".into())
}

impl<L: Leaf + Send> Agent for SearchBot<L> {
    /// The error goes to `take_failure` and the move returned is a pass, which the conductor refuses with a
    /// full hand: the game stops instead of going on with an invented move.
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        match self.decide_plan(game, st, hero) {
            Ok(plan) => plan,
            Err(e) => {
                self.failure = Some(e);
                Plan::Pass
            }
        }
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        match self.decide_answer(game, st, ask) {
            Ok(answer) => answer,
            Err(e) => {
                self.failure = Some(e);
                None
            }
        }
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}
