//! Tali's effects. Reference: `goa2/scripts/tali_effects.py`.
//!
//! Ice tokens (a -1 initiative aura on adjacent enemy heroes) and the Totem (protects adjacent
//! allied minions, spending the token), simultaneous displacements in one direction, winter
//! weapons, the spirits (range or adjacent attacks), retrieving cards, Commune with Spirits
//! (naming a color and redoing the action of a discarded card), Ice Blast and the ultimate Reign of
//! Winter (after an Ice Blast that defeats a minion, an enemy hero discards a color).

use super::prelude::*;
use crate::data::{CardState, Stat};
use crate::domain::rules_version;
use crate::domain::state::Game;
use crate::engine::context::Ctx;
use crate::engine::steps::utility::target_defeated_in_attack;

/// The labels of "Choose a direction" (`_DIRECTION_LABELS`).
const DIRECTION_LABELS: [(i64, &str); 6] = [
    (0, "NE"),
    (1, "E"),
    (2, "SE"),
    (3, "SW"),
    (4, "W"),
    (5, "NW"),
];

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

/// `_place_ice_steps`: up to `count` Ice tokens in the radius (each only if the previous one was
/// chosen), with the -1 initiative aura on enemy heroes next to it.
fn place_ice(count: usize, radius: i32) -> Vec<Frame> {
    const HEXES: [Key; 3] = [Key::TaliIceHex0, Key::TaliIceHex1, Key::TaliIceHex2];
    const TOKENS: [Key; 3] = [Key::TaliIceToken0, Key::TaliIceToken1, Key::TaliIceToken2];
    let mut steps = Vec::new();
    for i in 0..count {
        let select = optional(SelectStep::hex(
            "Select a space for an Ice token",
            HEXES[i],
            vec![Filter::within(radius), Filter::empty()],
        ));
        steps.push(if i == 0 {
            select
        } else {
            active_if(HEXES[i - 1], select)
        });
        steps.push(active_if(
            HEXES[i],
            PlaceToken {
                output_key: Some(TOKENS[i]),
                ..PlaceToken::new(TokenType::Ice, HEXES[i])
            },
        ));
        let aura = ActiveEffect {
            stat_type: Some(Stat::Initiative),
            stat_value: -1,
            ..ActiveEffect::new(
                EffectType::AreaStatModifier,
                EffectScope {
                    shape: Shape::Adjacent,
                    range: 0,
                    origin: None,
                    affects: AffectsFilter::EnemyHeroes,
                },
                DurationType::Passive,
            )
        };
        steps.push(active_if(
            TOKENS[i],
            crate::engine::active::create_token_effect_step(TOKENS[i], aura),
        ));
    }
    steps
}

/// `_totem_steps`: the Totem in the radius and the protection of the allied minions next to it, which spends the
/// token (`sacrifice_origin_token`) in place of the defeat.
fn totem(range: i32, immune: bool, protected: &[MinionType]) -> Vec<Frame> {
    let protection = ActiveEffect {
        protected_minion_types: protected.iter().copied().collect(),
        sacrifice_origin_token: true,
        ..ActiveEffect::new(
            EffectType::MinionProtection,
            EffectScope {
                shape: Shape::Adjacent,
                range: 0,
                origin: None,
                affects: AffectsFilter::FriendlyUnits,
            },
            DurationType::Passive,
        )
    };
    vec![
        SelectStep::hex(
            "Select a space for the Totem token",
            Key::TaliTotemHex,
            vec![Filter::within(range), Filter::empty()],
        )
        .into(),
        PlaceToken {
            output_key: Some(Key::TaliTotemToken),
            immune,
            ..PlaceToken::new(TokenType::Totem, Key::TaliTotemHex)
        }
        .into(),
        active_if(
            Key::TaliTotemToken,
            crate::engine::active::create_token_effect_step(Key::TaliTotemToken, protection),
        ),
    ]
}

/// `_directional_shift_steps`: chooses the direction and shifts the enemies in the radius one tile.
fn directional_shift(direction_key: Key, radius: i32) -> Vec<Frame> {
    vec![
        SelectStep::number("Choose a direction", direction_key, &DIRECTION_LABELS).into(),
        Step::DirectionalMoveUnits {
            direction_key,
            radius,
        }
        .into(),
    ]
}

/// Cold Snap, Snowstorm and Blizzard. Blizzard coming from the discard also repeats the shift,
/// once and if wanted, at the end of the turn (a DELAYED_TRIGGER, so the repeat applies against the
/// board at the end of the turn).
fn shift_card(id: &str, play: &Play, radius: i32) -> Vec<Frame> {
    let key = match id {
        "cold_snap" => Key::ColdSnapDirection,
        "snowstorm" => Key::SnowstormDirection,
        _ => Key::BlizzardDirection,
    };
    let mut steps = directional_shift(key, radius);
    if id == "blizzard" && play.st.cards[play.card as usize].state == CardState::Discard {
        let effect = ActiveEffect {
            is_active: true,
            finishing_steps: vec![
                MayRepeat {
                    prompt: "Repeat Blizzard? ({}/{} done)",
                    ..MayRepeat::once(directional_shift(Key::BlizzardRepeatDirection, radius))
                }
                .into(),
            ],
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
        steps.push(create_effect_step(play.card, effect));
    }
    steps
}

/// Winter Dagger, Spear and Scepter: adjacent attack; +3 if the card does not come from the discard.
fn winter_weapon(play: &Play, stats: CardStats) -> Vec<Frame> {
    let bonus = if play.st.cards[play.card as usize].state == CardState::Discard {
        0
    } else {
        3
    };
    vec![
        AttackSequence {
            target_filters: vec![Filter::within(1)],
            ..AttackSequence::new(stats.primary_value + bonus, 1)
        }
        .into(),
    ]
}

/// The keys of a spirit (`f"{card.id}_..."`): those of the second attack only exist on the Bear.
struct SpiritKeys {
    choice: Key,
    range_first: Key,
    adjacent_first: Key,
    range_target: Key,
    adjacent_target: Key,
    targets: Key,
    /// (`range_second`, `adjacent_second`, `range_second_target`, `adjacent_second_target`).
    second: Option<[Key; 4]>,
}

const WOLF: SpiritKeys = SpiritKeys {
    choice: Key::SpiritWolfChoice,
    range_first: Key::SpiritWolfRangeFirst,
    adjacent_first: Key::SpiritWolfAdjacentFirst,
    range_target: Key::SpiritWolfRangeTarget,
    adjacent_target: Key::SpiritWolfAdjacentTarget,
    targets: Key::SpiritWolfTargets,
    second: None,
};

const BEAR: SpiritKeys = SpiritKeys {
    choice: Key::SpiritBearChoice,
    range_first: Key::SpiritBearRangeFirst,
    adjacent_first: Key::SpiritBearAdjacentFirst,
    range_target: Key::SpiritBearRangeTarget,
    adjacent_target: Key::SpiritBearAdjacentTarget,
    targets: Key::SpiritBearTargets,
    second: Some([
        Key::SpiritBearRangeSecond,
        Key::SpiritBearAdjacentSecond,
        Key::SpiritBearRangeSecondTarget,
        Key::SpiritBearAdjacentSecondTarget,
    ]),
};

/// `_spirit_attack_steps`: chooses the target (option 1 applies to any enemy in range, option 2
/// only to an adjacent enemy hero; never one already attacked), attacks and records it.
fn spirit_attack(
    option: u8,
    damage: i32,
    range: i32,
    ranged: bool,
    (active_key, target_key, targets_key): (Key, Key, Key),
) -> Vec<Frame> {
    let exclude = Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![targets_key],
    };
    let (prompt, filters) = if option == 1 {
        (
            "Select a unit in range",
            vec![Filter::enemy(), Filter::within(range), exclude],
        )
    } else {
        (
            "Select an adjacent enemy hero",
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(1),
                exclude,
            ],
        )
    };
    vec![
        active_if(active_key, SelectStep::unit(prompt, target_key, filters)),
        active_if(
            target_key,
            AttackSequence {
                is_ranged: ranged,
                target_id_key: Some(target_key),
                ..AttackSequence::new(damage, if option == 1 { range } else { 1 })
            },
        ),
        active_if(
            target_key,
            Step::RecordTarget {
                input_key: target_key,
                output_list_key: targets_key,
            },
        ),
    ]
}

/// `_spirit_choice_steps`: chooses the mode (range or adjacent; from the discard, only adjacent). The Bear
/// can, if wanted, also resolve the other attack.
fn spirit_choice(play: &Play, stats: CardStats, keys: &SpiritKeys) -> Vec<Frame> {
    let card = &play.game.cards[play.card as usize];
    let has_range_option = play.st.cards[play.card as usize].state != CardState::Discard;
    let ranged = card.is_ranged;
    let (damage, range) = (stats.primary_value, stats.range);
    let labels: &[(i64, &str)] = if has_range_option {
        &[
            (1, "Target a unit in range"),
            (2, "Target an adjacent enemy hero"),
        ]
    } else {
        &[(2, "Target an adjacent enemy hero")]
    };
    let mut steps: Vec<Frame> = vec![
        SelectStep::number("Choose Spirit attack mode", keys.choice, labels).into(),
        equals(keys.choice, 1, keys.range_first),
        equals(keys.choice, 2, keys.adjacent_first),
    ];
    steps.extend(spirit_attack(
        1,
        damage,
        range,
        ranged,
        (keys.range_first, keys.range_target, keys.targets),
    ));
    steps.extend(spirit_attack(
        2,
        damage,
        range,
        ranged,
        (keys.adjacent_first, keys.adjacent_target, keys.targets),
    ));
    if let (
        Some(
            [
                range_second,
                adjacent_second,
                range_second_target,
                adjacent_second_target,
            ],
        ),
        true,
    ) = (keys.second, has_range_option)
    {
        steps.push(equals(keys.choice, 2, range_second));
        steps.push(equals(keys.choice, 1, adjacent_second));
        let mut other = spirit_attack(
            1,
            damage,
            range,
            ranged,
            (range_second, range_second_target, keys.targets),
        );
        other.extend(spirit_attack(
            2,
            damage,
            range,
            ranged,
            (adjacent_second, adjacent_second_target, keys.targets),
        ));
        steps.push(
            MayRepeat {
                prompt: "Resolve the other Spirit Bear attack? ({}/{} done)",
                ..MayRepeat::once(other)
            }
            .into(),
        );
    }
    steps
}

/// `_friendly_retrieve_steps`: an allied hero in the radius, with a card in the discard, retrieves one.
fn friendly_retrieve(radius: i32, ally_key: Key, card_key: Key) -> Vec<Frame> {
    vec![
        optional(SelectStep::unit(
            "Select a friendly hero with a discarded card",
            ally_key,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::friendly(),
                Filter::within(radius),
                Filter::cards_in(CardContainer::Discard, Some(1), None),
            ],
        )),
        active_if(
            ally_key,
            SelectStep {
                context_hero: Some(HeroRef::Key(ally_key)),
                override_player: Some(HeroRef::Key(ally_key)),
                ..SelectStep::card(
                    "Select a card to retrieve",
                    card_key,
                    CardContainer::Discard,
                )
            },
        ),
        active_if(
            card_key,
            Step::RetrieveCard {
                card_key,
                hero_key: Some(ally_key),
            },
        ),
    ]
}

/// Commune with Spirits: an allied hero names a color; Tali may discard a card of that color
/// from hand and redoes the primary action of a discarded card of the color.
fn commune_with_spirits(play: &Play) -> Vec<Frame> {
    let hero = play.hero;
    vec![
        SelectStep::unit(
            "Select a friendly hero to name a color",
            Key::CommuneHero,
            vec![Filter::UnitType(UnitKind::Hero), Filter::friendly()],
        )
        .into(),
        Step::ChooseCardColor {
            output_key: Key::CommuneColor,
            player_key: Some(Key::CommuneHero),
            prompt: "Name a card color",
        }
        .into(),
        optional(SelectStep {
            card_color_key: Some(Key::CommuneColor),
            ..SelectStep::card(
                "You may discard a card of the named color",
                Key::CommuneDiscardCard,
                CardContainer::Hand,
            )
        }),
        // The discard only runs if Tali chose a card; the next choice may still use the
        // card that was just discarded.
        active_if(
            Key::CommuneDiscardCard,
            Step::DiscardCard {
                card: CardRef::Key(Key::CommuneDiscardCard),
                hero: HeroRef::Id(hero),
            },
        ),
        SelectStep {
            card_color_key: Some(Key::CommuneColor),
            ..SelectStep::card(
                "Select a discarded card of the named color to perform",
                Key::CommunePerformCard,
                CardContainer::Discard,
            )
        }
        .into(),
        active_if(
            Key::CommunePerformCard,
            Step::PerformPrimaryAction {
                card_key: Key::CommunePerformCard,
                hero: Some(hero),
                exclude_target_key: None,
            },
        ),
    ]
}

/// Ice Blast: adjacent attack; with the defense's color, another enemy hero in the radius discards a
/// card of it.
///
/// Before `TARGET_DEFEAT_LOG` the target was kept under the shared `victim_id`.
fn ice_blast(play: &Play, stats: CardStats) -> Vec<Frame> {
    let victim = ice_blast_victim(play.game);
    vec![
        AttackSequence {
            target_filters: vec![Filter::within(1)],
            target_output_key: Some(victim),
            ..AttackSequence::new(stats.primary_value, 1)
        }
        .into(),
        active_if(
            Key::DefenseCardColor,
            optional(SelectStep::unit(
                "Select another enemy hero to discard the matching color",
                Key::IceBlastDiscardHero,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(stats.radius.unwrap_or(0)),
                    Filter::ExcludeIdentity {
                        exclude_self: false,
                        exclude_keys: vec![victim],
                    },
                ],
            )),
        ),
        active_if(
            Key::IceBlastDiscardHero,
            Step::ForceDiscardByColor {
                victim_key: Key::IceBlastDiscardHero,
                color: None,
                color_key: Some(Key::DefenseCardColor),
                output_key: Key::CardToDiscard,
            },
        ),
    ]
}

/// The key that holds Ice Blast's target.
fn ice_blast_victim(game: &Game) -> Key {
    if game.rules_since(rules_version::TARGET_DEFEAT_LOG) {
        Key::IceBlastVictim
    } else {
        Key::VictimId
    }
}

/// Reign of Winter before `TARGET_DEFEAT_LOG`: the last combat was not blocked (`block_succeeded` is
/// `False`, not just missing), its target is the last minion defeated and still known to the game.
#[cold]
#[inline(never)]
fn last_target_was_defeated_minion(ctx: &Ctx, is_minion: impl Fn(EntityId) -> bool) -> bool {
    if ctx.some(Key::BlockSucceeded) != Some(&Val::Bool(false)) {
        return false;
    }
    let Some(target) = ctx.entity(Key::LastCombatTarget) else {
        return false;
    };
    ctx.entity(Key::LastDefeatedMinionId) == Some(target) && is_minion(target)
}

/// Tali's cards.
#[derive(Debug)]
pub struct Tali;

impl HeroEffects for Tali {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let radius = stats.radius.unwrap_or(0);
        let steps = match id {
            "glacial_barrier" => place_ice(1, radius),
            "wall_of_frost" => place_ice(2, radius),
            "pack_ice" => place_ice(3, radius),
            "ancestral_totem" => totem(stats.range, false, &[MinionType::Melee]),
            "venerated_totem" => totem(stats.range, true, &[]),
            "cold_snap" | "snowstorm" | "blizzard" => shift_card(id, play, radius),
            "winter_dagger" | "winter_spear" | "winter_scepter" => winter_weapon(play, stats),
            "spirit_wolf" => spirit_choice(play, stats, &WOLF),
            "spirit_bear" => spirit_choice(play, stats, &BEAR),
            "guardian_spirit" => {
                let mut steps =
                    friendly_retrieve(radius, Key::GuardianSpiritAlly, Key::GuardianSpiritAllyCard);
                if play.st.cards[play.card as usize].state == CardState::Discard {
                    steps.extend([
                        Step::SetContextFlag {
                            key: Key::GuardianSpiritSelfCard,
                            value: Val::Card(play.card),
                        }
                        .into(),
                        Step::RetrieveCard {
                            card_key: Key::GuardianSpiritSelfCard,
                            hero_key: None,
                        }
                        .into(),
                    ]);
                }
                steps
            }
            "warrior_spirit" => {
                let mut steps =
                    friendly_retrieve(radius, Key::WarriorSpiritAlly, Key::WarriorSpiritAllyCard);
                if play.st.cards[play.card as usize].state == CardState::Discard {
                    steps.extend([
                        optional(SelectStep::card(
                            "Select one of your discarded cards to retrieve",
                            Key::WarriorSpiritSelfCard,
                            CardContainer::Discard,
                        )),
                        active_if(
                            Key::WarriorSpiritSelfCard,
                            Step::RetrieveCard {
                                card_key: Key::WarriorSpiritSelfCard,
                                hero_key: None,
                            },
                        ),
                    ]);
                }
                steps
            }
            "commune_with_spirits" => commune_with_spirits(play),
            "ice_blast" => ice_blast(play, stats),
            // The ultimate is passive.
            "reign_of_winter" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// Reign of Winter: only after an Ice Blast that defeated the target minion (Python asks
    /// via `hasattr(target, "value")`, which only the minion has).
    fn should_offer_passive(&self, id: &str, play: &Play, trigger: Trigger) -> Option<bool> {
        if id != "reign_of_winter" {
            return None;
        }
        if trigger != Trigger::AfterAttack {
            return Some(false);
        }
        let ctx = &play.st.ctx;
        let is_ice_blast = matches!(
            ctx.some(Key::AttackCardId),
            Some(Val::Card(c)) if play.game.cards[*c as usize].effect_id == "ice_blast"
        );
        let is_minion = |t: EntityId| {
            matches!(
                play.st.entities[t as usize].kind,
                crate::domain::state::EntityKind::Minion { .. }
            )
        };
        if !play.game.rules_since(rules_version::TARGET_DEFEAT_LOG) {
            return Some(is_ice_blast && last_target_was_defeated_minion(ctx, is_minion));
        }
        let minion = ctx.entity(Key::IceBlastVictim).is_some_and(is_minion);
        Some(
            is_ice_blast
                && minion
                && target_defeated_in_attack(play.st, Key::IceBlastVictim, false),
        )
    }

    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "reign_of_winter" {
            return None;
        }
        if trigger != Trigger::AfterAttack {
            return Some(Vec::new());
        }
        let radius = super::compute_card_stats(play.game, play.st, play.me, play.card)
            .radius
            .unwrap_or(0);
        Some(vec![
            // The hero first: naming the color only makes sense with someone in the radius to discard.
            optional(SelectStep::unit(
                "Select an enemy hero in radius",
                Key::ReignVictim,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(radius),
                ],
            )),
            active_if(
                Key::ReignVictim,
                Step::ChooseCardColor {
                    output_key: Key::ReignColor,
                    player_key: None,
                    prompt: "Choose a color for Reign of Winter",
                },
            ),
            active_if(
                Key::ReignVictim,
                Step::ForceDiscardByColor {
                    victim_key: Key::ReignVictim,
                    color: None,
                    color_key: Some(Key::ReignColor),
                    output_key: Key::CardToDiscard,
                },
            ),
        ])
    }
}
