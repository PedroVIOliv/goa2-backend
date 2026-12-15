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

/// `OfferPassiveStep` (`steps/effects.py`).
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
    /// `active_effect_id`: the effect that grants the passive (an override's `granted_passive_effect_id`),
    /// when it is not the card's own.
    pub provider: Option<u16>,
}

/// The provider of a passive an override granted: the live effect of the hero, for `card`, that grants one.
fn provider_of(
    st: &State,
    h: u8,
    card: crate::domain::state::CardId,
    id: u16,
) -> Option<&crate::engine::active::ActiveEffect> {
    let me = st.hero_entity(h);
    st.active_effects.iter().find(|e| {
        e.id == id
            && e.is_active
            && e.source == me
            && e.source_card == Some(card)
            && e.granted_passive().is_some()
    })
}

impl OfferPassive {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let OfferPassive {
            card,
            trigger,
            is_optional,
            config,
            hero,
            provider,
        } = *self;
        let Some(h) = hero.or_else(|| st.actor_hero()) else {
            return StepResult::done();
        };
        // The card and the effect that has the passive: the card's own (a played card or the ultimate; a
        // face-down card has no effect, `current_effect_id`) or the one a provider effect grants.
        let (c, info, granted): (_, _, Option<String>) = match provider {
            None => {
                let Some(c) = passive_card(game, st, h, card) else {
                    return StepResult::done();
                };
                let Some(info) = game.effect(c).filter(|_| !st.cards[c as usize].facedown) else {
                    return StepResult::done();
                };
                (c, info, None)
            }
            Some(id) => {
                let Some(granted) = provider_of(st, h, card, id).and_then(|e| e.granted_passive())
                else {
                    return StepResult::done();
                };
                let Some(info) = effects::granted_info(granted) else {
                    return StepResult::done();
                };
                (card, info, Some(granted.to_string()))
            }
        };
        let execute = |st: &State| {
            let steps = match &granted {
                None => effects::get_passive_steps(game, st, h, c, trigger),
                Some(id) => effects::get_passive_steps_of(game, st, h, c, id, trigger),
            };
            if steps.is_empty() {
                return StepResult::done();
            }
            let mut steps = steps;
            steps.push(Step::MarkPassiveUsed { card, provider }.into());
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

/// `MarkPassiveUsedStep`: one more use this turn, on the provider effect or on the card.
pub fn mark_passive_used(
    card: crate::domain::state::CardId,
    provider: Option<u16>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    if let Some(id) = provider {
        if let Some(e) = st
            .active_effects
            .iter_mut()
            .find(|e| e.id == id && e.source_card == Some(card))
        {
            let x = e.extra_mut();
            x.passive_uses = x.passive_uses.saturating_add(1);
        }
    } else if let Some(c) = st
        .actor_hero()
        .and_then(|h| passive_card(game, st, h, card))
    {
        st.cards[c as usize].passive_uses_this_turn += 1;
    }
    StepResult::done()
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
                    provider: None,
                })
                .into(),
            );
        }
    }
    // 3. A passive an active effect grants its creator (`granted_passive_effect_id`): only an override
    // builds such an effect, and `passive_grants` says whether one is in play.
    if st.passive_grants {
        provider_offers(trigger, hero, h, game, st, &mut offers);
    }
    StepResult::then(offers)
}

/// The third source of `CheckPassiveAbilitiesStep`: the active effects of the hero that grant a passive.
/// A card already scanned (played and face-up, or the ultimate) wins, and so does the first effect of a
/// card that more than one grants through.
fn provider_offers(
    trigger: Trigger,
    hero: Option<u8>,
    h: u8,
    game: &Game,
    st: &State,
    offers: &mut Vec<Frame>,
) {
    let me = st.hero_entity(h);
    let scanned = |c: crate::domain::state::CardId| {
        let played = st.heroes[h as usize]
            .played
            .iter()
            .flatten()
            .any(|p| *p == c)
            && st.cards[c as usize].state == CardState::Resolved
            && !st.cards[c as usize].facedown;
        let ultimate =
            st.heroes[h as usize].level >= 8 && game.heroes[h as usize].ultimate == Some(c);
        played || ultimate
    };
    let mut seen: Vec<crate::domain::state::CardId> = Vec::new();
    for e in &st.active_effects {
        let (Some(granted), Some(c)) = (e.granted_passive(), e.source_card) else {
            continue;
        };
        if e.source != me || !e.is_active || scanned(c) || seen.contains(&c) {
            continue;
        }
        seen.push(c);
        let Some(info) = effects::granted_info(granted) else {
            continue;
        };
        for (i, config) in info.passives.iter().enumerate() {
            if config.trigger != trigger {
                continue;
            }
            if config.uses_per_turn > 0 && e.passive_uses() >= i32::from(config.uses_per_turn) {
                continue;
            }
            if info.should_offer_passive
                && !effects::should_offer_passive_of(game, st, h, c, granted, trigger)
            {
                continue;
            }
            offers.push(
                Step::OfferPassive(OfferPassive {
                    card: c,
                    trigger,
                    is_optional: config.is_optional,
                    config: i as u8,
                    hero,
                    provider: Some(e.id),
                })
                .into(),
            );
        }
    }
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
    // A bot's answer, not a hidden option: a human seat with the narrowing keeps its NO.
    let narrowed = crate::engine::probe::bot_only(game, st, h);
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
