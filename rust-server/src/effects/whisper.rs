//! Whisper's effects. Reference: `goa2/scripts/whisper_effects.py`.

use super::prelude::*;
use crate::engine::filters::hex::count_empty_spawn_points;

fn check(input_key: Key, operator: Comparison, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator,
        threshold,
        output_key,
    }
    .into()
}

/// `CardsInContainerFilter(container=DISCARD, min_cards=1)`.
fn has_discard() -> Filter {
    Filter::cards_in(CardContainer::Discard, Some(1), None)
}

/// "An enemy hero in the radius with a card in the discard" (the condition of Blood Fury and Death Seeker).
fn enemy_hero_with_discard(radius: i32) -> Vec<Filter> {
    vec![
        Filter::within(radius),
        Filter::enemy(),
        Filter::UnitType(UnitKind::Hero),
        has_discard(),
    ]
}

/// `CountStep` of the hero with a discard and the condition `>= 1`.
fn discard_condition(radius: i32, count: Key, condition: Key) -> [Frame; 2] {
    [
        CountStep::units(enemy_hero_with_discard(radius), count).into(),
        check(count, Comparison::Ge, 1, condition),
    ]
}

/// `ExcludeIdentityFilter(exclude_keys=[...])` (the default also excludes whoever acts).
fn excluding(keys: &[Key]) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: keys.to_vec(),
    }
}

fn melee_attack(damage: i32, victim: Key, exclude: &[Key]) -> Frame {
    AttackSequence {
        target_output_key: Some(victim),
        target_filters: if exclude.is_empty() {
            Vec::new()
        } else {
            vec![excluding(exclude)]
        },
        ..AttackSequence::new(damage, 1)
    }
    .into()
}

/// Shadow Step, Shadow Walk: teleports to an empty minion spawn point in the battle zone.
fn teleport(me: EntityId, prompt: &'static str, filters: Vec<Filter>) -> Vec<Frame> {
    vec![
        SelectStep::hex(prompt, Key::ShadowDest, filters).into(),
        Step::PlaceUnit {
            unit: UnitRef::Id(me),
            destination_key: Key::ShadowDest,
            target_hex: None,
        }
        .into(),
    ]
}

fn minion_spawn() -> Filter {
    Filter::SpawnPoint {
        has_spawn_point: true,
        minion_only: true,
    }
}

/// Seeds of Fear, Sprouts of Panic, Blooming Nightmare: moves an enemy who is on a spawn point.
fn seeds_of_fear(radius: i32, distance: i32) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select an enemy unit on a spawn point",
            Key::FearTarget,
            vec![
                Filter::within(radius),
                Filter::enemy(),
                Filter::UnitOnSpawnPoint,
            ],
        )
        .into(),
        SelectStep::hex(
            "Select destination for the target",
            Key::FearDest,
            vec![Filter::MovementPath {
                range: distance,
                unit: UnitRef::Key(Key::FearTarget),
                pass_through: false,
            }],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Key(Key::FearTarget),
            destination_key: Key::FearDest,
            range: distance,
            ..Default::default()
        }
        .into(),
    ]
}

/// Whisper's "Move up to `distance` spaces" (optional), not a movement action.
fn optional_move(me: EntityId, prompt: &'static str, dest: Key, distance: i32) -> [Frame; 2] {
    [
        optional(SelectStep::hex(
            prompt,
            dest,
            vec![Filter::MovementPath {
                range: distance,
                unit: UnitRef::Id(me),
                pass_through: false,
            }],
        )),
        MoveUnit {
            unit: UnitRef::Id(me),
            destination_key: dest,
            range: distance,
            ..Default::default()
        }
        .into(),
    ]
}

/// Crimson Trail, Sanguine Path, Blood Pilgrimage: before the attack, moves 1 tile per empty
/// spawn point in the radius (up to `max_move`).
fn crimson_trail(play: &Play, stats: CardStats, max_move: i32) -> Vec<Frame> {
    let count = count_empty_spawn_points(
        play.game,
        play.st,
        play.hero,
        stats.radius.unwrap_or(0),
        true,
    );
    let distance = count.min(max_move);
    let mut steps = Vec::new();
    if distance > 0 {
        steps.extend(optional_move(
            play.me,
            "Select destination to move to",
            Key::CrimsonDest,
            distance,
        ));
    }
    steps.push(AttackSequence::new(stats.primary_value, 1).into());
    steps
}

/// Cruel Twist, Sealed Fate: swaps with a unit next to you, or with an enemy hero in range
/// with a card in the discard; then moves.
fn cruel_twist(play: &Play, stats: CardStats, distance: i32) -> Vec<Frame> {
    let mut steps = vec![
        SelectStep::unit(
            "Select a unit to swap with",
            Key::SwapTarget,
            vec![Filter::Or(vec![
                Filter::within(1),
                Filter::And(vec![
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Hero),
                    Filter::within(stats.range),
                    has_discard(),
                ]),
            ])],
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(play.me),
            unit_b: UnitRef::Key(Key::SwapTarget),
        }
        .into(),
    ];
    steps.extend(optional_move(
        play.me,
        "Select destination to move to",
        Key::SwapMoveDest,
        distance,
    ));
    steps
}

/// Blood Fury: after the attack, if an enemy hero in the radius has a card in the discard, may repeat
/// once on another target.
fn blood_fury(stats: CardStats) -> Vec<Frame> {
    let damage = stats.primary_value;
    let mut steps = vec![melee_attack(damage, Key::BfVictim1, &[])];
    steps.extend(discard_condition(
        stats.radius.unwrap_or(0),
        Key::BfDiscardCount,
        Key::BfCanRepeat,
    ));
    steps.push(active_if(
        Key::BfCanRepeat,
        MayRepeat {
            prompt: "Repeat attack on a different target? ({}/{} done)",
            ..MayRepeat::once(vec![melee_attack(
                damage,
                Key::BfVictim2,
                &[Key::BfVictim1],
            )])
        },
    ));
    steps
}

/// Blood Frenzy: like Blood Fury, up to 5 repeats, each without repeating the previous targets.
fn blood_frenzy(stats: CardStats) -> Vec<Frame> {
    const VICTIMS: [Key; 6] = [
        Key::BfrVictim1,
        Key::BfrVictim2,
        Key::BfrVictim3,
        Key::BfrVictim4,
        Key::BfrVictim5,
        Key::BfrVictim6,
    ];
    const PROMPTS: [&str; 5] = [
        "Repeat attack? (1/5) ({}/{} done)",
        "Repeat attack? (2/5) ({}/{} done)",
        "Repeat attack? (3/5) ({}/{} done)",
        "Repeat attack? (4/5) ({}/{} done)",
        "Repeat attack? (5/5) ({}/{} done)",
    ];
    let damage = stats.primary_value;
    let mut steps = vec![melee_attack(damage, Key::BfrVictim1, &[])];
    steps.extend(discard_condition(
        stats.radius.unwrap_or(0),
        Key::BfrDiscardCount,
        Key::BfrCanRepeat,
    ));
    for i in 1..6 {
        steps.push(active_if(
            Key::BfrCanRepeat,
            MayRepeat {
                prompt: PROMPTS[i - 1],
                ..MayRepeat::once(vec![melee_attack(damage, VICTIMS[i], &VICTIMS[..i])])
            },
        ));
    }
    steps
}

/// The choice of who was hit (`override_player_id_key`): the target hero answers.
fn victim_choice(victim: Key, choice: Key, labels: [(i64, &'static str); 2]) -> Frame {
    SelectStep {
        override_player: Some(HeroRef::Key(victim)),
        ..SelectStep::number("Choose one", choice, &labels)
    }
    .into()
}

fn enemy_hero_in_range(range: i32, victim: Key) -> Frame {
    SelectStep::unit(
        "Select an enemy hero in range",
        victim,
        vec![
            Filter::within(range),
            Filter::enemy(),
            Filter::UnitType(UnitKind::Hero),
        ],
    )
    .into()
}

fn adjacent_enemy_minion() -> Vec<Filter> {
    vec![
        Filter::within(1),
        Filter::enemy(),
        Filter::UnitType(UnitKind::Minion),
    ]
}

/// Lesser Evil: the enemy hero chooses: discards, or Whisper may defeat an adjacent minion.
fn lesser_evil(play: &Play, stats: CardStats) -> Vec<Frame> {
    vec![
        enemy_hero_in_range(stats.range, Key::LeVictim),
        victim_choice(
            Key::LeVictim,
            Key::LeChoice,
            [
                (1, "Discard a card (if able)"),
                (2, "Opponent may defeat a minion adjacent to them"),
            ],
        ),
        check(Key::LeChoice, Comparison::Eq, 1, Key::LeChoseDiscard),
        active_if(
            Key::LeChoseDiscard,
            Step::ForceDiscard {
                victim_key: Key::LeVictim,
                immunity_source: None,
            },
        ),
        check(Key::LeChoice, Comparison::Eq, 2, Key::LeChoseDefeat),
        active_if(
            Key::LeChoseDefeat,
            optional(SelectStep::unit(
                "Select an adjacent minion to defeat",
                Key::LeMinionTarget,
                adjacent_enemy_minion(),
            )),
        ),
        active_if(
            Key::LeMinionTarget,
            Step::DefeatUnit {
                victim: UnitRef::Key(Key::LeMinionTarget),
                killer: Some(play.me),
                assist_multiplier: 1,
            },
        ),
    ]
}

/// Greater Good: the enemy hero chooses: discards or is defeated, or Whisper defeats up to 3
/// adjacent minions.
fn greater_good(play: &Play, stats: CardStats) -> Vec<Frame> {
    vec![
        enemy_hero_in_range(stats.range, Key::GgVictim),
        victim_choice(
            Key::GgVictim,
            Key::GgChoice,
            [
                (1, "Discard a card, or be defeated"),
                (2, "Opponent defeats up to 3 minions adjacent to them"),
            ],
        ),
        check(Key::GgChoice, Comparison::Eq, 1, Key::GgChoseDiscard),
        active_if(
            Key::GgChoseDiscard,
            Step::ForceDiscardOrDefeat {
                victim_key: Key::GgVictim,
                immunity_source: None,
            },
        ),
        check(Key::GgChoice, Comparison::Eq, 2, Key::GgChoseDefeat),
        active_if(
            Key::GgChoseDefeat,
            MultiSelect::units(
                "Select up to 3 adjacent minions to defeat ({}/{})",
                Key::GgMinionTargets,
                3,
                adjacent_enemy_minion(),
            ),
        ),
        active_if(
            Key::GgChoseDefeat,
            ForEach::new(
                Key::GgMinionTargets,
                Key::GgCurrentMinion,
                vec![
                    Step::DefeatUnit {
                        victim: UnitRef::Key(Key::GgCurrentMinion),
                        killer: Some(play.me),
                        assist_multiplier: 1,
                    }
                    .into(),
                ],
            ),
        ),
    ]
}

/// `_has_ultimate`: the Grim Reaper applies at level 8.
fn has_ultimate(play: &Play) -> bool {
    play.game.heroes[play.hero as usize].ultimate.is_some()
        && play.st.heroes[play.hero as usize].level >= 8
}

/// "Immune to enemy actions this turn."
fn immunity(play: &Play, only_if: Key) -> Frame {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(play.me),
        affects: AffectsFilter::SelfOnly,
    };
    let effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ImmunityEnemyActions,
            scope,
            DurationType::ThisTurn,
        )
    };
    active_if(only_if, create_effect_step(play.card, effect))
}

/// "Retrieve a discarded card" (optional), stored in `card`.
fn retrieve(prompt: &'static str, card: Key, only_if: Key) -> [Frame; 2] {
    [
        active_if(
            only_if,
            optional(SelectStep::card(prompt, card, CardContainer::Discard)),
        ),
        active_if(
            card,
            Step::RetrieveCard {
                card_key: card,
                hero_key: None,
            },
        ),
    ]
}

/// Death Seeker: if an enemy hero in the radius has a card in the discard, chooses: immune this turn,
/// or retrieves a card. With the Grim Reaper, may do the other too.
fn death_seeker(play: &Play, stats: CardStats) -> Vec<Frame> {
    let mut steps: Vec<Frame> = discard_condition(
        stats.radius.unwrap_or(0),
        Key::DsHeroCount,
        Key::DsCondition,
    )
    .into();
    steps.push(active_if(
        Key::DsCondition,
        SelectStep::number(
            "Choose one",
            Key::DsChoice,
            &[
                (1, "Immunity to enemy actions this turn"),
                (2, "Retrieve a discarded card"),
            ],
        ),
    ));
    steps.push(check(
        Key::DsChoice,
        Comparison::Eq,
        1,
        Key::DsChoseImmunity,
    ));
    steps.push(immunity(play, Key::DsChoseImmunity));
    steps.push(check(
        Key::DsChoice,
        Comparison::Eq,
        2,
        Key::DsChoseRetrieval,
    ));
    steps.extend(retrieve(
        "Select a discarded card to retrieve",
        Key::DsRetrievedCard,
        Key::DsChoseRetrieval,
    ));
    if has_ultimate(play) {
        steps.extend(retrieve(
            "Grim Reaper: Also retrieve a discarded card?",
            Key::DsUltRetrievedCard,
            Key::DsChoseImmunity,
        ));
        steps.push(active_if(
            Key::DsChoseRetrieval,
            SelectStep::number(
                "Grim Reaper: Also become immune to enemy actions?",
                Key::DsUltImmunityChoice,
                &[(1, "Yes"), (2, "No")],
            ),
        ));
        steps.push(check(
            Key::DsUltImmunityChoice,
            Comparison::Eq,
            1,
            Key::DsUltWantsImmunity,
        ));
        steps.push(immunity(play, Key::DsUltWantsImmunity));
    }
    steps
}

/// `CardsInContainerFilter(container=DISCARD, max_cards=0)`: hero with an empty discard.
fn empty_discard_hero() -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::cards_in(CardContainer::Discard, None, Some(0)),
    ]
}

fn swift_attack(stats: CardStats, range: i32, victim: Key, filters: Vec<Filter>) -> AttackSequence {
    AttackSequence {
        is_ranged: true,
        target_output_key: Some(victim),
        target_filters: filters,
        ..AttackSequence::new(stats.primary_value, range)
    }
}

/// Swift Justice: chooses: attacks a hero in range with an empty discard (who, if able, moves the
/// whole distance in a straight line with the card they defended with), or an adjacent target. With the Grim
/// Reaper, may do the other too.
fn swift_justice(play: &Play, stats: CardStats) -> Vec<Frame> {
    let mut steps = vec![
        SelectStep::number(
            "Choose one",
            Key::SjChoice,
            &[
                (
                    1,
                    "Target hero in range with empty discard (forced movement)",
                ),
                (2, "Target adjacent unit"),
            ],
        )
        .into(),
        check(Key::SjChoice, Comparison::Eq, 1, Key::SjChoseRanged),
        active_if(
            Key::SjChoseRanged,
            swift_attack(stats, stats.range, Key::SjVictimA, empty_discard_hero()),
        ),
        active_if(
            Key::SjChoseRanged,
            Step::ForceDefenseCardMovement {
                defender_key: Key::SjVictimA,
            },
        ),
        check(Key::SjChoice, Comparison::Eq, 2, Key::SjChoseAdjacent),
        active_if(
            Key::SjChoseAdjacent,
            swift_attack(stats, 1, Key::SjVictimB, Vec::new()),
        ),
    ];
    if has_ultimate(play) {
        steps.push(active_if(
            Key::SjChoseRanged,
            optional(swift_attack(stats, 1, Key::SjUltVictimB, Vec::new())),
        ));
        steps.push(active_if(
            Key::SjChoseAdjacent,
            optional(swift_attack(
                stats,
                stats.range,
                Key::SjUltVictimA,
                empty_discard_hero(),
            )),
        ));
        steps.push(active_if(
            Key::SjUltVictimA,
            Step::ForceDefenseCardMovement {
                defender_key: Key::SjUltVictimA,
            },
        ));
    }
    steps
}

#[derive(Debug)]
pub struct Whisper;

impl HeroEffects for Whisper {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let range = stats.range;
        Some(match id {
            "shadow_step" | "shadow_walk" => teleport(
                play.me,
                "Select an empty spawn point to teleport to",
                vec![
                    Filter::within(range),
                    Filter::empty(),
                    minion_spawn(),
                    Filter::BattleZone,
                ],
            ),
            "creeping_shadow" => teleport(
                play.me,
                "Select destination to teleport to",
                vec![
                    Filter::within(range),
                    Filter::empty(),
                    Filter::Or(vec![
                        Filter::And(vec![minion_spawn(), Filter::BattleZone]),
                        Filter::AdjacentSpawnPoint {
                            is_empty: true,
                            must_not_have: false,
                            battle_zone_only: true,
                            minion_only: true,
                        },
                    ]),
                ],
            ),
            "seeds_of_fear" => seeds_of_fear(stats.radius.unwrap_or(0), 1),
            "sprouts_of_panic" => seeds_of_fear(stats.radius.unwrap_or(0), 2),
            "blooming_nightmare" => seeds_of_fear(stats.radius.unwrap_or(0), 3),
            "crimson_trail" => crimson_trail(play, stats, 1),
            "sanguine_path" => crimson_trail(play, stats, 2),
            "blood_pilgrimage" => crimson_trail(play, stats, 3),
            "cruel_twist" => cruel_twist(play, stats, 2),
            "sealed_fate" => cruel_twist(play, stats, 3),
            "blood_fury" => blood_fury(stats),
            "blood_frenzy" => blood_frenzy(stats),
            "lesser_evil" => lesser_evil(play, stats),
            "greater_good" => greater_good(play, stats),
            "death_seeker" => death_seeker(play, stats),
            "swift_justice" => swift_justice(play, stats),
            // The ultimate is passive: Death Seeker and Swift Justice read it when building the steps.
            "grim_reaper" => Vec::new(),
            _ => return None,
        })
    }
}
