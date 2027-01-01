//! The agent of a bot hero that is not `random` (B11a): the `heuristic`'s rule of thumb and the
//! `ismcts`'s `SearchBot`, and the check of their move against the request, as the Python
//! driver does before delivering a decision (`inspect_next_decision`).
//!
//! The assembly is that of `goa2/server/bot_factory.py` (`agent_for_spec`):
//!
//! - **`heuristic`**: `HeuristicAgent(seed, live_hints=True, exact_cards=True, try_upgrades=True)`;
//! - classic **`ismcts`**: the ambient rule of thumb (`live_hints`), the root prior's
//!   (`live_hints` and `exact_cards`) and the one that decides without search, the upgrade (`live_hints` and
//!   `try_upgrades`), all three with the same seed; the search with `iterations`, `horizon` and the
//!   `search` deadline; `GOA2_SEARCH_WORKERS` workers; with `GOA2_HYBRID_VALUE_MODEL`, the
//!   network's leaf in place of the material one (B11b);
//!
//! **The text notebooks (`Memos`) are one per game** and every rule of thumb the server builds for the
//! game drinks from the same ones (`Thumb::for_team_sharing`), as the generator's agent does (B10/B12)
//! and as Python's process-global caches do: the policy, the root prior, the decision and the leaf of
//! each bot hero, and the fallback. (Only the search workers' leaves keep a table of their own, as
//! each Python worker process does: sharing it between threads would make a worker's answer depend on
//! which thread asked first.) The notebooks live in `BotSide` and die with the game.
//!
//! Each hero's seed is `game_entropy(game_id) ^ position among the bot heroes` (that of
//! `random`); the fallback agent's (the simple rule of thumb that `bounded_compute` uses when the
//! search falls back) is `game_entropy ^ sha1(hero_id)[:8]`.

use crate::bot_spec::{BotKind, Search};
use crate::bots::{Choice, Owed};
use crate::model::HybridModel;
use goa2::domain::state::{CardId, Game, State};
use goa2::engine::ReqKind;
use goa2_bot::search::{
    BotError, HybridLeaf, Leaf, LeafAt, MAX_WORKERS, Material, PooledNet, SearchBot,
    SearchBotConfig, SearchConfig, SearchError,
};
use goa2_bot::{Agent, Answer, Ask, Config, Memos, Plan, Style, Thumb};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Why the agent did not give a move. `bounded_compute` translates each one into its fallback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The search deadline passed without any complete simulation (`SearchDeadlineExceeded`).
    Deadline,
    /// Asked to stop (the game closed, the rewind swapped it): the result does not matter.
    Cancelled,
    /// The move does not fit the request (`IllegalBotDecisionError`), with Python's reason.
    Illegal(String),
    /// Any other error (the search, the agent that refuses, the panic).
    Error(String),
    /// The agent has nothing to offer now (the upgrade with no offer): no error and no move.
    Abstain,
}

impl From<BotError> for Failure {
    fn from(e: BotError) -> Failure {
        match e {
            BotError::Search(SearchError::Deadline) => Failure::Deadline,
            BotError::Search(SearchError::Cancelled) => Failure::Cancelled,
            BotError::Illegal(why) => Failure::Illegal(why.to_string()),
            other => Failure::Error(other.to_string()),
        }
    }
}

/// Who decides, seen through the move: what Python's `Agent` does (`choose_planning`,
/// `choose_input`), but with the error returned instead of hidden.
pub trait Mind {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, Failure>;
    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>)
    -> Result<Option<Answer>, Failure>;
}

impl Mind for Thumb {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, Failure> {
        Ok(Agent::plan(self, game, st, hero))
    }

    fn answer(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
    ) -> Result<Option<Answer>, Failure> {
        Ok(Agent::answer(self, game, st, ask))
    }
}

impl Mind for SearchBot<ServerLeaf> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, Failure> {
        Ok(self.decide_plan(game, st, hero)?)
    }

    fn answer(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
    ) -> Result<Option<Answer>, Failure> {
        Ok(self.decide_answer(game, st, ask)?)
    }
}

/// The agent of a bot hero that is not `random`.
pub enum Brain {
    /// `heuristic`: the live server's rule of thumb.
    Heuristic(Box<Thumb>),
    /// `ismcts`: the search, with the material leaf or, with `GOA2_HYBRID_VALUE_MODEL`, the network's.
    Search(Box<SearchBot<ServerLeaf>>),
    /// Any agent (the tests put one that errors, panics or plays what they are told).
    Custom(Box<dyn Mind + Send>),
}

/// What the server gives whoever assembles a search agent (B11b): the threads and the network.
#[derive(Clone)]
pub struct BotEnv {
    /// `GOA2_SEARCH_WORKERS`.
    pub workers: usize,
    /// `GOA2_HYBRID_VALUE_MODEL`, already loaded (once per process): the network's leaf.
    pub hybrid: Option<Arc<HybridModel>>,
    /// The style every rule of thumb of the bot plays (the default: the live server's). Only the
    /// leagues that measure a knob give another.
    pub style: Style,
}

impl BotEnv {
    /// Only the workers: material leaf.
    pub fn with_workers(workers: usize) -> BotEnv {
        BotEnv {
            workers,
            hybrid: None,
            style: Style::default(),
        }
    }
}

/// The server's `ismcts` leaf: the material one (`HeuristicLeafEvaluator`), or the network's
/// (`ArtifactHybridLeaf`).
pub enum ServerLeaf {
    Material(Material),
    Hybrid(Box<HybridLeaf<PooledNet>>),
}

impl Leaf for ServerLeaf {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        match self {
            ServerLeaf::Material(leaf) => leaf.value(at),
            ServerLeaf::Hybrid(leaf) => leaf.value(at),
        }
    }

    fn restart(&mut self) {
        if let ServerLeaf::Hybrid(leaf) = self {
            leaf.restart();
        }
    }
}

impl ServerLeaf {
    /// A hero's `ismcts` leaf: the network's, if the server has one and the game is within its
    /// scope (`HybridModel::scope`); otherwise the material one. The network leaf's rule of thumb is
    /// `HeuristicAgent(seed, live_hints=True)`, with the agent's seed; a worker's
    /// restarts from the seed at each decision.
    fn new(env: &BotEnv, game: &Game, magnitude: &[u8], memos: Memos, worker: bool) -> ServerLeaf {
        let Some(model) = env.hybrid.as_ref().filter(|m| m.scope(game).is_ok()) else {
            return ServerLeaf::Material(Material);
        };
        let thumb = Thumb::for_team_sharing(
            game,
            magnitude,
            Config {
                try_upgrades: false,
                ..Config::production()
            },
            memos,
        )
        .with_style(env.style);
        let mut leaf = HybridLeaf::new(thumb, PooledNet::new(Arc::clone(model.pool())));
        if worker {
            leaf = leaf.restarting_from(magnitude);
        }
        ServerLeaf::Hybrid(Box::new(leaf))
    }
}

/// The simple rule of thumb (`HeuristicAgent(seed=...)`, Python's defaults): `bounded_compute`'s
/// fallback agent.
pub fn fallback_config() -> Config {
    Config {
        live_hints: false,
        exact_cards: false,
        card_rules: true,
        try_options: true,
        try_upgrades: false,
    }
}

/// A hero's fallback agent (`fallback_agent_for_hero`): seed `game_entropy ^ salt`, drinking from
/// the game's text notebooks.
pub fn fallback_thumb(game: &Game, seed: u64, memos: Memos) -> Box<Thumb> {
    Box::new(Thumb::for_team_sharing(
        game,
        &seed.to_be_bytes(),
        fallback_config(),
        memos,
    ))
}

impl Brain {
    /// Assembles a bot type's agent (`agent_for_spec`) with only the search workers: material
    /// leaf, no artifact and text notebooks of its own (the tests). `None` for `random`, which is not
    /// an agent.
    pub fn build(
        game: &Game,
        kind: BotKind,
        search: &Search,
        seed: u64,
        workers: usize,
    ) -> Option<Brain> {
        Brain::build_in(
            game,
            kind,
            search,
            seed,
            &BotEnv::with_workers(workers),
            &Memos::new(game),
        )
    }

    /// Assembles a bot type's agent (`agent_for_spec`). `seed` is the hero's; `env` what the
    /// process gives (workers, hybrid model, artifacts root); `memos` the game's text notebooks,
    /// the same for every bot hero of the game. `None` for `random`.
    pub fn build_in(
        game: &Game,
        kind: BotKind,
        search: &Search,
        seed: u64,
        env: &BotEnv,
        memos: &Memos,
    ) -> Option<Brain> {
        let magnitude = seed.to_be_bytes();
        match kind {
            BotKind::Random => None,
            BotKind::Heuristic => Some(Brain::Heuristic(Box::new(
                Thumb::for_team_sharing(game, &magnitude, Config::live(), memos.clone())
                    .with_style(env.style),
            ))),
            BotKind::Ismcts => Some(Brain::ismcts(game, search, &magnitude, env, memos)),
        }
    }

    /// The `ismcts`: the three rules of thumb of `agent_for_spec` (all from the hero's
    /// seed, all from the game's text notebooks), the timeout guard and, with `GOA2_SEARCH_WORKERS`
    /// above 1, the workers.
    fn ismcts(
        game: &Game,
        search: &Search,
        magnitude: &[u8; 8],
        env: &BotEnv,
        memos: &Memos,
    ) -> Brain {
        let base = Config {
            try_upgrades: false,
            ..Config::production()
        };
        let cfg = SearchBotConfig {
            search: SearchConfig::classic(search.iterations, search.horizon),
            seed: magnitude.to_vec(),
            workers: env.workers.clamp(1, MAX_WORKERS),
            timeout: Some(Duration::from_secs_f64(search.timeout_seconds)),
        };
        let thumb = |config| {
            Thumb::for_team_sharing(game, magnitude, config, memos.clone()).with_style(env.style)
        };
        Brain::Search(Box::new(SearchBot::build(
            game,
            cfg,
            thumb(base),
            Some(thumb(Config {
                exact_cards: true,
                ..base
            })),
            thumb(Config {
                try_upgrades: true,
                ..base
            }),
            ServerLeaf::new(env, game, magnitude, memos.clone(), false),
            // A worker's leaf keeps a table of its own (see the module notes).
            || ServerLeaf::new(env, game, magnitude, Memos::new(game), true),
        )))
    }

    /// Gives the stop request of the decision about to start (only the search reads it).
    pub fn set_cancel(&mut self, cancel: &Arc<AtomicBool>) {
        if let Brain::Search(bot) = self {
            bot.set_cancel(Some(Arc::clone(cancel)));
        }
    }

    /// The warning of the last decision (the workers of the parallel search that failed), once.
    pub fn take_warning(&mut self) -> Option<String> {
        match self {
            Brain::Search(bot) => bot.take_warning(),
            _ => None,
        }
    }

    /// The bytes the agent holds (the search trees).
    pub fn bytes(&self) -> usize {
        match self {
            Brain::Search(bot) => bot.bytes(),
            _ => 0,
        }
    }

    pub fn decide(&mut self, ctx: &Ctx) -> Result<Choice, Failure> {
        match self {
            Brain::Heuristic(thumb) => decide(&mut **thumb, ctx),
            Brain::Search(bot) => decide(&mut **bot, ctx),
            Brain::Custom(mind) => decide(&mut **mind, ctx),
        }
    }
}

/// What a bot decision reads: the game (by reference) and a **copy** of the state.
#[derive(Clone)]
pub struct Ctx {
    pub game: Arc<Game>,
    /// The game's text notebooks (shared by all its bots' rules of thumb, the fallback included).
    pub memos: Memos,
    pub st: Arc<State>,
    pub owed: Owed,
    /// `owned_hero_ids`: the bot heroes that can answer the request, in table order.
    pub owned: Vec<u8>,
}

/// Readable `card_id` for the reason of an illegal move.
fn card_name(game: &Game, card: CardId) -> String {
    game.cards
        .get(card as usize)
        .map_or_else(|| format!("#{card}"), |c| c.id.clone())
}

/// The decision of the move owed to `ctx.owed`: the agent decides and the move is checked against the state
/// (the driver's `_inspect_planning` and `_inspect_input_request`).
pub fn decide<M: Mind + ?Sized>(mind: &mut M, ctx: &Ctx) -> Result<Choice, Failure> {
    let (game, st) = (&*ctx.game, &*ctx.st);
    match &ctx.owed {
        Owed::Plan { hero, .. } => {
            let hero = *hero;
            let plan = mind.plan(game, st, hero)?;
            let hand = &st.heroes[hero as usize].hand;
            let bad = |why: String| Err(Failure::Illegal(why));
            let not_in_hand = |card: CardId| {
                let ids: Vec<String> = hand
                    .iter()
                    .map(|c| format!("'{}'", card_name(game, *c)))
                    .collect();
                Failure::Illegal(format!(
                    "choose_planning returned card '{}' not in hand ([{}])",
                    card_name(game, card),
                    ids.join(", ")
                ))
            };
            // The second open card (Emmitt): another card or the "I'm done".
            if goa2::engine::phases::planning_open_for_second_card(game, st, hero) {
                return match plan {
                    Plan::Pass => bad("cannot pass during second-card planning".into()),
                    Plan::Commit(card) if !hand.contains(&card) => Err(not_in_hand(card)),
                    Plan::Commit(card) => Ok(Choice::Card(card)),
                    Plan::Finish => Ok(Choice::Finish),
                };
            }
            match plan {
                Plan::Finish => bad("cannot finish before first card".into()),
                Plan::Pass if !hand.is_empty() => bad("cannot pass with cards in hand".into()),
                Plan::Pass => Ok(Choice::Pass),
                Plan::Commit(card) if !hand.contains(&card) => Err(not_in_hand(card)),
                Plan::Commit(card) => Ok(Choice::Card(card)),
            }
        }
        Owed::Input { hero, request_id }
        | Owed::Upgrade {
            owner: hero,
            request_id,
        } => {
            let request = st
                .request
                .as_ref()
                .ok_or_else(|| Failure::Error("no open request to answer".into()))?;
            let ask = Ask {
                request,
                owned: &ctx.owned,
                owner: *hero,
            };
            let upgrade = request.kind == ReqKind::UpgradePhase;
            let Some(answer) = mind.answer(game, st, &ask)? else {
                return Err(if upgrade {
                    // Python returns "no decision": the bot waits for the next trigger.
                    Failure::Abstain
                } else {
                    Failure::Illegal("choose_input returned no answer".into())
                });
            };
            // The upgrade has no options in the request; the engine checks the offer when applying.
            if upgrade {
                return match answer {
                    Answer::Upgrade { hero, card } => Ok(Choice::Upgrade { hero, card }),
                    _ => Err(Failure::Illegal(
                        "an upgrade request is answered with an upgrade".into(),
                    )),
                };
            }
            let illegal = || {
                Failure::Illegal(format!(
                    "choose_input returned an answer which is not among the legal raw selection \
                     values for request '{request_id}' (request_type={:?}, can_skip={})",
                    request.kind, request.can_skip
                ))
            };
            match answer {
                Answer::Sel(sel) => request
                    .options
                    .iter()
                    .position(|o| *o == sel)
                    .map(Choice::Option)
                    .ok_or_else(illegal),
                Answer::Skip if request.can_skip => Ok(Choice::Skip),
                Answer::Skip | Answer::Upgrade { .. } => Err(illegal()),
            }
        }
    }
}
