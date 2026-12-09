//! The errors the engine returns instead of breaking: player input it cannot
//! interpret, outside data that could not be read and a game that could not be created.
//!
//! An engine defect that the step loop detects by itself (`EngineError`) comes back as an `Err`
//! through the session to the server, which undoes the command. A broken invariant elsewhere and a
//! stretch not yet ported (`not_ported!`) remain panics: they are not input.

use crate::domain::state::{CardId, EntityId, Phase};
use crate::engine::{ReqKind, Sel};
use std::fmt;

/// Player input the engine cannot interpret. The state does not change.
#[derive(Clone, Debug, PartialEq)]
pub enum InputError {
    /// No step is waiting for an answer.
    NoPendingRequest,
    /// An answer of a type this request does not read (e.g. a tile where a card is asked for).
    WrongKind {
        request: ReqKind,
        answer: Sel,
    },
    /// An answer of the right type that was not among the options. Only comes out with the
    /// `engine::REJECT_ANSWERS_OUTSIDE_THE_OFFER` check turned on.
    NotOffered(Sel),
    UnknownEntity(EntityId),
    UnknownCard(CardId),
    UnknownHero(u8),
    /// Card or pass outside planning.
    NotPlanning(Phase),
    /// The hero already played the card (or passed) this turn.
    AlreadyCommitted(u8),
    CardNotInHand {
        hero: u8,
        card: CardId,
    },
    /// Passing with cards in hand.
    HandNotEmpty {
        hero: u8,
    },
    /// Unconfirming with no confirmed card this turn.
    NothingCommitted(u8),
    /// Unconfirming after passing (empty hand): there is no card to take back.
    PassedNothingToTakeBack(u8),
    /// Finishing planning before confirming a card.
    FinishBeforeCommit(u8),
    /// A two-card hero (Emmitt) already confirmed the second one.
    AlreadyCommittedTwo(u8),
    /// A two-card hero (Emmitt) already closed planning with a single card.
    AlreadyFinishedPlanning(u8),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputError::NoPendingRequest => write!(f, "no step is waiting for an answer"),
            InputError::WrongKind { request, answer } => {
                write!(
                    f,
                    "the request {} does not read the answer {answer:?}",
                    request.name()
                )
            }
            InputError::NotOffered(answer) => {
                write!(f, "the answer {answer:?} is not among the options")
            }
            InputError::UnknownEntity(e) => write!(f, "entity {e} does not exist"),
            InputError::UnknownCard(c) => write!(f, "card {c} does not exist"),
            InputError::UnknownHero(h) => write!(f, "hero {h} does not exist"),
            InputError::NotPlanning(phase) => {
                write!(f, "the game is not in planning ({})", phase.name())
            }
            InputError::AlreadyCommitted(h) => write!(f, "hero {h} already played this turn"),
            InputError::CardNotInHand { hero, card } => {
                write!(f, "card {card} is not in hero {hero}'s hand")
            }
            InputError::HandNotEmpty { hero } => {
                write!(f, "hero {hero} cannot pass with cards in hand")
            }
            InputError::NothingCommitted(h) => {
                write!(f, "hero {h} has no confirmed card to take back")
            }
            InputError::PassedNothingToTakeBack(h) => {
                write!(f, "hero {h} passed (empty hand): nothing to take back")
            }
            InputError::AlreadyCommittedTwo(h) => {
                write!(f, "hero {h} already played two cards this turn")
            }
            InputError::AlreadyFinishedPlanning(h) => {
                write!(f, "hero {h} already finished planning this turn")
            }
            InputError::FinishBeforeCommit(h) => {
                write!(f, "hero {h} must confirm a card before finishing planning")
            }
        }
    }
}

impl std::error::Error for InputError {}

/// A defect the step loop (`engine::try_process_stack*`) found in the game it was running. It is not
/// player input: the game is in an unspecified state after it, so whoever receives it discards that
/// state (the live server restores the copy taken before the command).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    /// One run executed more than `engine::MAX_STEPS_PER_RUN` steps (Python's
    /// `RuntimeError("Infinite Loop detected in Engine Resolution Stack")`).
    StackLoop,
    /// A step said it asked for a decision but left no request in the state.
    AskedWithoutRequest,
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EngineError::StackLoop => {
                write!(f, "Infinite Loop detected in Engine Resolution Stack")
            }
            EngineError::AskedWithoutRequest => {
                write!(f, "A step asked for a decision without an input request")
            }
        }
    }
}

impl std::error::Error for EngineError {}

/// Outside data (map, heroes, effects table) that could not be read.
#[derive(Debug)]
pub enum DataError {
    /// `name` says which file or embedded data it is.
    Json {
        name: String,
        source: serde_json::Error,
    },
    /// The map's JSON was read, but the map does not close (repeated zone, invalid tile...).
    Map { map: String, problem: String },
    /// There is no embedded map with this name.
    UnknownMap(String),
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataError::Json { name, source } => write!(f, "{name}: invalid JSON: {source}"),
            DataError::Map { map, problem } => write!(f, "map {map}: {problem}"),
            DataError::UnknownMap(map) => write!(f, "map {map}: does not exist"),
        }
    }
}

impl std::error::Error for DataError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DataError::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The game could not be created with this data.
#[derive(Debug)]
pub enum SetupError {
    Data(DataError),
    UnknownHero(String),
    NoFreeSpawn(String),
    /// The map has this number of lanes; only 1 or 2 have a game configuration.
    Lanes(usize),
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupError::Data(e) => e.fmt(f),
            SetupError::UnknownHero(name) => write!(f, "hero {name} does not exist"),
            SetupError::NoFreeSpawn(name) => write!(f, "no free spawn point for {name}"),
            SetupError::Lanes(n) => write!(f, "map with {n} lanes: only 1 or 2"),
        }
    }
}

impl std::error::Error for SetupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SetupError::Data(e) => Some(e),
            _ => None,
        }
    }
}

impl From<DataError> for SetupError {
    fn from(e: DataError) -> SetupError {
        SetupError::Data(e)
    }
}
