//! Efeitos de Swift. Referência: `goa2/scripts/swift_effects.py`.
//!
//! Tiros em linha reta, saltos que colocam Swift numa casa e empurram, o descarte de quem não
//! está ao lado de terreno, o `bounce` que repete se a carta já resolveu, a recompensa por
//! lacaio derrotado (`MINION_DEFEAT_BOUNTY`), o salto de fim de turno, o `reload` e a ultimate
//! (Bullet Time), que refaz a ação primária de uma carta básica.

use super::prelude::*;
use crate::data::CardState;

/// `PushUnitStep(target_key=..., distance_key=...)`: a distância sai do contexto.
fn push_by(target_key: Key, distance_key: Key) -> Step {
    Step::PushUnit {
        target_key,
        distance_key: Some(distance_key),
        distance: 1,
        collision_key: None,
        source_key: None,
        ignore_obstacles: false,
    }
}

/// `number_options=[0, 1, ..., max]`, sem rótulos.
fn distances(max: i64) -> Vec<(i64, &'static str)> {
    (0..=max).map(|n| (n, "")).collect()
}

/// `_StraightLineNonAdjacentShot` (Prepared Shot, Killshot) e Snipe (`min` igual ao alcance):
/// ataque à distância em linha reta, com o alcance mínimo dado.
fn straight_shot(min: i32, stats: CardStats) -> Vec<Frame> {
    let r = stats.range;
    vec![
        AttackSequence {
            is_ranged: true,
            target_filters: vec![
                Filter::range(Some(min), Some(r)),
                Filter::InStraightLine { origin: None },
            ],
            ..AttackSequence::new(stats.primary_value, r)
        }
        .into(),
    ]
}

/// `_PreAttackDiscardShot` (Shotgun, Super Shotgun): antes do ataque, um herói inimigo ao lado do
/// alvo descarta (ou, no Super Shotgun, descarta ou é derrotado).
fn shotgun(defeat_on_fail: bool, stats: CardStats) -> Vec<Frame> {
    let r = stats.range;
    let bystander = if defeat_on_fail {
        Step::ForceDiscardOrDefeat {
            victim_key: Key::ShotgunBystander,
            immunity_source: None,
        }
    } else {
        Step::ForceDiscard {
            victim_key: Key::ShotgunBystander,
            immunity_source: None,
        }
    };
    vec![
        SelectStep::unit(
            "Select attack target",
            Key::ShotgunVictim,
            vec![Filter::enemy(), Filter::within(r), Filter::Immunity],
        )
        .into(),
        optional(SelectStep::unit(
            "Select an enemy hero adjacent to the target",
            Key::ShotgunBystander,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::AdjacencyToContext {
                    target_key: Key::ShotgunVictim,
                },
                Filter::Immunity,
            ],
        )),
        bystander.into(),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::ShotgunVictim),
            ..AttackSequence::new(stats.primary_value, r)
        }
        .into(),
    ]
}

/// `_place_in_straight_line_steps`: Swift se coloca numa casa em linha reta no raio.
fn place_in_straight_line(me: EntityId, radius: i32) -> [Frame; 2] {
    [
        SelectStep::hex(
            "Place yourself into a space in a straight line in radius",
            Key::JumpDest,
            vec![
                Filter::within(radius),
                Filter::InStraightLine { origin: None },
                Filter::empty(),
            ],
        )
        .into(),
        Step::PlaceUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::JumpDest,
            target_hex: None,
        }
        .into(),
    ]
}

/// `_JumpSinglePush` (Steam Jump, Assault Jump): salta e empurra um inimigo ao lado até `max_push`.
fn jump_single_push(me: EntityId, max_push: i64, stats: CardStats) -> Vec<Frame> {
    let mut steps = place_in_straight_line(me, stats.radius.unwrap_or(0)).to_vec();
    steps.extend([
        optional(SelectStep::unit(
            "Push an enemy unit adjacent to you",
            Key::JumpPushTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )),
        active_if(
            Key::JumpPushTarget,
            SelectStep::number(
                "Choose push distance",
                Key::JumpPushDistance,
                &distances(max_push),
            ),
        ),
        active_if(
            Key::JumpPushTarget,
            push_by(Key::JumpPushTarget, Key::JumpPushDistance),
        ),
    ]);
    steps
}

/// `_SuppressEffect` (Suppress, Pin Down, Killing Ground): um herói inimigo no raio que não está
/// ao lado de terreno descarta (ou descarta ou é derrotado).
fn suppress(defeat_on_fail: bool, stats: CardStats) -> Vec<Frame> {
    let outcome = if defeat_on_fail {
        Step::ForceDiscardOrDefeat {
            victim_key: Key::SuppressVictim,
            immunity_source: None,
        }
    } else {
        Step::ForceDiscard {
            victim_key: Key::SuppressVictim,
            immunity_source: None,
        }
    };
    vec![
        SelectStep::unit(
            "Select an enemy hero in radius not adjacent to terrain",
            Key::SuppressVictim,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(stats.radius.unwrap_or(0)),
                Filter::AdjacentToTerrain { is_adjacent: false },
            ],
        )
        .into(),
        outcome.into(),
    ]
}

/// `_bounce_move_steps`: move 2 casas em linha reta, ignorando obstáculos.
fn bounce_move(me: EntityId) -> Vec<Frame> {
    vec![
        Step::RecordHex {
            unit: UnitRef::Id(me),
            output_key: Key::BounceOrigin,
        }
        .into(),
        SelectStep::hex(
            "Move 2 spaces in a straight line, ignoring obstacles",
            Key::BounceDest,
            vec![
                Filter::range(Some(2), Some(2)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::StraightLinePath {
                    origin: Some(me),
                    origin_key: None,
                    pass_through: true,
                },
                Filter::empty(),
            ],
        )
        .into(),
        active_if(
            Key::BounceDest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::BounceDest,
                range: 2,
                pass_through: true,
                force_straight_line: true,
                ..Default::default()
            },
        ),
    ]
}

/// `_minion_defeat_bounty_step`: "no próximo turno, as primeiras `count` vezes que um lacaio
/// inimigo no raio é derrotado, ganhe 1 moeda". O raio anda com Swift.
fn minion_defeat_bounty(play: &Play, radius: i32, count: i32) -> Frame {
    let effect = ActiveEffect {
        is_active: true,
        max_value: Some(count as i16),
        ..ActiveEffect::new(
            EffectType::MinionDefeatBounty,
            EffectScope {
                shape: Shape::Radius,
                range: radius,
                origin: Some(play.me),
                affects: AffectsFilter::AllUnits,
            },
            DurationType::NextTurn,
        )
    };
    create_effect_step(play.card, effect)
}

/// `_move_minion_to_radius_steps`: move o lacaio do contexto até 3 casas, para uma casa do raio.
fn move_minion_to_radius(me: EntityId, radius: i32, minion_key: Key, dest_key: Key) -> [Frame; 2] {
    [
        active_if(
            minion_key,
            optional(SelectStep::hex(
                "Move the minion to a space in radius (up to 3 spaces)",
                dest_key,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(radius),
                        origin: UnitRef::Id(me),
                        ..Default::default()
                    }),
                    Filter::MovementPath {
                        range: 3,
                        unit: UnitRef::Key(minion_key),
                        pass_through: false,
                    },
                    Filter::empty(),
                ],
            )),
        ),
        active_if(
            dest_key,
            MoveUnit {
                unit: UnitRef::Key(minion_key),
                destination_key: dest_key,
                range: 3,
                ..Default::default()
            },
        ),
    ]
}

/// `_end_of_turn_jump_steps`: o salto do Delayed Jump e do Mobile Scout, que roda no fim do turno.
fn end_of_turn_jump(play: &Play, radius: i32, fast_travel: bool) -> Vec<Frame> {
    let me = play.me;
    let mut finishing = vec![
        SelectStep::hex(
            "Place yourself into a space in radius not in a straight line",
            Key::DelayedJumpDest,
            vec![
                Filter::Range(RangeFilter {
                    max: Some(radius),
                    origin: UnitRef::Id(me),
                    ..Default::default()
                }),
                Filter::NotInStraightLine {
                    origin: UnitRef::Id(me),
                },
                Filter::empty(),
            ],
        )
        .into(),
        Step::PlaceUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::DelayedJumpDest,
            target_hex: None,
        }
        .into(),
    ];
    if fast_travel {
        // "You may then fast travel, if able": o passo confere e a seleção dele é opcional.
        finishing.push(
            Step::FastTravelSequence {
                unit: play.hero,
                require_zone_change: false,
            }
            .into(),
        );
    }
    let effect = ActiveEffect {
        is_active: true,
        finishing_steps: finishing,
        ..ActiveEffect::new(
            EffectType::DelayedTrigger,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisTurn,
        )
    };
    vec![create_effect_step(play.card, effect)]
}

fn condition(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

#[derive(Debug)]
pub struct Swift;

impl HeroEffects for Swift {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let (me, radius) = (play.me, stats.radius.unwrap_or(0));
        let steps = match id {
            "snipe" => straight_shot(stats.range, stats),
            "prepared_shot" | "killshot" => straight_shot(2, stats),
            "shotgun" => shotgun(false, stats),
            "super_shotgun" => shotgun(true, stats),
            "steam_jump" => jump_single_push(me, 1, stats),
            "assault_jump" => jump_single_push(me, 2, stats),
            "suppress" | "pin_down" => suppress(false, stats),
            "killing_ground" => suppress(true, stats),
            "bounce" => {
                let mut steps = bounce_move(me);
                // Repete só com a carta já resolvida: copiada pelo Reload (na mesa, resolvida) ou
                // refeita pelo Bullet Time (ainda a carta do turno, e o sinal de refazer).
                let reperformed =
                    play.st.ctx.some(Key::ReperformingCardId) == Some(&Val::Card(play.card));
                if play.st.cards[play.card as usize].state == CardState::Resolved || reperformed {
                    steps.push(MayRepeat::once(bounce_move(me)).into());
                }
                steps
            }
            "mark_for_death" => {
                let mut steps = vec![optional(SelectStep::unit(
                    "Select an enemy minion in radius to move",
                    Key::MfdMinion,
                    vec![
                        Filter::UnitType(UnitKind::Minion),
                        Filter::enemy(),
                        Filter::within(radius),
                    ],
                ))];
                steps.extend(move_minion_to_radius(
                    me,
                    radius,
                    Key::MfdMinion,
                    Key::MfdDest,
                ));
                steps.push(minion_defeat_bounty(play, radius, 1));
                steps
            }
            "hunting_season" => vec![
                optional(MultiSelect::units(
                    "Select up to two enemy minions in radius to move ({}/{})",
                    Key::HsMinions,
                    2,
                    vec![
                        Filter::UnitType(UnitKind::Minion),
                        Filter::enemy(),
                        Filter::within(radius),
                    ],
                )),
                ForEach::new(
                    Key::HsMinions,
                    Key::HsMinion,
                    move_minion_to_radius(me, radius, Key::HsMinion, Key::HsDest).into(),
                )
                .into(),
                minion_defeat_bounty(play, radius, 2),
            ],
            "delayed_jump" => end_of_turn_jump(play, radius, false),
            "mobile_scout" => end_of_turn_jump(play, radius, true),
            "reload" => {
                // A carta mais à direita já resolvida, nunca o próprio Reload!.
                let rightmost = play.st.heroes[play.hero as usize]
                    .played
                    .iter()
                    .flatten()
                    .last()
                    .map_or(Val::None, |c| Val::Card(*c));
                vec![
                    SelectStep::number(
                        "Choose one",
                        Key::ReloadChoice,
                        &[
                            (1, "Perform primary action of rightmost resolved card"),
                            (2, "Defeat a minion adjacent to you"),
                        ],
                    )
                    .into(),
                    condition(Key::ReloadChoice, 1, Key::ReloadPerform),
                    Step::SetContextFlag {
                        key: Key::ReloadCard,
                        value: rightmost,
                    }
                    .into(),
                    active_if(
                        Key::ReloadPerform,
                        Step::PerformPrimaryAction {
                            card_key: Key::ReloadCard,
                            hero: Some(play.hero),
                            exclude_target_key: None,
                        },
                    ),
                    condition(Key::ReloadChoice, 2, Key::ReloadDefeat),
                    active_if(
                        Key::ReloadDefeat,
                        SelectStep::unit(
                            "Defeat a minion adjacent to you",
                            Key::ReloadMinion,
                            vec![
                                Filter::UnitType(UnitKind::Minion),
                                Filter::enemy(),
                                Filter::within(1),
                            ],
                        ),
                    ),
                    active_if(
                        Key::ReloadDefeat,
                        Step::DefeatUnit {
                            victim: UnitRef::Key(Key::ReloadMinion),
                            killer: Some(me),
                            assist_multiplier: 1,
                        },
                    ),
                ]
            }
            "drop_trooper" => {
                let mut steps = place_in_straight_line(me, radius).to_vec();
                steps.extend([
                    optional(MultiSelect::units(
                        "Push up to two adjacent enemy units ({}/{})",
                        Key::DtTargets,
                        2,
                        vec![Filter::enemy(), Filter::within(1)],
                    )),
                    ForEach::new(
                        Key::DtTargets,
                        Key::DtTarget,
                        vec![
                            SelectStep::number(
                                "Choose push distance",
                                Key::DtDistance,
                                &distances(2),
                            )
                            .into(),
                            push_by(Key::DtTarget, Key::DtDistance).into(),
                        ],
                    )
                    .into(),
                ]);
                steps
            }
            // A ultimate é passiva: não tem passos.
            "bullet_time" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// Bullet Time: só com a carta básica que acabou de resolver publicada no contexto.
    fn should_offer_passive(&self, id: &str, play: &Play, trigger: Trigger) -> Option<bool> {
        if id != "bullet_time" {
            return None;
        }
        Some(trigger == Trigger::AfterBasicAction && play.st.ctx.truthy(Key::BasicActionCardId))
    }

    /// Bullet Time: refaz a ação primária da carta básica, sem poder mirar de novo o alvo da
    /// ação básica (`last_combat_target`).
    fn passive_steps(&self, id: &str, play: &Play, _trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "bullet_time" {
            return None;
        }
        if !play.st.ctx.truthy(Key::BasicActionCardId) {
            return Some(Vec::new());
        }
        Some(vec![
            Step::PerformPrimaryAction {
                card_key: Key::BasicActionCardId,
                hero: Some(play.hero),
                exclude_target_key: Some(Key::LastCombatTarget),
            }
            .into(),
        ])
    }
}
