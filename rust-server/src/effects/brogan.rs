//! Efeitos de Brogan. Referência: `goa2/scripts/brogan_effects.py`.

use super::prelude::*;

/// `ShieldEffect`/`FortifyEffect`: MINION_PROTECTION nesta rodada para os lacaios aliados no raio.
fn minion_protection(play: &Play, range: i32, colors: Vec<Color>) -> Frame {
    let scope = EffectScope {
        shape: Shape::Radius,
        range,
        origin: Some(play.me),
        affects: AffectsFilter::FriendlyUnits,
    };
    let effect = ActiveEffect {
        allowed_discard_colors: colors,
        is_active: true,
        ..ActiveEffect::new(EffectType::MinionProtection, scope, DurationType::ThisRound)
    };
    create_effect_step(play.card, effect)
}

/// `BulwarkEffect`: PLACEMENT_PREVENTION contra heróis inimigos, com este `affects`.
fn bulwark_effect(play: &Play, range: i32, affects: AffectsFilter) -> Frame {
    let scope = EffectScope {
        shape: Shape::Radius,
        range,
        origin: Some(play.me),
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
    create_effect_step(play.card, effect)
}

/// Brutal Jab, Mighty Punch, Savage Kick: "Move até N. Empurre uma unidade inimiga ou ficha
/// adjacente até M casas."
fn move_then_push(me: EntityId, move_range: i32, push: i64) -> Vec<Frame> {
    vec![
        optional(SelectStep::hex(
            Key::SelectedHex,
            vec![Filter::within(move_range), Filter::empty()],
        )),
        optional(MoveUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::SelectedHex,
            range: move_range,
            ..Default::default()
        }),
        SelectStep::new(
            TargetType::UnitOrToken,
            Key::PushTargetId,
            vec![
                Filter::within(1),
                Filter::Or(vec![Filter::enemy(), Filter::UnitType(UnitKind::Token)]),
            ],
        )
        .into(),
        active_if(
            Key::PushTargetId,
            SelectStep::number(Key::PushDistance, (0..=push).collect()),
        ),
        active_if(
            Key::PushTargetId,
            Step::PushUnit {
                target_key: Key::PushTargetId,
                distance_key: Some(Key::PushDistance),
                distance: 1,
            },
        ),
    ]
}

/// Mad Dash, Bullrush, Furious Charge: "Antes do ataque: mova 2 a N casas em linha reta até
/// uma casa adjacente a uma unidade inimiga, e ataque essa unidade."
fn charge(me: EntityId, key: Key, max: i32, damage: i32) -> Vec<Frame> {
    vec![
        SelectStep::hex(
            key,
            vec![
                Filter::range(Some(2), Some(max)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::ChargeAnchor,
                Filter::empty(),
                Filter::StraightLinePath { origin: Some(me) },
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Id(me),
            destination_key: key,
            range: max,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
        AttackSequence::new(damage, 1).into(),
    ]
}

/// Shield Bash e Counterattack: herói inimigo adjacente que jogou carta de ataque neste turno.
fn attacker_select(key: Key) -> Frame {
    optional(SelectStep::unit(
        key,
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::enemy(),
            Filter::within(1),
            Filter::PlayedCard {
                action: Action::Attack,
            },
        ],
    ))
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
        SelectStep::number(Key::AttackChoice, vec![1, 2]).into(),
        condition(Key::AttackChoice, Comparison::Eq, 1, Key::ChoseMelee),
        condition(Key::AttackChoice, Comparison::Eq, 2, Key::ChoseRanged),
        active_if(
            Key::ChoseMelee,
            SelectStep::unit(melee_key, vec![Filter::within(1), Filter::enemy()]),
        ),
        active_if(
            Key::ChoseMelee,
            AttackSequence {
                target_id_key: Some(melee_key),
                is_ranged: true,
                ..AttackSequence::new(damage, 1)
            },
        ),
        active_if(
            Key::ChoseRanged,
            optional(SelectStep::card(Key::DiscardForRange, CardContainer::Hand)),
        ),
        active_if(
            Key::DiscardForRange,
            Step::DiscardCardKey {
                card_key: Key::DiscardForRange,
                hero: Some(hero),
                hero_key: None,
            },
        ),
    ]
}

/// War Drummer e Master Skald: um herói aliado no alcance ganha moedas.
fn coins(range: i32, died: u8, otherwise: u8) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            Key::CoinTarget,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::friendly(),
                Filter::within(range),
            ],
        )
        .into(),
        Step::CheckHeroDefeatedThisRound {
            output_key: Key::HeroDied,
        }
        .into(),
        active_if(
            Key::HeroDied,
            Step::GainCoins {
                hero_key: Key::CoinTarget,
                amount: died,
            },
        ),
        skip_if(
            Key::HeroDied,
            Step::GainCoins {
                hero_key: Key::CoinTarget,
                amount: otherwise,
            },
        ),
    ]
}

/// As cartas de Brogan.
#[derive(Debug)]
pub struct Brogan;

impl HeroEffects for Brogan {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let Play { hero, me, .. } = *play;
        let damage = stats.primary_value;
        // `stats.radius or N` do Python: zero também cai no padrão.
        let radius_or = |n: i32| stats.radius.filter(|r| *r != 0).unwrap_or(n);
        let steps = match id {
            "brutal_jab" => move_then_push(me, 1, 1),
            "mighty_punch" => move_then_push(me, 1, 2),
            "savage_kick" => move_then_push(me, 2, 2),
            "onslaught" => vec![
                SelectStep::unit(Key::VictimId, vec![Filter::within(1), Filter::enemy()]).into(),
                Step::RecordHex {
                    unit_key: Key::VictimId,
                    output_key: Key::VictimHex,
                }
                .into(),
                AttackSequence {
                    target_id_key: Some(Key::VictimId),
                    ..AttackSequence::new(damage, 1)
                }
                .into(),
                optional(MoveUnit {
                    unit: UnitRef::Id(me),
                    destination_key: Key::VictimHex,
                    range: 1,
                    ..Default::default()
                }),
            ],
            "shield_bash" => vec![
                attacker_select(Key::BashVictim),
                Step::ForceDiscard {
                    victim_key: Key::BashVictim,
                }
                .into(),
            ],
            "counterattack" => vec![
                attacker_select(Key::CounterVictim),
                Step::ForceDiscardOrDefeat {
                    victim_key: Key::CounterVictim,
                }
                .into(),
            ],
            "mad_dash" => charge(me, Key::DashDestination, 2, damage),
            "bullrush" => charge(me, Key::RushDestination, 3, damage),
            "furious_charge" => charge(me, Key::ChargeDestination, 4, damage),
            "throwing_axe" => {
                let mut steps = throwing_mode(hero, Key::MeeleeVictimId, damage);
                steps.push(active_if(
                    Key::DiscardForRange,
                    AttackSequence {
                        is_ranged: true,
                        ..AttackSequence::new(damage, stats.range)
                    },
                ));
                steps
            }
            "throwing_spear" => {
                let mut steps = throwing_mode(hero, Key::MeleeVictimId, damage);
                steps.push(active_if(
                    Key::ChoseRanged,
                    Step::CountCards {
                        hero,
                        output_key: Key::DiscardCount,
                    },
                ));
                steps.push(condition(
                    Key::DiscardCount,
                    Comparison::Ge,
                    1,
                    Key::HasDiscard,
                ));
                steps.push(active_if(
                    Key::HasDiscard,
                    AttackSequence {
                        is_ranged: true,
                        ..AttackSequence::new(damage, stats.range)
                    },
                ));
                steps
            }
            // `BolsterEffect` herda de `ShieldEffect`.
            "shield" | "bolster" => {
                vec![minion_protection(play, radius_or(1), vec![Color::Silver])]
            }
            "fortify" => vec![minion_protection(
                play,
                radius_or(2),
                vec![Color::Gold, Color::Silver],
            )],
            "war_drummer" => coins(stats.range, 3, 1),
            "master_skald" => coins(stats.range, 4, 2),
            "bulwark" => vec![
                optional(SelectStep::card(Key::RetrievedCard, CardContainer::Discard)),
                active_if(
                    Key::RetrievedCard,
                    Step::RetrieveCard {
                        card_key: Key::RetrievedCard,
                    },
                ),
                bulwark_effect(play, radius_or(0), AffectsFilter::FriendlyUnits),
                bulwark_effect(play, radius_or(0), AffectsFilter::SelfOnly),
            ],
            // A ultimate age na batalha de lacaios (`_one_man_army_bonus`); não tem passos.
            "one_man_army" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }
}
