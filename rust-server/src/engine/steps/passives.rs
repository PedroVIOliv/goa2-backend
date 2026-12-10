//! Card passives. Reference: `goa2/engine/steps/effects.py` (`CheckPassiveAbilitiesStep`,
//! `OfferPassiveStep`, `MarkPassiveUsedStep`). The file is not called `effects` because that name
//! already belongs to the cards (`crate::effects`).

use crate::data::{CardState, Trigger};
use crate::domain::state::{Game, State};
use crate::domain::wire::{Prompt, V};
use crate::effects;
use crate::engine::steps::Step;
use crate::engine::{Base, Choice, Frame, Player, ReqKind, Request, Sel, StepResult};

/// The passive's card: played by the hero or his ultimate (`OfferPassiveStep`,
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

/// `OfferPassiveStep` (`steps/effects.py`), without a passive granted by an active effect.
#[derive(Copy, Clone, Debug)]
pub struct OfferPassive {
    pub card: crate::domain::state::CardId,
    pub trigger: Trigger,
    pub is_optional: bool,
    /// Which `PassiveConfig` of the card's effect (the index into `EffectInfo::passives`): the request's text
    /// comes from it. The text ready-made here would make every `Step` grow.
    pub config: u8,
    /// The `hero_id` given to `CheckPassiveAbilitiesStep` (otherwise, whoever acts).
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
        // `current_effect_id`: a face-down card has no effect.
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

/// `CheckPassiveAbilitiesStep` (`steps/effects.py`).
pub fn check_passive_abilities(
    trigger: Trigger,
    hero: Option<u8>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(h) = hero.or_else(|| st.actor_hero()) else {
        return StepResult::done();
    };
    let st: &State = st;
    let ultimate = (st.heroes[h as usize].level >= 8)
        .then(|| game.heroes[h as usize].ultimate)
        .flatten();
    let cards = st.heroes[h as usize]
        .played
        .iter()
        .flatten()
        .copied()
        .filter(|c| {
            st.cards[*c as usize].state == CardState::Resolved && !st.cards[*c as usize].facedown
        })
        .chain(ultimate);
    // 3. Passive granted by an active effect (`granted_passive_effect_id`): no ported effect grants one.
    let mut offers: Vec<Frame> = Vec::new();
    for c in cards {
        if st.cards[c as usize].facedown {
            continue;
        }
        let Some(info) = game.effect(c) else {
            continue;
        };
        for (i, config) in info.passives.iter().enumerate() {
            if config.trigger != trigger {
                continue;
            }
            if config.uses_per_turn > 0
                && st.cards[c as usize].passive_uses_this_turn as i8 >= config.uses_per_turn
            {
                continue;
            }
            if info.should_offer_passive && !effects::should_offer_passive(game, st, h, c, trigger)
            {
                continue;
            }
            offers.push(
                Step::OfferPassive(crate::engine::steps::passives::OfferPassive {
                    card: c,
                    trigger,
                    is_optional: config.is_optional,
                    config: i as u8,
                    hero,
                })
                .into(),
            );
        }
    }
    StepResult::then(offers)
}

/// `LaughStep` (`steps/effects.py`): whoever acts (with no actor, nothing) is asked "Laugh diabolically?" (a
/// `CONFIRM_PASSIVE`); on YES, `True` in `output_key`, the `HERO_LAUGHED` event and the `AFTER_LAUGH`
/// passive before everything that came after this step; on NO, nothing. A seat with the offer filter on
/// is offered YES only, and the question is forced (the fork laughed without asking).
pub fn laugh(
    output_key: crate::engine::context::Key,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(actor) = st.current_actor else {
        return StepResult::done();
    };
    if let Some(sel) = base.pending.take() {
        if sel != Sel::Choice(Choice::Yes) {
            return StepResult::done();
        }
        st.ctx
            .set(output_key, crate::engine::context::Val::Bool(true));
        st.emit(|| {
            crate::domain::wire::GameEvent::new(crate::domain::wire::EventType::HeroLaughed)
                .actor(actor)
        });
        return StepResult::then(vec![
            Step::CheckPassiveAbilities {
                trigger: Trigger::AfterLaugh,
                hero: None,
            }
            .into(),
        ]);
    }
    let Some(h) = st.hero_of(actor) else {
        return StepResult::done();
    };
    let narrowed = crate::engine::probe::narrows(game, st, h);
    let request = Request::new(
        ReqKind::ConfirmPassive,
        Player::Hero(h),
        Prompt::new("Laugh diabolically?"),
        if narrowed {
            vec![Sel::Choice(Choice::Yes)]
        } else {
            vec![Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)]
        },
    );
    st.ask(if narrowed { request.forced() } else { request })
}
