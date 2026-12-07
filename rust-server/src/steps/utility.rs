//! Passos utilitários: contexto, contagem, checagem e controle de fluxo. Referência:
//! `goa2/engine/steps/utility.py`.

use crate::active::{self, EffectType};
use crate::context::{Key, Val};
use crate::data::Action;
use crate::engine::{Base, Choice, Frame, Player, ReqKind, Request, Sel, StepResult};
use crate::not_ported;
use crate::rules;
use crate::state::{EntityId, Game, State};
use crate::steps::Step;
use crate::wire::{Prompt, V};

/// `RecordHexStep` (`steps/utility.py`).
pub fn record_hex(unit_key: Key, output_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(t) = st.ctx.entity(unit_key).and_then(|u| st.pos[u as usize]) else {
        return StepResult::done();
    };
    st.ctx.set(output_key, Val::Hex(game.board.tile(t).hex));
    StepResult::done()
}

/// `CheckAdjacencyStep` (`steps/utility.py`) com a primeira unidade fixa.
pub fn check_adjacency(
    unit_a: EntityId,
    unit_b_key: Key,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let locs = st
        .ctx
        .entity(unit_b_key)
        .and_then(|b| Some((st.pos[unit_a as usize]?, st.pos[b as usize]?)));
    let adjacent = locs.is_some_and(|(a, b)| {
        let d = game.board.tile(a).hex.distance(game.board.tile(b).hex);
        if d == 1 && active::topology_active(st) {
            not_ported!("CheckAdjacencyStep com topologia");
        }
        d == 1
    });
    st.ctx.set(output_key, Val::Bool(adjacent));
    StepResult::done()
}

/// O `operator` do `CheckContextConditionStep` (só os usados por efeitos portados).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Comparison {
    /// `"=="`
    Eq,
    /// `">="`
    Ge,
}

/// `CheckContextConditionStep` (`steps/utility.py`): guarda `True` ou `None`.
pub fn check_context_condition(
    input_key: Key,
    operator: Comparison,
    threshold: i64,
    output_key: Key,
    st: &mut State,
) -> StepResult {
    // Número do Python (`bool` também é `int`); o resto conta como 0.
    let value = match st.ctx.get(input_key) {
        Some(Val::Int(n)) => *n,
        Some(Val::Bool(b)) => *b as i64,
        _ => 0,
    };
    let result = match operator {
        Comparison::Eq => value == threshold,
        Comparison::Ge => value >= threshold,
    };
    st.ctx
        .set(output_key, if result { Val::Bool(true) } else { Val::None });
    StepResult::done()
}

/// `MayRepeatNTimesStep`/`MayRepeatOnceStep` (`steps/utility.py`), perguntando sempre (`ask`).
#[derive(Clone, Debug)]
pub struct MayRepeat {
    pub steps_template: Vec<Frame>,
    /// O `prompt` do Python já com o fim que o passo acrescenta (" ({feitas}/{máximo} done)"):
    /// um `{}` para cada número.
    pub prompt: &'static str,
    pub max_repeats: u8,
    pub repeats_done: u8,
    pub lane_push_checked: bool,
}

impl MayRepeat {
    pub fn once(steps_template: Vec<Frame>) -> MayRepeat {
        MayRepeat {
            steps_template,
            prompt: "Repeat action? ({}/{} done)",
            max_repeats: 1,
            repeats_done: 0,
            lane_push_checked: false,
        }
    }

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        if self.repeats_done >= self.max_repeats {
            return StepResult::done();
        }
        let Some(actor) = st.current_actor else {
            return StepResult::done();
        };
        if !st.battle_zones.is_empty() && !self.lane_push_checked {
            self.lane_push_checked = true;
            return StepResult {
                unfinished: true,
                new_steps: vec![Step::CheckLanePush.into()],
                ..Default::default()
            };
        }
        // `can_repeat_action`.
        if st.ctx.truthy(Key::RepeatedAction) {
            return StepResult::done();
        }
        if active::has_type(st, EffectType::RepeatPrevention) {
            not_ported!("can_repeat_action com REPEAT_PREVENTION");
        }
        if let Some(sel) = base.pending.take() {
            if sel != Sel::Choice(Choice::Yes) {
                return StepResult::done();
            }
            self.repeats_done += 1;
            let new_steps = as_separate_action(game, st, self.steps_template.clone());
            if self.repeats_done < self.max_repeats {
                self.lane_push_checked = false;
                return StepResult {
                    unfinished: true,
                    new_steps,
                    ..Default::default()
                };
            }
            return StepResult::then(new_steps);
        }
        // Repetição cuja primeira escolha não tem o que escolher não é oferecida.
        let frame = Frame {
            base: base.clone(),
            step: Step::MayRepeatOnce(Box::new(self.clone())),
        };
        if st.probe_depth <= 1
            && !crate::probe::choice_does_something(game, st, &frame, Sel::Choice(Choice::Yes))
        {
            return StepResult::done();
        }
        let Some(h) = st.hero_of(actor) else {
            not_ported!("MayRepeatOnceStep de quem não é herói")
        };
        st.ask(Request::new(
            ReqKind::SelectOption,
            Player::Hero(h),
            Prompt::with(
                self.prompt,
                &[
                    V::Int(self.repeats_done as i32),
                    V::Int(self.max_repeats as i32),
                ],
            ),
            vec![Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)],
        ))
    }
}

/// `_as_separate_action` (`steps/utility.py`): cada repetição é uma ação, com as passivas de
/// ação em volta (regras ≥ `SHARED_ACTION_LIFECYCLE`).
fn as_separate_action(game: &Game, st: &State, steps: Vec<Frame>) -> Vec<Frame> {
    let act = match st.ctx.some(Key::CurrentActionType) {
        Some(Val::Action(a)) => Some(*a),
        _ => None,
    };
    let mut out = crate::steps::action_checks_before(act);
    let hero = st.actor_hero();
    let card = match (hero, st.ctx.some(Key::CurrentCardId)) {
        (Some(h), Some(Val::Card(c))) => {
            let hs = &st.heroes[h as usize];
            hs.current
                .into_iter()
                .chain(hs.played.iter().flatten().copied())
                .chain(hs.discard.iter().copied())
                .find(|x| x == c)
        }
        _ => None,
    };
    let (Some(act), Some(card), Some(h)) = (act, card, hero) else {
        out.extend(steps);
        return out;
    };
    let primary = rules::current_primary(game, st, card);
    let is_primary =
        primary == Some(act) || (primary == Some(Action::DefenseSkill) && act == Action::Skill);
    let val = if is_primary {
        crate::effects::compute_card_stats(game, st, st.hero_entity(h), card).primary_value
    } else {
        0
    };
    out.extend(steps);
    out.push(
        Step::SetContextFlag {
            key: Key::RepeatedAction,
            value: Val::Bool(true),
        }
        .into(),
    );
    let action = crate::steps::CardAction {
        hero: h,
        card,
        action: act,
        value: val,
        is_primary,
    };
    out.extend(crate::steps::action_checks_after(game, st, action));
    out.push(
        Step::SetContextFlag {
            key: Key::RepeatedAction,
            value: Val::None,
        }
        .into(),
    );
    out
}
