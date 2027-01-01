//! Garrus's effects. Reference: `goa2/scripts/garrus_effects.py`.
//!
//! Charges, pulling allies and pushing enemies with repeats, retrieving cards with enemy heroes
//! in the radius, pila that force a discard and the ultimate, which redoes the primary action of each
//! resolved discarded card (nested action, `PerformPrimaryAction`).

use super::prelude::*;

fn condition(input_key: Key, operator: Comparison, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator,
        threshold,
        output_key,
    }
    .into()
}

/// "Move up to N spaces": the (optional) tile and the movement.
fn self_move(
    me: EntityId,
    distance: i32,
    prompt: Prompt,
    key: Key,
    anchor: Option<Filter>,
) -> [Frame; 2] {
    let mut filters = vec![
        Filter::within(distance),
        Filter::MovementPath {
            range: distance,
            unit: UnitRef::Actor,
            pass_through: false,
        },
        Filter::empty(),
    ];
    if let Some(anchor) = anchor {
        filters.insert(2, anchor);
    }
    [
        optional(SelectStep::hex(prompt, key, filters)),
        active_if(
            key,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: key,
                range: distance,
                ..Default::default()
            },
        ),
    ]
}

/// `_ChargeAttackEffect` (Trace, Chase, Hunt Down): "Choose one: with a card in the discard, move up to
/// N and attack an adjacent hero; or attack an adjacent unit."
fn charge(me: EntityId, distance: i32, stats: CardStats) -> Vec<Frame> {
    let label = match distance {
        1 => "Charge: move up to 1, attack adjacent hero",
        2 => "Charge: move up to 2, attack adjacent hero",
        _ => "Charge: move up to 3, attack adjacent hero",
    };
    let [select_move, do_move] = self_move(
        me,
        distance,
        Prompt::with("Move up to {} spaces", &[V::Int(distance)]),
        Key::ChargeMoveDest,
        None,
    );
    vec![
        SelectStep::number(
            "Choose one",
            Key::ChargeChoice,
            &[(1, label), (2, "Attack a unit adjacent to you")],
        )
        .into(),
        condition(Key::ChargeChoice, Comparison::Eq, 1, Key::ChoseCharge),
        condition(Key::ChargeChoice, Comparison::Eq, 2, Key::ChoseStandard),
        active_if(
            Key::ChoseCharge,
            Step::CountCards {
                hero: UnitRef::Id(me),
                card_container: CardContainer::Discard,
                output_key: Key::ChargeDiscardCount,
            },
        ),
        active_if(
            Key::ChoseCharge,
            condition(
                Key::ChargeDiscardCount,
                Comparison::Ge,
                1,
                Key::ChargeHasDiscard,
            ),
        ),
        active_if(Key::ChargeHasDiscard, select_move),
        do_move,
        active_if(
            Key::ChoseCharge,
            AttackSequence {
                target_filters: vec![Filter::UnitType(UnitKind::Hero)],
                ..AttackSequence::new(stats.primary_value, 1)
            },
        ),
        active_if(
            Key::ChoseStandard,
            AttackSequence::new(stats.primary_value, 1),
        ),
    ]
}

/// `_DashPushEffect` (Blunt Force, Send Flying): adjacent attack; then may move up to N to
/// the side of an enemy hero and push him 3 tiles, ignoring obstacles.
fn dash_push(me: EntityId, distance: i32, stats: CardStats) -> Vec<Frame> {
    let [select_move, do_move] = self_move(
        me,
        distance,
        Prompt::with(
            "Move up to {} to a space adjacent to an enemy hero",
            &[V::Int(distance)],
        ),
        Key::DashDest,
        Some(Filter::Adjacency(&[Tag::Enemy, Tag::Hero])),
    );
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        select_move,
        do_move,
        active_if(
            Key::DashDest,
            SelectStep::unit(
                "Select an adjacent enemy hero to push 3 spaces",
                Key::DashPushTarget,
                vec![
                    Filter::within(1),
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Hero),
                ],
            ),
        ),
        active_if(
            Key::DashPushTarget,
            Step::PushUnit {
                target_key: Key::DashPushTarget,
                distance_key: None,
                distance: 3,
                collision_key: None,
                source_key: None,
                ignore_obstacles: true,
            },
        ),
    ]
}

/// A unit in range moves 1 tile closer (`Lt`) or farther (`Gt`) from Garrus.
fn shove_template(
    (select_prompt, dest_prompt): (&'static str, &'static str),
    team: Filter,
    operator: Comparison,
    (unit_key, dest_key): (Key, Key),
    range: i32,
) -> Vec<Frame> {
    vec![
        SelectStep::unit(select_prompt, unit_key, vec![Filter::within(range), team]).into(),
        SelectStep::hex(
            dest_prompt,
            dest_key,
            vec![
                Filter::AdjacencyToContext {
                    target_key: unit_key,
                },
                Filter::RelativeDistance {
                    reference_key: unit_key,
                    origin: UnitRef::Actor,
                    operator,
                },
                Filter::empty(),
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Key(unit_key),
            destination_key: dest_key,
            range: 1,
            ..Default::default()
        }
        .into(),
    ]
}

/// `_PullFriendlyEffect` (Form Up, Testudo) and `_PushEnemyEffect` (Menace, Threaten, Terrify),
/// with up to `repeats` repeats.
fn shove(pull: bool, repeats: u8, stats: CardStats) -> Vec<Frame> {
    let template = if pull {
        shove_template(
            (
                "Select a friendly unit in range to pull closer",
                "Select a space 1 closer to you",
            ),
            Filter::friendly(),
            Comparison::Lt,
            (Key::PullTarget, Key::PullDest),
            stats.range,
        )
    } else {
        shove_template(
            (
                "Select an enemy unit in range to push farther",
                "Select a space 1 farther from you",
            ),
            Filter::enemy(),
            Comparison::Gt,
            (Key::PushTarget, Key::PushDest),
            stats.range,
        )
    };
    let mut steps = template.clone();
    if repeats > 0 {
        let prompt = if pull {
            "Pull another friendly unit? ({}/{} done)"
        } else {
            "Push another enemy? ({}/{} done)"
        };
        steps.push(
            MayRepeat {
                prompt,
                ..MayRepeat::times(repeats, template)
            }
            .into(),
        );
    }
    steps
}

/// `_ConditionalRetrieveEffect` (Hold Ground, Make a Stand, Battle Ready): with 2 or more enemy
/// heroes in the radius, may retrieve 1 (or 2) discarded cards.
fn conditional_retrieve(max_retrieves: usize, stats: CardStats) -> Vec<Frame> {
    let mut steps = vec![
        CountStep::units(
            vec![
                Filter::within(stats.radius.unwrap_or(0)),
                Filter::enemy(),
                Filter::UnitType(UnitKind::Hero),
            ],
            Key::EnemyHeroCount,
        )
        .into(),
        condition(Key::EnemyHeroCount, Comparison::Ge, 2, Key::CanRetrieve),
    ];
    for (i, key) in [Key::RetrieveCard0, Key::RetrieveCard1]
        .into_iter()
        .take(max_retrieves)
        .enumerate()
    {
        steps.push(active_if(
            Key::CanRetrieve,
            optional(SelectStep::card(
                Prompt::with(
                    "Select a discarded card to retrieve ({})",
                    &[V::Int(i as i32 + 1)],
                ),
                key,
                CardContainer::Discard,
            )),
        ));
        steps.push(active_if(
            key,
            Step::RetrieveCard {
                card_key: key,
                hero_key: None,
            },
        ));
    }
    steps
}

/// Light Pilum and Heavy Pilum: an enemy hero in range discards (or, with the heavy one, discards or
/// is defeated); then Garrus may move.
fn pilum(me: EntityId, heavy: bool, stats: CardStats) -> Vec<Frame> {
    let (discard, distance, prompt) = if heavy {
        (
            Step::ForceDiscardOrDefeat {
                victim_key: Key::PilumVictim,
                immunity_source: None,
            },
            2,
            "Move up to 2 spaces",
        )
    } else {
        (
            Step::ForceDiscard {
                victim_key: Key::PilumVictim,
                immunity_source: None,
            },
            1,
            "Move 1 space",
        )
    };
    let [select_move, do_move] = self_move(me, distance, prompt.into(), Key::PilumMoveDest, None);
    vec![
        optional(SelectStep::unit(
            "Select an enemy hero in range",
            Key::PilumVictim,
            vec![
                Filter::within(stats.range),
                Filter::enemy(),
                Filter::UnitType(UnitKind::Hero),
            ],
        )),
        discard.into(),
        select_move,
        do_move,
    ]
}

#[derive(Debug)]
pub struct Garrus;

impl HeroEffects for Garrus {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "trace" => charge(me, 1, stats),
            "chase" => charge(me, 2, stats),
            "hunt_down" => charge(me, 3, stats),
            "blunt_force" => dash_push(me, 1, stats),
            "send_flying" => dash_push(me, 2, stats),
            "form_up" => shove(true, 1, stats),
            "testudo" => shove(true, 2, stats),
            "menace" => shove(false, 0, stats),
            "threaten" => shove(false, 1, stats),
            "terrify" => shove(false, 2, stats),
            "hold_ground" | "make_a_stand" => conditional_retrieve(1, stats),
            "battle_ready" => conditional_retrieve(2, stats),
            "light_pilum" => pilum(me, false, stats),
            "heavy_pilum" => pilum(me, true, stats),
            "angry_strike" => vec![
                Step::CountCards {
                    hero: UnitRef::Id(me),
                    card_container: CardContainer::Discard,
                    output_key: Key::AngryDiscardCount,
                }
                .into(),
                AttackSequence {
                    damage_bonus_key: Some(Key::AngryDiscardCount),
                    ..AttackSequence::new(stats.primary_value, 1)
                }
                .into(),
            ],
            "chilling_howl" => {
                let scope = EffectScope {
                    shape: Shape::Radius,
                    range: stats.radius.unwrap_or(0),
                    origin: Some(me),
                    affects: AffectsFilter::EnemyHeroes,
                };
                let effect = ActiveEffect {
                    max_value: Some(2),
                    limit_actions_only: true,
                    restrictions: [Action::FastTravel].into(),
                    ..ActiveEffect::new(EffectType::MovementZone, scope, DurationType::ThisRound)
                };
                vec![
                    optional(SelectStep::card(
                        "Optionally discard one of your resolved cards",
                        Key::HowlDiscardCard,
                        CardContainer::Played,
                    )),
                    active_if(
                        Key::HowlDiscardCard,
                        Step::DiscardCard {
                            card: CardRef::Key(Key::HowlDiscardCard),
                            hero: HeroRef::Id(play.hero),
                        },
                    ),
                    create_effect_step(play.card, effect),
                ]
            }
            // The ultimate has no steps: it is the passive.
            "battle_fury" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// Battle Fury: only a resolved card of Garrus himself, already in the discard, with a primary action that
    /// he can do now.
    fn should_offer_passive(&self, id: &str, play: &Play, _trigger: Trigger) -> Option<bool> {
        if id != "battle_fury" {
            return None;
        }
        let (game, st) = (play.game, play.st);
        let ctx = &st.ctx;
        let ok = ctx.some(Key::DiscardSource) == Some(&Val::Str("PLAYED"))
            && ctx.entity(Key::DiscardedCardOwnerId) == Some(play.me)
            && match ctx.some(Key::DiscardedCardId) {
                Some(&Val::Card(c)) => {
                    st.heroes[play.hero as usize].discard.contains(&c)
                        && crate::engine::rules::current_primary(game, st, c).is_some_and(|a| {
                            let a = if a == Action::DefenseSkill {
                                Action::Skill
                            } else {
                                a
                            };
                            crate::engine::rules::can_perform_action(game, st, play.me, a, Some(c))
                        })
                }
                _ => false,
            };
        Some(ok)
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "battle_fury" {
            return None;
        }
        if trigger != Trigger::AfterCardDiscard || play.st.ctx.some(Key::DiscardedCardId).is_none()
        {
            return Some(Vec::new());
        }
        Some(vec![
            Step::PerformPrimaryAction {
                card_key: Key::DiscardedCardId,
                hero: Some(play.hero),
                exclude_target_key: None,
            }
            .into(),
        ])
    }
}
