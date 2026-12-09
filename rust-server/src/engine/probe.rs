//! The rehearsal: does a choice do anything before stopping?
//!
//! Reference: `goa2/engine/probe.py`. The choice is tried on a copy of the game until the next
//! decision; it is only not offered if the action aborts (mandatory choice with no candidate) before
//! any decision and any event.

use crate::domain::state::{Game, State};
use crate::domain::wire::Events;
use crate::engine::{Frame, Request, Sel, StepResult};

const STEP_BUDGET: usize = 500;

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
    let mut result = trial.step.resolve(&mut trial.base, game, &mut trial_state);
    if result.unfinished && !result.asked && !result.abort {
        trial_state.stack.push(trial);
    }
    for _ in 0..STEP_BUDGET {
        if result.abort {
            return false;
        }
        if result.asked {
            return match (worth_asking, trial_state.request.as_ref()) {
                (Some(worth), Some(request)) => worth(request),
                _ => true,
            };
        }
        let new_steps = std::mem::take(&mut result.new_steps);
        trial_state.stack.extend(new_steps.into_iter().rev());
        if trial_state.stack.len() <= base {
            return true;
        }
        let mut current = trial_state.stack.pop().unwrap();
        if current.should_skip(&trial_state.ctx) {
            result = StepResult::done();
            continue;
        }
        trial_state.events.seen = false;
        result = current
            .step
            .resolve(&mut current.base, game, &mut trial_state);
        if trial_state.events.seen {
            return true;
        }
        if result.unfinished {
            trial_state.stack.push(current);
        }
    }
    true
}
