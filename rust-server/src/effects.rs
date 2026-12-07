//! Registro dos efeitos de carta.
//!
//! Referência: `goa2/engine/effects.py` (`CardEffect`, `CardEffectRegistry`) e
//! `goa2/scripts/*_effects.py`. O que cada efeito implementa vem de `data/effects.json`
//! (`tools/conferencia/export_effects.py`): gancho não implementado no Python dá o padrão
//! no Rust; gancho implementado e ainda não portado para com "não portado".

use crate::data::Stat;
use crate::not_ported;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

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

/// `CardEffect.get_steps`: os passos da ação primária da carta. Cada efeito portado entra
/// aqui, com o mesmo id do Python.
pub fn get_steps(game: &crate::state::Game, _st: &crate::state::State, _hero: u8, card: crate::state::CardId) -> Vec<crate::engine::Frame> {
    let id = game.cards[card as usize].effect_id.as_str();
    not_ported!("efeito {id}: build_steps")
}

/// `CardEffect.get_defense_steps`.
pub fn get_defense_steps(game: &crate::state::Game, _st: &crate::state::State, _hero: u8, card: crate::state::CardId) -> Vec<crate::engine::Frame> {
    let id = game.cards[card as usize].effect_id.as_str();
    not_ported!("efeito {id}: build_defense_steps")
}

/// `get_action_prevention_reason`: só a ultimate da Cordelia sobrescreve.
pub fn prevents_action(effect_id: &str) -> bool {
    if info(effect_id).is_some_and(|e| e.overrides("get_action_prevention_reason")) {
        not_ported!("proibição de ação do efeito {effect_id}");
    }
    false
}
