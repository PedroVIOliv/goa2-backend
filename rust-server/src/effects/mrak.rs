//! Mrak's effects. Reference: `goa2/scripts/mrak_effects.py`.
//!
//! Mrak controls the field with Rock tokens (ordinary obstacles, 3 in the supply, they leave at the end of the
//! round) and with terrain: the map's edge counts as terrain. The effects of a group of tokens
//! (Stomping Step, Ground Shaker, Stone Grip and Fissure) end by offering the ultimate (Rock and a
//! Hard Place). Stone Carapace and Rock Solid open a discard shield this round
//! (DISCARD_SHIELD, consulted in `ForceDiscardStep` and in the reaction window).

use super::prelude::*;
use crate::engine::steps::markers::{
    OfferRockUltimate, PlaceTokenBatch, PlaceTokensInLine, SlotRule, TokenBatch,
};

/// `_adjacent_to_rock_filter`: at least one Rock token next to the candidate (tile or unit).
fn adjacent_to_rock() -> Filter {
    Filter::CountMatch {
        sub_filters: vec![
            Filter::TokenType(Some(TokenType::Rock)),
            Filter::near_candidate(1),
        ],
        min_count: 1,
        max_count: None,
        include_tokens: true,
    }
}

/// `_adjacent_to_terrain_or_rock`: next to terrain (the map's edge counts) or a Rock.
fn adjacent_to_terrain_or_rock() -> Filter {
    Filter::Or(vec![
        Filter::AdjacentToTerrain { is_adjacent: true },
        adjacent_to_rock(),
    ])
}

/// `ExcludeIdentityFilter(exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: vec![key],
    }
}

/// `MoveUnitStep(unit_key=..., destination_key=..., is_movement_action=False)`: moves 1 tile.
fn move_one(unit_key: Key, destination_key: Key) -> Frame {
    active_if(
        destination_key,
        Step::MoveUnit(MoveUnit {
            unit: UnitRef::Key(unit_key),
            destination_key,
            ..Default::default()
        }),
    )
}

/// Seismic Slam, Seismic Assault and Epicenter: "An enemy hero in the radius next to terrain, or
/// a Rock token, discards a card or is defeated." Epicenter's repeat is on a different
/// target and optional.
fn seismic_select(output_key: Key, radius: i32, exclude: Option<Key>) -> Frame {
    let mut filters = vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::enemy(),
        Filter::within(radius),
        adjacent_to_terrain_or_rock(),
    ];
    filters.extend(exclude.map(excluding));
    let select = SelectStep::unit(
        "An enemy hero in radius adjacent to terrain or a Rock token",
        output_key,
        filters,
    );
    if exclude.is_some() {
        optional(select)
    } else {
        select.into()
    }
}

fn discard_or_defeat(victim_key: Key) -> Step {
    Step::ForceDiscardOrDefeat {
        victim_key,
        immunity_source: None,
    }
}

fn seismic(radius: i32, repeat: bool) -> Vec<Frame> {
    let mut steps = vec![
        seismic_select(Key::SeismicVictim, radius, None),
        discard_or_defeat(Key::SeismicVictim).into(),
    ];
    if repeat {
        steps.push(
            MayRepeat::once(vec![
                seismic_select(Key::SeismicVictim2, radius, Some(Key::SeismicVictim)),
                active_if(Key::SeismicVictim2, discard_or_defeat(Key::SeismicVictim2)),
            ])
            .into(),
        );
    }
    steps
}

/// `_rockslide_steps`: "You may move a unit in range 1 space to a space next to
/// terrain, or a Rock token."
fn rockslide_steps(range: i32, unit_key: Key, dest_key: Key) -> Vec<Frame> {
    vec![
        optional(SelectStep::unit(
            "You may move a unit in range",
            unit_key,
            vec![Filter::within(range)],
        )),
        active_if(
            unit_key,
            optional(SelectStep::hex(
                "Move it 1 space to a space adjacent to terrain or a Rock token",
                dest_key,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(1),
                        origin: UnitRef::Key(unit_key),
                        ..Default::default()
                    }),
                    Filter::empty(),
                    adjacent_to_terrain_or_rock(),
                ],
            )),
        ),
        move_one(unit_key, dest_key),
    ]
}

fn rockslide(range: i32, repeat: bool) -> Vec<Frame> {
    let mut steps = rockslide_steps(range, Key::RockslideUnit, Key::RockslideDest);
    if repeat {
        steps.push(
            MayRepeat::once(rockslide_steps(
                range,
                Key::RockslideUnit2,
                Key::RockslideDest2,
            ))
            .into(),
        );
    }
    steps
}

/// `_stomping_steps`: "Move a unit in the radius next to terrain, or a Rock token, 1
/// space. Place a Rock token on the space it occupied." Ground Shaker's repeat is on a
/// different target and optional.
fn stomping_steps(
    radius: i32,
    unit_key: Key,
    dest_key: Key,
    vacated_key: Key,
    exclude: Option<Key>,
    vacated_keys: &'static [Key],
) -> Vec<Frame> {
    let mut unit_filters = vec![Filter::within(radius), adjacent_to_terrain_or_rock()];
    unit_filters.extend(exclude.map(excluding));
    // The first one moved is mandatory; the repeat is optional.
    let step = |select: SelectStep| {
        if exclude.is_none() {
            select.into()
        } else {
            optional(select)
        }
    };
    vec![
        step(SelectStep::unit(
            "Move a unit in radius adjacent to terrain or a Rock token",
            unit_key,
            unit_filters,
        )),
        Step::RecordHex {
            unit: UnitRef::Key(unit_key),
            output_key: vacated_key,
        }
        .into(),
        active_if(
            unit_key,
            step(SelectStep::hex(
                "Move it 1 space",
                dest_key,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(1),
                        origin: UnitRef::Key(unit_key),
                        ..Default::default()
                    }),
                    Filter::empty(),
                ],
            )),
        ),
        move_one(unit_key, dest_key),
        // The Rock takes the tile that was left empty.
        active_if(dest_key, PlaceToken::new(TokenType::Rock, vacated_key)),
        // The ultimate comes with each group (Ground Shaker offers it twice).
        OfferRockUltimate {
            hex_keys: vacated_keys,
            hexes_key: None,
        }
        .into(),
    ]
}

fn stomping(radius: i32, repeat: bool) -> Vec<Frame> {
    let mut steps = stomping_steps(
        radius,
        Key::StompUnit,
        Key::StompDest,
        Key::StompVacated,
        None,
        &[Key::StompVacated],
    );
    if repeat {
        steps.push(
            MayRepeat::once(stomping_steps(
                radius,
                Key::StompUnit2,
                Key::StompDest2,
                Key::StompVacated2,
                Some(Key::StompUnit),
                &[Key::StompVacated2],
            ))
            .into(),
        );
    }
    steps
}

/// `_rolling_steps`: "Move any number of spaces in a straight line, ignoring obstacles, without
/// passing through more than N empty spaces." Only the empty tiles in between count (the start tile and the
/// arrival tile never do).
fn rolling_steps(me: EntityId, max_empty: u8) -> Vec<Frame> {
    vec![
        optional(SelectStep::hex(
            "Move any number of spaces in a straight line, ignoring obstacles",
            Key::RollingDest,
            vec![
                Filter::range(Some(1), Some(99)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::StraightLinePath {
                    origin: Some(me),
                    origin_key: None,
                    pass_through: true,
                },
                Filter::empty(),
                Filter::MaxEmptySpacesInLine {
                    origin: UnitRef::Id(me),
                    max_empty,
                },
            ],
        )),
        active_if(
            Key::RollingDest,
            Step::MoveUnit(MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::RollingDest,
                range: 99,
                pass_through: true,
                force_straight_line: true,
                ..Default::default()
            }),
        ),
    ]
}

/// `_boulder_steps`: "Push a token, or an enemy unit, next to you 1 to N spaces,
/// ignoring obstacles; you may move up to N spaces in the direction of the push, ignoring
/// obstacles."
fn boulder_steps(me: EntityId, max_n: i32) -> Vec<Frame> {
    let distances: Vec<(i64, &'static str)> = (1..=max_n as i64).map(|n| (n, "")).collect();
    vec![
        SelectStep::new(
            TargetType::UnitOrToken,
            "Push a token or an adjacent enemy unit",
            Key::BoulderTarget,
            vec![
                Filter::within(1),
                Filter::Or(vec![Filter::UnitType(UnitKind::Token), Filter::enemy()]),
            ],
        )
        .into(),
        // The tile the target left from fixes the direction of the movement that comes after.
        Step::RecordHex {
            unit: UnitRef::Key(Key::BoulderTarget),
            output_key: Key::BoulderTargetOrigin,
        }
        .into(),
        SelectStep::number("Push how many spaces?", Key::BoulderPushDist, &distances).into(),
        Step::PushUnit {
            target_key: Key::BoulderTarget,
            distance_key: Some(Key::BoulderPushDist),
            distance: 1,
            collision_key: None,
            source_key: None,
            ignore_obstacles: true,
        }
        .into(),
        optional(SelectStep::hex(
            Prompt::with(
                "You may move up to {} spaces in the direction of the push",
                &[V::Int(max_n)],
            ),
            Key::BoulderFollowDest,
            vec![
                Filter::range(Some(1), Some(max_n)),
                Filter::SameDirectionFromOrigin {
                    origin: UnitRef::Id(me),
                    origin_hex_key: None,
                    reference_key: Key::BoulderTargetOrigin,
                },
                Filter::StraightLinePath {
                    origin: Some(me),
                    origin_key: None,
                    pass_through: true,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            Key::BoulderFollowDest,
            Step::MoveUnit(MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::BoulderFollowDest,
                range: max_n,
                pass_through: true,
                force_straight_line: true,
                ..Default::default()
            }),
        ),
    ]
}

/// Stone Grip's batch: 3 Rocks, each on the empty tile next to the target hero farthest from whoever
/// plays.
static STONE_GRIP: TokenBatch = TokenBatch {
    token_type: TokenType::Rock,
    hex_keys: &[Key::GripHex0, Key::GripHex1, Key::GripHex2],
    rule: SlotRule::Farthest {
        origin: UnitRef::Actor,
        anchor_key: Key::GripHero,
    },
    opt_in: None,
    placed_flag: None,
};

/// Stone Grip: "Place exactly 3 Rock tokens on empty spaces next to an enemy hero in
/// range, as far from you as possible." All 3 or none.
fn stone_grip(range: i32) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Target an enemy hero in range",
            Key::GripHero,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(range),
            ],
        )
        .into(),
        optional(PlaceTokenBatch { batch: &STONE_GRIP }),
        // The ultimate comes after the whole batch; the batch writes the same keys it reads.
        OfferRockUltimate {
            hex_keys: &[Key::GripHex0, Key::GripHex1, Key::GripHex2],
            hexes_key: None,
        }
        .into(),
    ]
}

/// Fissure: attack 4 adjacent; "after the attack, place a Rock token on each of the first
/// three empty spaces in the straight line leaving you in the direction of the attack."
fn fissure(me: EntityId, damage: i32) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Target a unit adjacent to you",
            Key::FissureTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
        // The target's tile fixes the direction before the attack (the target may die or move).
        Step::RecordHex {
            unit: UnitRef::Key(Key::FissureTarget),
            output_key: Key::FissureDirRef,
        }
        .into(),
        AttackSequence {
            target_id_key: Some(Key::FissureTarget),
            ..AttackSequence::new(damage, 1)
        }
        .into(),
        PlaceTokensInLine {
            token_type: TokenType::Rock,
            origin: UnitRef::Id(me),
            direction_ref_key: Key::FissureDirRef,
            output_key: Some(Key::FissureRockHexes),
        }
        .into(),
        OfferRockUltimate {
            hex_keys: &[],
            hexes_key: Some(Key::FissureRockHexes),
        }
        .into(),
    ]
}

/// This round's discard shield, attached to the card: "If you would discard a card from hand,
/// you may discard this one instead; you may discard this one to do its defense action, as if it
/// were in hand."
fn discard_shield(me: EntityId, card: crate::domain::state::CardId) -> Frame {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::AllUnits, // the `EffectScope` default (the view shows it)
    };
    let effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(EffectType::DiscardShield, scope, DurationType::ThisRound)
    };
    create_effect_step(card, effect)
}

fn carapace(play: &Play, stats: CardStats, retrieve: bool) -> Vec<Frame> {
    let mut steps: Vec<Frame> =
        vec![MoveSequence::new(play.hero, stats.primary_value, Key::TargetHex).into()];
    if retrieve {
        steps.push(optional(SelectStep::card(
            "You may retrieve a discarded card",
            Key::RsRetrieveCard,
            CardContainer::Discard,
        )));
        steps.push(active_if(
            Key::RsRetrieveCard,
            Step::RetrieveCard {
                card_key: Key::RsRetrieveCard,
                hero_key: None,
            },
        ));
    }
    steps.push(discard_shield(play.me, play.card));
    steps
}

#[derive(Debug)]
pub struct Mrak;

impl HeroEffects for Mrak {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let radius = stats.radius.unwrap_or(0);
        let steps = match id {
            "seismic_slam" | "seismic_assault" => seismic(radius, false),
            "epicenter" => seismic(radius, true),
            "treacherous_ground" | "rockslide" => rockslide(stats.range, false),
            "avalanche" => rockslide(stats.range, true),
            "stomping_step" => stomping(radius, false),
            "ground_shaker" => stomping(radius, true),
            "rolling_stone" => rolling_steps(play.me, 1),
            "strolling_stone" => rolling_steps(play.me, 2),
            "boulder_rush" => boulder_steps(play.me, 2),
            "boulder_blitz" => boulder_steps(play.me, 3),
            "boulderdozer" => boulder_steps(play.me, 4),
            "stone_grip" => stone_grip(stats.range),
            "fissure" => fissure(play.me, stats.primary_value),
            "stone_carapace" => carapace(play, stats, false),
            "rock_solid" => carapace(play, stats, true),
            _ => return None,
        };
        Some(steps)
    }
}
