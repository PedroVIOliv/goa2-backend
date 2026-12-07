//! Passos de carta: descarte forçado, moedas, limpar. Referência:
//! `goa2/engine/steps/cards.py`.

use crate::active::{self, EffectType};
use crate::context::{Key, Val};
use crate::engine::{CardRef, HeroRef, StepResult, UnitRef};
use crate::filters::{Filter, UnitKind};
use crate::not_ported;
use crate::state::{EntityKind, Game, State};
use crate::steps::selection::MultiSelect;
use crate::steps::utility::ForEach;
use crate::steps::{CardContainer, SelectStep, Step, TargetType};
use crate::wire::{EventType, GameEvent, Prompt, V};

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
    *gold = gold.saturating_add(amount);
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
    let select = MultiSelect {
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
    };
    let remove = Step::RemoveToken {
        token: UnitRef::Key(Key::TargetId),
    };
    StepResult::then(vec![
        select.into(),
        ForEach::new(Key::ClearTargets, Key::TargetId, vec![remove.into()]).into(),
    ])
}
