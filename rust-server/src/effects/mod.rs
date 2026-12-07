//! Registro dos efeitos de carta.
//!
//! Referência: `goa2/engine/effects.py` (`CardEffect`, `CardEffectRegistry`) e
//! `goa2/scripts/*_effects.py`. O que cada efeito implementa vem de `data/effects.json`
//! (`tools/conferencia/export_effects.py`): gancho não implementado no Python dá o padrão
//! no Rust; gancho implementado e ainda não portado para com "não portado".

use crate::data::{Action, Stat};
use crate::engine::Frame;
use crate::not_ported;
use crate::state::{CardId, Game, State};
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

mod arien;
mod brogan;

#[derive(Clone, Debug, Deserialize)]
pub struct PassiveConfig {
    pub trigger: String,
    pub uses_per_turn: i8,
    pub is_optional: bool,
    pub prompt: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct EffectInfo {
    pub class: String,
    pub module: String,
    pub overrides: Vec<String>,
    pub plays_two_cards: bool,
    pub passive_configs: Vec<PassiveConfig>,
    pub stat_auras: Vec<serde_json::Value>,
    pub movement_aura: Option<serde_json::Value>,
    /// Métodos fora da interface de `CardEffect` (ex.: `on_ultimate_unlocked`).
    #[serde(default)]
    pub other_methods: Vec<String>,
}

impl EffectInfo {
    pub fn overrides(&self, hook: &str) -> bool {
        self.overrides.iter().any(|h| h == hook)
    }
}

#[derive(Deserialize)]
struct EffectsFile {
    effects: HashMap<String, EffectInfo>,
    spells: HashMap<String, EffectInfo>,
}

fn table() -> &'static EffectsFile {
    static T: OnceLock<EffectsFile> = OnceLock::new();
    T.get_or_init(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/effects.json");
        serde_json::from_str(&std::fs::read_to_string(path).expect("data/effects.json")).expect("effects.json")
    })
}

/// `CardEffectRegistry.get`: `None` se o id não tem efeito registrado.
pub fn info(effect_id: &str) -> Option<&'static EffectInfo> {
    table().effects.get(effect_id)
}

pub fn spell_info(effect_id: &str) -> Option<&'static EffectInfo> {
    table().spells.get(effect_id)
}

/// `get_stat_auras` do efeito, para um valor. Só 3 efeitos têm aura; nenhuma foi portada.
pub fn stat_auras(effect_id: &str, stat: Stat) -> i32 {
    match info(effect_id) {
        Some(e) if !e.stat_auras.is_empty() => {
            if e.stat_auras.iter().any(|a| a["stat_type"] == stat.name()) {
                not_ported!("aura de valor do efeito {effect_id}");
            }
            0
        }
        _ => 0,
    }
}

/// `CardStats` (`engine/stats.py`): os valores da ação primária com os bônus aplicados.
#[derive(Copy, Clone, Debug)]
pub struct CardStats {
    pub primary_value: i32,
    pub range: i32,
    pub radius: Option<i32>,
}

/// `compute_card_stats` (`engine/stats.py`).
pub fn compute_card_stats(game: &Game, st: &State, unit: crate::state::EntityId, card: CardId) -> CardStats {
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
    CardStats { primary_value, range, radius }
}

/// `CardEffect.get_steps`: os passos da ação primária da carta. Cada herói tem seu arquivo,
/// com os mesmos ids do Python; `None` quer dizer "este arquivo não tem o efeito".
pub fn get_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let id = game.cards[card as usize].effect_id.as_str();
    let stats = compute_card_stats(game, st, st.hero_entity(hero), card);
    None.or_else(|| brogan::build_steps(id, game, st, hero, card, stats))
        .or_else(|| arien::build_steps(id, game, st, hero, card, stats))
        .unwrap_or_else(|| not_ported!("efeito {id}: build_steps"))
}

/// `CardEffect.get_defense_steps`.
pub fn get_defense_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let id = game.cards[card as usize].effect_id.as_str();
    None.or_else(|| brogan::build_defense_steps(id, game, st, hero, card))
        .or_else(|| arien::build_defense_steps(id, game, st, hero, card))
        .unwrap_or_else(|| not_ported!("efeito {id}: build_defense_steps"))
}

/// `get_action_prevention_reason`: só a ultimate da Cordelia sobrescreve.
pub fn prevents_action(effect_id: &str) -> bool {
    if info(effect_id).is_some_and(|e| e.overrides("get_action_prevention_reason")) {
        not_ported!("proibição de ação do efeito {effect_id}");
    }
    false
}
