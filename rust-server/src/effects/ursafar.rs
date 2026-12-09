//! Efeitos de Ursafar. Referência: `goa2/scripts/ursafar_effects.py`.
//!
//! A mecânica própria é o ENRAGED: quase toda carta diz "Esta rodada: você está enfurecido" (um
//! efeito ativo `EffectType::Enraged` da própria rodada) e as de "Se enfurecido, ..." decidem
//! ao montar os passos (`is_enraged`), como no Python. A ultimate (Unbound Fury) enfurece sempre
//! e faz toda carta resolvida contar como ativa (`rules::card_is_active`).

use super::prelude::*;
use crate::domain::state::{CardId, Game, State};
use crate::engine::rules;

/// `is_enraged`: o herói que joga (`hero`, que na Mind Grip da NebKher não é o dono da carta) tem
/// a Unbound Fury em jogo ou um efeito ENRAGED vivo dele (`source_id`, o performador). Efeito
/// dormente (carta jogada e ainda não resolvida) não conta.
fn is_enraged(play: &Play) -> bool {
    rules::has_unbound_fury(play.game, play.st, play.hero)
        || play
            .st
            .active_effects
            .iter()
            .any(|e| e.effect_type == EffectType::Enraged && e.source == play.me && e.is_active)
}

/// `is_enraged(state, hero)` sem uma carta em jogo: o que o bot lê no planejamento.
pub(super) fn is_enraged_hero(game: &Game, st: &State, hero: u8) -> bool {
    let me = st.hero_entity(hero);
    is_enraged(&Play {
        game,
        st,
        hero,
        me,
        card: 0,
    })
}

/// `_enraged_effect_step`: "Esta rodada: você está enfurecido."
fn enraged_effect(play: &Play) -> Frame {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: None,
        affects: AffectsFilter::SelfOnly,
    };
    let effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(EffectType::Enraged, scope, DurationType::ThisRound)
    };
    create_effect_step(play.card, effect)
}

/// O passo de enfurecer vai sempre no fim da lista da carta.
fn then_enraged(play: &Play, mut steps: Vec<Frame>) -> Vec<Frame> {
    steps.push(enraged_effect(play));
    steps
}

/// Cold Ire e Eyes of Flame: "Se enfurecido, ganhe +N de movimento."
fn movement_bonus(play: &Play, stats: CardStats, bonus: i32) -> Vec<Frame> {
    let bonus = if is_enraged(play) { bonus } else { 0 };
    then_enraged(
        play,
        vec![MoveSequence::new(play.hero, stats.primary_value + bonus, Key::TargetHex).into()],
    )
}

/// Sniff Out e Eyes on the Prey ("descarte, se puder") e Apex Predator ("descarte ou seja
/// derrotado"): só enfurecido, e sem carta que enfureça.
fn discard_enemy_hero(
    play: &Play,
    stats: CardStats,
    prompt: &'static str,
    or_defeat: bool,
) -> Vec<Frame> {
    if !is_enraged(play) {
        return Vec::new();
    }
    let discard = if or_defeat {
        Step::ForceDiscardOrDefeat {
            victim_key: Key::VictimId,
            immunity_source: None,
        }
    } else {
        Step::ForceDiscard {
            victim_key: Key::VictimId,
            immunity_source: None,
        }
    };
    vec![
        optional(SelectStep::unit(
            prompt,
            Key::VictimId,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(stats.range),
                Filter::Immunity,
            ],
        )),
        discard.into(),
    ]
}

/// Os lacaios inimigos no raio da carta.
fn enemy_minions_in_radius(stats: CardStats) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Minion),
        Filter::enemy(),
        Filter::within(stats.radius.unwrap_or(0)),
    ]
}

/// Prey Drive, Prey Abundance e Feeding Frenzy: "Depois do ataque: se enfurecido, e o alvo não foi
/// removido, remova até N lacaios inimigos no raio."
fn prey(play: &Play, stats: CardStats, minions: u8) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![AttackSequence::new(stats.primary_value, 1).into()];
    if is_enraged(play) {
        steps.push(
            Step::CheckUnitOnBoard {
                unit_key: Key::VictimId,
                output_key: Key::TargetNotRemoved,
            }
            .into(),
        );
        if minions == 1 {
            steps.extend([
                active_if(
                    Key::TargetNotRemoved,
                    optional(SelectStep::unit(
                        "Select an enemy minion in radius to remove (optional).",
                        Key::RemoveTarget,
                        enemy_minions_in_radius(stats),
                    )),
                ),
                active_if(
                    Key::RemoveTarget,
                    Step::RemoveUnit {
                        unit: UnitRef::Key(Key::RemoveTarget),
                    },
                ),
            ]);
        } else {
            steps.extend([
                active_if(
                    Key::TargetNotRemoved,
                    optional(MultiSelect::units(
                        "Select enemy minions in radius to remove. ({}/{})",
                        Key::RemoveTargets,
                        minions,
                        enemy_minions_in_radius(stats),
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
        }
    }
    then_enraged(play, steps)
}

/// Prowling Brute, Rampaging Beast e Unstoppable Force: "Se enfurecido, depois do movimento, pode
/// trocar com uma unidade ou ficha ao lado; se trocar, ande até N casas a mais." `extra` é N (0:
/// só a troca).
fn move_swap(play: &Play, stats: CardStats, extra: i32) -> Vec<Frame> {
    let me = play.me;
    let mut steps: Vec<Frame> =
        vec![MoveSequence::new(play.hero, stats.primary_value, Key::TargetHex).into()];
    if is_enraged(play) {
        steps.extend([
            optional(SelectStep::new(
                TargetType::UnitOrToken,
                "Select a unit or token adjacent to you to swap with (optional).",
                Key::SwapTarget,
                vec![Filter::within(1)],
            )),
            Step::SwapUnits {
                unit_a: UnitRef::Id(me),
                unit_b: UnitRef::Key(Key::SwapTarget),
            }
            .into(),
        ]);
        if extra > 0 {
            let (prompt, key) = if extra == 1 {
                (
                    "Move up to 1 additional space (optional).",
                    Key::RampagingBeastAdditionalHex,
                )
            } else {
                (
                    "Move up to 2 additional spaces (optional).",
                    Key::UnstoppableForceAdditionalHex,
                )
            };
            steps.extend([
                active_if(
                    Key::SwapTarget,
                    optional(SelectStep::hex(
                        prompt,
                        key,
                        vec![
                            Filter::MovementPath {
                                range: extra,
                                unit: UnitRef::Id(me),
                                pass_through: false,
                            },
                            Filter::Obstacle {
                                is_obstacle: false,
                                exclude: Some(me),
                                exclude_key: None,
                            },
                        ],
                    )),
                ),
                active_if(
                    key,
                    optional(MoveUnit {
                        unit: UnitRef::Id(me),
                        destination_key: key,
                        range: extra,
                        ..Default::default()
                    }),
                ),
            ]);
        }
    }
    then_enraged(play, steps)
}

/// `SetContextFlagStep(key="self_hero", value=hero.id)` e `GainCoinsStep(hero_key="self_hero")`.
fn gain_coins(play: &Play, amount: u8) -> [Frame; 2] {
    [
        Step::SetContextFlag {
            key: Key::UrSelfHero,
            value: Val::Entity(play.me),
        }
        .into(),
        Step::GainCoins {
            hero_key: Key::UrSelfHero,
            amount,
        }
        .into(),
    ]
}

/// Tear: "Depois do ataque: se enfurecido, ganhe 2 moedas; se derrotou um herói, ele gasta 1 vida
/// a mais." (`rules_version >= TARGET_DEFEAT_LOG` é sempre verdade: a versão é a corrente.)
fn tear(play: &Play, stats: CardStats) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        AttackSequence {
            target_output_key: Some(Key::TearVictim),
            ..AttackSequence::new(stats.primary_value, 1)
        }
        .into(),
    ];
    if is_enraged(play) {
        steps.extend(gain_coins(play, 2));
        steps.extend([
            Step::CheckTargetDefeated {
                target_key: Key::TearVictim,
                output_key: Key::TargetDefeated,
                by_actor: true,
            }
            .into(),
            Step::CheckUnitType {
                unit: UnitRef::Key(Key::TearVictim),
                expected: UnitKind::Hero,
                output_key: Key::TargetIsHero,
            }
            .into(),
            Step::CombineBooleanContext {
                key_a: Key::TargetDefeated,
                key_b: Key::TargetIsHero,
                output_key: Key::HeroDefeated,
                and: true,
            }
            .into(),
            active_if(
                Key::HeroDefeated,
                Step::SpendAdditionalLifeCounter {
                    victim_key: Key::TearVictim,
                    amount: 1,
                },
            ),
        ]);
    }
    then_enraged(play, steps)
}

/// `_get_active_effect_card_ids`: as cartas jogadas, ativas e viradas para cima cujos passos criam
/// um efeito (`CreateEffectStep`), fora a própria. As do Ursafar montam os passos aqui mesmo.
fn active_effect_cards(play: &Play) -> Vec<CardId> {
    let hero = &play.st.heroes[play.hero as usize];
    hero.played
        .iter()
        .flatten()
        .copied()
        .filter(|&c| c != play.card)
        .filter(|&c| {
            rules::card_is_active(play.game, play.st, c) && !play.st.cards[c as usize].facedown
        })
        .filter(|&c| {
            let stats = super::compute_card_stats(play.game, play.st, play.me, c);
            let other = Play { card: c, ..*play };
            let id = play.game.cards[c as usize].effect_id.as_str();
            Ursafar.steps(id, &other, stats).is_some_and(|steps| {
                steps
                    .iter()
                    .any(|f| matches!(f.step, Step::CreateEffect(_)))
            })
        })
        .collect()
}

/// Angry Roar: "Se enfurecido, faça a ação primária de uma carta sua ativa com efeito ativo."
fn angry_roar(play: &Play) -> Vec<Frame> {
    let mut steps: Vec<Frame> = Vec::new();
    if is_enraged(play) {
        let valid = active_effect_cards(play);
        if !valid.is_empty() {
            steps.extend([
                SelectStep {
                    card_is_active: Some(true),
                    filters: vec![Filter::CardIn(valid.into())],
                    ..SelectStep::card(
                        "Select an active card with an active effect to perform its primary action.",
                        Key::RoarCard,
                        CardContainer::Played,
                    )
                }
                .into(),
                Step::PerformPrimaryAction {
                    card_key: Key::RoarCard,
                    hero: Some(play.hero),
                    exclude_target_key: None,
                }
                .into(),
            ]);
        }
    }
    then_enraged(play, steps)
}

/// Os dois passos de recuperar uma carta do descarte, ligados à chave `gate` (ou sem chave).
fn retrieve_steps(card_key: Key, gate: Option<Key>) -> [Frame; 2] {
    let select = optional(SelectStep::card(
        "Select a discarded card to retrieve.",
        card_key,
        CardContainer::Discard,
    ));
    let select = match gate {
        Some(gate) => active_if(gate, select),
        None => select,
    };
    [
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

/// A escolha de uma carta do descarte e a ação primária dela, ligadas à chave `gate`.
fn perform_discarded(play: &Play, gate: Key) -> [Frame; 2] {
    [
        active_if(
            gate,
            SelectStep::card(
                "Select a discarded card to perform its primary action.",
                Key::PerformCard,
                CardContainer::Discard,
            ),
        ),
        active_if(
            gate,
            Step::PerformPrimaryAction {
                card_key: Key::PerformCard,
                hero: Some(play.hero),
                exclude_target_key: None,
            },
        ),
    ]
}

/// Instinctive Reaction: "Se enfurecido, escolha um: faça a ação primária de uma carta do descarte
/// ou recupere uma carta do descarte." (Sem passo de enfurecer: verde só consulta.)
fn instinctive_reaction(play: &Play) -> Vec<Frame> {
    if !is_enraged(play) {
        return Vec::new();
    }
    let mut steps: Vec<Frame> = vec![
        SelectStep::number(
            "Choose one",
            Key::IrChoice,
            &[
                (1, "Perform the primary action of a discarded card"),
                (2, "Retrieve a discarded card"),
            ],
        )
        .into(),
        Step::CheckContextCondition {
            input_key: Key::IrChoice,
            operator: Comparison::Eq,
            threshold: 1,
            output_key: Key::ChosePerform,
        }
        .into(),
    ];
    steps.extend(perform_discarded(play, Key::ChosePerform));
    steps.push(
        Step::CheckContextCondition {
            input_key: Key::IrChoice,
            operator: Comparison::Eq,
            threshold: 2,
            output_key: Key::ChoseRetrieve,
        }
        .into(),
    );
    steps.extend(retrieve_steps(Key::RetrieveCard, Some(Key::ChoseRetrieve)));
    steps
}

/// Evolutionary Response: "Se enfurecido, escolha um, ou ambos". A ordem de "ambos" fica com o
/// jogador: recuperar antes de fazer a ação muda o que há no descarte.
fn evolutionary_response(play: &Play) -> Vec<Frame> {
    if !is_enraged(play) {
        return Vec::new();
    }
    let condition = |operator, threshold, output_key| -> Frame {
        Step::CheckContextCondition {
            input_key: Key::ErChoice,
            operator,
            threshold,
            output_key,
        }
        .into()
    };
    let mut steps: Vec<Frame> = vec![
        SelectStep::number(
            "Choose one, or both",
            Key::ErChoice,
            &[
                (1, "Perform the primary action of a discarded card"),
                (2, "Retrieve a discarded card"),
                (3, "Both — perform first, then retrieve"),
                (4, "Both — retrieve first, then perform"),
            ],
        )
        .into(),
        // Faz a ação em 1, 3 e 4 (tudo menos só recuperar).
        condition(Comparison::Ne, 2, Key::DoPerform),
        // Recupera antes da ação só em 4.
        condition(Comparison::Eq, 4, Key::ErRetrieveFirst),
        // Recupera depois da ação em 2 e 3.
        condition(Comparison::Ge, 2, Key::ErGe2),
        condition(Comparison::Le, 3, Key::ErLe3),
        Step::CombineBooleanContext {
            key_a: Key::ErGe2,
            key_b: Key::ErLe3,
            output_key: Key::ErRetrieveLast,
            and: true,
        }
        .into(),
    ];
    steps.extend(retrieve_steps(
        Key::ErRetrieveCardFirst,
        Some(Key::ErRetrieveFirst),
    ));
    steps.extend(perform_discarded(play, Key::DoPerform));
    steps.extend(retrieve_steps(
        Key::ErRetrieveCardLast,
        Some(Key::ErRetrieveLast),
    ));
    steps
}

/// As cartas de Ursafar.
#[derive(Debug)]
pub struct Ursafar;

impl HeroEffects for Ursafar {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "cold_ire" => movement_bonus(play, stats, 1),
            "eyes_of_flame" => movement_bonus(play, stats, 2),
            "rip" => {
                let mut steps: Vec<Frame> =
                    vec![AttackSequence::new(stats.primary_value, 1).into()];
                if is_enraged(play) {
                    steps.extend(gain_coins(play, 1));
                }
                then_enraged(play, steps)
            }
            "sniff_out" | "eyes_on_the_prey" => discard_enemy_hero(
                play,
                stats,
                "Select an enemy hero in range to discard a card",
                false,
            ),
            "apex_predator" => {
                discard_enemy_hero(play, stats, "Select an enemy hero in range", true)
            }
            "prey_drive" | "prey_abundance" => prey(play, stats, 1),
            "feeding_frenzy" => prey(play, stats, 2),
            "prowling_brute" => move_swap(play, stats, 0),
            "rampaging_beast" => move_swap(play, stats, 1),
            "unstoppable_force" => move_swap(play, stats, 2),
            "claws_that_catch" => {
                let mut steps: Vec<Frame> = Vec::new();
                if is_enraged(play) {
                    steps.extend([
                        optional(SelectStep::hex(
                            "Move 1 space to a space adjacent to an enemy hero (optional).",
                            Key::DashHex,
                            vec![
                                Filter::within(1),
                                Filter::empty(),
                                Filter::Adjacency(&[Tag::Enemy, Tag::Hero]),
                            ],
                        )),
                        optional(MoveUnit {
                            unit: UnitRef::Id(play.me),
                            destination_key: Key::DashHex,
                            ..Default::default()
                        }),
                    ]);
                }
                steps.push(AttackSequence::new(stats.primary_value, 1).into());
                then_enraged(play, steps)
            }
            "tear" => tear(play, stats),
            "angry_roar" => angry_roar(play),
            "instinctive_reaction" => instinctive_reaction(play),
            "evolutionary_response" => evolutionary_response(play),
            // Passiva: sempre enfurecido (`is_enraged`) e toda carta resolvida conta como ativa
            // (`rules::card_is_active`). Os passos de ação não existem.
            "unbound_fury" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// `on_ultimate_unlocked` da Unbound Fury liga `enraged_active_override` em todas as cartas
    /// do herói. No Rust isso é uma conta (`rules::card_is_active`), sem estado por carta: a
    /// marca vale para toda carta do herói, nunca é desligada e só conta com a carta resolvida.
    fn on_ultimate_unlocked(&self, id: &str, _game: &Game, _st: &mut State, _hero: u8) -> bool {
        id == "unbound_fury"
    }
}
