//! Os efeitos de carta.
//!
//! Referência: `goa2/engine/effects.py` (`CardEffect`, `CardEffectRegistry`) e
//! `goa2/scripts/*_effects.py`. Cada herói tem um arquivo aqui, com os mesmos ids de efeito do
//! Python, e entra na lista `HEROES`.
//!
//! O que cada efeito implementa (ganchos, passivas, auras) vem de `data/effects.json`
//! (`tools/conferencia/export_effects.py`), embutido no binário: gancho que o Python não
//! implementa dá o padrão no Rust; gancho implementado e ainda não portado para com "não
//! portado".

use crate::context::Key;
use crate::data::{Action, HeroDef, Stat, Trigger};
use crate::engine::Frame;
use crate::error::DataError;
use crate::not_ported;
use crate::state::{CardId, EntityId, Game, State};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

mod arien;
mod brogan;
mod rowenna;

/// O que um arquivo de herói usa para escrever cartas: `use super::prelude::*;`.
// É o vocabulário inteiro das cartas: nem todo nome é usado pelos heróis já portados.
#[allow(unused_imports)]
pub(crate) mod prelude {
    pub(crate) use super::{CardStats, HeroEffects, Play, active_if, optional, skip_if};
    pub(crate) use crate::active::{
        ActiveEffect, AffectsFilter, CreateEffectStep, DisplacementType, DurationType, EffectScope,
        EffectType, Shape, create_effect_step,
    };
    pub(crate) use crate::combat::{AttackSequence, Relation};
    pub(crate) use crate::context::{Key, Val};
    pub(crate) use crate::data::{Action, Color, Trigger};
    pub(crate) use crate::engine::{CardRef, Frame, HeroRef, UnitRef};
    pub(crate) use crate::filters::{Filter, RangeFilter, Tag, UnitKind};
    pub(crate) use crate::state::EntityId;
    pub(crate) use crate::steps::movement::MoveUnit;
    pub(crate) use crate::steps::selection::MultiSelect;
    pub(crate) use crate::steps::utility::{Comparison, CountStep, ForEach, MayRepeat};
    pub(crate) use crate::steps::{CardContainer, SelectStep, Step, TargetType};
    pub(crate) use crate::wire::{Prompt, V};
}

/// Os heróis portados: o módulo do Python (`goa2/scripts/<módulo>.py`), o arquivo Rust que o
/// traduz e se a conferência dele está completa. Só com a conferência completa o herói pode ser
/// oferecido para jogar (`hero_is_ready`).
static HEROES: &[(&str, &dyn HeroEffects, bool)] = &[
    ("arien_effects", &arien::Arien, true),
    ("brogan_effects", &brogan::Brogan, true),
    ("rowenna_effects", &rowenna::Rowenna, false),
];

/// O que uma carta recebe para montar os passos: os argumentos de `build_steps` do Python.
#[derive(Copy, Clone)]
pub struct Play<'a> {
    pub game: &'a Game,
    pub st: &'a State,
    /// Quem joga a carta: o índice em `Game::heroes` e a entidade no tabuleiro.
    pub hero: u8,
    pub me: EntityId,
    pub card: CardId,
}

/// As cartas de um herói: os ganchos de `CardEffect` que os efeitos dele sobrescrevem. Cada
/// função recebe o id do efeito e devolve `None` se o herói não tem (ou ainda não portou) o
/// efeito.
pub trait HeroEffects: std::fmt::Debug + Sync {
    /// `build_steps`: os passos da ação primária.
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>>;

    /// `build_defense_steps`: os passos da carta usada como defesa primária.
    fn defense_steps(&self, _id: &str, _play: &Play) -> Option<Vec<Frame>> {
        None
    }

    /// `get_passive_steps`: os passos da passiva, no gatilho dado.
    fn passive_steps(&self, _id: &str, _play: &Play, _trigger: Trigger) -> Option<Vec<Frame>> {
        None
    }
}

/// `PassiveConfig` (`engine/effects.py`).
#[derive(Clone, Debug, Deserialize)]
pub struct PassiveConfig {
    pub trigger: Trigger,
    pub uses_per_turn: i8,
    pub is_optional: bool,
    pub prompt: String,
}

/// O que a tabela exportada do Python diz de um efeito.
#[derive(Debug, Deserialize)]
#[serde(from = "RawEffect")]
pub struct EffectInfo {
    /// O efeito sobrescreve `build_defense_steps` (senão a defesa primária roda `build_steps`).
    pub defense_steps: bool,
    /// Sobrescreve `build_on_block_steps`.
    pub on_block_steps: bool,
    /// Sobrescreve `get_action_prevention_reason` (só a ultimate da Cordelia).
    pub prevents_action: bool,
    /// Sobrescreve `should_offer_passive`.
    pub should_offer_passive: bool,
    /// Tem `on_ultimate_unlocked` (fora da interface de `CardEffect`).
    pub on_ultimate_unlocked: bool,
    pub plays_two_cards: bool,
    pub passives: Vec<PassiveConfig>,
    /// Os valores que `get_stat_auras` muda.
    pub stat_auras: Vec<Stat>,
    /// Tem `get_movement_aura`.
    pub movement_aura: bool,
    /// As cartas do herói dono do efeito, se ele já tem arquivo no Rust.
    hero: Option<&'static dyn HeroEffects>,
    /// A conferência do herói está completa.
    ready: bool,
}

/// Um efeito como está em `data/effects.json`.
#[derive(Deserialize)]
struct RawEffect {
    module: String,
    overrides: Vec<String>,
    #[serde(default)]
    other_methods: Vec<String>,
    plays_two_cards: bool,
    passive_configs: Vec<PassiveConfig>,
    stat_auras: Vec<RawStatAura>,
    movement_aura: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct RawStatAura {
    stat_type: Stat,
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
            stat_auras: raw.stat_auras.iter().map(|a| a.stat_type).collect(),
            movement_aura: raw.movement_aura.is_some(),
            hero: ported.map(|(_, hero, _)| *hero),
            ready: ported.is_some_and(|(.., ready)| *ready),
            passives: raw.passive_configs,
        }
    }
}

#[derive(Deserialize)]
struct EffectsFile {
    effects: HashMap<String, EffectInfo>,
}

/// A tabela de efeitos, lida uma vez do JSON embutido.
fn table() -> Result<&'static EffectsFile, DataError> {
    static TABLE: OnceLock<EffectsFile> = OnceLock::new();
    if let Some(table) = TABLE.get() {
        return Ok(table);
    }
    let parsed =
        serde_json::from_str(include_str!("../../data/effects.json")).map_err(|source| {
            DataError::Json {
                name: "data/effects.json (embutido)".into(),
                source,
            }
        })?;
    Ok(TABLE.get_or_init(|| parsed))
}

/// `CardEffectRegistry.get`: `None` se o id não tem efeito registrado. A partida guarda a
/// resposta por carta (`Game::effect`), então o jogo não procura por texto.
pub fn info(effect_id: &str) -> Result<Option<&'static EffectInfo>, DataError> {
    Ok(table()?.effects.get(effect_id))
}

/// O herói pode ser oferecido para jogar: todas as cartas dele têm efeito num arquivo Rust com
/// a conferência completa. Nenhum caminho de um herói assim chega a um `not_ported!`.
pub fn hero_is_ready(hero: &HeroDef) -> Result<bool, DataError> {
    let table = table()?;
    let mut cards = hero
        .deck
        .iter()
        .chain(&hero.ultimate_card)
        .chain(&hero.spells);
    Ok(cards.all(|c| table.effects.get(&c.effect_id).is_some_and(|e| e.ready)))
}

/// `get_stat_auras` do efeito, para um valor. Só 3 efeitos têm aura; nenhuma foi portada.
pub fn stat_auras(game: &Game, card: CardId, stat: Stat) -> i32 {
    if game
        .effect(card)
        .is_some_and(|e| e.stat_auras.contains(&stat))
    {
        not_ported!(
            "aura de valor do efeito {}",
            game.cards[card as usize].effect_id
        );
    }
    0
}

/// `CardStats` (`engine/stats.py`): os valores da ação primária com os bônus aplicados.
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
    unit: crate::state::EntityId,
    card: CardId,
) -> CardStats {
    let def = &game.cards[card as usize];
    let base = crate::rules::current_primary_value(game, st, card).unwrap_or(0) as i32;
    let stat = |s: Stat, v: i32| crate::rules::computed_stat(game, st, unit, s, v);
    let primary_value = match crate::rules::current_primary(game, st, card) {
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

/// `CardEffect.get_steps`: os passos da ação primária da carta.
pub fn get_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, play.me, card);
    hero_effects(game, card)
        .and_then(|h| h.steps(id, &play, stats))
        .unwrap_or_else(|| not_ported!("efeito {id}: build_steps"))
}

/// `CardEffect.get_defense_steps`.
pub fn get_defense_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    hero_effects(game, card)
        .and_then(|h| h.defense_steps(id, &play))
        .unwrap_or_else(|| not_ported!("efeito {id}: build_defense_steps"))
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
        .unwrap_or_else(|| not_ported!("efeito {id}: get_passive_steps"))
}

// Atalhos para escrever as listas de passos dos efeitos na forma do Python.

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

/// `skip_if_key=...`.
pub(crate) fn skip_if(key: Key, f: impl Into<Frame>) -> Frame {
    let mut f = f.into();
    f.base.skip_if = Some(key);
    f
}

/// `get_action_prevention_reason`: só a ultimate da Cordelia sobrescreve.
pub fn prevents_action(game: &Game, card: CardId) -> bool {
    if game.effect(card).is_some_and(|e| e.prevents_action) {
        not_ported!(
            "proibição de ação do efeito {}",
            game.cards[card as usize].effect_id
        );
    }
    false
}
