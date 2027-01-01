//! Min's effects. Reference: `goa2/scripts/min_effects.py`.
//!
//! Face-down mines (MINE_BLAST and MINE_DUD, which movement and pushes cross and
//! trigger), the Smoke Bomb token (LOS_BLOCKER and the swap defenses), the grenades (DELAYED_TRIGGER
//! that discards or defeats at the end of the turn), the red stances, the doubled item and the
//! ultimate Flurry of Blows (repeats the attack on another target).

use super::prelude::*;
use crate::data::{CardState, Tier};
use crate::domain::rules_version;
use crate::domain::state::CardId;
use crate::engine::steps::utility::can_repeat_action;

/// The labels of "Choose push distance" (`number_labels`).
const PUSH_LABELS: [(i64, &str); 4] = [(0, "No Push"), (1, "Push 1"), (2, "Push 2"), (3, "Push 3")];

/// The choices of Perfect Self (`number_labels`).
const PERFECT_SELF_LABELS: [(i64, &str); 3] = [
    (1, "Double item bonuses this round"),
    (2, "Convert a Tier II card to permanent item"),
    (3, "Both"),
];

/// `_mine_placement_steps`: chooses the tiles of all the mines (explosive ones, then the duds),
/// each different from the previous ones, and only then places them all.
fn mine_placement(
    stats: CardStats,
    blast: &[(Key, &'static str)],
    dud: &[(Key, &'static str)],
) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    let mut steps: Vec<Frame> = Vec::new();
    let mut tokens: Vec<(Key, TokenType)> = Vec::new();
    let mut prior: Vec<Key> = Vec::new();
    let all = blast
        .iter()
        .map(|&(k, p)| (k, p, TokenType::MineBlast))
        .chain(dud.iter().map(|&(k, p)| (k, p, TokenType::MineDud)));
    for (key, prompt, token) in all {
        let mut filters = vec![Filter::within(radius), Filter::empty()];
        if !prior.is_empty() {
            filters.push(Filter::ExcludeIdentity {
                exclude_self: false,
                exclude_keys: prior.clone(),
            });
        }
        steps.push(SelectStep::hex(prompt, key, filters).into());
        tokens.push((key, token));
        prior.push(key);
    }
    for (key, token) in tokens {
        steps.push(PlaceToken::new(token, key).into());
    }
    steps
}

/// `SelectStep(UNIT, push_target_id)` + distance choice + `PushUnitStep`: "push an adjacent
/// enemy up to 3 spaces", as the stances do after the attack.
fn push_adjacent_enemy(prompt: &'static str) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            prompt,
            Key::PushTargetId,
            vec![Filter::within(1), Filter::enemy()],
        )
        .into(),
        active_if(
            Key::PushTargetId,
            SelectStep::number("Choose push distance", Key::PushDistance, &PUSH_LABELS),
        ),
        active_if(
            Key::PushTargetId,
            Step::PushUnit {
                target_key: Key::PushTargetId,
                distance_key: Some(Key::PushDistance),
                distance: 1,
                collision_key: None,
                source_key: None,
                ignore_obstacles: false,
            },
        ),
    ]
}

/// Tiger and Dragon Stance: after the attack, may move up to `range` tiles to a tile next to the
/// target; then pushes an adjacent enemy.
fn stance_move_and_push(me: EntityId, stats: CardStats, range: i32) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        optional(SelectStep::hex(
            "Move to a space adjacent to the target (optional)",
            Key::MoveHex,
            vec![
                Filter::MovementPath {
                    range,
                    unit: UnitRef::Id(me),
                    pass_through: false,
                },
                Filter::AdjacencyToContext {
                    target_key: Key::DefenderId,
                },
            ],
        )),
        active_if(
            Key::MoveHex,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: Key::MoveHex,
                range,
                ..Default::default()
            },
        ),
    ];
    steps.extend(push_adjacent_enemy("Select an adjacent enemy to push"));
    steps
}

/// "Swap with a Smoke Bomb in the radius" (Viper and Cobra): optional choice and the swap.
fn swap_with_smoke_bomb(me: EntityId, stats: CardStats) -> Vec<Frame> {
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        optional(SelectStep::new(
            TargetType::UnitOrToken,
            "Select a Smoke Bomb to swap with (optional)",
            Key::SwapTokenId,
            vec![
                Filter::within(stats.radius.unwrap_or(0)),
                Filter::TokenType(Some(TokenType::SmokeBomb)),
            ],
        )),
        active_if(
            Key::SwapTokenId,
            optional(Step::SwapUnits {
                unit_a: UnitRef::Id(me),
                unit_b: UnitRef::Key(Key::SwapTokenId),
            }),
        ),
    ]
}

/// `_smoke_bomb_swap_defense_steps`: swaps with a Smoke Bomb in range and blocks the attack.
/// With no Smoke Bomb in range, the defense is invalid. Every conditional step applies only with
/// `has_smoke_bomb` (Python swaps the `active_if_key` of each one, including those of the Ruse).
fn smoke_bomb_swap_defense(play: &Play, stats: CardStats, allow_replacement: bool) -> Vec<Frame> {
    let me = play.me;
    if play.st.pos[me as usize].is_none() {
        return vec![
            Step::SetContextFlag {
                key: Key::DefenseInvalid,
                value: Val::Bool(true),
            }
            .into(),
        ];
    }
    let range = stats.range;
    let smoke_bomb = || Filter::TokenType(Some(TokenType::SmokeBomb));
    let mut steps: Vec<Frame> = vec![
        CountStep {
            target: TargetType::UnitOrToken,
            ..CountStep::units(
                vec![
                    smoke_bomb(),
                    Filter::Range(RangeFilter {
                        max: Some(range),
                        origin: UnitRef::Id(me),
                        ..Default::default()
                    }),
                ],
                Key::SmokeBombCount,
            )
        }
        .into(),
        Step::CheckContextCondition {
            input_key: Key::SmokeBombCount,
            operator: Comparison::Ge,
            threshold: 1,
            output_key: Key::HasSmokeBomb,
        }
        .into(),
        Step::CheckContextCondition {
            input_key: Key::SmokeBombCount,
            operator: Comparison::Lt,
            threshold: 1,
            output_key: Key::DefenseInvalid,
        }
        .into(),
    ];
    let mut conditional: Vec<Frame> = vec![
        SelectStep::new(
            TargetType::UnitOrToken,
            "Select a Smoke Bomb token to swap with",
            Key::SwapTokenId,
            vec![Filter::within(range), smoke_bomb()],
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(me),
            unit_b: UnitRef::Key(Key::SwapTokenId),
        }
        .into(),
        Step::SetContextFlag {
            key: Key::AutoBlock,
            value: Val::Bool(true),
        }
        .into(),
    ];
    if allow_replacement {
        conditional.extend([
            optional(SelectStep::hex(
                "Place the Smoke Bomb into a space in range (optional)",
                Key::SmokePlaceHex,
                vec![Filter::within(range), Filter::empty()],
            )),
            optional(PlaceToken {
                existing_token_key: Some(Key::SwapTokenId),
                ..PlaceToken::new(TokenType::SmokeBomb, Key::SmokePlaceHex)
            }),
        ]);
    }
    for mut step in conditional {
        step.base.active_if = Some(Key::HasSmokeBomb);
        steps.push(step);
    }
    steps
}

/// `_grenade_steps`: places the Grenade in the radius and, at the end of the turn, up to `max_targets` enemy
/// heroes next to it discard or are defeated; then it leaves.
fn grenade(play: &Play, stats: CardStats, max_targets: u8) -> Vec<Frame> {
    let prompt = if max_targets == 1 {
        "Select up to 1 enemy hero(es) adjacent to grenade ({}/{})"
    } else {
        "Select up to 2 enemy hero(es) adjacent to grenade ({}/{})"
    };
    let effect = ActiveEffect {
        is_active: true,
        finishing_steps: vec![
            SelectStep {
                auto_select_if_one: true,
                skip_self_filter: true,
                ..SelectStep::new(
                    TargetType::UnitOrToken,
                    "Select the Grenade token",
                    Key::GrenadeResolveId,
                    vec![Filter::TokenType(Some(TokenType::Grenade))],
                )
            }
            .into(),
            active_if(
                Key::GrenadeResolveId,
                optional(MultiSelect::units(
                    prompt,
                    Key::GrenadeVictims,
                    max_targets,
                    vec![
                        Filter::AdjacencyToContext {
                            target_key: Key::GrenadeResolveId,
                        },
                        Filter::enemy(),
                        Filter::UnitType(UnitKind::Hero),
                    ],
                )),
            ),
            ForEach::new(
                Key::GrenadeVictims,
                Key::CurrentVictim,
                vec![
                    Step::ForceDiscardOrDefeat {
                        victim_key: Key::CurrentVictim,
                        immunity_source: None,
                    }
                    .into(),
                ],
            )
            .into(),
            Step::RemoveToken {
                token: UnitRef::Key(Key::GrenadeResolveId),
            }
            .into(),
        ],
        ..ActiveEffect::new(
            EffectType::DelayedTrigger,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisTurn,
        )
    };
    vec![
        SelectStep::hex(
            "Place Grenade token",
            Key::GrenadeHex,
            vec![Filter::within(stats.radius.unwrap_or(0)), Filter::empty()],
        )
        .into(),
        PlaceToken::new(TokenType::Grenade, Key::GrenadeHex).into(),
        create_effect_step(play.card, effect),
    ]
}

/// `_double_items_steps`: "This round: double the bonuses of your items."
fn double_items(play: &Play) -> Frame {
    create_effect_step(play.card, double_items_effect())
}

fn double_items_effect() -> ActiveEffect {
    ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::DoubleItems,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::SelfOnly,
            },
            DurationType::ThisRound,
        )
    }
}

/// Perfect Self: with a level II card retired, chooses between doubling the items, converting one of
/// them into a permanent item, or both; without it, only doubles.
fn perfect_self(play: &Play) -> Vec<Frame> {
    let retired: Vec<CardId> = play.game.heroes[play.hero as usize]
        .deck
        .clone()
        .filter(|&c| {
            play.game.cards[c as usize].tier == Tier::Ii
                && play.st.cards[c as usize].state == CardState::Retired
        })
        .collect();
    if retired.is_empty() {
        return vec![double_items(play)];
    }
    vec![
        SelectStep::number(
            "Choose one, or both",
            Key::PerfectSelfChoice,
            &PERFECT_SELF_LABELS,
        )
        .into(),
        Step::CheckContextCondition {
            input_key: Key::PerfectSelfChoice,
            operator: Comparison::Ne,
            threshold: 2,
            output_key: Key::DoDoubleItems,
        }
        .into(),
        active_if(Key::DoDoubleItems, double_items(play)),
        Step::CheckContextCondition {
            input_key: Key::PerfectSelfChoice,
            operator: Comparison::Ge,
            threshold: 2,
            output_key: Key::DoConvertCard,
        }
        .into(),
        active_if(
            Key::DoConvertCard,
            optional(SelectStep {
                filters: vec![Filter::CardIn(retired.into())],
                ..SelectStep::card(
                    "Select a Tier II card to convert to permanent item",
                    Key::ConvertCardId,
                    CardContainer::Deck,
                )
            }),
        ),
        active_if(
            Key::ConvertCardId,
            Step::ConvertCardToItem {
                card_key: Key::ConvertCardId,
                hero: play.hero,
            },
        ),
    ]
}

/// The card that just attacked, wherever it is: the turn's, the one in play or the discard.
fn attack_source_card(play: &Play, card: CardId) -> bool {
    let h = &play.st.heroes[play.hero as usize];
    h.current == Some(card) || h.played.contains(&Some(card)) || h.discard.contains(&card)
}

/// Flurry of Blows: "After an attack, may repeat the attack once on another target." Redoes the
/// steps of the card that attacked, with the previous target out of the choice.
fn flurry(play: &Play) -> Vec<Frame> {
    let ctx = &play.st.ctx;
    // The repeated attack does not trigger Flurry again.
    if ctx.truthy(Key::IsFlurryRepeat) {
        return Vec::new();
    }
    let (Some(Val::Card(_)), Some(Val::Card(card))) =
        (ctx.some(Key::AttackEffectId), ctx.some(Key::AttackCardId))
    else {
        return Vec::new();
    };
    let card = *card;
    if !attack_source_card(play, card) || play.game.effect(card).is_none() {
        return Vec::new();
    }
    let mut new_steps = crate::effects::get_steps(play.game, play.st, play.hero, card);
    let last_target = ctx
        .entity(Key::DefenderId)
        .or_else(|| ctx.entity(Key::VictimId));
    if last_target.is_some() {
        for f in &mut new_steps {
            if let Step::AttackSequence(a) = &mut f.step {
                a.target_filters.push(Filter::ExcludeIdentity {
                    exclude_self: false,
                    exclude_keys: vec![Key::LastFlurryTarget],
                });
                // `step.is_mandatory = True`.
                f.base.optional = false;
            }
        }
    }
    let flag = |key: Key, value: Val| -> Frame { Step::SetContextFlag { key, value }.into() };
    let mut steps = vec![
        Step::CheckLanePush.into(),
        flag(
            Key::LastFlurryTarget,
            last_target.map_or(Val::None, Val::Entity),
        ),
        flag(Key::IsFlurryRepeat, Val::Bool(true)),
        flag(Key::VictimId, Val::None),
        flag(Key::DefenderId, Val::None),
    ];
    steps.extend(new_steps);
    steps.push(flag(Key::IsFlurryRepeat, Val::None));
    steps
}

/// Min's cards.
#[derive(Debug)]
pub struct Min;

impl HeroEffects for Min {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "trip_mine" => mine_placement(
                stats,
                &[(Key::BlastHex0, "Select hex for blast mine")],
                &[(Key::DudHex0, "Select hex for dud mine")],
            ),
            "cluster_mine" => mine_placement(
                stats,
                &[(Key::BlastHex0, "Select hex for blast mine")],
                &[
                    (Key::DudHex0, "Select hex for dud mine 1/2"),
                    (Key::DudHex1, "Select hex for dud mine 2/2"),
                ],
            ),
            "minefield" => mine_placement(
                stats,
                &[
                    (Key::BlastHex0, "Select hex for blast mine 1/2"),
                    (Key::BlastHex1, "Select hex for blast mine 2/2"),
                ],
                &[(Key::DudHex0, "Select hex for dud mine")],
            ),
            "smoke_bomb" => {
                let aura = ActiveEffect::new(
                    EffectType::LosBlocker,
                    EffectScope {
                        shape: Shape::Point,
                        range: 0,
                        origin: None,
                        affects: AffectsFilter::AllUnits,
                    },
                    DurationType::Passive,
                );
                vec![
                    SelectStep::hex(
                        "Place Smoke Bomb token",
                        Key::SmokeBombHex,
                        vec![Filter::within(stats.radius.unwrap_or(0)), Filter::empty()],
                    )
                    .into(),
                    PlaceToken {
                        output_key: Some(Key::SmokeBombTokenId),
                        ..PlaceToken::new(TokenType::SmokeBomb, Key::SmokeBombHex)
                    }
                    .into(),
                    crate::engine::active::create_token_effect_step(Key::SmokeBombTokenId, aura),
                ]
            }
            "crane_stance" => {
                let mut steps: Vec<Frame> =
                    vec![AttackSequence::new(stats.primary_value, 1).into()];
                steps.extend(push_adjacent_enemy(
                    "Select an adjacent enemy to push (optional)",
                ));
                steps
            }
            "tiger_stance" => stance_move_and_push(me, stats, 1),
            "dragon_stance" => stance_move_and_push(me, stats, 2),
            "viper_stance" => swap_with_smoke_bomb(me, stats),
            "cobra_stance" => {
                let mut steps = swap_with_smoke_bomb(me, stats);
                let radius = stats.radius.unwrap_or(0);
                steps.extend([
                    active_if(
                        Key::SwapTokenId,
                        optional(SelectStep::hex(
                            "Place the Smoke Bomb into a space in radius (optional)",
                            Key::SmokePlaceHex,
                            vec![Filter::within(radius), Filter::empty()],
                        )),
                    ),
                    active_if(
                        Key::SmokePlaceHex,
                        optional(PlaceToken {
                            existing_token_key: Some(Key::SwapTokenId),
                            ..PlaceToken::new(TokenType::SmokeBomb, Key::SmokePlaceHex)
                        }),
                    ),
                ]);
                steps
            }
            "fast_as_lightning" => vec![
                AttackSequence {
                    is_ranged: play.game.cards[play.card as usize].is_ranged,
                    ..AttackSequence::new(stats.primary_value, stats.range)
                }
                .into(),
                Step::ApplyAfterAttackCardText { hero: play.hero }.into(),
            ],
            // The defenses only play as defense.
            "poof" | "vanish" | "ruse" => Vec::new(),
            "death_grenade" => grenade(play, stats, 1),
            "holy_death_grenade" => grenade(play, stats, 2),
            "inner_strength" => vec![double_items(play)],
            "perfect_self" => perfect_self(play),
            // The ultimate is passive.
            "flurry_of_blows" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    fn defense_steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        match id {
            "poof" | "vanish" => Some(smoke_bomb_swap_defense(play, stats, false)),
            "ruse" => Some(smoke_bomb_swap_defense(play, stats, true)),
            _ => None,
        }
    }

    fn should_offer_passive(&self, id: &str, play: &Play, _trigger: Trigger) -> Option<bool> {
        (id == "flurry_of_blows").then(|| {
            // Before `SHARED_ACTION_LIFECYCLE` the passive is always offered.
            !play
                .game
                .rules_since(rules_version::SHARED_ACTION_LIFECYCLE)
                || can_repeat_action(play.game, play.st, play.me)
        })
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "flurry_of_blows" {
            return None;
        }
        if trigger != Trigger::AfterAttack {
            return Some(Vec::new());
        }
        Some(flurry(play))
    }
}
