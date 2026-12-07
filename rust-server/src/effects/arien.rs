//! Efeitos de Arien. Referência: `goa2/scripts/arien_effects.py`.

use super::{CardStats, active_if, attack, move_unit, optional, select};
use crate::card_steps::MayRepeat;
use crate::combat::Relation;
use crate::engine::{Frame, Key, Val};
use crate::filters::{Filter, UnitKind};
use crate::state::{CardId, EntityId, Game, State};
use crate::steps::{SelectStep, Step};

fn enemy() -> Filter {
    Filter::Team { relation: Relation::Enemy }
}

fn empty() -> Filter {
    Filter::Obstacle { is_obstacle: false, exclude: None, exclude_key: None }
}

fn adjacent_target(key: Key) -> Frame {
    select(SelectStep::unit(key, vec![Filter::range(None, Some(1)), enemy()]))
}

/// Dangerous Current, Raging Stream, Violent Torrent: até 1 herói inimigo nas `length` casas em
/// linha reta atrás do alvo descarta ou é derrotado; depois o ataque.
fn backstab(victim_key: Key, backstab_key: Key, length: i32, damage: i32) -> [Frame; 3] {
    [
        optional(select(SelectStep::unit(
            backstab_key,
            vec![Filter::UnitType(UnitKind::Hero), enemy(), Filter::LineBehindTarget { target_key: victim_key, length }],
        ))),
        Step::ForceDiscardOrDefeat { victim_key: backstab_key }.into(),
        attack(damage, 1, Some(victim_key), false),
    ]
}

fn swap_select(key: Key, range: i32, extra: Option<Filter>) -> SelectStep {
    let mut filters = vec![Filter::UnitType(UnitKind::Minion), enemy(), Filter::range(None, Some(range))];
    filters.extend(extra);
    SelectStep::unit(key, filters)
}

/// Rogue Wave e Tidal Blast: ataque no alcance; depois pode empurrar um inimigo adjacente.
fn attack_then_push(range: i32, is_ranged: bool, damage: i32, push: i64) -> Vec<Frame> {
    vec![
        attack(damage, range, None, is_ranged),
        optional(select(SelectStep::unit("push_target_id", vec![Filter::range(None, Some(1)), enemy()]))),
        active_if("push_target_id", select(SelectStep::number("push_distance", (0..=push).collect()))),
        active_if("push_target_id", optional(Step::PushUnit { target_key: "push_target_id", distance_key: Some("push_distance"), distance: 1 })),
    ]
}

/// Liquid Leap, Magical Current, Stranger Tide: coloque-se numa casa no alcance sem nascimento
/// (e, no estrito, não adjacente a nascimento vazio).
fn teleport(me: EntityId, range: i32, strict: bool) -> Vec<Frame> {
    let mut filters = vec![Filter::range(None, Some(range)), empty(), Filter::SpawnPoint { has_spawn_point: false }];
    if strict {
        filters.push(Filter::AdjacentSpawnPoint { is_empty: true, must_not_have: true });
    }
    vec![select(SelectStep::hex("target_hex", filters)), Step::PlaceUnit { unit: me, destination_key: "target_hex", target_hex_arg: None }.into()]
}

pub fn build_steps(id: &str, game: &Game, st: &State, hero: u8, card: CardId, stats: CardStats) -> Option<Vec<Frame>> {
    let me = st.hero_entity(hero);
    let damage = stats.primary_value;
    let steps = match id {
        "noble_blade" => vec![
            adjacent_target("victim_id"),
            optional(select(SelectStep::unit(
                "nudge_unit_id",
                vec![
                    Filter::AdjacencyToContext { target_key: "victim_id" },
                    Filter::ExcludeIdentity { exclude_self: true, exclude_keys: vec!["victim_id"] },
                    Filter::HasEmptyNeighbor,
                    Filter::CanBeMovedByActor,
                ],
            ))),
            active_if(
                "nudge_unit_id",
                select(SelectStep::hex(
                    "nudge_dest",
                    vec![
                        Filter::Range {
                            max: Some(1),
                            min: None,
                            origin: None,
                            origin_key: Some("nudge_unit_id"),
                            origin_hex_key: None,
                            max_key: None,
                            min_key: None,
                            geometric: false,
                        },
                        empty(),
                    ],
                )),
            ),
            active_if("nudge_unit_id", move_unit(None, Some("nudge_unit_id"), "nudge_dest", 1, false)),
            attack(damage, 1, Some("victim_id"), false),
        ],
        "arcane_whirlpool" => vec![
            select(swap_select("swap_target_id", stats.range, None)),
            Step::SwapUnits { unit_a: me, unit_b_key: "swap_target_id" }.into(),
        ],
        "ebb_and_flow" => vec![
            select(swap_select("swap_target_1", stats.range, None)),
            Step::CheckAdjacency { unit_a: me, unit_b_key: "swap_target_1", output_key: "can_repeat" }.into(),
            Step::SwapUnits { unit_a: me, unit_b_key: "swap_target_1" }.into(),
            active_if(
                "can_repeat",
                Step::MayRepeatOnce(Box::new(MayRepeat::once(vec![
                    optional(select(swap_select(
                        "swap_target_2",
                        stats.range,
                        Some(Filter::ExcludeIdentity { exclude_self: true, exclude_keys: Vec::new() }),
                    ))),
                    active_if("swap_target_2", Step::SwapUnits { unit_a: me, unit_b_key: "swap_target_2" }),
                ]))),
            ),
        ],
        "dangerous_current" => {
            let mut steps = vec![adjacent_target("victim_id")];
            steps.extend(backstab("victim_id", "backstab_victim_id", 2, damage));
            steps
        }
        "raging_stream" => {
            let mut steps = vec![adjacent_target("victim_id")];
            steps.extend(backstab("victim_id", "backstab_victim_id", 3, damage));
            steps
        }
        "violent_torrent" => {
            let mut steps = vec![adjacent_target("victim_id_1")];
            steps.extend(backstab("victim_id_1", "backstab_victim_id_1", 5, damage));
            let [behind, discard, _] = backstab("victim_id_2", "backstab_victim_id_2", 5, damage);
            let repeat = vec![
                optional(select(SelectStep::unit(
                    "victim_id_2",
                    vec![
                        Filter::range(None, Some(1)),
                        enemy(),
                        Filter::ExcludeIdentity { exclude_self: true, exclude_keys: vec!["victim_id_1"] },
                    ],
                ))),
                behind,
                discard,
                // Com guarda: sem victim_id_2 o ataque abriria a própria escolha de alvo.
                active_if("victim_id_2", attack(damage, 1, Some("victim_id_2"), false)),
            ];
            steps.push(active_if("victim_id_1", Step::MayRepeatOnce(Box::new(MayRepeat::once(repeat)))));
            steps
        }
        "liquid_leap" | "magical_current" => teleport(me, stats.range, true),
        "stranger_tide" => teleport(me, stats.range, false),
        "rogue_wave" => attack_then_push(stats.range, game.cards[card as usize].is_ranged, damage, 2),
        "tidal_blast" => attack_then_push(stats.range, game.cards[card as usize].is_ranged, damage, 3),
        _ => return None,
    };
    Some(steps)
}

pub fn build_passive_steps(id: &str, _game: &Game, _st: &State, hero: u8, _card: CardId, trigger: &str) -> Option<Vec<Frame>> {
    let steps = match id {
        // Living Tsunami: "Uma vez por turno, antes de uma ação de ataque, você pode mover 1 casa."
        "living_tsunami" if trigger != "before_attack" => Vec::new(),
        "living_tsunami" => {
            vec![optional(Step::MoveSequence { unit: hero, range: 1, range_stat: false, destination_key: "target_hex" })]
        }
        _ => return None,
    };
    Some(steps)
}

pub fn build_defense_steps(id: &str, _game: &Game, _st: &State, _hero: u8, _card: CardId) -> Option<Vec<Frame>> {
    let steps = match id {
        "aspiring_duelist" => vec![Step::SetContextFlag { key: "ignore_minion_defense", value: Val::Bool(true) }.into()],
        _ => return None,
    };
    Some(steps)
}
