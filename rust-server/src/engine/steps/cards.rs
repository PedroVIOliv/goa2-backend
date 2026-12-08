//! Passos de carta: descarte forçado, moedas, limpar. Referência:
//! `goa2/engine/steps/cards.py`.

use crate::data::{Action, CardState, Stat};
use crate::domain::state::{CardId, EntityKind, Game, State};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::engine::active::{self, EffectType};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Filter, UnitKind};
use crate::engine::rules;
use crate::engine::steps::movement::MoveSequence;
use crate::engine::steps::selection::MultiSelect;
use crate::engine::steps::utility::ForEach;
use crate::engine::steps::{CardContainer, SelectStep, Step, TargetType};
use crate::engine::{
    Base, CardRef, Frame, HeroRef, OptionInfo, Player, ReqKind, Request, Sel, StepResult, UnitRef,
};
use crate::not_ported;

fn card_select(prompt: Prompt, output_key: Key) -> SelectStep {
    SelectStep::card(prompt, output_key, CardContainer::Hand)
}

/// `CountCardsStep` (`steps/cards.py`): quantas cartas o herói tem no lugar pedido. Quem não é
/// herói conta 0.
pub fn count_cards(
    hero: UnitRef,
    card_container: CardContainer,
    output_key: Key,
    st: &mut State,
) -> StepResult {
    let count = hero.resolve(st).and_then(|e| st.hero_of(e)).map_or(0, |h| {
        let hero = &st.heroes[h as usize];
        match card_container {
            CardContainer::Hand => hero.hand.len(),
            CardContainer::Discard => hero.discard.len(),
            CardContainer::Played => hero.played.iter().flatten().count(),
            CardContainer::Deck => not_ported!("CountCardsStep do baralho"),
        }
    });
    st.ctx.set(output_key, Val::Int(count as i64));
    StepResult::done()
}

/// `ForceDiscardStep` (`steps/cards.py`) sem `card_is_basic` nem `immunity_source_id`.
pub fn force_discard(victim_key: Key, st: &mut State) -> StepResult {
    let Some(victim) = st.ctx.entity(victim_key).and_then(|e| st.hero_of(e)) else {
        return StepResult::done();
    };
    if st.heroes[victim as usize].hand.is_empty() {
        return StepResult::done();
    }
    if active::has_type(st, EffectType::DiscardShield) {
        not_ported!("ForceDiscardStep com cartas-escudo (DISCARD_SHIELD)");
    }
    let prompt = Prompt::with("{}, select a card to discard.", &[V::Hero(victim)]);
    let select = SelectStep {
        context_hero: Some(HeroRef::Id(victim)),
        override_player: Some(HeroRef::Id(victim)),
        ..card_select(prompt, Key::CardToDiscard)
    };
    StepResult::then(vec![
        Step::Select(Box::new(select)).into(),
        Step::DiscardCard {
            card: CardRef::Key(Key::CardToDiscard),
            hero: HeroRef::Id(victim),
        }
        .into(),
    ])
}

/// `ForceDiscardOrDefeatStep` (`steps/cards.py`) sem `killer_id` nem `immunity_source_id`.
pub fn force_discard_or_defeat(victim_key: Key, st: &mut State) -> StepResult {
    let Some(victim_e) = st.ctx.entity(victim_key) else {
        return StepResult::done();
    };
    let Some(victim) = st.hero_of(victim_e) else {
        return StepResult::done();
    };
    if st.pos[victim_e as usize].is_none() {
        return StepResult::done();
    }
    if st.heroes[victim as usize].hand.is_empty() {
        return StepResult::then(vec![Step::defeat(victim_e, st.current_actor).into()]);
    }
    let prompt = Prompt::with(
        "{}, select a card to discard (or be Defeated).",
        &[V::Unit(victim_e)],
    );
    let select = SelectStep {
        context_hero: Some(HeroRef::Key(victim_key)),
        override_player: Some(HeroRef::Key(victim_key)),
        ..card_select(prompt, Key::CardToDiscard)
    };
    StepResult::then(vec![
        Step::Select(Box::new(select)).into(),
        Step::DiscardCard {
            card: CardRef::Key(Key::CardToDiscard),
            hero: HeroRef::Key(victim_key),
        }
        .into(),
    ])
}

/// `GainCoinsStep` (`steps/cards.py`) com valor fixo.
pub fn gain_coins(hero_key: Key, amount: u8, st: &mut State) -> StepResult {
    let Some(h) = st.ctx.entity(hero_key).and_then(|e| st.hero_of(e)) else {
        return StepResult::done();
    };
    let gold = &mut st.heroes[h as usize].gold;
    *gold = gold.saturating_add(u16::from(amount));
    let actor = st.hero_entity(h);
    st.emit(|| {
        GameEvent::new(EventType::GoldGained)
            .actor(actor)
            .meta("amount", amount as i32)
            .meta("reason", "effect")
    });
    StepResult::done()
}

/// `_clear_steps` (`steps/cards.py`): `MultiSelectStep` das fichas a até 1 casa e
/// `ForEachStep` de `RemoveTokenStep`.
pub fn clear(hero: u8, game: &Game, st: &mut State) -> StepResult {
    if !st.has_board_presence(hero) {
        return StepResult::done();
    }
    let Some(o) = st.current_actor.and_then(|a| st.pos[a as usize]) else {
        not_ported!("limpar sem quem age no tabuleiro")
    };
    let near_token = st.entities.iter().zip(&st.pos).any(|(e, p)| {
        matches!(e.kind, EntityKind::Token(_))
            && p.is_some_and(|p| game.board.tile(p).hex.distance(game.board.tile(o).hex) <= 1)
    });
    // Sem ficha ao lado, os dois passos só gravam a lista vazia: o atalho poupa empilhá-los.
    if !near_token {
        st.ctx.set(Key::ClearTargets, Val::List(Vec::new()));
        return StepResult::done();
    }
    let remove = Step::RemoveToken {
        token: UnitRef::Key(Key::TargetId),
    };
    StepResult::then(vec![
        clear_select().into(),
        ForEach::new(Key::ClearTargets, Key::TargetId, vec![remove.into()]).into(),
    ])
}

/// `_clear_selection` (`steps/cards.py`).
fn clear_select() -> MultiSelect {
    MultiSelect {
        target: TargetType::UnitOrToken,
        ..MultiSelect::units(
            "Select tokens to clear. ({}/{})",
            Key::ClearTargets,
            6,
            vec![
                Filter::UnitType(UnitKind::Token),
                Filter::within(1),
                Filter::Immunity,
            ],
        )
    }
}

/// `PerformPrimaryActionStep` (`steps/cards.py`): a ação primária de outra carta do herói, como
/// ação aninhada. A carta vale para mira, imunidade e efeitos até o `RestoreActionContext`.
pub fn perform_primary_action(
    card_key: Key,
    hero: Option<u8>,
    exclude_target_key: Option<Key>,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(&Val::Card(card)) = st.ctx.some(card_key) else {
        return StepResult::done();
    };
    let Some(h) = hero.or_else(|| st.actor_hero()) else {
        return StepResult::done();
    };
    let gh = &game.heroes[h as usize];
    let on_hero = (gh.deck.contains(&card) || gh.spells.contains(&card))
        && !matches!(
            st.cards[card as usize].state,
            CardState::Item | CardState::Passive | CardState::Retired
        );
    // Virada para baixo, a carta não tem efeito (`current_effect_id`) nem ação primária.
    let primary = rules::current_primary(game, st, card);
    let (Some(primary), true, Some(_)) = (primary, on_hero, game.effect(card)) else {
        return StepResult::done();
    };
    let action = if primary == Action::DefenseSkill {
        Action::Skill
    } else {
        primary
    };
    let unit = st.hero_entity(h);
    if !rules::can_perform_action(game, st, unit, action, Some(card)) {
        return StepResult::done();
    }
    if let Some(replacement) = replacement_action(game, st, h, card, action) {
        match base.pending.take() {
            Some(Sel::Action(a)) if a == replacement => {
                st.ctx.push_action_context(replacement, card, unit);
                let step = match replacement {
                    Action::FastTravel => Step::FastTravelSequence { unit: h, card },
                    _ => Step::Clear { hero: h },
                };
                return StepResult::then(vec![step.into(), restore_action_context()]);
            }
            Some(Sel::Action(a)) if a == action => {}
            _ => {
                let mut options = vec![action, replacement];
                if action == Action::Attack && st.probe_depth == 0 {
                    // Regra: sem ataque sem alvo para escolher (`goa2.engine.probe`).
                    let frame = Frame {
                        base: base.clone(),
                        step: Step::PerformPrimaryAction {
                            card_key,
                            hero,
                            exclude_target_key,
                        },
                    };
                    if !crate::engine::probe::choice_does_something(
                        game,
                        st,
                        &frame,
                        Sel::Action(action),
                    ) {
                        options.remove(0);
                    }
                }
                let info = |a: Action| {
                    let text = if a == action {
                        "Primary: {}"
                    } else {
                        "Replacement: {}"
                    };
                    OptionInfo::new(Prompt::with(text, &[V::Action(a)])).meta("type", a)
                };
                let req = Request::new(
                    ReqKind::ChooseAction,
                    Player::Hero(h),
                    Prompt::with("Choose an action to perform on {}", &[V::CardName(card)]),
                    options.iter().map(|a| Sel::Action(*a)).collect(),
                )
                .live(st, |r| r.info(options.iter().map(|a| info(*a))));
                return st.ask(req);
            }
        }
    }
    st.ctx.push_action_context(action, card, unit);
    // Os valores saem depois de trocar o contexto: a carta das auras é a aninhada, como o
    // `performing_card=card` do Python.
    let mut steps = crate::effects::get_steps(game, st, h, card);
    if let Some(key) = exclude_target_key {
        inject_exclusion(&mut steps, key);
    }
    steps.push(restore_action_context());
    StepResult::then(steps)
}

/// `ForceDefenseCardMovementStep` (`steps/movement.py`, regras ≥ `SHARED_ACTION_LIFECYCLE`).
pub fn force_defense_card_movement(defender_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(&Val::Card(card)) = st.ctx.some(Key::DefenseCardId) else {
        return StepResult::done();
    };
    let defender = [defender_key, Key::DefenderId]
        .into_iter()
        .find_map(|k| st.ctx.get(k).filter(|v| v.truthy()).and_then(Val::entity));
    let Some(h) = defender.and_then(|d| st.hero_of(d)) else {
        return StepResult::done();
    };
    let me = st.hero_entity(h);
    // A carta pode estar no descarte ou ainda jogada.
    let hs = &st.heroes[h as usize];
    if !hs.discard.contains(&card) && !hs.played.iter().flatten().any(|c| *c == card) {
        return StepResult::done();
    }
    // Quem defende "faz" a ação de movimento (se puder): o que proíbe movimento vale contra a
    // carta de defesa.
    if !rules::can_perform_action(game, st, me, Action::Movement, Some(card)) {
        return StepResult::done();
    }
    // Virada para baixo, a carta perdeu as ações (`current_*`).
    let primary = rules::current_primary(game, st, card) == Some(Action::Movement);
    let secondary = rules::current_secondary(game, st, card)
        .iter()
        .find(|(a, _)| *a == Action::Movement)
        .map(|&(_, v)| v as i32);
    if !primary && secondary.is_none() {
        return StepResult::done();
    }
    st.ctx.push_action_context(Action::Movement, card, me);
    let (value, mut action_steps) = if primary {
        let stats = crate::effects::compute_card_stats(game, st, me, card);
        let steps = if game.effect(card).is_some() {
            crate::effects::get_steps(game, st, h, card)
        } else {
            vec![MoveSequence::new(h, stats.primary_value, Key::TargetHex).into()]
        };
        (stats.primary_value, steps)
    } else {
        let base = secondary.unwrap_or(0);
        let value = rules::computed_stat(game, st, me, Stat::Movement, base);
        let step = MoveSequence {
            range_stat: true,
            ..MoveSequence::new(h, base, Key::TargetHex)
        };
        (value, vec![step.into()])
    };
    for f in &mut action_steps {
        if let Step::MoveSequence(m) = &mut f.step {
            if !primary {
                m.destination_key = Key::SjForcedDest;
            }
            m.force_straight_line = true;
            m.force_full_distance = true;
            f.base.optional = false;
        }
    }
    let action = crate::engine::steps::CardAction {
        hero: h,
        card,
        action: Action::Movement,
        value,
        is_primary: primary,
    };
    let lifecycle =
        crate::engine::steps::lifecycle_without_piece(game, st, action, action_steps, false);
    // O defensor age enquanto anda; o `RestoreActionContext` de outro herói segura o aborto
    // (a incapacidade dele não para o texto de quem atacou).
    let mut steps: Vec<Frame> = vec![
        Step::SetActor {
            actor: UnitRef::Id(me),
            save_key: Some(Key::SjSavedActor),
        }
        .into(),
    ];
    steps.extend(lifecycle);
    steps.push(
        Step::RestoreActionContext {
            other_hero_action: true,
        }
        .into(),
    );
    steps.push(
        Step::SetActor {
            actor: UnitRef::Key(Key::SjSavedActor),
            save_key: Some(Key::SjSavedActorUnused),
        }
        .into(),
    );
    StepResult::then(steps)
}

fn restore_action_context() -> Frame {
    Step::RestoreActionContext {
        other_hero_action: false,
    }
    .into()
}

/// `_replacement_action`: viagem rápida no lugar de movimento, limpar no lugar de ataque, só
/// quando fariam alguma coisa.
fn replacement_action(
    game: &Game,
    st: &State,
    h: u8,
    card: CardId,
    action: Action,
) -> Option<Action> {
    let replacement = match action {
        Action::Movement => Action::FastTravel,
        Action::Attack => Action::Clear,
        _ => return None,
    };
    if !rules::can_perform_action(game, st, st.hero_entity(h), replacement, Some(card)) {
        return None;
    }
    let available = match replacement {
        Action::FastTravel => rules::fast_travel_has_safe_zone(game, st, h),
        _ => st
            .current_actor
            .is_some_and(|a| !clear_select().candidates(game, st, a).is_empty()),
    };
    available.then_some(replacement)
}

/// `_inject_exclusion_filter`: tira das escolhas de unidade da ação aninhada o que está na chave.
fn inject_exclusion(steps: &mut [Frame], key: Key) {
    let exclusion = || Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![key],
    };
    for f in steps {
        match &mut f.step {
            Step::Select(s) if matches!(s.target, TargetType::Unit | TargetType::UnitOrToken) => {
                s.filters.push(exclusion())
            }
            Step::MultiSelect(m)
                if matches!(m.target, TargetType::Unit | TargetType::UnitOrToken) =>
            {
                m.filters.push(exclusion())
            }
            Step::AttackSequence(a) => a.target_filters.push(exclusion()),
            Step::MayRepeatOnce(m) => inject_exclusion(&mut m.steps_template, key),
            Step::ForEach(e) => inject_exclusion(&mut e.steps_template, key),
            Step::CreateEffect(c) => inject_exclusion(&mut c.effect.finishing_steps, key),
            Step::PerformPrimaryAction {
                exclude_target_key: inner @ None,
                ..
            } => *inner = Some(key),
            _ => {}
        }
    }
}
