//! Efeitos de Misa. Referência: `goa2/scripts/misa_effects.py`.

use super::prelude::*;
use crate::data::Stat;

/// `_has_ultimate`: Power Overwhelming vale no nível 8.
fn has_ultimate(play: &Play) -> bool {
    play.game.heroes[play.hero as usize].ultimate.is_some()
        && play.st.heroes[play.hero as usize].level >= 8
}

/// `_ultimate_post_placement_steps`: "Cada vez que você se coloca, um herói inimigo ao seu lado
/// descarta uma carta, se puder." `victim` é a chave `{prefix}_adj_victim`.
fn ultimate_post_placement_steps(victim: Key, active: Option<Key>) -> Vec<Frame> {
    let select = optional(SelectStep::unit(
        "Power Overwhelming: Choose an adjacent enemy hero to discard a card",
        victim,
        vec![
            Filter::within(1),
            Filter::enemy(),
            Filter::UnitType(UnitKind::Hero),
        ],
    ));
    vec![
        match active {
            Some(key) => active_if(key, select),
            None => select,
        },
        active_if(
            victim,
            Step::ForceDiscard {
                victim_key: victim,
                immunity_source: None,
            },
        ),
    ]
}

/// `_RedMeleeEffect`: ataque adjacente e +N de defesa neste turno.
fn red_melee(play: &Play, damage: i32, defense_value: i32) -> Vec<Frame> {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(play.me),
        affects: AffectsFilter::SelfOnly,
    };
    let effect = ActiveEffect {
        stat_type: Some(Stat::Defense),
        stat_value: defense_value,
        is_active: true,
        ..ActiveEffect::new(EffectType::AreaStatModifier, scope, DurationType::ThisTurn)
    };
    vec![
        AttackSequence::new(damage, 1).into(),
        create_effect_step(play.card, effect),
    ]
}

/// Power Shot e Thunder Shot: ataque à distância; se a distância até o alvo passa na
/// comparação, pode mover o alvo 1 casa para mais longe.
fn shot(
    play: &Play,
    stats: CardStats,
    (operator, threshold): (Comparison, i32),
    (can_push, push_dest): (Key, Key),
) -> Vec<Frame> {
    vec![
        AttackSequence {
            is_ranged: true,
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
        Step::CheckDistance {
            unit_a: UnitRef::Id(play.me),
            unit_b: UnitRef::Key(Key::DefenderId),
            operator,
            threshold,
            output_key: can_push,
        }
        .into(),
        active_if(
            can_push,
            optional(SelectStep::hex(
                "Select a space to move the target to (1 space farther away)",
                push_dest,
                vec![
                    Filter::RelativeDistance {
                        reference_key: Key::DefenderId,
                        origin: UnitRef::Actor,
                        operator: Comparison::Gt,
                    },
                    Filter::AdjacencyToContext {
                        target_key: Key::DefenderId,
                    },
                    Filter::empty(),
                ],
            )),
        ),
        active_if(
            push_dest,
            MoveUnit {
                unit: UnitRef::Key(Key::DefenderId),
                destination_key: push_dest,
                ..Default::default()
            },
        ),
    ]
}

/// `_blue_move_steps`: mover em linha reta até `max_range` casas, atravessando unidades.
fn blue_move_steps(me: EntityId, max_range: i32) -> Vec<Frame> {
    vec![
        Step::RecordHex {
            unit: UnitRef::Id(me),
            output_key: Key::MoveOrigin,
        }
        .into(),
        SelectStep::hex(
            "Select destination (straight line, pass through units)",
            Key::MoveDest,
            vec![
                Filter::range(Some(1), Some(max_range)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::StraightLinePath {
                    origin: Some(me),
                    origin_key: None,
                    pass_through: true,
                },
                Filter::empty(),
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::MoveDest,
            range: max_range,
            pass_through: true,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
    ]
}

/// Quem ficou entre a casa de saída e a de chegada.
fn crossed() -> Filter {
    Filter::BetweenHexes {
        from_hex_key: Key::MoveOrigin,
        to_hex_key: Key::MoveDest,
    }
}

/// `_BlueDiscardEffect`: um herói inimigo atravessado descarta uma carta.
fn blue_discard(me: EntityId, max_range: i32) -> Vec<Frame> {
    let mut steps = blue_move_steps(me, max_range);
    steps.push(
        SelectStep::unit(
            "Select an enemy you moved through",
            Key::CrossedEnemy,
            vec![crossed(), Filter::enemy(), Filter::UnitType(UnitKind::Hero)],
        )
        .into(),
    );
    steps.push(
        Step::ForceDiscard {
            victim_key: Key::CrossedEnemy,
            immunity_source: None,
        }
        .into(),
    );
    steps
}

/// `_BluePlaceEffect`: pode colocar um inimigo atravessado ao seu lado.
fn blue_place(me: EntityId, max_range: i32) -> Vec<Frame> {
    let mut steps = blue_move_steps(me, max_range);
    steps.extend([
        optional(SelectStep::unit(
            "Select an enemy you moved through",
            Key::CrossedEnemy,
            vec![crossed(), Filter::enemy()],
        )),
        active_if(
            Key::CrossedEnemy,
            optional(SelectStep::hex(
                "Place the crossed enemy adjacent to you",
                Key::PlaceDest,
                vec![Filter::within(1), Filter::empty()],
            )),
        ),
        active_if(
            Key::PlaceDest,
            Step::PlaceUnit {
                unit: UnitRef::Key(Key::CrossedEnemy),
                destination_key: Key::PlaceDest,
                target_hex: None,
            },
        ),
    ]);
    steps
}

/// Living Tornado e Storm Spirit: trocar duas unidades de lugar. Os filtros de cada seleção
/// mudam de uma carta para a outra; a segunda nunca repete a primeira.
fn swap_two(first: (&'static str, Vec<Filter>), second: (&'static str, Vec<Filter>)) -> Vec<Frame> {
    let mut second_filters = second.1;
    second_filters.insert(
        1,
        Filter::ExcludeIdentity {
            exclude_self: true,
            exclude_keys: vec![Key::SwapA],
        },
    );
    vec![
        SelectStep::unit(first.0, Key::SwapA, first.1).into(),
        SelectStep::unit(second.0, Key::SwapB, second_filters).into(),
        Step::SwapUnits {
            unit_a: UnitRef::Key(Key::SwapA),
            unit_b: UnitRef::Key(Key::SwapB),
        }
        .into(),
    ]
}

/// `_GreenPreActionMoveEffect`: no próximo turno, antes da ação, pode mover até N casas.
fn pre_action_move(play: &Play, move_distance: i32) -> Vec<Frame> {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(play.me),
        affects: AffectsFilter::SelfOnly,
    };
    let effect = ActiveEffect {
        max_value: Some(move_distance as i16),
        is_active: true,
        ..ActiveEffect::new(EffectType::PreActionMovement, scope, DurationType::NextTurn)
    };
    vec![create_effect_step(play.card, effect)]
}

fn condition(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// Uma casa vazia exatamente no alcance máximo.
fn at_max_range(prompt: &'static str, key: Key, range: i32) -> SelectStep {
    SelectStep::hex(
        prompt,
        key,
        vec![Filter::range(Some(range), Some(range)), Filter::empty()],
    )
}

/// Um lacaio inimigo ao lado.
fn adjacent_enemy_minion(prompt: &'static str, key: Key) -> SelectStep {
    SelectStep::unit(
        prompt,
        key,
        vec![
            Filter::within(1),
            Filter::enemy(),
            Filter::UnitType(UnitKind::Minion),
        ],
    )
}

fn place_me(me: EntityId, destination_key: Key) -> Step {
    Step::PlaceUnit {
        unit: UnitRef::Id(me),
        destination_key,
        target_hex: None,
    }
}

fn defeat(me: EntityId, victim: Key) -> Step {
    Step::DefeatUnit {
        victim: UnitRef::Key(victim),
        killer: Some(me),
        assist_multiplier: 1,
    }
}

/// As cartas de Misa.
#[derive(Debug)]
pub struct Misa;

impl HeroEffects for Misa {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let damage = stats.primary_value;
        let steps = match id {
            "challenge_accepted" => red_melee(play, damage, 2),
            "matter_of_honor" => red_melee(play, damage, 3),
            "worthy_opponent" => red_melee(play, damage, 5),
            // No alcance máximo.
            "power_shot" => shot(
                play,
                stats,
                (Comparison::Eq, stats.range),
                (Key::PsCanPush, Key::PsPushDest),
            ),
            // Fora do corpo a corpo.
            "thunder_shot" => shot(
                play,
                stats,
                (Comparison::Gt, 1),
                (Key::TsCanPush, Key::TsPushDest),
            ),
            "dash_and_slash" => blue_discard(me, 4),
            "death_from_above" => blue_discard(me, 5),
            "sudden_breeze" => blue_place(me, 3),
            "gust_of_wind" => blue_place(me, 4),
            "crushing_squall" => blue_place(me, 5),
            "living_tornado" => {
                let ring = || vec![Filter::range(stats.radius, stats.radius)];
                swap_two(
                    ("Select first unit to swap (at max radius)", ring()),
                    ("Select second unit to swap (at max radius)", ring()),
                )
            }
            "storm_spirit" => {
                let in_radius = || Filter::range(None, stats.radius);
                swap_two(
                    ("Select first unit to swap (in radius)", vec![in_radius()]),
                    (
                        "Select second unit (in radius, same distance)",
                        vec![
                            in_radius(),
                            Filter::RelativeDistance {
                                reference_key: Key::SwapA,
                                origin: UnitRef::Actor,
                                operator: Comparison::Eq,
                            },
                        ],
                    ),
                )
            }
            "focus" => pre_action_move(play, 1),
            "discipline" => pre_action_move(play, 2),
            "mastery" => pre_action_move(play, 3),
            "swoop_in" => {
                let mut steps = vec![
                    SelectStep::hex(
                        "Place yourself adjacent to 2+ enemy units",
                        Key::SwoopDest,
                        vec![
                            Filter::range(None, stats.radius),
                            Filter::empty(),
                            Filter::count_match(
                                vec![Filter::near_candidate(1), Filter::enemy()],
                                2,
                            ),
                        ],
                    )
                    .into(),
                    place_me(me, Key::SwoopDest).into(),
                    optional(SelectStep::card(
                        "Retrieve a discarded card?",
                        Key::SwoopRetrieved,
                        CardContainer::Discard,
                    )),
                    active_if(
                        Key::SwoopRetrieved,
                        Step::RetrieveCard {
                            card_key: Key::SwoopRetrieved,
                            hero_key: None,
                        },
                    ),
                ];
                if has_ultimate(play) {
                    steps.extend(ultimate_post_placement_steps(Key::SwoopUltAdjVictim, None));
                }
                steps
            }
            "watch_how_i_soar" => {
                let mut steps = vec![
                    SelectStep::number(
                        "Choose one",
                        Key::SoarChoice,
                        &[
                            (1, "Place yourself at maximum range"),
                            (2, "Defeat an adjacent minion"),
                        ],
                    )
                    .into(),
                    condition(Key::SoarChoice, 1, Key::ChosePlace),
                    condition(Key::SoarChoice, 2, Key::ChoseDefeat),
                    active_if(
                        Key::ChosePlace,
                        at_max_range(
                            "Select destination at maximum range",
                            Key::SoarDest,
                            stats.range,
                        ),
                    ),
                    active_if(Key::ChosePlace, place_me(me, Key::SoarDest)),
                    active_if(
                        Key::ChoseDefeat,
                        adjacent_enemy_minion(
                            "Select an adjacent enemy minion to defeat",
                            Key::SoarDefeatTarget,
                        ),
                    ),
                    active_if(Key::ChoseDefeat, defeat(me, Key::SoarDefeatTarget)),
                ];
                // Power Overwhelming: "quando escolher um, pode escolher os dois, em qualquer
                // ordem"; a outra opção vem depois da escolhida, opcional.
                if has_ultimate(play) {
                    steps.extend(ultimate_post_placement_steps(
                        Key::SoarUltAAdjVictim,
                        Some(Key::ChosePlace),
                    ));
                    steps.push(active_if(
                        Key::ChosePlace,
                        optional(adjacent_enemy_minion(
                            "Power Overwhelming: Also defeat an adjacent minion?",
                            Key::SoarUltDefeatTarget,
                        )),
                    ));
                    steps.push(active_if(
                        Key::SoarUltDefeatTarget,
                        defeat(me, Key::SoarUltDefeatTarget),
                    ));
                    steps.push(active_if(
                        Key::ChoseDefeat,
                        optional(at_max_range(
                            "Power Overwhelming: Also place at max range?",
                            Key::SoarUltDest,
                            stats.range,
                        )),
                    ));
                    steps.push(active_if(Key::SoarUltDest, place_me(me, Key::SoarUltDest)));
                    steps.extend(ultimate_post_placement_steps(
                        Key::SoarUltBAdjVictim,
                        Some(Key::SoarUltDest),
                    ));
                }
                steps
            }
            // A ultimate não tem passos: `swoop_in` e `watch_how_i_soar` consultam `has_ultimate`.
            "power_overwhelming" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }
}
