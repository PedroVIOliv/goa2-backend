//! Wasp's effects. Reference: `goa2/scripts/wasp_effects.py`.
//!
//! Debuts the defense hooks (`defense_steps`, `on_block_steps`: the three ranged-attack
//! blocking cards), the push with collision (`PushUnit::collision_key`), the
//! placement prevention created by a card (Magnetic Dagger) and the static barrier (`STATIC_BARRIER`,
//! consulted in `rules::is_obstacle_for_actor`). The ultimate (High Voltage) is an
//! `AfterBasicSkill` passive.

use super::prelude::*;

/// `ExcludeIdentityFilter(exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: vec![key],
    }
}

/// Python's `x or default`: zero also falls back to the default.
fn or_default(value: i32, default: i32) -> i32 {
    if value == 0 { default } else { value }
}

/// `stats.radius or default`.
fn radius_or(stats: CardStats, default: i32) -> i32 {
    or_default(stats.radius.unwrap_or(0), default)
}

/// An enemy hero at least 2 tiles from whoever acts (not adjacent) and at most `radius`.
fn enemy_hero_not_adjacent(radius: i32) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::enemy(),
        Filter::range(Some(2), Some(radius)),
    ]
}

/// Shock, Electrocute, Electroblast: adjacent attack and then an enemy hero in the radius, not
/// adjacent, discards (with Electroblast, or is defeated). The `ForceDiscardOrDefeat` runs without
/// `active_if`: with no hero chosen the step does nothing.
fn adjacent_attack_then_discard(
    stats: CardStats,
    prompt: &'static str,
    victim: Key,
    radius: i32,
    or_defeat: bool,
) -> Vec<Frame> {
    let discard = if or_defeat {
        Step::ForceDiscardOrDefeat {
            victim_key: victim,
            immunity_source: None,
        }
        .into()
    } else {
        active_if(
            victim,
            Step::ForceDiscard {
                victim_key: victim,
                immunity_source: None,
            },
        )
    };
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        optional(SelectStep::unit(
            prompt,
            victim,
            enemy_hero_not_adjacent(radius),
        )),
        discard,
    ]
}

/// Telekinesis and Mass Telekinesis: a unit or token in range, off a straight line, goes
/// to a tile next to whoever acts.
fn telekinesis_steps(range: i32) -> Vec<Frame> {
    vec![
        SelectStep::new(
            TargetType::UnitOrToken,
            "Select unit to teleport",
            Key::TelekinesisTarget,
            vec![
                Filter::within(range),
                Filter::NotInStraightLine {
                    origin: UnitRef::Actor,
                },
            ],
        )
        .into(),
        SelectStep::hex(
            "Select destination adjacent to you",
            Key::TelekinesisDest,
            vec![Filter::within(1), Filter::empty()],
        )
        .into(),
        Step::PlaceUnit {
            unit: UnitRef::Key(Key::TelekinesisTarget),
            destination_key: Key::TelekinesisDest,
            target_hex: None,
        }
        .into(),
    ]
}

/// Lift Up, Control Gravity, Center of Mass: the destination tile keeps the distance to whoever acts.
/// The text says "move", not "place": `MoveUnit`, not `PlaceUnit` (which would go through placement
/// prevention and come out as `UNIT_PLACED`).
fn orbit_steps() -> Vec<Frame> {
    vec![
        SelectStep::hex(
            "Select orbit destination (distance preserved)",
            Key::LiftDest,
            vec![
                Filter::AdjacencyToContext {
                    target_key: Key::LiftTarget,
                },
                Filter::RelativeDistance {
                    reference_key: Key::LiftTarget,
                    origin: UnitRef::Actor,
                    operator: Comparison::Eq,
                },
                Filter::empty(),
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Key(Key::LiftTarget),
            destination_key: Key::LiftDest,
            range: 1,
            is_movement_action: false,
            ..Default::default()
        }
        .into(),
    ]
}

fn lift(stats: CardStats, repeat: MayRepeat) -> Vec<Frame> {
    let mut steps = vec![
        SelectStep::new(
            TargetType::UnitOrToken,
            "Select unit to lift",
            Key::LiftTarget,
            vec![Filter::within(stats.radius.unwrap_or(0))],
        )
        .into(),
    ];
    steps.extend(orbit_steps());
    steps.push(repeat.into());
    steps
}

/// An enemy target in range and off a straight line (Thunder Boomerang).
fn thunder_filters(range: i32, exclude: Option<Key>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::within(range),
        Filter::enemy(),
        Filter::NotInStraightLine {
            origin: UnitRef::Actor,
        },
    ];
    filters.extend(exclude.map(excluding));
    filters
}

fn thunder_attack(stats: CardStats, target: Key) -> AttackSequence {
    AttackSequence {
        is_ranged: true,
        target_id_key: Some(target),
        ..AttackSequence::new(stats.primary_value, stats.range)
    }
}

/// Kinetic Repulse and Kinetic Blast: pushes up to 2 adjacent enemies; the pushed hero who
/// hits an obstacle discards. `distance_key`: the distance comes from a player's choice.
fn kinetic_push(distance: i32, distance_key: Option<Key>) -> Vec<Frame> {
    vec![
        optional(MultiSelect::units(
            "Select up to 2 adjacent enemies to push ({}/{})",
            Key::PushTargets,
            2,
            vec![Filter::within(1), Filter::enemy()],
        )),
        ForEach::new(
            Key::PushTargets,
            Key::CurrentPushTarget,
            vec![
                Step::PushUnit {
                    target_key: Key::CurrentPushTarget,
                    distance_key,
                    distance,
                    collision_key: Some(Key::PushCollision),
                    source_key: None,
                    ignore_obstacles: false,
                }
                .into(),
                Step::CheckUnitType {
                    unit: UnitRef::Key(Key::CurrentPushTarget),
                    expected: UnitKind::Hero,
                    output_key: Key::IsHero,
                }
                .into(),
                Step::CombineBooleanContext {
                    key_a: Key::PushCollision,
                    key_b: Key::IsHero,
                    output_key: Key::ShouldDiscard,
                    and: true,
                }
                .into(),
                active_if(
                    Key::ShouldDiscard,
                    Step::ForceDiscard {
                        victim_key: Key::CurrentPushTarget,
                        immunity_source: None,
                    },
                ),
            ],
        )
        .into(),
    ]
}

/// Reflect Projectiles and Deflect Projectiles: "if you block, an enemy hero in range discards
/// a card" (with Deflect, one who is not the attacker).
fn discard_on_block(
    stats: CardStats,
    prompt: &'static str,
    victim: Key,
    not_attacker: bool,
) -> Vec<Frame> {
    let mut filters = vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::enemy(),
        Filter::within(or_default(stats.range, 3)),
    ];
    if not_attacker {
        filters.push(excluding(Key::AttackerId));
    }
    vec![
        optional(SelectStep::unit(prompt, victim, filters)),
        Step::ForceDiscard {
            victim_key: victim,
            immunity_source: None,
        }
        .into(),
    ]
}

/// Wasp's cards.
#[derive(Debug)]
pub struct Wasp;

impl HeroEffects for Wasp {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let Play { me, card, .. } = *play;
        let steps = match id {
            // Defense: no action steps.
            "magnetic_dagger" => {
                let scope = EffectScope {
                    shape: Shape::Radius,
                    range: stats.radius.unwrap_or(0),
                    origin: Some(me),
                    affects: AffectsFilter::EnemyUnits,
                };
                let effect = ActiveEffect {
                    displacement_blocks: [DisplacementType::Place, DisplacementType::Swap].into(),
                    blocks_enemy_actors: true,
                    blocks_friendly_actors: false,
                    blocks_self: false,
                    ..ActiveEffect::new(
                        EffectType::PlacementPrevention,
                        scope,
                        DurationType::ThisTurn,
                    )
                };
                vec![
                    AttackSequence::new(stats.primary_value, 1).into(),
                    create_effect_step(card, effect),
                ]
            }
            "charged_boomerang" => vec![
                AttackSequence {
                    is_ranged: true,
                    target_filters: vec![Filter::NotInStraightLine {
                        origin: UnitRef::Actor,
                    }],
                    ..AttackSequence::new(stats.primary_value, stats.range)
                }
                .into(),
            ],
            "shock" => adjacent_attack_then_discard(
                stats,
                "Select enemy hero in radius to discard (optional)",
                Key::ShockVictim,
                stats.radius.unwrap_or(0),
                false,
            ),
            "electrocute" => adjacent_attack_then_discard(
                stats,
                "Select enemy hero in radius to discard (optional)",
                Key::ElectrocuteVictim,
                radius_or(stats, 3),
                false,
            ),
            "electroblast" => adjacent_attack_then_discard(
                stats,
                "Select enemy hero in radius to discard/defeat (optional)",
                Key::ElectroblastVictim,
                radius_or(stats, 3),
                true,
            ),
            "telekinesis" => telekinesis_steps(stats.range),
            "mass_telekinesis" => {
                let mut steps = telekinesis_steps(stats.range);
                steps.push(MayRepeat::once(telekinesis_steps(stats.range)).into());
                steps
            }
            "thunder_boomerang" => vec![
                SelectStep::unit(
                    "Select attack target (not in straight line)",
                    Key::ThunderTarget1,
                    thunder_filters(or_default(stats.range, 3), None),
                )
                .into(),
                thunder_attack(stats, Key::ThunderTarget1).into(),
                Step::CheckUnitType {
                    unit: UnitRef::Key(Key::ThunderTarget1),
                    expected: UnitKind::Hero,
                    output_key: Key::CanRepeatThunder,
                }
                .into(),
                active_if(
                    Key::CanRepeatThunder,
                    MayRepeat::once(vec![
                        optional(SelectStep::unit(
                            "Select second target (not in straight line)",
                            Key::ThunderTarget2,
                            thunder_filters(or_default(stats.range, 3), Some(Key::ThunderTarget1)),
                        )),
                        active_if(
                            Key::ThunderTarget2,
                            thunder_attack(stats, Key::ThunderTarget2),
                        ),
                    ]),
                ),
            ],
            // `ControlGravityEffect` inherits `LiftUpEffect`.
            "lift_up" | "control_gravity" => lift(stats, MayRepeat::once(orbit_steps())),
            "center_of_mass" => lift(
                stats,
                MayRepeat {
                    prompt: "Repeat orbit? ({}/{} done)",
                    ..MayRepeat::times(2, orbit_steps())
                },
            ),
            "kinetic_repulse" => kinetic_push(3, None),
            "kinetic_blast" => {
                let mut steps = vec![
                    SelectStep::number(
                        "Choose push distance",
                        Key::PushDistance,
                        &[(3, "Push 3"), (4, "Push 4")],
                    )
                    .into(),
                ];
                steps.extend(kinetic_push(1, Some(Key::PushDistance)));
                steps
            }
            "static_barrier" => {
                let effect = ActiveEffect {
                    barrier_radius: stats.radius.unwrap_or(0) as i16,
                    barrier_origin: Some(me),
                    ..ActiveEffect::new(
                        EffectType::StaticBarrier,
                        EffectScope {
                            shape: Shape::Global,
                            range: 0,
                            origin: None,
                            affects: AffectsFilter::EnemyHeroes,
                        },
                        DurationType::ThisTurn,
                    )
                };
                vec![create_effect_step(card, effect)]
            }
            // The three blocking cards only have defense; the ultimate, the passive.
            "stop_projectiles" | "reflect_projectiles" | "deflect_projectiles" | "high_voltage" => {
                Vec::new()
            }
            _ => return None,
        };
        Some(steps)
    }

    /// "Block a ranged attack": against a ranged attack the block is automatic; against
    /// melee the defense is invalid.
    fn defense_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        if !matches!(
            id,
            "stop_projectiles" | "reflect_projectiles" | "deflect_projectiles"
        ) {
            return None;
        }
        let key = if play.st.ctx.truthy(Key::AttackIsRanged) {
            Key::AutoBlock
        } else {
            Key::DefenseInvalid
        };
        Some(vec![
            Step::SetContextFlag {
                key,
                value: Val::Bool(true),
            }
            .into(),
        ])
    }

    fn on_block_steps(&self, id: &str, _play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        match id {
            "reflect_projectiles" => Some(discard_on_block(
                stats,
                "Select enemy hero in range to discard",
                Key::ReflectVictim,
                false,
            )),
            "deflect_projectiles" => Some(discard_on_block(
                stats,
                "Select enemy hero in range to discard (not attacker)",
                Key::DeflectVictim,
                true,
            )),
            _ => None,
        }
    }

    /// High Voltage, `AfterBasicSkill`: defeats an enemy minion in the radius; an enemy hero who
    /// was next to it discards a card. The hero is chosen before the minion leaves.
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "high_voltage" {
            return None;
        }
        if trigger != Trigger::AfterBasicSkill {
            return Some(Vec::new());
        }
        // Computed, not the printed one: a RADIUS item also widens the ultimate.
        let radius = super::compute_card_stats(play.game, play.st, play.me, play.card)
            .radius
            .unwrap_or(0);
        Some(vec![
            optional(SelectStep::unit(
                "Select enemy minion to defeat (High Voltage)",
                Key::HvMinion,
                vec![
                    Filter::UnitType(UnitKind::Minion),
                    Filter::enemy(),
                    Filter::within(radius),
                ],
            )),
            active_if(
                Key::HvMinion,
                optional(SelectStep::unit(
                    "Select adjacent enemy hero to force discard",
                    Key::HvHero,
                    vec![
                        Filter::UnitType(UnitKind::Hero),
                        Filter::enemy(),
                        Filter::AdjacencyToContext {
                            target_key: Key::HvMinion,
                        },
                    ],
                )),
            ),
            active_if(
                Key::HvMinion,
                Step::DefeatUnit {
                    victim: UnitRef::Key(Key::HvMinion),
                    killer: Some(play.me),
                    assist_multiplier: 1,
                },
            ),
            Step::ForceDiscard {
                victim_key: Key::HvHero,
                immunity_source: None,
            }
            .into(),
        ])
    }
}
