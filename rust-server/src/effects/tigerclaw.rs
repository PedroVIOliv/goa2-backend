//! Tigerclaw's effects. Reference: `goa2/scripts/tigerclaw_effects.py`.

use super::prelude::*;
use crate::domain::rules_version;
use crate::engine::steps::utility::can_repeat_action;

/// When the tile choice of an `optional_move` runs.
#[derive(Copy, Clone)]
enum Gate {
    Always,
    /// `active_if_key`.
    ActiveIf(Key),
    /// `skip_if_key`.
    SkipIf(Key),
}

/// "May move up to `distance` spaces" as an effect (not a movement action): optional choice of the
/// tile and the `MoveUnitStep` that only runs if there was a choice.
fn optional_move(
    me: EntityId,
    distance: i32,
    (prompt, output_key): (&'static str, Key),
    gate: Gate,
) -> Vec<Frame> {
    let select = optional(SelectStep::hex(
        prompt,
        output_key,
        vec![
            Filter::within(distance),
            Filter::empty(),
            Filter::MovementPath {
                range: distance,
                unit: UnitRef::Id(me),
                pass_through: false,
            },
        ],
    ));
    vec![
        match gate {
            Gate::Always => select,
            Gate::ActiveIf(key) => active_if(key, select),
            Gate::SkipIf(key) => skip_if(key, select),
        },
        active_if(
            output_key,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: output_key,
                range: distance,
                ..Default::default()
            },
        ),
    ]
}

/// "Block a ranged attack" (`ranged`) or "an attack that is not ranged": the block
/// is automatic against the right attack; against the other, the defense is invalid.
fn block_only(play: &Play, ranged: bool) -> Vec<Frame> {
    let key = if play.st.ctx.truthy(Key::AttackIsRanged) == ranged {
        Key::AutoBlock
    } else {
        Key::DefenseInvalid
    };
    vec![
        Step::SetContextFlag {
            key,
            value: Val::Bool(true),
        }
        .into(),
    ]
}

/// The selection of an adjacent enemy hero to take coins from.
fn steal_select(prompt: &'static str) -> Frame {
    optional(SelectStep::unit(
        prompt,
        Key::StealVictim,
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::enemy(),
            Filter::within(1),
        ],
    ))
}

/// Light-Fingered, Pick Pocket and Master Thief: move, take coins from an adjacent enemy hero
/// and, if you took, move again. `amount`: 1 coin, or the choice between 1 and 2 (Master Thief).
fn thief(
    me: EntityId,
    (before, after): (i32, i32),
    prompts: [&'static str; 3],
    two: bool,
) -> Vec<Frame> {
    let [move_prompt, steal_prompt, after_prompt] = prompts;
    let mut steps = optional_move(me, before, (move_prompt, Key::PreMoveHex), Gate::Always);
    steps.push(steal_select(steal_prompt));
    if two {
        steps.push(active_if(
            Key::StealVictim,
            SelectStep::number(
                "Choose how many coins to take",
                Key::StealAmount,
                &[(1, "1 Coin"), (2, "2 Coins")],
            ),
        ));
    }
    steps.push(active_if(
        Key::StealVictim,
        Step::StealCoins {
            victim_key: Key::StealVictim,
            amount: 1,
            amount_key: two.then_some(Key::StealAmount),
            output_key: Some(Key::StoleCoins),
        },
    ));
    // Only whoever took coins moves again.
    steps.extend(optional_move(
        me,
        after,
        (after_prompt, Key::PostMoveHex),
        Gate::ActiveIf(Key::StoleCoins),
    ));
    steps
}

/// Backstab and Backstab with a Ballista: "+2 attack if an ally is next to the target". The
/// Ballista also removes the target's primary defense in that case.
fn backstab(stats: CardStats, ballista: bool) -> Vec<Frame> {
    let range = if ballista { stats.range } else { 1 };
    let mut steps = vec![
        SelectStep::unit(
            if ballista {
                "Select unit to attack in range"
            } else {
                "Select adjacent unit to attack"
            },
            Key::VictimId,
            vec![Filter::within(range), Filter::enemy()],
        )
        .into(),
        CountStep::units(
            vec![
                Filter::AdjacencyToContext {
                    target_key: Key::VictimId,
                },
                Filter::friendly(),
                Filter::ExcludeIdentity {
                    exclude_self: true,
                    exclude_keys: Vec::new(),
                },
            ],
            Key::FriendlyAdjacentCount,
        )
        .into(),
        Step::CheckContextCondition {
            input_key: Key::FriendlyAdjacentCount,
            operator: Comparison::Ge,
            threshold: 1,
            output_key: Key::HasFlanking,
        }
        .into(),
        active_if(
            Key::HasFlanking,
            Step::SetContextFlag {
                key: Key::AtkBonus,
                value: Val::Int(2),
            },
        ),
    ];
    if ballista {
        steps.push(active_if(
            Key::HasFlanking,
            Step::SetContextFlag {
                key: Key::BlockPrimaryDefense,
                value: Val::Bool(true),
            },
        ));
    }
    steps.push(
        AttackSequence {
            is_ranged: ballista,
            target_id_key: Some(Key::VictimId),
            damage_bonus_key: Some(Key::AtkBonus),
            ..AttackSequence::new(stats.primary_value, range)
        }
        .into(),
    );
    steps
}

/// Poisoned Dagger and Poisoned Dart: a Poison on a hero in range (allies too; whoever acts is
/// left out by the selection's default filter).
fn poison(stats: CardStats, value: i8) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select a hero in range to poison",
            Key::PoisonTarget,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::within(stats.range),
            ],
        )
        .into(),
        Step::PlaceMarker {
            marker: crate::domain::state::MarkerType::Poison,
            target: UnitRef::Key(Key::PoisonTarget),
            value,
        }
        .into(),
    ]
}

/// Adds `ExcludeIdentityFilter(exclude_keys=["last_combat_target"])` to whatever chooses a unit
/// target in the repeat steps (`CloakAndDaggersEffect.get_passive_steps`): the attack that
/// chooses the target and the unit selection, only at the first level.
fn exclude_last_target(steps: &mut [Frame]) {
    let filter = || Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![Key::LastCombatTarget],
    };
    for f in steps {
        match &mut f.step {
            Step::AttackSequence(a)
                if a.target_id_key.is_none() || a.target_output_key.is_some() =>
            {
                a.target_filters.push(filter())
            }
            Step::Select(s) if s.target == TargetType::Unit => s.filters.push(filter()),
            _ => {}
        }
    }
}

/// `MoveSequenceStep(**basic_action_move_restrictions)`: the list of pairs the action cycle
/// kept becomes the movement's fields.
fn restrict_move(mut m: MoveSequence, restrictions: Option<&Val>) -> MoveSequence {
    if let Some(Val::List(pairs)) = restrictions {
        for pair in pairs {
            if let Val::List(p) = pair
                && let [Val::Str(name), _] = p.as_slice()
            {
                match *name {
                    "force_straight_line" => m.force_straight_line = true,
                    "force_full_distance" => m.force_full_distance = true,
                    _ => {}
                }
            }
        }
    }
    m
}

/// Cloak and Daggers: redoes the basic action that just resolved.
fn cloak_and_daggers(play: &Play) -> Vec<Frame> {
    let ctx = &play.st.ctx;
    if !can_repeat_action(play.game, play.st, play.me) {
        return Vec::new();
    }
    let (Some(Val::Action(action)), Some(Val::Int(value))) = (
        ctx.some(Key::BasicActionType),
        ctx.get(Key::BasicActionValue),
    ) else {
        return Vec::new();
    };
    let current = play.st.heroes[play.hero as usize].current;
    let rebuilt = || {
        ctx.truthy(Key::BasicActionEffectId)
            .then_some(current)
            .flatten()
            .map(|card| crate::effects::get_steps(play.game, play.st, play.hero, card))
    };
    let mut steps: Vec<Frame> = vec![Step::CheckLanePush.into()];
    match action {
        Action::Attack => match rebuilt() {
            Some(mut rebuilt) => {
                exclude_last_target(&mut rebuilt);
                steps.extend(rebuilt);
            }
            None => {
                let range = match ctx.get(Key::BasicActionRange) {
                    Some(Val::Int(r)) => *r as i32,
                    _ => 1,
                };
                steps.push(
                    AttackSequence {
                        target_filters: vec![Filter::ExcludeIdentity {
                            exclude_self: false,
                            exclude_keys: vec![Key::LastCombatTarget],
                        }],
                        ..AttackSequence::new(*value as i32, range)
                    }
                    .into(),
                );
            }
        },
        Action::Movement => {
            // Before `SHARED_ACTION_LIFECYCLE` the repeat's destination is the shared `target_hex`: the one of
            // the first move is still in the context and the repeat moves there without asking.
            let key = if play
                .game
                .rules_since(rules_version::SHARED_ACTION_LIFECYCLE)
            {
                Key::CdRepeatDest
            } else {
                Key::TargetHex
            };
            let m = MoveSequence::new(play.hero, *value as i32, key);
            steps.push(restrict_move(m, ctx.get(Key::BasicActionMoveRestrictions)).into());
        }
        Action::Skill => match rebuilt() {
            Some(rebuilt) => steps.extend(rebuilt),
            None => return Vec::new(),
        },
        _ => return Vec::new(),
    }
    steps
}

/// Tigerclaw's cards.
#[derive(Debug)]
pub struct Tigerclaw;

impl HeroEffects for Tigerclaw {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let damage = stats.primary_value;
        let steps = match id {
            // The blue cards only have defense.
            "dodge" | "sidestep" | "parry" | "riposte" | "evade" => Vec::new(),
            // The ultimate is passive (`get_passive_steps`).
            "cloak_and_daggers" => Vec::new(),
            "hit_and_run" => {
                let mut steps: Vec<Frame> = vec![AttackSequence::new(damage, 1).into()];
                steps.extend(optional_move(
                    me,
                    1,
                    ("You may move 1 space", Key::PostMoveHex),
                    Gate::Always,
                ));
                steps
            }
            "leaping_strike" => {
                let mut steps = optional_move(
                    me,
                    1,
                    ("Before the attack: You may move 1 space", Key::PreMoveHex),
                    Gate::Always,
                );
                steps.push(AttackSequence::new(damage, 1).into());
                steps.extend(optional_move(
                    me,
                    1,
                    ("After the attack: You may move 1 space", Key::PostMoveHex),
                    Gate::Always,
                ));
                steps
            }
            "backstab" => backstab(stats, false),
            "backstab_with_a_ballista" => backstab(stats, true),
            "combat_reflexes" => {
                let mut steps = optional_move(
                    me,
                    1,
                    ("Before the attack: You may move 1 space", Key::PreMoveHex),
                    Gate::Always,
                );
                steps.push(AttackSequence::new(damage, 1).into());
                // Only whoever did not move before moves after the attack.
                steps.extend(optional_move(
                    me,
                    1,
                    ("After the attack: You may move 1 space", Key::PostMoveHex),
                    Gate::SkipIf(Key::PreMoveHex),
                ));
                steps
            }
            "light_fingered" => thief(
                me,
                (1, 1),
                [
                    "You may move 1 space",
                    "Select adjacent enemy hero to take a coin from",
                    "You may move 1 space",
                ],
                false,
            ),
            "pick_pocket" => thief(
                me,
                (2, 1),
                [
                    "Move up to 2 spaces",
                    "Select adjacent enemy hero to take a coin from",
                    "You may move 1 space",
                ],
                false,
            ),
            "master_thief" => thief(
                me,
                (2, 2),
                [
                    "Move up to 2 spaces",
                    "Select adjacent enemy hero to take coins from",
                    "You may move up to 2 spaces",
                ],
                true,
            ),
            "blend_into_shadows" => {
                let count = CountStep {
                    target: TargetType::Hex,
                    filters: vec![Filter::within(1), Filter::Terrain { is_terrain: true }],
                    output_key: Key::TerrainCount,
                    skip_immunity_filter: true,
                    skip_self_filter: false,
                };
                let scope = EffectScope {
                    shape: Shape::Point,
                    range: 0,
                    origin: Some(me),
                    affects: AffectsFilter::SelfOnly,
                };
                // `stats.radius or 2`.
                let radius = stats.radius.filter(|r| *r != 0).unwrap_or(2);
                vec![
                    count.into(),
                    Step::CheckContextCondition {
                        input_key: Key::TerrainCount,
                        operator: Comparison::Ge,
                        threshold: 1,
                        output_key: Key::CanBlend,
                    }
                    .into(),
                    active_if(
                        Key::CanBlend,
                        SelectStep::hex(
                            "Select an empty space within 2 spaces to blend into",
                            Key::BlendHex,
                            vec![Filter::within(radius), Filter::empty()],
                        ),
                    ),
                    active_if(
                        Key::BlendHex,
                        Step::PlaceUnit {
                            unit: UnitRef::Id(me),
                            destination_key: Key::BlendHex,
                            target_hex: None,
                        },
                    ),
                    active_if(
                        Key::BlendHex,
                        create_effect_step(
                            play.card,
                            ActiveEffect::new(
                                EffectType::AttackImmunity,
                                scope,
                                DurationType::NextTurn,
                            ),
                        ),
                    ),
                ]
            }
            "blink_strike" => vec![
                SelectStep::unit(
                    "Select enemy to blink through",
                    Key::BlinkVictim,
                    vec![
                        Filter::within(1),
                        Filter::enemy(),
                        Filter::SpaceBehindEmpty {
                            origin: UnitRef::Id(me),
                        },
                    ],
                )
                .into(),
                Step::ComputeHex {
                    origin_key: None,
                    target_key: Key::BlinkVictim,
                    scale: 1,
                    output_key: Key::BlinkDest,
                }
                .into(),
                Step::PlaceUnit {
                    unit: UnitRef::Id(me),
                    destination_key: Key::BlinkDest,
                    target_hex: None,
                }
                .into(),
                AttackSequence {
                    target_id_key: Some(Key::BlinkVictim),
                    ..AttackSequence::new(damage, 1)
                }
                .into(),
            ],
            "poisoned_dagger" => poison(stats, -1),
            "poisoned_dart" => poison(stats, -2),
            _ => return None,
        };
        Some(steps)
    }

    /// Dodge and Evade (and Sidestep): against ranged attacks; Parry and Riposte: against what is not.
    fn defense_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        match id {
            "dodge" | "sidestep" | "evade" => Some(block_only(play, true)),
            "parry" | "riposte" => Some(block_only(play, false)),
            _ => None,
        }
    }

    fn on_block_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        let me = play.me;
        let steps = match id {
            "sidestep" => optional_move(
                me,
                1,
                ("You may move 1 space", Key::SidestepHex),
                Gate::Always,
            ),
            "parry" => vec![
                Step::ForceDiscard {
                    victim_key: Key::AttackerId,
                    immunity_source: Some(me),
                }
                .into(),
            ],
            "riposte" => vec![
                Step::ForceDiscardOrDefeat {
                    victim_key: Key::AttackerId,
                    immunity_source: Some(me),
                }
                .into(),
            ],
            "evade" => {
                let mut steps = optional_move(
                    me,
                    1,
                    ("You may move 1 space", Key::EvadeMoveHex),
                    Gate::Always,
                );
                steps.push(optional(SelectStep {
                    card_then: Some(CardContainer::Discard),
                    card_is_basic: Some(true),
                    card_action_types: [Action::Skill].into(),
                    ..SelectStep::card(
                        "Select a basic skill card to retrieve (optional)",
                        Key::RetrievedCard,
                        CardContainer::Played,
                    )
                }));
                steps.push(active_if(
                    Key::RetrievedCard,
                    Step::RetrieveCard {
                        card_key: Key::RetrievedCard,
                        hero_key: None,
                    },
                ));
                steps
            }
            _ => return None,
        };
        Some(steps)
    }

    /// Cloak and Daggers: after a basic action, may repeat it once (if nothing prevents the
    /// repeat).
    fn should_offer_passive(&self, id: &str, play: &Play, _trigger: Trigger) -> Option<bool> {
        (id == "cloak_and_daggers").then(|| {
            // Before `SHARED_ACTION_LIFECYCLE` the passive is always offered.
            !play
                .game
                .rules_since(rules_version::SHARED_ACTION_LIFECYCLE)
                || can_repeat_action(play.game, play.st, play.me)
        })
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "cloak_and_daggers" {
            return None;
        }
        if trigger != Trigger::AfterBasicAction {
            return Some(Vec::new());
        }
        Some(cloak_and_daggers(play))
    }
}
