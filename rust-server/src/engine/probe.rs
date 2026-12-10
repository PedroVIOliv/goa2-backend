//! The rehearsal: does a choice do anything before stopping?
//!
//! Reference: `goa2/engine/probe.py` of the fork. Production has no rehearsal: it offers every option
//! and asks every question. The rehearsal here is the **bot-only offer filter** (`Game::offer_filter`,
//! per seat, off by default): for a seat with the filter on, a choice is tried on a copy of the game
//! until the next decision, and it is only not offered if the action aborts (mandatory choice with no
//! candidate) before any decision and any event. A seat without the filter never reaches this code.
//!
//! A choice that opens with an optional card choice (a cost: "you may discard a card; if you do, target
//! a unit in range") is tried both ways: it is not offered when skipping the cost does nothing and paying
//! it ends in an action with nothing to target (Brogan's Throwing Axe with no enemy in range).

use crate::domain::state::{Game, State};
use crate::domain::wire::Events;
use crate::engine::{Choice, Frame, ReqKind, Request, Sel, StepResult};

const STEP_BUDGET: usize = 500;

/// Does the offer filter apply to a question that `hero` is asked now? Whoever asks a question calls this
/// before spending anything on a rehearsal: with the filter off the answer is a bit test and a
/// comparison. Inside a rehearsal (`probe_depth > 0`) it is always yes: a rehearsal only starts for a seat
/// with the filter on, and what it runs through is the same action.
#[inline]
pub fn narrows(game: &Game, st: &State, hero: u8) -> bool {
    st.probe_depth > 0 || game.offer_filtered(hero)
}

/// What a step resolved on its own, on a copy, left behind: the state after it (the context, the
/// open request, if it asked for one) and the result.
pub struct Resolved {
    pub state: State,
    pub result: StepResult,
}

impl Resolved {
    /// The options the step offered, if it asked for a decision (Python's `input_request.options`);
    /// empty if it did not ask.
    pub fn offered(&self) -> &[Sel] {
        match (&self.state.request, self.result.asked) {
            (Some(request), true) => &request.options,
            _ => &[],
        }
    }
}

/// Resolves `frame` on its own, on the spot, on a copy of `st`: without the stack, without the steps it
/// would push, without events, and without counting as a rehearsal (`probe_depth` stays as it is: the step sees the
/// game as the player would see it, not "inside a try"). It is Python's `step.resolve(state, ctx)`
/// on a copy of the step and the game; the context the step reads and writes is `st`'s `ctx`.
/// Whoever wants to follow the context after it takes it from `resolved.state.ctx`.
pub fn resolve_alone(game: &Game, st: &State, frame: &Frame) -> Resolved {
    let mut state = st.clone();
    state.events = Events::default();
    state.request = None;
    let mut base = frame.base.clone();
    let mut step = frame.step.clone();
    let result = step.resolve(&mut base, game, &mut state);
    Resolved { state, result }
}

/// `choice_does_something` (without `worth_asking` and without `floor`).
pub fn choice_does_something(game: &Game, st: &State, frame: &Frame, selection: Sel) -> bool {
    choice_does_something_from(game, st, frame, selection, None)
}

/// `choice_does_something` with `floor`: `Some(0)` also runs the steps already waiting on the
/// stack (a "choose one" whose modes come after it).
pub fn choice_does_something_from(
    game: &Game,
    st: &State,
    frame: &Frame,
    selection: Sel,
    floor: Option<usize>,
) -> bool {
    choice_does_something_asking(game, st, frame, selection, floor, None)
}

/// How a rehearsal ended.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum End {
    /// The action stopped for want of a candidate, before anything that counts.
    Aborted,
    /// A decision to make (that counts).
    Asked,
    /// Something happened (an event).
    Event,
    /// The steps ran out, or the budget did, with no decision and no event: nothing stopped it.
    Ran,
}

/// What the rehearsal watches for: `worth` decides whether the next decision counts; `events` is whether
/// an event ends the rehearsal as "it does something"; `cost` is whether an optional card choice is tried
/// both ways (off inside the second try).
#[derive(Copy, Clone)]
struct Watch {
    worth: Option<fn(&Request) -> bool>,
    events: bool,
    cost: bool,
}

/// `choice_does_something` with `worth_asking`: decides whether the next decision counts; one that it
/// rejects counts as nothing to choose (Gydion does not cast a spell just to hold or clear).
pub fn choice_does_something_asking(
    game: &Game,
    st: &State,
    frame: &Frame,
    selection: Sel,
    floor: Option<usize>,
    worth_asking: Option<fn(&Request) -> bool>,
) -> bool {
    let mut trial_state = st.clone();
    trial_state.probe_depth += 1;
    // On the copy nobody collects events: it is enough to know whether any came out.
    trial_state.events = Events::default();
    let mut trial = frame.clone();
    trial.base.pending = Some(selection);
    let base = floor.unwrap_or(trial_state.stack.len());
    let watch = Watch {
        worth: worth_asking,
        events: true,
        cost: true,
    };
    rehearse(game, trial_state, trial, base, watch) != End::Aborted
}

/// Resolves `frame` (a question narrowed to its only option is answered on the spot, see
/// `crate::engine::resolve_frame`) and follows the steps it leaves until the first decision.
fn rehearse(game: &Game, mut state: State, mut frame: Frame, base: usize, watch: Watch) -> End {
    let mut result = crate::engine::resolve_frame(&mut frame, game, &mut state);
    let mut asking = None;
    if result.asked {
        asking = Some(frame);
    } else if result.unfinished && !result.abort {
        state.stack.push(frame);
    }
    for _ in 0..STEP_BUDGET {
        if result.abort {
            return End::Aborted;
        }
        if result.asked {
            let Some(frame) = asking.take() else {
                return End::Asked;
            };
            return decision(game, &state, frame, base, watch);
        }
        let new_steps = std::mem::take(&mut result.new_steps);
        state.stack.extend(new_steps.into_iter().rev());
        if state.stack.len() <= base {
            return End::Ran;
        }
        let mut current = state.stack.pop().unwrap();
        if current.should_skip(&state.ctx) {
            result = StepResult::done();
            continue;
        }
        state.events.seen = false;
        result = crate::engine::resolve_frame(&mut current, game, &mut state);
        if watch.events && state.events.seen {
            return End::Event;
        }
        if result.asked {
            asking = Some(current);
        } else if result.unfinished {
            state.stack.push(current);
        }
    }
    End::Ran
}

/// The rehearsal reached a decision. It counts, unless the decision is not worth asking or it is an
/// optional card choice whose both ways lead nowhere.
fn decision(game: &Game, state: &State, frame: Frame, base: usize, watch: Watch) -> End {
    let Some(request) = state.request.as_ref() else {
        return End::Asked;
    };
    if watch.worth.is_some_and(|worth| !worth(request)) {
        return End::Aborted;
    }
    if !(watch.cost && request.can_skip && request.kind == ReqKind::SelectCard) {
        return End::Asked;
    }
    let (Some(&first), Some(&last)) = (request.options.first(), request.options.last()) else {
        return End::Asked;
    };
    let answer = |selection: Sel, events: bool| {
        let mut state = state.clone();
        state.request = None;
        let mut frame = frame.clone();
        frame.base.pending = Some(selection);
        let watch = Watch {
            events,
            cost: false,
            ..watch
        };
        rehearse(game, state, frame, base, watch)
    };
    // Skipping the cost already does something: the choice is worth offering.
    if matches!(
        answer(Sel::Choice(Choice::Skip), true),
        End::Asked | End::Event
    ) {
        return End::Asked;
    }
    // Paying it: the cost itself is an event, so only what comes after counts. Two cards are tried
    // (the first and the last), because what follows may depend on which one was chosen.
    let paid = |selection| answer(selection, false) != End::Aborted;
    if paid(first) || (last != first && paid(last)) {
        End::Asked
    } else {
        End::Aborted
    }
}
