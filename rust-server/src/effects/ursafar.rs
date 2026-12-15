//! Ursafar's effects. Reference: `goa2/scripts/ursafar_effects.py`.
//!
//! The own mechanic is ENRAGED: almost every card says "This round: you are enraged" (an
//! active effect `EffectType::Enraged` of the round itself) and those with "If enraged, ..." decide
//! when building the steps (`is_enraged`), as in Python. The ultimate (Unbound Fury) always enrages
//! and makes every resolved card count as active (`rules::card_is_active`).

use super::prelude::*;
use crate::domain::rules_version;
use crate::domain::state::{CardId, Game, State};
use crate::engine::rules;

/// `is_enraged`: the hero who plays (`hero`, who in NebKher's Mind Grip is not the card's owner) has
/// Unbound Fury in play or a live ENRAGED effect of his (`source_id`, the performer). A
/// dormant effect (card played and not yet resolved) does not count.
fn is_enraged(play: &Play) -> bool {
    rules::has_unbound_fury(play.game, play.st, play.hero)
        || play
            .st
            .active_effects
            .iter()
            .any(|e| e.effect_type == EffectType::Enraged && e.source == play.me && e.is_active)
}

/// `is_enraged(state, hero)` without a card in play: what the bot reads in planning.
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

/// `_enraged_effect_step`: "This round: you are enraged."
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

/// The enrage step always goes at the end of the card's list.
fn then_enraged(play: &Play, mut steps: Vec<Frame>) -> Vec<Frame> {
    steps.push(enraged_effect(play));
    steps
}

/// Cold Ire and Eyes of Flame: "If enraged, gain +N movement."
fn movement_bonus(play: &Play, stats: CardStats, bonus: i32) -> Vec<Frame> {
    let bonus = if is_enraged(play) { bonus } else { 0 };
    then_enraged(
        play,
        vec![MoveSequence::new(play.hero, stats.primary_value + bonus, Key::TargetHex).into()],
    )
}

/// Sniff Out and Eyes on the Prey ("discard, if able") and Apex Predator ("discard or be
/// defeated"): only when enraged, and with no card that enrages.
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

/// The enemy minions in the card's radius.
fn enemy_minions_in_radius(stats: CardStats) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Minion),
        Filter::enemy(),
        Filter::within(stats.radius.unwrap_or(0)),
    ]
}

/// Prey Drive, Prey Abundance and Feeding Frenzy: "After the attack: if enraged, and the target was not
/// removed, remove up to N enemy minions in the radius."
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

/// Prowling Brute, Rampaging Beast and Unstoppable Force: "If enraged, after the movement, may
/// swap with an adjacent unit or token; if you swap, move up to N more spaces." `extra` is N (0:
/// only the swap).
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

/// Tear: "After the attack: if enraged, gain 2 coins; if you defeated a hero, he spends 1 more
/// life." Before `TARGET_DEFEAT_LOG` the attack's target was the shared `victim_id` and "defeated"
/// meant that the attack was not blocked (`block_succeeded` equal to 0).
fn tear(play: &Play, stats: CardStats) -> Vec<Frame> {
    let defeat_log = play.game.rules_since(rules_version::TARGET_DEFEAT_LOG);
    let victim = if defeat_log {
        Key::TearVictim
    } else {
        Key::VictimId
    };
    let mut steps: Vec<Frame> = vec![
        AttackSequence {
            target_output_key: defeat_log.then_some(victim),
            ..AttackSequence::new(stats.primary_value, 1)
        }
        .into(),
    ];
    if is_enraged(play) {
        steps.extend(gain_coins(play, 2));
        steps.extend([
            if defeat_log {
                Step::CheckTargetDefeated {
                    target_key: victim,
                    output_key: Key::TargetDefeated,
                    by_actor: true,
                }
            } else {
                Step::CheckContextCondition {
                    input_key: Key::BlockSucceeded,
                    operator: Comparison::Eq,
                    threshold: 0,
                    output_key: Key::TargetDefeated,
                }
            }
            .into(),
            Step::CheckUnitType {
                unit: UnitRef::Key(victim),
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
                    victim_key: victim,
                    amount: 1,
                },
            ),
        ]);
    }
    then_enraged(play, steps)
}

/// `_get_active_effect_card_ids`: the played, active, face-up cards whose steps create
/// an effect (`CreateEffectStep`), except itself. Ursafar's own build the steps right here.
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

/// Angry Roar: "If enraged, do the primary action of one of your active cards with an active effect."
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

/// The two steps of retrieving a card from the discard, bound to the `gate` key (or with no key).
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

/// The choice of a card from the discard and its primary action, bound to the `gate` key.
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

/// Instinctive Reaction: "If enraged, choose one: do the primary action of a card from the discard
/// or retrieve a card from the discard." (No enrage step: green only consults.)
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

/// Evolutionary Response: "If enraged, choose one, or both". The order of "both" is left to the
/// player: retrieving before doing the action changes what is in the discard.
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
        // Does the action in 1, 3 and 4 (everything but only retrieving).
        condition(Comparison::Ne, 2, Key::DoPerform),
        // Retrieves before the action only in 4.
        condition(Comparison::Eq, 4, Key::ErRetrieveFirst),
        // Retrieves after the action in 2 and 3.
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

/// Ursafar's cards.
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
            // Passive: always enraged (`is_enraged`) and every resolved card counts as active
            // (`rules::card_is_active`). The action steps do not exist.
            "unbound_fury" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// Unbound Fury's `on_ultimate_unlocked` turns on `enraged_active_override` in all the hero's
    /// cards. In Rust this is a computation (`rules::card_is_active`), with no per-card state: the
    /// mark applies to every card of the hero, is never turned off and only counts with the card resolved.
    fn on_ultimate_unlocked(&self, id: &str, _game: &Game, _st: &mut State, _hero: u8) -> bool {
        id == "unbound_fury"
    }
}
