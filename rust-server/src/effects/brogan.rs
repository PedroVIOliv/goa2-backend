//! Efeitos de Brogan. Referência: `goa2/scripts/brogan_effects.py`.

use super::CardStats;
use crate::active::{ActiveEffect, AffectsFilter, DisplacementType, DurationType, EffectScope, EffectType, Shape, create_effect_step};
use crate::data::Color;
use crate::engine::{Base, Frame};
use crate::state::{CardId, Game, State};
use crate::steps::{CardContainer, SelectStep, Step};

/// `ShieldEffect`/`FortifyEffect`: MINION_PROTECTION nesta rodada para os lacaios aliados no raio.
fn minion_protection(st: &State, hero: u8, card: CardId, range: i32, colors: Vec<Color>) -> Frame {
    let scope = EffectScope { shape: Shape::Radius, range, origin: Some(st.hero_entity(hero)), affects: AffectsFilter::FriendlyUnits };
    let effect = ActiveEffect {
        allowed_discard_colors: colors,
        is_active: true,
        ..ActiveEffect::new(EffectType::MinionProtection, scope, DurationType::ThisRound)
    };
    create_effect_step(card, effect)
}

/// `BulwarkEffect`: PLACEMENT_PREVENTION contra heróis inimigos, com este `affects`.
fn bulwark_effect(st: &State, hero: u8, card: CardId, range: i32, affects: AffectsFilter) -> Frame {
    let scope = EffectScope { shape: Shape::Radius, range, origin: Some(st.hero_entity(hero)), affects };
    let effect = ActiveEffect {
        displacement_blocks: vec![DisplacementType::Move, DisplacementType::Push, DisplacementType::Swap, DisplacementType::Place],
        ..ActiveEffect::new(EffectType::PlacementPrevention, scope, DurationType::ThisTurn)
    };
    create_effect_step(card, effect)
}

pub fn build_steps(id: &str, _game: &Game, st: &State, hero: u8, card: CardId, stats: CardStats) -> Option<Vec<Frame>> {
    // `stats.radius or N` do Python: zero também cai no padrão.
    let radius_or = |n: i32| stats.radius.filter(|r| *r != 0).unwrap_or(n);
    match id {
        // `BolsterEffect` herda de `ShieldEffect`.
        "shield" | "bolster" => Some(vec![minion_protection(st, hero, card, radius_or(1), vec![Color::Silver])]),
        "fortify" => Some(vec![minion_protection(st, hero, card, radius_or(2), vec![Color::Gold, Color::Silver])]),
        "bulwark" => Some(vec![
            Frame {
                base: Base { optional: true, ..Default::default() },
                step: Step::Select(Box::new(SelectStep::card("retrieved_card", CardContainer::Discard))),
            },
            Frame { base: Base { active_if: Some("retrieved_card"), ..Default::default() }, step: Step::RetrieveCard { card_key: "retrieved_card" } },
            bulwark_effect(st, hero, card, radius_or(0), AffectsFilter::FriendlyUnits),
            bulwark_effect(st, hero, card, radius_or(0), AffectsFilter::SelfOnly),
        ]),
        _ => None,
    }
}

pub fn build_defense_steps(id: &str, _game: &Game, _st: &State, _hero: u8, _card: CardId) -> Option<Vec<Frame>> {
    match id {
        _ => None,
    }
}
