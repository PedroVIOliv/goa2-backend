//! Hanu's effects. Reference: `goa2/scripts/hanu_effects.py`.

use super::prelude::*;
use super::{HeroEffects, optional_move_one};
use crate::domain::rules_version;
use crate::engine::filters::Tag;
use crate::engine::steps::utility::Comparison;

/// `_optional_self_move_1`: "you may move 1 space" after the effect.
fn move_after(steps: &mut Vec<Frame>, me: EntityId) {
    steps.extend(optional_move_one(me, Key::HanuMoveDest));
}

/// `_MonkeySwapEffect`: swap places of two allied units in the radius (Hanu is never one of them: the
/// unit selection removes whoever acts); Monkey Business then lets you move 1 space.
fn monkey_swap(me: EntityId, radius: Option<i32>, with_move: bool) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Select the first friendly unit to swap",
            Key::SwapA,
            vec![Filter::friendly(), Filter::range(None, radius)],
        )
        .into(),
        SelectStep::unit(
            "Select the second friendly unit to swap",
            Key::SwapB,
            vec![
                Filter::friendly(),
                Filter::range(None, radius),
                Filter::ExcludeIdentity {
                    exclude_self: true,
                    exclude_keys: vec![Key::SwapA],
                },
            ],
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Key(Key::SwapA),
            unit_b: UnitRef::Key(Key::SwapB),
        }
        .into(),
    ];
    if with_move {
        move_after(&mut steps, me);
    }
    steps
}

/// `_swap_with_enemy_hero_step`.
fn swap_with_enemy_hero(radius: Option<i32>, output_key: Key) -> SelectStep {
    SelectStep::unit(
        "Select an enemy hero to swap with",
        output_key,
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::enemy(),
            Filter::range(None, radius),
        ],
    )
}

/// `_EnemyHeroSwapEffect`: swap places with an enemy hero in the radius; See Nothing then lets you
/// move 1 space.
fn enemy_hero_swap(me: EntityId, radius: Option<i32>, with_move: bool) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        swap_with_enemy_hero(radius, Key::SwapEnemy).into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(me),
            unit_b: UnitRef::Key(Key::SwapEnemy),
        }
        .into(),
    ];
    if with_move {
        move_after(&mut steps, me);
    }
    steps
}

/// `_bullet_b_filters`: "a hero/minion next to an allied hero" (the `AdjacencyFilter` does not count
/// Hanu himself as an anchor); Trusted Sidekick also requires "and not next to you".
fn bullet_b_filters(kind: UnitKind, not_adjacent: bool) -> Vec<Filter> {
    let mut filters = vec![
        Filter::UnitType(kind),
        Filter::Adjacency(&[Tag::Friendly, Tag::Hero]),
    ];
    if not_adjacent {
        filters.push(Filter::range(Some(2), None));
    }
    filters
}

/// A Hanu attack: the damage, the range and the target filters.
fn attack(play: &Play, damage: i32, range: i32, filters: Vec<Filter>) -> AttackSequence {
    AttackSequence {
        is_ranged: play.game.cards[play.card as usize].is_ranged,
        target_filters: filters,
        ..AttackSequence::new(damage, range)
    }
}

/// `_AltTargetAttackEffect`: "choose one": a single attack whose target passes bullet A (next to you)
/// or B (in range, next to an allied hero).
fn alt_target_attack(play: &Play, stats: CardStats, bullet_b: UnitKind) -> Vec<Frame> {
    let range = if stats.range == 0 { 1 } else { stats.range };
    vec![
        attack(
            play,
            stats.primary_value,
            range,
            vec![Filter::Or(vec![
                Filter::range(None, Some(1)),
                Filter::And(bullet_b_filters(bullet_b, false)),
            ])],
        )
        .into(),
    ]
}

/// `_AltTargetBothAttackEffect`: "choose one or both, in any order": the order first, and
/// then an optional attack per bullet.
fn alt_target_both_attacks(
    play: &Play,
    stats: CardStats,
    bullet_b: UnitKind,
    not_adjacent: bool,
) -> Vec<Frame> {
    let range = if stats.range == 0 { 1 } else { stats.range };
    let damage = stats.primary_value;
    let a = |active: Key| active_if(active, optional(attack(play, damage, 1, Vec::new())));
    let b = |active: Key| {
        active_if(
            active,
            optional(attack(
                play,
                damage,
                range,
                bullet_b_filters(bullet_b, not_adjacent),
            )),
        )
    };
    vec![
        SelectStep::number(
            "Choose which attack to resolve first",
            Key::AtsOrder,
            &[
                (1, "Attack an adjacent unit first"),
                (2, "Attack a unit by your friendly hero first"),
            ],
        )
        .into(),
        condition(Key::AtsOrder, 1, Key::AtsAFirst),
        condition(Key::AtsOrder, 2, Key::AtsBFirst),
        a(Key::AtsAFirst),
        b(Key::AtsAFirst),
        b(Key::AtsBFirst),
        a(Key::AtsBFirst),
    ]
}

/// `CheckContextConditionStep(input_key=..., operator="==", threshold=..., output_key=...)`.
fn condition(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// `_CoDirectionalMoveEffect` (This Way! and That Way!): Hanu and an allied hero in the radius move the same
/// distance in the same direction, all or nothing. The ally chooses the distance; Hanu, the direction.
fn co_directional_move(me: EntityId, radius: Option<i32>, max_distance: i64) -> Vec<Frame> {
    let distances: Vec<(i64, &'static str)> = (1..=max_distance).map(|d| (d, "")).collect();
    vec![
        Step::SetContextFlag {
            key: Key::TwAnchor,
            value: Val::Entity(me),
        }
        .into(),
        SelectStep::unit(
            "Select a friendly hero to move with you",
            Key::TwPartner,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::friendly(),
                Filter::range(None, radius),
            ],
        )
        .into(),
        SelectStep {
            override_player: Some(HeroRef::Key(Key::TwPartner)),
            context_hero: Some(HeroRef::Key(Key::TwPartner)),
            ..SelectStep::number("Choose a distance to move", Key::TwDistance, &distances)
        }
        .into(),
        SelectStep::hex(
            "Choose a direction (both move the full distance)",
            Key::TwDest,
            vec![
                Filter::Range(RangeFilter {
                    min_key: Some(Key::TwDistance),
                    max_key: Some(Key::TwDistance),
                    origin: UnitRef::Key(Key::TwAnchor),
                    ..Default::default()
                }),
                Filter::InStraightLineFrom {
                    origin_key: Key::TwAnchor,
                },
                Filter::CoMoverValidHex {
                    anchor_key: Key::TwAnchor,
                    partner_key: Key::TwPartner,
                    ignore_path_obstacles: false,
                },
            ],
        )
        .into(),
        Step::CoDirectionalDrag {
            keys: [
                Key::TwAnchor,
                Key::TwPartner,
                Key::TwDest,
                Key::CoDragPartnerDest,
            ],
            ignore_path_obstacles: false,
            anchor_is_token: false,
        }
        .into(),
    ]
}

/// `_JourneyEffect`: swap with an enemy hero in the radius, who becomes immune for the turn, and schedule the
/// swap back for the end of it (Safe Travels then lets you move 1 space).
fn journey(play: &Play, radius: Option<i32>, with_move: bool) -> Vec<Frame> {
    vec![
        swap_with_enemy_hero(radius, Key::JourneyEnemy).into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(play.me),
            unit_b: UnitRef::Key(Key::JourneyEnemy),
        }
        .into(),
        Step::ScheduleJourneyReturn {
            enemy_key: Key::JourneyEnemy,
            move_after: with_move,
            card: play.card,
        }
        .into(),
    ]
}

/// Fight and Flight: attack a unit next to you; if it survives, flee 3 tiles in a straight line
/// (mandatory, if there is a way).
fn fight_and_flight(play: &Play, stats: CardStats) -> Vec<Frame> {
    let me = play.me;
    // Before `TARGET_DEFEAT_LOG` the target "survived" when the attack was blocked (`block_succeeded`
    // equal to 1), whatever happened to it.
    let survived_check: Vec<Frame> = if play.game.rules_since(rules_version::TARGET_DEFEAT_LOG) {
        vec![
            Step::CheckTargetDefeated {
                target_key: Key::FfVictim,
                output_key: Key::FfDefeated,
                by_actor: false,
            }
            .into(),
            condition(Key::FfDefeated, 0, Key::FfSurvived),
        ]
    } else {
        vec![condition(Key::BlockSucceeded, 1, Key::FfSurvived)]
    };
    let mut steps: Vec<Frame> = vec![
        AttackSequence {
            is_ranged: play.game.cards[play.card as usize].is_ranged,
            target_output_key: Some(Key::FfVictim),
            ..AttackSequence::new(stats.primary_value, 1)
        }
        .into(),
    ];
    steps.extend(survived_check);
    steps.extend([
        active_if(
            Key::FfSurvived,
            SelectStep::hex(
                "Flee: move 3 spaces in a straight line",
                Key::FfDest,
                vec![
                    Filter::range(Some(3), Some(3)),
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
            Key::FfDest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::FfDest,
                range: 3,
                force_straight_line: true,
                ..Default::default()
            },
        ),
    ]);
    steps
}

/// Hurry Up!: the not yet resolved card of a hero in range gets initiative 11, and, with
/// the ultimate, whoever plays it decides his action.
fn hurry_up(stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select a hero whose unresolved card gets Initiative 11",
            Key::HurryTarget,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::within(stats.range),
                Filter::HasUnresolvedCard,
            ],
        )
        .into(),
        Step::SetCardInitiative {
            hero_key: Key::HurryTarget,
            value: 11,
        }
        .into(),
        Step::ScheduleActionControl {
            hero_key: Key::HurryTarget,
        }
        .into(),
    ]
}

#[derive(Debug)]
pub struct Hanu;

impl HeroEffects for Hanu {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "monkey_trick" | "monkey_twist" => monkey_swap(me, stats.radius, false),
            "monkey_business" => monkey_swap(me, stats.radius, true),
            "hear_nothing" => enemy_hero_swap(me, stats.radius, false),
            "see_nothing" => enemy_hero_swap(me, stats.radius, true),
            "helping_hand" | "even_the_odds" => alt_target_attack(play, stats, UnitKind::Hero),
            "outnumber" => alt_target_attack(play, stats, UnitKind::Minion),
            "trusted_sidekick" => alt_target_both_attacks(play, stats, UnitKind::Hero, true),
            "pile_on" => alt_target_both_attacks(play, stats, UnitKind::Minion, false),
            "this_way" => co_directional_move(me, stats.radius, 2),
            "that_way" => co_directional_move(me, stats.radius, 3),
            "unexpected_journey" | "there_and_back_again" => journey(play, stats.radius, false),
            "safe_travels" => journey(play, stats.radius, true),
            "fight_and_flight" => fight_and_flight(play, stats),
            "hurry_up" => hurry_up(stats),
            // The ultimate is passive: the control comes out of Hurry Up! and the request remapping.
            "the_ultimate_trick" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }
}
