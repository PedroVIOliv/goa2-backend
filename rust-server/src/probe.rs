//! O ensaio: uma escolha faz alguma coisa antes de parar?
//!
//! Referência: `goa2/engine/probe.py`. A escolha é tentada numa cópia do jogo até a próxima
//! decisão; só não é oferecida se a ação abortar (escolha obrigatória sem candidato) antes
//! de qualquer decisão e de qualquer evento.

use crate::engine::{Frame, Sel, StepResult};
use crate::state::{Game, State};

const STEP_BUDGET: usize = 500;

/// `choice_does_something` (sem `worth_asking` e sem `floor`).
pub fn choice_does_something(game: &Game, st: &State, frame: &Frame, selection: Sel) -> bool {
    let mut trial_state = st.clone();
    trial_state.probe_depth += 1;
    let mut trial = frame.clone();
    trial.base.pending = Some(selection);
    let base = trial_state.stack.len();
    let mut result = trial.step.resolve(&mut trial.base, game, &mut trial_state);
    if result.unfinished && result.request.is_none() && !result.abort {
        trial_state.stack.push(trial);
    }
    for _ in 0..STEP_BUDGET {
        if result.abort {
            return false;
        }
        if result.request.is_some() {
            return true;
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
        result = current.step.resolve(&mut current.base, game, &mut trial_state);
        if result.event {
            return true;
        }
        if result.unfinished {
            trial_state.stack.push(current);
        }
    }
    true
}
