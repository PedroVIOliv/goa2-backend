//! Gydion's effects. Reference: `goa2/scripts/gydion_effects.py`.
//!
//! The spell hero. The 16 school cards (`cantrip`, `lesser_evocation`...) only let you
//! cast one of the spells the school gives (`SPELL_ACCESS_MAP`); `prepare_spells` returns the spent
//! spells to the book; the ultimate (The Archwizard) trades the preparation for a Wish. The 22
//! spells are separate cards (`CardState::Spellbook`/`OutsideSpellbook`) and have their own registry
//! (`spells` in `data/effects.json`): the spell's `shield` repeats the id of another
//! hero's card. The caster can be another hero (NebKher's Mind Grip): the steps use the executor
//! (`play.hero`) and the book's owner (`Game::spellbook_owner`) separately.

use super::prelude::*;
use crate::data::CardState;
use crate::domain::state::CardId;
use crate::engine::end_phase::RespawnMinionAtHex;
use crate::engine::filters::RangeFilter;
use crate::engine::steps::spells::CastSpell;
use crate::engine::steps::{CardContainer, TargetType};
use crate::engine::{HeroRef, UnitRef};

/// `SPELL_ACCESS_MAP`: the spells each school card lets you cast.
fn access(id: &str) -> Option<&'static [&'static str]> {
    Some(match id {
        "cantrip" => &["shocking_grasp", "magic_missile", "expeditious_retreat"],
        "elementary_evocation" => &["burning_hands"],
        "lesser_evocation" => &["burning_hands", "fireball"],
        "greater_evocation" => &["burning_hands", "fireball", "sunburst"],
        "elementary_abjuration" => &["shield"],
        "lesser_abjuration" => &["shield", "banishment"],
        "greater_abjuration" => &["shield", "banishment", "invulnerability"],
        "elementary_enchantment" => &["suggestion"],
        "lesser_enchantment" => &["suggestion", "dominate_person"],
        "greater_enchantment" => &["suggestion", "dominate_person", "power_word_kill"],
        "lesser_necromancy" => &["vampiric_touch", "create_undead"],
        "greater_necromancy" => &["vampiric_touch", "create_undead", "energy_drain"],
        "lesser_conjuration" => &["find_familiar", "dimension_door"],
        "greater_conjuration" => &["find_familiar", "dimension_door", "cloud_kill"],
        "lesser_transmutation" => &["midas_touch", "disintegrate"],
        "greater_transmutation" => &["midas_touch", "disintegrate", "polymorph"],
        _ => return None,
    })
}

/// The book's spells with these ids (`allowed_spell_ids`), as cards of the book's owner.
fn spells_named(play: &Play, ids: &[&str]) -> Vec<CardId> {
    let Some(owner) = play.game.spellbook_owner() else {
        return Vec::new();
    };
    play.game.heroes[owner as usize]
        .spells
        .clone()
        .filter(|&c| ids.contains(&play.game.cards[c as usize].id.as_str()))
        .collect()
}

/// `_outside_spell_count`: the book owner's other spells that are outside it.
fn outside_spell_count(play: &Play) -> i32 {
    let Some(owner) = play.game.spellbook_owner() else {
        return 0;
    };
    play.game.heroes[owner as usize]
        .spells
        .clone()
        .filter(|&c| {
            c != play.card && play.st.cards[c as usize].state == CardState::OutsideSpellbook
        })
        .count() as i32
}

/// `SelectStep(UNIT, [TeamFilter(ENEMY), UnitTypeFilter(HERO), RangeFilter(max_range=max)])`: the
/// candidates "an enemy hero in the radius".
fn enemy_hero_within(max: Option<i32>) -> Vec<Filter> {
    vec![
        Filter::enemy(),
        Filter::UnitType(UnitKind::Hero),
        Filter::range(None, max),
    ]
}

/// `RangeFilter(max_range=max, origin_key=key)`: within `max` tiles of the stored unit.
fn within_unit(min: Option<i32>, max: i32, key: Key) -> Filter {
    Filter::Range(RangeFilter {
        min,
        max: Some(max),
        origin: UnitRef::Key(key),
        ..Default::default()
    })
}

/// `ObstacleFilter(is_obstacle=False, exclude_id_key=key)`.
fn empty_but(key: Key) -> Filter {
    Filter::Obstacle {
        is_obstacle: false,
        exclude: None,
        exclude_key: Some(key),
    }
}

fn attack_on(stats: CardStats, target: Key) -> AttackSequence {
    AttackSequence {
        target_id_key: Some(target),
        ..AttackSequence::new(stats.primary_value, 1)
    }
}

fn shocking_grasp(stats: CardStats) -> Vec<Frame> {
    let (target, destination) = (Key::ShockingGraspTarget, Key::ShockingGraspDestination);
    vec![
        SelectStep::unit(
            "Target an adjacent enemy unit",
            target,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
        attack_on(stats, target).into(),
        active_if(
            target,
            optional(SelectStep::hex(
                "After the attack: You may move the target up to 1 space",
                destination,
                vec![
                    within_unit(None, 1, target),
                    empty_but(target),
                    Filter::MovementPath {
                        range: 1,
                        unit: UnitRef::Key(target),
                        pass_through: false,
                    },
                ],
            )),
        ),
        active_if(
            destination,
            optional(MoveUnit {
                unit: UnitRef::Key(target),
                destination_key: destination,
                range: 1,
                is_movement_action: false,
                ..MoveUnit::default()
            }),
        ),
    ]
}

fn magic_missile(stats: CardStats) -> Vec<Frame> {
    vec![
        AttackSequence {
            is_ranged: true,
            target_filters: vec![Filter::range(Some(2), Some(stats.range))],
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
    ]
}

fn expeditious_retreat(play: &Play, stats: CardStats) -> Vec<Frame> {
    vec![
        MoveSequence {
            force_straight_line: true,
            ..MoveSequence::new(play.hero, stats.primary_value, Key::TargetHex)
        }
        .into(),
    ]
}

fn burning_hands(stats: CardStats) -> Vec<Frame> {
    let (target, victim) = (Key::BurningHandsTarget, Key::BurningHandsDiscardVictim);
    vec![
        SelectStep::unit(
            "Target an adjacent enemy unit",
            target,
            vec![Filter::enemy(), Filter::within(1)],
        )
        .into(),
        active_if(
            target,
            optional(SelectStep::unit(
                "Choose an enemy hero adjacent to the target to discard",
                victim,
                vec![
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Hero),
                    within_unit(Some(1), 1, target),
                ],
            )),
        ),
        active_if(
            victim,
            Step::ForceDiscard {
                victim_key: victim,
                immunity_source: None,
            },
        ),
        attack_on(stats, target).into(),
    ]
}

fn suggestion(stats: CardStats) -> Vec<Frame> {
    let (target, destination) = (Key::SuggestionTarget, Key::SuggestionDestination);
    vec![
        SelectStep::unit(
            "Choose an enemy hero in radius",
            target,
            enemy_hero_within(stats.radius),
        )
        .into(),
        active_if(
            target,
            SelectStep {
                override_player: Some(HeroRef::Key(target)),
                ..SelectStep::hex(
                    "Move exactly 3 spaces in a straight line",
                    destination,
                    vec![
                        within_unit(Some(3), 3, target),
                        Filter::InStraightLineFrom { origin_key: target },
                        Filter::StraightLinePath {
                            origin: None,
                            origin_key: Some(target),
                            pass_through: false,
                        },
                        Filter::empty(),
                        Filter::MovementPath {
                            range: 3,
                            unit: UnitRef::Key(target),
                            pass_through: false,
                        },
                    ],
                )
            },
        ),
        MoveUnit {
            unit: UnitRef::Key(target),
            destination_key: destination,
            range: 3,
            is_movement_action: false,
            force_straight_line: true,
            ..MoveUnit::default()
        }
        .into(),
    ]
}

/// Shield and Invulnerability: "this round" the hero who cast it becomes immune to attacks (basic ones, or
/// those that are not). The effect belongs to the spell: returning to the book cancels it. Casting again does not duplicate it.
fn immunity(play: &Play, basic_only: bool) -> Vec<Frame> {
    let effect = ActiveEffect {
        is_active: true,
        basic_attacks_only: basic_only,
        non_basic_attacks_only: !basic_only,
        ..ActiveEffect::new(
            EffectType::AttackImmunity,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisRound,
        )
    };
    vec![create_effect_step(play.card, effect)]
}

fn vampiric_touch(stats: CardStats) -> Vec<Frame> {
    let retrieval = Key::VampiricTouchRetrieval;
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        optional(SelectStep::card(
            "After the attack: You may retrieve a card",
            retrieval,
            CardContainer::Discard,
        )),
        active_if(
            retrieval,
            Step::RetrieveCard {
                card_key: retrieval,
                hero_key: None,
            },
        ),
    ]
}

fn fireball(stats: CardStats) -> Vec<Frame> {
    // No friend next to the target (`CountMatchFilter(min_count=0, max_count=0)`).
    let isolated_from_friendlies = Filter::CountMatch {
        sub_filters: vec![
            Filter::friendly(),
            Filter::Range(RangeFilter {
                min: Some(1),
                max: Some(1),
                origin_hex_key: Some(Key::CmfOriginHex),
                ..Default::default()
            }),
        ],
        min_count: 0,
        max_count: Some(0),
        include_tokens: false,
    };
    vec![
        AttackSequence {
            is_ranged: true,
            target_filters: vec![
                Filter::range(Some(2), Some(stats.range)),
                isolated_from_friendlies,
            ],
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
    ]
}

fn create_undead(play: &Play, stats: CardStats) -> Vec<Frame> {
    vec![
        RespawnMinionAtHex::lane_bound(
            play.game.heroes[play.hero as usize].team,
            vec![
                Filter::SpawnPointTeam { friendly: true },
                Filter::BattleZone,
                Filter::empty(),
                Filter::within(stats.range),
            ],
        )
        .into(),
    ]
}

/// Midas Touch: half (rounded down) of the other spells outside the book, in coins.
fn midas_touch(play: &Play) -> Vec<Frame> {
    let coins = outside_spell_count(play) / 2;
    if coins == 0 {
        return Vec::new();
    }
    vec![
        Step::SetContextFlag {
            key: Key::MidasTouchCaster,
            value: Val::Entity(play.me),
        }
        .into(),
        Step::GainCoins {
            hero_key: Key::MidasTouchCaster,
            amount: coins as u8,
        }
        .into(),
    ]
}

fn disintegrate() -> Vec<Frame> {
    let (target, is_token) = (Key::DisintegrateTarget, Key::DisintegrateIsToken);
    vec![
        SelectStep::new(
            TargetType::UnitOrToken,
            "Remove an adjacent token or enemy melee/ranged minion",
            target,
            vec![
                Filter::within(1),
                Filter::Or(vec![
                    Filter::UnitType(UnitKind::Token),
                    Filter::And(vec![
                        Filter::UnitType(UnitKind::Minion),
                        Filter::enemy(),
                        Filter::MinionTypes(&[MinionType::Melee, MinionType::Ranged]),
                    ]),
                ]),
            ],
        )
        .into(),
        Step::CheckUnitFilters {
            unit_key: target,
            filters: vec![Filter::UnitType(UnitKind::Token)],
            output_key: is_token,
        }
        .into(),
        active_if(
            is_token,
            Step::RemoveToken {
                token: UnitRef::Key(target),
            },
        ),
        skip_if(
            is_token,
            Step::RemoveUnit {
                unit: UnitRef::Key(target),
            },
        ),
    ]
}

fn dominate_person(play: &Play, stats: CardStats) -> Vec<Frame> {
    let (hero, victim) = (Key::DominatePersonHero, Key::DominatePersonMinion);
    vec![
        SelectStep::unit(
            "Choose an enemy hero in radius",
            hero,
            enemy_hero_within(stats.radius),
        )
        .into(),
        active_if(
            hero,
            SelectStep::unit(
                "Defeat an enemy minion adjacent to that hero",
                victim,
                vec![
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Minion),
                    Filter::range(None, stats.radius),
                    Filter::AdjacencyToContext { target_key: hero },
                ],
            ),
        ),
        Step::DefeatUnit {
            victim: UnitRef::Key(victim),
            killer: Some(play.me),
            assist_multiplier: 1,
        }
        .into(),
    ]
}

fn find_familiar(play: &Play, stats: CardStats) -> Vec<Frame> {
    let destination = Key::FindFamiliarDestination;
    vec![
        SelectStep::hex(
            "Place your Familiar in radius",
            destination,
            vec![Filter::range(None, stats.radius), Filter::empty()],
        )
        .into(),
        PlaceToken::new(TokenType::Familiar, destination).into(),
        Step::RemovePreparedSpells {
            caster: play.hero,
            max: 3,
            removed: Vec::new(),
        }
        .into(),
    ]
}

fn dimension_door(play: &Play, stats: CardStats) -> Vec<Frame> {
    let destination = Key::DimensionDoorDestination;
    let radius = stats.radius.unwrap_or(0) + outside_spell_count(play);
    vec![
        SelectStep::hex(
            Prompt::with("Place yourself exactly {} spaces away", &[V::Int(radius)]),
            destination,
            vec![Filter::range(Some(radius), Some(radius)), Filter::empty()],
        )
        .into(),
        Step::PlaceUnit {
            unit: UnitRef::Id(play.me),
            destination_key: destination,
            target_hex: None,
        }
        .into(),
    ]
}

fn banishment(stats: CardStats) -> Vec<Frame> {
    let (target, destination) = (Key::BanishmentTarget, Key::BanishmentDestination);
    vec![
        SelectStep::new(
            TargetType::UnitOrToken,
            "Choose an adjacent unit or token",
            target,
            vec![Filter::within(1), Filter::CanBePlacedByActor],
        )
        .into(),
        active_if(
            target,
            SelectStep::hex(
                "Place it in an empty space in radius",
                destination,
                vec![Filter::range(None, stats.radius), empty_but(target)],
            ),
        ),
        Step::PlaceUnit {
            unit: UnitRef::Key(target),
            destination_key: destination,
            target_hex: None,
        }
        .into(),
    ]
}

fn sunburst(play: &Play, stats: CardStats) -> Vec<Frame> {
    let removed = outside_spell_count(play);
    let range = stats.range + removed;
    vec![
        AttackSequence {
            is_ranged: true,
            target_filters: vec![Filter::range(Some(range), Some(range))],
            ..AttackSequence::new(stats.primary_value + removed, range)
        }
        .into(),
    ]
}

fn energy_drain(play: &Play, stats: CardStats) -> Vec<Frame> {
    let victim = Key::EnergyDrainVictim;
    vec![
        SelectStep::unit(
            "Choose an enemy hero in range",
            victim,
            enemy_hero_within(Some(stats.range)),
        )
        .into(),
        Step::ForceDiscardKind {
            victim_key: victim,
            basic: false,
        }
        .into(),
        Step::RestoreSpentLifeCounter {
            hero: play.hero,
            amount: 1,
        }
        .into(),
    ]
}

fn cloud_kill(stats: CardStats) -> Vec<Frame> {
    let victim = Key::CloudKillVictim;
    vec![
        SelectStep::unit(
            "Choose an enemy hero in radius",
            victim,
            enemy_hero_within(stats.radius),
        )
        .into(),
        Step::ForceDiscardKind {
            victim_key: victim,
            basic: true,
        }
        .into(),
    ]
}

fn power_word_kill(play: &Play, stats: CardStats) -> Vec<Frame> {
    let victim = Key::PowerWordKillVictim;
    let mut filters = enemy_hero_within(stats.radius);
    filters.push(Filter::cards_in(CardContainer::Hand, None, Some(0)));
    vec![
        SelectStep::unit(
            "Defeat an enemy hero in radius with no cards in hand",
            victim,
            filters,
        )
        .into(),
        Step::DefeatUnit {
            victim: UnitRef::Key(victim),
            killer: Some(play.me),
            assist_multiplier: 1,
        }
        .into(),
    ]
}

fn polymorph(stats: CardStats) -> Vec<Frame> {
    let (hero, swap) = (Key::PolymorphHero, Key::PolymorphSwapTarget);
    vec![
        SelectStep::unit(
            "Choose an enemy hero in radius",
            hero,
            enemy_hero_within(stats.radius),
        )
        .into(),
        active_if(
            hero,
            SelectStep::new(
                TargetType::UnitOrToken,
                "Choose a token or enemy minion in radius",
                swap,
                vec![
                    Filter::range(None, stats.radius),
                    Filter::Or(vec![
                        Filter::UnitType(UnitKind::Token),
                        Filter::And(vec![Filter::UnitType(UnitKind::Minion), Filter::enemy()]),
                    ]),
                ],
            ),
        ),
        Step::SwapUnits {
            unit_a: UnitRef::Key(hero),
            unit_b: UnitRef::Key(swap),
        }
        .into(),
    ]
}

/// Wish. Cast by the Wish sequence (which already counted), only chooses another spell; otherwise
/// it opens the sequence, which counts and chooses.
fn wish(play: &Play) -> Vec<Frame> {
    let counted = matches!(
        play.st.ctx.get(Key::WishCastCountedCaster),
        Some(Val::Entity(e)) if *e == play.me
    );
    if !counted {
        return vec![
            Step::WishSequence {
                caster: play.hero,
                started: false,
                required: 3,
                perform_wish_action: false,
            }
            .into(),
        ];
    }
    let allowed = play
        .game
        .spellbook_owner()
        .map(|owner| {
            crate::engine::steps::spells::prepared(play.game, play.st, owner)
                .into_iter()
                .filter(|&c| play.game.cards[c as usize].id != "wish")
                .collect()
        })
        .unwrap_or_default();
    vec![
        Step::CastSpell(Box::new(CastSpell {
            allowed,
            caster: play.hero,
        }))
        .into(),
    ]
}

fn prepare_spells(play: &Play) -> Vec<Frame> {
    vec![
        Step::CheckPassiveAbilities {
            trigger: Trigger::BeforePrepareSpellbook,
            hero: Some(play.hero),
        }
        .into(),
        skip_if(Key::ArchwizardReplacedPrepare, Step::PrepareSpellbook),
    ]
}

#[derive(Debug)]
pub struct Gydion;

impl HeroEffects for Gydion {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        if let Some(spells) = access(id) {
            return Some(vec![
                Step::CastSpell(Box::new(CastSpell {
                    allowed: spells_named(play, spells),
                    caster: play.hero,
                }))
                .into(),
            ]);
        }
        Some(match id {
            "prepare_spells" => prepare_spells(play),
            // The ultimate is just the passive (`passive_steps`).
            "the_archwizard" => Vec::new(),
            "shocking_grasp" => shocking_grasp(stats),
            "magic_missile" => magic_missile(stats),
            "expeditious_retreat" => expeditious_retreat(play, stats),
            "burning_hands" => burning_hands(stats),
            "suggestion" => suggestion(stats),
            "shield" => immunity(play, true),
            "vampiric_touch" => vampiric_touch(stats),
            "fireball" => fireball(stats),
            "create_undead" => create_undead(play, stats),
            "midas_touch" => midas_touch(play),
            "disintegrate" => disintegrate(),
            "dominate_person" => dominate_person(play, stats),
            "find_familiar" => find_familiar(play, stats),
            "dimension_door" => dimension_door(play, stats),
            "banishment" => banishment(stats),
            "sunburst" => sunburst(play, stats),
            "energy_drain" => energy_drain(play, stats),
            "cloud_kill" => cloud_kill(stats),
            "invulnerability" => immunity(play, false),
            "power_word_kill" => power_word_kill(play, stats),
            "polymorph" => polymorph(stats),
            "wish" => wish(play),
            _ => return None,
        })
    }

    /// The Archwizard: "whenever you would put spells in the book, you may cast the Wish instead".
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        (id == "the_archwizard" && trigger == Trigger::BeforePrepareSpellbook).then(|| {
            vec![
                Step::SetContextFlag {
                    key: Key::ArchwizardReplacedPrepare,
                    value: Val::Bool(true),
                }
                .into(),
                Step::CastSpell(Box::new(CastSpell {
                    allowed: spells_named(play, &["wish"]),
                    caster: play.hero,
                }))
                .into(),
            ]
        })
    }

    fn should_offer_passive(&self, id: &str, play: &Play, trigger: Trigger) -> Option<bool> {
        if id != "the_archwizard" {
            return None;
        }
        let (game, st) = (play.game, play.st);
        if trigger != Trigger::BeforePrepareSpellbook || st.current_actor != Some(play.me) {
            return Some(false);
        }
        // `context.get("performing_card_id") or context.get("current_card_id")`.
        let performing = [Key::PerformingCardId, Key::CurrentCardId]
            .into_iter()
            .find_map(|k| st.ctx.get(k).filter(|v| v.truthy()));
        if !matches!(performing, Some(&Val::Card(c)) if game.cards[c as usize].id == "prepare_spells")
        {
            return Some(false);
        }
        // The only requirement is for the Wish to be in the book to be cast: spending spells before does not
        // matter.
        let Some(owner) = game.spellbook_owner() else {
            return Some(false);
        };
        Some(
            crate::engine::steps::spells::prepared(game, st, owner)
                .into_iter()
                .any(|c| game.cards[c as usize].id == "wish"),
        )
    }
}
