//! Snorri's effects. Reference: `goa2/scripts/snorri_effects.py`.
//!
//! The own mechanic is the 4 runes that Inscribe the Runes places under the turn's 4 times
//! (`HeroState::rune_slots`). A rune is active while it sits under the turn the turn is on
//! (`active_runes`), and the ultimate's passive (Rune Mastery) adds a second one. Every other
//! Snorri card decides what it does when building the steps, from the active runes.

use super::prelude::*;
use crate::data::{CardState, Rune};
use crate::domain::rules_version;
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::engine::filters::UnitKind;
use crate::engine::steps::runes::ChooseRune;

/// The active runes of a card: one bit per rune.
#[derive(Copy, Clone)]
struct Active(u8);

impl Active {
    fn has(self, rune: Rune) -> bool {
        self.0 & (1 << rune as u8) != 0
    }
}

/// `active_runes`: the rune under the turn's slot, read from the runes of the card's OWNER (a
/// Snorri card played by another hero sees his runes, not those of whoever plays), plus those Rune
/// Mastery stored in the context (`snorri_ult_rune_action` and `_defense`).
fn active_runes(play: &Play) -> Active {
    let mut bits = 0u8;
    let owner: Option<u8> = play.game.card_owner(play.card);
    if let Some(slots) = owner.and_then(|h| play.st.heroes[h as usize].rune_slots)
        && let Some(rune) = slot_rune(&slots, play.st.turn)
    {
        bits |= 1 << rune as u8;
    }
    for key in [Key::SnorriUltRuneAction, Key::SnorriUltRuneDefense] {
        if let Some(Val::Rune(rune)) = play.st.ctx.some(key) {
            bits |= 1 << *rune as u8;
        }
    }
    Active(bits)
}

/// `bool(active_runes(state, card, {}))`: only the turn's rune, without those of the context.
pub(super) fn turn_rune_active(game: &Game, st: &State, card: CardId) -> bool {
    game.card_owner(card)
        .and_then(|h| st.heroes[h as usize].rune_slots)
        .is_some_and(|slots| slot_rune(&slots, st.turn).is_some())
}

/// `rune_slots.get(state.turn)`: the turns go from 1 to 4.
fn slot_rune(slots: &[Rune; 4], turn: u8) -> Option<Rune> {
    (1..=4).contains(&turn).then(|| slots[turn as usize - 1])
}

fn flag(key: Key, value: bool) -> Frame {
    Step::SetContextFlag {
        key,
        value: Val::Bool(value),
    }
    .into()
}

fn condition(input_key: Key, operator: Comparison, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator,
        threshold,
        output_key,
    }
    .into()
}

/// `ExcludeIdentityFilter(exclude_self=False, exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![key],
    }
}

/// "Immune to enemy actions this turn" (the Oath defense that blocked; Hidden and Deep
/// Passage with the Anvil rune).
fn immunity(play: &Play) -> Frame {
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
    create_effect_step(play.card, effect)
}

/// `_optional_move_one_space` and `_optional_move`: "may move up to N spaces" (effect, not
/// movement action): the optional tile choice and the `MoveUnitStep` that only runs if there was a choice.
fn optional_move(me: EntityId, distance: i32, prompt: Prompt, key: Key) -> Vec<Frame> {
    vec![
        optional(SelectStep::hex(
            prompt,
            key,
            vec![
                Filter::within(distance),
                Filter::MovementPath {
                    range: distance,
                    unit: UnitRef::Id(me),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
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

/// How much each Oath rune blocks (`rune_blocks`).
#[derive(Copy, Clone)]
enum Blocks {
    Basic,
    Melee,
    Ranged,
    NonBasic,
}

/// `OathEffect.rune_blocks`, per card: Fortitude adds the Bird to Endurance, Perseverance adds
/// the Anvil to Fortitude (and is the only one that chooses a single rune).
fn oath_blocks(id: &str) -> Option<&'static [(Rune, Blocks)]> {
    Some(match id {
        "oath_of_endurance" => &[(Rune::Horn, Blocks::Basic), (Rune::Axe, Blocks::Melee)],
        "oath_of_fortitude" => &[
            (Rune::Horn, Blocks::Basic),
            (Rune::Axe, Blocks::Melee),
            (Rune::Bird, Blocks::Ranged),
        ],
        "oath_of_perseverance" => &[
            (Rune::Horn, Blocks::Basic),
            (Rune::Axe, Blocks::Melee),
            (Rune::Bird, Blocks::Ranged),
            (Rune::Anvil, Blocks::NonBasic),
        ],
        _ => return None,
    })
}

/// `OathEffect.build_defense_steps`: the defense only works (automatic block) if an active rune that
/// the card uses blocks this attack. The two marks start from zero, so the attack never inherits
/// the result of a previous defense.
fn oath_defense(id: &str, play: &Play) -> Option<Vec<Frame>> {
    let blocks = oath_blocks(id)?;
    let active = active_runes(play);
    let (basic, ranged) = (
        play.st.ctx.truthy(Key::AttackIsBasic),
        play.st.ctx.truthy(Key::AttackIsRanged),
    );
    let blocking = |b: Blocks| match b {
        Blocks::Basic => basic,
        Blocks::Melee => !ranged,
        Blocks::Ranged => ranged,
        Blocks::NonBasic => !basic,
    };
    // In `RuneType` order.
    let eligible: Vec<(Rune, Blocks)> = Rune::ALL
        .into_iter()
        .filter(|r| active.has(*r))
        .filter_map(|r| blocks.iter().copied().find(|(x, _)| *x == r))
        .collect();
    let matching: Vec<Rune> = eligible
        .iter()
        .filter(|(_, b)| blocking(*b))
        .map(|(r, _)| *r)
        .collect();
    let mut steps = vec![flag(Key::AutoBlock, false), flag(Key::DefenseInvalid, true)];
    if eligible.is_empty() {
        return Some(steps);
    }
    let choose_one = id == "oath_of_perseverance";
    if !choose_one || eligible.len() == 1 {
        if !matching.is_empty() {
            steps.extend([flag(Key::AutoBlock, true), flag(Key::DefenseInvalid, false)]);
        }
        return Some(steps);
    }
    let options = eligible.iter().map(|(r, _)| *r).collect();
    steps.push(
        Step::ChooseRune(Box::new(ChooseRune {
            matching,
            matches_key: Some(Key::SnorriOathRuneMatches),
            ..ChooseRune::new(Key::SnorriOathRune, options, "Choose one active rune")
        }))
        .into(),
    );
    steps.push(active_if(
        Key::SnorriOathRuneMatches,
        flag(Key::AutoBlock, true),
    ));
    steps.push(active_if(
        Key::SnorriOathRuneMatches,
        flag(Key::DefenseInvalid, false),
    ));
    Some(steps)
}

/// `RunicMeleeEffect._sequence`: the movement before the attack (Horn, only Hammer and Battleaxe), the
/// attack (the second leg only hits an enemy minion) and the retrieval of a card from the discard
/// (Anvil).
fn melee_sequence(
    play: &Play,
    stats: CardStats,
    active: Active,
    pre_move: bool,
    repeat_leg: bool,
) -> Vec<Frame> {
    let mut steps = Vec::new();
    if pre_move && active.has(Rune::Horn) {
        let key = if repeat_leg {
            Key::RunicMeleeRepeatMoveHex
        } else {
            Key::RunicMeleeMoveHex
        };
        steps.extend(optional_move(
            play.me,
            1,
            Prompt::new("You may move 1 space"),
            key,
        ));
    }
    let target_filters = if repeat_leg {
        vec![Filter::UnitType(UnitKind::Minion), Filter::enemy()]
    } else {
        Vec::new()
    };
    steps.push(
        AttackSequence {
            target_filters,
            ..AttackSequence::new(stats.primary_value, 1)
        }
        .into(),
    );
    if active.has(Rune::Anvil) {
        let key = if repeat_leg {
            Key::RunicMeleeRepeatRetrieve
        } else {
            Key::RunicMeleeRetrieve
        };
        steps.push(optional(SelectStep::card(
            "You may retrieve a discarded card",
            key,
            CardContainer::Discard,
        )));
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

/// Runic Dagger, Hammer and Battleaxe (`RunicMeleeEffect`). Battleaxe with the Axe may repeat the
/// attack on an enemy minion (with the Horn the repeat starts with the optional movement and it is enough that
/// there be an enemy minion anywhere; without it, the minion must be adjacent).
fn runic_melee(id: &str, play: &Play, stats: CardStats) -> Vec<Frame> {
    let active = active_runes(play);
    let pre_move = id != "runic_dagger";
    let mut steps = melee_sequence(play, stats, active, pre_move, false);
    if id == "runic_battleaxe" && active.has(Rune::Axe) {
        let mut filters = vec![Filter::UnitType(UnitKind::Minion), Filter::enemy()];
        if !active.has(Rune::Horn) {
            filters.push(Filter::within(1));
        }
        steps.push(CountStep::units(filters, Key::RunicBattleaxeRepeatTargets).into());
        steps.push(condition(
            Key::RunicBattleaxeRepeatTargets,
            Comparison::Ge,
            1,
            Key::RunicBattleaxeCanRepeat,
        ));
        steps.push(active_if(
            Key::RunicBattleaxeCanRepeat,
            MayRepeat {
                prompt: "Repeat the attack on an enemy minion? ({}/{} done)",
                ..MayRepeat::once(melee_sequence(play, stats, active, pre_move, true))
            },
        ));
    }
    steps
}

/// Runecaster and Runeblaster (`RunicRangedEffect`): ranged attack at maximum range (the Bird
/// of the Runeblaster frees the whole range), movement of up to 2 tiles with the Horn and, with the Axe,
/// the discard or defeat of an enemy hero who was next to the target when it was chosen.
fn runic_ranged(play: &Play, stats: CardStats, bird_allows_full_range: bool) -> Vec<Frame> {
    let active = active_runes(play);
    let full_range = bird_allows_full_range && active.has(Rune::Bird);
    let min = if full_range { None } else { Some(stats.range) };
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            if full_range {
                "Select target in range"
            } else {
                "Select target at maximum range"
            },
            Key::TargetId,
            vec![Filter::enemy(), Filter::range(min, Some(stats.range))],
        )
        .into(),
        Step::SnapshotAdjacentHeroes {
            target_key: Key::TargetId,
            output_key: Key::RcAdjacent,
        }
        .into(),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::TargetId),
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
    ];
    if active.has(Rune::Horn) {
        steps.extend(optional_move(
            play.me,
            2,
            Prompt::with("You may move up to {} spaces", &[V::Int(2)]),
            Key::RunicRangedMoveHex,
        ));
    }
    if active.has(Rune::Axe) {
        steps.push(optional(SelectStep::unit(
            "Select an enemy hero adjacent to the target",
            Key::RcDiscardVictim,
            vec![Filter::ContextIds {
                ids_key: Key::RcAdjacent,
            }],
        )));
        steps.push(active_if(
            Key::RcDiscardVictim,
            Step::ForceDiscardOrDefeat {
                victim_key: Key::RcDiscardVictim,
                immunity_source: None,
            },
        ));
    }
    steps
}

/// The color each rune makes you discard (Runetrap and Runebomb).
fn rune_color(rune: Rune) -> Option<Color> {
    match rune {
        Rune::Horn => Some(Color::Green),
        Rune::Axe => Some(Color::Silver),
        Rune::Anvil => Some(Color::Blue),
        Rune::Bird => None,
    }
}

/// Runetrap and Runebomb (`RuneDiscardEffect`): an enemy hero in the radius discards a card of the
/// color of each active rune (Runetrap: Horn green, Axe silver, Anvil blue), or of the color of the rune
/// Snorri chooses among the active ones (Runebomb, which adds the gold Bird).
fn rune_discard(play: &Play, stats: CardStats, bomb: bool) -> Vec<Frame> {
    let active = active_runes(play);
    // `_rune_order`.
    let eligible: Vec<(Rune, Color)> = [Rune::Horn, Rune::Axe, Rune::Anvil, Rune::Bird]
        .into_iter()
        .filter(|r| active.has(*r))
        .filter_map(|r| {
            let color = if bomb && r == Rune::Bird {
                Some(Color::Gold)
            } else {
                rune_color(r)
            };
            color.map(|c| (r, c))
        })
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }
    let target = optional(SelectStep::unit(
        "Select an enemy hero in radius",
        Key::RtVictim,
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::enemy(),
            Filter::within(stats.radius.unwrap_or(0)),
        ],
    ));
    let discard = |color: Option<Color>, color_key: Option<Key>| {
        active_if(
            Key::RtVictim,
            Step::ForceDiscardByColor {
                victim_key: Key::RtVictim,
                color,
                color_key,
                output_key: Key::CardToDiscard,
            },
        )
    };
    if bomb {
        return vec![
            Step::ChooseRune(Box::new(ChooseRune {
                colors: eligible.clone(),
                color_key: Some(Key::RbDiscardColor),
                ..ChooseRune::new(
                    Key::RbRune,
                    eligible.iter().map(|(r, _)| *r).collect(),
                    "Choose one active rune",
                )
            }))
            .into(),
            target,
            discard(None, Some(Key::RbDiscardColor)),
        ];
    }
    let mut steps = vec![target];
    steps.extend(eligible.iter().map(|(_, c)| discard(Some(*c), None)));
    steps
}

/// Safe, Hidden and Deep Passage (`PassageEffect`): movement (the Bird passes through obstacles; Deep
/// Passage with the Horn moves 2 more) and, on the last two, immunity this turn with the Anvil.
fn passage(id: &str, play: &Play, stats: CardStats) -> Vec<Frame> {
    let active = active_runes(play);
    let horn_bonus = id == "deep_passage" && active.has(Rune::Horn);
    let movement = stats.primary_value + if horn_bonus { 2 } else { 0 };
    let mut steps: Vec<Frame> = vec![
        MoveSequence {
            pass_through: active.has(Rune::Bird),
            ..MoveSequence::new(play.hero, movement, Key::TargetHex)
        }
        .into(),
    ];
    if id != "safe_passage" && active.has(Rune::Anvil) {
        steps.push(immunity(play));
    }
    steps
}

/// A card choice of the friendly hero `AbHero` (the cards are his, and he is the one who answers).
fn ally_card_select(prompt: &'static str, key: Key, container: CardContainer) -> SelectStep {
    SelectStep {
        context_hero: Some(HeroRef::Key(Key::AbHero)),
        override_player: Some(HeroRef::Key(Key::AbHero)),
        ..SelectStep::card(prompt, key, container)
    }
}

/// Ancestral Boon and Grace (`AncestralEffect`): a friendly hero in the radius gets, with the Axe, the swap
/// of one of his resolved cards for one from his hand; with the Anvil, the whole discard back to hand;
/// and (Grace only, with the Bird) the swap of his item card for another of the same level and color.
fn ancestral(play: &Play, stats: CardStats, grace: bool) -> Vec<Frame> {
    let active = active_runes(play);
    let bird_swap = grace && active.has(Rune::Bird);
    if !(active.has(Rune::Axe) || active.has(Rune::Anvil) || bird_swap) {
        return Vec::new();
    }
    let mut steps: Vec<Frame> = vec![optional(SelectStep::unit(
        "Select a friendly hero in radius",
        Key::AbHero,
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::friendly(),
            Filter::within(stats.radius.unwrap_or(0)),
        ],
    ))];
    if active.has(Rune::Axe) {
        steps.push(active_if(
            Key::AbHero,
            optional(SelectStep {
                card_states: [CardState::Resolved].into(),
                ..ally_card_select(
                    "Choose a resolved card to swap",
                    Key::AbResolvedCard,
                    CardContainer::Played,
                )
            }),
        ));
        steps.push(active_if(
            Key::AbResolvedCard,
            optional(ally_card_select(
                "Choose a card from hand to swap",
                Key::AbHandCard,
                CardContainer::Hand,
            )),
        ));
        steps.push(active_if(
            Key::AbHandCard,
            Step::SwapCard {
                target: CardRef::Key(Key::AbHandCard),
                source_key: Some(Key::AbResolvedCard),
                hero_key: Some(Key::AbHero),
            },
        ));
    }
    if active.has(Rune::Anvil) {
        steps.push(active_if(
            Key::AbHero,
            Step::RetrieveAllDiscarded {
                hero_key: Key::AbHero,
            },
        ));
    }
    if bird_swap {
        steps.push(active_if(
            Key::AbHero,
            optional(SelectStep {
                card_states: [CardState::Item].into(),
                selected_card_color_key: Some(Key::AbItemColor),
                selected_card_tier_key: Some(Key::AbItemTier),
                ..ally_card_select(
                    "Choose an item card to replace",
                    Key::AbItemCard,
                    CardContainer::Deck,
                )
            }),
        ));
        steps.push(active_if(
            Key::AbItemCard,
            optional(SelectStep {
                card_color_key: Some(Key::AbItemColor),
                card_tier_key: Some(Key::AbItemTier),
                card_has_item: Some(true),
                exclude_card_states: [CardState::Item].into(),
                ..ally_card_select(
                    "Choose a same-tier, same-color card",
                    Key::AbItemTarget,
                    CardContainer::Deck,
                )
            }),
        ));
        steps.push(active_if(
            Key::AbItemTarget,
            Step::SwapItemCard {
                hero_key: Key::AbHero,
                item_card_key: Key::AbItemCard,
                target_card_key: Key::AbItemTarget,
            },
        ));
    }
    steps
}

/// `RuneSigilsEffect._attack_steps`: the ranged attack, the question "is the target a hero?" and, with the
/// Anvil, the 3 coins per hero hit.
fn sigils_attack(
    target_key: Key,
    hero_key: Key,
    damage: i32,
    range: i32,
    anvil: bool,
    first: Option<Vec<Filter>>,
) -> Vec<Frame> {
    let (target_output_key, target_filters) = match first {
        Some(filters) => (Some(target_key), filters),
        None => (None, Vec::new()),
    };
    let mut steps: Vec<Frame> = vec![
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(target_key),
            target_output_key,
            target_filters,
            ..AttackSequence::new(damage, range)
        }
        .into(),
        Step::CheckUnitType {
            unit: UnitRef::Key(target_key),
            expected: UnitKind::Hero,
            output_key: hero_key,
        }
        .into(),
    ];
    if anvil {
        steps.push(active_if(
            hero_key,
            Step::GainCoins {
                hero_key: Key::RsActor,
                amount: 3,
            },
        ));
    }
    steps
}

/// Rune Sigils: gold ranged attack. The Axe adds 3 damage, the Bird lets you aim at a minion
/// in range (along with the adjacent unit), the Anvil gives 3 coins per hero hit and the Horn
/// allows repeating on another enemy hero in range. From `SIGILS_BIRD_SINGLE_TARGET_PROMPT` on the
/// Bird widens the attack's own target filter (one prompt); before it, an optional "You may target an
/// enemy minion in range instead" prompt came first and the attack kept the adjacent-only filter.
fn rune_sigils(play: &Play, stats: CardStats) -> Vec<Frame> {
    let active = active_runes(play);
    let damage = stats.primary_value + if active.has(Rune::Axe) { 3 } else { 0 };
    let range = stats.range;
    let anvil = active.has(Rune::Anvil);
    let mut steps: Vec<Frame> = vec![
        Step::SetContextFlag {
            key: Key::RsActor,
            value: Val::Entity(play.me),
        }
        .into(),
    ];
    let bird = active.has(Rune::Bird);
    let single_prompt = play
        .game
        .rules_since(rules_version::SIGILS_BIRD_SINGLE_TARGET_PROMPT);
    if bird && !single_prompt {
        steps.push(optional(SelectStep::unit(
            "You may target an enemy minion in range instead",
            Key::RsTarget,
            vec![
                Filter::UnitType(UnitKind::Minion),
                Filter::enemy(),
                Filter::within(range),
            ],
        )));
    }
    let target_filters = if bird && single_prompt {
        vec![Filter::Or(vec![
            Filter::within(1),
            Filter::And(vec![
                Filter::UnitType(UnitKind::Minion),
                Filter::within(range),
            ]),
        ])]
    } else {
        vec![Filter::within(1)]
    };
    steps.extend(sigils_attack(
        Key::RsTarget,
        Key::RsTargetIsHero,
        damage,
        range,
        anvil,
        Some(target_filters),
    ));
    if active.has(Rune::Horn) {
        let other_hero = || {
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(range),
                excluding(Key::RsTarget),
            ]
        };
        steps.push(
            CountStep {
                skip_immunity_filter: false,
                ..CountStep::units(other_hero(), Key::RsRepeatTargets)
            }
            .into(),
        );
        steps.push(condition(
            Key::RsRepeatTargets,
            Comparison::Ge,
            1,
            Key::RsCanRepeat,
        ));
        let mut again: Vec<Frame> = vec![
            SelectStep::unit(
                "Select a different enemy hero in range",
                Key::RsRepeatTarget,
                other_hero(),
            )
            .into(),
        ];
        again.extend(sigils_attack(
            Key::RsRepeatTarget,
            Key::RsRepeatTargetIsHero,
            damage,
            range,
            anvil,
            None,
        ));
        steps.push(active_if(
            Key::RsCanRepeat,
            MayRepeat {
                prompt: "Repeat the attack on a different enemy hero? ({}/{} done)",
                ..MayRepeat::once(again)
            },
        ));
    }
    steps
}

#[derive(Debug)]
pub struct Snorri;

impl HeroEffects for Snorri {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "inscribe_the_runes" => vec![
                Step::PlaceRunes {
                    hero: play.hero,
                    placed: [None; 4],
                }
                .into(),
            ],
            // Passive (Rune Mastery): there are no action steps.
            "rune_mastery" => Vec::new(),
            "runic_dagger" | "runic_hammer" | "runic_battleaxe" => runic_melee(id, play, stats),
            "runecaster" => runic_ranged(play, stats, false),
            "runeblaster" => runic_ranged(play, stats, true),
            "runetrap" => rune_discard(play, stats, false),
            "runebomb" => rune_discard(play, stats, true),
            "safe_passage" | "hidden_passage" | "deep_passage" => passage(id, play, stats),
            "ancestral_boon" => ancestral(play, stats, false),
            "ancestral_grace" => ancestral(play, stats, true),
            "rune_sigils" => rune_sigils(play, stats),
            // The Oath only plays as defense.
            "oath_of_endurance" | "oath_of_fortitude" | "oath_of_perseverance" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    fn defense_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        oath_defense(id, play)
    }

    fn on_block_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        oath_blocks(id).map(|_| vec![immunity(play)])
    }

    /// Rune Mastery: "a second active rune" on each action and each defense, among the placed ones that
    /// are not the turn's (the trigger says whether it applies to the action or the defense).
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "rune_mastery" {
            return None;
        }
        let Some(slots) = play.st.heroes[play.hero as usize].rune_slots else {
            return Some(Vec::new());
        };
        let turn_rune = slot_rune(&slots, play.st.turn);
        let options: Vec<Rune> = Rune::ALL
            .into_iter()
            .filter(|r| slots.contains(r) && Some(*r) != turn_rune)
            .collect();
        if options.is_empty() {
            return Some(Vec::new());
        }
        let key = if trigger == Trigger::BeforeDefense {
            Key::SnorriUltRuneDefense
        } else {
            Key::SnorriUltRuneAction
        };
        Some(vec![
            Step::ChooseRune(Box::new(ChooseRune::new(
                key,
                options,
                "Rune Mastery: choose a second active rune",
            )))
            .into(),
        ])
    }

    /// A primary defense also goes through the action trigger (`BEFORE_ACTION`); the defense has its own
    /// `BEFORE_DEFENSE`, and Rune Mastery cannot ask twice about the same defense.
    fn should_offer_passive(&self, id: &str, play: &Play, trigger: Trigger) -> Option<bool> {
        (id == "rune_mastery").then(|| {
            let defending =
                play.st.ctx.some(Key::CurrentActionType) == Some(&Val::Action(Action::Defense));
            play.st.heroes[play.hero as usize].rune_slots.is_some()
                && !(trigger == Trigger::BeforeAction && defending)
        })
    }
}
