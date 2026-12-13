//! The search (B8): single-perspective ISMCTS, with the rule of thumb playing for everyone.
//!
//! Reference: `automata/search/ismcts/engine.py` (`search`, `_simulate`, `_rollout`,
//! `_Simulator`), `node.py`, `strategy.py` (the lock and `skip_settled_roots`), `continuation.py` and
//! `heuristic.py` (`HeuristicPrior`, `HeuristicLeafEvaluator`). Design in
//! `docs/pesquisa/bot-no-rust.md`, section 3.
//!
//! **A search** is one decision: the root is a hero's planning or a request for an answer; the
//! search's draw generator is born from the team's 256-bit seed and spends the same words as Python's
//! `random.Random`, in the same order. Each simulation (1) draws the hidden (`determinize`,
//! B7), (2) descends the tree (UCB1, or PUCT at the root with the rule of thumb's prior, and progressive
//! widening), (3) at the expansion applies the move and plays **2 rounds** with the rule of thumb for everyone
//! (the continuation), (4) gives the leaf's score (`Leaf`) or 1/0 if the game ended, (5) sums the value along
//! the whole path. Then the lock (`lock`) chooses the move among the root's statistics.
//!
//! **Who decides inside the simulation.** The heroes that the team owning the search controls (`owned`) are
//! the MAX nodes; everything else (the other heroes, the enemy team, the upgrade phase) answers by the
//! team's rule of thumb (`Thumb::for_team`), which is **one** `HeuristicAgent` per team with **one**
//! generator, spent by all the heroes and by all the roles (environment, continuation, prior).
//!
//! **Memory.** Everything is bounded: the tree has at most `iterations + 1` nodes (one expansion per
//! simulation) and `iterations` does not exceed `MAX_ITERATIONS`; the workspaces (the list of
//! moves, the scores, the path, the guards' sets) are reused from one decision to the
//! next; each simulation works on a copy of the state (the big blocks are `Arc`s, copied only
//! on write) that dies at its end. Nothing grows with the number of decisions.

mod bot;
mod engine;
mod guard;
mod hybrid;
mod key;
mod leaf;
/// The lock, for the probes that re-read one search's statistics under another reading
/// (`server/examples/line_survey.rs`); the search never needs it from outside.
#[doc(hidden)]
pub mod lock;
mod pool;
mod prior;
mod tree;

pub use bot::{
    BotError, DEADLINE_FRACTION, FullRoot, FullSearch, MAX_WORKERS, SearchBot, SearchBotConfig,
};
pub use engine::Decision;
pub use hybrid::{HybridLeaf, NetValue, Reach, StableValue};
pub use key::{Key, hand_keys, request_keys};
pub use leaf::{Leaf, LeafAt, Material, Recorded, public_material};
pub use lock::{MIN_VISITS, Stat};
pub use pool::{NetPool, PooledNet};

use goa2::domain::board::Team;
use goa2::domain::state::{Game, State};
use goa2::engine::{Player, ReqKind};
use goa2::error::InputError;
use goa2::py::PyRandom;
use std::fmt;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use crate::determinize;
use crate::thumb::Thumb;

/// The lock only counts with `evidence_z`: production's `z` (`PROD_EVIDENCE_Z`).
pub const PROD_EVIDENCE_Z: f64 = 3.0;

/// The cap of simulations per decision (and with it the tree's: `MAX_ITERATIONS + 1` nodes). Production
/// uses 9; B0's measurements, up to 32.
pub const MAX_ITERATIONS: u32 = 4096;

/// Production's `SearchConfig` (the hybrid generator's: `--hybrid --iterations N`, continuation leaf
/// of 2 rounds).
#[derive(Clone, Debug, PartialEq)]
pub struct SearchConfig {
    /// Simulations per decision (`iterations`).
    pub iterations: u32,
    /// `uct_c`: UCB1's exploration term outside the root.
    pub uct_c: f64,
    /// `puct_c`: the prior's weight outside the root (0: the prior only orders the widening).
    pub puct_c: f64,
    /// `root_puct_c`: the prior's weight at the root.
    pub root_puct_c: Option<f64>,
    /// `widening_c`, `widening_alpha`: the progressive widening outside the root.
    pub widening_c: f64,
    pub widening_alpha: f64,
    /// `root_widening_c`, `root_widening_alpha`: the root's.
    pub root_widening_c: Option<f64>,
    pub root_widening_alpha: Option<f64>,
    /// `cutoff_limit` in rounds: how many rounds the continuation plays.
    pub cutoff_rounds: u16,
    /// `max_advance_steps`: loop turns per simulation.
    pub max_advance_steps: u32,
    /// `max_advance_transitions`: transitions per advance.
    pub max_advance_transitions: u32,
    /// `max_forced_decisions`: forced decisions per path.
    pub max_forced_decisions: u32,
    /// `use_prior`: the rule of thumb's prior orders the widening and weighs at the root.
    pub use_prior: bool,
    /// `evidence_z`: the lock's `z` (`None`: plays the most robust child).
    pub evidence_z: Option<f64>,
    /// `skip_settled_roots`: does not simulate the root where the prior has a single favorite (only counts with
    /// fewer than `2 * MIN_VISITS` simulations and the lock on: a longer search could
    /// contradict the favorite).
    pub skip_settled_roots: bool,
    /// `net_prior`: the weight `w` of the network's policy head in the root's prior,
    /// `(1 - w) * rule of thumb + w * network` (`prior.rs`); 0 is off, and off costs one comparison
    /// per decision and changes nothing. Only the root's prior (its widening order, its PUCT term, the
    /// lock's favourites, the settled root); inside the tree the rule of thumb's scores stay. It needs a
    /// leaf with a policy head (`StableValue::policy`: `NetValue`).
    pub net_prior: f64,
    /// `best_line`: how the lock reads the line below an option (see `lock` and `Lines`). Off in the
    /// generation's search (`production`: its data and Python's proofs stay as they were), the next
    /// step of the action in the live server's (`classic`).
    pub best_line: Lines,
}

/// What the lock reads below a root option, when it reads the option's best line at all (`lock`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Lines {
    /// Nothing: an option is worth its mean over everything explored below it (the generation's search,
    /// and the live server's before 12/12/2026).
    Off,
    /// The option's most visited child, whatever that child is (12/12/2026 to 13/12/2026). A child that
    /// is the next turn's planning, or another hero's request, sets an option worth its mean against a
    /// handful of visits (the notebook's Swift, round 6, turn 4). Kept to measure the old reading.
    Any,
    /// The most visited child only when it is the next step of the same action: the very next decision
    /// of the same hero in the same turn, with nobody else answering in between, in every world that
    /// reached it (`Engine::follows`). A fast travel's destination, an attack's target.
    NextStep,
}

impl SearchConfig {
    /// The live server bot's configuration (`bot_factory.agent_for_spec`, the classic
    /// `ismcts`): `SearchConfig(iterations=…, cutoff_limit=horizon)` with the rest at Python's
    /// default (without the root's PUCT nor its own widening, which belong to the network bot) and the
    /// lock on (`evidence_z=PROD_EVIDENCE_Z`). **Without** `skip_settled_roots`: the server's
    /// factory does not turn it on, the search simulates every root with more than one move.
    pub fn classic(iterations: u32, horizon: u16) -> SearchConfig {
        SearchConfig {
            iterations,
            uct_c: 1.4,
            puct_c: 0.0,
            root_puct_c: None,
            widening_c: 2.0,
            widening_alpha: 0.5,
            root_widening_c: None,
            root_widening_alpha: None,
            cutoff_rounds: horizon,
            max_advance_steps: 10_000,
            max_advance_transitions: 1024,
            max_forced_decisions: 256,
            use_prior: true,
            evidence_z: Some(PROD_EVIDENCE_Z),
            skip_settled_roots: false,
            net_prior: 0.0,
            best_line: Lines::NextStep,
        }
    }

    /// The production generator's configuration with `iterations` simulations (9 in production).
    pub fn production(iterations: u32) -> SearchConfig {
        SearchConfig {
            iterations,
            uct_c: 1.4,
            puct_c: 0.0,
            root_puct_c: Some(1.5),
            widening_c: 2.0,
            widening_alpha: 0.5,
            root_widening_c: Some(1.0),
            root_widening_alpha: Some(0.5),
            cutoff_rounds: 2,
            max_advance_steps: 10_000,
            max_advance_transitions: 1024,
            max_forced_decisions: 256,
            use_prior: true,
            evidence_z: Some(PROD_EVIDENCE_Z),
            skip_settled_roots: iterations < 2 * MIN_VISITS,
            net_prior: 0.0,
            best_line: Lines::Off,
        }
    }

    /// The same search without the lock: the move is the most robust child (`evidence_z: None`),
    /// and `skip_settled_roots` goes off with it, as the validation requires.
    pub fn without_lock(self) -> SearchConfig {
        SearchConfig {
            evidence_z: None,
            skip_settled_roots: false,
            ..self
        }
    }

    /// The same search with the network's policy head mixed into the root's prior at weight `w`
    /// (`net_prior`); 0 is the search as it was.
    pub fn with_net_prior(self, w: f64) -> SearchConfig {
        SearchConfig {
            net_prior: w,
            ..self
        }
    }

    fn validate(&self) -> Result<(), SearchError> {
        if self.iterations == 0 {
            return Err(SearchError::Config("iterations must be positive"));
        }
        if self.iterations > MAX_ITERATIONS {
            return Err(SearchError::Config("iterations above the tree ceiling"));
        }
        if self.max_advance_steps < 1 {
            return Err(SearchError::Config("max_advance_steps must be positive"));
        }
        if !(0.0..=1.0).contains(&self.net_prior) {
            return Err(SearchError::Config("net_prior is a weight from 0 to 1"));
        }
        if self.net_prior > 0.0 && !self.use_prior {
            return Err(SearchError::Config(
                "net_prior mixes into the prior: it needs use_prior",
            ));
        }
        if self.skip_settled_roots
            && (self.evidence_z.is_none() || self.iterations >= 2 * MIN_VISITS)
        {
            return Err(SearchError::Config(
                "skip_settled_roots is only sound for an evidence search with fewer than 16 simulations",
            ));
        }
        Ok(())
    }
}

/// Why the search did not come out. In Python almost all are exceptions that bring down the generator's game;
/// here they come back as `Err` and the caller decides (the `SearchBot` keeps the failure and the game is
/// discarded).
#[derive(Clone, Debug, PartialEq)]
pub enum SearchError {
    /// The configuration is not valid.
    Config(&'static str),
    /// A root with no move at all (`ValueError`).
    NoLegal,
    /// The root is not the decision that the caller said, or its moves are not the engine's
    /// (`RootMismatchError`).
    RootMismatch(&'static str),
    /// The hidden draw did not come out.
    Determinize(determinize::Error),
    /// The engine refused an input of the simulation.
    Engine(InputError),
    /// The simulation does not advance: a guard fired (`SearchProgressionError`).
    Progression {
        reason: &'static str,
        phase: &'static str,
        round: u16,
        turn: u8,
        stack_depth: usize,
        top_step: Option<String>,
    },
    /// More loop turns than the cap (`SearchAdvanceLimitExceeded`).
    AdvanceLimit { steps: u32 },
    /// The game ended with no winner that the team recognizes (`terminal_reward` fails closed).
    NoWinner,
    /// The rule of thumb did not answer a request of the simulation.
    NoAnswer(&'static str),
    /// The continuation chose a move outside the legal ones (`ValueError`).
    IllegalContinuation,
    /// The leaf did not give a valid score.
    Leaf(&'static str),
    /// The translation or the network refused the leaf's position.
    Value(String),
    /// The leaf's score outside [-1, 1] or not finite (`LeafEvaluation`).
    LeafRange(f64),
    /// The tree went past the node cap (the safety net: the loop does not allow it).
    TreeFull { nodes: usize },
    /// The decision's deadline passed before any simulation finished (`SearchDeadlineExceeded`:
    /// with at least one complete simulation the search returns what it has).
    Deadline,
    /// The caller asked to stop (the game closed or was deleted in the middle of the search).
    Cancelled,
    /// A case the search does not expect.
    Internal(&'static str),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SearchError::Config(why) => write!(f, "invalid search configuration: {why}"),
            SearchError::NoLegal => f.write_str("the search root has no move"),
            SearchError::RootMismatch(why) => write!(f, "the root does not check out: {why}"),
            SearchError::Determinize(e) => write!(f, "{e}"),
            SearchError::Engine(e) => write!(f, "the engine refused the simulation: {e}"),
            SearchError::Progression {
                reason,
                phase,
                round,
                turn,
                stack_depth,
                top_step,
            } => write!(
                f,
                "the simulation does not advance ({reason}): phase {phase}, round {round}, turn {turn}, stack {stack_depth}, top {}",
                top_step.as_deref().unwrap_or("-")
            ),
            SearchError::AdvanceLimit { steps } => {
                write!(f, "more than {steps} loop turns in one simulation")
            }
            SearchError::NoWinner => f.write_str("the game ended without a recognized winner"),
            SearchError::NoAnswer(what) => write!(f, "the rule of thumb did not answer: {what}"),
            SearchError::IllegalContinuation => {
                f.write_str("the continuation chose a move outside the legal ones")
            }
            SearchError::Leaf(why) => write!(f, "the leaf gave no score: {why}"),
            SearchError::Value(why) => write!(f, "the leaf could not evaluate the position: {why}"),
            SearchError::LeafRange(v) => write!(f, "the leaf score {v} is not in [-1, 1]"),
            SearchError::TreeFull { nodes } => write!(f, "the tree went past {nodes} nodes"),
            SearchError::Deadline => f.write_str("ISMCTS decision deadline exceeded"),
            SearchError::Cancelled => f.write_str("the search was cancelled"),
            SearchError::Internal(what) => write!(f, "internal search error: {what}"),
        }
    }
}

impl std::error::Error for SearchError {}

impl From<determinize::Error> for SearchError {
    fn from(e: determinize::Error) -> SearchError {
        SearchError::Determinize(e)
    }
}

/// Which decision is the root (`RootTarget`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RootKind {
    /// `hero`'s planning.
    Card { hero: u8 },
    /// The open request, of `kind` and for `player`.
    Input { kind: ReqKind, player: Player },
}

/// The root: the decision and who decides it.
#[derive(Copy, Clone, Debug)]
pub struct Root<'a> {
    pub kind: RootKind,
    /// `owned_hero_ids`: the heroes that the team owning the search controls; only their decisions are
    /// tree nodes. In planning, only the hero; in a request, whoever can answer.
    pub owned: &'a [u8],
    /// `decision_owner_hero_id`: the hero on whose behalf the search is made (the hidden draw's
    /// perspective); the first of `owned`.
    pub owner: u8,
}

/// What a search decision asks for: the game and the state, the root, the moves, the configuration and the
/// team's 256-bit search seed.
#[derive(Copy, Clone, Debug)]
pub struct Query<'a> {
    pub game: &'a Game,
    pub st: &'a State,
    pub root: Root<'a>,
    /// The moves in the caller's order (the tie-break's); they have to be the engine's (the root checks).
    pub legal: &'a [Key],
    pub cfg: &'a SearchConfig,
    /// In bytes, most significant first: the search generator is born from it at each decision.
    pub seed: &'a [u8],
}

/// Why a root was not simulated.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// A single move: nothing to choose.
    Singleton,
    /// The prior has a single favorite and the search is too short to contradict it (`skip_settled_roots`).
    Settled,
}

/// What the search decided.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Outcome {
    /// The most robust child (`result.best_key`), index in `legal`.
    pub best: usize,
    /// The move after the lock (`StrategyResult.selected_index`), index in `legal`.
    pub selected: usize,
    /// Why there was no simulation, if there was none.
    pub skipped: Option<Skipped>,
    /// Simulations done.
    pub simulations: u32,
}

/// How far a bot's searches went from the rule of thumb's favourites (`SearchBot::departures`): of the
/// decisions where the root had a prior and more than one legal move, how many played a move that
/// is not among `lock::favourites` of that prior. A root settled without simulation (`Skipped::Settled`)
/// plays the favourite, so it counts as on the rule of thumb.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Departures {
    /// Decisions counted.
    pub decisions: u64,
    /// Of them, those whose move was not a favourite.
    pub off_thumb: u64,
}

/// How much a bot's searches simulated (`SearchBot::effort`), to see what a deadline cost: of the
/// decisions that ran simulations (a root with a single move, or one settled by the prior alone, runs
/// none and is not counted), how many simulations they completed and how many were cut short.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Effort {
    /// Decisions that ran simulations.
    pub decisions: u64,
    /// Simulations completed in them, all the workers added.
    pub simulations: u64,
    /// Decisions that ended before every worker did its `iterations`: the deadline (or a worker that
    /// started after it) cut them.
    pub cut: u64,
}

/// A revealed child of the root and the moves revealed under it (`Search::root_detail`).
#[derive(Clone, Debug)]
pub struct Branch {
    pub key: Key,
    pub stat: Stat,
    /// Every visit to this child reached it as the next step of the root's action (`Node::detour` clear;
    /// only noted with `Lines::NextStep`, otherwise true).
    pub next_step: bool,
    pub below: Vec<(Key, Stat)>,
}

/// What a simulation left, for whoever wants to check (`Watch`).
#[derive(Copy, Clone, Debug)]
pub struct SimTrace<'a> {
    /// Words of the search generator spent since the start of the decision: before and after the simulation.
    pub words: (u64, u64),
    /// Words of the team's rule-of-thumb generator (hero 0 of the team's): before and after.
    pub agent_words: (u64, u64),
    /// The index (in `legal`) of the root option that took the visit.
    pub child: Option<usize>,
    /// The value returned to the root, in [0, 1].
    pub value: f64,
    /// How many nodes below the root the visit went through.
    pub depth: usize,
    /// The scores of the leaves asked for, in order.
    pub leaves: &'a [f64],
}

/// Whoever wants to see each simulation. Off (`()`) it vanishes at compile time.
pub trait Watch {
    fn simulated(&mut self, _trace: &SimTrace<'_>) {}
}

impl Watch for () {}

/// What rules the search from outside it: the deadline and the stop request (the live server; the generation
/// does not use it and pays nothing for it).
#[derive(Copy, Clone, Debug, Default)]
pub struct Control<'a> {
    /// The time at which the search stops, returning the simulations that have already finished (Python's `deadline`,
    /// 90% of the decision's deadline). With no complete simulation, the error is `Deadline`.
    pub deadline: Option<Instant>,
    /// When someone turns it on (the game closed, the server is shutting down), the search ends with
    /// `Cancelled` at the next check point.
    pub cancel: Option<&'a AtomicBool>,
}

impl Control<'_> {
    fn active(&self) -> bool {
        self.deadline.is_some() || self.cancel.is_some()
    }
}

/// The search's rules of thumb: the team's (environment, continuation and prior of every option) and,
/// optionally, another only for the root's prior (Python's `root_prior`: the server's agent
/// creates it with `exact_cards`, which asks the engine what each card offers, too expensive
/// inside the simulation). Without the second, the root's is the team's.
pub struct Thumbs<'a> {
    pub policy: &'a mut Thumb,
    pub root: Option<&'a mut Thumb>,
}

/// What the guards and the search loop reuse between simulations and decisions.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    pub(crate) guard: guard::Guard,
    /// The moves of the node in progress, the scores, the widening order, the selection's ties, the path.
    pub(crate) legal: Vec<Key>,
    /// The continuation's moves (the `rollout` loop, which runs inside the descent).
    pub(crate) legal_roll: Vec<Key>,
    pub(crate) weights: Vec<f64>,
    /// The scores of the root's prior (before the softmax), which order the root's widening.
    pub(crate) root_weights: Vec<f64>,
    /// The softmax of the scores of the node outside the root (only with `puct_c > 0`).
    pub(crate) node_priors: Vec<f64>,
    pub(crate) option_scores: Vec<f64>,
    pub(crate) priors: Vec<f64>,
    pub(crate) order: Vec<u32>,
    pub(crate) top: Vec<usize>,
    pub(crate) path: Vec<tree::NodeId>,
    pub(crate) leaves: Vec<f64>,
    /// The root's statistics, aligned with `legal`, and its prior.
    pub(crate) root_stats: Vec<Option<Stat>>,
    /// Each root option's best line (`lock::line`), aligned with `legal`; empty with `Lines::Off`.
    pub(crate) root_lines: Vec<Option<Stat>>,
    /// With `net_prior`: the network's distribution over `legal` and the rule of thumb's own prior, which
    /// `priors` stopped being once mixed. Empty when the option is off.
    pub(crate) net_probs: Vec<f64>,
    pub(crate) thumb_priors: Vec<f64>,
    /// The last decision's `priors` are the mix (`thumb_priors` holds the rule's).
    pub(crate) mixed: bool,
}

impl Scratch {
    /// The bytes the workspaces hold (the reserved capacity).
    pub(crate) fn bytes(&self) -> usize {
        use std::mem::size_of;
        self.guard.bytes()
            + (self.legal.capacity() + self.legal_roll.capacity()) * size_of::<Key>()
            + (self.weights.capacity()
                + self.root_weights.capacity()
                + self.node_priors.capacity()
                + self.option_scores.capacity()
                + self.priors.capacity()
                + self.net_probs.capacity()
                + self.thumb_priors.capacity()
                + self.leaves.capacity())
                * size_of::<f64>()
            + self.order.capacity() * size_of::<u32>()
            + self.top.capacity() * size_of::<usize>()
            + self.path.capacity() * size_of::<tree::NodeId>()
            + (self.root_stats.capacity() + self.root_lines.capacity()) * size_of::<Option<Stat>>()
    }
}

/// The search: the tree and the workspaces, reused from one decision to the next.
#[derive(Debug, Default)]
pub struct Search {
    tree: tree::Tree,
    scratch: Scratch,
    /// The root's prior of the last decision (aligned with `legal`), if there was one.
    has_priors: bool,
}

impl Search {
    pub fn new() -> Search {
        Search::default()
    }

    /// The prior (softmax of the rule of thumb's scores, mixed with the network's policy when
    /// `net_prior` is on) of each root option of the last decision, in the order of `legal`; empty if the
    /// search did not score (a single move, no prior). It is the prior the search used: the lock's favourites
    /// are its.
    pub fn priors(&self) -> &[f64] {
        if self.has_priors {
            &self.scratch.priors
        } else {
            &[]
        }
    }

    /// The rule of thumb's own prior of the last decision: `priors` unless `net_prior` mixed the network in.
    /// What `Departures` measures against (a move off the rule of thumb's favourites).
    pub fn thumb_priors(&self) -> &[f64] {
        if self.has_priors && self.scratch.mixed {
            &self.scratch.thumb_priors
        } else {
            self.priors()
        }
    }

    /// The statistics of each child of the root of the last decision, in the order of `legal` (`None`: the
    /// option did not get a child).
    pub fn root_stats(&self) -> &[Option<Stat>] {
        &self.scratch.root_stats
    }

    /// The best line below each root option of the last decision, in the order of `legal` (`None`: no
    /// child below it had enough visits, or the child is not the next step of the action: `Lines`); empty
    /// with `Lines::Off`.
    pub fn root_lines(&self) -> &[Option<Stat>] {
        &self.scratch.root_lines
    }

    /// The root of the last decision: visits and the two sums.
    pub fn root_total(&self) -> Stat {
        let n = self.tree.node(tree::ROOT);
        Stat {
            visits: n.visits,
            total: n.total,
            total_sq: n.total_sq,
        }
    }

    /// What the last decision's tree holds under the root: each revealed child with its visits and sums,
    /// and below it the moves revealed there (the destination after a fast travel, the target after an
    /// attack), in the order they were revealed. For the probes and the notebook's diagnoses; the search
    /// never reads it.
    pub fn root_detail(&self) -> Vec<Branch> {
        let stat = |id| {
            let n = self.tree.node(id);
            Stat {
                visits: n.visits,
                total: n.total,
                total_sq: n.total_sq,
            }
        };
        let mut out: Vec<Branch> = self
            .tree
            .children(tree::ROOT)
            .map(|(key, id)| Branch {
                key,
                stat: stat(id),
                next_step: !self.tree.node(id).detour,
                below: self.tree.children(id).map(|(k, c)| (k, stat(c))).collect(),
            })
            .collect();
        out.reverse();
        for branch in &mut out {
            branch.below.reverse();
        }
        out
    }

    /// Nodes and bytes of the last decision's tree (the reserved capacity, what actually weighs).
    pub fn tree_size(&self) -> (usize, usize) {
        (self.tree.len(), self.tree.bytes())
    }

    /// The bytes the search holds between decisions: the tree and the workspaces (the
    /// reserved capacity). Rises up to the cap of the largest decision seen and does not go past it.
    pub fn bytes(&self) -> usize {
        self.tree.bytes() + self.scratch.bytes()
    }

    /// A decision: the search of `cfg.iterations` simulations from `st` and the lock.
    ///
    /// - `query`: the state, the root, the moves, the configuration and the seed;
    /// - `thumb`: **the team's** rule of thumb (`Thumb::for_team`): plays the environment, the continuation
    ///   and gives the prior;
    /// - `leaf`: the leaf's score.
    pub fn run<W: Watch>(
        &mut self,
        query: &Query<'_>,
        thumb: &mut Thumb,
        leaf: &mut dyn Leaf,
        watch: &mut W,
    ) -> Result<Outcome, SearchError> {
        let thumbs = Thumbs {
            policy: thumb,
            root: None,
        };
        self.run_with(query, thumbs, leaf, watch, Control::default())
    }

    /// `run`, with the deadline, the stop request and the root prior's own rule of thumb.
    pub fn run_with<W: Watch>(
        &mut self,
        query: &Query<'_>,
        thumbs: Thumbs<'_>,
        leaf: &mut dyn Leaf,
        watch: &mut W,
        control: Control<'_>,
    ) -> Result<Outcome, SearchError> {
        let Thumbs {
            policy: thumb,
            root: root_thumb,
        } = thumbs;
        let Query {
            game,
            st,
            root,
            legal,
            cfg,
            seed,
        } = *query;
        cfg.validate()?;
        self.has_priors = false;
        self.scratch.mixed = false;
        self.scratch.root_stats.clear();
        self.scratch.root_lines.clear();
        let team = game.heroes.get(root.owner as usize).map(|h| h.team).ok_or(
            SearchError::RootMismatch("the decision owner is not a hero"),
        )?;
        self.scratch.guard.max_steps = cfg.max_advance_steps;
        self.scratch.guard.max_transitions = cfg.max_advance_transitions;
        self.scratch.guard.max_forced = cfg.max_forced_decisions;
        let mut engine = engine::Engine {
            game,
            thumb,
            root_thumb,
            leaf,
            control,
            ticks: 0,
            cfg,
            tree: &mut self.tree,
            s: &mut self.scratch,
            rng: PyRandom::from_magnitude_be(seed),
            owned: root.owned,
            owner: root.owner,
            team,
            cur_owner: root.owner,
            others: 0,
        };
        let outcome = engine.search(st, root, legal, watch, &mut self.has_priors);
        // With the enemies imagined, the simulations left the last draw in the rule of thumb.
        engine.thumb.restore_styles();
        outcome
    }
}

/// The team that a hero of the game defends.
pub(crate) fn team_of(game: &Game, hero: u8) -> Option<Team> {
    game.heroes.get(hero as usize).map(|h| h.team)
}
