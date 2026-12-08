//! Passivas de carta. Referência: `goa2/engine/steps/effects.py` (`OfferPassiveStep`,
//! `MarkPassiveUsedStep`). O arquivo não se chama `effects` porque esse nome já é das cartas
//! (`crate::effects`).

use crate::data::Trigger;
use crate::domain::state::{Game, State};
use crate::domain::wire::{Prompt, V};
use crate::engine::steps::Step;
use crate::engine::{Base, Choice, Player, ReqKind, Request, Sel, StepResult};

/// A carta da passiva: jogada pelo herói ou a ultimate dele (`OfferPassiveStep`,
/// `MarkPassiveUsedStep`).
pub fn passive_card(
    game: &Game,
    st: &State,
    h: u8,
    card: crate::domain::state::CardId,
) -> Option<crate::domain::state::CardId> {
    let played = st.heroes[h as usize]
        .played
        .iter()
        .flatten()
        .copied()
        .find(|c| *c == card);
    played.or_else(|| game.heroes[h as usize].ultimate.filter(|u| *u == card))
}

/// `OfferPassiveStep` (`steps/effects.py`), sem passiva concedida por efeito ativo.
#[derive(Copy, Clone, Debug)]
pub struct OfferPassive {
    pub card: crate::domain::state::CardId,
    pub trigger: Trigger,
    pub is_optional: bool,
    /// Qual `PassiveConfig` do efeito da carta (o índice em `EffectInfo::passives`): é dele
    /// que sai o texto do pedido. O texto pronto aqui faria todo `Step` crescer.
    pub config: u8,
    /// O `hero_id` dado ao `CheckPassiveAbilitiesStep` (senão, quem age).
    pub hero: Option<u8>,
}

impl OfferPassive {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let OfferPassive {
            card,
            trigger,
            is_optional,
            config,
            hero,
        } = *self;
        let Some(h) = hero.or_else(|| st.actor_hero()) else {
            return StepResult::done();
        };
        let Some(c) = passive_card(game, st, h, card) else {
            return StepResult::done();
        };
        // `current_effect_id`: carta virada não tem efeito.
        let Some(info) = game.effect(c).filter(|_| !st.cards[c as usize].facedown) else {
            return StepResult::done();
        };
        let execute = |st: &State| {
            let steps = crate::effects::get_passive_steps(game, st, h, c, trigger);
            if steps.is_empty() {
                return StepResult::done();
            }
            let mut steps = steps;
            steps.push(Step::MarkPassiveUsed { card }.into());
            StepResult::then(steps)
        };
        if !is_optional {
            return execute(st);
        }
        if let Some(sel) = base.pending.take() {
            return if sel == Sel::Choice(Choice::Yes) {
                execute(st)
            } else {
                StepResult::done()
            };
        }
        // `config.prompt or f"Use {card.name} passive ability?"`.
        let prompt = match info.passives.get(config as usize) {
            Some(config) if !config.prompt.is_empty() => Prompt::new(&config.prompt),
            _ => Prompt::with("Use {} passive ability?", &[V::CardName(c)]),
        };
        st.ask(
            Request::new(
                ReqKind::ConfirmPassive,
                Player::Hero(h),
                prompt,
                vec![Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)],
            )
            .live(st, |r| {
                r.context("card_id", V::Card(card))
                    .context("card_name", V::CardName(c))
            }),
        )
    }
}
