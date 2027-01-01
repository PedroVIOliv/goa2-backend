//! The card effects.
//!
//! Reference: `goa2/engine/effects.py` (`CardEffect`, `CardEffectRegistry`) and
//! `goa2/scripts/*_effects.py`. Each hero has a file here, with the same effect ids as
//! Python, and enters the `HEROES` list.
//!
//! What each effect implements (hooks, passives, auras) comes from `data/effects.json`
//! (`tools/conferencia/export_effects.py`), embedded in the binary: a hook that Python does not
//! implement gets the default in Rust; a hook that is implemented and not yet ported stops with "not
//! ported".

use crate::data::{Action, HeroDef, Stat, Trigger};
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::engine::Frame;
use crate::engine::context::Key;
use crate::engine::filters::Filter;
use crate::engine::steps::SelectStep;
use crate::error::DataError;
use crate::not_ported;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

mod arien;
mod bain;
mod brogan;
mod brynn;
mod cutter;
mod dodger;
mod emmitt;
mod garrus;
mod gydion;
mod hanu;
mod ignatia;
mod min;
mod misa;
mod mortimer;
mod mrak;
mod nebkher;
mod razzle;
mod rowenna;
mod sabina;
mod silverarrow;
mod snorri;
mod swift;
mod takahide;
mod tali;
mod tigerclaw;
mod trinkets;
mod ursafar;
mod wasp;
mod whisper;
mod widget;
mod wuk;
mod xargatha;

/// What a hero file uses to write cards: `use super::prelude::*;`.
// It is the whole vocabulary of the cards: not every name is used by the heroes already ported.
#[allow(unused_imports)]
pub(crate) mod prelude {
    pub(crate) use super::{CardStats, HeroEffects, Play, active_if, optional, skip_if};
    pub(crate) use crate::data::{Action, Color, Trigger};
    pub(crate) use crate::domain::board::MinionType;
    pub(crate) use crate::domain::state::{EntityId, TokenType};
    pub(crate) use crate::domain::wire::{Prompt, V};
    pub(crate) use crate::engine::active::{
        ActiveEffect, AffectsFilter, CreateEffectStep, DisplacementType, DurationType, EffectScope,
        EffectType, EnumSet, Shape, create_effect_step,
    };
    pub(crate) use crate::engine::combat::{AttackSequence, Relation};
    pub(crate) use crate::engine::context::{Key, Val};
    pub(crate) use crate::engine::filters::{Filter, RangeFilter, Tag, UnitKind};
    pub(crate) use crate::engine::steps::markers::{MoveToken, PlaceToken, PlaceTokenTrail};
    pub(crate) use crate::engine::steps::movement::{MoveSequence, MoveUnit};
    pub(crate) use crate::engine::steps::selection::MultiSelect;
    pub(crate) use crate::engine::steps::utility::{Comparison, CountStep, ForEach, MayRepeat};
    pub(crate) use crate::engine::steps::{CardContainer, SelectStep, Step, TargetType};
    pub(crate) use crate::engine::{CardRef, Frame, HeroRef, UnitRef};
}

/// The ported heroes: the Python module (`goa2/scripts/<module>.py`), the Rust file that
/// translates it and whether its parity check is complete. Only with the parity check complete can the hero be
/// offered to play (`hero_is_ready`).
static HEROES: &[(&str, &dyn HeroEffects, bool)] = &[
    ("arien_effects", &arien::Arien, true),
    ("bain_effects", &bain::Bain, true),
    ("brogan_effects", &brogan::Brogan, true),
    ("brynn_effects", &brynn::Brynn, true),
    ("cutter_effects", &cutter::Cutter, true),
    ("dodger_effects", &dodger::Dodger, true),
    ("emmitt_effects", &emmitt::Emmitt, true),
    ("garrus_effects", &garrus::Garrus, true),
    ("gydion_effects", &gydion::Gydion, true),
    ("hanu_effects", &hanu::Hanu, true),
    ("ignatia_effects", &ignatia::Ignatia, true),
    ("min_effects", &min::Min, true),
    ("misa_effects", &misa::Misa, true),
    ("mortimer_effects", &mortimer::Mortimer, true),
    ("mrak_effects", &mrak::Mrak, true),
    ("nebkher_effects", &nebkher::Nebkher, true),
    ("razzle_effects", &razzle::Razzle, true),
    ("rowenna_effects", &rowenna::Rowenna, true),
    ("sabina_effects", &sabina::Sabina, true),
    ("silverarrow_effects", &silverarrow::Silverarrow, true),
    ("snorri_effects", &snorri::Snorri, true),
    ("swift_effects", &swift::Swift, true),
    ("takahide_effects", &takahide::Takahide, true),
    ("tali_effects", &tali::Tali, true),
    ("tigerclaw_effects", &tigerclaw::Tigerclaw, true),
    ("trinkets_effects", &trinkets::Trinkets, true),
    ("ursafar_effects", &ursafar::Ursafar, true),
    ("wasp_effects", &wasp::Wasp, true),
    ("whisper_effects", &whisper::Whisper, true),
    ("widget_effects", &widget::Widget, true),
    ("wuk_effects", &wuk::Wuk, true),
    ("xargatha_effects", &xargatha::Xargatha, true),
];

/// What a card receives to build the steps: the arguments of Python's `build_steps`.
#[derive(Copy, Clone)]
pub struct Play<'a> {
    pub game: &'a Game,
    pub st: &'a State,
    /// Who plays the card: the index into `Game::heroes` and the entity on the board.
    pub hero: u8,
    pub me: EntityId,
    pub card: CardId,
}

/// A hero's cards: the `CardEffect` hooks that its effects override. Each
/// function receives the effect id and returns `None` if the hero does not have (or has not yet ported) the
/// effect.
pub trait HeroEffects: std::fmt::Debug + Sync {
    /// `build_steps`: the steps of the primary action.
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>>;

    /// `build_defense_steps`: the steps of the card used as primary defense.
    fn defense_steps(&self, _id: &str, _play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        None
    }

    /// `build_on_block_steps`: the steps after a successful block ("if you block").
    /// They run with the defender as actor.
    fn on_block_steps(&self, _id: &str, _play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        None
    }

    /// `get_passive_steps`: the passive's steps, at the given trigger.
    fn passive_steps(&self, _id: &str, _play: &Play, _trigger: Trigger) -> Option<Vec<Frame>> {
        None
    }

    /// `should_offer_passive`: does the passive apply now? The trigger fires for everyone; the effect says
    /// whether this case is its own (the context is in `play.st.ctx`).
    fn should_offer_passive(&self, _id: &str, _play: &Play, _trigger: Trigger) -> Option<bool> {
        None
    }

    /// `on_ultimate_unlocked` (outside the `CardEffect` interface): what the ultimate does when it opens
    /// at level 8. Changes the state and emits the events; `false` if the hero does not have the effect.
    fn on_ultimate_unlocked(&self, _id: &str, _game: &Game, _st: &mut State, _hero: u8) -> bool {
        false
    }

    /// `get_action_prevention_reason`: does this effect, active as an aura of the hero of `source`,
    /// forbid `actor` from doing `action` with the card `action_card`? (Python returns the reason;
    /// here it is enough to say whether it forbids.)
    fn prevents_action(
        &self,
        _id: &str,
        _source: &Play,
        _actor: EntityId,
        _action: Action,
        _action_card: Option<CardId>,
    ) -> Option<bool> {
        None
    }
}

/// `StatAura` (`engine/effects.py`): a value bonus that applies while the card is active
/// (resolved and face up, or the ultimate at level 8). It comes whole from the exported data.
#[derive(Debug, Deserialize)]
pub struct StatAura {
    pub stat_type: Stat,
    /// The fixed bonus; without it, `multiplier` per unit that passes the `count_filters`.
    pub flat_bonus: Option<i32>,
    pub multiplier: i32,
    /// The count filters, measured from whoever has the aura. `None`: some filter in the
    /// data does not yet have a translation here (the aura stops with "not ported" when queried).
    #[serde(deserialize_with = "aura_filters")]
    pub count_filters: Option<Vec<AuraFilter>>,
    /// Only when the action's card is basic.
    pub basic_only: bool,
    /// Only when the action card's primary action is this one.
    pub action_type_only: Option<Action>,
}

/// An aura `count_filter`. Only the two that the data has today (Xargatha's ultimate).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AuraFilter {
    /// `TeamFilter(relation=...)`, relative to whoever has the aura.
    Team(crate::engine::combat::Relation),
    /// `RangeFilter(min_range=..., max_range=...)`, from whoever has the aura.
    Range { min: i32, max: Option<i32> },
}

/// Reads the `count_filters` of the exported JSON (`FilterCondition.model_dump()`).
fn aura_filters<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<AuraFilter>>, D::Error> {
    let raw: Vec<serde_json::Value> = Deserialize::deserialize(d)?;
    let one = |f: &serde_json::Value| match f["type"].as_str()? {
        "team_filter" => Some(AuraFilter::Team(match f["relation"].as_str()? {
            "ENEMY" => crate::engine::combat::Relation::Enemy,
            "FRIENDLY" => crate::engine::combat::Relation::Friendly,
            "SELF" => crate::engine::combat::Relation::SelfOnly,
            _ => return None,
        })),
        // Only the simple form: from whoever acts, without context keys.
        "range_filter"
            if [
                "origin_id",
                "origin_key",
                "origin_hex_key",
                "max_range_key",
                "min_range_key",
            ]
            .iter()
            .all(|k| f[k].is_null()) =>
        {
            Some(AuraFilter::Range {
                min: f["min_range"].as_i64().unwrap_or(0) as i32,
                max: f["max_range"].as_i64().map(|m| m as i32),
            })
        }
        _ => None,
    };
    Ok(raw.iter().map(one).collect())
}

/// `PassiveConfig` (`engine/effects.py`).
#[derive(Clone, Debug, Deserialize)]
pub struct PassiveConfig {
    pub trigger: Trigger,
    pub uses_per_turn: i8,
    pub is_optional: bool,
    pub prompt: String,
}

/// What the exported Python table says about an effect.
#[derive(Debug, Deserialize)]
#[serde(from = "RawEffect")]
pub struct EffectInfo {
    /// The effect overrides `build_defense_steps` (otherwise the primary defense runs `build_steps`).
    pub defense_steps: bool,
    /// Overrides `build_on_block_steps`.
    pub on_block_steps: bool,
    /// Overrides `get_action_prevention_reason` (only Cordelia's ultimate).
    pub prevents_action: bool,
    /// Overrides `should_offer_passive`.
    pub should_offer_passive: bool,
    /// Has `on_ultimate_unlocked` (outside the `CardEffect` interface).
    pub on_ultimate_unlocked: bool,
    pub plays_two_cards: bool,
    pub passives: Vec<PassiveConfig>,
    /// `get_stat_auras`.
    pub stat_auras: Vec<StatAura>,
    /// `get_movement_aura().pass_through_obstacles`: the movement of whoever has the card active
    /// passes through obstacles.
    pub moves_through_obstacles: bool,
    /// The cards of the hero who owns the effect, if it already has a file in Rust.
    hero: Option<&'static dyn HeroEffects>,
    /// The hero's parity check is complete.
    ready: bool,
}

/// An effect as it is in `data/effects.json`.
#[derive(Deserialize)]
struct RawEffect {
    module: String,
    overrides: Vec<String>,
    #[serde(default)]
    other_methods: Vec<String>,
    plays_two_cards: bool,
    passive_configs: Vec<PassiveConfig>,
    stat_auras: Vec<StatAura>,
    movement_aura: Option<RawMovementAura>,
}

/// `MovementAura` (`engine/effects.py`).
#[derive(Deserialize)]
struct RawMovementAura {
    pass_through_obstacles: bool,
}

impl From<RawEffect> for EffectInfo {
    fn from(raw: RawEffect) -> EffectInfo {
        let overrides = |hook: &str| raw.overrides.iter().any(|h| h == hook);
        let ported = HEROES.iter().find(|(module, ..)| *module == raw.module);
        EffectInfo {
            defense_steps: overrides("build_defense_steps"),
            on_block_steps: overrides("build_on_block_steps"),
            prevents_action: overrides("get_action_prevention_reason"),
            should_offer_passive: overrides("should_offer_passive"),
            on_ultimate_unlocked: raw
                .other_methods
                .iter()
                .any(|m| m == "on_ultimate_unlocked"),
            plays_two_cards: raw.plays_two_cards,
            stat_auras: raw.stat_auras,
            moves_through_obstacles: raw.movement_aura.is_some_and(|a| a.pass_through_obstacles),
            hero: ported.map(|(_, hero, _)| *hero),
            ready: ported.is_some_and(|(.., ready)| *ready),
            passives: raw.passive_configs,
        }
    }
}

#[derive(Deserialize)]
struct EffectsFile {
    effects: HashMap<String, EffectInfo>,
    /// `CardEffectRegistry._spell_effects`: Gydion's spells, kept apart because a spell's id can
    /// repeat an ordinary card's (`shield`).
    spells: HashMap<String, EffectInfo>,
}

/// The effects table, read once from the embedded JSON.
fn table() -> Result<&'static EffectsFile, DataError> {
    static TABLE: OnceLock<EffectsFile> = OnceLock::new();
    if let Some(table) = TABLE.get() {
        return Ok(table);
    }
    let parsed =
        serde_json::from_str(include_str!("../../data/effects.json")).map_err(|source| {
            DataError::Json {
                name: "data/effects.json (embedded)".into(),
                source,
            }
        })?;
    Ok(TABLE.get_or_init(|| parsed))
}

impl EffectInfo {
    /// The effect belongs to a hero whose parity check is complete: no path of it reaches a `not_ported!`.
    pub fn is_ready(&self) -> bool {
        self.ready
    }
}

/// `CardEffectRegistry.get` for the effect an override grants as a passive (`granted_passive_effect_id`).
pub fn granted_info(effect_id: &str) -> Option<&'static EffectInfo> {
    info(effect_id).ok().flatten()
}

/// `CardEffectRegistry.get`: `None` if the id has no registered effect. The game keeps the
/// answer per card (`Game::effect`), so the game does not look it up by text.
pub fn info(effect_id: &str) -> Result<Option<&'static EffectInfo>, DataError> {
    Ok(table()?.effects.get(effect_id))
}

/// `CardEffectRegistry.get` of a spell card (`SpellCard`): the spells' registry applies
/// first and the ordinary cards' is the fallback (`get_for_card`).
pub fn spell_info(effect_id: &str) -> Result<Option<&'static EffectInfo>, DataError> {
    let table = table()?;
    Ok(table
        .spells
        .get(effect_id)
        .or_else(|| table.effects.get(effect_id)))
}

/// The hero can be offered to play: all its cards have an effect in a Rust file with
/// the parity check complete. No path of such a hero reaches a `not_ported!`.
pub fn hero_is_ready(hero: &HeroDef) -> Result<bool, DataError> {
    let table = table()?;
    let ready = |c: &crate::data::CardDef| table.effects.get(&c.effect_id).is_some_and(|e| e.ready);
    let spell_ready = |c: &crate::data::CardDef| {
        table
            .spells
            .get(&c.effect_id)
            .or_else(|| table.effects.get(&c.effect_id))
            .is_some_and(|e| e.ready)
    };
    // An ultimate with no registered effect (Brynn's Over the Top) has no steps: whoever reads it is
    // another piece (a filter), and that piece belongs to the hero who ports it.
    let ultimate = |c: &crate::data::CardDef| !table.effects.contains_key(&c.effect_id) || ready(c);
    Ok(hero.deck.iter().all(ready)
        && hero.spells.iter().all(spell_ready)
        && hero.ultimate_card.as_ref().is_none_or(ultimate))
}

/// The value auras of an active card (`get_computed_stat`, item 3): what they add to
/// `stat` for `unit`, the piece of the hero `hero` who has the card. Only 3 effects have an aura.
pub fn stat_auras(
    game: &Game,
    st: &State,
    unit: EntityId,
    hero: u8,
    card: CardId,
    stat: Stat,
    performing: Option<CardId>,
) -> i32 {
    let Some(info) = game.effect(card) else {
        return 0;
    };
    info.stat_auras
        .iter()
        .filter(|a| a.stat_type == stat)
        .map(|a| aura_bonus(game, st, unit, hero, a, performing))
        .sum()
}

fn aura_bonus(
    game: &Game,
    st: &State,
    unit: EntityId,
    hero: u8,
    aura: &StatAura,
    performing: Option<CardId>,
) -> i32 {
    if aura.basic_only || aura.action_type_only.is_some() {
        // `card_for_stats`: the explicit `performing_card`, otherwise the card of the action in progress (in a
        // nested action, the one from the context).
        let Some(card) = performing.or_else(|| st.performing_card(hero)) else {
            return 0;
        };
        if aura.basic_only && !crate::engine::rules::is_basic(game, card) {
            return 0;
        }
        // `card.primary_action`, the printed one: does not depend on the card being face up.
        if aura.action_type_only.is_some()
            && game.cards[card as usize].primary_action != aura.action_type_only
        {
            return 0;
        }
    }
    if let Some(flat) = aura.flat_bonus {
        return flat;
    }
    let Some(filters) = &aura.count_filters else {
        not_ported!("value aura with a count filter with no translation")
    };
    let Some(origin) = st.pos[unit as usize] else {
        return 0;
    };
    // `_matching_unit_ids`: everything on the board that passes the filters, with whoever has the
    // aura in place of whoever acts.
    let team = st.team_of(game, unit);
    let hex = |t: crate::domain::board::TileId| game.board.tile(t).hex;
    let matches = |e: EntityId, at: crate::domain::board::TileId| {
        filters.iter().all(|f| match *f {
            AuraFilter::Team(relation) => {
                // The illusion counts as a minion of the equivalence's team, with the aura's unit
                // in place of whoever acts.
                let theirs = st.team_of(game, e).or_else(|| {
                    matches!(
                        st.entities[e as usize].kind,
                        crate::domain::state::EntityKind::Token(
                            crate::domain::state::TokenType::Illusion
                        )
                    )
                    .then(|| crate::engine::active::illusion_minion_team_for(game, st, Some(unit)))
                    .flatten()
                });
                match (team, theirs) {
                    (Some(mine), Some(theirs)) => match relation {
                        crate::engine::combat::Relation::SelfOnly => e == unit,
                        crate::engine::combat::Relation::Friendly => mine == theirs && e != unit,
                        crate::engine::combat::Relation::Enemy => mine != theirs,
                    },
                    _ => false,
                }
            }
            AuraFilter::Range { min, max } => {
                let d = hex(origin).distance(hex(at)) as i32;
                d >= min
                    && max.is_none_or(|m| d <= m)
                    && crate::engine::topology::are_connected(
                        game,
                        st,
                        hex(origin),
                        hex(at),
                        &[unit, e],
                    )
            }
        })
    };
    let count = (0..st.entities.len() as EntityId)
        .filter(|e| st.pos[*e as usize].is_some_and(|at| matches(*e, at)))
        .count();
    count as i32 * aura.multiplier
}

/// `CardStats` (`engine/stats.py`): the primary action's values with the bonuses applied.
#[derive(Copy, Clone, Debug)]
pub struct CardStats {
    pub primary_value: i32,
    pub range: i32,
    pub radius: Option<i32>,
}

/// `compute_card_stats` (`engine/stats.py`).
pub fn compute_card_stats(
    game: &Game,
    st: &State,
    unit: crate::domain::state::EntityId,
    card: CardId,
) -> CardStats {
    let def = &game.cards[card as usize];
    let base = crate::engine::rules::current_primary_value(game, st, card).unwrap_or(0) as i32;
    let stat = |s: Stat, v: i32| {
        crate::engine::rules::computed_stat_card(game, st, unit, s, v, Some(card))
    };
    let primary_value = match crate::engine::rules::current_primary(game, st, card) {
        Some(Action::Attack) => stat(Stat::Attack, base),
        Some(Action::Movement) => stat(Stat::Movement, base),
        Some(Action::Defense | Action::DefenseSkill) => stat(Stat::Defense, base),
        _ => 0,
    };
    let range = match (def.is_ranged, def.range_value) {
        (true, Some(r)) => stat(Stat::Range, r as i32),
        _ => 1,
    };
    let radius = def.radius_value.map(|r| stat(Stat::Radius, r as i32));
    CardStats {
        primary_value,
        range,
        radius,
    }
}

fn play<'a>(game: &'a Game, st: &'a State, hero: u8, card: CardId) -> (&'a str, Play<'a>) {
    let play = Play {
        game,
        st,
        hero,
        me: st.hero_entity(hero),
        card,
    };
    (game.cards[card as usize].effect_id.as_str(), play)
}

fn hero_effects(game: &Game, card: CardId) -> Option<&'static dyn HeroEffects> {
    game.effect(card).and_then(|e| e.hero)
}

/// `CardEffect.get_steps`: the steps of the card's primary action.
pub fn get_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, play.me, card);
    hero_effects(game, card)
        .and_then(|h| h.steps(id, &play, stats))
        .unwrap_or_else(|| not_ported!("effect {id}: build_steps"))
}

/// `get_steps` without the panic: `None` if the card has no registered effect or the effect is not yet
/// ported (Python's empty `CardEffectRegistry.get_for_card(card)`). It is what the bot reads
/// to know what the card text does; a ready hero (`hero_is_ready`) never gives `None` here
/// for lack of a port.
pub fn try_get_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Option<Vec<Frame>> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, play.me, card);
    hero_effects(game, card).and_then(|h| h.steps(id, &play, stats))
}

/// `is_enraged(state, hero)` (`ursafar_effects.py`): the hero has Unbound Fury in play or a live
/// ENRAGED effect of his.
pub fn is_enraged(game: &Game, st: &State, hero: u8) -> bool {
    ursafar::is_enraged_hero(game, st, hero)
}

/// `bool(active_runes(state, card, {}))` (`snorri_effects.py`): the turn's rune, read from the runes of the
/// card's owner, is lit. Without the context: does not count the ones Rune Mastery keeps in it.
pub fn turn_rune_active(game: &Game, st: &State, card: CardId) -> bool {
    snorri::turn_rune_active(game, st, card)
}

/// The `finishing_steps` of the DELAYED_TRIGGER the card creates; `None` if the hero does not have the card
/// ported or it does not create one (the resume-point snapshot does not carry the steps).
pub fn finishing_steps_of(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    effect_type: crate::engine::active::EffectType,
) -> Option<Vec<Frame>> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, play.me, card);
    hero_effects(game, card)?
        .steps(id, &play, stats)?
        .into_iter()
        .find_map(|f| match f.step {
            crate::engine::steps::Step::CreateEffect(c) if c.effect.effect_type == effect_type => {
                Some(c.effect.finishing_steps)
            }
            _ => None,
        })
}

/// `_defense_stats_unit_id`: the piece hit (`defender_id`) when it belongs to the defending hero (the
/// multi-piece hero defends with the piece that took the attack); otherwise the hero himself.
fn defense_stats_unit(st: &State, hero: u8) -> EntityId {
    match st.ctx.entity(Key::DefenderId) {
        Some(d) if st.hero_of(d) == Some(hero) => d,
        _ => st.hero_entity(hero),
    }
}

/// `CardEffect.get_defense_steps`. The values are those of the defender (`_defense_stats_unit_id`:
/// the piece hit, which for a single-piece hero is himself).
pub fn get_defense_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, defense_stats_unit(st, hero), card);
    hero_effects(game, card)
        .and_then(|h| h.defense_steps(id, &play, stats))
        .unwrap_or_else(|| not_ported!("effect {id}: build_defense_steps"))
}

/// `CardEffect.get_on_block_steps`.
pub fn get_on_block_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, defense_stats_unit(st, hero), card);
    hero_effects(game, card)
        .and_then(|h| h.on_block_steps(id, &play, stats))
        .unwrap_or_else(|| not_ported!("effect {id}: build_on_block_steps"))
}

/// `CardEffect.should_offer_passive`, for the effect that overrides it.
pub fn should_offer_passive(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    trigger: Trigger,
) -> bool {
    let (id, play) = play(game, st, hero, card);
    hero_effects(game, card)
        .and_then(|h| h.should_offer_passive(id, &play, trigger))
        .unwrap_or_else(|| not_ported!("effect {id}: should_offer_passive"))
}

/// `should_offer_passive` of the effect `effect_id` (an override's granted passive), asked for `card`.
pub fn should_offer_passive_of(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    effect_id: &str,
    trigger: Trigger,
) -> bool {
    let (_, play) = play(game, st, hero, card);
    granted_info(effect_id)
        .and_then(|e| e.hero)
        .and_then(|h| h.should_offer_passive(effect_id, &play, trigger))
        .unwrap_or_else(|| not_ported!("effect {effect_id}: should_offer_passive"))
}

/// `get_passive_steps` of the effect `effect_id` (an override's granted passive), performed for `card`.
pub fn get_passive_steps_of(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    effect_id: &str,
    trigger: Trigger,
) -> Vec<Frame> {
    let (_, play) = play(game, st, hero, card);
    granted_info(effect_id)
        .and_then(|e| e.hero)
        .and_then(|h| h.passive_steps(effect_id, &play, trigger))
        .unwrap_or_else(|| not_ported!("effect {effect_id}: get_passive_steps"))
}

/// `on_ultimate_unlocked` of the ultimate `card` of hero `hero`, which level 8 just opened.
pub fn on_ultimate_unlocked(game: &Game, st: &mut State, hero: u8, card: CardId) {
    let id = game.cards[card as usize].effect_id.as_str();
    let handled =
        hero_effects(game, card).is_some_and(|h| h.on_ultimate_unlocked(id, game, st, hero));
    if !handled {
        not_ported!("effect {id}: on_ultimate_unlocked");
    }
}

/// `CardEffect.get_passive_steps`.
pub fn get_passive_steps(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    trigger: Trigger,
) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    hero_effects(game, card)
        .and_then(|h| h.passive_steps(id, &play, trigger))
        .unwrap_or_else(|| not_ported!("effect {id}: get_passive_steps"))
}

// Shortcuts to write the effects' step lists in Python's form.

/// `is_mandatory=False`.
pub(crate) fn optional(f: impl Into<Frame>) -> Frame {
    let mut f = f.into();
    f.base.optional = true;
    f
}

/// `active_if_key=...`.
pub(crate) fn active_if(key: Key, f: impl Into<Frame>) -> Frame {
    let mut f = f.into();
    f.base.active_if = Some(key);
    f
}

/// Hanu's `_optional_self_move_1`, and the end of Safe Travels: "you may move 1 space" (an effect
/// step, not a movement action), respecting obstacles and the 1-tile path.
pub(crate) fn optional_move_one(unit: EntityId, dest_key: Key) -> [Frame; 2] {
    [
        optional(SelectStep::hex(
            "You may move 1 space",
            dest_key,
            vec![
                Filter::MovementPath {
                    range: 1,
                    unit: crate::engine::UnitRef::Id(unit),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            dest_key,
            crate::engine::steps::movement::MoveUnit {
                unit: crate::engine::UnitRef::Id(unit),
                destination_key: dest_key,
                ..Default::default()
            },
        ),
    ]
}

/// `skip_if_key=...`.
pub(crate) fn skip_if(key: Key, f: impl Into<Frame>) -> Frame {
    let mut f = f.into();
    f.base.skip_if = Some(key);
    f
}

/// `get_action_prevention_reason`: does the card `card`, active as an aura of the hero `source`, forbid
/// `actor` from doing `action` with `action_card`? Only Cordelia's ultimate overrides it.
pub fn prevents_action(
    game: &Game,
    st: &State,
    (source, card): (u8, CardId),
    actor: EntityId,
    action: Action,
    action_card: Option<CardId>,
) -> bool {
    if !game.effect(card).is_some_and(|e| e.prevents_action) {
        return false;
    }
    let (id, play) = play(game, st, source, card);
    hero_effects(game, card)
        .and_then(|h| h.prevents_action(id, &play, actor, action, action_card))
        .unwrap_or_else(|| not_ported!("effect {id}: get_action_prevention_reason"))
}
