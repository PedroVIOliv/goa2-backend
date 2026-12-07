//! Efeitos de Arien. Referência: `goa2/scripts/arien_effects.py`.

use super::CardStats;
use crate::engine::Frame;
use crate::state::{CardId, Game, State};

pub fn build_steps(id: &str, _game: &Game, _st: &State, _hero: u8, _card: CardId, _stats: CardStats) -> Option<Vec<Frame>> {
    match id {
        _ => None,
    }
}

pub fn build_defense_steps(id: &str, _game: &Game, _st: &State, _hero: u8, _card: CardId) -> Option<Vec<Frame>> {
    match id {
        _ => None,
    }
}
