//! Efeitos do Mrak. Referência: `goa2/scripts/mrak_effects.py`.
//!
//! O Mrak controla o campo com fichas Rock (obstáculos comuns, 3 no estoque, saem no fim da
//! rodada) e com o terreno: a borda do mapa conta como terreno. Os efeitos de um grupo de fichas
//! (Stomping Step, Ground Shaker, Stone Grip e Fissure) terminam oferecendo a ultimate (Rock and a
//! Hard Place). A Stone Carapace e a Rock Solid abrem um escudo de descarte nesta rodada
//! (DISCARD_SHIELD, consultado em `ForceDiscardStep` e na janela de reação).

use super::prelude::*;
use crate::engine::steps::markers::{
    OfferRockUltimate, PlaceTokenBatch, PlaceTokensInLine, SlotRule, TokenBatch,
};

/// `_adjacent_to_rock_filter`: pelo menos uma ficha Rock ao lado do candidato (casa ou unidade).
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

/// `_adjacent_to_terrain_or_rock`: ao lado de terreno (a borda do mapa conta) ou de uma Rock.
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

/// `MoveUnitStep(unit_key=..., destination_key=..., is_movement_action=False)`: anda 1 casa.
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

/// Seismic Slam, Seismic Assault e Epicenter: "Um herói inimigo no raio ao lado de terreno, ou
/// de uma ficha Rock, descarta uma carta ou é derrotado." A repetição do Epicenter é num alvo
/// diferente e opcional.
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

/// `_rockslide_steps`: "Você pode mover uma unidade no alcance 1 casa para uma casa ao lado de
/// terreno, ou de uma ficha Rock."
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

/// `_stomping_steps`: "Mova uma unidade no raio ao lado de terreno, ou de uma ficha Rock, 1
/// casa. Coloque uma ficha Rock na casa que ela ocupava." A repetição do Ground Shaker é num
/// alvo diferente e opcional.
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
    // A primeira movida é obrigatória; a repetição é opcional.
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
        // A Rock ocupa a casa que ficou vazia.
        active_if(dest_key, PlaceToken::new(TokenType::Rock, vacated_key)),
        // A ultimate vem a cada grupo (o Ground Shaker a oferece duas vezes).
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

/// `_rolling_steps`: "Mova qualquer número de casas em linha reta, ignorando obstáculos, sem
/// passar por mais de N casas vazias." Só as casas vazias do meio contam (a de partida e a de
/// chegada nunca).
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

/// `_boulder_steps`: "Empurre uma ficha, ou uma unidade inimiga, ao seu lado de 1 a N casas,
/// ignorando obstáculos; você pode mover até N casas na direção do empurrão, ignorando
/// obstáculos."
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
        // A casa de onde o alvo saiu fixa a direção do movimento que vem depois.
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

/// O lote da Stone Grip: 3 Rock, cada uma na casa vazia ao lado do herói alvo mais longe de quem
/// joga.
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

/// Stone Grip: "Coloque exatamente 3 fichas Rock em casas vazias ao lado de um herói inimigo no
/// alcance, o mais longe de você possível." As 3 ou nenhuma.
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
        // A ultimate vem depois do lote inteiro; o lote escreve as mesmas chaves que ela lê.
        OfferRockUltimate {
            hex_keys: &[Key::GripHex0, Key::GripHex1, Key::GripHex2],
            hexes_key: None,
        }
        .into(),
    ]
}

/// Fissure: ataque 4 ao lado; "depois do ataque, coloque uma ficha Rock em cada uma das três
/// primeiras casas vazias da linha reta saindo de você na direção do ataque."
fn fissure(me: EntityId, damage: i32) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Target a unit adjacent to you",
            Key::FissureTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
        // A casa do alvo fixa a direção antes do ataque (o alvo pode morrer ou se mover).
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

/// O escudo de descarte desta rodada, preso à carta: "Se você fosse descartar uma carta da mão,
/// pode descartar esta no lugar; pode descartar esta para fazer a ação de defesa dela, como se
/// estivesse na mão."
fn discard_shield(me: EntityId, card: crate::domain::state::CardId) -> Frame {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::AllUnits, // o padrão do `EffectScope` (a visão mostra)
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
