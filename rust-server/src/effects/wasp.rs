//! Efeitos da Wasp. Referência: `goa2/scripts/wasp_effects.py`.
//!
//! Estreia os ganchos de defesa (`defense_steps`, `on_block_steps`: as três cartas de bloqueio de
//! ataque à distância), o empurrão com colisão (`PushUnit::collision_key`), a prevenção de
//! posicionamento criada por carta (Magnetic Dagger) e a barreira estática (`STATIC_BARRIER`,
//! consultada em `rules::is_obstacle_for_actor`). A ultimate (High Voltage) é uma passiva
//! `AfterBasicSkill`.

use super::prelude::*;

/// `ExcludeIdentityFilter(exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: vec![key],
    }
}

/// `x or default` do Python: zero também cai no padrão.
fn or_default(value: i32, default: i32) -> i32 {
    if value == 0 { default } else { value }
}

/// `stats.radius or default`.
fn radius_or(stats: CardStats, default: i32) -> i32 {
    or_default(stats.radius.unwrap_or(0), default)
}

/// Um herói inimigo a no mínimo 2 casas de quem age (não adjacente) e a no máximo `radius`.
fn enemy_hero_not_adjacent(radius: i32) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::enemy(),
        Filter::range(Some(2), Some(radius)),
    ]
}

/// Shock, Electrocute, Electroblast: ataque adjacente e depois um herói inimigo no raio, não
/// adjacente, descarta (no Electroblast, ou é derrotado). O `ForceDiscardOrDefeat` roda sem
/// `active_if`: sem herói escolhido o passo não faz nada.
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

/// Telekinesis e Mass Telekinesis: uma unidade ou ficha no alcance, fora de linha reta, vai
/// para uma casa ao lado de quem age.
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

/// Lift Up, Control Gravity, Center of Mass: a casa de destino mantém a distância até quem age.
/// O texto diz "mover", não "colocar": `MoveUnit`, não `PlaceUnit` (que passaria pela prevenção
/// de posicionamento e sairia como `UNIT_PLACED`).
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

/// Um alvo inimigo no alcance e fora de linha reta (Thunder Boomerang).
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

/// Kinetic Repulse e Kinetic Blast: empurra até 2 inimigos adjacentes; o herói empurrado que
/// bater num obstáculo descarta. `distance_key`: a distância vem de uma escolha do jogador.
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

/// Reflect Projectiles e Deflect Projectiles: "se bloquear, um herói inimigo no alcance descarta
/// uma carta" (o Deflect, que não seja o atacante).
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

/// As cartas da Wasp.
#[derive(Debug)]
pub struct Wasp;

impl HeroEffects for Wasp {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let Play { me, card, .. } = *play;
        let steps = match id {
            // Defesa: sem passos de ação.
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
            // `ControlGravityEffect` herda o `LiftUpEffect`.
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
            // As três cartas de bloqueio só têm defesa; a ultimate, a passiva.
            "stop_projectiles" | "reflect_projectiles" | "deflect_projectiles" | "high_voltage" => {
                Vec::new()
            }
            _ => return None,
        };
        Some(steps)
    }

    /// "Bloqueie um ataque à distância": contra ataque à distância o bloqueio é automático; contra
    /// corpo a corpo a defesa é inválida.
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

    /// High Voltage, `AfterBasicSkill`: derrota um lacaio inimigo no raio; um herói inimigo que
    /// estava ao lado dele descarta uma carta. O herói é escolhido antes de o lacaio sair.
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "high_voltage" {
            return None;
        }
        if trigger != Trigger::AfterBasicSkill {
            return Some(Vec::new());
        }
        // Calculado, não o impresso: um item de RADIUS também alarga a ultimate.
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
