//! Silverarrow's effects. Reference: `goa2/scripts/silverarrow_effects.py`.
//!
//! Shots at maximum range (Rain of Arrows repeats without asking), a shot at an isolated target, root
//! zones, end-of-turn sentinels, dragging and dancing, card gift, fast travel after
//! the shot, the Trailblazer (a movement aura that ignores obstacles) and the ultimate Wild Hunt.

use super::prelude::*;
use crate::domain::rules_version;

fn condition(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// `AttackSequenceStep(is_ranged=True, ...)` with the target filters.
fn shot(stats: CardStats, filters: Vec<Filter>) -> AttackSequence {
    AttackSequence {
        is_ranged: true,
        target_filters: filters,
        ..AttackSequence::new(stats.primary_value, stats.range)
    }
}

/// `RangeFilter(min_range=r, max_range=r)`: exactly at maximum range.
fn at_max_range(stats: CardStats) -> Filter {
    Filter::range(Some(stats.range), Some(stats.range))
}

/// Clear Shot, Opportunity Shot, Snap Shot: a unit with no other next to it, or a unit
/// next to Silverarrow.
fn isolated_snipe(stats: CardStats) -> Vec<Frame> {
    let isolated = Filter::CountMatch {
        sub_filters: vec![Filter::Range(RangeFilter {
            min: Some(1),
            max: Some(1),
            origin_hex_key: Some(Key::CmfOriginHex),
            ..Default::default()
        })],
        min_count: 0,
        max_count: Some(0),
        include_tokens: false,
    };
    vec![shot(stats, vec![Filter::Or(vec![isolated, Filter::within(1)])]).into()]
}

/// `RainOfArrowsEffect`: from `SHARED_ACTION_LIFECYCLE` each repeat is an action, and none is asked about,
/// because the choice is already the target selection; before, the two repeats are steps of the one list.
fn rain_of_arrows(play: &Play, stats: CardStats) -> Vec<Frame> {
    let dmg_shot = |target: Key| AttackSequence {
        target_id_key: Some(target),
        ..shot(stats, Vec::new())
    };
    let enemy_at_max = |kind: UnitKind, excluded: &[Key]| {
        vec![
            Filter::UnitType(kind),
            Filter::enemy(),
            at_max_range(stats),
            Filter::ExcludeIdentity {
                exclude_self: true,
                exclude_keys: excluded.to_vec(),
            },
        ]
    };
    let hero_shot = vec![
        SelectStep::unit(
            "Select a different enemy hero at maximum range",
            Key::RainVictim2,
            enemy_at_max(UnitKind::Hero, &[Key::RainVictim1]),
        )
        .into(),
        active_if(Key::RainVictim2, dmg_shot(Key::RainVictim2)),
    ];
    let minion_shot = vec![
        optional(SelectStep::unit(
            "You may target a different enemy minion at maximum range",
            Key::RainVictim3,
            enemy_at_max(UnitKind::Minion, &[Key::RainVictim1, Key::RainVictim2]),
        )),
        active_if(Key::RainVictim3, dmg_shot(Key::RainVictim3)),
    ];
    let repeat = |steps| MayRepeat {
        ask: false,
        ..MayRepeat::once(steps)
    };
    let mut steps = vec![
        AttackSequence {
            target_output_key: Some(Key::RainVictim1),
            ..shot(stats, vec![at_max_range(stats)])
        }
        .into(),
        Step::CheckUnitType {
            unit: UnitRef::Key(Key::RainVictim1),
            expected: UnitKind::Hero,
            output_key: Key::RainFirstIsHero,
        }
        .into(),
        condition(Key::RainFirstIsHero, 1, Key::RainFirstWasHero),
    ];
    if !play
        .game
        .rules_since(rules_version::SHARED_ACTION_LIFECYCLE)
    {
        return rain_of_arrows_before_repeats(steps, hero_shot, minion_shot);
    }
    steps.extend([
        active_if(Key::RainFirstWasHero, repeat(hero_shot)),
        active_if(Key::RainVictim2, repeat(minion_shot)),
    ]);
    steps
}

/// Rain of Arrows before `SHARED_ACTION_LIFECYCLE`: one list, the repeats' first choice gated by the key
/// that the template gates now (`rain_first_was_hero`, `rain_victim_2`).
#[cold]
#[inline(never)]
fn rain_of_arrows_before_repeats(
    mut steps: Vec<Frame>,
    hero_shot: Vec<Frame>,
    minion_shot: Vec<Frame>,
) -> Vec<Frame> {
    for (gate, shot) in [
        (Key::RainFirstWasHero, hero_shot),
        (Key::RainVictim2, minion_shot),
    ] {
        let mut shot = shot.into_iter();
        if let Some(choice) = shot.next() {
            steps.push(active_if(gate, choice));
        }
        steps.extend(shot);
    }
    steps
}

/// `_RootZoneEffect`: enemies in the radius do not fast travel nor move more than 1 tile with a
/// movement action, this turn.
fn root_zone(play: &Play, stats: CardStats) -> Vec<Frame> {
    let scope = EffectScope {
        shape: Shape::Radius,
        range: stats.radius.unwrap_or(0),
        origin: Some(play.me),
        affects: AffectsFilter::EnemyHeroes,
    };
    let effect = ActiveEffect {
        max_value: Some(1),
        limit_actions_only: true,
        restrictions: [Action::FastTravel].into(),
        ..ActiveEffect::new(EffectType::MovementZone, scope, DurationType::ThisTurn)
    };
    vec![create_effect_step(play.card, effect)]
}

/// `_sentinel_finishing_steps` inside a DELAYED_TRIGGER: at the end of the turn, an enemy hero in the
/// radius discards a card (or, with `defeat_on_fail`, is defeated if unable).
fn sentinel(play: &Play, stats: CardStats, defeat_on_fail: bool) -> Vec<Frame> {
    let victim = Key::SentinelVictim;
    let finishing = vec![
        optional(SelectStep::unit(
            "End of turn — select an enemy hero in radius",
            victim,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::Range(RangeFilter {
                    max: Some(stats.radius.unwrap_or(0)),
                    origin: UnitRef::Id(play.me),
                    ..Default::default()
                }),
            ],
        )),
        if defeat_on_fail {
            Step::ForceDiscardOrDefeat {
                victim_key: victim,
                immunity_source: None,
            }
            .into()
        } else {
            Step::ForceDiscard {
                victim_key: victim,
                immunity_source: None,
            }
            .into()
        },
    ];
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

/// `_drag_and_dance_steps`: moves an adjacent enemy up to `max_drag` tiles and, if it moved, walks in a
/// straight line up to that distance.
fn drag_and_dance(me: EntityId, max_drag: i32) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select an adjacent enemy unit to move",
            Key::DragTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
        active_if(
            Key::DragTarget,
            Step::RecordHex {
                unit: UnitRef::Key(Key::DragTarget),
                output_key: Key::DragStartHex,
            },
        ),
        active_if(
            Key::DragTarget,
            SelectStep::hex(
                "Select destination for the enemy unit",
                Key::DragDest,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(max_drag),
                        origin: UnitRef::Key(Key::DragTarget),
                        ..Default::default()
                    }),
                    Filter::empty(),
                    Filter::MovementPath {
                        range: max_drag,
                        unit: UnitRef::Key(Key::DragTarget),
                        pass_through: false,
                    },
                ],
            ),
        ),
        active_if(
            Key::DragDest,
            MoveUnit {
                unit: UnitRef::Key(Key::DragTarget),
                destination_key: Key::DragDest,
                range: max_drag,
                ..Default::default()
            },
        ),
        active_if(
            Key::DragDest,
            Step::ComputeDistance {
                unit: UnitRef::Key(Key::DragTarget),
                other: UnitRef::Actor,
                hex_key: Some(Key::DragStartHex),
                output_key: Key::DragDistanceMoved,
            },
        ),
        active_if(
            Key::DragDistanceMoved,
            optional(SelectStep::hex(
                "You may move in a straight line",
                Key::DanceDest,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(0),
                        max_key: Some(Key::DragDistanceMoved),
                        origin: UnitRef::Id(me),
                        ..Default::default()
                    }),
                    Filter::InStraightLine { origin: Some(me) },
                    Filter::StraightLinePath {
                        origin: Some(me),
                        origin_key: None,
                        pass_through: false,
                    },
                    Filter::empty(),
                ],
            )),
        ),
        active_if(
            Key::DanceDest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::DanceDest,
                range: max_drag,
                force_straight_line: true,
                ..Default::default()
            },
        ),
    ]
}

/// `DisorientEffect`: moves an adjacent enemy 1 tile and, if it moved, Silverarrow may move 1.
fn disorient(me: EntityId) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select an adjacent enemy unit to move 1 space",
            Key::DisorientTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
        active_if(
            Key::DisorientTarget,
            SelectStep::hex(
                "Select destination for the enemy unit",
                Key::DisorientDest,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(1),
                        origin: UnitRef::Key(Key::DisorientTarget),
                        ..Default::default()
                    }),
                    Filter::empty(),
                ],
            ),
        ),
        active_if(
            Key::DisorientDest,
            MoveUnit {
                unit: UnitRef::Key(Key::DisorientTarget),
                destination_key: Key::DisorientDest,
                range: 1,
                ..Default::default()
            },
        ),
        active_if(
            Key::DisorientDest,
            optional(SelectStep::hex(
                "You may move 1 space",
                Key::DisorientSelfDest,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(1),
                        origin: UnitRef::Id(me),
                        ..Default::default()
                    }),
                    Filter::empty(),
                ],
            )),
        ),
        active_if(
            Key::DisorientSelfDest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::DisorientSelfDest,
                range: 1,
                ..Default::default()
            },
        ),
    ]
}

/// `_GiftRetrieveEffect`: a hero in the radius (friend or enemy) may retrieve a card from the
/// discard and, if it retrieved, gains `coins` coins.
fn gift_retrieve(stats: CardStats, coins: u8) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select a hero in radius to gift a card retrieval",
            Key::GiftHero,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::range(None, stats.radius),
            ],
        )
        .into(),
        active_if(
            Key::GiftHero,
            optional(SelectStep {
                context_hero: Some(HeroRef::Key(Key::GiftHero)),
                override_player: Some(HeroRef::Key(Key::GiftHero)),
                ..SelectStep::card(
                    "Select a discarded card to retrieve",
                    Key::GiftCard,
                    CardContainer::Discard,
                )
            }),
        ),
        active_if(
            Key::GiftCard,
            Step::RetrieveCard {
                card_key: Key::GiftCard,
                hero_key: Some(Key::GiftHero),
            },
        ),
        active_if(
            Key::GiftCard,
            Step::GainCoins {
                hero_key: Key::GiftHero,
                amount: coins,
            },
        ),
    ]
}

#[derive(Debug)]
pub struct Silverarrow;

impl HeroEffects for Silverarrow {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "clear_shot" | "opportunity_shot" | "snap_shot" => isolated_snipe(stats),
            "long_shot" => vec![shot(stats, vec![at_max_range(stats)]).into()],
            "rain_of_arrows" => rain_of_arrows(play, stats),
            "grappling_branches" | "entangling_vines" | "grasping_roots" => root_zone(play, stats),
            "treetop_sentinel" => sentinel(play, stats, true),
            "warning_shot" => sentinel(play, stats, false),
            "lead_astray" => drag_and_dance(me, 3),
            "divert_attention" => drag_and_dance(me, 2),
            "disorient" => disorient(me),
            "natures_blessing" => gift_retrieve(stats, 2),
            "fae_healing" => gift_retrieve(stats, 1),
            "shoot_and_scoot" => vec![
                shot(stats, vec![at_max_range(stats)]).into(),
                // "to an adjacent zone": the current zone is not its own neighbor.
                Step::FastTravelSequence {
                    unit: play.hero,
                    require_zone_change: true,
                    is_movement_action: false,
                }
                .into(),
            ],
            "trailblazer" => {
                let scope = EffectScope {
                    shape: Shape::Radius,
                    range: stats.radius.unwrap_or(0),
                    origin: Some(me),
                    affects: AffectsFilter::SelfAndFriendlyHeroes,
                };
                let effect = ActiveEffect {
                    grants_pass_through_obstacles: true,
                    ..ActiveEffect::new(
                        EffectType::MovementAuraZone,
                        scope,
                        DurationType::ThisRound,
                    )
                };
                vec![
                    Step::FastTravelSequence {
                        unit: play.hero,
                        require_zone_change: false,
                        is_movement_action: false,
                    }
                    .into(),
                    create_effect_step(play.card, effect),
                ]
            }
            // The ultimate is passive: it has no steps.
            "wild_hunt" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// Wild Hunt: Python does not override `should_offer_passive`, so it always applies.
    fn should_offer_passive(&self, id: &str, _play: &Play, _trigger: Trigger) -> Option<bool> {
        (id == "wild_hunt").then_some(true)
    }

    /// Wild Hunt: before each action, may move exactly 2 tiles in a straight line (effect, not
    /// movement action).
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "wild_hunt" {
            return None;
        }
        if trigger != Trigger::BeforeAction {
            return Some(Vec::new());
        }
        let me = play.me;
        Some(vec![
            optional(SelectStep::hex(
                "Wild Hunt: Select a straight-line destination",
                Key::WildHuntDest,
                vec![
                    Filter::Range(RangeFilter {
                        min: Some(2),
                        max: Some(2),
                        origin: UnitRef::Id(me),
                        ..Default::default()
                    }),
                    Filter::InStraightLine { origin: Some(me) },
                    Filter::StraightLinePath {
                        origin: Some(me),
                        origin_key: None,
                        pass_through: false,
                    },
                    Filter::empty(),
                ],
            )),
            active_if(
                Key::WildHuntDest,
                MoveUnit {
                    unit: UnitRef::Id(me),
                    destination_key: Key::WildHuntDest,
                    range: 2,
                    force_straight_line: true,
                    ..Default::default()
                },
            ),
        ])
    }
}
