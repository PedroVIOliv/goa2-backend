//! Razzle's effects, the multi-piece hero. Reference: `goa2/scripts/razzle_effects.py`.
//!
//! Whoever acts is the piece bound by `ChooseActingPieceStep` (`play.st.acting_piece()`): the swap
//! steps use it as `unit_a`. The "another of you" swaps bind another piece with
//! `SetActingPieceStep` in the middle of the card.

use super::prelude::*;
use crate::domain::rules_version;
use crate::engine::steps::pieces::{
    RazzleMirroredPush, RemoveHeroPiece, RemoveMode, SpawnHeroPiece,
};

/// `_acting_piece`: the piece that acts (`resolve_board_actor`).
fn acting_piece(play: &Play) -> EntityId {
    play.st.board_actor(play.me)
}

/// `_has_twin_strike`: the hero reached level 8 (the ultimate is passive).
fn has_twin_strike(play: &Play) -> bool {
    play.st.heroes[play.hero as usize].level >= 8
}

/// `_another_piece_filters`: another piece of whoever acts, other than the one acting.
fn another_piece_filters(extra: Vec<Filter>) -> Vec<Filter> {
    let mut filters = vec![Filter::HeroPiece {
        exclude_acting: true,
    }];
    filters.extend(extra);
    filters
}

/// `_repeating_piece_filters`: the piece must also be able to repeat the action (rules >=
/// `SHARED_ACTION_LIFECYCLE`; before, any other piece).
fn repeating_piece_filters(play: &Play, extra: Vec<Filter>) -> Vec<Filter> {
    let mut filters = another_piece_filters(extra);
    if play
        .game
        .rules_since(rules_version::SHARED_ACTION_LIFECYCLE)
    {
        filters.push(Filter::CanRepeat);
    }
    filters
}

/// `CheckContextConditionStep(input_key=..., threshold=..., output_key=...)` (operator `>=`).
fn at_least(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Ge,
        threshold,
        output_key,
    }
    .into()
}

/// `_move_another_piece_steps`: "move another of you up to `distance` tiles".
fn move_another_piece(distance: i32, prompt: Prompt, piece_key: Key, dest_key: Key) -> Vec<Frame> {
    vec![
        optional(SelectStep::unit(
            "Select another one of you to move",
            piece_key,
            another_piece_filters(Vec::new()),
        )),
        active_if(
            piece_key,
            optional(SelectStep::hex(
                prompt,
                dest_key,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(distance),
                        origin: UnitRef::Key(piece_key),
                        ..Default::default()
                    }),
                    Filter::MovementPath {
                        range: distance,
                        unit: UnitRef::Key(piece_key),
                        pass_through: false,
                    },
                    Filter::empty(),
                ],
            )),
        ),
        active_if(
            dest_key,
            MoveUnit {
                unit: UnitRef::Key(piece_key),
                destination_key: dest_key,
                range: distance,
                is_movement_action: false,
                ..Default::default()
            },
        ),
    ]
}

/// The text "Select where to move that piece (up to {distance})".
fn move_prompt(distance: i32) -> Prompt {
    Prompt::with(
        "Select where to move that piece (up to {})",
        &[V::Int(distance)],
    )
}

/// `_swap_friendly_hero_steps`: swap with an allied hero in range and move another of you.
fn swap_friendly_hero(
    play: &Play,
    stats: CardStats,
    swap_key: Key,
    move_distance: i32,
    keys: (Key, Key),
) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Select a friendly hero in range to swap with",
            swap_key,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::friendly(),
                Filter::within(stats.range),
            ],
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(acting_piece(play)),
            unit_b: UnitRef::Key(swap_key),
        }
        .into(),
    ];
    steps.extend(move_another_piece(
        move_distance,
        move_prompt(move_distance),
        keys.0,
        keys.1,
    ));
    steps
}

/// `_movement_then_move_another_steps`: the movement action and then move another of you.
fn movement_then_move_another(
    play: &Play,
    stats: CardStats,
    move_distance: i32,
    keys: (Key, Key),
) -> Vec<Frame> {
    let mut steps: Vec<Frame> =
        vec![MoveSequence::new(play.hero, stats.primary_value, Key::TargetHex).into()];
    steps.extend(move_another_piece(
        move_distance,
        move_prompt(move_distance),
        keys.0,
        keys.1,
    ));
    steps
}

/// `_minion_target_filters`: a minion in range (from `origin`, or from whoever acts) that is not
/// in `exclude_keys`.
fn minion_target_filters(range: i32, origin: UnitRef, exclude_keys: Vec<Key>) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Minion),
        Filter::Range(RangeFilter {
            max: Some(range),
            origin,
            ..Default::default()
        }),
        Filter::ExcludeIdentity {
            exclude_self: false,
            exclude_keys,
        },
    ]
}

/// `_piece_with_minion_target_filter`: the piece has, in its range, a minion that passes.
fn piece_with_minion_target(range: i32, exclude_keys: Vec<Key>) -> Filter {
    Filter::count_match(
        vec![
            Filter::UnitType(UnitKind::Minion),
            Filter::near_candidate(range),
            Filter::ExcludeIdentity {
                exclude_self: false,
                exclude_keys,
            },
            Filter::Immunity,
        ],
        1,
    )
}

/// `_swap_minion_steps`: swap with a minion in range; with `repeat_once`, another of you may
/// repeat the swap with another minion.
fn swap_minion(play: &Play, stats: CardStats, keys: [Key; 3], repeat_once: bool) -> Vec<Frame> {
    let [minion_key, repeater_key, repeat_minion_key] = keys;
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Select a minion in range to swap with",
            minion_key,
            minion_target_filters(stats.range, UnitRef::Actor, Vec::new()),
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(acting_piece(play)),
            unit_b: UnitRef::Key(minion_key),
        }
        .into(),
    ];
    if !repeat_once {
        return steps;
    }
    steps.extend([
        optional(SelectStep::unit(
            "Select another one of you to repeat the swap",
            repeater_key,
            repeating_piece_filters(
                play,
                vec![piece_with_minion_target(stats.range, vec![minion_key])],
            ),
        )),
        active_if(
            repeater_key,
            Step::SetActingPiece {
                hero: play.hero,
                piece_key: repeater_key,
            },
        ),
        active_if(
            repeater_key,
            SelectStep::unit(
                "Select a different minion in range",
                repeat_minion_key,
                minion_target_filters(stats.range, UnitRef::Key(repeater_key), vec![minion_key]),
            ),
        ),
        active_if(
            repeat_minion_key,
            Step::SwapUnits {
                unit_a: UnitRef::Key(repeater_key),
                unit_b: UnitRef::Key(repeat_minion_key),
            },
        ),
    ]);
    steps
}

/// `_retrieve_card_steps`: choose a card from the discard (optional) and retrieve it.
fn retrieve_card(card_key: Key, active: Option<Key>) -> Vec<Frame> {
    let select = optional(SelectStep::card(
        "Select a discarded card to retrieve",
        card_key,
        CardContainer::Discard,
    ));
    let select = match active {
        Some(k) => active_if(k, select),
        None => select,
    };
    vec![
        select,
        active_if(
            card_key,
            Step::RetrieveCard {
                card_key,
                hero_key: None,
            },
        ),
    ]
}

/// `_other_pieces_in_radius_steps`: how many others of you are in the radius.
fn other_pieces_in_radius(radius: i32, count_key: Key) -> Frame {
    CountStep::units(
        vec![
            Filter::HeroPiece {
                exclude_acting: true,
            },
            Filter::within(radius),
        ],
        count_key,
    )
    .into()
}

/// `AttackSequenceStep(damage=..., range_val=1)`: the adjacent attack.
fn adjacent_attack(stats: CardStats) -> Frame {
    AttackSequence::new(stats.primary_value, 1).into()
}

/// `_twin_strike_repeat_steps`: after Stunt Doubles, another of you may repeat the attack
/// against another unit.
fn twin_strike_repeat(play: &Play, stats: CardStats) -> Vec<Frame> {
    let exclude_first = Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![Key::VictimId],
    };
    vec![
        optional(SelectStep::unit(
            "Select another one of you to repeat Stunt Doubles",
            Key::TwinStrikeRepeater,
            repeating_piece_filters(
                play,
                vec![Filter::count_match(
                    vec![
                        Filter::enemy(),
                        Filter::near_candidate(1),
                        exclude_first.clone(),
                        Filter::Immunity,
                    ],
                    1,
                )],
            ),
        )),
        active_if(
            Key::TwinStrikeRepeater,
            Step::SetActingPiece {
                hero: play.hero,
                piece_key: Key::TwinStrikeRepeater,
            },
        ),
        active_if(
            Key::TwinStrikeRepeater,
            AttackSequence {
                target_output_key: Some(Key::TwinStrikeVictim),
                target_filters: vec![exclude_first],
                ..AttackSequence::new(stats.primary_value, 1)
            },
        ),
        active_if(
            Key::TwinStrikeRepeater,
            SpawnHeroPiece {
                hero: play.hero,
                max_count: 3,
                radius: spawn_radius(stats),
            },
        ),
    ]
}

/// `stats.radius or 1`.
fn spawn_radius(stats: CardStats) -> u8 {
    stats.radius.filter(|&r| r != 0).unwrap_or(1).clamp(0, 255) as u8
}

/// `RemoveHeroPieceStep(hero_id=..., mode=..., min_remaining=...)`.
fn remove_pieces(play: &Play, mode: RemoveMode, min_remaining: u8) -> Frame {
    RemoveHeroPiece {
        hero: play.hero,
        mode,
        min_remaining,
    }
    .into()
}

#[derive(Debug)]
pub struct Razzle;

impl HeroEffects for Razzle {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            // Registered for completeness: Stunt Doubles keeps the repeat block.
            "twin_strike" => Vec::new(),
            "alleyoop" => swap_friendly_hero(
                play,
                stats,
                Key::AlleyoopSwapTarget,
                1,
                (Key::AlleyoopMovePiece, Key::AlleyoopMoveDest),
            ),
            "group_performance" => swap_friendly_hero(
                play,
                stats,
                Key::GroupPerformanceSwapTarget,
                2,
                (
                    Key::GroupPerformanceMovePiece,
                    Key::GroupPerformanceMoveDest,
                ),
            ),
            "team_spirit" => swap_friendly_hero(
                play,
                stats,
                Key::TeamSpiritSwapTarget,
                3,
                (Key::TeamSpiritMovePiece, Key::TeamSpiritMoveDest),
            ),
            "magic_trick" => vec![mirrored_push(play, 2)],
            "aaaand_its_gone" => vec![mirrored_push(play, 3)],
            "tightrope" => movement_then_move_another(
                play,
                stats,
                1,
                (Key::TightropeMovePiece, Key::TightropeMoveDest),
            ),
            "high_wire" => movement_then_move_another(
                play,
                stats,
                2,
                (Key::HighWireMovePiece, Key::HighWireMoveDest),
            ),
            "wire_dancers" => movement_then_move_another(
                play,
                stats,
                3,
                (Key::WireDancersMovePiece, Key::WireDancersMoveDest),
            ),
            "theatrics" => swap_minion(
                play,
                stats,
                [
                    Key::TheatricsMinion,
                    Key::TheatricsRepeater,
                    Key::TheatricsRepeatMinion,
                ],
                false,
            ),
            "spectacle" => swap_minion(
                play,
                stats,
                [
                    Key::SpectacleMinion,
                    Key::SpectacleRepeater,
                    Key::SpectacleRepeatMinion,
                ],
                true,
            ),
            "stunt_doubles" => {
                let mut steps = vec![
                    adjacent_attack(stats),
                    SpawnHeroPiece {
                        hero: play.hero,
                        max_count: 3,
                        radius: spawn_radius(stats),
                    }
                    .into(),
                ];
                if has_twin_strike(play) {
                    steps.extend(twin_strike_repeat(play, stats));
                }
                steps
            }
            "phantom_strike" => vec![
                adjacent_attack(stats),
                remove_pieces(play, RemoveMode::ChooseOne, 1),
            ],
            "hit_and_gone" => vec![
                adjacent_attack(stats),
                remove_pieces(play, RemoveMode::ChooseAny, 1),
            ],
            "into_thin_air" => vec![
                adjacent_attack(stats),
                remove_pieces(play, RemoveMode::ChooseAny, 0),
            ],
            "rummage" => {
                let mut steps = vec![
                    adjacent_attack(stats),
                    other_pieces_in_radius(
                        stats.radius.filter(|&r| r != 0).unwrap_or(3),
                        Key::RummagePieceCount,
                    ),
                    at_least(Key::RummagePieceCount, 1, Key::RummageCanRetrieve),
                ];
                steps.extend(retrieve_card(
                    Key::RummageCard,
                    Some(Key::RummageCanRetrieve),
                ));
                steps
            }
            "ransack" => {
                let mut steps = vec![
                    adjacent_attack(stats),
                    other_pieces_in_radius(
                        stats.radius.filter(|&r| r != 0).unwrap_or(3),
                        Key::RansackPieceCount,
                    ),
                ];
                // `range(1, min(piece_supply, 4))`: one retrieval per other piece in the radius.
                let rungs = [
                    (Key::RansackCanRetrieve1, Key::Ransack1Card),
                    (Key::RansackCanRetrieve2, Key::Ransack2Card),
                    (Key::RansackCanRetrieve3, Key::Ransack3Card),
                ];
                for (index, (can_retrieve, card)) in rungs.into_iter().enumerate() {
                    steps.push(at_least(
                        Key::RansackPieceCount,
                        index as i64 + 1,
                        can_retrieve,
                    ));
                    steps.extend(retrieve_card(card, Some(can_retrieve)));
                }
                steps
            }
            "crowd_control" => vec![remove_pieces(play, RemoveMode::AllOthers, 1)],
            _ => return None,
        };
        Some(steps)
    }

    /// `CrowdControlEffect.build_defense_steps`: +2 defense per other of you in the radius of the piece
    /// hit.
    fn defense_steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        if id != "crowd_control" {
            return None;
        }
        let st = play.st;
        let defender_piece = st.ctx.entity(Key::DefenderId).unwrap_or(play.me);
        let Some(origin) = st.position(defender_piece) else {
            return Some(Vec::new());
        };
        let origin = play.game.board.tile(origin).hex;
        let radius = stats
            .radius
            .filter(|&r| r != 0)
            .or(play.game.cards[play.card as usize]
                .radius_value
                .map(i32::from)
                .filter(|&r| r != 0))
            .unwrap_or(3);
        let bonus: i32 = st
            .piece_ids(play.game, play.hero)
            .into_iter()
            .filter(|&p| p != defender_piece)
            .filter_map(|p| st.position(p))
            .filter(|&t| {
                crate::engine::topology::distance(
                    play.game,
                    st,
                    origin,
                    play.game.board.tile(t).hex,
                    &[],
                ) <= radius
            })
            .map(|_| 2)
            .sum();
        if bonus <= 0 {
            return Some(Vec::new());
        }
        Some(vec![
            Step::AddContextValue {
                key: Key::DefenseBonus,
                amount: i64::from(bonus),
            }
            .into(),
        ])
    }
}

/// `RazzleMirroredPushStep(hero_id=..., max_distance=...)`.
fn mirrored_push(play: &Play, max_distance: u8) -> Frame {
    RazzleMirroredPush {
        hero: play.hero,
        max_distance,
        selected: None,
    }
    .into()
}
