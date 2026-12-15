//! Brynn's effects. Reference: `goa2/scripts/brynn_effects.py`.
//!
//! Almost every card gains something against an enemy hero "next to 3 or more obstacles"
//! (`Filter::AdjacentToObstacles`, which the ultimate Over the Top also applies).

use super::prelude::*;

/// `AdjacentToObstaclesFilter(min_count=3)`.
fn obstacle_bound() -> Filter {
    Filter::AdjacentToObstacles { min_count: 3 }
}

/// An enemy hero in the radius next to 3+ obstacles.
fn obstacle_hero_in_radius(radius: Option<i32>) -> Vec<Filter> {
    vec![
        Filter::enemy(),
        Filter::UnitType(UnitKind::Hero),
        Filter::range(None, radius),
        obstacle_bound(),
    ]
}

/// `ExcludeIdentityFilter(exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: vec![key],
    }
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

/// `CountStep` of the enemy heroes in the radius next to 3+ obstacles, and `count >= 1`.
fn has_obstacle_hero(radius: Option<i32>, count: Key, has: Key) -> Vec<Frame> {
    vec![
        CountStep::units(obstacle_hero_in_radius(radius), count).into(),
        condition(count, Comparison::Ge, 1, has),
    ]
}

/// `RetrieveCardStep(card_key=k, active_if_key=k)`.
fn retrieve_if(card_key: Key) -> Frame {
    active_if(
        card_key,
        Step::RetrieveCard {
            card_key,
            hero_key: None,
        },
    )
}

/// `_swap_target_filters`: any unit next to you, or an enemy hero in the radius next to 3+
/// obstacles; the immune one never (immunity blocks even the swap that helps).
fn swap_target_filters(radius: Option<i32>) -> Vec<Filter> {
    vec![
        Filter::Or(vec![
            Filter::within(1),
            Filter::And(obstacle_hero_in_radius(radius)),
        ]),
        Filter::Immunity,
    ]
}

/// `_self_move_steps`: "may move up to N spaces" (effect, not a movement action).
fn self_move_steps(me: EntityId, distance: i32) -> Vec<Frame> {
    vec![
        optional(SelectStep::hex(
            Prompt::with("You may move up to {} spaces", &[V::Int(distance)]),
            Key::BrynnMoveDest,
            vec![
                Filter::within(distance),
                Filter::MovementPath {
                    range: distance,
                    unit: UnitRef::Id(me),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            Key::BrynnMoveDest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::BrynnMoveDest,
                range: distance,
                ..Default::default()
            },
        ),
    ]
}

/// Tread Lightly, Cover Tracks, Hide Traces: swap places, and then may move.
fn swap(me: EntityId, radius: Option<i32>, move_distance: i32) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Select a unit to swap with",
            Key::SwapTarget,
            swap_target_filters(radius),
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(me),
            unit_b: UnitRef::Key(Key::SwapTarget),
        }
        .into(),
    ];
    if move_distance != 0 {
        steps.extend(self_move_steps(me, move_distance));
    }
    steps
}

/// `_MoveFriendlyEffect._move_unit_block`.
fn move_unit_block(
    (unit_key, dest_key): (Key, Key),
    select: (&'static str, Vec<Filter>),
    gate: Option<Key>,
    distance: i32,
) -> Vec<Frame> {
    let select_unit = optional(SelectStep::unit(select.0, unit_key, select.1));
    vec![
        match gate {
            Some(key) => active_if(key, select_unit),
            None => select_unit,
        },
        active_if(
            unit_key,
            optional(SelectStep::hex(
                Prompt::with("Move the unit up to {} spaces", &[V::Int(distance)]),
                dest_key,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(distance),
                        origin: UnitRef::Key(unit_key),
                        ..Default::default()
                    }),
                    Filter::MovementPath {
                        range: distance,
                        unit: UnitRef::Key(unit_key),
                        pass_through: false,
                    },
                    Filter::empty(),
                ],
            )),
        ),
        active_if(
            dest_key,
            MoveUnit {
                unit: UnitRef::Key(unit_key),
                destination_key: dest_key,
                range: distance,
                ..Default::default()
            },
        ),
    ]
}

/// Mountain Guide and Expedition Leader: moves an allied unit next to you; if there is an enemy hero in the
/// radius next to 3+ obstacles, moves another ally in the radius.
fn move_friendly(radius: Option<i32>, distance: i32) -> Vec<Frame> {
    let mut steps = move_unit_block(
        (Key::MgUnit1, Key::MgDest1),
        (
            "You may move a friendly unit adjacent to you",
            vec![Filter::friendly(), Filter::within(1)],
        ),
        None,
        distance,
    );
    steps.extend(has_obstacle_hero(
        radius,
        Key::MgEnemyCount,
        Key::MgHasEnemy,
    ));
    steps.extend(move_unit_block(
        (Key::MgUnit2, Key::MgDest2),
        (
            "Move a different friendly unit in radius",
            vec![
                Filter::friendly(),
                Filter::range(None, radius),
                excluding(Key::MgUnit1),
            ],
        ),
        Some(Key::MgHasEnemy),
        distance,
    ));
    steps
}

/// Bear Trap, Log Trap, Deadfall Trap: an enemy hero next to you, or in the radius next to 3+
/// obstacles, discards a card (or, with Deadfall, is defeated if unable to).
fn trap(radius: Option<i32>, defeat_on_no_card: bool) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Choose one",
            Key::TrapChoice,
            &[
                (1, "An enemy hero adjacent to you"),
                (2, "An enemy hero in radius adjacent to 3+ obstacles"),
            ],
        )
        .into(),
        condition(Key::TrapChoice, Comparison::Eq, 1, Key::TrapA),
        active_if(
            Key::TrapA,
            SelectStep::unit(
                "Select an adjacent enemy hero",
                Key::TrapVictim,
                vec![
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Hero),
                    Filter::within(1),
                ],
            ),
        ),
        condition(Key::TrapChoice, Comparison::Eq, 2, Key::TrapB),
        active_if(
            Key::TrapB,
            SelectStep::unit(
                "Select an enemy hero in radius adjacent to 3+ obstacles",
                Key::TrapVictim,
                obstacle_hero_in_radius(radius),
            ),
        ),
        if defeat_on_no_card {
            Step::ForceDiscardOrDefeat {
                victim_key: Key::TrapVictim,
                immunity_source: None,
            }
        } else {
            Step::ForceDiscard {
                victim_key: Key::TrapVictim,
                immunity_source: None,
            }
        }
        .into(),
    ]
}

/// True Grit and Die Hard: may retrieve a discarded attack card; if there is an enemy hero
/// in the radius next to 3+ obstacles, may move.
fn retrieve_move(me: EntityId, radius: Option<i32>, distance: i32) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        optional(SelectStep {
            card_action_types: [Action::Attack].into(),
            ..SelectStep::card(
                "You may retrieve a discarded attack card",
                Key::RetrievedCard,
                CardContainer::Discard,
            )
        }),
        retrieve_if(Key::RetrievedCard),
    ];
    steps.extend(has_obstacle_hero(
        radius,
        Key::TgEnemyCount,
        Key::TgHasEnemy,
    ));
    steps.push(active_if(
        Key::TgHasEnemy,
        optional(SelectStep::hex(
            Prompt::with("Move up to {} spaces", &[V::Int(distance)]),
            Key::TgMoveDest,
            vec![
                Filter::within(distance),
                Filter::MovementPath {
                    range: distance,
                    unit: UnitRef::Id(me),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
    ));
    steps.push(active_if(
        Key::TgMoveDest,
        MoveUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::TgMoveDest,
            range: distance,
            ..Default::default()
        },
    ));
    steps
}

/// `_obstacle_hero_filters`: "the target is a hero next to 3+ obstacles".
fn obstacle_hero_filters() -> Vec<Filter> {
    vec![Filter::UnitType(UnitKind::Hero), obstacle_bound()]
}

/// High Ground, Elevated Ambush, Peak Precision: attacks a unit next to you, with +2 attack
/// if it is a hero next to 3+ obstacles. Peak Precision can also retrieve the card.
fn bonus_attack(play: &Play, damage: i32, retrieve_this: bool) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Target a unit adjacent to you",
            Key::Victim,
            vec![Filter::within(1), Filter::enemy(), Filter::Immunity],
        )
        .into(),
        Step::CheckUnitFilters {
            unit_key: Key::Victim,
            filters: obstacle_hero_filters(),
            output_key: Key::HaQualifies,
        }
        .into(),
        active_if(
            Key::HaQualifies,
            Step::SetContextFlag {
                key: Key::HaBonus,
                value: Val::Int(2),
            },
        ),
        AttackSequence {
            target_id_key: Some(Key::Victim),
            damage_bonus_key: Some(Key::HaBonus),
            ..AttackSequence::new(damage, 1)
        }
        .into(),
    ];
    if retrieve_this {
        steps.extend([
            active_if(
                Key::HaQualifies,
                Step::SetContextFlag {
                    key: Key::PpCard,
                    value: Val::Card(play.card),
                },
            ),
            active_if(
                Key::HaQualifies,
                optional(SelectStep::number(
                    "You may retrieve this card",
                    Key::PpChoice,
                    &[(1, "Retrieve this card"), (0, "No")],
                )),
            ),
            condition(Key::PpChoice, Comparison::Eq, 1, Key::PpDo),
            active_if(
                Key::PpDo,
                Step::RetrieveCard {
                    card_key: Key::PpCard,
                    hero_key: None,
                },
            ),
        ]);
    }
    steps
}

/// Split Attack and Split Throw: ranged attack; if the target is a hero next to 3+
/// obstacles, may repeat once on another unit (adjacent, or in range).
fn split(stats: CardStats, repeat_adjacent_only: bool) -> Vec<Frame> {
    let repeat_range = if repeat_adjacent_only { 1 } else { stats.range };
    let ranged_attack = |range: i32, target_key: Key| AttackSequence {
        is_ranged: true,
        target_id_key: Some(target_key),
        ..AttackSequence::new(stats.primary_value, range)
    };
    vec![
        SelectStep::unit(
            "Target a unit in range",
            Key::Victim,
            vec![
                Filter::within(stats.range),
                Filter::enemy(),
                Filter::Immunity,
            ],
        )
        .into(),
        Step::CheckUnitFilters {
            unit_key: Key::Victim,
            filters: obstacle_hero_filters(),
            output_key: Key::SplitQualifies,
        }
        .into(),
        ranged_attack(stats.range, Key::Victim).into(),
        active_if(
            Key::SplitQualifies,
            MayRepeat {
                prompt: "Repeat the attack on a different unit? ({}/{} done)",
                ..MayRepeat::once(vec![
                    SelectStep::unit(
                        "Repeat on a different unit",
                        Key::Victim2,
                        vec![
                            Filter::within(repeat_range),
                            Filter::enemy(),
                            Filter::Immunity,
                            excluding(Key::Victim),
                        ],
                    )
                    .into(),
                    ranged_attack(repeat_range, Key::Victim2).into(),
                ])
            },
        ),
    ]
}

/// `_decoy_block`: "move an enemy 1 space" (a minion in the radius, or a hero in the radius next to
/// 3+ obstacles).
fn decoy_block(radius: Option<i32>, (unit_key, dest_key): (Key, Key), exclude: bool) -> Vec<Frame> {
    let mut filters = vec![
        Filter::Or(vec![
            Filter::And(vec![
                Filter::enemy(),
                Filter::UnitType(UnitKind::Minion),
                Filter::range(None, radius),
            ]),
            Filter::And(obstacle_hero_in_radius(radius)),
        ]),
        Filter::CanBeMovedByActor,
    ];
    if exclude {
        filters.push(excluding(Key::DecoyUnit1));
    }
    vec![
        optional(SelectStep::unit(
            "Move an enemy unit 1 space",
            unit_key,
            filters,
        )),
        active_if(
            unit_key,
            optional(SelectStep::hex(
                "Move it 1 space",
                dest_key,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(1),
                        origin: UnitRef::Key(unit_key),
                        ..Default::default()
                    }),
                    Filter::MovementPath {
                        range: 1,
                        unit: UnitRef::Key(unit_key),
                        pass_through: false,
                    },
                    Filter::empty(),
                ],
            )),
        ),
        active_if(
            dest_key,
            MoveUnit {
                unit: UnitRef::Key(unit_key),
                destination_key: dest_key,
                range: 1,
                ..Default::default()
            },
        ),
    ]
}

/// Familiar Ground: "choose one: a unit next to you, or a hero in range next to 3+
/// obstacles"; ranged attack.
fn familiar_ground(stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Choose one",
            Key::FgChoice,
            &[
                (1, "A unit adjacent to you"),
                (2, "A hero in range adjacent to 3+ obstacles"),
            ],
        )
        .into(),
        condition(Key::FgChoice, Comparison::Eq, 1, Key::FgA),
        active_if(
            Key::FgA,
            SelectStep::unit(
                "Target a unit adjacent to you",
                Key::FgVictim,
                vec![Filter::within(1), Filter::enemy()],
            ),
        ),
        condition(Key::FgChoice, Comparison::Eq, 2, Key::FgB),
        active_if(
            Key::FgB,
            SelectStep::unit(
                "Target a hero in range adjacent to 3+ obstacles",
                Key::FgVictim,
                vec![
                    Filter::within(stats.range),
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Hero),
                    obstacle_bound(),
                ],
            ),
        ),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::FgVictim),
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
    ]
}

/// Brynn's cards.
#[derive(Debug)]
pub struct Brynn;

impl HeroEffects for Brynn {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "tread_lightly" => swap(me, stats.radius, 0),
            "cover_tracks" => swap(me, stats.radius, 1),
            "hide_traces" => swap(me, stats.radius, 2),
            "mountain_guide" => move_friendly(stats.radius, 2),
            "expedition_leader" => move_friendly(stats.radius, 3),
            "bear_trap" | "log_trap" => trap(stats.radius, false),
            "deadfall_trap" => trap(stats.radius, true),
            "true_grit" => retrieve_move(me, stats.radius, 3),
            "die_hard" => retrieve_move(me, stats.radius, 4),
            "brynn_high_ground" | "elevated_ambush" => {
                bonus_attack(play, stats.primary_value, false)
            }
            "peak_precision" => bonus_attack(play, stats.primary_value, true),
            "split_attack" => split(stats, true),
            "split_throw" => split(stats, false),
            "decoy" => {
                let mut steps =
                    decoy_block(stats.radius, (Key::DecoyUnit1, Key::DecoyDest1), false);
                steps.extend(decoy_block(
                    stats.radius,
                    (Key::DecoyUnit2, Key::DecoyDest2),
                    true,
                ));
                steps
            }
            "familiar_ground" => familiar_ground(stats),
            _ => return None,
        };
        Some(steps)
    }
}
