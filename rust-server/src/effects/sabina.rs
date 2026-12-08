//! Efeitos de Sabina. Referência: `goa2/scripts/sabina_effects.py`.
//!
//! A ultimate (Big Sodding Gun) soma +2 de ataque e de alcance ao ataque básico (as auras saem
//! dos dados) e faz o herói inimigo empurrado descartar ou ser derrotado (a passiva
//! `AfterPush`, abaixo).

use super::prelude::*;

/// `ExcludeIdentityFilter(exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: vec![key],
    }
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

/// Um lacaio (qualquer time) no raio.
fn minion_in_radius(radius: Option<i32>) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Minion),
        Filter::range(None, radius),
    ]
}

/// Um lacaio aliado no raio.
fn friendly_minion_in_radius(radius: Option<i32>) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Minion),
        Filter::friendly(),
        Filter::range(None, radius),
    ]
}

/// Listen Up, Roger Roger, Ready and Waiting: "Troque dois lacaios no raio." O último ignora a
/// imunidade do lacaio pesado.
fn swap_two_minions(
    radius: Option<i32>,
    prompts: (&'static str, &'static str),
    ignore_immunity: bool,
) -> Vec<Frame> {
    let first = SelectStep {
        skip_immunity_filter: ignore_immunity,
        ..SelectStep::unit(prompts.0, Key::SwapA, minion_in_radius(radius))
    };
    let mut filters = minion_in_radius(radius);
    filters.push(excluding(Key::SwapA));
    let second = SelectStep {
        skip_immunity_filter: ignore_immunity,
        ..SelectStep::unit(prompts.1, Key::SwapB, filters)
    };
    vec![
        first.into(),
        second.into(),
        Step::SwapUnits {
            unit_a: UnitRef::Key(Key::SwapA),
            unit_b: UnitRef::Key(Key::SwapB),
        }
        .into(),
    ]
}

/// `_build_minion_move_steps`: um lacaio aliado no raio anda 1 casa, para uma casa no raio.
fn minion_move_steps(radius: Option<i32>, minion: Key, dest: Key) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select a friendly minion in radius to move.",
            minion,
            friendly_minion_in_radius(radius),
        )
        .into(),
        SelectStep::hex(
            "Select destination (1 space, in radius).",
            dest,
            vec![
                Filter::Range(RangeFilter {
                    max: Some(1),
                    origin: UnitRef::Key(minion),
                    ..Default::default()
                }),
                Filter::empty(),
                Filter::range(None, radius),
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Key(minion),
            destination_key: dest,
            range: 1,
            ..Default::default()
        }
        .into(),
    ]
}

/// Troop Movement, Marching Orders, Path to Victory: o movimento do lacaio e as repetições.
/// Os dois primeiros repetem uma vez; o Path to Victory, até duas.
fn minion_moves(radius: Option<i32>, keys: [Key; 4], more: Option<u8>) -> Vec<Frame> {
    let [minion, dest, minion_again, dest_again] = keys;
    let mut steps = minion_move_steps(radius, minion, dest);
    let again = minion_move_steps(radius, minion_again, dest_again);
    steps.push(
        match more {
            None => MayRepeat::once(again),
            Some(times) => MayRepeat {
                prompt: "Move another friendly minion? (Path to Victory) ({}/{} done)",
                ..MayRepeat::times(times, again)
            },
        }
        .into(),
    );
    steps
}

/// Steady Advance e Unwavering Resolve: com 2 ou mais lacaios aliados no raio, pode recuperar
/// uma carta descartada; se recuperar, pode mover.
fn retrieve_then_move(hero: u8, radius: Option<i32>, distance: i32) -> Vec<Frame> {
    vec![
        CountStep::units(friendly_minion_in_radius(radius), Key::FriendlyMinionCount).into(),
        condition(
            Key::FriendlyMinionCount,
            Comparison::Ge,
            2,
            Key::CanRetrieve,
        ),
        active_if(
            Key::CanRetrieve,
            optional(SelectStep::card(
                "Select a discarded card to retrieve (optional).",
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
        active_if(
            Key::RetrievedCard,
            optional(MoveSequence::new(hero, distance, Key::TargetHex)),
        ),
    ]
}

/// `_targeting_time_adjacent_attack`: o alvo é escolhido e a adjacência medida antes do ataque,
/// porque o ataque pode derrotá-lo e tirá-lo do tabuleiro.
fn targeting_time_adjacent_attack(me: EntityId, stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select Attack Target",
            Key::VictimId,
            vec![Filter::within(stats.range), Filter::enemy()],
        )
        .into(),
        Step::CheckAdjacency {
            unit_a: me,
            unit_b_key: Key::VictimId,
            output_key: Key::WasAdjacent,
        }
        .into(),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::VictimId),
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
    ]
}

/// Um lacaio inimigo ao lado.
fn adjacent_enemy_minion() -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Minion),
        Filter::enemy(),
        Filter::within(1),
    ]
}

/// Quickdraw, Gunslinger, Dead Shot: "+N de ataque se o alvo jogou carta de ataque neste turno."
fn played_card_bonus(stats: CardStats, bonus: i64) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select a unit in range to attack.",
            Key::VictimId,
            vec![Filter::within(stats.range), Filter::enemy()],
        )
        .into(),
        // `RangeFilter(max_range=0)` a partir do alvo só deixa passar o próprio alvo.
        CountStep::units(
            vec![
                Filter::Range(RangeFilter {
                    max: Some(0),
                    origin: UnitRef::Key(Key::VictimId),
                    ..Default::default()
                }),
                Filter::PlayedCard {
                    action: Action::Attack,
                },
            ],
            Key::PlayedAttackCount,
        )
        .into(),
        condition(
            Key::PlayedAttackCount,
            Comparison::Ge,
            1,
            Key::TargetPlayedAttack,
        ),
        active_if(
            Key::TargetPlayedAttack,
            Step::SetContextFlag {
                key: Key::AtkBonus,
                value: Val::Int(bonus),
            },
        ),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::VictimId),
            damage_bonus_key: Some(Key::AtkBonus),
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
    ]
}

/// Close Support e Covering Fire: "um herói inimigo no raio ao lado de um lacaio seu descarta
/// uma carta, se puder" (no Covering Fire, ou é derrotado).
fn support_fire(radius: Option<i32>, defeat_on_no_card: bool) -> Vec<Frame> {
    let victim = Key::SupportVictim;
    vec![
        optional(SelectStep::unit(
            "Select an enemy hero adjacent to a friendly minion.",
            victim,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::range(None, radius),
                Filter::Adjacency(&[Tag::Friendly, Tag::Minion]),
            ],
        )),
        active_if(
            victim,
            if defeat_on_no_card {
                Step::ForceDiscardOrDefeat {
                    victim_key: victim,
                    immunity_source: None,
                }
            } else {
                Step::ForceDiscard {
                    victim_key: victim,
                    immunity_source: None,
                }
            },
        ),
    ]
}

/// As cartas de Sabina.
#[derive(Debug)]
pub struct Sabina;

impl HeroEffects for Sabina {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let Play { hero, me, .. } = *play;
        let steps = match id {
            "back_to_back" => vec![
                SelectStep::unit(
                    "Select a friendly minion to swap with.",
                    Key::SwapTargetId,
                    friendly_minion_in_radius(stats.radius),
                )
                .into(),
                Step::SwapUnits {
                    unit_a: UnitRef::Id(me),
                    unit_b: UnitRef::Key(Key::SwapTargetId),
                }
                .into(),
            ],
            // `RogerRogerEffect` repete o `ListenUpEffect` com outro raio.
            "listen_up" | "roger_roger" => swap_two_minions(
                stats.radius,
                (
                    "Select first minion to swap.",
                    "Select second minion to swap.",
                ),
                false,
            ),
            "ready_and_waiting" => swap_two_minions(
                stats.radius,
                (
                    "Select first minion to swap (ignores immunity).",
                    "Select second minion to swap (ignores immunity).",
                ),
                true,
            ),
            "point_blank_shot" => vec![
                AttackSequence {
                    is_ranged: true,
                    ..AttackSequence::new(stats.primary_value, stats.range)
                }
                .into(),
                // O alvo ainda está ao lado depois do ataque (a defesa pode tê-lo movido)?
                Step::CheckAdjacency {
                    unit_a: me,
                    unit_b_key: Key::VictimId,
                    output_key: Key::TargetStillAdjacent,
                }
                .into(),
                active_if(
                    Key::TargetStillAdjacent,
                    optional(Step::PushUnit {
                        target_key: Key::VictimId,
                        distance_key: None,
                        distance: 1,
                        collision_key: None,
                        source_key: None,
                        ignore_obstacles: false,
                    }),
                ),
            ],
            "troop_movement" => minion_moves(
                stats.radius,
                [Key::TmMinion, Key::TmDest, Key::TmRMinion, Key::TmRDest],
                None,
            ),
            "marching_orders" => minion_moves(
                stats.radius,
                [Key::MoMinion, Key::MoDest, Key::MoRMinion, Key::MoRDest],
                None,
            ),
            "path_to_victory" => minion_moves(
                stats.radius,
                [Key::PtvMinion, Key::PtvDest, Key::PtvRMinion, Key::PtvRDest],
                Some(2),
            ),
            "steady_advance" => retrieve_then_move(hero, stats.radius, 1),
            "unwavering_resolve" => retrieve_then_move(hero, stats.radius, 2),
            "shootout" => {
                let mut steps = targeting_time_adjacent_attack(me, stats);
                steps.extend([
                    active_if(
                        Key::WasAdjacent,
                        optional(SelectStep::unit(
                            "Select an enemy minion adjacent to you to remove (optional).",
                            Key::RemoveTarget,
                            adjacent_enemy_minion(),
                        )),
                    ),
                    active_if(
                        Key::RemoveTarget,
                        Step::RemoveUnit {
                            unit: UnitRef::Key(Key::RemoveTarget),
                        },
                    ),
                ]);
                steps
            }
            "quickdraw" | "gunslinger" => played_card_bonus(stats, 3),
            "dead_shot" => played_card_bonus(stats, 4),
            "close_support" => support_fire(stats.radius, false),
            "covering_fire" => support_fire(stats.radius, true),
            "bullet_hell" => {
                let mut steps = targeting_time_adjacent_attack(me, stats);
                steps.extend([
                    active_if(
                        Key::WasAdjacent,
                        optional(MultiSelect::units(
                            "Select enemy minions adjacent to you to remove. ({}/{})",
                            Key::RemoveTargets,
                            2,
                            adjacent_enemy_minion(),
                        )),
                    ),
                    ForEach::new(
                        Key::RemoveTargets,
                        Key::CurrentRemoveTarget,
                        vec![
                            Step::RemoveUnit {
                                unit: UnitRef::Key(Key::CurrentRemoveTarget),
                            }
                            .into(),
                        ],
                    )
                    .into(),
                ]);
                steps
            }
            // A ultimate não tem passos: as auras vêm dos dados e a passiva é `passive_steps`.
            "big_sodding_gun" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// Big Sodding Gun, `AfterPush`: o herói inimigo empurrado descarta uma carta ou é derrotado.
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "big_sodding_gun" {
            return None;
        }
        let pushed = play.st.ctx.entity(Key::PushVictimId);
        // Lacaio e aliado não contam: só herói inimigo.
        let enemy_hero = pushed.is_some_and(|e| {
            trigger == Trigger::AfterPush
                && play.st.hero_of(e).is_some()
                && play.st.team_of(play.game, e) != Some(play.game.heroes[play.hero as usize].team)
        });
        Some(if enemy_hero {
            vec![
                Step::ForceDiscardOrDefeat {
                    victim_key: Key::PushVictimId,
                    immunity_source: None,
                }
                .into(),
            ]
        } else {
            Vec::new()
        })
    }
}
