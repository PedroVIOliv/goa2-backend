//! Mortimer's effects. Reference: `goa2/scripts/mortimer_effects.py`.
//!
//! The cards deal with the Zombie tokens (4 in the supply, they stay at the end of the round). "Choose up to N
//! times" is a list of N passes (`rounds`): each pass has its own context keys
//! (the tables `StageKeys`, `HordeKeys`... below, one per Python prefix:
//! `mortimer_crowd_0`...) and only runs if the previous one chose. The ultimate (Master of Puppets) is
//! passive: it raises from 3 to 5 the passes of the cards with limit 3 (`choice_limit`).

use super::prelude::*;
use crate::domain::state::EntityId;

/// The keys of one pass of `_stage_dive_choice_steps`.
struct StageKeys {
    hero: Key,
    zombie: Key,
    dest: Key,
    swap: Key,
    choice: Key,
    chose_move: Key,
    chose_swap: Key,
}

/// The keys of one pass of `_horde_choice_steps`.
struct HordeKeys {
    zombie: Key,
    dest: Key,
    minion: Key,
    hex: Key,
    choice: Key,
    chose_move: Key,
    chose_replace: Key,
}

/// The keys of one pass of `_knife_choice_steps`.
struct KnifeKeys {
    zombie: Key,
    dest: Key,
    remove: Key,
    choice: Key,
    chose_move: Key,
    chose_remove: Key,
}

/// The keys of one pass of `_brains_choice_steps`.
struct BrainsKeys {
    zombie: Key,
    dest: Key,
    card: Key,
    choice: Key,
    chose_move: Key,
    chose_retrieve: Key,
    eligible: Key,
    can_retrieve: Key,
}

/// The keys of one pass of `_dead_choice_steps`.
struct DeadKeys {
    zombie: Key,
    dest: Key,
    hero: Key,
    choice: Key,
    chose_move: Key,
    chose_discard: Key,
}

/// The keys of one pass of `_corpse_slam_choice_steps`.
struct SlamKeys {
    hero: Key,
    zombie: Key,
    dest: Key,
    push: Key,
    choice: Key,
    chose_zombie: Key,
    chose_move: Key,
    self_dest: Key,
}

/// `_has_master_of_puppets`: the ultimate applies at level 8.
fn has_master_of_puppets(play: &Play) -> bool {
    // The ultimate is this card's own (`ultimate_card.id`): whoever copies the card (NebKher's Mind Grip)
    // does not gain the owner's passive.
    let hero = play.hero as usize;
    play.st.heroes[hero].level >= 8
        && play.game.heroes[hero]
            .ultimate
            .is_some_and(|c| play.game.cards[c as usize].effect_id == "master_of_puppets")
}

/// `_choice_limit`: only limit 3 goes up (to 5) with the ultimate.
fn choice_limit(play: &Play, base: usize) -> usize {
    if base == 3 && has_master_of_puppets(play) {
        5
    } else {
        base
    }
}

/// `SetContextFlagStep(key=k, value=None)`: the key exists, with no value.
fn clear(key: Key) -> Frame {
    Step::SetContextFlag {
        key,
        value: Val::None,
    }
    .into()
}

/// `SetContextFlagStep(key=f"{prefix}_hero", value=str(hero.id))`.
fn set_hero(key: Key, me: EntityId) -> Frame {
    Step::SetContextFlag {
        key,
        value: Val::Entity(me),
    }
    .into()
}

/// `CheckContextConditionStep(input_key=..., operator="==", threshold=..., output_key=...)`.
fn chose(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// Mandatory step or, with `is_mandatory=False`, optional.
fn mandatory_or_not(step: impl Into<Frame>, mandatory: bool) -> Frame {
    if mandatory {
        step.into()
    } else {
        optional(step)
    }
}

/// `_choose_one_step`: "Choose one", with 2 options, only if the previous pass chose (`gate`).
fn choose_one(
    output_key: Key,
    labels: &[(i64, &'static str)],
    prompt: Prompt,
    mandatory: bool,
    gate: Option<Key>,
) -> Frame {
    let step = mandatory_or_not(SelectStep::number(prompt, output_key, labels), mandatory);
    match gate {
        Some(key) => active_if(key, step),
        None => step,
    }
}

/// The text of each pass of "choose up to N times".
fn round_prompt(max: usize, round: usize) -> Prompt {
    Prompt::with(
        "Choose one (up to {}, choice {})",
        &[V::Int(max as i32), V::Int(round as i32 + 1)],
    )
}

/// A card's passes: `build(i, keys, text, previous pass)` builds pass `i`, which only
/// runs if the previous one's choice (its `choice`) exists.
fn rounds<K>(
    table: &[K],
    max: usize,
    choice: impl Fn(&K) -> Key,
    mut build: impl FnMut(usize, &K, Prompt, Option<Key>) -> Vec<Frame>,
) -> Vec<Frame> {
    let mut steps = Vec::new();
    let mut previous = None;
    for (i, keys) in table.iter().take(max).enumerate() {
        steps.extend(build(i, keys, round_prompt(max, i), previous));
        previous = Some(choice(keys));
    }
    steps
}

/// `_zombie_selection_step`: a Zombie token within `range` tiles.
fn zombie_selection(output_key: Key, range: i32, gate: Key) -> Frame {
    active_if(
        gate,
        optional(SelectStep {
            skip_self_filter: true,
            ..SelectStep::new(
                TargetType::UnitOrToken,
                "Select a Zombie token",
                output_key,
                vec![
                    Filter::UnitType(UnitKind::Token),
                    Filter::TokenType(Some(TokenType::Zombie)),
                    Filter::within(range),
                ],
            )
        }),
    )
}

/// `_zombie_move_steps`: the destination tile (1 tile from the token, by a free path) and the
/// token's movement. With `allow_zero` the token's own tile also counts.
fn zombie_move(zombie: Key, dest: Key, gate: Key, allow_zero: bool, mandatory: bool) -> [Frame; 2] {
    let around = |max: i32| {
        Filter::Range(RangeFilter {
            max: Some(max),
            origin: UnitRef::Key(zombie),
            ..Default::default()
        })
    };
    let reachable = vec![
        Filter::empty(),
        Filter::MovementPath {
            range: 1,
            unit: UnitRef::Key(zombie),
            pass_through: false,
        },
        around(1),
    ];
    let filters = if allow_zero {
        vec![Filter::Or(vec![around(0), Filter::And(reachable)])]
    } else {
        reachable
    };
    let select = SelectStep::hex("Select Zombie destination", dest, filters);
    [
        active_if(gate, mandatory_or_not(select, mandatory)),
        active_if(dest, MoveToken::new(zombie, dest, 1)),
    ]
}

/// A Zombie token next to (1 tile from) the candidate's tile, for the `CountMatchFilter`.
fn zombie_beside_candidate() -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Token),
        Filter::TokenType(Some(TokenType::Zombie)),
        Filter::Range(RangeFilter {
            min: Some(1),
            max: Some(1),
            origin_hex_key: Some(Key::CmfOriginHex),
            ..Default::default()
        }),
    ]
}

/// `CountMatchFilter(min_count=n, include_tokens=True, sub_filters=[Zombie next to])`.
fn beside_zombies(min_count: u8) -> Filter {
    Filter::CountMatch {
        sub_filters: zombie_beside_candidate(),
        min_count,
        max_count: None,
        include_tokens: true,
    }
}

/// `_awaken_placement_steps`: up to 4 Zombies, next to you or on a spawn point in the radius.
fn awaken_steps(radius: i32) -> Vec<Frame> {
    const KEYS: [Key; 4] = [
        Key::ZombieHex0,
        Key::ZombieHex1,
        Key::ZombieHex2,
        Key::ZombieHex3,
    ];
    const PROMPTS: [&str; 4] = [
        "Select hex for Zombie token 1/4 (optional)",
        "Select hex for Zombie token 2/4 (optional)",
        "Select hex for Zombie token 3/4 (optional)",
        "Select hex for Zombie token 4/4 (optional)",
    ];
    let mut steps = Vec::new();
    for (i, (&key, prompt)) in KEYS.iter().zip(PROMPTS).enumerate() {
        let mut filters = vec![
            Filter::empty(),
            Filter::Or(vec![
                Filter::range(Some(1), Some(1)),
                Filter::And(vec![
                    Filter::within(radius),
                    Filter::SpawnPoint {
                        has_spawn_point: true,
                        minion_only: false,
                    },
                ]),
            ]),
        ];
        if i > 0 {
            filters.push(Filter::ExcludeIdentity {
                exclude_self: false,
                exclude_keys: KEYS[..i].to_vec(),
            });
        }
        steps.push(optional(SelectStep::hex(prompt, key, filters)));
    }
    steps.extend(
        KEYS.iter()
            .map(|&key| Frame::from(PlaceToken::new(TokenType::Zombie, key))),
    );
    steps
}

/// `_stage_dive_choice_steps`: "Choose one: move a Zombie token in range 1 space; or swap
/// places with a Zombie token in range."
fn stage_choice(
    k: &StageKeys,
    range: i32,
    prompt: Prompt,
    mandatory: bool,
    gate: Option<Key>,
) -> Vec<Frame> {
    let mut steps = vec![
        clear(k.zombie),
        clear(k.dest),
        clear(k.swap),
        choose_one(
            k.choice,
            &[
                (1, "Move a Zombie token in range 1 space"),
                (2, "Swap with a Zombie token in range"),
            ],
            prompt,
            mandatory,
            gate,
        ),
        chose(k.choice, 1, k.chose_move),
        zombie_selection(k.zombie, range, k.chose_move),
    ];
    steps.extend(zombie_move(k.zombie, k.dest, k.chose_move, false, false));
    steps.push(chose(k.choice, 2, k.chose_swap));
    steps.push(zombie_selection(k.swap, range, k.chose_swap));
    steps.push(active_if(
        k.swap,
        Step::SwapUnits {
            unit_a: UnitRef::Key(k.hero),
            unit_b: UnitRef::Key(k.swap),
        },
    ));
    steps
}

/// `_stage_dive_repeat_steps`.
fn stage_repeat(play: &Play, range: i32, max: usize) -> Vec<Frame> {
    rounds(
        &CROWD,
        max,
        |k| k.choice,
        |_, k, prompt, gate| {
            let mut steps = vec![set_hero(k.hero, play.me)];
            steps.extend(stage_choice(k, range, prompt, false, gate));
            steps
        },
    )
}

/// `_horde_choice_steps`: "Choose one: move a Zombie token; or swap an enemy minion next to
/// 2 or more Zombie tokens for a Zombie token" (only one swap per card).
fn horde_choice(k: &HordeKeys, range: i32, prompt: Prompt, gate: Option<Key>) -> Vec<Frame> {
    let mut steps = vec![
        clear(k.zombie),
        clear(k.dest),
        clear(k.minion),
        clear(k.hex),
        choose_one(
            k.choice,
            &[
                (1, "Move a Zombie token in range 1 space"),
                (
                    2,
                    "Replace an enemy minion adjacent to two or more Zombie tokens",
                ),
            ],
            prompt,
            false,
            gate,
        ),
        chose(k.choice, 1, k.chose_move),
        zombie_selection(k.zombie, range, k.chose_move),
    ];
    steps.extend(zombie_move(k.zombie, k.dest, k.chose_move, false, false));
    steps.push(chose(k.choice, 2, k.chose_replace));
    steps.push(skip_if(
        Key::MortimerHordeReplaced,
        active_if(
            k.chose_replace,
            optional(SelectStep::unit(
                "Select enemy minion to replace with a Zombie token",
                k.minion,
                vec![
                    Filter::UnitType(UnitKind::Minion),
                    Filter::enemy(),
                    Filter::within(range),
                    beside_zombies(2),
                ],
            )),
        ),
    ));
    steps.push(active_if(
        k.minion,
        Step::RecordHex {
            unit: UnitRef::Key(k.minion),
            output_key: k.hex,
        },
    ));
    steps.push(active_if(
        k.minion,
        Step::RemoveUnit {
            unit: UnitRef::Key(k.minion),
        },
    ));
    steps.push(active_if(k.hex, PlaceToken::new(TokenType::Zombie, k.hex)));
    steps.push(active_if(
        k.minion,
        Step::SetContextFlag {
            key: Key::MortimerHordeReplaced,
            value: Val::Bool(true),
        },
    ));
    steps
}

/// `_horde_repeat_steps`.
fn horde_repeat(range: i32, max: usize) -> Vec<Frame> {
    let mut steps = vec![clear(Key::MortimerHordeReplaced)];
    steps.extend(rounds(
        &HORDE,
        max,
        |k| k.choice,
        |_, k, prompt, gate| horde_choice(k, range, prompt, gate),
    ));
    steps
}

/// `_knife_choice_steps`: "move a Zombie token in the radius; or remove a Zombie token next to the
/// target for +1 attack."
fn knife_choice(k: &KnifeKeys, radius: i32, prompt: Prompt, gate: Option<Key>) -> Vec<Frame> {
    let mut steps = vec![
        clear(k.zombie),
        clear(k.dest),
        clear(k.remove),
        choose_one(
            k.choice,
            &[
                (1, "Move a Zombie token in radius 1 space"),
                (
                    2,
                    "Remove a Zombie token adjacent to the target for +1 Attack",
                ),
            ],
            prompt,
            false,
            gate,
        ),
        chose(k.choice, 1, k.chose_move),
        zombie_selection(k.zombie, radius, k.chose_move),
    ];
    steps.extend(zombie_move(k.zombie, k.dest, k.chose_move, false, false));
    steps.push(chose(k.choice, 2, k.chose_remove));
    steps.push(active_if(
        k.chose_remove,
        optional(SelectStep {
            skip_self_filter: true,
            ..SelectStep::new(
                TargetType::UnitOrToken,
                "Select Zombie token adjacent to the target to remove",
                k.remove,
                vec![
                    Filter::UnitType(UnitKind::Token),
                    Filter::TokenType(Some(TokenType::Zombie)),
                    Filter::Range(RangeFilter {
                        min: Some(1),
                        max: Some(1),
                        origin: UnitRef::Key(Key::KnifeTarget),
                        ..Default::default()
                    }),
                ],
            )
        }),
    ));
    steps.push(active_if(
        k.remove,
        Step::RemoveToken {
            token: UnitRef::Key(k.remove),
        },
    ));
    steps.push(active_if(
        k.remove,
        Step::AddContextValue {
            key: Key::KnifeAtkBonus,
            amount: 1,
        },
    ));
    steps
}

/// `_knife_living_dead_steps`.
fn knife_steps(damage: i32, radius: i32, max: usize) -> Vec<Frame> {
    let mut steps = vec![
        Step::SetContextFlag {
            key: Key::KnifeAtkBonus,
            value: Val::Int(0),
        }
        .into(),
        SelectStep::unit(
            "Select Attack Target",
            Key::KnifeTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
    ];
    steps.extend(rounds(
        &KNIFE,
        max,
        |k| k.choice,
        |_, k, prompt, gate| knife_choice(k, radius, prompt, gate),
    ));
    steps.push(
        AttackSequence {
            target_id_key: Some(Key::KnifeTarget),
            damage_bonus_key: Some(Key::KnifeAtkBonus),
            ..AttackSequence::new(damage, 1)
        }
        .into(),
    );
    steps
}

/// `_brains_choice_steps`: "move a Zombie token in the radius; or retrieve a discarded card if
/// an enemy hero in the radius is next to a Zombie token."
fn brains_choice(k: &BrainsKeys, radius: i32, prompt: Prompt, gate: Option<Key>) -> Vec<Frame> {
    let mut steps = vec![
        clear(k.zombie),
        clear(k.dest),
        clear(k.card),
        choose_one(
            k.choice,
            &[
                (1, "Move a Zombie token in radius 1 space"),
                (
                    2,
                    "Retrieve a discarded card if an enemy hero in radius is adjacent to a Zombie token",
                ),
            ],
            prompt,
            false,
            gate,
        ),
        chose(k.choice, 1, k.chose_move),
        zombie_selection(k.zombie, radius, k.chose_move),
    ];
    steps.extend(zombie_move(k.zombie, k.dest, k.chose_move, false, false));
    steps.push(chose(k.choice, 2, k.chose_retrieve));
    steps.push(active_if(
        k.chose_retrieve,
        CountStep::units(
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(radius),
                beside_zombies(1),
            ],
            k.eligible,
        ),
    ));
    steps.push(
        Step::CheckContextCondition {
            input_key: k.eligible,
            operator: Comparison::Gt,
            threshold: 0,
            output_key: k.can_retrieve,
        }
        .into(),
    );
    steps.push(active_if(
        k.can_retrieve,
        optional(SelectStep::card(
            "Select a discarded card to retrieve",
            k.card,
            CardContainer::Discard,
        )),
    ));
    steps.push(active_if(
        k.card,
        Step::RetrieveCard {
            card_key: k.card,
            hero_key: None,
        },
    ));
    steps
}

/// `_brains_steps`.
fn brains_steps(damage: i32, radius: i32, max: usize) -> Vec<Frame> {
    let mut steps = vec![
        SelectStep::unit(
            "Select Attack Target",
            Key::BrainsTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
    ];
    steps.extend(rounds(
        &BRAINS,
        max,
        |k| k.choice,
        |_, k, prompt, gate| brains_choice(k, radius, prompt, gate),
    ));
    steps.push(
        AttackSequence {
            target_id_key: Some(Key::BrainsTarget),
            ..AttackSequence::new(damage, 1)
        }
        .into(),
    );
    steps
}

/// `_dead_choice_steps`: "move a Zombie token in the radius; or an enemy hero in the radius, next
/// to a Zombie token, discards a card". The attack's target never counts; `excluded` are the
/// heroes of the previous passes (each hero once).
fn dead_choice(
    k: &DeadKeys,
    radius: i32,
    prompt: Prompt,
    mandatory: bool,
    gate: Option<Key>,
    excluded: &[Key],
) -> Vec<Frame> {
    let mut exclude_keys = vec![Key::DeadTarget];
    exclude_keys.extend_from_slice(excluded);
    let mut steps = vec![
        clear(k.zombie),
        clear(k.dest),
        clear(k.hero),
        choose_one(
            k.choice,
            &[
                (1, "Move a Zombie token in radius 1 space"),
                (
                    2,
                    "An enemy hero in radius adjacent to a Zombie token discards a card",
                ),
            ],
            prompt,
            mandatory,
            gate,
        ),
        chose(k.choice, 1, k.chose_move),
        zombie_selection(k.zombie, radius, k.chose_move),
    ];
    steps.extend(zombie_move(k.zombie, k.dest, k.chose_move, false, false));
    steps.push(chose(k.choice, 2, k.chose_discard));
    steps.push(active_if(
        k.chose_discard,
        optional(SelectStep::unit(
            "Select an enemy hero adjacent to a Zombie token to discard a card",
            k.hero,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(radius),
                beside_zombies(1),
                Filter::ExcludeIdentity {
                    exclude_self: false,
                    exclude_keys,
                },
            ],
        )),
    ));
    steps.push(active_if(
        k.hero,
        Step::ForceDiscard {
            victim_key: k.hero,
            immunity_source: None,
        },
    ));
    steps
}

/// `_dead_steps`: adjacent attack and, then, the choices. With a single pass ("Choose one") it is
/// mandatory; with several ("up to N times") it is optional.
fn dead_steps(damage: i32, radius: i32, max: usize, once_per_hero: bool) -> Vec<Frame> {
    let mut steps = vec![
        SelectStep::unit(
            "Select Attack Target",
            Key::DeadTarget,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
        AttackSequence {
            target_id_key: Some(Key::DeadTarget),
            ..AttackSequence::new(damage, 1)
        }
        .into(),
    ];
    steps.extend(rounds(
        &DEAD,
        max,
        |k| k.choice,
        |i, k, prompt, gate| {
            let prompt = if max > 1 {
                prompt
            } else {
                Prompt::new("Choose one")
            };
            let excluded: Vec<Key> = if once_per_hero {
                DEAD[..i].iter().map(|d| d.hero).collect()
            } else {
                Vec::new()
            };
            dead_choice(k, radius, prompt, max == 1, gate, &excluded)
        },
    ));
    steps
}

/// `_corpse_slam_choice_steps`: "move a Zombie token in range up to 1 space (and it pushes an
/// adjacent one, or you gain 1 coin); or move 1 space."
fn slam_choice(
    k: &SlamKeys,
    range: i32,
    prompt: Prompt,
    mandatory: bool,
    gate: Option<Key>,
    push_after_zombie: bool,
) -> Vec<Frame> {
    let zombie_label = if push_after_zombie {
        "Move a Zombie token in range up to 1 space; it may push adjacent"
    } else {
        "Move a Zombie token in range up to 1 space and gain 1 coin"
    };
    let mut steps = vec![
        clear(k.zombie),
        clear(k.dest),
        clear(k.push),
        choose_one(
            k.choice,
            &[(1, zombie_label), (2, "Move 1 space")],
            prompt,
            mandatory,
            gate,
        ),
        chose(k.choice, 1, k.chose_zombie),
        zombie_selection(k.zombie, range, k.chose_zombie),
    ];
    steps.extend(zombie_move(k.zombie, k.dest, k.chose_zombie, true, true));
    if push_after_zombie {
        steps.push(active_if(
            k.zombie,
            optional(SelectStep {
                skip_self_filter: true,
                ..SelectStep::new(
                    TargetType::UnitOrToken,
                    "Select adjacent unit or token to push",
                    k.push,
                    vec![Filter::Range(RangeFilter {
                        min: Some(1),
                        max: Some(1),
                        origin: UnitRef::Key(k.zombie),
                        ..Default::default()
                    })],
                )
            }),
        ));
        steps.push(active_if(
            k.push,
            Step::PushUnit {
                target_key: k.push,
                distance_key: None,
                distance: 1,
                collision_key: None,
                source_key: Some(k.zombie),
                ignore_obstacles: false,
            },
        ));
    } else {
        // `gain_coin_after_zombie`: the cards without a push give the coin.
        steps.push(active_if(
            k.dest,
            Step::GainCoins {
                hero_key: k.hero,
                amount: 1,
            },
        ));
    }
    steps.push(chose(k.choice, 2, k.chose_move));
    steps.push(active_if(
        k.chose_move,
        optional(SelectStep::hex(
            "Select Movement Destination (Range 1)",
            k.self_dest,
            vec![
                Filter::empty(),
                Filter::MovementPath {
                    range: 1,
                    unit: UnitRef::Key(k.hero),
                    pass_through: false,
                },
            ],
        )),
    ));
    steps.push(active_if(
        k.self_dest,
        optional(MoveUnit {
            unit: UnitRef::Key(k.hero),
            destination_key: k.self_dest,
            range: 1,
            ..Default::default()
        }),
    ));
    steps
}

/// `_corpse_slam_repeat_steps`.
fn slam_repeat(play: &Play, range: i32, max: usize, push_after_zombie: bool) -> Vec<Frame> {
    rounds(
        &BLUE,
        max,
        |k| k.choice,
        |_, k, prompt, gate| {
            let mut steps = vec![set_hero(k.hero, play.me)];
            steps.extend(slam_choice(
                k,
                range,
                prompt,
                false,
                gate,
                push_after_zombie,
            ));
            steps
        },
    )
}

#[derive(Debug)]
pub struct Mortimer;

impl HeroEffects for Mortimer {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let radius = stats.radius.unwrap_or(0);
        let (damage, range) = (stats.primary_value, stats.range);
        let steps = match id {
            // The ultimate is passive (`choice_limit`); no steps.
            "master_of_puppets" => Vec::new(),
            "awaken" => awaken_steps(radius),
            "stage_dive" => {
                let k = &STAGE_DIVE[0];
                let mut steps = vec![set_hero(k.hero, play.me)];
                steps.extend(stage_choice(
                    k,
                    range,
                    Prompt::new("Choose one"),
                    true,
                    None,
                ));
                steps
            }
            "crowd_drift" => stage_repeat(play, range, choice_limit(play, 2)),
            "crowd_surf" => stage_repeat(play, range, choice_limit(play, 3)),
            "gathering_horde" => horde_repeat(range, choice_limit(play, 2)),
            "army_of_darkness" => horde_repeat(range, choice_limit(play, 3)),
            "knife_of_the_living_dead" => knife_steps(damage, radius, choice_limit(play, 3)),
            "braains" => brains_steps(damage, radius, choice_limit(play, 2)),
            "braaaaaaaains" => brains_steps(damage, radius, choice_limit(play, 3)),
            "crawling_dead" => dead_steps(damage, radius, 1, false),
            "walking_dead" => dead_steps(damage, radius, choice_limit(play, 2), true),
            "racing_dead" => dead_steps(damage, radius, choice_limit(play, 3), true),
            "corpse_slam" => {
                let k = &CORPSE_SLAM[0];
                let mut steps = vec![set_hero(k.hero, play.me)];
                steps.extend(slam_choice(
                    k,
                    range,
                    Prompt::new("Choose one"),
                    true,
                    None,
                    true,
                ));
                steps
            }
            "morbid_mosh" => slam_repeat(play, range, choice_limit(play, 2), true),
            "macabre_mayhem" => slam_repeat(play, range, choice_limit(play, 3), true),
            "robbing_zombies" => slam_repeat(play, range, choice_limit(play, 2), false),
            "stalking_scalpers" => slam_repeat(play, range, choice_limit(play, 3), false),
            _ => return None,
        };
        Some(steps)
    }
}

// The key tables, one row per pass (generated from the Python name: `mortimer_crowd_0_hero`).
const STAGE_DIVE: [StageKeys; 1] = [StageKeys {
    hero: Key::StageDiveHero,
    zombie: Key::StageDiveZombie,
    dest: Key::StageDiveZombieDest,
    swap: Key::StageDiveSwapZombie,
    choice: Key::StageDiveChoice,
    chose_move: Key::StageDiveChoseMove,
    chose_swap: Key::StageDiveChoseSwap,
}];

const CROWD: [StageKeys; 5] = [
    StageKeys {
        hero: Key::MortimerCrowd0Hero,
        zombie: Key::MortimerCrowd0Zombie,
        dest: Key::MortimerCrowd0ZombieDest,
        swap: Key::MortimerCrowd0SwapZombie,
        choice: Key::MortimerCrowd0Choice,
        chose_move: Key::MortimerCrowd0ChoseMove,
        chose_swap: Key::MortimerCrowd0ChoseSwap,
    },
    StageKeys {
        hero: Key::MortimerCrowd1Hero,
        zombie: Key::MortimerCrowd1Zombie,
        dest: Key::MortimerCrowd1ZombieDest,
        swap: Key::MortimerCrowd1SwapZombie,
        choice: Key::MortimerCrowd1Choice,
        chose_move: Key::MortimerCrowd1ChoseMove,
        chose_swap: Key::MortimerCrowd1ChoseSwap,
    },
    StageKeys {
        hero: Key::MortimerCrowd2Hero,
        zombie: Key::MortimerCrowd2Zombie,
        dest: Key::MortimerCrowd2ZombieDest,
        swap: Key::MortimerCrowd2SwapZombie,
        choice: Key::MortimerCrowd2Choice,
        chose_move: Key::MortimerCrowd2ChoseMove,
        chose_swap: Key::MortimerCrowd2ChoseSwap,
    },
    StageKeys {
        hero: Key::MortimerCrowd3Hero,
        zombie: Key::MortimerCrowd3Zombie,
        dest: Key::MortimerCrowd3ZombieDest,
        swap: Key::MortimerCrowd3SwapZombie,
        choice: Key::MortimerCrowd3Choice,
        chose_move: Key::MortimerCrowd3ChoseMove,
        chose_swap: Key::MortimerCrowd3ChoseSwap,
    },
    StageKeys {
        hero: Key::MortimerCrowd4Hero,
        zombie: Key::MortimerCrowd4Zombie,
        dest: Key::MortimerCrowd4ZombieDest,
        swap: Key::MortimerCrowd4SwapZombie,
        choice: Key::MortimerCrowd4Choice,
        chose_move: Key::MortimerCrowd4ChoseMove,
        chose_swap: Key::MortimerCrowd4ChoseSwap,
    },
];

const HORDE: [HordeKeys; 5] = [
    HordeKeys {
        zombie: Key::MortimerHorde0Zombie,
        dest: Key::MortimerHorde0ZombieDest,
        minion: Key::MortimerHorde0ReplaceMinion,
        hex: Key::MortimerHorde0ReplaceHex,
        choice: Key::MortimerHorde0Choice,
        chose_move: Key::MortimerHorde0ChoseMove,
        chose_replace: Key::MortimerHorde0ChoseReplace,
    },
    HordeKeys {
        zombie: Key::MortimerHorde1Zombie,
        dest: Key::MortimerHorde1ZombieDest,
        minion: Key::MortimerHorde1ReplaceMinion,
        hex: Key::MortimerHorde1ReplaceHex,
        choice: Key::MortimerHorde1Choice,
        chose_move: Key::MortimerHorde1ChoseMove,
        chose_replace: Key::MortimerHorde1ChoseReplace,
    },
    HordeKeys {
        zombie: Key::MortimerHorde2Zombie,
        dest: Key::MortimerHorde2ZombieDest,
        minion: Key::MortimerHorde2ReplaceMinion,
        hex: Key::MortimerHorde2ReplaceHex,
        choice: Key::MortimerHorde2Choice,
        chose_move: Key::MortimerHorde2ChoseMove,
        chose_replace: Key::MortimerHorde2ChoseReplace,
    },
    HordeKeys {
        zombie: Key::MortimerHorde3Zombie,
        dest: Key::MortimerHorde3ZombieDest,
        minion: Key::MortimerHorde3ReplaceMinion,
        hex: Key::MortimerHorde3ReplaceHex,
        choice: Key::MortimerHorde3Choice,
        chose_move: Key::MortimerHorde3ChoseMove,
        chose_replace: Key::MortimerHorde3ChoseReplace,
    },
    HordeKeys {
        zombie: Key::MortimerHorde4Zombie,
        dest: Key::MortimerHorde4ZombieDest,
        minion: Key::MortimerHorde4ReplaceMinion,
        hex: Key::MortimerHorde4ReplaceHex,
        choice: Key::MortimerHorde4Choice,
        chose_move: Key::MortimerHorde4ChoseMove,
        chose_replace: Key::MortimerHorde4ChoseReplace,
    },
];

const KNIFE: [KnifeKeys; 5] = [
    KnifeKeys {
        zombie: Key::MortimerKnife0Zombie,
        dest: Key::MortimerKnife0ZombieDest,
        remove: Key::MortimerKnife0RemoveZombie,
        choice: Key::MortimerKnife0Choice,
        chose_move: Key::MortimerKnife0ChoseMove,
        chose_remove: Key::MortimerKnife0ChoseRemove,
    },
    KnifeKeys {
        zombie: Key::MortimerKnife1Zombie,
        dest: Key::MortimerKnife1ZombieDest,
        remove: Key::MortimerKnife1RemoveZombie,
        choice: Key::MortimerKnife1Choice,
        chose_move: Key::MortimerKnife1ChoseMove,
        chose_remove: Key::MortimerKnife1ChoseRemove,
    },
    KnifeKeys {
        zombie: Key::MortimerKnife2Zombie,
        dest: Key::MortimerKnife2ZombieDest,
        remove: Key::MortimerKnife2RemoveZombie,
        choice: Key::MortimerKnife2Choice,
        chose_move: Key::MortimerKnife2ChoseMove,
        chose_remove: Key::MortimerKnife2ChoseRemove,
    },
    KnifeKeys {
        zombie: Key::MortimerKnife3Zombie,
        dest: Key::MortimerKnife3ZombieDest,
        remove: Key::MortimerKnife3RemoveZombie,
        choice: Key::MortimerKnife3Choice,
        chose_move: Key::MortimerKnife3ChoseMove,
        chose_remove: Key::MortimerKnife3ChoseRemove,
    },
    KnifeKeys {
        zombie: Key::MortimerKnife4Zombie,
        dest: Key::MortimerKnife4ZombieDest,
        remove: Key::MortimerKnife4RemoveZombie,
        choice: Key::MortimerKnife4Choice,
        chose_move: Key::MortimerKnife4ChoseMove,
        chose_remove: Key::MortimerKnife4ChoseRemove,
    },
];

const BRAINS: [BrainsKeys; 5] = [
    BrainsKeys {
        zombie: Key::MortimerBrains0Zombie,
        dest: Key::MortimerBrains0ZombieDest,
        card: Key::MortimerBrains0RetrievedCard,
        choice: Key::MortimerBrains0Choice,
        chose_move: Key::MortimerBrains0ChoseMove,
        chose_retrieve: Key::MortimerBrains0ChoseRetrieve,
        eligible: Key::MortimerBrains0EligibleCount,
        can_retrieve: Key::MortimerBrains0CanRetrieve,
    },
    BrainsKeys {
        zombie: Key::MortimerBrains1Zombie,
        dest: Key::MortimerBrains1ZombieDest,
        card: Key::MortimerBrains1RetrievedCard,
        choice: Key::MortimerBrains1Choice,
        chose_move: Key::MortimerBrains1ChoseMove,
        chose_retrieve: Key::MortimerBrains1ChoseRetrieve,
        eligible: Key::MortimerBrains1EligibleCount,
        can_retrieve: Key::MortimerBrains1CanRetrieve,
    },
    BrainsKeys {
        zombie: Key::MortimerBrains2Zombie,
        dest: Key::MortimerBrains2ZombieDest,
        card: Key::MortimerBrains2RetrievedCard,
        choice: Key::MortimerBrains2Choice,
        chose_move: Key::MortimerBrains2ChoseMove,
        chose_retrieve: Key::MortimerBrains2ChoseRetrieve,
        eligible: Key::MortimerBrains2EligibleCount,
        can_retrieve: Key::MortimerBrains2CanRetrieve,
    },
    BrainsKeys {
        zombie: Key::MortimerBrains3Zombie,
        dest: Key::MortimerBrains3ZombieDest,
        card: Key::MortimerBrains3RetrievedCard,
        choice: Key::MortimerBrains3Choice,
        chose_move: Key::MortimerBrains3ChoseMove,
        chose_retrieve: Key::MortimerBrains3ChoseRetrieve,
        eligible: Key::MortimerBrains3EligibleCount,
        can_retrieve: Key::MortimerBrains3CanRetrieve,
    },
    BrainsKeys {
        zombie: Key::MortimerBrains4Zombie,
        dest: Key::MortimerBrains4ZombieDest,
        card: Key::MortimerBrains4RetrievedCard,
        choice: Key::MortimerBrains4Choice,
        chose_move: Key::MortimerBrains4ChoseMove,
        chose_retrieve: Key::MortimerBrains4ChoseRetrieve,
        eligible: Key::MortimerBrains4EligibleCount,
        can_retrieve: Key::MortimerBrains4CanRetrieve,
    },
];

const DEAD: [DeadKeys; 5] = [
    DeadKeys {
        zombie: Key::MortimerDead0Zombie,
        dest: Key::MortimerDead0ZombieDest,
        hero: Key::MortimerDead0Hero,
        choice: Key::MortimerDead0Choice,
        chose_move: Key::MortimerDead0ChoseMove,
        chose_discard: Key::MortimerDead0ChoseDiscard,
    },
    DeadKeys {
        zombie: Key::MortimerDead1Zombie,
        dest: Key::MortimerDead1ZombieDest,
        hero: Key::MortimerDead1Hero,
        choice: Key::MortimerDead1Choice,
        chose_move: Key::MortimerDead1ChoseMove,
        chose_discard: Key::MortimerDead1ChoseDiscard,
    },
    DeadKeys {
        zombie: Key::MortimerDead2Zombie,
        dest: Key::MortimerDead2ZombieDest,
        hero: Key::MortimerDead2Hero,
        choice: Key::MortimerDead2Choice,
        chose_move: Key::MortimerDead2ChoseMove,
        chose_discard: Key::MortimerDead2ChoseDiscard,
    },
    DeadKeys {
        zombie: Key::MortimerDead3Zombie,
        dest: Key::MortimerDead3ZombieDest,
        hero: Key::MortimerDead3Hero,
        choice: Key::MortimerDead3Choice,
        chose_move: Key::MortimerDead3ChoseMove,
        chose_discard: Key::MortimerDead3ChoseDiscard,
    },
    DeadKeys {
        zombie: Key::MortimerDead4Zombie,
        dest: Key::MortimerDead4ZombieDest,
        hero: Key::MortimerDead4Hero,
        choice: Key::MortimerDead4Choice,
        chose_move: Key::MortimerDead4ChoseMove,
        chose_discard: Key::MortimerDead4ChoseDiscard,
    },
];

const CORPSE_SLAM: [SlamKeys; 1] = [SlamKeys {
    hero: Key::CorpseSlamHero,
    zombie: Key::CorpseSlamZombie,
    dest: Key::CorpseSlamZombieDest,
    push: Key::CorpseSlamPushTarget,
    choice: Key::CorpseSlamChoice,
    chose_zombie: Key::CorpseSlamChoseZombie,
    chose_move: Key::CorpseSlamChoseMove,
    self_dest: Key::CorpseSlamSelfDest,
}];

const BLUE: [SlamKeys; 5] = [
    SlamKeys {
        hero: Key::MortimerBlue0Hero,
        zombie: Key::MortimerBlue0Zombie,
        dest: Key::MortimerBlue0ZombieDest,
        push: Key::MortimerBlue0PushTarget,
        choice: Key::MortimerBlue0Choice,
        chose_zombie: Key::MortimerBlue0ChoseZombie,
        chose_move: Key::MortimerBlue0ChoseMove,
        self_dest: Key::MortimerBlue0SelfDest,
    },
    SlamKeys {
        hero: Key::MortimerBlue1Hero,
        zombie: Key::MortimerBlue1Zombie,
        dest: Key::MortimerBlue1ZombieDest,
        push: Key::MortimerBlue1PushTarget,
        choice: Key::MortimerBlue1Choice,
        chose_zombie: Key::MortimerBlue1ChoseZombie,
        chose_move: Key::MortimerBlue1ChoseMove,
        self_dest: Key::MortimerBlue1SelfDest,
    },
    SlamKeys {
        hero: Key::MortimerBlue2Hero,
        zombie: Key::MortimerBlue2Zombie,
        dest: Key::MortimerBlue2ZombieDest,
        push: Key::MortimerBlue2PushTarget,
        choice: Key::MortimerBlue2Choice,
        chose_zombie: Key::MortimerBlue2ChoseZombie,
        chose_move: Key::MortimerBlue2ChoseMove,
        self_dest: Key::MortimerBlue2SelfDest,
    },
    SlamKeys {
        hero: Key::MortimerBlue3Hero,
        zombie: Key::MortimerBlue3Zombie,
        dest: Key::MortimerBlue3ZombieDest,
        push: Key::MortimerBlue3PushTarget,
        choice: Key::MortimerBlue3Choice,
        chose_zombie: Key::MortimerBlue3ChoseZombie,
        chose_move: Key::MortimerBlue3ChoseMove,
        self_dest: Key::MortimerBlue3SelfDest,
    },
    SlamKeys {
        hero: Key::MortimerBlue4Hero,
        zombie: Key::MortimerBlue4Zombie,
        dest: Key::MortimerBlue4ZombieDest,
        push: Key::MortimerBlue4PushTarget,
        choice: Key::MortimerBlue4Choice,
        chose_zombie: Key::MortimerBlue4ChoseZombie,
        chose_move: Key::MortimerBlue4ChoseMove,
        self_dest: Key::MortimerBlue4SelfDest,
    },
];
