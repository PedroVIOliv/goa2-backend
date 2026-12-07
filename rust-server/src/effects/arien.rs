//! Efeitos de Arien. Referência: `goa2/scripts/arien_effects.py`.

use super::{CardStats, HeroEffects, Play, active_if, attack, move_unit, optional, select};
use crate::active::{
    ActiveEffect, AffectsFilter, CreateEffectStep, DurationType, EffectScope, EffectType, Shape,
    create_effect_step,
};
use crate::card_steps::MayRepeat;
use crate::combat::Relation;
use crate::context::{Key, Val};
use crate::data::{Action, Color, Trigger};
use crate::engine::Frame;
use crate::filters::{Filter, UnitKind};
use crate::state::EntityId;
use crate::steps::{SelectStep, Step};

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

fn adjacent_target(key: Key) -> Frame {
    select(SelectStep::unit(
        key,
        vec![Filter::range(None, Some(1)), enemy()],
    ))
}

/// Dangerous Current, Raging Stream, Violent Torrent: até 1 herói inimigo nas `length` casas em
/// linha reta atrás do alvo descarta ou é derrotado; depois o ataque.
fn backstab(victim_key: Key, backstab_key: Key, length: i32, damage: i32) -> [Frame; 3] {
    [
        optional(select(SelectStep::unit(
            backstab_key,
            vec![
                Filter::UnitType(UnitKind::Hero),
                enemy(),
                Filter::LineBehindTarget {
                    target_key: victim_key,
                    length,
                },
            ],
        ))),
        Step::ForceDiscardOrDefeat {
            victim_key: backstab_key,
        }
        .into(),
        attack(damage, 1, Some(victim_key), false),
    ]
}

fn swap_select(key: Key, range: i32, extra: Option<Filter>) -> SelectStep {
    let mut filters = vec![
        Filter::UnitType(UnitKind::Minion),
        enemy(),
        Filter::range(None, Some(range)),
    ];
    filters.extend(extra);
    SelectStep::unit(key, filters)
}

/// Rogue Wave e Tidal Blast: ataque no alcance; depois pode empurrar um inimigo adjacente.
fn attack_then_push(range: i32, is_ranged: bool, damage: i32, push: i64) -> Vec<Frame> {
    vec![
        attack(damage, range, None, is_ranged),
        optional(select(SelectStep::unit(
            Key::PushTargetId,
            vec![Filter::range(None, Some(1)), enemy()],
        ))),
        active_if(
            Key::PushTargetId,
            select(SelectStep::number(Key::PushDistance, (0..=push).collect())),
        ),
        active_if(
            Key::PushTargetId,
            optional(Step::PushUnit {
                target_key: Key::PushTargetId,
                distance_key: Some(Key::PushDistance),
                distance: 1,
            }),
        ),
    ]
}

/// Liquid Leap, Magical Current, Stranger Tide: coloque-se numa casa no alcance sem nascimento
/// (e, no estrito, não adjacente a nascimento vazio).
fn teleport(me: EntityId, range: i32, strict: bool) -> Vec<Frame> {
    let mut filters = vec![
        Filter::range(None, Some(range)),
        empty(),
        Filter::SpawnPoint {
            has_spawn_point: false,
        },
    ];
    if strict {
        filters.push(Filter::AdjacentSpawnPoint {
            is_empty: true,
            must_not_have: true,
        });
    }
    vec![
        select(SelectStep::hex(Key::TargetHex, filters)),
        Step::PlaceUnit {
            unit: Some(me),
            unit_key: None,
            destination_key: Key::TargetHex,
            target_hex: None,
        }
        .into(),
    ]
}

/// `SlipperyGroundEffect`/`DelugeEffect`: inimigos no escopo não viajam rápido nem andam mais
/// de 1 casa com ação de movimento; depois Arien se move.
fn movement_zone(play: &Play, shape: Shape, range: i32, stats: CardStats) -> Vec<Frame> {
    let scope = EffectScope {
        shape,
        range,
        origin: Some(play.me),
        affects: AffectsFilter::EnemyHeroes,
    };
    let effect = ActiveEffect {
        max_value: Some(1),
        limit_actions_only: true,
        restrictions: vec![Action::FastTravel],
        ..ActiveEffect::new(EffectType::MovementZone, scope, DurationType::ThisTurn)
    };
    vec![
        create_effect_step(play.card, effect),
        Step::MoveSequence {
            unit: play.hero,
            range: stats.primary_value,
            range_stat: false,
            destination_key: Key::TargetHex,
        }
        .into(),
    ]
}

/// `ExpertDuelistEffect`/`MasterDuelistEffect`: ignora o modificador dos lacaios e fica imune a
/// ataques de outros heróis inimigos (o atacante de agora fica de fora).
fn duelist(play: &Play, duration: DurationType) -> Vec<Frame> {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(play.me),
        affects: AffectsFilter::SelfOnly,
    };
    let mut effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(EffectType::AttackImmunity, scope, duration)
    };
    effect.source_card = Some(play.card);
    vec![
        Step::SetContextFlag {
            key: Key::IgnoreMinionDefense,
            value: Val::Bool(true),
        }
        .into(),
        Step::CreateEffect(Box::new(CreateEffectStep {
            effect,
            except_attacker_key: Some(Key::AttackerId),
        }))
        .into(),
    ]
}

/// As cartas de Arien.
#[derive(Debug)]
pub struct Arien;

impl HeroEffects for Arien {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let Play { game, me, card, .. } = *play;
        let damage = stats.primary_value;
        // `stats.radius or 0`.
        let radius = stats.radius.unwrap_or(0);
        let steps = match id {
            "spell_break" => {
                let scope = EffectScope {
                    shape: Shape::Radius,
                    range: radius,
                    origin: Some(me),
                    affects: AffectsFilter::EnemyHeroes,
                };
                let effect = ActiveEffect {
                    restrictions: vec![Action::Skill],
                    except_card_colors: vec![Color::Gold],
                    ..ActiveEffect::new(EffectType::TargetPrevention, scope, DurationType::ThisTurn)
                };
                vec![create_effect_step(card, effect)]
            }
            "slippery_ground" => movement_zone(play, Shape::Adjacent, 0, stats),
            "deluge" => movement_zone(play, Shape::Radius, radius, stats),
            "noble_blade" => vec![
                adjacent_target(Key::VictimId),
                optional(select(SelectStep::unit(
                    Key::NudgeUnitId,
                    vec![
                        Filter::AdjacencyToContext {
                            target_key: Key::VictimId,
                        },
                        Filter::ExcludeIdentity {
                            exclude_self: true,
                            exclude_keys: vec![Key::VictimId],
                        },
                        Filter::HasEmptyNeighbor,
                        Filter::CanBeMovedByActor,
                    ],
                ))),
                active_if(
                    Key::NudgeUnitId,
                    select(SelectStep::hex(
                        Key::NudgeDest,
                        vec![
                            Filter::Range {
                                max: Some(1),
                                min: None,
                                origin: None,
                                origin_key: Some(Key::NudgeUnitId),
                                origin_hex_key: None,
                                max_key: None,
                                min_key: None,
                                geometric: false,
                            },
                            empty(),
                        ],
                    )),
                ),
                active_if(
                    Key::NudgeUnitId,
                    move_unit(None, Some(Key::NudgeUnitId), Key::NudgeDest, 1, false),
                ),
                attack(damage, 1, Some(Key::VictimId), false),
            ],
            "arcane_whirlpool" => vec![
                select(swap_select(Key::SwapTargetId, stats.range, None)),
                Step::SwapUnits {
                    unit_a: me,
                    unit_b_key: Key::SwapTargetId,
                }
                .into(),
            ],
            "ebb_and_flow" => vec![
                select(swap_select(Key::SwapTarget1, stats.range, None)),
                Step::CheckAdjacency {
                    unit_a: me,
                    unit_b_key: Key::SwapTarget1,
                    output_key: Key::CanRepeat,
                }
                .into(),
                Step::SwapUnits {
                    unit_a: me,
                    unit_b_key: Key::SwapTarget1,
                }
                .into(),
                active_if(
                    Key::CanRepeat,
                    Step::MayRepeatOnce(Box::new(MayRepeat::once(vec![
                        optional(select(swap_select(
                            Key::SwapTarget2,
                            stats.range,
                            Some(Filter::ExcludeIdentity {
                                exclude_self: true,
                                exclude_keys: Vec::new(),
                            }),
                        ))),
                        active_if(
                            Key::SwapTarget2,
                            Step::SwapUnits {
                                unit_a: me,
                                unit_b_key: Key::SwapTarget2,
                            },
                        ),
                    ]))),
                ),
            ],
            "dangerous_current" => {
                let mut steps = vec![adjacent_target(Key::VictimId)];
                steps.extend(backstab(Key::VictimId, Key::BackstabVictimId, 2, damage));
                steps
            }
            "raging_stream" => {
                let mut steps = vec![adjacent_target(Key::VictimId)];
                steps.extend(backstab(Key::VictimId, Key::BackstabVictimId, 3, damage));
                steps
            }
            "violent_torrent" => {
                let mut steps = vec![adjacent_target(Key::VictimId1)];
                steps.extend(backstab(Key::VictimId1, Key::BackstabVictimId1, 5, damage));
                let [behind, discard, _] =
                    backstab(Key::VictimId2, Key::BackstabVictimId2, 5, damage);
                let repeat = vec![
                    optional(select(SelectStep::unit(
                        Key::VictimId2,
                        vec![
                            Filter::range(None, Some(1)),
                            enemy(),
                            Filter::ExcludeIdentity {
                                exclude_self: true,
                                exclude_keys: vec![Key::VictimId1],
                            },
                        ],
                    ))),
                    behind,
                    discard,
                    // Com guarda: sem victim_id_2 o ataque abriria a própria escolha de alvo.
                    active_if(
                        Key::VictimId2,
                        attack(damage, 1, Some(Key::VictimId2), false),
                    ),
                ];
                steps.push(active_if(
                    Key::VictimId1,
                    Step::MayRepeatOnce(Box::new(MayRepeat::once(repeat))),
                ));
                steps
            }
            "liquid_leap" | "magical_current" => teleport(me, stats.range, true),
            "stranger_tide" => teleport(me, stats.range, false),
            "rogue_wave" => {
                attack_then_push(stats.range, game.cards[card as usize].is_ranged, damage, 2)
            }
            "tidal_blast" => {
                attack_then_push(stats.range, game.cards[card as usize].is_ranged, damage, 3)
            }
            _ => return None,
        };
        Some(steps)
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        let steps = match id {
            // Living Tsunami: "Uma vez por turno, antes de uma ação de ataque, você pode mover 1 casa."
            "living_tsunami" if trigger != Trigger::BeforeAttack => Vec::new(),
            "living_tsunami" => {
                vec![optional(Step::MoveSequence {
                    unit: play.hero,
                    range: 1,
                    range_stat: false,
                    destination_key: Key::TargetHex,
                })]
            }
            _ => return None,
        };
        Some(steps)
    }

    fn defense_steps(&self, id: &str, play: &Play) -> Option<Vec<Frame>> {
        let steps = match id {
            "aspiring_duelist" => vec![
                Step::SetContextFlag {
                    key: Key::IgnoreMinionDefense,
                    value: Val::Bool(true),
                }
                .into(),
            ],
            "expert_duelist" => duelist(play, DurationType::ThisTurn),
            "master_duelist" => duelist(play, DurationType::ThisRound),
            _ => return None,
        };
        Some(steps)
    }
}
