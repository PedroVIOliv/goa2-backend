//! Xargatha's effects. Reference: `goa2/scripts/xargatha_effects.py`.
//!
//! Attacks that grow with the enemies next to you (`CountAdjacentEnemiesStep`), moving enemy
//! minions before or after the movement, defeating a minion at the end of the round (DELAYED_TRIGGER with
//! `finishing_steps`) and petrifying enemy heroes (PETRIFY). The ultimate only has auras, which come
//! from the data.

use super::prelude::*;

const RANGED: &[MinionType] = &[MinionType::Ranged];
const RANGED_MELEE: &[MinionType] = &[MinionType::Ranged, MinionType::Melee];
const MELEE_RANGED: &[MinionType] = &[MinionType::Melee, MinionType::Ranged];
const MELEE: &[MinionType] = &[MinionType::Melee];
const ANY_MINION: &[MinionType] = &[MinionType::Ranged, MinionType::Melee, MinionType::Heavy];

fn count_adjacent(output_key: Key, multiplier: i32, subtract: i32) -> Frame {
    Step::CountAdjacentEnemies {
        output_key,
        multiplier,
        subtract,
    }
    .into()
}

/// The repeat "on another enemy hero": a hero, and not the previous target.
fn different_hero() -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::ExcludeIdentity {
            exclude_self: true,
            exclude_keys: vec![Key::VictimId],
        },
    ]
}

/// Threatening Slash, Deadly Swipe, Lethal Spin: +N attack per other enemy next to you.
fn adjacent_slash(damage: i32, multiplier: i32) -> Vec<Frame> {
    vec![
        count_adjacent(Key::AdjAtkBonus, multiplier, 1),
        AttackSequence {
            damage_bonus_key: Some(Key::AdjAtkBonus),
            ..AttackSequence::new(damage, 1)
        }
        .into(),
    ]
}

/// Long Thrust and Rapid Thrusts: +1 range per enemy next to you.
fn thrust(damage: i32, range: i32, target_filters: Vec<Filter>) -> Vec<Frame> {
    vec![
        count_adjacent(Key::AdjRngBonus, 1, 0),
        AttackSequence {
            is_ranged: true,
            range_bonus_key: Some(Key::AdjRngBonus),
            target_filters,
            ..AttackSequence::new(damage, range)
        }
        .into(),
    ]
}

/// "Move the minion up to 2 spaces": the tile (from the minion) and the movement.
fn move_minion(minion: Key, dest: Key) -> [Frame; 2] {
    [
        active_if(
            minion,
            optional(SelectStep::hex(
                "Select a space up to 2 spaces away to move the minion to.",
                dest,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(2),
                        origin: UnitRef::Key(minion),
                        ..Default::default()
                    }),
                    Filter::empty(),
                    Filter::MovementPath {
                        range: 2,
                        unit: UnitRef::Key(minion),
                        pass_through: false,
                    },
                ],
            )),
        ),
        active_if(
            dest,
            MoveUnit {
                unit: UnitRef::Key(minion),
                destination_key: dest,
                range: 2,
                ..Default::default()
            },
        ),
    ]
}

/// Charm, Control, Dominate: before or after the movement, may move an enemy minion in the radius
/// up to 2 spaces. Dominate ignores the heavy minion's immunity.
fn charm(
    play: &Play,
    stats: CardStats,
    (before, after): (&'static str, &'static str),
    types: &'static [MinionType],
) -> Vec<Frame> {
    let ignore_immunity = types.contains(&MinionType::Heavy);
    let select = |prompt: &'static str, key: Key| SelectStep {
        skip_immunity_filter: ignore_immunity,
        ..SelectStep::unit(
            prompt,
            key,
            vec![
                Filter::within(stats.radius.unwrap_or(0)),
                Filter::enemy(),
                Filter::MinionTypes(types),
            ],
        )
    };
    let mut steps = vec![optional(select(before, Key::CharmedMinion))];
    steps.extend(move_minion(Key::CharmedMinion, Key::CharmDest));
    steps.push(MoveSequence::new(play.hero, stats.primary_value, Key::TargetHex).into());
    steps.push(skip_if(
        Key::CharmedMinion,
        optional(select(after, Key::CharmedMinionAfter)),
    ));
    steps.extend(move_minion(Key::CharmedMinionAfter, Key::CharmDestAfter));
    steps
}

/// Final Embrace and Constrict: at the end of the round (before the minion battle), defeats an
/// enemy minion of these types next to you.
fn end_of_round_defeat(
    play: &Play,
    prompt: &'static str,
    types: &'static [MinionType],
    victim: Key,
) -> Vec<Frame> {
    let effect = ActiveEffect {
        is_active: true,
        finishing_steps: vec![
            SelectStep::unit(
                prompt,
                victim,
                vec![
                    Filter::enemy(),
                    Filter::MinionTypes(types),
                    Filter::within(1),
                ],
            )
            .into(),
            active_if(
                victim,
                Step::DefeatUnit {
                    victim: UnitRef::Key(victim),
                    killer: Some(play.me),
                    assist_multiplier: 1,
                },
            ),
        ],
        ..ActiveEffect::new(
            EffectType::DelayedTrigger,
            EffectScope {
                shape: Shape::Point,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisRound,
        )
    };
    vec![create_effect_step(play.card, effect)]
}

/// Devoted Followers and Fresh Converts: with an enemy (or enemy minion) next to you, may
/// retrieve a discarded card.
fn adjacent_retrieve(mut filters: Vec<Filter>, count: Key, has: Key) -> Vec<Frame> {
    filters.splice(0..0, [Filter::within(1), Filter::enemy()]);
    vec![
        CountStep::units(filters, count).into(),
        Step::CheckContextCondition {
            input_key: count,
            operator: Comparison::Ge,
            threshold: 1,
            output_key: has,
        }
        .into(),
        active_if(
            has,
            optional(SelectStep::card(
                "Select a discarded card to retrieve",
                Key::RetrievedCard,
                CardContainer::Discard,
            )),
        ),
        active_if(
            Key::RetrievedCard,
            Step::RetrieveCard {
                card_key: Key::RetrievedCard,
                hero_key: None,
            },
        ),
    ]
}

/// Turn into Statues, Petrifying Stare, Stone Gaze: next turn, the enemy heroes in the
/// radius count as terrain and cannot move.
fn petrify(play: &Play, stats: CardStats) -> Vec<Frame> {
    let effect = ActiveEffect {
        restrictions: [Action::Movement, Action::FastTravel].into(),
        is_active: true,
        ..ActiveEffect::new(
            EffectType::Petrify,
            EffectScope {
                shape: Shape::Radius,
                range: stats.radius.unwrap_or(0),
                origin: Some(play.me),
                affects: AffectsFilter::EnemyHeroes,
            },
            DurationType::NextTurn,
        )
    };
    vec![create_effect_step(play.card, effect)]
}

#[derive(Debug)]
pub struct Xargatha;

impl HeroEffects for Xargatha {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let (damage, range) = (stats.primary_value, stats.range);
        let steps = match id {
            "cleave" => vec![
                AttackSequence::new(damage, 1).into(),
                MayRepeat::once(vec![
                    AttackSequence {
                        target_filters: different_hero(),
                        ..AttackSequence::new(damage, 1)
                    }
                    .into(),
                ])
                .into(),
            ],
            "threatening_slash" => adjacent_slash(damage, 1),
            "deadly_swipe" => adjacent_slash(damage, 2),
            "lethal_spin" => adjacent_slash(damage, 3),
            "long_thrust" => thrust(damage, range, Vec::new()),
            "rapid_thrusts" => {
                let mut steps = thrust(damage, range, Vec::new());
                steps.push(MayRepeat::once(thrust(damage, range, different_hero())).into());
                steps
            }
            "sirens_call" => vec![
                SelectStep::unit(
                    "Select an enemy unit not adjacent to you and in range.",
                    Key::SirensCallTarget,
                    vec![
                        Filter::enemy(),
                        Filter::range(Some(2), Some(range)),
                        Filter::CanBeMovedByActor,
                    ],
                )
                .into(),
                optional(SelectStep::hex(
                    "Select a space adjacent to you to move the target to.",
                    Key::SirensCallDest,
                    vec![
                        Filter::within(1),
                        Filter::empty(),
                        Filter::MovementPath {
                            range: 3,
                            unit: UnitRef::Key(Key::SirensCallTarget),
                            pass_through: false,
                        },
                    ],
                )),
                active_if(
                    Key::SirensCallDest,
                    MoveUnit {
                        unit: UnitRef::Key(Key::SirensCallTarget),
                        destination_key: Key::SirensCallDest,
                        range: 3,
                        ..Default::default()
                    },
                ),
            ],
            "charm" => charm(
                play,
                stats,
                (
                    "Select an enemy ranged minion in radius (or skip to select after movement instead)",
                    "Select an enemy ranged minion in radius",
                ),
                RANGED,
            ),
            "control" => charm(
                play,
                stats,
                (
                    "Select an enemy ranged or melee minion in radius (or skip to select after movement instead)",
                    "Select an enemy ranged or melee minion in radius",
                ),
                RANGED_MELEE,
            ),
            "dominate" => charm(
                play,
                stats,
                (
                    "Select an enemy minion in radius (or skip to select after movement instead)",
                    "Select an enemy minion in radius",
                ),
                ANY_MINION,
            ),
            "final_embrace" => end_of_round_defeat(
                play,
                "Select enemy melee or ranged minion to defeat (Final Embrace)",
                MELEE_RANGED,
                Key::FinalEmbraceVictim,
            ),
            "constrict" => end_of_round_defeat(
                play,
                "Select enemy melee minion to defeat (Constrict)",
                MELEE,
                Key::ConstrictVictim,
            ),
            "devoted_followers" => {
                adjacent_retrieve(Vec::new(), Key::AdjacentEnemyCount, Key::HasAdjacentEnemy)
            }
            "fresh_converts" => adjacent_retrieve(
                vec![Filter::UnitType(UnitKind::Minion)],
                Key::AdjacentMinionCount,
                Key::HasAdjacentMinion,
            ),
            "turn_into_statues" | "petrifying_stare" | "stone_gaze" => petrify(play, stats),
            "metamorphosis" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }
}
