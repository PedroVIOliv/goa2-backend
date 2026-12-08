//! Efeitos de Widget. Referência: `goa2/scripts/widget_effects.py`.
//!
//! O Pyro é uma ficha (`TokenType::Pyro`, uma só, que fica entre as rodadas). As cartas escolhem
//! o Pyro no tabuleiro, movem-no, trocam de lugar com ele, tiram lacaios ao lado dele e o
//! arrastam junto de um inimigo (`CoDirectionalDrag`, com a ficha como âncora). A ultimate
//! (Dragon Knight) é a passiva `AfterMovement`: refaz a ação primária de uma carta de habilidade
//! virada para cima.

use super::prelude::*;
use crate::domain::state::CardId;
use crate::engine::rules;

/// A escolha do Pyro no raio (`auto_select_if_one`: sozinho, se for o único e a escolha for
/// obrigatória), com o texto de cada uso.
fn pyro_choice(prompt: &'static str, output_key: Key, range: i32, mandatory: bool) -> Frame {
    let step = SelectStep {
        auto_select_if_one: true,
        ..SelectStep::new(
            TargetType::UnitOrToken,
            prompt,
            output_key,
            vec![
                Filter::UnitType(UnitKind::Token),
                Filter::TokenType(Some(TokenType::Pyro)),
                Filter::within(range),
            ],
        )
    };
    if mandatory {
        step.into()
    } else {
        optional(step)
    }
}

/// `_pyro_selection_step`.
fn pyro_selection(output_key: Key, range: i32, mandatory: bool) -> Frame {
    pyro_choice("Select Pyro", output_key, range, mandatory)
}

/// `SelectStep(HEX, "Select ... destination (up to N)")`: casa livre a até `distance` casas de
/// caminho de `unit`.
fn destination(prompt: Prompt, output_key: Key, unit: UnitRef, distance: i32) -> SelectStep {
    SelectStep::hex(
        prompt,
        output_key,
        vec![
            Filter::empty(),
            Filter::MovementPath {
                range: distance,
                unit,
                pass_through: false,
            },
        ],
    )
}

fn pyro_destination_prompt(distance: i32) -> Prompt {
    Prompt::with("Select Pyro destination (up to {})", &[V::Int(distance)])
}

/// `_move_selected_pyro_steps`: a casa de destino do Pyro já escolhido e o movimento dele.
fn move_selected_pyro(
    pyro_key: Key,
    destination_key: Key,
    distance: i32,
    active_if_key: Option<Key>,
) -> [Frame; 2] {
    let select = optional(destination(
        pyro_destination_prompt(distance),
        destination_key,
        UnitRef::Key(pyro_key),
        distance,
    ));
    let select = match active_if_key {
        Some(key) => active_if(key, select),
        None => select,
    };
    [
        select,
        active_if(
            destination_key,
            MoveToken::new(pyro_key, destination_key, distance),
        ),
    ]
}

/// `_move_pyro_steps`: escolhe o Pyro (no raio) e o move até `distance` casas.
fn move_pyro(range: i32, distance: i32, mandatory: bool) -> Vec<Frame> {
    let mut steps = vec![pyro_choice(
        "Select Pyro to move",
        Key::PyroId,
        range,
        mandatory,
    )];
    steps.extend(move_selected_pyro(
        Key::PyroId,
        Key::PyroDest,
        distance,
        Some(Key::PyroId),
    ));
    steps
}

/// `_move_widget_steps`: Widget anda até 2 casas.
fn move_widget(me: EntityId, destination_key: Key, active_if_key: Key) -> [Frame; 2] {
    [
        active_if(
            active_if_key,
            optional(destination(
                "Select Widget destination (up to 2)".into(),
                destination_key,
                UnitRef::Id(me),
                2,
            )),
        ),
        active_if(
            destination_key,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key,
                range: 2,
                ..Default::default()
            },
        ),
    ]
}

/// `_swap_with_pyro_steps`: o Pyro (no raio) troca de lugar com Widget ou, se `friends`, com um
/// herói aliado.
fn swap_with_pyro(distance: i32, mandatory: bool, friends: bool) -> Vec<Frame> {
    let relation = |relation| Filter::Team { relation };
    let mut target_filters = vec![Filter::UnitType(UnitKind::Hero), Filter::within(distance)];
    target_filters.push(if friends {
        Filter::Or(vec![
            relation(Relation::SelfOnly),
            relation(Relation::Friendly),
        ])
    } else {
        relation(Relation::SelfOnly)
    });
    let maybe = |f: Frame| if mandatory { f } else { optional(f) };
    vec![
        pyro_selection(Key::PyroSwapId, distance, mandatory),
        active_if(
            Key::PyroSwapId,
            maybe(
                SelectStep {
                    skip_self_filter: true,
                    ..SelectStep::unit(
                        "Select yourself or a friendly hero to swap with Pyro",
                        Key::PyroSwapTarget,
                        target_filters,
                    )
                }
                .into(),
            ),
        ),
        active_if(
            Key::PyroSwapTarget,
            maybe(
                Step::SwapUnits {
                    unit_a: UnitRef::Key(Key::PyroSwapId),
                    unit_b: UnitRef::Key(Key::PyroSwapTarget),
                }
                .into(),
            ),
        ),
    ]
}

/// `_diversionary_steps`: ataque ao lado e, se quiser, o Pyro anda `pyro_move` casas.
fn diversionary(damage: i32, pyro_move: i32) -> Vec<Frame> {
    let mut steps = vec![AttackSequence::new(damage, 1).into()];
    steps.extend(move_pyro(99, pyro_move, false));
    steps
}

/// `_airborne_steps`: troca com o Pyro, ataque ao lado e, com `after_swap`, outra troca.
fn airborne(damage: i32, radius: i32, after_swap: bool) -> Vec<Frame> {
    let mut steps = swap_with_pyro(radius, false, false);
    steps.push(AttackSequence::new(damage, 1).into());
    if after_swap {
        steps.extend(swap_with_pyro(radius, false, false));
    }
    steps
}

/// `_pyro_adjacent_enemy_minion_removal_steps`: um lacaio inimigo ao lado do Pyro sai do
/// tabuleiro (derrotado por Widget, se `defeat`) e o Pyro vai junto.
fn pyro_removal(me: EntityId, range: i32, defeat: bool) -> Vec<Frame> {
    let minion = UnitRef::Key(Key::PyroAdjacentMinion);
    vec![
        pyro_selection(Key::PyroSkillId, 99, true),
        active_if(
            Key::PyroSkillId,
            SelectStep::unit(
                "Select an enemy minion adjacent to Pyro",
                Key::PyroAdjacentMinion,
                vec![
                    Filter::UnitType(UnitKind::Minion),
                    Filter::enemy(),
                    Filter::within(range),
                    Filter::AdjacencyToContext {
                        target_key: Key::PyroSkillId,
                    },
                ],
            ),
        ),
        if defeat {
            Step::DefeatUnit {
                victim: minion,
                killer: Some(me),
                assist_multiplier: 1,
            }
            .into()
        } else {
            Step::RemoveUnit { unit: minion }.into()
        },
        Step::RemoveToken {
            token: UnitRef::Key(Key::PyroSkillId),
        }
        .into(),
    ]
}

/// `_drag_steps`: o Pyro e um inimigo ao lado dele andam 2 ou 3 casas, na mesma direção.
fn drag(ignore_obstacles: bool) -> Vec<Frame> {
    vec![
        pyro_selection(Key::DragPyroId, 99, true),
        active_if(
            Key::DragPyroId,
            SelectStep::unit(
                "Select an enemy unit adjacent to Pyro",
                Key::DragEnemyId,
                vec![
                    Filter::enemy(),
                    Filter::AdjacencyToContext {
                        target_key: Key::DragPyroId,
                    },
                    Filter::CanBeMovedByActor,
                ],
            ),
        ),
        active_if(
            Key::DragEnemyId,
            SelectStep::hex(
                "Select Pyro destination (2 or 3 spaces in a straight line)",
                Key::DragPyroDest,
                vec![
                    Filter::Range(RangeFilter {
                        min: Some(2),
                        max: Some(3),
                        origin: UnitRef::Key(Key::DragPyroId),
                        ..Default::default()
                    }),
                    Filter::InStraightLineFrom {
                        origin_key: Key::DragPyroId,
                    },
                    Filter::CoMoverValidHex {
                        anchor_key: Key::DragPyroId,
                        partner_key: Key::DragEnemyId,
                        ignore_path_obstacles: ignore_obstacles,
                    },
                ],
            ),
        ),
        Step::CoDirectionalDrag {
            keys: [
                Key::DragPyroId,
                Key::DragEnemyId,
                Key::DragPyroDest,
                Key::CoDragPartnerDest,
            ],
            ignore_path_obstacles: ignore_obstacles,
            anchor_is_token: true,
        }
        .into(),
    ]
}

/// `_breath_steps`: um herói inimigo no alcance e em linha reta do Pyro descarta uma carta (ou,
/// se `defeat_if_unable` e não puder, é derrotado).
fn breath(range: i32, defeat_if_unable: bool) -> Vec<Frame> {
    let victim_key = Key::BreathTarget;
    vec![
        pyro_selection(Key::PyroBreathId, 99, true),
        active_if(
            Key::PyroBreathId,
            SelectStep::unit(
                "Select an enemy hero in range and in a straight line from Pyro",
                victim_key,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::Range(RangeFilter {
                        max: Some(range),
                        origin: UnitRef::Key(Key::PyroBreathId),
                        ..Default::default()
                    }),
                    Filter::InStraightLineFrom {
                        origin_key: Key::PyroBreathId,
                    },
                ],
            ),
        ),
        if defeat_if_unable {
            Step::ForceDiscardOrDefeat {
                victim_key,
                immunity_source: None,
            }
            .into()
        } else {
            Step::ForceDiscard {
                victim_key,
                immunity_source: None,
            }
            .into()
        },
    ]
}

/// `CheckContextConditionStep(input_key=..., operator="==", threshold=..., output_key=...)`.
fn check(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// `_performable_faceup_skill_card_ids`: as cartas de habilidade resolvidas e viradas para cima
/// cuja ação primária o herói pode fazer agora (a ação é de habilidade *sobre a carta dela*: o
/// que proíbe habilidade fora das douradas, como a Spell Break da Arien, vale contra ela).
fn performable_skill_cards(play: &Play) -> Vec<CardId> {
    let (game, st) = (play.game, play.st);
    st.heroes[play.hero as usize]
        .played
        .iter()
        .flatten()
        .copied()
        .filter(|&c| {
            !st.cards[c as usize].facedown
                && game.cards[c as usize].primary_action == Some(Action::Skill)
                && rules::can_perform_action(game, st, play.me, Action::Skill, Some(c))
        })
        .collect()
}

/// `SelectStep(CARD, container=PLAYED, card_action_types=[SKILL], allowed_card_ids=...)`.
fn skill_card_selection(prompt: &'static str, output_key: Key, allowed: Vec<CardId>) -> SelectStep {
    SelectStep {
        card_action_types: [Action::Skill].into(),
        filters: vec![Filter::CardIn(allowed.into())],
        ..SelectStep::card(prompt, output_key, CardContainer::Played)
    }
}

/// Dragon Bond: pôr o Pyro num espaço do raio ou mover Widget e o Pyro, na ordem que quiser.
fn dragon_bond(play: &Play, stats: CardStats) -> Vec<Frame> {
    let me = play.me;
    let mut steps: Vec<Frame> = vec![
        Step::SetContextFlag {
            key: Key::WidgetId,
            value: Val::Entity(me),
        }
        .into(),
        SelectStep::number(
            "Choose one",
            Key::DragonBondChoice,
            &[
                (1, "Place Pyro into a space in radius"),
                (2, "Move yourself and Pyro up to 2 spaces"),
            ],
        )
        .into(),
        check(Key::DragonBondChoice, 1, Key::DragonBondPlace),
        active_if(
            Key::DragonBondPlace,
            SelectStep::hex(
                "Select a space in radius for Pyro",
                Key::PyroPlaceHex,
                vec![Filter::within(stats.radius.unwrap_or(0)), Filter::empty()],
            ),
        ),
        active_if(
            Key::PyroPlaceHex,
            PlaceToken::new(TokenType::Pyro, Key::PyroPlaceHex),
        ),
        check(Key::DragonBondChoice, 2, Key::DragonBondMove),
        active_if(
            Key::DragonBondMove,
            SelectStep {
                auto_select_if_one: true,
                ..SelectStep::new(
                    TargetType::UnitOrToken,
                    "Select Pyro in play",
                    Key::DragonBondPyro,
                    vec![
                        Filter::UnitType(UnitKind::Token),
                        Filter::TokenType(Some(TokenType::Pyro)),
                        Filter::within(99),
                    ],
                )
            },
        ),
        active_if(
            Key::DragonBondPyro,
            SelectStep::number(
                "Choose who moves first",
                Key::DragonBondOrder,
                &[(1, "Move Widget first"), (2, "Move Pyro first")],
            ),
        ),
        check(Key::DragonBondOrder, 1, Key::DragonBondWidgetFirst),
    ];
    steps.extend(move_widget(
        me,
        Key::DragonBondWidgetDestFirst,
        Key::DragonBondWidgetFirst,
    ));
    steps.extend(move_selected_pyro(
        Key::DragonBondPyro,
        Key::DragonBondPyroDestSecond,
        2,
        Some(Key::DragonBondWidgetFirst),
    ));
    steps.push(check(Key::DragonBondOrder, 2, Key::DragonBondPyroFirst));
    steps.extend(move_selected_pyro(
        Key::DragonBondPyro,
        Key::DragonBondPyroDestFirst,
        2,
        Some(Key::DragonBondPyroFirst),
    ));
    steps.extend(move_widget(
        me,
        Key::DragonBondWidgetDestSecond,
        Key::DragonBondPyroFirst,
    ));
    steps
}

/// Fight as One: ataque ao lado e a ação primária de uma carta de habilidade resolvida, sem
/// poder mirar quem acabou de ser atacado.
fn fight_as_one(play: &Play, stats: CardStats) -> Vec<Frame> {
    let attack = AttackSequence {
        target_output_key: Some(Key::FightAsOneInitialTarget),
        ..AttackSequence::new(stats.primary_value, 1)
    };
    vec![
        attack.into(),
        optional(skill_card_selection(
            "Select a resolved skill card to perform",
            Key::FightAsOneSkillCard,
            performable_skill_cards(play),
        )),
        active_if(
            Key::FightAsOneSkillCard,
            Step::PerformPrimaryAction {
                card_key: Key::FightAsOneSkillCard,
                hero: Some(play.hero),
                exclude_target_key: Some(Key::FightAsOneInitialTarget),
            },
        ),
    ]
}

#[derive(Debug)]
pub struct Widget;

impl HeroEffects for Widget {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let radius = || stats.radius.unwrap_or(0);
        let steps = match id {
            "dragon_bond" => dragon_bond(play, stats),
            "take_off" | "all_aboard" => swap_with_pyro(stats.range, true, true),
            "safe_landing" => {
                let mut steps = move_pyro(stats.range, 1, false);
                steps.extend(swap_with_pyro(stats.range, true, true));
                steps
            }
            "diversionary_strike" => diversionary(stats.primary_value, 2),
            "diversionary_attack" => diversionary(stats.primary_value, 3),
            "diversionary_assault" => diversionary(stats.primary_value, 4),
            "fight_as_one" => fight_as_one(play, stats),
            "airborne_attack" => airborne(stats.primary_value, radius(), false),
            "airborne_assault" => airborne(stats.primary_value, radius(), true),
            "nibble" => pyro_removal(play.me, stats.range, false),
            "gnaw" => pyro_removal(play.me, stats.range, true),
            "fiery_breath" | "flaming_breath" => breath(stats.range, false),
            "scorching_breath" => breath(stats.range, true),
            "drag_off" => drag(false),
            "carry_away" => drag(true),
            // A ultimate é só a passiva.
            "dragon_knight" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    fn should_offer_passive(&self, id: &str, play: &Play, _trigger: Trigger) -> Option<bool> {
        (id == "dragon_knight").then(|| !performable_skill_cards(play).is_empty())
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "dragon_knight" {
            return None;
        }
        let allowed = performable_skill_cards(play);
        if trigger != Trigger::AfterMovement || allowed.is_empty() {
            return Some(Vec::new());
        }
        Some(vec![
            skill_card_selection(
                "Select a faceup skill card to perform",
                Key::DragonKnightSkillCard,
                allowed,
            )
            .into(),
            active_if(
                Key::DragonKnightSkillCard,
                Step::PerformPrimaryAction {
                    card_key: Key::DragonKnightSkillCard,
                    hero: Some(play.hero),
                    exclude_target_key: None,
                },
            ),
        ])
    }
}
