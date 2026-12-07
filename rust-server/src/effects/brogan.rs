//! Efeitos de Brogan. Referência: `goa2/scripts/brogan_effects.py`.

use super::{CardStats, active_if, attack, move_unit, optional, select, skip_if};
use crate::active::{
    ActiveEffect, AffectsFilter, DisplacementType, DurationType, EffectScope, EffectType, Shape,
    create_effect_step,
};
use crate::card_steps::Comparison;
use crate::combat::Relation;
use crate::data::{Action, Color};
use crate::engine::{Frame, Key};
use crate::filters::{Filter, UnitKind};
use crate::state::{CardId, EntityId, Game, State};
use crate::steps::{CardContainer, SelectStep, Step, TargetType};

fn enemy() -> Filter {
    Filter::Team {
        relation: Relation::Enemy,
    }
}

fn empty() -> Filter {
    Filter::Obstacle {
        is_obstacle: false,
        exclude: None,
        exclude_key: None,
    }
}

/// `ShieldEffect`/`FortifyEffect`: MINION_PROTECTION nesta rodada para os lacaios aliados no raio.
fn minion_protection(st: &State, hero: u8, card: CardId, range: i32, colors: Vec<Color>) -> Frame {
    let scope = EffectScope {
        shape: Shape::Radius,
        range,
        origin: Some(st.hero_entity(hero)),
        affects: AffectsFilter::FriendlyUnits,
    };
    let effect = ActiveEffect {
        allowed_discard_colors: colors,
        is_active: true,
        ..ActiveEffect::new(EffectType::MinionProtection, scope, DurationType::ThisRound)
    };
    create_effect_step(card, effect)
}

/// `BulwarkEffect`: PLACEMENT_PREVENTION contra heróis inimigos, com este `affects`.
fn bulwark_effect(st: &State, hero: u8, card: CardId, range: i32, affects: AffectsFilter) -> Frame {
    let scope = EffectScope {
        shape: Shape::Radius,
        range,
        origin: Some(st.hero_entity(hero)),
        affects,
    };
    let effect = ActiveEffect {
        displacement_blocks: vec![
            DisplacementType::Move,
            DisplacementType::Push,
            DisplacementType::Swap,
            DisplacementType::Place,
        ],
        ..ActiveEffect::new(
            EffectType::PlacementPrevention,
            scope,
            DurationType::ThisTurn,
        )
    };
    create_effect_step(card, effect)
}

/// Brutal Jab, Mighty Punch, Savage Kick: "Move até N. Empurre uma unidade inimiga ou ficha
/// adjacente até M casas."
fn move_then_push(me: EntityId, move_range: i32, push: i64) -> Vec<Frame> {
    vec![
        optional(select(SelectStep::hex(
            "selected_hex",
            vec![Filter::range(None, Some(move_range)), empty()],
        ))),
        optional(move_unit(Some(me), None, "selected_hex", move_range, false)),
        select(SelectStep::new(
            TargetType::UnitOrToken,
            "push_target_id",
            vec![
                Filter::range(None, Some(1)),
                Filter::Or(vec![enemy(), Filter::UnitType(UnitKind::Token)]),
            ],
        )),
        active_if(
            "push_target_id",
            select(SelectStep::number("push_distance", (0..=push).collect())),
        ),
        active_if(
            "push_target_id",
            Step::PushUnit {
                target_key: "push_target_id",
                distance_key: Some("push_distance"),
                distance: 1,
            },
        ),
    ]
}

/// Mad Dash, Bullrush, Furious Charge: "Antes do ataque: mova 2 a N casas em linha reta até
/// uma casa adjacente a uma unidade inimiga, e ataque essa unidade."
fn charge(me: EntityId, key: Key, max: i32, damage: i32) -> Vec<Frame> {
    vec![
        select(SelectStep::hex(
            key,
            vec![
                Filter::range(Some(2), Some(max)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::ChargeAnchor,
                empty(),
                Filter::StraightLinePath { origin: Some(me) },
            ],
        )),
        move_unit(Some(me), None, key, max, true),
        attack(damage, 1, None, false),
    ]
}

/// Shield Bash e Counterattack: herói inimigo adjacente que jogou carta de ataque neste turno.
fn attacker_select(key: Key) -> Frame {
    optional(select(SelectStep::unit(
        key,
        vec![
            Filter::UnitType(UnitKind::Hero),
            enemy(),
            Filter::range(None, Some(1)),
            Filter::PlayedCard {
                action: Action::Attack,
            },
        ],
    )))
}

fn condition(input_key: Key, operator: Comparison, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator,
        threshold,
        output_key,
    }
    .into()
}

/// Throwing Axe e Throwing Spear: o modo (1 adjacente, 2 à distância) e o ramo corpo a corpo.
fn throwing_mode(hero: u8, melee_key: Key, damage: i32) -> Vec<Frame> {
    vec![
        select(SelectStep::number("attack_choice", vec![1, 2])),
        condition("attack_choice", Comparison::Eq, 1, "chose_melee"),
        condition("attack_choice", Comparison::Eq, 2, "chose_ranged"),
        active_if(
            "chose_melee",
            select(SelectStep::unit(
                melee_key,
                vec![Filter::range(None, Some(1)), enemy()],
            )),
        ),
        active_if("chose_melee", attack(damage, 1, Some(melee_key), true)),
        active_if(
            "chose_ranged",
            optional(select(SelectStep::card(
                "discard_for_range",
                CardContainer::Hand,
            ))),
        ),
        active_if(
            "discard_for_range",
            Step::DiscardCardKey {
                card_key: "discard_for_range",
                hero: Some(hero),
                hero_key: None,
            },
        ),
    ]
}

/// War Drummer e Master Skald: um herói aliado no alcance ganha moedas.
fn coins(range: i32, died: u8, otherwise: u8) -> Vec<Frame> {
    vec![
        select(SelectStep::unit(
            "coin_target",
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::Team {
                    relation: Relation::Friendly,
                },
                Filter::range(None, Some(range)),
            ],
        )),
        Step::CheckHeroDefeatedThisRound {
            output_key: "hero_died",
        }
        .into(),
        active_if(
            "hero_died",
            Step::GainCoins {
                hero_key: "coin_target",
                amount: died,
            },
        ),
        skip_if(
            "hero_died",
            Step::GainCoins {
                hero_key: "coin_target",
                amount: otherwise,
            },
        ),
    ]
}

pub fn build_steps(
    id: &str,
    _game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    stats: CardStats,
) -> Option<Vec<Frame>> {
    let me = st.hero_entity(hero);
    let damage = stats.primary_value;
    // `stats.radius or N` do Python: zero também cai no padrão.
    let radius_or = |n: i32| stats.radius.filter(|r| *r != 0).unwrap_or(n);
    let steps = match id {
        "brutal_jab" => move_then_push(me, 1, 1),
        "mighty_punch" => move_then_push(me, 1, 2),
        "savage_kick" => move_then_push(me, 2, 2),
        "onslaught" => vec![
            select(SelectStep::unit(
                "victim_id",
                vec![Filter::range(None, Some(1)), enemy()],
            )),
            Step::RecordHex {
                unit_key: "victim_id",
                output_key: "victim_hex",
            }
            .into(),
            attack(damage, 1, Some("victim_id"), false),
            optional(move_unit(Some(me), None, "victim_hex", 1, false)),
        ],
        "shield_bash" => vec![
            attacker_select("bash_victim"),
            Step::ForceDiscard {
                victim_key: "bash_victim",
            }
            .into(),
        ],
        "counterattack" => vec![
            attacker_select("counter_victim"),
            Step::ForceDiscardOrDefeat {
                victim_key: "counter_victim",
            }
            .into(),
        ],
        "mad_dash" => charge(me, "dash_destination", 2, damage),
        "bullrush" => charge(me, "rush_destination", 3, damage),
        "furious_charge" => charge(me, "charge_destination", 4, damage),
        "throwing_axe" => {
            let mut steps = throwing_mode(hero, "meelee_victim_id", damage);
            steps.push(active_if(
                "discard_for_range",
                attack(damage, stats.range, None, true),
            ));
            steps
        }
        "throwing_spear" => {
            let mut steps = throwing_mode(hero, "melee_victim_id", damage);
            steps.push(active_if(
                "chose_ranged",
                Step::CountCards {
                    hero,
                    output_key: "discard_count",
                },
            ));
            steps.push(condition("discard_count", Comparison::Ge, 1, "has_discard"));
            steps.push(active_if(
                "has_discard",
                attack(damage, stats.range, None, true),
            ));
            steps
        }
        // `BolsterEffect` herda de `ShieldEffect`.
        "shield" | "bolster" => vec![minion_protection(
            st,
            hero,
            card,
            radius_or(1),
            vec![Color::Silver],
        )],
        "fortify" => vec![minion_protection(
            st,
            hero,
            card,
            radius_or(2),
            vec![Color::Gold, Color::Silver],
        )],
        "war_drummer" => coins(stats.range, 3, 1),
        "master_skald" => coins(stats.range, 4, 2),
        "bulwark" => vec![
            optional(select(SelectStep::card(
                "retrieved_card",
                CardContainer::Discard,
            ))),
            active_if(
                "retrieved_card",
                Step::RetrieveCard {
                    card_key: "retrieved_card",
                },
            ),
            bulwark_effect(st, hero, card, radius_or(0), AffectsFilter::FriendlyUnits),
            bulwark_effect(st, hero, card, radius_or(0), AffectsFilter::SelfOnly),
        ],
        // A ultimate age na batalha de lacaios (`_one_man_army_bonus`); não tem passos.
        "one_man_army" => Vec::new(),
        _ => return None,
    };
    Some(steps)
}

pub fn build_defense_steps(
    _id: &str,
    _game: &Game,
    _st: &State,
    _hero: u8,
    _card: CardId,
) -> Option<Vec<Frame>> {
    None
}
