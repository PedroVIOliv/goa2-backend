//! NebKher's effects. Reference: `goa2/scripts/nebkher_effects.py`.
//!
//! The hero of illusions and topology: the board split (Crack in Reality, Shift Reality), the
//! action copied from an enemy's previous turn (Mind Grip), the laughter (Diabolical Laughter and the
//! ultimate), the blue cards that schedule a discard for the next turn (Imbue Doubt), the
//! green ones that place Illusion tokens and the red ones that use them as aim.

use super::prelude::*;
use crate::data::CardState;
use crate::engine::active::Axis;
use crate::engine::steps::cards::{CardSource, PerformCardAction};
use crate::engine::steps::markers::PlaceToken;

fn check(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// `HeroRef::Key(key)`: the hero stored under the key answers.
fn answered_by(key: Key) -> Option<HeroRef> {
    Some(HeroRef::Key(key))
}

/// `EffectScope(shape=Shape.GLOBAL, origin_id=str(hero.id))`.
fn global_from(me: EntityId) -> EffectScope {
    EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::AllUnits,
    }
}

/// `UnitTypeFilter("TOKEN")` and `TokenTypeFilter(ILLUSION)`.
fn illusion_token_filters() -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Token),
        Filter::TokenType(Some(TokenType::Illusion)),
    ]
}

/// `PlaceTokenStep(ILLUSION, hex_key)` bound to the chosen hexagon.
fn place_illusion(hex_key: Key) -> Frame {
    active_if(hex_key, PlaceToken::new(TokenType::Illusion, hex_key))
}

/// `SelectStep(UNIT, [UnitType HERO, Team ENEMY, Range(radius)])`, the candidates of the discards.
fn enemy_heroes_within(radius: i32) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::enemy(),
        Filter::within(radius),
    ]
}

/// `RangeFilter(max_range=max, origin_hex_key=key)`: within `max` tiles of the stored tile.
fn within_hex(max: i32, key: Key) -> Filter {
    Filter::Range(RangeFilter {
        max: Some(max),
        origin_hex_key: Some(key),
        ..Default::default()
    })
}

/// Crack in Reality and Shift Reality: the line of tiles through the player's tile splits the board.
/// The line is the current one and does not change anymore (fixed `split_value`); the isolation anchor only counts if
/// the player is no longer on the map.
fn reality(play: &Play, kind: EffectType) -> Vec<Frame> {
    let Some(at) = play.st.pos[play.me as usize] else {
        return Vec::new();
    };
    let hero_hex = play.game.board.tile(at).hex;
    let mut steps: Vec<Frame> = vec![
        SelectStep::number(
            "Choose the line of spaces drawn through your space",
            Key::RealityAxis,
            &[
                (1, "Line along the q-axis (through your space)"),
                (2, "Line along the r-axis (through your space)"),
                (3, "Line along the s-axis (through your space)"),
            ],
        )
        .into(),
    ];
    for (idx, axis, key) in [
        (1, Axis::Q, Key::RealityAxisQ),
        (2, Axis::R, Key::RealityAxisR),
        (3, Axis::S, Key::RealityAxisS),
    ] {
        steps.push(check(Key::RealityAxis, idx, key));
        let effect = ActiveEffect {
            is_active: true,
            split_axis: Some(axis),
            split_value: axis.of(hero_hex),
            isolated_hex: Some(hero_hex),
            ..ActiveEffect::new(kind, global_from(play.me), DurationType::ThisTurn)
        };
        steps.push(active_if(key, create_effect_step(play.card, effect)));
    }
    steps
}

/// Mind Grip: "choose one": an action of the card in the previous slot of an enemy hero in range
/// (tokens become Illusion, no markers), or defeat an adjacent minion.
fn mind_grip(play: &Play, stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Mind Grip — choose one",
            Key::MgChoice,
            &[
                (1, "Perform an action on an enemy hero's previous card"),
                (2, "Defeat a minion adjacent to you"),
            ],
        )
        .into(),
        check(Key::MgChoice, 1, Key::MgPerform),
        active_if(
            Key::MgPerform,
            SelectStep::unit(
                "Select an enemy hero in range with a card in their previous turn slot",
                Key::MgTargetHero,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(stats.range),
                    Filter::HasPreviousSlotCard,
                ],
            ),
        ),
        active_if(
            Key::MgTargetHero,
            Step::PerformCardAction(Box::new(PerformCardAction {
                suppress_after_resolve_card: false,
                card: CardSource::PreviousSlot,
                card_owner_key: Key::MgTargetHero,
                performer: play.hero,
                token_type_override: Some(TokenType::Illusion),
                skip_markers: true,
            })),
        ),
        check(Key::MgChoice, 2, Key::MgDefeat),
        active_if(
            Key::MgDefeat,
            SelectStep::unit(
                "Select a minion adjacent to you to defeat",
                Key::MgMinion,
                vec![
                    Filter::UnitType(UnitKind::Minion),
                    Filter::enemy(),
                    Filter::within(1),
                ],
            ),
        ),
        active_if(
            Key::MgMinion,
            Step::DefeatUnit {
                victim: UnitRef::Key(Key::MgMinion),
                killer: Some(play.me),
                assist_multiplier: 1,
            },
        ),
    ]
}

/// The keys of each of the three laughter choices, in Python's order.
struct LaughterKeys {
    pick: Key,
    b1: Key,
    swap_token: Key,
    b2: Key,
    place_hex: Key,
    b3: Key,
    victim: Key,
    card_a: Key,
    card_b: Key,
}

const LAUGHTER: [LaughterKeys; 3] = [
    LaughterKeys {
        pick: Key::Dl0Pick,
        b1: Key::Dl0B1,
        swap_token: Key::Dl0SwapToken,
        b2: Key::Dl0B2,
        place_hex: Key::Dl0PlaceHex,
        b3: Key::Dl0B3,
        victim: Key::Dl0Victim,
        card_a: Key::Dl0CardA,
        card_b: Key::Dl0CardB,
    },
    LaughterKeys {
        pick: Key::Dl1Pick,
        b1: Key::Dl1B1,
        swap_token: Key::Dl1SwapToken,
        b2: Key::Dl1B2,
        place_hex: Key::Dl1PlaceHex,
        b3: Key::Dl1B3,
        victim: Key::Dl1Victim,
        card_a: Key::Dl1CardA,
        card_b: Key::Dl1CardB,
    },
    LaughterKeys {
        pick: Key::Dl2Pick,
        b1: Key::Dl2B1,
        swap_token: Key::Dl2SwapToken,
        b2: Key::Dl2B2,
        place_hex: Key::Dl2PlaceHex,
        b3: Key::Dl2B3,
        victim: Key::Dl2Victim,
        card_a: Key::Dl2CardA,
        card_b: Key::Dl2CardB,
    },
];

/// `_laughter_menu_steps`: one laughter choice (optional, and only after the previous one).
fn laughter_menu(me: EntityId, radius: i32, k: &LaughterKeys, previous: Key) -> Vec<Frame> {
    let mut illusion_in_radius = illusion_token_filters();
    illusion_in_radius.push(Filter::within(radius));
    let mut victim_filters = enemy_heroes_within(radius);
    victim_filters.push(Filter::cards_in(CardContainer::Played, Some(2), None));
    let resolved = |prompt: &'static str, key: Key| SelectStep {
        card_states: [CardState::Resolved].into(),
        context_hero: answered_by(k.victim),
        ..SelectStep::card(prompt, key, CardContainer::Played)
    };
    vec![
        active_if(
            previous,
            optional(SelectStep::number(
                "Diabolical Laughter — choose an option",
                k.pick,
                &[
                    (1, "Swap with an Illusion token in radius"),
                    (2, "Place an Illusion token in an adjacent space"),
                    (3, "Swap two resolved cards of an enemy hero in radius"),
                ],
            )),
        ),
        check(k.pick, 1, k.b1),
        active_if(
            k.b1,
            SelectStep::new(
                TargetType::UnitOrToken,
                "Select an Illusion token in radius",
                k.swap_token,
                illusion_in_radius,
            ),
        ),
        active_if(
            k.swap_token,
            Step::SwapUnits {
                unit_a: UnitRef::Id(me),
                unit_b: UnitRef::Key(k.swap_token),
            },
        ),
        check(k.pick, 2, k.b2),
        active_if(
            k.b2,
            SelectStep::hex(
                "Select an adjacent space for the Illusion token",
                k.place_hex,
                vec![Filter::within(1), Filter::empty()],
            ),
        ),
        place_illusion(k.place_hex),
        check(k.pick, 3, k.b3),
        active_if(
            k.b3,
            SelectStep::unit(
                "Select an enemy hero in radius with two resolved cards",
                k.victim,
                victim_filters,
            ),
        ),
        active_if(
            k.victim,
            resolved("Select the first resolved card to swap", k.card_a),
        ),
        active_if(
            k.card_a,
            SelectStep {
                exclude_card_key: Some(k.card_a),
                ..resolved("Select the second resolved card to swap", k.card_b)
            },
        ),
        active_if(
            k.card_b,
            Step::SwapResolvedCards {
                hero_key: k.victim,
                card_a_key: k.card_a,
                card_b_key: k.card_b,
            },
        ),
    ]
}

/// Diabolical Laughter: laughs and, if it laughed, up to three choices (each only after the previous one).
fn diabolical_laughter(play: &Play, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    let mut steps: Vec<Frame> = vec![
        Step::Laugh {
            output_key: Key::DlLaughed,
        }
        .into(),
    ];
    let mut previous = Key::DlLaughed;
    for keys in &LAUGHTER {
        steps.extend(laughter_menu(play.me, radius, keys, previous));
        previous = keys.pick;
    }
    steps
}

/// `ChooseCardColorStep` and the trigger "next turn, after playing the cards": the color stays
/// public in the effect and the discard steps keep the already resolved color.
fn imbue(play: &Play, prompt: &'static str, finishing: Vec<Frame>) -> Vec<Frame> {
    let effect = ActiveEffect {
        is_active: true,
        finishing_steps: finishing,
        ..ActiveEffect::new(
            EffectType::AfterCardsPlayedTrigger,
            global_from(play.me),
            DurationType::NextTurn,
        )
    };
    let mut trigger = create_effect_step(play.card, effect);
    if let Step::CreateEffect(c) = &mut trigger.step {
        c.named_color_key = Some(Key::ChosenColor);
    }
    vec![
        Step::ChooseCardColor {
            output_key: Key::ChosenColor,
            player_key: None,
            prompt,
        }
        .into(),
        trigger,
    ]
}

/// `ForceDiscardByColorStep(victim_key, color_key="chosen_color", active_if_key=victim_key)`.
fn discard_named_color(victim_key: Key) -> Frame {
    active_if(
        victim_key,
        Step::ForceDiscardByColor {
            victim_key,
            color: None,
            color_key: Some(Key::ChosenColor),
            output_key: Key::CardToDiscard,
        },
    )
}

/// Imbue Doubt and Time to Reconsider: next turn, an enemy hero in the radius discards a
/// card of the named color, if able.
fn imbue_doubt(play: &Play, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius.filter(|r| *r != 0).unwrap_or(3);
    let mut victim_filters = enemy_heroes_within(radius);
    victim_filters.push(Filter::Immunity);
    imbue(
        play,
        "Imbue Doubt: Name a card color",
        vec![
            SelectStep::unit(
                "Select an enemy hero in radius to discard",
                Key::DoubtVictim,
                victim_filters,
            )
            .into(),
            discard_named_color(Key::DoubtVictim),
        ],
    )
}

/// An Illusion of Choice: two enemy heroes in the radius (the second different from the first).
fn an_illusion_of_choice(play: &Play, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius.filter(|r| *r != 0).unwrap_or(4);
    let mut second = enemy_heroes_within(radius);
    second.push(Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: vec![Key::ChoiceVictim1],
    });
    imbue(
        play,
        "An Illusion of Choice: Name a card color",
        vec![
            optional(SelectStep::unit(
                "Select first enemy hero in radius to discard",
                Key::ChoiceVictim1,
                enemy_heroes_within(radius),
            )),
            discard_named_color(Key::ChoiceVictim1),
            active_if(
                Key::ChoiceVictim1,
                optional(SelectStep::unit(
                    "Select second enemy hero in radius to discard",
                    Key::ChoiceVictim2,
                    second,
                )),
            ),
            discard_named_color(Key::ChoiceVictim2),
        ],
    )
}

/// "Place up to `n` Illusion tokens in the radius": each only after the previous one.
fn place_illusions(radius: i32, keys: &[Key]) -> Vec<Frame> {
    let prompts: &[&'static str] = match keys.len() {
        1 => &["Place Illusion token 1/1 in radius"],
        2 => &[
            "Place Illusion token 1/2 in radius",
            "Place Illusion token 2/2 in radius",
        ],
        _ => &[
            "Place Illusion token 1/3 in radius",
            "Place Illusion token 2/3 in radius",
            "Place Illusion token 3/3 in radius",
        ],
    };
    let mut steps = Vec::new();
    for (i, key) in keys.iter().enumerate() {
        let select = optional(SelectStep::hex(
            prompts[i],
            *key,
            vec![Filter::within(radius), Filter::empty()],
        ));
        steps.push(match i {
            0 => select,
            _ => active_if(keys[i - 1], select),
        });
        steps.push(place_illusion(*key));
    }
    steps
}

/// Fleeting Image, Multiple Projections and Master of Illusions: Illusion tokens in the radius and, if
/// wanted, swap places with an Illusion token in play.
fn fleeting_image(play: &Play, stats: CardStats, id: &str) -> Vec<Frame> {
    let radius = stats.radius.filter(|r| *r != 0).unwrap_or(2);
    let keys: &[Key] = match id {
        "fleeting_image" => &[Key::FiPlaceHex0],
        "multiple_projections" => &[Key::FiPlaceHex0, Key::FiPlaceHex1],
        _ => &[Key::FiPlaceHex0, Key::FiPlaceHex1, Key::FiPlaceHex2],
    };
    let mut steps = place_illusions(radius, keys);
    steps.push(optional(SelectStep::new(
        TargetType::UnitOrToken,
        "Select an Illusion token in play to swap with",
        Key::FiSwapToken,
        illusion_token_filters(),
    )));
    steps.push(active_if(
        Key::FiSwapToken,
        Step::SwapUnits {
            unit_a: UnitRef::Id(play.me),
            unit_b: UnitRef::Key(Key::FiSwapToken),
        },
    ));
    steps
}

/// Illusionary Force and Illusionary Army: Illusion tokens in the radius and, this round, while
/// the player acts, every Illusion token also counts as a friendly melee minion.
fn illusionary_force(play: &Play, stats: CardStats, id: &str) -> Vec<Frame> {
    let radius = stats.radius.filter(|r| *r != 0).unwrap_or(4);
    let keys: &[Key] = match id {
        "illusionary_force" => &[Key::IfPlaceHex0, Key::IfPlaceHex1],
        _ => &[Key::IfPlaceHex0, Key::IfPlaceHex1, Key::IfPlaceHex2],
    };
    let mut steps = place_illusions(radius, keys);
    let effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::IllusionMinionEquivalence,
            global_from(play.me),
            DurationType::ThisRound,
        )
    };
    steps.push(create_effect_step(play.card, effect));
    steps
}

/// The ranged attack of the red cards, on the target stored in `key`.
fn ranged_attack(damage: i32, range: i32, key: Key) -> Frame {
    active_if(
        key,
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(key),
            ..AttackSequence::new(damage, range)
        },
    )
}

/// Phantasmal Sentry: "choose one": attack a hero next to an Illusion token, or a
/// unit next to you.
fn phantasmal_sentry(stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Phantasmal Sentry — choose one",
            Key::PsChoice,
            &[
                (1, "Target a hero adjacent to an Illusion token"),
                (2, "Target adjacent unit"),
            ],
        )
        .into(),
        check(Key::PsChoice, 1, Key::PsBullet1),
        active_if(
            Key::PsBullet1,
            SelectStep::unit(
                "Select target hero adjacent to an Illusion token",
                Key::PsTarget1,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(stats.range),
                    Filter::AdjacentToToken {
                        token_type: TokenType::Illusion,
                        max_range: stats.range,
                    },
                ],
            ),
        ),
        ranged_attack(stats.primary_value, stats.range, Key::PsTarget1),
        check(Key::PsChoice, 2, Key::PsBullet2),
        active_if(
            Key::PsBullet2,
            SelectStep::unit(
                "Select adjacent unit to target",
                Key::PsTarget2,
                vec![Filter::enemy(), Filter::within(1)],
            ),
        ),
        ranged_attack(stats.primary_value, 1, Key::PsTarget2),
    ]
}

/// Phantasmal Warrior and Phantasmal Champion: "choose one": move an Illusion token next to
/// an enemy hero and attack it, or attack a unit next to you. The second option stores the
/// target in `ps_target_2`, like Python.
fn phantasmal_warrior(play: &Play, stats: CardStats, id: &str) -> Vec<Frame> {
    let (spaces, label) = if id == "phantasmal_warrior" {
        (1, "Move Illusion token up to 1 spaces to target hero")
    } else {
        (2, "Move Illusion token up to 2 spaces to target hero")
    };
    let mut token_filters = illusion_token_filters();
    token_filters.push(Filter::within(stats.range));
    let hero_origin = Filter::Range(RangeFilter {
        max: Some(stats.range),
        origin: UnitRef::Id(play.me),
        ..Default::default()
    });
    vec![
        SelectStep::number(
            "Phantasmal Warrior — choose one",
            Key::PwChoice,
            &[(1, label), (2, "Target a unit adjacent to you")],
        )
        .into(),
        check(Key::PwChoice, 1, Key::PwBullet1),
        active_if(
            Key::PwBullet1,
            SelectStep::new(
                TargetType::UnitOrToken,
                "Select an Illusion token in range to move",
                Key::PwToken,
                token_filters,
            ),
        ),
        active_if(
            Key::PwToken,
            SelectStep::hex(
                "Select destination hex adjacent to a target hero",
                Key::PwDest,
                vec![
                    Filter::Obstacle {
                        is_obstacle: false,
                        exclude: None,
                        exclude_key: Some(Key::PwToken),
                    },
                    Filter::MovementPath {
                        range: spaces,
                        unit: UnitRef::Key(Key::PwToken),
                        pass_through: false,
                    },
                    Filter::count_match(
                        vec![
                            Filter::UnitType(UnitKind::Hero),
                            Filter::enemy(),
                            Filter::Immunity,
                            Filter::near_candidate(1),
                            hero_origin,
                        ],
                        1,
                    ),
                ],
            ),
        ),
        active_if(
            Key::PwDest,
            MoveUnit {
                unit: UnitRef::Key(Key::PwToken),
                destination_key: Key::PwDest,
                range: spaces,
                is_movement_action: false,
                ..Default::default()
            },
        ),
        active_if(
            Key::PwDest,
            SelectStep::unit(
                "Select an enemy hero in range to target",
                Key::PwHero,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::Immunity,
                    Filter::within(stats.range),
                    within_hex(1, Key::PwDest),
                ],
            ),
        ),
        ranged_attack(stats.primary_value, stats.range, Key::PwHero),
        check(Key::PwChoice, 2, Key::PwBullet2),
        active_if(
            Key::PwBullet2,
            SelectStep::unit(
                "Select adjacent unit to target",
                Key::PsTarget2,
                vec![Filter::enemy(), Filter::within(1), Filter::Immunity],
            ),
        ),
        ranged_attack(stats.primary_value, 1, Key::PsTarget2),
    ]
}

/// Twist Fate and Devious Scheme: ranged attack and, if it hit, swap an enemy in range
/// with an Illusion token (next to you, with Twist Fate; in range, with Devious Scheme).
fn twist_fate(stats: CardStats, id: &str) -> Vec<Frame> {
    let token_range = if id == "twist_fate" { 1 } else { stats.range };
    let mut token_filters = illusion_token_filters();
    token_filters.push(Filter::within(token_range));
    vec![
        AttackSequence {
            is_ranged: true,
            target_output_key: Some(Key::TfVictim),
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
        active_if(
            Key::TfVictim,
            optional(SelectStep::unit(
                "Select an enemy unit in range to swap",
                Key::TfSwapEnemy,
                vec![Filter::enemy(), Filter::within(stats.range)],
            )),
        ),
        active_if(
            Key::TfSwapEnemy,
            optional(SelectStep::new(
                TargetType::UnitOrToken,
                "Select an Illusion token to swap with",
                Key::TfSwapToken,
                token_filters,
            )),
        ),
        active_if(
            Key::TfSwapToken,
            Step::SwapUnits {
                unit_a: UnitRef::Key(Key::TfSwapEnemy),
                unit_b: UnitRef::Key(Key::TfSwapToken),
            },
        ),
    ]
}

#[derive(Debug)]
pub struct Nebkher;

impl HeroEffects for Nebkher {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "crack_in_reality" => reality(play, EffectType::TopologySplit),
            "shift_reality" => reality(play, EffectType::TopologyIsolation),
            "mind_grip" => mind_grip(play, stats),
            "diabolical_laughter" => diabolical_laughter(play, stats),
            "imbue_doubt" | "time_to_reconsider" => imbue_doubt(play, stats),
            "an_illusion_of_choice" => an_illusion_of_choice(play, stats),
            "fleeting_image" | "multiple_projections" | "master_of_illusions" => {
                fleeting_image(play, stats, id)
            }
            "illusionary_force" | "illusionary_army" => illusionary_force(play, stats, id),
            "phantasmal_sentry" => phantasmal_sentry(stats),
            "phantasmal_warrior" | "phantasmal_champion" => phantasmal_warrior(play, stats, id),
            "twist_fate" | "devious_scheme" => twist_fate(stats, id),
            // The ultimate is passive: the laughter is what triggers it.
            "what_the_hell_are_you" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "what_the_hell_are_you" {
            return None;
        }
        if trigger != Trigger::AfterLaugh {
            return Some(Vec::new());
        }
        let radius = super::compute_card_stats(play.game, play.st, play.me, play.card)
            .radius
            .unwrap_or(0);
        Some(vec![
            CountStep::collect(enemy_heroes_within(radius), Key::WthauVictims).into(),
            ForEach::new(
                Key::WthauVictims,
                Key::WthauVictim,
                vec![
                    Step::ForceDiscardOrDefeat {
                        victim_key: Key::WthauVictim,
                        immunity_source: None,
                    }
                    .into(),
                ],
            )
            .into(),
        ])
    }
}
