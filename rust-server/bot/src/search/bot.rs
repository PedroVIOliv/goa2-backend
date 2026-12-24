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
    Control, Departures, Effort, Key, Leaf, Lines, Query, Root, RootKind, Search, SearchConfig,
    SearchError, Thumbs, hand_keys, request_keys,
};
use crate::agent::{Agent, Answer, Ask, Plan};
use crate::thumb::Thumb;
use goa2::domain::state::{Game, State};
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::{Player, ReqKind};
use goa2::py::PyRandom;
use sha2::{Digest, Sha256};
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

/// A second, longer search for a share of the decisions (KataGo's playout cap randomization): the generator
/// plays most decisions with `SearchBotConfig::search` and, with probability `share`, runs `search`
/// instead and leaves the visits of that decision for whoever records it (`SearchBot::take_full_root`).
#[derive(Clone, Debug)]
pub struct FullSearch {
    /// The share of the decisions with more than one legal move that run the full search, in (0, 1].
    pub share: f64,
    /// The full search's configuration (the generator's: `production(n).without_lock()`).
    pub search: SearchConfig,
}

/// A full decision's root: each legal move and the visits it got, in the order of `legal`.
pub type FullRoot = Vec<(Key, u32)>;

/// What the full search keeps between decisions: three counters and one root, nothing that grows.
struct Full {
    plan: FullSearch,
    /// The decisions with more than one legal move so far: the next one's index in the draw.
    decisions: u64,
    /// Of them, the full ones.
    full: u64,
    /// The last decision's root, if it was a full one and nobody took it yet.
    root: Option<FullRoot>,
}

impl Full {
    /// Whether this decision runs the full search. The draw is a function of the bot's seed and the
    /// decision's index only: no generator that other draws share, no thread, no clock. A decision
    /// with fewer than two legal moves does not search and does not count.
    fn draw(&mut self, legal: usize, seed: &[u8]) -> bool {
        self.root = None;
        if legal < 2 {
            return false;
        }
        let full = full_draw(seed, self.decisions, self.plan.share);
        self.decisions += 1;
        self.full += u64::from(full);
        full
    }

    /// Keeps the root of the full decision that just searched (nothing if no child got a visit).
    fn keep(&mut self, stats: &[Option<Stat>], legal: &[Key]) {
        let root: FullRoot = legal
            .iter()
            .zip(stats)
            .map(|(&key, stat)| (key, stat.map_or(0, |s| s.visits)))
            .collect();
        if root.iter().any(|&(_, visits)| visits > 0) {
            self.root = Some(root);
        }
    }
}

/// Whether decision `index` of the bot born from `seed` is a full one: a SHA-256 of the seed and the
/// index, its first 53 bits read as a number in [0, 1), below `share`.
fn full_draw(seed: &[u8], index: u64, share: f64) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(b"goa2-full-search-v1");
    hasher.update(seed);
    hasher.update(index.to_be_bytes());
    let digest = hasher.finalize();
    let mut word = [0u8; 8];
    word.copy_from_slice(&digest[..8]);
    ((u64::from_be_bytes(word) >> 11) as f64) / ((1u64 << 53) as f64) < share
}

/// A worker of the parallel search: what one decision of it uses and leaves for the next.
struct Worker<L> {
    search: Search,
    policy: Thumb,
    root_prior: Option<Thumb>,
    leaf: L,
}

/// What a worker returns: the statistics of each root option, its prior and the rule of thumb's own
/// (the same unless `net_prior` mixed the network in), and each option's best line
/// (`Search::root_lines`), or why it did not come out.
type WorkerResult = Result<(Vec<Option<Stat>>, Vec<f64>, Vec<f64>, Vec<Option<Stat>>), String>;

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
                self.search.thumb_priors().to_vec(),
                self.search.root_lines().to_vec(),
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
    /// How far the searches went from the rule of thumb's favourites (`departures`).
    departures: Departures,
    /// The full search, off (`None`) unless `set_full_search` turned it on; off it costs one branch.
    full: Option<Full>,
    /// How much the searches simulated (`effort`).
    effort: Effort,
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
            // A worker plays the styles of the thumb it copies (not the default ones).
            let styled = |thumb: &Thumb| {
                let styles: Vec<_> = (0..game.heroes.len())
                    .map(|h| *thumb.style_of(h as u8))
                    .collect();
                Thumb::for_team(game, &[0], thumb.config).with_styles(&styles)
            };
            (0..cfg.workers)
                .map(|_| Worker {
                    search: Search::new(),
                    policy: styled(&policy),
                    root_prior: root_prior.as_ref().map(styled),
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
            departures: Departures::default(),
            full: None,
            effort: Effort::default(),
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

    /// Turns on the full search (`FullSearch`). Only for the single-thread bot: the parallel search sums
    /// several workers' roots and has no use for it.
    pub fn set_full_search(&mut self, plan: FullSearch) -> Result<(), BotError> {
        if !self.workers.is_empty() {
            return Err(SearchError::Config("the full search needs a single-thread bot").into());
        }
        if !(plan.share > 0.0 && plan.share <= 1.0) {
            return Err(SearchError::Config("the full search's share is in (0, 1]").into());
        }
        plan.search.validate()?;
        self.full = Some(Full {
            plan,
            decisions: 0,
            full: 0,
            root: None,
        });
        Ok(())
    }

    /// The root of the last decision, once, if it ran the full search.
    pub fn take_full_root(&mut self) -> Option<FullRoot> {
        self.full.as_mut()?.root.take()
    }

    /// The decisions that could search so far, and how many of them ran the full search.
    pub fn full_counts(&self) -> (u64, u64) {
        self.full.as_ref().map_or((0, 0), |f| (f.decisions, f.full))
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

    /// How far the searches so far went from the rule of thumb's favourites: two counters, and
    /// nothing else is kept.
    pub fn departures(&self) -> Departures {
        self.departures
    }

    /// How much the searches so far simulated and how many a deadline cut: three counters, and nothing
    /// else is kept.
    pub fn effort(&self) -> Effort {
        self.effort
    }

    /// The single-thread search's last tree under the root (`Search::root_detail`); empty with workers.
    pub fn root_detail(&self) -> Vec<super::Branch> {
        self.search.root_detail()
    }

    /// The single-thread search's last root prior (`Search::priors`), aligned with the moves.
    pub fn root_priors(&self) -> &[f64] {
        self.search.priors()
    }

    /// The search configuration the decisions run with.
    pub fn search_config(&self) -> &SearchConfig {
        &self.cfg.search
    }

    /// Takes the best line out of the lock's reading (`SearchConfig::best_line`): an option is worth its
    /// own mean again, as before 12/12/2026. **Only for measuring the line** (`live_league`): the
    /// server never calls it.
    pub fn without_lines(&mut self) {
        self.cfg.search.best_line = Lines::Off;
    }

    /// Puts the line back as 12/12/2026 read it: the most visited child, whatever it is
    /// (`Lines::Any`). **Only for measuring the next-step reading against it** (`live_league`): the
    /// server never calls it.
    pub fn with_any_line(&mut self) {
        self.cfg.search.best_line = Lines::Any;
    }

    /// Takes the lock off this bot (`SearchConfig::without_lock`): the move is the most robust child.
    /// **Only for measuring the lock** (`live_league`): the server never calls it.
    pub fn without_lock(&mut self) {
        self.cfg.search = self.cfg.search.clone().without_lock();
    }

    /// Counts a search that completed `simulations` against the `budget` it had (`Effort`).
    fn spent(&mut self, simulations: u64, budget: u64) {
        self.effort.decisions += 1;
        self.effort.simulations += simulations;
        self.effort.cut += u64::from(simulations < budget);
    }

    /// Counts a decision (`departed`: see `departure`).
    fn note(&mut self, departed: Option<bool>) {
        if let Some(off) = departed {
            self.departures.decisions += 1;
            self.departures.off_thumb += u64::from(off);
        }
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
            full,
            ..
        } = self;
        let control = control(cfg.timeout, cancel.as_ref());
        let drawn = full
            .as_mut()
            .is_some_and(|f| f.draw(legal.len(), &cfg.seed));
        let config = match full.as_ref() {
            Some(f) if drawn => &f.plan.search,
            _ => &cfg.search,
        };
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg: config,
            seed: &cfg.seed,
        };
        let thumbs = Thumbs {
            policy,
            root: root_prior.as_mut(),
        };
        let outcome = search.run_with(&query, thumbs, leaf, &mut (), control)?;
        if let Some(f) = full.as_mut().filter(|_| drawn) {
            f.keep(search.root_stats(), legal);
        }
        let departed = departure(search.thumb_priors(), legal.len(), outcome.selected);
        let budget = u64::from(cfg.search.iterations);
        self.note(departed);
        if outcome.skipped.is_none() {
            self.spent(u64::from(outcome.simulations), budget);
        }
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
        // The best lines add up the same way, each worker's own (the most-visited child of its tree):
        // the workers need not agree on which destination that is, each is an estimate of one value. A worker
        // that reached an option by a detour (`Lines::NextStep`) hands no line for it, and the others' add up:
        // a detour that only some workers drew is a world the others never did.
        let mut best_lines: Vec<Option<Stat>> = Vec::new();
        let mut priors: Vec<f64> = Vec::new();
        let mut thumb_priors: Vec<f64> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut visits = 0u64;
        for result in results {
            let (stats, worker_priors, worker_thumb, worker_lines) = match result {
                Ok(ok) => ok,
                Err(why) => {
                    errors.push(why);
                    continue;
                }
            };
            if priors.is_empty() {
                priors = worker_priors;
                thumb_priors = worker_thumb;
            }
            if best_lines.is_empty() {
                best_lines = vec![None; worker_lines.len()];
            }
            for (slot, line) in best_lines.iter_mut().zip(&worker_lines) {
                *slot = match (*slot, line) {
                    (sum, None) => sum,
                    (None, Some(l)) => Some(*l),
                    (Some(sum), Some(l)) => Some(Stat {
                        visits: sum.visits + l.visits,
                        total: sum.total + l.total,
                        total_sq: sum.total_sq + l.total_sq,
                    }),
                };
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
                &best_lines,
                &priors,
                z,
                defense,
                legal.iter().position(|k| k.is_pass()),
            ),
            _ => lock::robust(&merged).unwrap_or(0),
        };
        self.note(departure(&thumb_priors, legal.len(), chosen));
        let budget = self.workers.len() as u64 * u64::from(self.cfg.search.iterations);
        self.spent(visits, budget);
        Ok(chosen)
    }
}

/// Whether a decision counts for `Departures` and, if it does, whether it left the rule of thumb:
/// `None` without a root prior or with a single legal move, otherwise `Some(true)` if `selected` is
/// not one of the favourites of `priors`, the rule of thumb's own (`Search::thumb_priors`: with
/// `net_prior` on, a move the network's policy raised to favourite counts as off the rule of thumb).
fn departure(priors: &[f64], legal: usize, selected: usize) -> Option<bool> {
    (!priors.is_empty() && legal > 1).then(|| !lock::is_favourite(priors, selected))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_draw_depends_only_on_the_seed_and_the_index() {
        let seed = [7u8; 32];
        let first: Vec<bool> = (0..64).map(|i| full_draw(&seed, i, 0.25)).collect();
        let again: Vec<bool> = (0..64).map(|i| full_draw(&seed, i, 0.25)).collect();
        assert_eq!(first, again);
        // Another seed is another sequence.
        let other: Vec<bool> = (0..64).map(|i| full_draw(&[8u8; 32], i, 0.25)).collect();
        assert_ne!(first, other);
        // A larger share only adds decisions: the draw is one number against a bar.
        for i in 0..2_000 {
            assert!(!full_draw(&seed, i, 0.25) || full_draw(&seed, i, 0.5));
        }
    }

    #[test]
    fn the_full_draw_hits_the_share_and_its_ends() {
        let seed = [3u8; 32];
        for share in [0.1, 0.25, 0.5, 0.9] {
            let hits = (0..20_000).filter(|&i| full_draw(&seed, i, share)).count();
            let rate = hits as f64 / 20_000.0;
            assert!((rate - share).abs() < 0.02, "share {share}: {rate}");
        }
        assert!((0..2_000).all(|i| full_draw(&seed, i, 1.0)));
        assert!((0..2_000).all(|i| !full_draw(&seed, i, 0.0)));
    }
}
