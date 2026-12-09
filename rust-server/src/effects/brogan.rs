//! Brogan's effects. Reference: `goa2/scripts/brogan_effects.py`.

use super::prelude::*;

/// `ShieldEffect`/`FortifyEffect`: MINION_PROTECTION this round for the allied minions in the radius.
fn minion_protection(play: &Play, range: i32, colors: EnumSet<Color>) -> Frame {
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

/// `BulwarkEffect`: PLACEMENT_PREVENTION against enemy heroes, with this `affects`.
fn bulwark_effect(play: &Play, range: i32, affects: AffectsFilter) -> Frame {
    let scope = EffectScope {
        shape: Shape::Radius,
        range,
        origin: Some(play.me),
        affects,
    };
    let effect = ActiveEffect {
        displacement_blocks: [
            DisplacementType::Move,
            DisplacementType::Push,
            DisplacementType::Swap,
            DisplacementType::Place,
        ]
        .into(),
        ..ActiveEffect::new(
            EffectType::PlacementPrevention,
            scope,
            DurationType::ThisTurn,
        )
    };
    create_effect_step(play.card, effect)
}

/// Brutal Jab, Mighty Punch, Savage Kick: "Move up to N. Push an adjacent enemy unit or token
/// up to M spaces."
fn move_then_push(me: EntityId, move_range: i32, push: usize) -> Vec<Frame> {
    const PUSH_LABELS: [(i64, &str); 3] = [(0, "Don't Push"), (1, "Push 1"), (2, "Push 2")];
    vec![
        optional(SelectStep::hex(
            MOVE_TO,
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
            "Select adjacent enemy unit or token to push",
            Key::PushTargetId,
            vec![
                Filter::within(1),
                Filter::Or(vec![Filter::enemy(), Filter::UnitType(UnitKind::Token)]),
            ],
        )
        .into(),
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
            Step::PushUnit {
                target_key: Key::PushTargetId,
                distance_key: Some(Key::PushDistance),
                distance: 1,
                collision_key: None,
                source_key: None,
                ignore_obstacles: false,
            },
        ),
    ]
}

/// Mad Dash, Bullrush, Furious Charge: "Before the attack: move 2 to N spaces in a straight line to
/// a space adjacent to an enemy unit, and attack that unit."
fn charge(me: EntityId, key: Key, max: i32, damage: i32) -> Vec<Frame> {
    vec![
        SelectStep::hex(
            MOVE_TO,
            key,
            vec![
                Filter::range(Some(2), Some(max)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::ChargeAnchor { heroes_only: false },
                Filter::empty(),
                Filter::StraightLinePath {
                    origin: Some(me),
                    origin_key: None,
                    pass_through: false,
                },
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

/// Shield Bash and Counterattack: adjacent enemy hero who played an attack card this turn.
fn attacker_select(key: Key) -> Frame {
    optional(SelectStep::unit(
        "Select adjacent enemy hero who played an attack card this turn",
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

/// Throwing Axe and Throwing Spear: the mode (1 adjacent, 2 at range) and the melee branch.
/// `ranged` is the label of mode 2 and `discard` the discard text, which change from one to the other.
fn throwing_mode(
    hero: u8,
    melee_key: Key,
    damage: i32,
    ranged: &'static str,
    discard: &'static str,
) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Choose attack mode",
            Key::AttackChoice,
            &[(1, "Attack Adjacent"), (2, ranged)],
        )
        .into(),
        condition(Key::AttackChoice, Comparison::Eq, 1, Key::ChoseMelee),
        condition(Key::AttackChoice, Comparison::Eq, 2, Key::ChoseRanged),
        active_if(
            Key::ChoseMelee,
            SelectStep::unit(
                "Select adjacent unit to attack",
                melee_key,
                vec![Filter::within(1), Filter::enemy()],
            ),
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
            optional(SelectStep::card(
                discard,
                Key::DiscardForRange,
                CardContainer::Hand,
            )),
        ),
        active_if(
            Key::DiscardForRange,
            Step::DiscardCard {
                card: CardRef::Key(Key::DiscardForRange),
                hero: HeroRef::Id(hero),
            },
        ),
    ]
}

/// War Drummer and Master Skald: an allied hero in range gains coins.
fn coins(range: i32, died: u8, otherwise: u8) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select friendly hero in range to gain coins",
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

const MOVE_TO: &str = "Select a space to move to";

/// Brogan's cards.
#[derive(Debug)]
pub struct Brogan;

impl HeroEffects for Brogan {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let Play { hero, me, .. } = *play;
        let damage = stats.primary_value;
        // Python's `stats.radius or N`: zero also falls back to the default.
        let radius_or = |n: i32| stats.radius.filter(|r| *r != 0).unwrap_or(n);
        let steps = match id {
            "brutal_jab" => move_then_push(me, 1, 1),
            "mighty_punch" => move_then_push(me, 1, 2),
            "savage_kick" => move_then_push(me, 2, 2),
            "onslaught" => vec![
                SelectStep::unit(
                    "Select adjacent unit to attack",
                    Key::VictimId,
                    vec![Filter::within(1), Filter::enemy()],
                )
                .into(),
                Step::RecordHex {
                    unit: UnitRef::Key(Key::VictimId),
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
                    immunity_source: None,
                }
                .into(),
            ],
            "counterattack" => vec![
                attacker_select(Key::CounterVictim),
                Step::ForceDiscardOrDefeat {
                    victim_key: Key::CounterVictim,
                    immunity_source: None,
                }
                .into(),
            ],
            "mad_dash" => charge(me, Key::DashDestination, 2, damage),
            "bullrush" => charge(me, Key::RushDestination, 3, damage),
            "furious_charge" => charge(me, Key::ChargeDestination, 4, damage),
            "throwing_axe" => {
                let mut steps = throwing_mode(
                    hero,
                    Key::MeeleeVictimId,
                    damage,
                    "Discard to Attack in Range",
                    "You may discard a card (for ranged attack)",
                );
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
                let mut steps = throwing_mode(
                    hero,
                    Key::MeleeVictimId,
                    damage,
                    "May Discard for Ranged Attack",
                    "You may discard a card",
                );
                steps.push(active_if(
                    Key::ChoseRanged,
                    Step::CountCards {
                        hero: UnitRef::Id(me),
                        card_container: CardContainer::Discard,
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
            // `BolsterEffect` inherits from `ShieldEffect`.
            "shield" | "bolster" => {
                vec![minion_protection(
                    play,
                    radius_or(1),
                    [Color::Silver].into(),
                )]
            }
            "fortify" => vec![minion_protection(
                play,
                radius_or(2),
                [Color::Gold, Color::Silver].into(),
            )],
            "war_drummer" => coins(stats.range, 3, 1),
            "master_skald" => coins(stats.range, 4, 2),
            "bulwark" => vec![
                optional(SelectStep::card(
                    "Select a discarded card to retrieve (optional)",
                    Key::RetrievedCard,
                    CardContainer::Discard,
                )),
                active_if(
                    Key::RetrievedCard,
                    Step::RetrieveCard {
                        card_key: Key::RetrievedCard,
                        hero_key: None,
                    },
                ),
                bulwark_effect(play, radius_or(0), AffectsFilter::FriendlyUnits),
                bulwark_effect(play, radius_or(0), AffectsFilter::SelfOnly),
            ],
            // The ultimate acts in the minion battle (`_one_man_army_bonus`); it has no steps.
            "one_man_army" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }
}
