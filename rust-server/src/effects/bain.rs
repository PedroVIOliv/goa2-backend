//! Bain's effects. Reference: `goa2/scripts/bain_effects.py`.

use super::prelude::*;
use crate::domain::rules_version;
use crate::domain::state::MarkerType;
use crate::engine::steps::selection::{GuessCardColor, RevealAndResolveGuess};

/// `_bounty_marker_in_play`: some hero in play has the Bounty.
fn bounty_in_play(play: &Play) -> bool {
    play.st.markers[MarkerType::Bounty as usize].is_some()
}

/// `SetContextFlagStep(key=k, value=True)`.
fn flag(key: Key) -> Frame {
    Step::SetContextFlag {
        key,
        value: Val::Bool(true),
    }
    .into()
}

/// `CheckContextConditionStep(input_key=input, operator="==", threshold=n, output_key=output)`.
fn equals(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// A ranged attack (`is_ranged=True`) on the target of the default key.
fn ranged_attack(damage: i32, range: i32, filters: Vec<Filter>) -> AttackSequence {
    AttackSequence {
        is_ranged: true,
        target_filters: filters,
        ..AttackSequence::new(damage, range)
    }
}

/// `HasMarkerFilter(BOUNTY)` on a hero: the target of the crossbow attack that hunts the bounty.
fn bounty_hero() -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::HasMarker(MarkerType::Bounty),
    ]
}

/// Light Crossbow, Heavy Crossbow and Arbalest: "target in range, in a straight line, with no units or
/// terrain in between".
fn crossbow(me: EntityId, stats: CardStats) -> Vec<Frame> {
    vec![
        ranged_attack(
            stats.primary_value,
            stats.range,
            vec![
                Filter::InStraightLine { origin: Some(me) },
                Filter::ClearLineOfSight {
                    blocked_by_units: true,
                    blocked_by_terrain: true,
                    blocked_by_obstacles: false,
                    origin: UnitRef::Id(me),
                },
            ],
        )
        .into(),
    ]
}

/// Vantage Point and High Ground: ignores obstacles; with a Bounty in play, moves more.
fn ignore_obstacles(play: &Play, stats: CardStats, bounty_bonus: i32) -> Vec<Frame> {
    let value = stats.primary_value
        + if bounty_in_play(play) {
            bounty_bonus
        } else {
            0
        };
    vec![
        MoveSequence {
            pass_through: true,
            ..MoveSequence::new(play.hero, value, Key::TargetHex)
        }
        .into(),
    ]
}

/// Hunter-Seeker: two attacks on different targets, in the order the player chooses: the hero with the
/// Bounty in range and the unit next to him.
fn hunter_seeker(stats: CardStats) -> Vec<Frame> {
    let damage = stats.primary_value;
    let other = |key: Key| Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![key],
    };
    vec![
        SelectStep::number(
            "Choose which attack first",
            Key::HsChoice,
            &[
                (1, "Target Hero with Bounty First"),
                (2, "Target Adjacent Unit First"),
            ],
        )
        .into(),
        equals(Key::HsChoice, 1, Key::ChoseBountyFirst),
        equals(Key::HsChoice, 2, Key::ChoseAdjacentFirst),
        // Path A: the hero with the Bounty first.
        active_if(
            Key::ChoseBountyFirst,
            ranged_attack(damage, stats.range, bounty_hero()),
        ),
        active_if(
            Key::ChoseBountyFirst,
            optional(SelectStep::unit(
                "Optionally target an adjacent unit (different target)",
                Key::HsSecondVictim,
                vec![Filter::within(1), Filter::enemy(), other(Key::VictimId)],
            )),
        ),
        active_if(
            Key::HsSecondVictim,
            AttackSequence {
                target_id_key: Some(Key::HsSecondVictim),
                ..ranged_attack(damage, 1, Vec::new())
            },
        ),
        // Path B: the unit next to him first.
        active_if(
            Key::ChoseAdjacentFirst,
            ranged_attack(damage, 1, Vec::new()),
        ),
        active_if(
            Key::ChoseAdjacentFirst,
            optional(SelectStep::unit(
                "Optionally target a hero with Bounty marker in range (different target)",
                Key::HsAdjacentFirstSecondVictim,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(stats.range),
                    Filter::HasMarker(MarkerType::Bounty),
                    other(Key::VictimId),
                ],
            )),
        ),
        active_if(
            Key::HsAdjacentFirstSecondVictim,
            AttackSequence {
                target_id_key: Some(Key::HsAdjacentFirstSecondVictim),
                ..ranged_attack(damage, stats.range, Vec::new())
            },
        ),
    ]
}

/// `_build_retrieve_steps`: a hero in the radius can retrieve a card from the discard and, if someone
/// retrieved, the actor can too.
fn retrieve_steps(stats: CardStats) -> Vec<Frame> {
    let discard = |hero: Option<Key>, prompt: &'static str, output: Key| SelectStep {
        context_hero: hero.map(HeroRef::Key),
        override_player: hero.map(HeroRef::Key),
        ..SelectStep::card(prompt, output, CardContainer::Discard)
    };
    vec![
        optional(SelectStep::unit(
            "You may have a hero in radius retrieve a discarded card",
            Key::RetrieveTarget,
            vec![
                Filter::range(None, stats.radius),
                Filter::UnitType(UnitKind::Hero),
                Filter::cards_in(CardContainer::Discard, Some(1), None),
            ],
        )),
        active_if(
            Key::RetrieveTarget,
            discard(
                Some(Key::RetrieveTarget),
                "Select a discarded card to retrieve",
                Key::TargetRetrieveCard,
            ),
        ),
        active_if(
            Key::RetrieveTarget,
            Step::RetrieveCard {
                card_key: Key::TargetRetrieveCard,
                hero_key: Some(Key::RetrieveTarget),
            },
        ),
        active_if(
            Key::RetrieveTarget,
            optional(discard(
                None,
                "You may also retrieve a discarded card",
                Key::ActorRetrieveCard,
            )),
        ),
        active_if(
            Key::ActorRetrieveCard,
            Step::RetrieveCard {
                card_key: Key::ActorRetrieveCard,
                hero_key: None,
            },
        ),
    ]
}

/// The keys of one round of the guess: the first uses the plain names, the repeat the `r_` prefix.
#[derive(Copy, Clone)]
struct GuessKeys {
    actor: Key,
    victim: Key,
    chosen: Key,
    color: Key,
    correct: Key,
    wrong: Key,
}

const FIRST_GUESS: GuessKeys = GuessKeys {
    actor: Key::GuessActor,
    victim: Key::GuessVictim,
    chosen: Key::ChosenCard,
    color: Key::GuessedColor,
    correct: Key::GuessCorrect,
    wrong: Key::GuessWrong,
};

const REPEAT_GUESS: GuessKeys = GuessKeys {
    actor: Key::RGuessActor,
    victim: Key::RGuessVictim,
    chosen: Key::RChosenCard,
    color: Key::RGuessedColor,
    correct: Key::RGuessCorrect,
    wrong: Key::RGuessWrong,
};

/// `_build_guess_steps`: an enemy hero in the radius with two or more cards in hand chooses one;
/// the actor guesses the color; the card is revealed; if right, it is discarded; if wrong, the actor gets
/// `consolation` coins (0: the coin step is left out). `gate` closes the steps that have no
/// condition of their own (the repeat only runs if chosen) and `me` is the actor.
fn guess_steps(
    me: EntityId,
    stats: CardStats,
    consolation: u8,
    (keys, gate): (GuessKeys, Option<Key>),
) -> Vec<Frame> {
    let GuessKeys {
        actor,
        victim,
        chosen,
        color,
        correct,
        wrong,
    } = keys;
    let gated = |f: Frame| match gate {
        Some(key) => active_if(key, f),
        None => f,
    };
    let attempt = if gate.is_some() { 2 } else { 1 };
    let mut steps = vec![
        gated(
            Step::SetContextFlag {
                key: actor,
                value: Val::Entity(me),
            }
            .into(),
        ),
        gated(
            SelectStep::unit(
                "Select an enemy hero with two or more cards in hand",
                victim,
                vec![
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Hero),
                    Filter::range(None, stats.radius),
                    Filter::cards_in(CardContainer::Hand, Some(2), None),
                ],
            )
            .into(),
        ),
        gated(
            SelectStep {
                context_hero: Some(HeroRef::Key(victim)),
                override_player: Some(HeroRef::Key(victim)),
                ..SelectStep::card("Choose one of your cards", chosen, CardContainer::Hand)
            }
            .into(),
        ),
        gated(
            Step::GuessCardColor(GuessCardColor {
                output_key: color,
                victim_key: Some(victim),
                card_key: Some(chosen),
                attempt,
                announced: false,
            })
            .into(),
        ),
        gated(
            Step::RevealAndResolveGuess(RevealAndResolveGuess {
                card_key: chosen,
                guess_key: color,
                victim_key: victim,
                correct_key: correct,
                wrong_key: wrong,
                attempt,
            })
            .into(),
        ),
        active_if(
            correct,
            Step::DiscardCard {
                card: CardRef::Key(chosen),
                hero: HeroRef::Key(victim),
            },
        ),
    ];
    if consolation > 0 {
        steps.push(active_if(
            wrong,
            Step::GainCoins {
                hero_key: actor,
                amount: consolation,
            },
        ));
    }
    steps
}

/// We're Not Done Yet!: if wrong, chooses between repeating the guess and gaining 2 coins (only the coins, if
/// nothing lets you repeat; before `SHARED_ACTION_LIFECYCLE` the choice is always offered).
fn were_not_done_yet(play: &Play, stats: CardStats) -> Vec<Frame> {
    let me = play.me;
    let mut steps = guess_steps(me, stats, 0, (FIRST_GUESS, None));
    let choice_gate = if play
        .game
        .rules_since(rules_version::SHARED_ACTION_LIFECYCLE)
    {
        steps.extend([
            Step::ValidateRepeat {
                and_with_key: Some(Key::GuessWrong),
                output_key: Key::WndyCanRepeat,
            }
            .into(),
            active_if(
                Key::GuessWrong,
                Step::CheckContextCondition {
                    input_key: Key::WndyCanRepeat,
                    operator: Comparison::Eq,
                    threshold: 0,
                    output_key: Key::WndyCoinsOnly,
                },
            ),
            active_if(
                Key::WndyCoinsOnly,
                Step::GainCoins {
                    hero_key: Key::GuessActor,
                    amount: 2,
                },
            ),
        ]);
        Key::WndyCanRepeat
    } else {
        Key::GuessWrong
    };
    steps.extend([
        active_if(
            choice_gate,
            SelectStep::number(
                "Choose consolation",
                Key::WndyChoice,
                &[(1, "Repeat the Guess"), (2, "Gain 2 Coins")],
            ),
        ),
        equals(Key::WndyChoice, 1, Key::ChoseRepeat),
        equals(Key::WndyChoice, 2, Key::ChoseCoins),
        active_if(
            Key::ChoseCoins,
            Step::GainCoins {
                hero_key: Key::GuessActor,
                amount: 2,
            },
        ),
    ]);
    steps.extend(guess_steps(
        me,
        stats,
        2,
        (REPEAT_GUESS, Some(Key::ChoseRepeat)),
    ));
    steps
}

/// The hand crossbow and the hunter: the attack at the choice of the hero with the Bounty or of the unit next to him.
fn hand_crossbow(stats: CardStats) -> Vec<Frame> {
    let damage = stats.primary_value;
    vec![
        SelectStep::number(
            "Choose attack target",
            Key::HcChoice,
            &[
                (1, "Target Hero with Bounty in Range"),
                (2, "Target Adjacent Unit"),
            ],
        )
        .into(),
        equals(Key::HcChoice, 1, Key::ChoseBounty),
        equals(Key::HcChoice, 2, Key::ChoseAdjacent),
        active_if(
            Key::ChoseBounty,
            ranged_attack(damage, stats.range, bounty_hero()),
        ),
        active_if(Key::ChoseAdjacent, ranged_attack(damage, 1, Vec::new())),
    ]
}

/// Get Over Here!: pulls a unit or token in a straight line, with no obstacles in between, until it is next to you.
fn get_over_here(me: EntityId, stats: CardStats) -> Vec<Frame> {
    vec![
        Step::SetContextFlag {
            key: Key::GohActor,
            value: Val::Entity(me),
        }
        .into(),
        SelectStep::new(
            TargetType::UnitOrToken,
            "Target a unit or a token in range and in a straight line with no obstacles between you",
            Key::GohTarget,
            vec![
                Filter::ExcludeIdentity {
                    exclude_self: true,
                    exclude_keys: Vec::new(),
                },
                Filter::within(stats.range),
                Filter::InStraightLine { origin: Some(me) },
                Filter::ClearLineOfSight {
                    blocked_by_units: false,
                    blocked_by_terrain: false,
                    blocked_by_obstacles: true,
                    origin: UnitRef::Id(me),
                },
            ],
        )
        .into(),
        Step::ComputeHex {
            origin_key: Some(Key::GohTarget),
            target_key: Key::GohActor,
            scale: -1,
            output_key: Key::GohDest,
        }
        .into(),
        MoveUnit {
            unit: UnitRef::Key(Key::GohTarget),
            destination_key: Key::GohDest,
            range: stats.range,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
    ]
}

/// Bain's defenses: with no Bounty in play, the defense is worth nothing; with it, it blocks, and `extra` runs.
fn bounty_defense(play: &Play, extra: Vec<Frame>) -> Vec<Frame> {
    if !bounty_in_play(play) {
        return vec![flag(Key::DefenseInvalid)];
    }
    let mut steps = vec![flag(Key::AutoBlock)];
    steps.extend(extra);
    steps
}

/// Bain's cards.
#[derive(Debug)]
pub struct Bain;

impl HeroEffects for Bain {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "light_crossbow" | "heavy_crossbow" | "arbalest" => crossbow(me, stats),
            // The defenses are only worth as defense; the ultimate is passive.
            "perfect_getaway" | "close_call" | "narrow_escape" | "a_complicated_profession" => {
                Vec::new()
            }
            "vantage_point" => ignore_obstacles(play, stats, 1),
            "high_ground" => ignore_obstacles(play, stats, 2),
            "dead_or_alive" => vec![
                AttackSequence::new(stats.primary_value, 1).into(),
                optional(SelectStep::unit(
                    "You may give an enemy hero in radius the Bounty marker",
                    Key::BountyTarget,
                    vec![
                        Filter::enemy(),
                        Filter::UnitType(UnitKind::Hero),
                        Filter::range(None, stats.radius),
                    ],
                )),
                Step::PlaceMarker {
                    marker: MarkerType::Bounty,
                    target: UnitRef::Key(Key::BountyTarget),
                    value: 0,
                }
                .into(),
            ],
            "hand_crossbow" => hand_crossbow(stats),
            "hunter_seeker" => hunter_seeker(stats),
            "drinking_buddies" => retrieve_steps(stats),
            "another_one" => {
                // Before `SHARED_ACTION_LIFECYCLE` the end-of-turn retrieve is the plain list, not a repeat.
                let finishing_steps = if play
                    .game
                    .rules_since(rules_version::SHARED_ACTION_LIFECYCLE)
                {
                    vec![
                        MayRepeat {
                            ask: false,
                            ..MayRepeat::once(retrieve_steps(stats))
                        }
                        .into(),
                    ]
                } else {
                    retrieve_steps(stats)
                };
                let effect = ActiveEffect {
                    is_active: true,
                    finishing_steps,
                    ..ActiveEffect::new(
                        EffectType::DelayedTrigger,
                        EffectScope {
                            shape: Shape::Point,
                            range: 0,
                            origin: None,
                            affects: AffectsFilter::AllUnits,
                        },
                        DurationType::ThisTurn,
                    )
                };
                let mut steps = retrieve_steps(stats);
                steps.push(create_effect_step(play.card, effect));
                steps
            }
            "a_game_of_chance" => guess_steps(me, stats, 1, (FIRST_GUESS, None)),
            "dead_mans_hand" => guess_steps(me, stats, 2, (FIRST_GUESS, None)),
            "were_not_done_yet" => were_not_done_yet(play, stats),
            "get_over_here" => get_over_here(me, stats),
            _ => return None,
        };
        Some(steps)
    }

    /// Perfect Getaway blocks; Close Call blocks and passes the Bounty to the defender; Narrow Escape
    /// blocks and returns the Bounty to the supply.
    fn defense_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        let extra = match id {
            "perfect_getaway" => Vec::new(),
            "close_call" => vec![
                Step::PlaceMarker {
                    marker: MarkerType::Bounty,
                    target: UnitRef::Id(play.me),
                    value: 0,
                }
                .into(),
            ],
            "narrow_escape" => vec![
                Step::RemoveMarker {
                    marker: MarkerType::Bounty,
                }
                .into(),
            ],
            _ => return None,
        };
        Some(bounty_defense(play, extra))
    }

    /// A Complicated Profession: after giving the Bounty to a hero, he discards a card.
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "a_complicated_profession" {
            return None;
        }
        let victim_is_hero = play
            .st
            .ctx
            .entity(Key::MarkerTargetId)
            .and_then(|e| play.st.hero_of(e))
            .is_some();
        if trigger != Trigger::AfterPlaceMarker || !victim_is_hero {
            return Some(Vec::new());
        }
        Some(vec![
            Step::ForceDiscard {
                victim_key: Key::MarkerTargetId,
                immunity_source: None,
            }
            .into(),
        ])
    }
}
