//! Efeitos de Arien. Referência: `goa2/scripts/arien_effects.py`.

use super::CardStats;
use crate::active::{ActiveEffect, AffectsFilter, CreateEffectStep, DurationType, EffectScope, EffectType, Shape, create_effect_step};
use crate::data::{Action, Color};
use crate::engine::{Frame, Val};
use crate::state::{CardId, Game, State};
use crate::steps::Step;

/// `SlipperyGroundEffect`/`DelugeEffect`: inimigos no escopo não viajam rápido nem andam mais
/// de 1 casa com ação de movimento; depois Arien se move.
fn movement_zone(st: &State, hero: u8, card: CardId, shape: Shape, range: i32, stats: CardStats) -> Vec<Frame> {
    let scope = EffectScope { shape, range, origin: Some(st.hero_entity(hero)), affects: AffectsFilter::EnemyHeroes };
    let effect = ActiveEffect {
        max_value: Some(1),
        limit_actions_only: true,
        restrictions: vec![Action::FastTravel],
        ..ActiveEffect::new(EffectType::MovementZone, scope, DurationType::ThisTurn)
    };
    vec![
        create_effect_step(card, effect),
        Step::MoveSequence { unit: hero, range: stats.primary_value, range_stat: false, destination_key: "target_hex" }.into(),
    ]
}

/// `ExpertDuelistEffect`/`MasterDuelistEffect`: ignora o modificador dos lacaios e fica imune a
/// ataques de outros heróis inimigos (o atacante de agora fica de fora).
fn duelist(st: &State, hero: u8, card: CardId, duration: DurationType) -> Vec<Frame> {
    let scope = EffectScope { shape: Shape::Point, range: 0, origin: Some(st.hero_entity(hero)), affects: AffectsFilter::SelfOnly };
    let mut effect = ActiveEffect { is_active: true, ..ActiveEffect::new(EffectType::AttackImmunity, scope, duration) };
    effect.source_card = Some(card);
    vec![
        Step::SetContextFlag { key: "ignore_minion_defense", value: Val::Bool(true) }.into(),
        Step::CreateEffect(Box::new(CreateEffectStep { effect, except_attacker_key: Some("attacker_id") })).into(),
    ]
}

pub fn build_steps(id: &str, _game: &Game, st: &State, hero: u8, card: CardId, stats: CardStats) -> Option<Vec<Frame>> {
    // `stats.radius or 0`.
    let radius = stats.radius.unwrap_or(0);
    match id {
        "spell_break" => {
            let scope = EffectScope { shape: Shape::Radius, range: radius, origin: Some(st.hero_entity(hero)), affects: AffectsFilter::EnemyHeroes };
            let effect = ActiveEffect {
                restrictions: vec![Action::Skill],
                except_card_colors: vec![Color::Gold],
                ..ActiveEffect::new(EffectType::TargetPrevention, scope, DurationType::ThisTurn)
            };
            Some(vec![create_effect_step(card, effect)])
        }
        "slippery_ground" => Some(movement_zone(st, hero, card, Shape::Adjacent, 0, stats)),
        "deluge" => Some(movement_zone(st, hero, card, Shape::Radius, radius, stats)),
        _ => None,
    }
}

pub fn build_defense_steps(id: &str, _game: &Game, st: &State, hero: u8, card: CardId) -> Option<Vec<Frame>> {
    match id {
        "expert_duelist" => Some(duelist(st, hero, card, DurationType::ThisTurn)),
        "master_duelist" => Some(duelist(st, hero, card, DurationType::ThisRound)),
        _ => None,
    }
}
