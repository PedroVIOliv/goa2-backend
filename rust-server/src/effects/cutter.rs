//! Cutter's effects. Reference: `goa2/scripts/cutter_effects.py`.
//!
//! Forced discard (Bombardment, Brace for Impact), swapping places with a minion, the enemy who
//! chooses between being placed and giving coins (with the solo victory of A Fistful of Coins), shot with
//! retreat, charge with attack, the Grappling Bolt, the Walk the Plank and the ultimate (Legend of the
//! Skies), which redoes the primary action of the previous turn's card.

use super::prelude::*;
use crate::data::Trigger;
use crate::domain::state::CardId;

fn condition(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// `RangeFilter(origin_hex_key=CountMatchFilter.ORIGIN_HEX_KEY, min_range=1, max_range=1)`: the
/// candidate's neighboring tiles, without itself.
fn around_candidate() -> Filter {
    Filter::Range(RangeFilter {
        min: Some(1),
        max: Some(1),
        origin_hex_key: Some(Key::CmfOriginHex),
        ..Default::default()
    })
}

/// `_bombardment_select`: an enemy hero in the radius, out of 1 tile range of Cutter and next to
/// another enemy unit.
fn bombardment_select(output_key: Key, radius: Option<i32>, exclude: Option<Key>) -> Frame {
    let mut filters = vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::enemy(),
        Filter::range(Some(2), radius),
        Filter::count_match(vec![Filter::enemy(), around_candidate()], 1),
    ];
    if let Some(key) = exclude {
        filters.push(Filter::ExcludeIdentity {
            exclude_self: true,
            exclude_keys: vec![key],
        });
    }
    SelectStep::unit("Select an enemy hero to make discard", output_key, filters).into()
}

/// `_BombardmentEffect`: Bombardment and Barrage (no repeat), Broadside (may repeat on another).
fn bombardment(repeat: bool, stats: CardStats) -> Vec<Frame> {
    let mut steps = vec![
        bombardment_select(Key::BombardTarget1, stats.radius, None),
        Step::ForceDiscard {
            victim_key: Key::BombardTarget1,
            immunity_source: None,
        }
        .into(),
    ];
    if repeat {
        steps.push(
            MayRepeat {
                prompt: "Bombard a different enemy hero? ({}/{} done)",
                ..MayRepeat::once(vec![
                    bombardment_select(
                        Key::BombardTarget2,
                        stats.radius,
                        Some(Key::BombardTarget1),
                    ),
                    Step::ForceDiscard {
                        victim_key: Key::BombardTarget2,
                        immunity_source: None,
                    }
                    .into(),
                ])
            }
            .into(),
        );
    }
    steps
}

/// `_OutmaneuverEffect`: swaps places with an enemy minion in the radius and may push it up to
/// `nudge` tiles.
fn outmaneuver(me: EntityId, nudge: i32, stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select an enemy minion to swap with",
            Key::SwapMinion,
            vec![
                Filter::UnitType(UnitKind::Minion),
                Filter::enemy(),
                Filter::range(None, stats.radius),
            ],
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(me),
            unit_b: UnitRef::Key(Key::SwapMinion),
        }
        .into(),
        optional(SelectStep::hex(
            Prompt::with("You may move that minion up to {} spaces", &[V::Int(nudge)]),
            Key::NudgeDest,
            vec![
                Filter::MovementPath {
                    range: nudge,
                    unit: UnitRef::Key(Key::SwapMinion),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            Key::NudgeDest,
            MoveUnit {
                unit: UnitRef::Key(Key::SwapMinion),
                destination_key: Key::NudgeDest,
                range: nudge,
                ..Default::default()
            },
        ),
    ]
}

/// `_CoinChoiceEffect`: Cutter chooses an enemy hero in the radius and that hero's player chooses between being
/// placed by Cutter and giving `coins` coins to Cutter (with `solo_win`, 13 coins win alone).
fn coin_choice(me: EntityId, coins: u8, solo_win: bool, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius;
    let give = if coins == 2 {
        "Give the enemy 2 coins"
    } else {
        "Give the enemy 3 coins"
    };
    let mut steps = vec![
        SelectStep::unit(
            "Select an enemy hero in radius",
            Key::CoinTarget,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::range(None, radius),
            ],
        )
        .into(),
        SelectStep {
            context_hero: Some(HeroRef::Key(Key::CoinTarget)),
            override_player: Some(HeroRef::Key(Key::CoinTarget)),
            ..SelectStep::number(
                "Choose one",
                Key::CoinChoice,
                &[(1, "Be placed by the enemy"), (2, give)],
            )
        }
        .into(),
        condition(Key::CoinChoice, 1, Key::ChosePlace),
        active_if(
            Key::ChosePlace,
            SelectStep::hex(
                "Place that hero in a space in radius",
                Key::PlaceDest,
                vec![Filter::range(None, radius), Filter::empty()],
            ),
        ),
        active_if(
            Key::PlaceDest,
            Step::PlaceUnit {
                unit: UnitRef::Key(Key::CoinTarget),
                destination_key: Key::PlaceDest,
                target_hex: None,
            },
        ),
        condition(Key::CoinChoice, 2, Key::ChoseCoins),
        Step::SetContextFlag {
            key: Key::SelfHero,
            value: Val::Entity(me),
        }
        .into(),
        active_if(
            Key::ChoseCoins,
            Step::GainCoins {
                hero_key: Key::SelfHero,
                amount: coins,
            },
        ),
    ];
    if solo_win {
        steps.push(active_if(
            Key::ChoseCoins,
            Step::CheckSoloWin {
                hero_key: Key::SelfHero,
                threshold: 13,
            },
        ));
    }
    steps
}

/// `_BraceChargeEffect`: charge in a straight line, ignoring obstacles, to a tile next to
/// an enemy hero; he discards.
fn brace_charge(me: EntityId, min_dist: i32, max_dist: i32) -> Vec<Frame> {
    vec![
        SelectStep::hex(
            "Charge in a straight line to a space adjacent to an enemy hero",
            Key::ChargeDest,
            vec![
                Filter::range(Some(min_dist), Some(max_dist)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::StraightLinePath {
                    origin: Some(me),
                    origin_key: None,
                    pass_through: true,
                },
                Filter::empty(),
                Filter::Adjacency(&[Tag::Enemy, Tag::Hero]),
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::ChargeDest,
            range: max_dist,
            pass_through: true,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
        SelectStep::unit(
            "Select the adjacent enemy hero to make discard",
            Key::ChargeVictim,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(1),
            ],
        )
        .into(),
        Step::ForceDiscard {
            victim_key: Key::ChargeVictim,
            immunity_source: None,
        }
        .into(),
    ]
}

/// `_TumbleShotEffect` (Evasive Shot, Tumble Shot): ranged attack in a straight line and optional
/// retreat in the opposite direction, which the `away_ref` tile (one past Cutter, away from the target) defines
/// before the attack, so it holds even if the target dies.
fn tumble_shot(me: EntityId, retreat: i32, stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Target a unit in range and in a straight line",
            Key::TumbleVictim,
            vec![
                Filter::enemy(),
                Filter::within(stats.range),
                Filter::InStraightLine { origin: Some(me) },
            ],
        )
        .into(),
        Step::SetContextFlag {
            key: Key::TumbleSelf,
            value: Val::Entity(me),
        }
        .into(),
        Step::ComputeHex {
            origin_key: Some(Key::TumbleVictim),
            target_key: Key::TumbleSelf,
            scale: 1,
            output_key: Key::AwayRef,
        }
        .into(),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::TumbleVictim),
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
        optional(SelectStep::hex(
            Prompt::with(
                "You may move up to {} spaces in the opposite direction",
                &[V::Int(retreat)],
            ),
            Key::RetreatDest,
            vec![
                Filter::within(retreat),
                Filter::SameDirectionFromOrigin {
                    origin: UnitRef::Actor,
                    origin_hex_key: None,
                    reference_key: Key::AwayRef,
                },
                Filter::StraightLinePath {
                    origin: Some(me),
                    origin_key: None,
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            Key::RetreatDest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::RetreatDest,
                range: retreat,
                force_straight_line: true,
                ..Default::default()
            },
        ),
    ]
}

/// `_ChargeAttackEffect` (Daring Strike, Bold Thrust, Fearless Lunge): choice between walking in a
/// straight line and attacking (+2) a hero ahead, or attacking a unit next to you.
fn charge_attack(me: EntityId, max_charge: i32, stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Choose one",
            Key::ChargeChoice,
            &[
                (1, "Charge + attack a hero ahead"),
                (2, "Attack adjacent unit"),
            ],
        )
        .into(),
        condition(Key::ChargeChoice, 1, Key::ChoseCharge),
        Step::RecordHex {
            unit: UnitRef::Id(me),
            output_key: Key::ChargeOrigin,
        }
        .into(),
        active_if(
            Key::ChoseCharge,
            SelectStep::hex(
                "Move in a straight line",
                Key::ChargeDest,
                vec![
                    Filter::range(Some(1), Some(max_charge)),
                    Filter::InStraightLine { origin: Some(me) },
                    Filter::StraightLinePath {
                        origin: Some(me),
                        origin_key: None,
                        pass_through: false,
                    },
                    Filter::empty(),
                ],
            ),
        ),
        active_if(
            Key::ChargeDest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::ChargeDest,
                range: max_charge,
                force_straight_line: true,
                ..Default::default()
            },
        ),
        active_if(
            Key::ChargeDest,
            SelectStep::unit(
                "Target a hero in the direction of the move.",
                Key::ChargeVictim,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(1),
                    Filter::SameDirectionFromOrigin {
                        origin: UnitRef::Actor,
                        origin_hex_key: Some(Key::ChargeOrigin),
                        reference_key: Key::ChargeDest,
                    },
                ],
            ),
        ),
        active_if(
            Key::ChargeVictim,
            AttackSequence {
                target_id_key: Some(Key::ChargeVictim),
                ..AttackSequence::new(stats.primary_value + 2, 1)
            },
        ),
        condition(Key::ChargeChoice, 2, Key::ChoseAdjacent),
        active_if(
            Key::ChoseAdjacent,
            AttackSequence::new(stats.primary_value, 1),
        ),
    ]
}

/// The card in the previous turn's slot (`hero.card_in_turn_slot(state.turn - 1)`), if any.
fn previous_slot_card(play: &Play) -> Option<CardId> {
    let slot = (play.st.turn as usize).checked_sub(2)?;
    play.st.heroes[play.hero as usize]
        .played
        .get(slot)
        .copied()
        .flatten()
}

#[derive(Debug)]
pub struct Cutter;

impl HeroEffects for Cutter {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "bombardment" | "barrage" => bombardment(false, stats),
            "broadside" => bombardment(true, stats),
            "outmaneuver" => outmaneuver(me, 2, stats),
            "outsmart" => outmaneuver(me, 3, stats),
            "x_marks_the_spot" => coin_choice(me, 2, false, stats),
            "a_fistful_of_coins" => coin_choice(me, 3, true, stats),
            "brace_for_impact" => brace_charge(me, 3, 3),
            "ramming_speed" => brace_charge(me, 3, 4),
            "crashland" => brace_charge(me, 3, 5),
            "evasive_shot" => tumble_shot(me, 2, stats),
            "tumble_shot" => tumble_shot(me, 3, stats),
            "daring_strike" => charge_attack(me, 1, stats),
            "bold_thrust" => charge_attack(me, 2, stats),
            "fearless_lunge" => charge_attack(me, 3, stats),
            "grappling_bolt" => vec![
                SelectStep::hex(
                    "Target an obstacle in range and in a straight line",
                    Key::GrappleTarget,
                    vec![
                        Filter::range(Some(1), Some(stats.range)),
                        Filter::InStraightLine { origin: Some(me) },
                        Filter::ClearLineOfSight {
                            blocked_by_units: true,
                            blocked_by_terrain: true,
                            blocked_by_obstacles: true,
                            origin: UnitRef::Id(me),
                        },
                        Filter::Obstacle {
                            is_obstacle: true,
                            exclude: None,
                            exclude_key: None,
                        },
                    ],
                )
                .into(),
                Step::MoveTowardTarget {
                    target_hex_key: Key::GrappleTarget,
                    unit: UnitRef::Actor,
                }
                .into(),
            ],
            "walk_the_plank" => vec![
                SelectStep::number(
                    "Choose one",
                    Key::PlankChoice,
                    &[
                        (1, "Push an adjacent enemy hero"),
                        (2, "Defeat an adjacent minion"),
                    ],
                )
                .into(),
                condition(Key::PlankChoice, 1, Key::ChosePush),
                active_if(
                    Key::ChosePush,
                    SelectStep::unit(
                        "Push which adjacent enemy hero?",
                        Key::PlankVictim,
                        vec![
                            Filter::UnitType(UnitKind::Hero),
                            Filter::enemy(),
                            Filter::within(1),
                        ],
                    ),
                ),
                active_if(
                    Key::PlankVictim,
                    Step::RecordHex {
                        unit: UnitRef::Key(Key::PlankVictim),
                        output_key: Key::PlankBefore,
                    },
                ),
                active_if(
                    Key::PlankVictim,
                    SelectStep::number(
                        "Push how far?",
                        Key::PushDist,
                        &[(0, ""), (1, ""), (2, ""), (3, ""), (4, "")],
                    ),
                ),
                active_if(
                    Key::PlankVictim,
                    Step::PushUnit {
                        target_key: Key::PlankVictim,
                        distance_key: Some(Key::PushDist),
                        distance: 1,
                        collision_key: None,
                        source_key: None,
                        ignore_obstacles: false,
                    },
                ),
                Step::CheckZoneChange {
                    unit_key: Key::PlankVictim,
                    before_hex_key: Key::PlankBefore,
                    output_key: Key::CrossedZone,
                }
                .into(),
                active_if(
                    Key::CrossedZone,
                    Step::ForceDiscardOrDefeat {
                        victim_key: Key::PlankVictim,
                        immunity_source: None,
                    },
                ),
                condition(Key::PlankChoice, 2, Key::ChoseDefeat),
                active_if(
                    Key::ChoseDefeat,
                    SelectStep::unit(
                        "Defeat which adjacent minion?",
                        Key::PlankMinion,
                        vec![
                            Filter::UnitType(UnitKind::Minion),
                            Filter::enemy(),
                            Filter::within(1),
                        ],
                    ),
                ),
                // No `active_if_key` in Python: with no minion chosen, the step does nothing.
                Step::DefeatUnit {
                    victim: UnitRef::Key(Key::PlankMinion),
                    killer: Some(me),
                    assist_multiplier: 1,
                }
                .into(),
            ],
            // The ultimate is passive: it has no steps.
            "legend_of_the_skies" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// Legend of the Skies: only with a card in the previous turn's slot.
    fn should_offer_passive(&self, id: &str, play: &Play, trigger: Trigger) -> Option<bool> {
        if id != "legend_of_the_skies" {
            return None;
        }
        Some(trigger == Trigger::AfterPrimaryAction && previous_slot_card(play).is_some())
    }

    /// Legend of the Skies: redoes the primary action of the previous turn's card.
    fn passive_steps(&self, id: &str, play: &Play, _trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "legend_of_the_skies" {
            return None;
        }
        let Some(prev) = previous_slot_card(play) else {
            return Some(Vec::new());
        };
        Some(vec![
            Step::SetContextFlag {
                key: Key::UltPrevCardId,
                value: Val::Card(prev),
            }
            .into(),
            Step::PerformPrimaryAction {
                card_key: Key::UltPrevCardId,
                hero: Some(play.hero),
                exclude_target_key: None,
            }
            .into(),
        ])
    }
}
