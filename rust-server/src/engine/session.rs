//! The live game's session: a player's move (card, pass, answer), its result and
//! the error texts the frontend shows.
//!
//! Reference: `goa2/engine/session.py` (`GameSession`, `SessionResult`) and the handlers of
//! `goa2/server/ws.py` (`_handle_commit_card`, `_handle_pass_turn`, `_handle_submit_input`) with the
//! validations of `goa2/server/errors.py`. No network and no clock: the server only delivers the move.
//!
//! Training does not use the session: it calls `phases` and `engine` directly, and so pays nothing for it.
//! Outside the `State` stays what only the live game needs (`last_phase`, the open request's id
//! and the undo snapshot).
//!
//! **Undo** (`GameSession._manage_rollback` and `rollback`): with `GameOptions::undo`, the session
//! keeps **one** snapshot (cloned `State`, ~5 KB) taken at the first actionable request of the turn's
//! owner (the anchor), with its `request_id`; `rollback` gives the snapshot back and runs the stack again,
//! and the request comes back with the anchor's id. The boundary and freeze marks
//! (`rollback_reanchor_pending`, `rollback_frozen`) belong to the engine (`engine::manage_rollback`);
//! here we only decide when the snapshot drops. Off (the default), nothing is copied and `can_rollback`
//! never shows up.

use crate::data::Action;
use crate::domain::board::Hex;
use crate::domain::state::{CardId, EntityId, Game, Phase, State};
use crate::engine::context::{Key, Val};
use crate::engine::phases;
use crate::engine::starting_positions::{self, PositionError, SwapRequest};
use crate::engine::steps::Step;
use crate::engine::{
    Choice, Player, ReqKind, Sel, rollback_owner, submit_input, try_process_stack,
    try_process_stack_anchored,
};
use crate::error::{EngineError, InputError};

use crate::domain::wire::{
    EventType, GameEvent, event_json, player_id, request_json, selection_json,
};
use serde_json::{Map, Value, json};
use std::fmt;
use std::sync::Arc;

/// `SessionResultType`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ResultType {
    InputNeeded,
    ActionComplete,
    PhaseChanged,
    GameOver,
}

impl ResultType {
    pub fn name(self) -> &'static str {
        match self {
            ResultType::InputNeeded => "INPUT_NEEDED",
            ResultType::ActionComplete => "ACTION_COMPLETE",
            ResultType::PhaseChanged => "PHASE_CHANGED",
            ResultType::GameOver => "GAME_OVER",
        }
    }
}

/// `SessionResult`, already as it goes on the wire and before the per-player filter.
#[derive(Clone, Debug)]
pub struct SessionResult {
    pub result_type: ResultType,
    pub phase: Phase,
    /// "RED" or "BLUE", only with the game over.
    pub winner: Option<&'static str>,
    /// `GameEvent.model_dump()` of each event, in order.
    pub events: Vec<Value>,
    /// `InputRequest.to_dict()` of the open request, with the `request_id` in front.
    pub input_request: Option<Value>,
}

/// Why a command was refused. `Display` gives the `ERROR` text (Python's where the rule is
/// the same). The state does not change.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandError {
    /// `InvalidPhaseError`.
    WrongPhase {
        expected: &'static str,
        actual: Phase,
    },
    /// `CardNotInHandError`.
    CardNotInHand { card_id: String, hero_id: String },
    /// `NotYourTurnError`.
    NotYourTurn { actual: String, expected: String },
    /// `phases.commit_card`: the hero already played the turn's card.
    AlreadyCommitted { hero_id: String },
    /// `phases.commit_card`: the two-card hero already played both.
    AlreadyCommittedTwo { hero_id: String },
    /// `phases.commit_card`: the two-card hero already closed planning.
    AlreadyFinishedPlanning { hero_id: String },
    /// `phases.pass_turn`: the hero already closed planning.
    AlreadyPassed { hero_id: String },
    /// `phases.pass_turn` with cards in hand.
    CannotPass { hero_id: String, cards: usize },
    /// `GameSession.advance` in planning.
    AdvanceInPlanning,
    /// `handler.submit_input` with no step waiting.
    NoPendingStep,
    /// `handler.submit_input`: the top step did not emit a request.
    NoIssuedRequest,
    /// `handler.submit_input`: the `request_id` is not that of the open request.
    RequestIdMismatch { got: String, expected: String },
    /// `GameSession.rollback`: no snapshot, snapshot of another owner, undo frozen or boundary
    /// after the anchor.
    NoRollbackSnapshot,
    /// The answer is nothing the engine can read: Python (which accepts any JSON and lets the
    /// step ask again) does not have this error.
    InvalidSelection,
    /// `phases.uncommit_card`: no confirmed card this turn.
    NothingToTakeBack { hero_id: String },
    /// `phases.uncommit_card`: the hero passed (empty hand).
    PassedNothingToTakeBack { hero_id: String },
    /// `phases.finish_planning` before confirming a card.
    FinishBeforeCommit { hero_id: String },
    /// `starting_positions`: the change was refused.
    Position(PositionError),
    /// The message lacks what the `ws.py` handler requires of it (the handler's `ValueError`).
    BadMessage(&'static str),
    /// `CHEATS_GOLD` refused. Python **returns** these (`{"type": "ERROR"}` as a response) instead
    /// of raising them: the server still sends the `STATE_UPDATE` to everyone (`is_returned`).
    Cheats(CheatsError),
    /// The step loop found a defect running the command (not input): the state is unspecified, so
    /// whoever runs commands for real (the server) restores the copy taken before.
    Engine(EngineError),
}

/// Why a `CHEATS_GOLD` was refused. `Display` is Python's text, except `AmountTooLarge`:
/// Rust's gold fits in 16 bits and Python has no cap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheatsError {
    Disabled,
    /// The text of the requested `hero_id`, as Python would write it.
    UnknownHero(String),
    BadAmount,
    AmountTooLarge,
}

impl fmt::Display for CheatsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheatsError::Disabled => write!(f, "Cheats are not enabled for this game"),
            CheatsError::UnknownHero(id) => write!(f, "Hero '{id}' not found"),
            CheatsError::BadAmount => write!(f, "Amount must be a positive integer"),
            CheatsError::AmountTooLarge => write!(f, "Amount is too large"),
        }
    }
}

impl CommandError {
    /// Python's handler **returned** this error instead of raising it: the author receives the `ERROR`
    /// and, since the move is a mutation, everyone receives the `STATE_UPDATE` (without events).
    pub fn is_returned(&self) -> bool {
        matches!(self, CommandError::Cheats(_))
    }
}

impl From<PositionError> for CommandError {
    fn from(e: PositionError) -> CommandError {
        CommandError::Position(e)
    }
}

impl From<EngineError> for CommandError {
    fn from(e: EngineError) -> CommandError {
        CommandError::Engine(e)
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::WrongPhase { expected, actual } => {
                write!(
                    f,
                    "Expected phase {expected}, but game is in {}",
                    actual.name()
                )
            }
            CommandError::CardNotInHand { card_id, hero_id } => {
                write!(f, "Card '{card_id}' not in {hero_id}'s hand")
            }
            CommandError::NotYourTurn { actual, expected } => {
                write!(f, "Input expected from '{expected}', not '{actual}'")
            }
            CommandError::AlreadyCommitted { hero_id } => {
                write!(f, "{hero_id} has already committed a card this turn")
            }
            CommandError::AlreadyCommittedTwo { hero_id } => {
                write!(f, "{hero_id} has already committed two cards this turn")
            }
            CommandError::AlreadyFinishedPlanning { hero_id } => {
                write!(f, "{hero_id} has already finished planning this turn")
            }
            CommandError::AlreadyPassed { hero_id } => {
                write!(f, "{hero_id} has already completed planning this turn")
            }
            CommandError::CannotPass { hero_id, cards } => {
                write!(f, "{hero_id} cannot pass while holding {cards} card(s)")
            }
            CommandError::AdvanceInPlanning => write!(
                f,
                "Cannot advance() during PLANNING. Use commit_card() or pass_turn()."
            ),
            CommandError::NoPendingStep => write!(f, "No pending step to receive input"),
            CommandError::NoIssuedRequest => {
                write!(f, "The pending step has not issued an input request")
            }
            CommandError::RequestIdMismatch { got, expected } => write!(
                f,
                "Input response request_id {} does not match pending request {}",
                py_repr(got),
                py_repr(expected)
            ),
            CommandError::NoRollbackSnapshot => write!(f, "No rollback snapshot available"),
            CommandError::InvalidSelection => write!(f, "Invalid selection"),
            CommandError::NothingToTakeBack { hero_id } => {
                write!(f, "{hero_id} has no committed card to take back")
            }
            CommandError::PassedNothingToTakeBack { hero_id } => {
                write!(f, "{hero_id} passed (empty hand); nothing to take back")
            }
            CommandError::FinishBeforeCommit { hero_id } => {
                write!(f, "{hero_id} must commit a card before finishing planning")
            }
            CommandError::Position(e) => e.fmt(f),
            CommandError::BadMessage(text) => f.write_str(text),
            CommandError::Cheats(e) => e.fmt(f),
            CommandError::Engine(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CommandError {}

/// `repr()` of a Python text (single quotes, or double if the text has only single quotes).
pub fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// What only the live game chooses at game creation. The default is everything off (training and
/// any game without the option); the server turns on what Python already has.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct GameOptions {
    /// Snapshot and anchor of the undo (`create_rollback_snapshots`).
    pub undo: bool,
}

/// The undo snapshot (`_rollback_snapshot` and `_rollback_actor_id`). Kept in an `Arc` because it does not
/// change after being taken: copying the session (each command's transaction) does not copy the state.
#[derive(Debug)]
struct Photo {
    /// The state at the moment of the anchor, with the anchor's request open and without events.
    state: State,
    /// The anchor's `request_id`: it is what the request carries back after the undo.
    request_id: u128,
    /// Whose the snapshot is (`rollback_owner` at its moment).
    owner: EntityId,
}

/// `GameSession`: what the live game keeps next to the `State`.
#[derive(Clone, Debug)]
pub struct Session {
    /// `_last_phase`: only `PHASE_CHANGED` and planning update it, as in Python.
    last_phase: Phase,
    seed: u128,
    /// How many times the game went back by rewind (`ov_rewind`): goes into the `request_id` computation, so
    /// that after the rewind the ids are all new, like Python's `uuid4`. Replaying the log
    /// recounts the same number.
    epoch: u64,
    /// Requests already emitted: generates the next `request_id`.
    issued: u64,
    /// The open request's `request_id` (the top step's `pending_request_id`).
    request_id: Option<u128>,
    /// The id of each hero at the table (the `individual_winner_id` is one of them).
    hero_ids: Vec<&'static str>,
    /// `_create_rollback_snapshots`.
    undo: bool,
    /// One snapshot at most: the current stretch's anchor.
    photo: Option<Arc<Photo>>,
    /// The pending starting-position swap requests (`starting_position_requests`): screen
    /// state, outside the `State` and outside the log (`starting_positions`). At most one per hero who
    /// asks, so the list is short.
    swaps: Vec<SwapRequest>,
    /// Swap requests already made: generates the next id (`swap_id`).
    swaps_issued: u64,
}

/// What the log keeps of an accepted starting-position change (`record_starting_position`): only the
/// change, never the request.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PositionRecord {
    /// The hero went to `to`.
    Move { hero: u8, to: Hex },
    /// `requester` swapped places with `with` (whoever answered).
    Swap { requester: u8, with: u8 },
}

impl PositionRecord {
    /// The log line, without the `ts`: `{"type", "r": 1, "t": 1, "hero", "sel"}`, like Python.
    pub fn to_record(self, game: &Game) -> Map<String, Value> {
        let (hero, sel) = match self {
            PositionRecord::Move { hero, to } => (
                hero,
                json!({"destination": {"q": to.q, "r": to.r, "s": to.s()}}),
            ),
            PositionRecord::Swap { requester, with } => (
                requester,
                json!({"swap_with": game.heroes[with as usize].id}),
            ),
        };
        let mut record = Map::new();
        record.insert("type".into(), json!("starting_position"));
        record.insert("r".into(), json!(1));
        record.insert("t".into(), json!(1));
        record.insert("hero".into(), json!(game.heroes[hero as usize].id));
        record.insert("sel".into(), sel);
        record
    }
}

/// An accepted gold cheat: who received it and how much, for the log (`record_cheat_gold`), and the
/// command's result.
#[derive(Clone, Debug)]
pub struct GoldCheat {
    pub target: u8,
    pub amount: u16,
    pub result: SessionResult,
}

/// The hero's id as `&'static str`, so the result's `winner` comes out without allocating. Each id is
/// kept once for the whole process: the total is that of the pool's heroes, with no new cap.
fn intern(id: &str) -> &'static str {
    static IDS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = ids.iter().find(|k| **k == id) {
        return known;
    }
    let leaked: &'static str = Box::leak(id.to_owned().into_boxed_str());
    ids.push(leaked);
    leaked
}

fn splitmix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The id like Python's `uuid4().hex`: 32 hexadecimal digits, with the version and variant bits.
fn id_hex(id: u128) -> String {
    format!("{id:032x}")
}

impl Session {
    pub fn new(game: &Game, st: &State, options: GameOptions) -> Session {
        Session {
            last_phase: st.phase,
            seed: game.seed,
            epoch: 0,
            issued: 0,
            request_id: None,
            hero_ids: game.heroes.iter().map(|h| intern(&h.id)).collect(),
            undo: options.undo,
            photo: None,
            swaps: Vec::new(),
            swaps_issued: 0,
        }
    }

    /// The pending swap requests, for the view.
    pub fn swap_requests(&self) -> &[SwapRequest] {
        &self.swaps
    }

    /// What the server keeps of the swap requests so the game survives a restart:
    /// how many requests were already made (the id counter) and the pending ones. No cost
    /// when nobody asked for a swap (`(0, [])`).
    pub fn swap_state(&self) -> (u64, &[SwapRequest]) {
        (self.swaps_issued, &self.swaps)
    }

    /// Gives back to the session replayed from the log the swap requests that the disk kept. Only what
    /// still applies stays: two heroes at the table, both still with no card confirmed in R1T1 (what
    /// `clear_requests` would have erased). The id counter comes back whole: an old id that a
    /// client resends can never match a new request.
    pub fn restore_swaps(&mut self, st: &State, issued: u64, requests: Vec<SwapRequest>) {
        let heroes = self.hero_ids.len();
        self.swaps_issued = issued;
        self.swaps = requests
            .into_iter()
            .filter(|r| {
                usize::from(r.from) < heroes
                    && usize::from(r.to) < heroes
                    && r.from != r.to
                    && starting_positions::eligible(st, r.from)
                    && starting_positions::eligible(st, r.to)
            })
            .collect();
    }

    /// The id of the next swap request: from the seed, the number of passes and its own counter
    /// (that of the answer requests cannot move with a request the log does not keep), with the
    /// `uuid4().hex` format. Only counts when the request is accepted.
    fn swap_id(&self) -> u128 {
        let n = self.swaps_issued + 1;
        let lap = self.epoch.wrapping_mul(0xa24b_aed4_963e_e407);
        let a = (self.seed as u64) ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ lap ^ 0x5bd1_e995;
        let b = ((self.seed >> 64) as u64)
            ^ n.wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
            ^ lap.rotate_left(32)
            ^ 0x27d4_eb2f_1656_67c5;
        let id = (u128::from(splitmix(a)) << 64) | u128::from(splitmix(b));
        (id & !(0xf << 76) | (4 << 76)) & !(0x3 << 62) | (0x2 << 62)
    }

    /// The session of a game replayed after `epoch` rewind passes (the log counts how many).
    pub fn with_epoch(mut self, epoch: u64) -> Session {
        self.epoch = epoch;
        self
    }

    /// The next `request_id`. Comes from the game's seed, the number of passes and a counter:
    /// the same for the same game and unique within it. The server does not depend on the id being unpredictable
    /// (it only checks the echo). Without a rewind (`epoch` 0) the computation is the old one.
    fn next_request_id(&mut self) -> u128 {
        self.issued += 1;
        let lap = self.epoch.wrapping_mul(0xa24b_aed4_963e_e407);
        let a = (self.seed as u64) ^ self.issued.wrapping_mul(0xd1b5_4a32_d192_ed03) ^ lap;
        let b = ((self.seed >> 64) as u64)
            ^ self.issued.wrapping_mul(0x8cb9_2ba7_2f3d_8dd7)
            ^ lap.rotate_left(32);
        let id = (u128::from(splitmix(a)) << 64) | u128::from(splitmix(b ^ 0x5851_f42d_4c95_7f2d));
        (id & !(0xf << 76) | (4 << 76)) & !(0x3 << 62) | (0x2 << 62)
    }

    /// The open request's `request_id`.
    pub fn request_id(&self) -> Option<String> {
        self.request_id.map(id_hex)
    }

    /// `InputRequest.to_dict()` of the open request, without a per-player filter: the `request_id` in
    /// front and the rest like `wire::request_json`. `None` with no request.
    pub fn input_request(&self, game: &Game, st: &State) -> Option<Value> {
        let request = st.request.as_ref()?;
        let id = self.request_id?;
        let Value::Object(body) = request_json(game, st, request) else {
            return None;
        };
        let mut out = Map::with_capacity(body.len() + 1);
        out.insert("request_id".into(), Value::String(id_hex(id)));
        out.extend(body);
        Some(Value::Object(out))
    }

    /// `state.winner` / `individual_winner_id` / zeroed lives (`_determine_winner`), only with the
    /// game over: it is what the `SessionResult` and the `STATE_UPDATE` show.
    pub fn winner(&self, st: &State) -> Option<&'static str> {
        if st.phase != Phase::GameOver {
            return None;
        }
        if let Some(hero) = st.individual_winner {
            return self.hero_ids.get(hero as usize).copied();
        }
        if let Some(team) = st.winner {
            return Some(team.name());
        }
        match st.lives {
            [0, _] => Some("BLUE"),
            [_, 0] => Some("RED"),
            _ => None,
        }
    }

    /// `GameSession._manage_rollback`: takes or drops the snapshot and turns on the open request's
    /// `can_rollback`. `boundary` says whether the boundary mark was up in the request
    /// (`process_stack_anchored`). Off, the snapshot never exists and `can_rollback` never turns on: there
    /// is nothing to do.
    fn manage_rollback(&mut self, st: &mut State, boundary: bool) {
        if !self.undo {
            return;
        }
        let Some(owner) = rollback_owner(st) else {
            self.photo = None;
            return;
        };
        let Some(request) = &st.request else {
            return;
        };
        if st.ctx.truthy(Key::RollbackFrozen) {
            self.photo = None;
            return;
        }
        // A boundary inside a step (mine, guess) invalidates the snapshot from before it.
        if boundary {
            self.photo = None;
        }
        // A request to another player: stretch boundary (the mark is set by the engine).
        if !crate::engine::is_owner_input(st, request, owner) {
            self.photo = None;
            return;
        }
        // The turn's owner changed.
        if self.photo.as_ref().is_some_and(|p| p.owner != owner) {
            self.photo = None;
        }
        if self.photo.is_none() {
            // `ConfirmResolutionStep` inherits the snapshot of an earlier request, never creates one.
            let confirm_only = matches!(
                st.stack.last(),
                Some(f) if matches!(f.step, Step::ConfirmResolution { .. })
            );
            if confirm_only {
                return;
            }
            let Some(request_id) = self.request_id else {
                return;
            };
            self.photo = Some(Arc::new(Photo {
                state: st.clone(),
                request_id,
                owner,
            }));
        }
        if let Some(request) = &mut st.request {
            request.can_rollback = true;
        }
    }

    /// Freezes the undo until the end of the resolution (automatic choice by timeout or by bot:
    /// `rollback_frozen` and the snapshot discarded). The engine skips `ConfirmResolutionStep`.
    pub fn freeze_rollback(&mut self, st: &mut State) {
        st.ctx.set(Key::RollbackFrozen, Val::Bool(true));
        self.photo = None;
    }

    /// An override swapped the board under the open request: the id the client has stops being valid
    /// (Python zeroes the top step's `pending_request_id`). The redone request gets another.
    pub fn forget_request(&mut self) {
        self.request_id = None;
    }

    /// The result of a stack that an override redid (`advance(None)`): the same `_build_result`.
    pub fn finish_result(&mut self, game: &Game, st: &mut State, boundary: bool) -> SessionResult {
        self.build_result(game, st, boundary)
    }

    /// `_build_result` after running the stack; `boundary` comes from `process_stack_anchored`.
    fn build_result(&mut self, game: &Game, st: &mut State, boundary: bool) -> SessionResult {
        self.build_result_keeping(game, st, boundary, None)
    }

    /// `build_result`; with `keep`, a request that stays open carries the same `request_id` (the step
    /// that asks again keeps the `pending_request_id`).
    fn build_result_keeping(
        &mut self,
        game: &Game,
        st: &mut State,
        boundary: bool,
        keep: Option<u128>,
    ) -> SessionResult {
        let events: Vec<Value> = st
            .take_events()
            .iter()
            .map(|e| event_json(game, st, e))
            .collect();
        self.request_id = st
            .request
            .as_ref()
            .map(|_| keep.unwrap_or_else(|| self.next_request_id()));
        self.manage_rollback(st, boundary);
        self.result(game, st, events)
    }

    /// `ROLLBACK`: checks who can (`_handle_rollback`) and gives back the snapshot (`GameSession.rollback`).
    /// The request comes back with the anchor's `request_id` and `can_rollback`. The clock does not enter here:
    /// it is not in the `State`, so going back does not give time back.
    pub fn rollback(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        let me = game.heroes[hero as usize].id.clone();
        let Some(actor) = st.current_actor else {
            return Err(CommandError::NotYourTurn {
                actual: me,
                expected: "(no active actor)".into(),
            });
        };
        // Who answers the open request (`ManagedGame.current_responder`).
        let responder = match &st.request {
            Some(r) => player_id(game, r.player),
            None => game.entity_py_id(&st.entities[actor as usize]),
        };
        if responder != me {
            return Err(CommandError::NotYourTurn {
                actual: me,
                expected: responder,
            });
        }
        if st.ctx.truthy(Key::RollbackFrozen) {
            return Err(CommandError::NoRollbackSnapshot);
        }
        if st.ctx.truthy(Key::RollbackReanchorPending) {
            self.photo = None;
            return Err(CommandError::NoRollbackSnapshot);
        }
        let Some(photo) = self
            .photo
            .clone()
            .filter(|p| rollback_owner(st) == Some(p.owner))
        else {
            self.photo = None;
            return Err(CommandError::NoRollbackSnapshot);
        };
        // The snapshot continues: the player can go back again after choosing once more. The events
        // are only those of the stack running again.
        *st = photo.state.clone();
        try_process_stack(game, st)?;
        let events: Vec<Value> = st
            .take_events()
            .iter()
            .map(|e| event_json(game, st, e))
            .collect();
        self.request_id = st.request.as_ref().map(|_| photo.request_id);
        if let Some(request) = &mut st.request {
            request.can_rollback = true;
        }
        Ok(self.result(game, st, events))
    }

    /// `_build_result`.
    fn result(&mut self, game: &Game, st: &State, events: Vec<Value>) -> SessionResult {
        let (result_type, input_request) = if st.phase == Phase::GameOver {
            (ResultType::GameOver, None)
        } else if st.request.is_some() {
            (ResultType::InputNeeded, self.input_request(game, st))
        } else if st.phase != self.last_phase {
            self.last_phase = st.phase;
            (ResultType::PhaseChanged, None)
        } else {
            (ResultType::ActionComplete, None)
        };
        SessionResult {
            result_type,
            phase: st.phase,
            winner: self.winner(st),
            events,
            input_request,
        }
    }

    /// `_check_after_planning`: only runs the stack if the phase changed.
    fn after_planning(
        &mut self,
        game: &Game,
        st: &mut State,
    ) -> Result<SessionResult, CommandError> {
        if st.phase == self.last_phase {
            drop(st.take_events());
            return Ok(SessionResult {
                result_type: ResultType::ActionComplete,
                phase: st.phase,
                winner: None,
                events: Vec::new(),
                input_request: None,
            });
        }
        let boundary = try_process_stack_anchored(game, st)?;
        let result = self.build_result(game, st, boundary);
        self.last_phase = st.phase;
        Ok(result)
    }

    fn require_planning(st: &State) -> Result<(), CommandError> {
        if st.phase == Phase::Planning {
            return Ok(());
        }
        Err(CommandError::WrongPhase {
            expected: "PLANNING",
            actual: st.phase,
        })
    }

    /// `COMMIT_CARD`: phase, card in hand, then the engine. `card_id` is the text the client sent.
    pub fn commit_card(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        card_id: &str,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        let hero_id = game.heroes[hero as usize].id.clone();
        let card = st.heroes[hero as usize]
            .hand
            .iter()
            .copied()
            .find(|c| game.cards[*c as usize].id == card_id);
        let Some(card) = card else {
            return Err(CommandError::CardNotInHand {
                card_id: card_id.to_string(),
                hero_id,
            });
        };
        self.commit(game, st, hero, card)
    }

    fn commit(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        card: CardId,
    ) -> Result<SessionResult, CommandError> {
        // The second card of whoever plays two (Emmitt) does not clear the starting-position swap requests.
        let second = st.pending_inputs.iter().any(|(h, _)| *h == hero);
        phases::commit_card(game, st, hero, card).map_err(|e| match e {
            InputError::AlreadyCommitted(h) => CommandError::AlreadyCommitted {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            InputError::AlreadyCommittedTwo(h) => CommandError::AlreadyCommittedTwo {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            InputError::AlreadyFinishedPlanning(h) => CommandError::AlreadyFinishedPlanning {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            // Phase and card were already checked above; the rest is not player input.
            _ => CommandError::InvalidSelection,
        })?;
        if !second {
            starting_positions::clear_requests(&mut self.swaps, hero);
        }
        self.after_planning(game, st)
    }

    /// `PASS_TURN`.
    pub fn pass_turn(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        phases::pass_turn(game, st, hero).map_err(|e| {
            let hero_id = game.heroes[hero as usize].id.clone();
            match e {
                InputError::AlreadyCommitted(_) => CommandError::AlreadyPassed { hero_id },
                InputError::HandNotEmpty { .. } => CommandError::CannotPass {
                    hero_id,
                    cards: st.heroes[hero as usize].hand.len(),
                },
                _ => CommandError::InvalidSelection,
            }
        })?;
        starting_positions::clear_requests(&mut self.swaps, hero);
        self.after_planning(game, st)
    }

    /// `UNCOMMIT_CARD`: the confirmed card goes back to the hand (`GameSession.uncommit_card`). The
    /// result is that of any planning move that does not change the phase (`ACTION_COMPLETE`,
    /// without events). Python also refuses when the clock locked planning through an
    /// automatic choice (`planning_locked_by_timeout`): that belongs to the clock slice (F6).
    pub fn uncommit_card(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        phases::uncommit_card(st, hero).map_err(|e| {
            let hero_id = game.heroes[hero as usize].id.clone();
            match e {
                InputError::PassedNothingToTakeBack(_) => {
                    CommandError::PassedNothingToTakeBack { hero_id }
                }
                InputError::NothingCommitted(_) => CommandError::NothingToTakeBack { hero_id },
                _ => CommandError::InvalidSelection,
            }
        })?;
        self.after_planning(game, st)
    }

    /// `FINISH_PLANNING` (`GameSession.finish_planning`).
    pub fn finish_planning(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        phases::finish_planning(game, st, hero).map_err(|e| match e {
            InputError::FinishBeforeCommit(h) => CommandError::FinishBeforeCommit {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            _ => CommandError::InvalidSelection,
        })?;
        self.after_planning(game, st)
    }

    /// `STARTING_POSITION` (`_handle_starting_position`): `op` is `move`, `request_swap`,
    /// `respond_swap` or `cancel`. Returns what the log must keep (only the accepted change; asking,
    /// refusing and canceling do not go to the log). On error nothing changes, not even the pending requests.
    pub fn starting_position(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        data: &Map<String, Value>,
    ) -> Result<Option<PositionRecord>, CommandError> {
        let hero_by_id = |id: &str| game.heroes.iter().position(|h| h.id == id).map(|h| h as u8);
        match data.get("op").and_then(Value::as_str) {
            Some("move") => {
                let to = destination_from_json(data.get("destination"))?;
                starting_positions::apply_position(game, st, hero, Some(to), None)?;
                starting_positions::clear_requests(&mut self.swaps, hero);
                Ok(Some(PositionRecord::Move { hero, to }))
            }
            Some("request_swap") => {
                let Some(target) = data.get("target").and_then(Value::as_str) else {
                    return Err(CommandError::BadMessage("A teammate is required"));
                };
                let id = self.swap_id();
                starting_positions::request_swap(
                    game,
                    st,
                    &mut self.swaps,
                    hero,
                    hero_by_id(target),
                    id,
                )?;
                self.swaps_issued += 1;
                Ok(None)
            }
            Some("respond_swap") => {
                let (Some(request_id), Some(Value::Bool(accept))) = (
                    data.get("request_id").and_then(Value::as_str),
                    data.get("accept"),
                ) else {
                    return Err(CommandError::BadMessage(
                        "A request ID and boolean acceptance are required",
                    ));
                };
                let requester = starting_positions::respond_swap(
                    game,
                    st,
                    &mut self.swaps,
                    hero,
                    request_id,
                    *accept,
                )?;
                Ok(requester.map(|requester| PositionRecord::Swap {
                    requester,
                    with: hero,
                }))
            }
            Some("cancel") => {
                starting_positions::clear_requests(&mut self.swaps, hero);
                Ok(None)
            }
            _ => Err(CommandError::BadMessage(
                "Unknown starting-position operation",
            )),
        }
    }

    /// The starting-position change of a log record (`starting_position`): trusted, does not touch
    /// the requests (the log never keeps them).
    pub fn replay_position(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        destination: Option<Hex>,
        swap_with: Option<u8>,
    ) -> Result<(), CommandError> {
        starting_positions::apply_position(game, st, hero, destination, swap_with)?;
        starting_positions::clear_requests(&mut self.swaps, hero);
        if let Some(other) = swap_with {
            starting_positions::clear_requests(&mut self.swaps, other);
        }
        Ok(())
    }

    /// `CHEATS_GOLD` (`_handle_cheats_gold`): `hero_id` (who receives, any hero at the table) and
    /// `amount` (integer from 1 to 65535: the engine's gold is 16 bits, and Python has no cap). The
    /// Python refusals that are **returned** (`CommandError::is_returned`) come before the phase.
    pub fn cheats_gold(
        &mut self,
        game: &Game,
        st: &mut State,
        data: &Map<String, Value>,
    ) -> Result<GoldCheat, CommandError> {
        if !game.cheats_enabled {
            return Err(CommandError::Cheats(CheatsError::Disabled));
        }
        Self::require_planning(st)?;
        // `data.get("hero_id", "")`: absent is the empty text.
        let wanted = data.get("hero_id").map(py_str).unwrap_or_default();
        let target =
            data.get("hero_id")
                .and_then(Value::as_str)
                .and_then(|id| game.heroes.iter().position(|h| h.id == id))
                .ok_or(CommandError::Cheats(CheatsError::UnknownHero(wanted)))? as u8;
        let amount = match data.get("amount") {
            None => Some(0),
            Some(Value::Number(n)) => n.as_i64(),
            Some(_) => None,
        };
        let amount = match amount {
            Some(n) if n > 0 => {
                u16::try_from(n).map_err(|_| CommandError::Cheats(CheatsError::AmountTooLarge))?
            }
            _ => return Err(CommandError::Cheats(CheatsError::BadAmount)),
        };
        let gold = &mut st.heroes[target as usize].gold;
        *gold = gold.saturating_add(amount);
        let event = GameEvent::new(EventType::GoldGained)
            .actor(st.hero_entity(target))
            .meta("amount", i32::from(amount))
            .meta("reason", "cheat");
        let result = SessionResult {
            result_type: ResultType::ActionComplete,
            phase: st.phase,
            winner: None,
            events: vec![event_json(game, st, &event)],
            input_request: None,
        };
        Ok(GoldCheat {
            target,
            amount,
            result,
        })
    }

    /// `validate_input_turn`, `validate_tie_breaker_scope` and `validate_simultaneous_input_scope`:
    /// who can answer the open request. With no request, it checks nothing.
    fn check_turn(
        &self,
        game: &Game,
        st: &State,
        hero: u8,
        selection: &Value,
    ) -> Result<(), CommandError> {
        let Some(request) = &st.request else {
            return Ok(());
        };
        let hero_id = &game.heroes[hero as usize].id;
        let not_your_turn = |expected: String| CommandError::NotYourTurn {
            actual: hero_id.clone(),
            expected,
        };
        let player = player_id(game, request.player);
        let allowed = match request.player {
            Player::Simultaneous => true,
            Player::Hero(h) => h == hero,
            Player::Team(t) => game.heroes[hero as usize].team == t,
        };
        if !allowed {
            return Err(not_your_turn(player));
        }
        if request.kind == ReqKind::ChooseActor {
            let tied = request
                .options
                .iter()
                .any(|o| matches!(o, Sel::Entity(e) if st.hero_of(*e) == Some(hero)));
            if !tied {
                return Err(not_your_turn(player));
            }
        }
        if request.player == Player::Simultaneous
            && let Some(target) = selection.get("hero_id").filter(|t| !t.is_null())
            && target.as_str() != Some(hero_id.as_str())
        {
            return Err(not_your_turn(py_str(target)));
        }
        Ok(())
    }

    /// `SUBMIT_INPUT`: turn, phase, `request_id`, answer; then runs the stack.
    pub fn submit(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        request_id: &str,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        self.submit_with(game, st, hero, Some(request_id), selection)
    }

    /// `submit` with the `request_id` as the client sent it: `None` is one that is not text, which
    /// Python refuses in the `InputResponse` validation **after** checking whose turn it is and before
    /// any other check.
    pub fn submit_with(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        request_id: Option<&str>,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        self.check_turn(game, st, hero, selection)?;
        let Some(request_id) = request_id else {
            return Err(CommandError::BadMessage("request_id must be a string"));
        };
        if st.phase == Phase::Planning {
            return Err(CommandError::AdvanceInPlanning);
        }
        if st.stack.is_empty() {
            return Err(CommandError::NoPendingStep);
        }
        let Some(expected) = self.request_id.filter(|_| st.request.is_some()) else {
            return Err(CommandError::NoIssuedRequest);
        };
        if request_id != id_hex(expected) {
            return Err(CommandError::RequestIdMismatch {
                got: request_id.to_string(),
                expected: id_hex(expected),
            });
        }
        self.answer(game, st, hero, selection)
    }

    /// `GameSession.advance({"selection": ...})`: the log's answer (the replay). It was already accepted
    /// live, so it is trusted: it does not check the turn nor the `request_id`, only that there is an open
    /// request and that the answer is something the engine reads.
    pub fn advance(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        if st.phase == Phase::Planning {
            return Err(CommandError::AdvanceInPlanning);
        }
        if st.stack.is_empty() {
            return Err(CommandError::NoPendingStep);
        }
        self.answer(game, st, hero, selection)
    }

    /// `GameSession.advance()` with no answer (the `POST /games/{id}/advance` route): runs the stack
    /// again, handing nothing to any step. In planning there is no stack to run.
    pub fn advance_none(
        &mut self,
        game: &Game,
        st: &mut State,
    ) -> Result<SessionResult, CommandError> {
        if st.phase == Phase::Planning {
            return Err(CommandError::AdvanceInPlanning);
        }
        // An open request that stays open is the same step asking again.
        let open = self.request_id.filter(|_| st.request.is_some());
        let boundary = try_process_stack_anchored(game, st)?;
        Ok(self.build_result_keeping(game, st, boundary, open))
    }

    /// The common end of `submit` and `advance`: reads the answer, hands it to the step and runs the stack.
    fn answer(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        let Some(answer) = selection_from_json(game, st, hero, selection) else {
            // `ResolveUpgradesStep` reads any answer and ignores one that is not valid (`_is_legal_upgrade`):
            // the step runs again and asks for the same, with no error for whoever answered.
            if st
                .request
                .as_ref()
                .is_some_and(|r| r.kind == ReqKind::UpgradePhase)
            {
                st.request = None;
                let boundary = try_process_stack_anchored(game, st)?;
                return Ok(self.build_result(game, st, boundary));
            }
            return Err(CommandError::InvalidSelection);
        };
        submit_input(st, answer).map_err(|_| CommandError::InvalidSelection)?;
        let boundary = try_process_stack_anchored(game, st)?;
        Ok(self.build_result(game, st, boundary))
    }
}

/// `Hex.model_validate(destination)`: `{q, r, s}` integers summing to zero. The error text is not
/// pydantic's (which is long and changes with the version). A coordinate that fits no board becomes
/// a tile off it (`InvalidSpace`, like Python, which accepts it as a `Hex` and refuses it later).
fn destination_from_json(value: Option<&Value>) -> Result<Hex, CommandError> {
    const BAD: CommandError = CommandError::BadMessage(
        "Invalid destination: q, r and s must be integers that sum to zero",
    );
    let Some(Value::Object(o)) = value else {
        return Err(BAD);
    };
    let coord = |k: &str| o.get(k).and_then(Value::as_i64);
    let (Some(q), Some(r), Some(s)) = (coord("q"), coord("r"), coord("s")) else {
        return Err(BAD);
    };
    if q.checked_add(r).and_then(|t| t.checked_add(s)) != Some(0) {
        return Err(BAD);
    }
    // A `Hex`'s `s` fits in `i8` with room to spare, and no map comes close to 60 tiles from the center.
    const OFF_BOARD: Hex = Hex::new(60, 60);
    match (i8::try_from(q), i8::try_from(r)) {
        (Ok(q), Ok(r)) if q.abs() <= 60 && r.abs() <= 60 => Ok(Hex::new(q, r)),
        _ => Ok(OFF_BOARD),
    }
}

/// `str()` of a JSON value, as Python would write it in a message.
pub fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => py_value_repr(other),
    }
}

/// `repr()` of a JSON value read as a Python object: list and dictionary with single quotes.
fn py_value_repr(value: &Value) -> String {
    match value {
        Value::String(s) => py_repr(s),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(py_value_repr).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", py_repr(k), py_value_repr(v)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        number => number.to_string(),
    }
}

/// Python's `int(text)` in base 10: spaces at the ends, optional sign, `_` only between digits.
/// ponytail: only ASCII digits (Python accepts any Unicode digit) and nothing beyond `i64`.
fn py_int(text: &str) -> Option<i64> {
    let t = text.trim();
    let (negative, digits) = match t.as_bytes().first()? {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
    {
        return None;
    }
    let mut n: i64 = 0;
    for c in digits.chars().filter(|&c| c != '_') {
        n = n.checked_mul(10)?.checked_add(i64::from(c.to_digit(10)?))?;
    }
    Some(if negative { -n } else { n })
}

fn choice_from(text: &str) -> Option<Choice> {
    [
        Choice::Confirm,
        Choice::Yes,
        Choice::No,
        Choice::Skip,
        Choice::Pass,
        Choice::Respawn,
        Choice::Done,
    ]
    .into_iter()
    .find(|c| c.as_str() == text)
}

/// The JSON `selection` as `Sel`, for the open request. First among the offered options
/// (`wire::selection_json` of each, the same the request sent); then, something that exists
/// but was not offered: the engine decides what to do (usually the step asks again, like
/// Python). `None` if it is nothing the engine knows.
///
/// In `UPGRADE_PHASE` the answer is `{"hero_id", "card_id"}` and the card of the hero of `hero_id` counts
/// (without it, of `hero`). Live, `check_turn` already refused another player's `hero_id`; in the log
/// replay, a bot may have done another bot's upgrade, and the log records who decided (like Python).
pub fn selection_from_json(game: &Game, st: &State, hero: u8, selection: &Value) -> Option<Sel> {
    let request = st.request.as_ref()?;
    if request.kind == ReqKind::UpgradePhase {
        let card_id = selection.get("card_id")?.as_str()?;
        let owner = match selection.get("hero_id").filter(|t| !t.is_null()) {
            Some(target) => {
                let target = target.as_str()?;
                game.heroes.iter().position(|g| g.id == target)? as u8
            }
            None => hero,
        };
        return request.options.iter().copied().find(
            |o| matches!(o, Sel::Card(c) if game.cards[*c as usize].id == card_id && game.card_owner(*c) == Some(owner)),
        );
    }
    if let Some(offered) = request
        .options
        .iter()
        .copied()
        .find(|o| selection_json(game, st, o) == *selection)
    {
        return Some(offered);
    }
    match selection {
        Value::String(text) => {
            // Number as text: the frontend answers with the option's `id` ("3"), the bot with the number.
            // `SELECT_NUMBER` (the selection and Razzle's mirror) does `int(selection)` in Python; the
            // mine path (`SELECT_OPTION`) compares `str(selection) == str(index)`.
            if request.options.iter().any(|o| matches!(o, Sel::Int(_))) {
                let n = if request.kind == ReqKind::SelectNumber {
                    py_int(text)
                } else {
                    text.parse::<i64>().ok().filter(|n| n.to_string() == *text)
                };
                if let Some(n) = n {
                    return Some(Sel::Int(n));
                }
            }
            if let Some(c) = choice_from(text) {
                return Some(Sel::Choice(c));
            }
            if let Ok(a) = serde_json::from_value::<Action>(selection.clone()) {
                return Some(Sel::Action(a));
            }
            if let Some(c) = crate::data::Color::from_name(text) {
                return Some(Sel::Color(c));
            }
            if let Some(r) = crate::data::Rune::from_name(text) {
                return Some(Sel::Rune(r));
            }
            if let Some(e) = st
                .entities
                .iter()
                .position(|e| game.entity_py_id(e) == *text)
            {
                return Some(Sel::Entity(e as u16));
            }
            game.cards
                .iter()
                .position(|c| c.id == *text)
                .map(|c| Sel::Card(c as CardId))
        }
        // `SELECT_NUMBER` does `int(selection)`: `true` is 1 and a decimal loses its fractional part.
        Value::Bool(b) if request.kind == ReqKind::SelectNumber => Some(Sel::Int(i64::from(*b))),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| {
                n.as_f64()
                    .filter(|f| request.kind == ReqKind::SelectNumber && f.abs() < 9.0e18)
                    .map(|f| f as i64)
            })
            .map(Sel::Int),
        Value::Object(o) => {
            let coord = |k: &str| o.get(k)?.as_i64().and_then(|v| i8::try_from(v).ok());
            let (q, r) = (coord("q")?, coord("r")?);
            let hex = crate::domain::board::Hex::new(q, r);
            (coord("s")? == hex.s()).then_some(Sel::Hex(hex))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Python's `int(text)`, which the `SELECT_NUMBER` answer uses.
    #[test]
    fn py_int_reads_numbers_like_python() {
        for (text, n) in [
            ("3", 3),
            (" 3 ", 3),
            ("+3", 3),
            ("-2", -2),
            ("1_0", 10),
            ("007", 7),
        ] {
            assert_eq!(py_int(text), Some(n), "{text:?}");
        }
        for text in ["", "-", "_1", "1_", "1__0", "abc", "3.0", "1e2", "SKIP"] {
            assert_eq!(py_int(text), None, "{text:?}");
        }
    }

    /// Python's `str()` for what a crooked client can send in `type` or `card_id`.
    #[test]
    fn py_str_writes_json_values_like_python() {
        assert_eq!(py_str(&json!("x")), "x");
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(5)), "5");
        assert_eq!(py_str(&json!(1.5)), "1.5");
        assert_eq!(
            py_str(&json!(["a", 1, null, false])),
            "['a', 1, None, False]"
        );
        assert_eq!(py_str(&json!({"a": 1, "b": ["x"]})), "{'a': 1, 'b': ['x']}");
        assert_eq!(py_str(&json!({})), "{}");
        assert_eq!(py_str(&json!(["it's"])), "[\"it's\"]");
    }
}
