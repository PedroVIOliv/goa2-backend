//! The game generator (B10): `gen1_selfplay_npz.py --hybrid` in Rust.
//!
//! Reference: `automata/scripts/gen1_selfplay_npz.py` (the plan, the loop, the resume),
//! `automata/training/native_generation.py` (`generate_npz_game`, `_hybrid_agent`,
//! `_PlayedRootRecorder`, `_HeuristicChoiceRecorder`) and `automata/training/native_npz.py` (what is
//! recorded). Design in `docs/pesquisa/bot-no-rust.md`, section 8.
//!
//! - `seed`: the teams' seeds (SHA-256) and the game's identity;
//! - `plan`: which games (heroes, format, seed, folder) from the options;
//! - `agent`: the production agent, a hybrid `SearchBot` per team, and what a generation can vary on top of
//!   it (`Variety`: a style dealt per hero, the enemies imagined, a full search on a share of the decisions);
//! - `arena`: the generator's gate, the agent against the pure rule of thumb;
//! - `league`: the league (`league` binary), styles of the rule of thumb (or searches built on them)
//!   playing each other on the same seeds, with the seats swapped;
//! - `nets`: the league's networks, one per `--net NAME=FILE`, each loaded once and checked against the
//!   schemas, for an entrant that plays with its own (`brawler@9+NAME`);
//! - `writer`: the observer that records the move and value rows and the list of moves;
//! - `game`: a whole game, from `create` to the published folder;
//! - `run`: the threads, the resume and the record of the broken games.
//!
//! **Memory.** Each thread plays one game at a time, and a game holds: the two teams (a tree
//! of at most `simulations + 1` nodes and reused workspaces, three rules of thumb, a leaf with
//! the network), the recorder (at most `2 × CHUNK_ROWS` rows waiting, each up to `MAX_ROW_BYTES`)
//! and the state. Nothing keeps what came from the previous games and nothing grows with the number of
//! games: the network's weights are a single copy for all the threads.
//!
//! **The text notebooks.** In Python, what the rule of thumb learns by reading a card's text
//! (`_PLAIN_TEXT_EFFECTS` and two others) lives in process-global dictionaries, which all the
//! agents read and write, and `_PLAIN_TEXT_EFFECTS` is not pure (Crimson Trail, for example, opens
//! with one step or another depending on the empty spawn points, and the first time holds
//! forever). Here they belong to a game (`Memos`, one per game, shared by the six rules of
//! thumb of the two teams): a seed's result does not depend on which game the thread played
//! before nor on the resume. Python games that depend on what the workers played
//! before (a multi-game process) cannot be redone; a game in a new process can.

pub mod agent;
pub mod arena;
pub mod game;
pub mod league;
pub mod nets;
pub mod plan;
pub mod run;
pub mod seed;
pub mod writer;

use crate::driver::DriveError;
use crate::net::{Net, NetError};
use crate::npz::NpzError;
use crate::search::{SearchConfig, SearchError};
use crate::tensor::plan::TranslateError;
use crate::tensor::schema::{SchemaError, Schemas};
use goa2::data::HeroDef;
use goa2::domain::state::GameType;
use goa2::error::SetupError;
use serde_json::json;
use std::fmt;
use std::sync::Arc;

/// What breaks a game or the generator. The text is what goes to `falhas.jsonl`.
#[derive(Debug)]
pub enum GenerateError {
    /// A command-line option or plan that is not valid.
    Option(String),
    /// The game, the model or the schemas do not assemble.
    Setup(String),
    /// The position's translation or the `.npz` write failed.
    Record(String),
    /// A team's search failed (the game is discarded).
    Search(String),
    /// The conductor refused a decision or the engine refused the input.
    Drive(String),
    /// The game ended in a way that the generator does not publish without an error (no winner, panic).
    Game(String),
    /// The disk.
    Io(String),
}

impl fmt::Display for GenerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, text) = match self {
            GenerateError::Option(t) => ("option", t),
            GenerateError::Setup(t) => ("setup", t),
            GenerateError::Record(t) => ("recording", t),
            GenerateError::Search(t) => ("search", t),
            GenerateError::Drive(t) => ("drive", t),
            GenerateError::Game(t) => ("game", t),
            GenerateError::Io(t) => ("disk", t),
        };
        write!(f, "{kind}: {text}")
    }
}

impl std::error::Error for GenerateError {}

macro_rules! from_error {
    ($($from:ty => $variant:ident),* $(,)?) => {$(
        impl From<$from> for GenerateError {
            fn from(e: $from) -> GenerateError {
                GenerateError::$variant(e.to_string())
            }
        }
    )*};
}

from_error! {
    NpzError => Record,
    TranslateError => Record,
    SchemaError => Setup,
    NetError => Setup,
    SetupError => Setup,
    SearchError => Search,
    DriveError => Drive,
    std::io::Error => Io,
}

/// What all the games and threads share: the model (one copy of the weights), the schemas, the
/// heroes and the generation's identity. Read only.
pub struct Shared {
    pub net: Arc<Net>,
    pub schemas: Schemas,
    pub heroes: Vec<HeroDef>,
    pub namespace: String,
    /// Simulations per decision (9 in production).
    pub iterations: u32,
    pub map: String,
    pub game_type: GameType,
    /// The game's round cap (`--max-rounds`, 40 in production).
    pub max_rounds: u16,
    /// The loop-turn cap (`max_steps` of `generate_npz_game`, 50,000).
    pub max_steps: u32,
    pub generation_id: String,
    pub source_revision: String,
    pub dirty_tree_hash: String,
    /// The digest of the model that judges the leaves (`source_model_digest`).
    pub model_digest: String,
    /// What this generation varies on top of today's (`Variety::default()`: nothing).
    pub variety: agent::Variety,
}

impl Shared {
    /// This generation's `search_config_id`: the SHA-256 of what configures the search (the configuration, the
    /// leaf mode and the seed recipe).
    pub fn search_config_id(&self) -> String {
        let c = SearchConfig::production(self.iterations);
        let identity = json!({"search_config": {
            "iterations": c.iterations,
            "uct_c": c.uct_c,
            "puct_c": c.puct_c,
            "root_puct_c": c.root_puct_c,
            "widening_c": c.widening_c,
            "widening_alpha": c.widening_alpha,
            "root_widening_c": c.root_widening_c,
            "root_widening_alpha": c.root_widening_alpha,
            "cutoff_limit": c.cutoff_rounds,
            "cutoff_unit": "ROUND",
            "max_advance_steps": c.max_advance_steps,
            "max_advance_transitions": c.max_advance_transitions,
            "max_forced_decisions": c.max_forced_decisions,
            "use_prior": c.use_prior,
            "evidence_z": c.evidence_z,
            "skip_settled_roots": c.skip_settled_roots,
            "leaf_mode": "BOUNDED_CONTINUATION",
            "seed": {"recipe": seed::SEED_RECIPE, "scope": "per-side SEARCH stream"},
        }});
        seed::sha256_hex(&seed::canonical(&identity))
    }

    /// The `generator_config_id`: the SHA-256 of what describes the generator (the model, the
    /// seed recipe, the caps and the `search_config_id`).
    pub fn generator_config_id(&self) -> String {
        let mut identity = json!({
            "implementation": "goa2-bot-rust",
            "generator": "HYBRID",
            "teacher": {"kind": "GEN1_PARENT", "source_model_digest": self.model_digest},
            "seed_derivation": seed::SEED_RECIPE,
            "random_stream_namespace": self.namespace,
            "max_steps": self.max_steps,
            "max_rounds": self.max_rounds,
            "search_config_id": self.search_config_id(),
        });
        // A varied generation is another generator; today's keeps its id, to the bit.
        if let (Some(variety), serde_json::Value::Object(map)) =
            (self.variety.identity(), &mut identity)
        {
            map.insert("variety".into(), variety);
        }
        seed::sha256_hex(&seed::canonical(&identity))
    }
}
