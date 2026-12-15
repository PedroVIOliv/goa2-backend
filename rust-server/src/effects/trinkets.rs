//! Trinkets' effects. Reference: `goa2/scripts/trinkets_effects.py`.
//!
//! Trinkets plays from the Turret: a single one, which is neither a unit nor a token, counts as an
//! obstacle and only changes place (`Step::PlaceTurret`) or leaves the board (`Step::RemoveTurret`).
//! The engine keeps it as an `EntityKind::Turret`, created with the game; the cards measure it by
//! `UnitRef::Id(turret)`. The Barriers are tokens with an effect attached to them (a +1 defense
//! aura next to them, which leaves with the token) and the Disruptors are PRE_ACTION_DISCARD effects anchored
//! on the Turret (`Step::ResolvePreActionDiscard`). The ultimate (Unlimited Firepower) is just the
//! +1 range and radius aura, which is in the data.

use super::prelude::*;

/// `CheckContextConditionStep(input_key, "==", threshold, output_key)`.
fn condition(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// `RangeFilter(max_range=max, origin_id=TURRET_ID)`.
fn near_turret(turret: EntityId, max: i32) -> Filter {
    Filter::Range(RangeFilter {
        max: Some(max),
        origin: UnitRef::Id(turret),
        ..Default::default()
    })
}

/// The game's Turret. Without it (Trinkets out of play, only through a card copy that the engine
/// does not yet port) the effect does not exist.
fn turret_of(play: &Play) -> EntityId {
    match play.st.turret() {
        Some(t) => t,
        None => crate::not_ported!("Trinkets card without Trinkets in the game"),
    }
}

/// Makeshift Minigun, Gatling Gun and Supercharged Cannon: attacks a unit in range of whoever
/// plays and of the Turret; lined up with both, `bonus` more attack.
fn cannon(turret: EntityId, stats: CardStats, bonus: i64) -> Vec<Frame> {
    let range = stats.range;
    vec![
        SelectStep::unit(
            "Select a unit in range of both you and the Turret",
            Key::CannonTarget,
            vec![
                Filter::enemy(),
                Filter::within(range),
                near_turret(turret, range),
            ],
        )
        .into(),
        Step::CheckUnitFilters {
            unit_key: Key::CannonTarget,
            filters: vec![
                Filter::InStraightLine { origin: None },
                Filter::InStraightLine {
                    origin: Some(turret),
                },
            ],
            output_key: Key::CannonAligned,
        }
        .into(),
        active_if(
            Key::CannonAligned,
            Step::SetContextFlag {
                key: Key::CannonBonus,
                value: Val::Int(bonus),
            },
        ),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::CannonTarget),
            damage_bonus_key: Some(Key::CannonBonus),
            ..AttackSequence::new(stats.primary_value, range)
        }
        .into(),
    ]
}

/// `_turret_adjacent_attack_steps`: attacks a unit in range next to the Turret and stores the
/// victim, so the repeat chooses another.
fn turret_attack(turret: EntityId, stats: CardStats) -> Vec<Frame> {
    vec![
        AttackSequence {
            is_ranged: true,
            target_filters: vec![
                near_turret(turret, 1),
                Filter::ExcludeIdentity {
                    exclude_self: true,
                    exclude_keys: vec![Key::TurretAttackVictims],
                },
            ],
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
        Step::RecordTarget {
            input_key: Key::VictimId,
            output_list_key: Key::TurretAttackVictims,
        }
        .into(),
    ]
}

/// Steam Discharge e Flame Belcher.
fn turret_adjacent_attack(turret: EntityId, stats: CardStats, max_repeats: u8) -> Vec<Frame> {
    let mut steps = turret_attack(turret, stats);
    steps.push(
        MayRepeat {
            prompt: "Repeat the attack on a different enemy unit? ({}/{} done)",
            ..MayRepeat::times(max_repeats, turret_attack(turret, stats))
        }
        .into(),
    );
    steps
}

/// Deployable Barrier and Deployable Bastion: up to `count` Barriers in the radius, the first next to the
/// Turret; each carries its own aura (+1 defense for whoever is next to it).
fn barriers(turret: EntityId, stats: CardStats, count: usize) -> Vec<Frame> {
    const HEXES: [Key; 3] = [Key::BarrierHex0, Key::BarrierHex1, Key::BarrierHex2];
    const TOKENS: [Key; 3] = [Key::BarrierToken0, Key::BarrierToken1, Key::BarrierToken2];
    let radius = stats.radius.unwrap_or(0);
    let mut steps = Vec::new();
    for i in 0..count {
        let mut filters = vec![Filter::within(radius), Filter::empty()];
        let prompt = if i == 0 {
            filters.push(near_turret(turret, 1));
            "Select a space adjacent to the Turret for the first Barrier token"
        } else {
            "Select a space in radius for another Barrier token"
        };
        let select = optional(SelectStep::hex(prompt, HEXES[i], filters));
        steps.push(if i == 0 {
            select
        } else {
            active_if(HEXES[i - 1], select)
        });
        steps.push(active_if(
            HEXES[i],
            PlaceToken {
                output_key: Some(TOKENS[i]),
                ..PlaceToken::new(TokenType::Barrier, HEXES[i])
            },
        ));
        let aura = ActiveEffect {
            stat_type: Some(crate::data::Stat::Defense),
            stat_value: 1,
            ..ActiveEffect::new(
                EffectType::AreaStatModifier,
                EffectScope {
                    shape: Shape::Adjacent,
                    range: 0,
                    origin: None,
                    affects: AffectsFilter::SelfAndFriendlyHeroes,
                },
                DurationType::Passive,
            )
        };
        steps.push(active_if(
            TOKENS[i],
            crate::engine::active::create_token_effect_step(TOKENS[i], aura),
        ));
    }
    steps
}

/// Disruptor Jolt, Pulse and Grid: this turn, before an enemy hero in the Turret's radius does
/// a primary action, he discards a card (or is defeated, with Grid); the discard spends the effect.
fn disruptor(
    play: &Play,
    turret: EntityId,
    stats: CardStats,
    discard_or_defeat: bool,
) -> Vec<Frame> {
    let effect = ActiveEffect {
        discard_or_defeat,
        ..ActiveEffect::new(
            EffectType::PreActionDiscard,
            EffectScope {
                shape: Shape::Radius,
                range: stats.radius.unwrap_or(0),
                origin: Some(turret),
                affects: AffectsFilter::EnemyHeroes,
            },
            DurationType::ThisTurn,
        )
    };
    vec![create_effect_step(play.card, effect)]
}

/// Self-Destruct and Emergency Protocol: up to 2 enemy heroes in the Turret's radius discard (or are
/// defeated); the Turret leaves.
fn self_destruct(turret: EntityId, stats: CardStats, or_defeat: bool) -> Vec<Frame> {
    let victim = Key::SelfDestructVictim;
    let discard = if or_defeat {
        Step::ForceDiscardOrDefeat {
            victim_key: victim,
            immunity_source: None,
        }
    } else {
        Step::ForceDiscard {
            victim_key: victim,
            immunity_source: None,
        }
    };
    vec![
        MultiSelect::units(
            "Select up to 2 enemy heroes in radius of the Turret ({}/{})",
            Key::SelfDestructVictims,
            2,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                near_turret(turret, stats.radius.unwrap_or(0)),
            ],
        )
        .into(),
        ForEach::new(Key::SelfDestructVictims, victim, vec![discard.into()]).into(),
        Step::RemoveTurret { output_key: None }.into(),
    ]
}

/// `_design_gate_step`: "if you are in the Turret's radius".
fn design_gate(play: &Play, turret: EntityId, radius: i32) -> Frame {
    Step::CheckDistance {
        unit_a: UnitRef::Id(play.me),
        unit_b: UnitRef::Id(turret),
        operator: Comparison::Le,
        threshold: radius,
        output_key: Key::DesignInRadius,
    }
    .into()
}

/// `_design_swap_steps`: swap places with a unit or token in the Turret's radius.
fn design_swap(play: &Play, turret: EntityId, radius: i32, active_if_key: Key) -> Vec<Frame> {
    vec![
        active_if(
            active_if_key,
            SelectStep::new(
                TargetType::UnitOrToken,
                "Select a unit or token in radius of the Turret to swap with",
                Key::DesignSwapTarget,
                vec![near_turret(turret, radius)],
            ),
        ),
        active_if(
            Key::DesignSwapTarget,
            Step::SwapUnits {
                unit_a: UnitRef::Id(play.me),
                unit_b: UnitRef::Key(Key::DesignSwapTarget),
            },
        ),
    ]
}

/// Early Prototype: swap and, if swapped, the Turret leaves.
fn early_prototype(play: &Play, turret: EntityId, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    let mut steps = vec![design_gate(play, turret, radius)];
    steps.extend(design_swap(play, turret, radius, Key::DesignInRadius));
    steps.push(active_if(
        Key::DesignSwapTarget,
        Step::RemoveTurret { output_key: None },
    ));
    steps
}

/// Updated Design: swap places in the Turret's radius.
fn updated_design(play: &Play, turret: EntityId, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    let mut steps = vec![design_gate(play, turret, radius)];
    steps.extend(design_swap(play, turret, radius, Key::DesignInRadius));
    steps
}

/// Perfected Design: swap, or place yourself on a tile in the Turret's radius.
fn perfected_design(play: &Play, turret: EntityId, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    let mut steps = vec![
        design_gate(play, turret, radius),
        active_if(
            Key::DesignInRadius,
            SelectStep::number(
                "Choose one",
                Key::DesignChoice,
                &[
                    (1, "Swap with a unit or a token in radius of the Turret"),
                    (2, "Place yourself into a space in radius of the Turret"),
                ],
            ),
        ),
        condition(Key::DesignChoice, 1, Key::DesignChoiceSwap),
    ];
    steps.extend(design_swap(play, turret, radius, Key::DesignChoiceSwap));
    steps.push(condition(Key::DesignChoice, 2, Key::DesignChoicePlace));
    steps.push(active_if(
        Key::DesignChoicePlace,
        SelectStep::hex(
            "Select a space in radius of the Turret",
            Key::DesignPlaceHex,
            vec![near_turret(turret, radius), Filter::empty()],
        ),
    ));
    steps.push(active_if(
        Key::DesignPlaceHex,
        Step::PlaceUnit {
            unit: UnitRef::Id(play.me),
            destination_key: Key::DesignPlaceHex,
            target_hex: None,
        },
    ));
    steps
}

/// Choice of the movement's destination tile (up to 3 tiles), optional.
fn move_up_to_3(active_if_key: Key, hex_key: Key) -> Vec<Frame> {
    vec![active_if(
        active_if_key,
        optional(SelectStep::hex(
            "Select destination (up to 3 spaces)",
            hex_key,
            vec![
                Filter::within(3),
                Filter::empty(),
                Filter::MovementPath {
                    range: 3,
                    unit: UnitRef::Actor,
                    pass_through: false,
                },
            ],
        )),
    )]
}

/// `MoveUnitStep(unit_id=hero, destination_key=k, range_val=3, active_if_key=k)`.
fn move_3(play: &Play, hex_key: Key) -> Frame {
    active_if(
        hex_key,
        MoveUnit {
            unit: UnitRef::Id(play.me),
            destination_key: hex_key,
            range: 3,
            ..Default::default()
        },
    )
}

/// "Select an adjacent space for the Turret", mandatory.
fn adjacent_turret_space(active_if_key: Option<Key>, hex_key: Key) -> Frame {
    let select: Frame = SelectStep::hex(
        "Select an adjacent space for the Turret",
        hex_key,
        vec![Filter::within(1), Filter::empty()],
    )
    .into();
    match active_if_key {
        Some(k) => active_if(k, select),
        None => select,
    }
}

/// Salvage Parts: places the Turret next to you, or removes it and moves up to 3 tiles, or removes it and retrieves a
/// card from the discard.
fn salvage_parts(play: &Play) -> Vec<Frame> {
    let mut steps = vec![
        SelectStep::number(
            "Choose one",
            Key::SalvageChoice,
            &[
                (1, "Place the Turret adjacent to you"),
                (2, "Remove the Turret and move up to 3 spaces"),
                (3, "Remove the Turret and retrieve a discarded card"),
            ],
        )
        .into(),
        condition(Key::SalvageChoice, 1, Key::SalvagePlaceTurret),
        adjacent_turret_space(Some(Key::SalvagePlaceTurret), Key::SalvageTurretHex),
        active_if(
            Key::SalvageTurretHex,
            Step::PlaceTurret {
                hex_key: Key::SalvageTurretHex,
                owner: Some(play.hero),
                output_key: Some(Key::SalvageTurretId),
            },
        ),
        condition(Key::SalvageChoice, 2, Key::SalvageRemoveMove),
        active_if(
            Key::SalvageRemoveMove,
            Step::RemoveTurret { output_key: None },
        ),
    ];
    steps.extend(move_up_to_3(Key::SalvageRemoveMove, Key::SalvageMoveHex));
    steps.push(move_3(play, Key::SalvageMoveHex));
    steps.push(condition(Key::SalvageChoice, 3, Key::SalvageRemoveRetrieve));
    steps.push(active_if(
        Key::SalvageRemoveRetrieve,
        Step::RemoveTurret { output_key: None },
    ));
    steps.push(active_if(
        Key::SalvageRemoveRetrieve,
        optional(SelectStep::card(
            "Select a discarded card to retrieve",
            Key::SalvageRetrievedCard,
            CardContainer::Discard,
        )),
    ));
    steps.push(active_if(
        Key::SalvageRetrievedCard,
        Step::RetrieveCard {
            card_key: Key::SalvageRetrievedCard,
            hero_key: None,
        },
    ));
    steps
}

/// Rapid Redeployment: moves up to 3 tiles and places the Turret next to you, or defeats an adjacent minion.
fn rapid_redeployment(play: &Play) -> Vec<Frame> {
    let mut steps = vec![
        SelectStep::number(
            "Choose one",
            Key::RedeployChoice,
            &[
                (
                    1,
                    "Move up to 3 spaces and place the Turret adjacent to you",
                ),
                (2, "Defeat a minion adjacent to you"),
            ],
        )
        .into(),
        condition(Key::RedeployChoice, 1, Key::RedeployDeploy),
    ];
    steps.extend(move_up_to_3(Key::RedeployDeploy, Key::RedeployMoveHex));
    steps.push(move_3(play, Key::RedeployMoveHex));
    steps.push(adjacent_turret_space(
        Some(Key::RedeployDeploy),
        Key::RedeployTurretHex,
    ));
    steps.push(active_if(
        Key::RedeployTurretHex,
        Step::PlaceTurret {
            hex_key: Key::RedeployTurretHex,
            owner: Some(play.hero),
            output_key: Some(Key::RedeployTurretId),
        },
    ));
    steps.push(condition(Key::RedeployChoice, 2, Key::RedeployDefeat));
    steps.push(active_if(
        Key::RedeployDefeat,
        SelectStep::unit(
            "Select a minion adjacent to you to defeat",
            Key::RedeployMinion,
            vec![
                Filter::UnitType(UnitKind::Minion),
                Filter::enemy(),
                Filter::within(1),
            ],
        ),
    ));
    steps.push(active_if(
        Key::RedeployMinion,
        Step::DefeatUnit {
            victim: UnitRef::Key(Key::RedeployMinion),
            killer: Some(play.me),
            assist_multiplier: 1,
        },
    ));
    steps
}

#[derive(Debug)]
pub struct Trinkets;

impl HeroEffects for Trinkets {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "makeshift_minigun" | "gatling_gun" => cannon(turret_of(play), stats, 2),
            "supercharged_cannon" => cannon(turret_of(play), stats, 3),
            "steam_discharge" => turret_adjacent_attack(turret_of(play), stats, 1),
            "flame_belcher" => turret_adjacent_attack(turret_of(play), stats, 2),
            "deployable_barrier" => barriers(turret_of(play), stats, 2),
            "deployable_bastion" => barriers(turret_of(play), stats, 3),
            "disruptor_jolt" | "disruptor_pulse" => disruptor(play, turret_of(play), stats, false),
            "disruptor_grid" => disruptor(play, turret_of(play), stats, true),
            "self_destruct" => self_destruct(turret_of(play), stats, false),
            "emergency_protocol" => self_destruct(turret_of(play), stats, true),
            "early_prototype" => early_prototype(play, turret_of(play), stats),
            "updated_design" => updated_design(play, turret_of(play), stats),
            "perfected_design" => perfected_design(play, turret_of(play), stats),
            "salvage_parts" => salvage_parts(play),
            "rapid_redeployment" => rapid_redeployment(play),
            // The ultimate is just the +1 range and radius aura.
            "unlimited_firepower" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }
}
