//! Arien's effects. Reference: `goa2/scripts/arien_effects.py`.

use super::prelude::*;

fn adjacent_target(prompt: &'static str, key: Key) -> Frame {
    SelectStep::unit(prompt, key, vec![Filter::within(1), Filter::enemy()]).into()
}

/// The labels of "Choose push distance" (`number_labels`).
const PUSH_LABELS: [(i64, &str); 4] = [
    (0, "Don't Push"),
    (1, "Push 1"),
    (2, "Push 2"),
    (3, "Push 3"),
];

/// Dangerous Current, Raging Stream, Violent Torrent: up to 1 enemy hero in the `length` tiles in a
/// straight line behind the target discards or is defeated; then the attack.
fn backstab(
    prompt: &'static str,
    victim_key: Key,
    backstab_key: Key,
    length: i32,
    damage: i32,
) -> [Frame; 3] {
    [
        optional(SelectStep::unit(
            prompt,
            backstab_key,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::LineBehindTarget {
                    target_key: victim_key,
                    length,
                },
            ],
        )),
        Step::ForceDiscardOrDefeat {
            victim_key: backstab_key,
            immunity_source: None,
        }
        .into(),
        AttackSequence {
            target_id_key: Some(victim_key),
            ..AttackSequence::new(damage, 1)
        }
        .into(),
    ]
}

fn swap_select(prompt: &'static str, key: Key, range: i32, extra: Option<Filter>) -> SelectStep {
    let mut filters = vec![
        Filter::UnitType(UnitKind::Minion),
        Filter::enemy(),
        Filter::within(range),
    ];
    filters.extend(extra);
    SelectStep::unit(prompt, key, filters)
}

/// Rogue Wave and Tidal Blast: attack in range; then may push an adjacent enemy.
fn attack_then_push(range: i32, is_ranged: bool, damage: i32, push: usize) -> Vec<Frame> {
    vec![
        AttackSequence {
            is_ranged,
            ..AttackSequence::new(damage, range)
        }
        .into(),
        optional(SelectStep::unit(
            "Select an adjacent enemy to push (optional)",
            Key::PushTargetId,
            vec![Filter::within(1), Filter::enemy()],
        )),
        active_if(
            Key::PushTargetId,
            SelectStep::number(
                "Choose push distance",
                Key::PushDistance,
                &PUSH_LABELS[..=push],
            ),
        ),
        active_if(
            Key::PushTargetId,
            optional(Step::PushUnit {
                target_key: Key::PushTargetId,
                distance_key: Some(Key::PushDistance),
                distance: 1,
                collision_key: None,
                source_key: None,
                ignore_obstacles: false,
            }),
        ),
    ]
}

/// Liquid Leap, Magical Current, Stranger Tide: place yourself on a tile in range without a spawn point
/// (and, in the strict version, not adjacent to an empty spawn point).
fn teleport(me: EntityId, range: i32, strict: bool) -> Vec<Frame> {
    let mut filters = vec![
        Filter::within(range),
        Filter::empty(),
        Filter::SpawnPoint {
            has_spawn_point: false,
            minion_only: false,
        },
    ];
    if strict {
        filters.push(Filter::AdjacentSpawnPoint {
            is_empty: true,
            must_not_have: true,
            battle_zone_only: false,
            minion_only: false,
        });
    }
    vec![
        SelectStep::hex("Select destination for Teleport", Key::TargetHex, filters).into(),
        Step::PlaceUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::TargetHex,
            target_hex: None,
        }
        .into(),
    ]
}

/// `SlipperyGroundEffect`/`DelugeEffect`: enemies in scope do not fast travel nor move more
/// than 1 tile with a movement action; then Arien moves.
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
        restrictions: [Action::FastTravel].into(),
        ..ActiveEffect::new(EffectType::MovementZone, scope, DurationType::ThisTurn)
    };
    vec![
        create_effect_step(play.card, effect),
        MoveSequence::new(play.hero, stats.primary_value, Key::TargetHex).into(),
    ]
}

/// `ExpertDuelistEffect`/`MasterDuelistEffect`: ignores the minions' modifier and becomes immune to
/// attacks from other enemy heroes (the current attacker is left out).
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
            origin_key: None,
            token_effect: false,
            named_color_key: None,
        }))
        .into(),
    ]
}

const SWAP: &str = "Select an enemy minion to swap with.";
const BEHIND: &str = "Select enemy hero behind target to discard/defeat (optional)";

/// Arien's cards.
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
                    restrictions: [Action::Skill].into(),
                    except_card_colors: [Color::Gold].into(),
                    ..ActiveEffect::new(EffectType::TargetPrevention, scope, DurationType::ThisTurn)
                };
                vec![create_effect_step(card, effect)]
            }
            "slippery_ground" => movement_zone(play, Shape::Adjacent, 0, stats),
            "deluge" => movement_zone(play, Shape::Radius, radius, stats),
            "noble_blade" => vec![
                adjacent_target("Select target for Noble Blade attack", Key::VictimId),
                optional(SelectStep::unit(
                    "Select adjacent unit to move 1 space (Optional)",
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
                )),
                active_if(
                    Key::NudgeUnitId,
                    SelectStep::hex(
                        "Select destination for move",
                        Key::NudgeDest,
                        vec![
                            Filter::Range(RangeFilter {
                                max: Some(1),
                                origin: UnitRef::Key(Key::NudgeUnitId),
                                ..Default::default()
                            }),
                            Filter::empty(),
                        ],
                    ),
                ),
                active_if(
                    Key::NudgeUnitId,
                    MoveUnit {
                        unit: UnitRef::Key(Key::NudgeUnitId),
                        destination_key: Key::NudgeDest,
                        range: 1,
                        ..Default::default()
                    },
                ),
                AttackSequence {
                    target_id_key: Some(Key::VictimId),
                    ..AttackSequence::new(damage, 1)
                }
                .into(),
            ],
            "arcane_whirlpool" => vec![
                swap_select(SWAP, Key::SwapTargetId, stats.range, None).into(),
                Step::SwapUnits {
                    unit_a: UnitRef::Id(me),
                    unit_b: UnitRef::Key(Key::SwapTargetId),
                }
                .into(),
            ],
            "ebb_and_flow" => vec![
                swap_select(SWAP, Key::SwapTarget1, stats.range, None).into(),
                Step::CheckAdjacency {
                    unit_a: me,
                    unit_b_key: Key::SwapTarget1,
                    output_key: Key::CanRepeat,
                }
                .into(),
                Step::SwapUnits {
                    unit_a: UnitRef::Id(me),
                    unit_b: UnitRef::Key(Key::SwapTarget1),
                }
                .into(),
                active_if(
                    Key::CanRepeat,
                    Step::MayRepeatOnce(Box::new(MayRepeat::once(vec![
                        optional(swap_select(
                            "Select an enemy minion to swap with (Repeat)",
                            Key::SwapTarget2,
                            stats.range,
                            Some(Filter::ExcludeIdentity {
                                exclude_self: true,
                                exclude_keys: Vec::new(),
                            }),
                        )),
                        active_if(
                            Key::SwapTarget2,
                            Step::SwapUnits {
                                unit_a: UnitRef::Id(me),
                                unit_b: UnitRef::Key(Key::SwapTarget2),
                            },
                        ),
                    ]))),
                ),
            ],
            "dangerous_current" => {
                let mut steps = vec![adjacent_target(
                    "Select target for Dangerous Current attack",
                    Key::VictimId,
                )];
                steps.extend(backstab(
                    BEHIND,
                    Key::VictimId,
                    Key::BackstabVictimId,
                    2,
                    damage,
                ));
                steps
            }
            "raging_stream" => {
                let mut steps = vec![adjacent_target(
                    "Select target for Raging Stream attack",
                    Key::VictimId,
                )];
                steps.extend(backstab(
                    BEHIND,
                    Key::VictimId,
                    Key::BackstabVictimId,
                    3,
                    damage,
                ));
                steps
            }
            "violent_torrent" => {
                let mut steps = vec![adjacent_target(
                    "Select target for Violent Torrent attack",
                    Key::VictimId1,
                )];
                steps.extend(backstab(
                    BEHIND,
                    Key::VictimId1,
                    Key::BackstabVictimId1,
                    5,
                    damage,
                ));
                let [behind, discard, _] = backstab(
                    "Select enemy hero behind second target to discard/defeat (optional)",
                    Key::VictimId2,
                    Key::BackstabVictimId2,
                    5,
                    damage,
                );
                let repeat = vec![
                    optional(SelectStep::unit(
                        "Select second target for Violent Torrent (optional)",
                        Key::VictimId2,
                        vec![
                            Filter::within(1),
                            Filter::enemy(),
                            Filter::ExcludeIdentity {
                                exclude_self: true,
                                exclude_keys: vec![Key::VictimId1],
                            },
                        ],
                    )),
                    behind,
                    discard,
                    // With a guard: without victim_id_2 the attack would open its own target choice.
                    active_if(
                        Key::VictimId2,
                        AttackSequence {
                            target_id_key: Some(Key::VictimId2),
                            ..AttackSequence::new(damage, 1)
                        },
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
            // The three defenses and the passive ultimate do not override `build_steps`: Python's
            // default is the empty list, and no turn path plays them as a primary action (a
            // defense only acts on reaction, the ultimate is passive).
            "aspiring_duelist" | "expert_duelist" | "master_duelist" | "living_tsunami" => {
                Vec::new()
            }
            _ => return None,
        };
        Some(steps)
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        let steps = match id {
            // Living Tsunami: "Once per turn, before an attack action, you may move 1 space."
            "living_tsunami" if trigger != Trigger::BeforeAttack => Vec::new(),
            "living_tsunami" => {
                vec![optional(MoveSequence::new(play.hero, 1, Key::TargetHex))]
            }
            _ => return None,
        };
        Some(steps)
    }

    fn defense_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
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
