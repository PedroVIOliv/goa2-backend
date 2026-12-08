//! O ensaio: uma escolha faz alguma coisa antes de parar?
//!
//! Referência: `goa2/engine/probe.py`. A escolha é tentada numa cópia do jogo até a próxima
//! decisão; só não é oferecida se a ação abortar (escolha obrigatória sem candidato) antes
//! de qualquer decisão e de qualquer evento.

use crate::domain::state::{Game, State};
use crate::domain::wire::Events;
use crate::engine::{Frame, Request, Sel, StepResult};

const STEP_BUDGET: usize = 500;

/// `choice_does_something` (sem `worth_asking` e sem `floor`).
pub fn choice_does_something(game: &Game, st: &State, frame: &Frame, selection: Sel) -> bool {
    choice_does_something_from(game, st, frame, selection, None)
}

/// `choice_does_something` com `floor`: `Some(0)` roda também os passos que já esperam na
/// pilha (um "escolha um" cujos modos vêm depois dele).
pub fn choice_does_something_from(
    game: &Game,
    st: &State,
    frame: &Frame,
    selection: Sel,
    floor: Option<usize>,
) -> bool {
    choice_does_something_asking(game, st, frame, selection, floor, None)
}

/// `choice_does_something` com `worth_asking`: decide se a próxima decisão conta; uma que ele
/// rejeita conta como nada a escolher (o Gydion não lança um feitiço só para segurar ou limpar).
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
    // Na cópia ninguém coleta eventos: basta saber se saiu algum.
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
