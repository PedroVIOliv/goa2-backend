//! The step stack interpreter.
//!
//! Reference: `goa2/engine/handler.py`, `goa2/engine/steps/base.py`, `goa2/domain/input.py`.
//! As in Python: the top step comes off the stack and runs; if it asks for a decision, it goes back onto the stack
//! and the game stops; the answer is recorded in the step itself, which runs again from the start.

pub mod active;
pub mod clock;
pub mod combat;
pub mod context;
pub mod end_phase;
pub mod filters;
pub mod overrides;
pub mod phases;
pub mod probe;
pub mod replay;
pub mod rules;
pub mod session;
pub mod snapshot;
pub mod starting_positions;
pub mod steps;
pub mod topology;

use crate::data::Action;
use crate::domain::board::{Hex, Team};
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::domain::wire::{Meta, Prompt, V};
use crate::engine::active::{EffectType, has_type};
use crate::engine::context::{Ctx, Key, Val};
use crate::engine::steps::Step;
use crate::error::{EngineError, InputError};

/// A stretch of the reference that Rust does not have yet: a development marker, like
/// `todo!()`. The parity check stops here, with the name, instead of going on with a guess. A hero is only
/// offered to play with the parity check complete (`effects::hero_is_ready`), so no
/// path of an available hero reaches here (`docs/construcao.md`).
#[macro_export]
macro_rules! not_ported {
    ($($arg:tt)*) => { panic!("not ported: {}", format!($($arg)*)) };
}

/// Python's fixed-text answers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Confirm,
    Yes,
    No,
    Skip,
    Pass,
    Respawn,
    /// Finish a multi-selection (`MultiSelectStep`).
    Done,
}

impl Choice {
    /// The text that Python (and the frontend) uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Choice::Confirm => "CONFIRM",
            Choice::Yes => "YES",
            Choice::No => "NO",
            Choice::Skip => "SKIP",
            Choice::Pass => "PASS",
            Choice::Respawn => "RESPAWN",
            Choice::Done => "DONE",
        }
    }

    /// The text Python shows on the option when the step does not say another (`InputOption.text`).
    pub fn text(self) -> &'static str {
        match self {
            Choice::Confirm => "Confirm",
            Choice::Yes => "Yes",
            Choice::No => "No",
            c => c.as_str(),
        }
    }
}

/// A player's answer (or option): Python's `selection_value`, with a type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Sel {
    Action(Action),
    Entity(EntityId),
    Card(CardId),
    Hex(Hex),
    Int(i64),
    Choice(Choice),
    /// A named card color (`SELECT_OPTION` of `ChooseCardColorStep` and `GuessCardColorStep`,
    /// where the option's `id` is the color name).
    Color(crate::data::Color),
    /// A rune (`SELECT_OPTION` of `ChooseRuneStep` and `PlaceRunesStep`, where the option's `id` is
    /// the rune's value and the text is the value with the first letter capitalized).
    Rune(crate::data::Rune),
}

/// The reference's `InputRequestType`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ReqKind {
    ChooseAction,
    ChooseActor,
    SelectUnit,
    SelectHex,
    SelectCard,
    SelectCardOrPass,
    SelectNumber,
    SelectOption,
    SelectUnitOrToken,
    ConfirmPassive,
    ChooseRespawn,
    ChooseRespawnHex,
    UpgradePhase,
}

impl ReqKind {
    /// The answer types that some step reads in this request. An answer of another type the engine has
    /// no way to interpret. The list is the union of what Python's steps read: a tile answers
    /// `CHOOSE_RESPAWN` directly, the displacement accepts minion or tile, "SKIP" and "PASS" are valid
    /// where there is something to skip.
    pub fn reads(self, answer: &Sel) -> bool {
        use ReqKind::*;
        match answer {
            Sel::Action(_) => self == ChooseAction,
            Sel::Entity(_) => matches!(
                self,
                ChooseActor | SelectUnit | SelectUnitOrToken | SelectHex | SelectOption
            ),
            Sel::Hex(_) => matches!(
                self,
                SelectHex | SelectUnit | ChooseRespawn | ChooseRespawnHex
            ),
            Sel::Card(_) => matches!(self, SelectCard | SelectCardOrPass | UpgradePhase),
            Sel::Int(_) => matches!(self, SelectNumber | SelectOption),
            Sel::Choice(_) => !matches!(self, ChooseActor | UpgradePhase),
            Sel::Color(_) | Sel::Rune(_) => self == SelectOption,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ReqKind::ChooseAction => "CHOOSE_ACTION",
            ReqKind::ChooseActor => "CHOOSE_ACTOR",
            ReqKind::SelectUnit => "SELECT_UNIT",
            ReqKind::SelectHex => "SELECT_HEX",
            ReqKind::SelectCard => "SELECT_CARD",
            ReqKind::SelectCardOrPass => "SELECT_CARD_OR_PASS",
            ReqKind::SelectNumber => "SELECT_NUMBER",
            ReqKind::SelectOption => "SELECT_OPTION",
            ReqKind::SelectUnitOrToken => "SELECT_UNIT_OR_TOKEN",
            ReqKind::ConfirmPassive => "CONFIRM_PASSIVE",
            ReqKind::ChooseRespawn => "CHOOSE_RESPAWN",
            ReqKind::ChooseRespawnHex => "CHOOSE_RESPAWN_HEX",
            ReqKind::UpgradePhase => "UPGRADE_PHASE",
        }
    }
}

/// Who answers: a hero (index into `Game::heroes`) or a team ("team:RED").
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Player {
    Hero(u8),
    Team(Team),
    /// `player_id="simultaneous"`: everyone answers (upgrade phase).
    Simultaneous,
}

/// The text and the numbers of an option (`InputOption.text` and `.metadata`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OptionInfo {
    pub text: Prompt,
    /// Up to two pairs (Python key, value), in Python's order.
    pub metadata: [Option<(&'static str, V)>; 2],
}

impl OptionInfo {
    pub fn new(text: impl Into<Prompt>) -> OptionInfo {
        OptionInfo {
            text: text.into(),
            metadata: [None; 2],
        }
    }

    /// A `metadata` key (at most two).
    pub fn meta(mut self, key: &'static str, value: impl Into<V>) -> OptionInfo {
        let free = self.metadata.iter_mut().find(|m| m.is_none());
        *free.expect("OptionInfo with more than two metadata fields") = Some((key, value.into()));
        self
    }
}

/// Why an offered option is shown disabled (the wire's `disabled_options`): what the offer filter would have
/// hidden from a bot, left on offer for a human seat with `Game::human_offer_filter`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DisabledReason {
    /// An attack, skill, spell or "choose one" mode whose first mandatory choice has no candidate.
    NoValidTarget,
    /// A skill that changes nothing on any answer the hero could give.
    NoEffect,
    /// A fast travel with nowhere safe to go.
    NoSafeDestination,
    /// An idle repeat's YES: its first choice has nothing to choose.
    NothingToRepeat,
}

impl DisabledReason {
    /// The code the frontend reads.
    pub fn name(self) -> &'static str {
        match self {
            DisabledReason::NoValidTarget => "NO_VALID_TARGET",
            DisabledReason::NoEffect => "NO_EFFECT",
            DisabledReason::NoSafeDestination => "NO_SAFE_DESTINATION",
            DisabledReason::NothingToRepeat => "NOTHING_TO_REPEAT",
        }
    }
}

/// An offered option that the seat sees disabled, and why. The option is still in `Request::options`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Disabled {
    pub option: Sel,
    pub reason: DisabledReason,
}

/// `InputRequest` (`domain/input.py`). `wire::request_json` gives the JSON the frontend receives.
#[derive(Clone, Debug)]
pub struct Request {
    pub kind: ReqKind,
    pub player: Player,
    /// The request's text. The frontend recognizes some requests by it.
    pub prompt: Prompt,
    /// The options, in Python's order (the bot breaks ties by the first).
    pub options: Vec<Sel>,
    pub can_skip: bool,
    /// `can_rollback`: whoever answers can undo up to the anchor. Only the live game's session turns it on
    /// (`session.rs`); without it it is always false.
    pub can_rollback: bool,
    /// The text and the numbers of each option, in `options` order. Empty when each option's text
    /// is the default (the id; "Yes", "No" and "Confirm" in the fixed answers) and with the game off
    /// the air (`Request::live`).
    pub option_info: Vec<OptionInfo>,
    /// `context`: the extra keys Python sends in the request (attack value, defense
    /// needed...), with Python's name. Empty with the game off the air.
    pub context: Vec<(&'static str, Meta)>,
    /// The hero the request was addressed to, when Hanu answers for him (The Ultimate
    /// Trick): Python's `context["controlled_hero_id"]`, which also exists outside the live
    /// game because undo reads it.
    pub controlled: Option<u8>,
    /// The bot-only offer filter narrowed this question to its single option, and the fork's rules never asked
    /// it (NebKher's laugh, a repeat that does nothing): production asks it, the engine asks it, and whoever
    /// plays the seat answers `options[0]` on the spot, with no search and no draw, and without counting it
    /// as a decision (it is not a choice). Never set for a seat without the filter.
    pub forced: bool,
    /// The options of `options` that the offer filter would have hidden from a bot and that a seat with only
    /// `Game::human_offer_filter` sees disabled instead, each with its reason (`disabled_options` on the
    /// wire). Empty, with no allocation, for every other seat and question, and inside a rehearsal.
    pub disabled: Vec<Disabled>,
}

impl Request {
    /// In Python's order: `request_type`, `player_id`, `prompt`, `options`.
    pub fn new(
        kind: ReqKind,
        player: Player,
        prompt: impl Into<Prompt>,
        options: Vec<Sel>,
    ) -> Request {
        Request {
            kind,
            player,
            prompt: prompt.into(),
            options,
            can_skip: false,
            can_rollback: false,
            option_info: Vec::new(),
            context: Vec::new(),
            controlled: None,
            forced: false,
            disabled: Vec::new(),
        }
    }

    /// The question is answered by whoever plays the seat, with no choice (see `forced`).
    pub fn forced(mut self) -> Request {
        self.forced = true;
        self
    }

    /// The options that stay on offer disabled (see `disabled`).
    pub fn disabled(mut self, disabled: Vec<Disabled>) -> Request {
        self.disabled = disabled;
        self
    }

    /// `can_skip=True`.
    pub fn skippable(mut self, can_skip: bool) -> Request {
        self.can_skip = can_skip;
        self
    }

    /// What only whoever shows or scores the request uses (`info` and `context`): `fill` only runs with the
    /// numbers on (`State::numbers`: the live game, or `Events::numbers_only`), and
    /// training and search do not pay for it.
    #[inline]
    pub fn live(self, st: &State, fill: impl FnOnce(Request) -> Request) -> Request {
        /// Out of line and cold, like `State::collect`.
        #[cold]
        #[inline(never)]
        fn filled(r: Request, fill: impl FnOnce(Request) -> Request) -> Request {
            fill(r)
        }
        if st.numbers() {
            filled(self, fill)
        } else {
            self
        }
    }

    /// The text and the numbers of each option, in `options` order. Inside `live`.
    pub fn info(mut self, info: impl IntoIterator<Item = OptionInfo>) -> Request {
        self.option_info = info.into_iter().collect();
        self
    }

    /// A `context` key. Inside `live`.
    pub fn context(mut self, key: &'static str, value: impl Into<Meta>) -> Request {
        self.context.push((key, value.into()));
        self
    }

    /// The answer is among the offered options (or is "SKIP" in a request that allows skipping).
    pub fn offers(&self, answer: &Sel) -> bool {
        self.options.contains(answer) || (self.can_skip && *answer == Sel::Choice(Choice::Skip))
    }
}

/// Which unit a step is talking about: Python's `unit_id`/`unit_key` pair in a single type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum UnitRef {
    /// Whoever acts (`current_actor_id`): Python's default, with neither `unit_id` nor `unit_key`.
    #[default]
    Actor,
    /// `unit_id`: this unit.
    Id(EntityId),
    /// `unit_key`: the unit stored in the context; without it, whoever acts.
    Key(Key),
}

impl UnitRef {
    pub fn resolve(self, st: &State) -> Option<EntityId> {
        match self {
            UnitRef::Actor => st.current_actor,
            UnitRef::Id(e) => Some(e),
            UnitRef::Key(k) => st.ctx.entity(k).or(st.current_actor),
        }
    }

    /// For the steps where a missing unit does not fall back to whoever acts (`DefeatUnitStep`,
    /// `CheckUnitTypeStep`, `CheckDistanceStep`...): only the `x_id` or the value of `x_key`.
    pub fn given(self, st: &State) -> Option<EntityId> {
        match self {
            UnitRef::Actor => None,
            UnitRef::Id(e) => Some(e),
            UnitRef::Key(k) => st.ctx.entity(k),
        }
    }
}

/// Which hero a step is talking about: Python's `hero_id`/`hero_key` pair.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HeroRef {
    /// `hero_id`: the index into `Game::heroes`.
    Id(u8),
    /// `hero_key`: the hero stored in the context (nothing, if the unit is not a hero).
    Key(Key),
}

impl HeroRef {
    pub fn resolve(self, st: &State) -> Option<u8> {
        match self {
            HeroRef::Id(h) => Some(h),
            HeroRef::Key(k) => st.ctx.entity(k).and_then(|e| st.hero_of(e)),
        }
    }
}

/// Which card a step is talking about: Python's `card_id`/`card_key` pair.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardRef {
    Id(CardId),
    Key(Key),
}

impl CardRef {
    pub fn resolve(self, st: &State) -> Option<CardId> {
        match self {
            CardRef::Id(c) => Some(c),
            CardRef::Key(k) => match st.ctx.some(k) {
                Some(Val::Card(c)) => Some(*c),
                _ => None,
            },
        }
    }
}

/// The `GameStep` fields that every step has.
#[derive(Clone, Debug, Default)]
pub struct Base {
    pub pending: Option<Sel>,
    pub optional: bool,
    pub active_if: Option<Key>,
    pub skip_if: Option<Key>,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub base: Base,
    pub step: Step,
}

impl Frame {
    pub fn should_skip(&self, ctx: &Ctx) -> bool {
        if let Some(k) = self.base.active_if
            && !ctx.truthy(k)
        {
            return true;
        }
        if let Some(k) = self.base.skip_if {
            // `context.get(k) is not None`: a key with `None` does not skip.
            if ctx.some(k).is_some() {
                return true;
            }
        }
        false
    }
}

/// Every step becomes a `Frame` with the `GameStep` fields at the default (mandatory, no guard).
impl<T: Into<Step>> From<T> for Frame {
    fn from(step: T) -> Frame {
        Frame {
            base: Base::default(),
            step: step.into(),
        }
    }
}

#[derive(Debug, Default)]
pub struct StepResult {
    pub unfinished: bool,
    /// The step asked for a decision: the request is in `State::request` (`State::ask`).
    pub asked: bool,
    pub new_steps: Vec<Frame>,
    pub abort: bool,
}

impl StepResult {
    pub fn done() -> StepResult {
        StepResult::default()
    }
    pub fn then(new_steps: Vec<Frame>) -> StepResult {
        StepResult {
            new_steps,
            ..Default::default()
        }
    }
    /// Aborts the action if `mandatory` (the step was mandatory); otherwise just ends.
    pub fn abort_if(mandatory: bool) -> StepResult {
        StepResult {
            abort: mandatory,
            ..Default::default()
        }
    }
    pub fn abort() -> StepResult {
        StepResult {
            abort: true,
            ..Default::default()
        }
    }
}

impl State {
    /// Asks for a decision (Python's `requires_input=True, input_request=...`): the request stays
    /// open in the state and the step goes back onto the stack. The request goes straight to the state, and
    /// not inside the `StepResult`, because every step returns a `StepResult` and almost none asks for a
    /// decision: with the request inside, the result would be 160 bytes instead of 32.
    pub fn ask(&mut self, request: Request) -> StepResult {
        self.request = Some(request);
        StepResult {
            asked: true,
            ..Default::default()
        }
    }
}

/// `push_steps`: the first of the list stays on top.
pub fn push_steps(st: &mut State, steps: Vec<Frame>) {
    st.stack.extend(steps.into_iter().rev());
}

/// Refusing an answer of the right type that was not among the offered options. Off: the
/// Python server accepts it and each step decides what to do with it (usually asks again), and
/// Rust stays the same until the decision of the ticket `.scratch/motor-rust/issues/10-respostas-fora-da-oferta.md`.
pub const REJECT_ANSWERS_OUTSIDE_THE_OFFER: bool = false;

/// `submit_input`: records the answer in the top step. `Err` only for what the engine cannot
/// interpret (no open request, an answer type the request does not read, an id that does not exist);
/// the state does not change.
pub fn submit_input(st: &mut State, answer: Sel) -> Result<(), InputError> {
    let (Some(request), Some(top)) = (&st.request, st.stack.last_mut()) else {
        return Err(InputError::NoPendingRequest);
    };
    if !request.kind.reads(&answer) {
        return Err(InputError::WrongKind {
            request: request.kind,
            answer,
        });
    }
    match answer {
        Sel::Entity(e) if e as usize >= st.entities.len() => {
            return Err(InputError::UnknownEntity(e));
        }
        Sel::Card(c) if c as usize >= st.cards.len() => return Err(InputError::UnknownCard(c)),
        _ => {}
    }
    if REJECT_ANSWERS_OUTSIDE_THE_OFFER && !request.offers(&answer) {
        return Err(InputError::NotOffered(answer));
    }
    top.base.pending = Some(answer);
    st.request = None;
    Ok(())
}

/// Resolves `frame`, the step on top of the stack. A question that the offer filter narrowed to its
/// only option (`Request::forced`) is answered on the spot, and the step resolves again, when the
/// state asks for it (`State::answer_forced`) or when it is a rehearsal (`probe_depth > 0`, where
/// nothing is ever asked of anybody). Everywhere else, and for every question that is not forced, it is
/// exactly `frame.step.resolve`: the extra test only runs when the step asked.
pub fn resolve_frame(frame: &mut Frame, game: &Game, st: &mut State) -> StepResult {
    let mut result = frame.step.resolve(&mut frame.base, game, st);
    // One forced question follows another only through a step that asks again, which is bounded.
    for _ in 0..4 {
        if !(result.asked && (st.answer_forced || st.probe_depth > 0)) {
            break;
        }
        let Some(&option) = st
            .request
            .as_ref()
            .filter(|r| r.forced)
            .and_then(|r| r.options.first())
        else {
            break;
        };
        st.request = None;
        frame.base.pending = Some(option);
        result = frame.step.resolve(&mut frame.base, game, st);
    }
    result
}

/// The cap on steps one run of the stack may execute (Python's `MAX_STEPS`): past it the stack is
/// taken for an infinite loop.
pub const MAX_STEPS_PER_RUN: usize = 1000;

/// `process_stack`: runs the stack until it asks for a decision or empties. An engine defect
/// panics here (training, bots and tests); the live game uses `try_process_stack`.
pub fn process_stack(game: &Game, st: &mut State) {
    try_process_stack(game, st).unwrap_or_else(|e| panic!("{e}"));
}

/// `process_stack` that reports an engine defect as an `Err` instead of panicking. After an `Err`
/// the state is unspecified: the caller discards it.
pub fn try_process_stack(game: &Game, st: &mut State) -> Result<(), EngineError> {
    run_stack::<false, false>(game, st, &mut |_, _| false).map(drop)
}

/// `process_stack` for the live game's session: says whether the boundary mark
/// (`rollback_reanchor_pending`) was up when the open request was made, before
/// `manage_rollback` erased it. It is what the session needs to know whether the undo snapshot was left
/// before a boundary (mine triggered, guess revealed). Training calls `process_stack`.
pub fn process_stack_anchored(game: &Game, st: &mut State) -> bool {
    try_process_stack_anchored(game, st).unwrap_or_else(|e| panic!("{e}"))
}

/// `process_stack_anchored` that reports an engine defect as an `Err` (see `try_process_stack`).
pub fn try_process_stack_anchored(game: &Game, st: &mut State) -> Result<bool, EngineError> {
    run_stack::<true, false>(game, st, &mut |_, _| false)
}

/// Why `process_stack_until` returned.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    /// A step asked for a decision: the request is in `State::request`.
    Asked,
    /// The stack emptied, or the game had already ended.
    Empty,
    /// `stop` said yes for the top step, which stays on the stack, intact.
    Stopped,
}

/// `process_stack(stop_before_step=...)`: runs the stack like `process_stack`, but before each
/// step asks `stop` (with the state and the top step, which has not yet left the stack); if the
/// answer is yes, stops there. The step stays on top: to continue, call `process_stack` (or this
/// function with another condition; with the same one, the top step stops again right away). As in Python,
/// the question comes before the skip-the-step rule is looked at. The condition is a type parameter,
/// so `process_stack` and `process_stack_anchored`, which have no condition, pay nothing for it.
pub fn process_stack_until(
    game: &Game,
    st: &mut State,
    stop: impl FnMut(&State, &Frame) -> bool,
) -> Halt {
    try_process_stack_until(game, st, stop).unwrap_or_else(|e| panic!("{e}"))
}

/// `process_stack_until` that reports an engine defect as an `Err` (see `try_process_stack`).
pub fn try_process_stack_until(
    game: &Game,
    st: &mut State,
    mut stop: impl FnMut(&State, &Frame) -> bool,
) -> Result<Halt, EngineError> {
    let mut stopped = false;
    run_stack::<false, true>(game, st, &mut |st, top| {
        stopped = stop(st, top);
        stopped
    })?;
    Ok(if stopped {
        Halt::Stopped
    } else if st.request.is_some() {
        Halt::Asked
    } else {
        Halt::Empty
    })
}

/// `STOPPING` turns on the question to `stop` before each step; with `false` the loop is the usual one, without
/// the `stop` (the condition of `process_stack` is a closure that does nothing and vanishes at compile time).
fn run_stack<const ANCHORED: bool, const STOPPING: bool>(
    game: &Game,
    st: &mut State,
    stop: &mut impl FnMut(&State, &Frame) -> bool,
) -> Result<bool, EngineError> {
    if st.phase == crate::domain::state::Phase::GameOver {
        return Ok(false);
    }
    let mut count = 0;
    loop {
        if STOPPING && st.stack.last().is_some_and(|top| stop(st, top)) {
            return Ok(false);
        }
        let Some(mut frame) = st.stack.pop() else {
            break;
        };
        count += 1;
        if count > MAX_STEPS_PER_RUN {
            return Err(EngineError::StackLoop);
        }
        if frame.should_skip(&st.ctx) {
            frame.step.on_skip(st);
            continue;
        }
        let result = resolve_frame(&mut frame, game, st);
        if result.abort {
            clear_after_abort(st);
            continue;
        }
        if result.asked {
            let player = asked_player(st)?;
            if has_type(st, EffectType::ControlNextAction) {
                remap_to_controller(st, player);
            }
            let confirm_only = matches!(frame.step, Step::ConfirmResolution { .. });
            st.stack.push(frame);
            let boundary = ANCHORED && st.ctx.truthy(Key::RollbackReanchorPending);
            manage_rollback(st, player, confirm_only);
            return Ok(boundary);
        }
        if result.unfinished {
            st.stack.push(frame);
        }
        st.stack.extend(result.new_steps.into_iter().rev());
    }
    Ok(false)
}

/// Who the open request is for, once a step said it asked (`State::ask` always leaves the request).
fn asked_player(st: &State) -> Result<Player, EngineError> {
    st.request
        .as_ref()
        .map(|r| r.player)
        .ok_or(EngineError::AskedWithoutRequest)
}

/// `_clear_to_pending_combat`: an abort during a primary defense, before the battle resolves,
/// discards the reaction work and leaves the combat (and the `SetActor` that hands the turn back to the attacker,
/// right above it) to resolve with the chosen defense. With no `ResolveCombat` on the stack before
/// a boundary (the defense already resolved: the abort is of an action after the attack), does nothing.
fn clear_to_pending_combat(st: &mut State) -> bool {
    if !st.ctx.truthy(Key::DefenseCardId) || !st.ctx.truthy(Key::IsPrimaryDefense) {
        return false;
    }
    let Some(combat) = st
        .stack
        .iter()
        .rposition(|f| f.step.is_abort_boundary() || matches!(f.step, Step::ResolveCombat { .. }))
        .filter(|&i| matches!(st.stack[i].step, Step::ResolveCombat { .. }))
    else {
        return false;
    };
    let restore = st.stack.get(combat + 1).is_some_and(|f| {
        matches!(
            f.step,
            Step::SetActor {
                actor: UnitRef::Key(Key::PreDefenseActor),
                ..
            }
        )
    });
    let target = combat + usize::from(restore);
    while st.stack.len() - 1 > target {
        // `_discard_aborted_step`: the discarded nested action gives back its context.
        if let Some(Frame {
            step: Step::RestoreActionContext { .. },
            ..
        }) = st.stack.pop()
        {
            st.ctx.restore_action_context();
        }
    }
    true
}

/// `_clear_after_abort`: discards the rest of the action up to the turn boundary.
pub(crate) fn clear_after_abort(st: &mut State) {
    if clear_to_pending_combat(st) {
        return;
    }
    // `_clear_to_finalize` with `_discard_aborted_step`: the discarded nested action gives back its
    // context; another hero's holds the abort and the outer action continues.
    while let Some(top) = st.stack.last() {
        match top.step {
            Step::RestoreActionContext {
                other_hero_action: true,
            } => return,
            Step::RestoreActionContext { .. } => st.ctx.restore_action_context(),
            ref s if s.is_abort_boundary() => break,
            _ => {}
        }
        st.stack.pop();
    }
    while st.ctx.get(Key::ActionContextStack).is_some() {
        st.ctx.restore_action_context();
    }
    st.ctx.remove(Key::RepeatedAction);
}

/// `GameSession._resolution_owner_id`: the unit that owns the resolution (the hero of
/// `resolution_owner`, otherwise whoever acts); `None` with nobody acting.
pub fn rollback_owner(st: &State) -> Option<EntityId> {
    let actor = st.current_actor?;
    Some(st.resolution_owner.map_or(actor, |h| st.hero_entity(h)))
}

/// `GameSession._is_owner_input`: the request belongs to the resolution's owner, addressed to him or, in Hanu's
/// case, remapped to whoever controls it (`controlled_hero_id`).
pub fn is_owner_input(st: &State, request: &Request, owner: EntityId) -> bool {
    let is_owner = |h: u8| st.hero_entity(h) == owner;
    matches!(request.player, Player::Hero(h) if is_owner(h))
        || request.controlled.is_some_and(is_owner)
}

/// The part of `GameSession._manage_rollback` (`engine/session.py`) that changes the game: a request to
/// another player on someone's turn is a boundary (`rollback_reanchor_pending`), and then the
/// owner's `ConfirmResolutionStep` completes itself; an action request of the owner (that is not
/// just confirming) clears the mark. The snapshot and `can_rollback` belong to the session (`session.rs`).
fn manage_rollback(st: &mut State, player: Player, confirm_only: bool) {
    let Some(owner) = rollback_owner(st) else {
        return;
    };
    if st.ctx.truthy(Key::RollbackFrozen) {
        return;
    }
    if !matches!(player, Player::Hero(h) if st.hero_entity(h) == owner) {
        st.ctx.set(Key::RollbackReanchorPending, Val::Bool(true));
    } else if !confirm_only {
        st.ctx.remove(Key::RollbackReanchorPending);
    }
}

/// `_action_controller` (The Ultimate Trick, Hanu): if `player` resolves their own turn on the card
/// that an active CONTROL_NEXT_ACTION targets, returns the hero who controls it. It only changes who answers:
/// the options and legality were already computed relative to whoever acts. It holds for his whole turn
/// (nested actions of the card, requests outside a card), and only with him as the resolution's owner: a
/// forced action on him on another's turn (the defense that Whisper makes him move) he answers alone.
#[inline(never)]
fn action_controller(st: &State, player: Player) -> Option<u8> {
    let Player::Hero(h) = player else { return None };
    let actor = st.hero_entity(h);
    if st.current_actor != Some(actor) || st.resolution_owner != Some(h) {
        return None;
    }
    let card = st.heroes[h as usize].current?;
    st.active_effects
        .iter()
        .find(|e| {
            e.effect_type == EffectType::ControlNextAction
                && e.is_active
                && e.scope.origin == Some(actor)
                && e.controlled_card == Some(card)
        })
        .and_then(|e| st.hero_of(e.source))
}

/// `process_stack`: the request of whoever is controlled goes to whoever controls it, with the
/// controlled hero in `controlled_hero_id`.
#[inline(never)]
fn remap_to_controller(st: &mut State, player: Player) {
    let (Some(controller), Player::Hero(controlled)) = (action_controller(st, player), player)
    else {
        return;
    };
    let numbers = st.numbers();
    if let Some(request) = st.request.as_mut() {
        request.player = Player::Hero(controller);
        request.controlled = Some(controlled);
        if numbers {
            request
                .context
                .push(("controlled_hero_id", V::Hero(controlled).into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::board::Board;
    use crate::domain::state::{GameType, create_game};
    use crate::engine::phases::commit_card;

    /// `State::ask` always leaves the request, so no step can say "asked" with none open; the loop
    /// still checks, and a step that broke it would come back as an error instead of a panic.
    #[test]
    fn a_step_that_asked_without_a_request_is_an_engine_error() {
        let heroes = crate::data::heroes().unwrap();
        let board = Board::builtin("forgotten_island").unwrap();
        let (game, mut st) =
            create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Quick, 1).unwrap();
        assert_eq!(asked_player(&st), Err(EngineError::AskedWithoutRequest));
        for hero in 0..2 {
            let card = st.heroes[hero].hand[0];
            commit_card(&game, &mut st, hero as u8, card).unwrap();
        }
        process_stack(&game, &mut st);
        let asked = st.request.as_ref().unwrap().player;
        assert_eq!(asked_player(&st), Ok(asked));
    }
}
