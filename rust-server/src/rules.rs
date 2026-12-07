//! Regras soltas que passos e menus consultam.
//!
//! Referência: `goa2/engine/stats.py` (valores calculados), `goa2/engine/validation_actions.py`
//! (pode fazer a ação?), `goa2/engine/rules.py` (zonas seguras da viagem rápida),
//! `goa2/domain/models/card.py` (valores da carta).

use crate::data::{Action, CardState, Stat, Tier};
use crate::effects;
use crate::not_ported;
use crate::state::{CardId, EntityId, EntityKind, Game, State};

/// `Card.current_*`: virada para baixo, a carta não mostra nada.
pub fn current_primary(game: &Game, st: &State, c: CardId) -> Option<Action> {
    if st.cards[c as usize].facedown { None } else { game.cards[c as usize].primary_action }
}

pub fn current_primary_value(game: &Game, st: &State, c: CardId) -> Option<i8> {
    if st.cards[c as usize].facedown { None } else { game.cards[c as usize].primary_action_value }
}

pub fn current_secondary(game: &Game, st: &State, c: CardId) -> Vec<(Action, i8)> {
    let def = &game.cards[c as usize];
    if st.cards[c as usize].facedown {
        return def.secondary_actions.iter().filter(|(a, _)| *a == Action::Hold).map(|_| (Action::Hold, 0)).collect();
    }
    def.secondary_actions.clone()
}

pub fn current_initiative(game: &Game, st: &State, c: CardId) -> i32 {
    if st.cards[c as usize].facedown { 0 } else { game.cards[c as usize].initiative as i32 }
}

pub fn is_basic(game: &Game, c: CardId) -> bool {
    game.cards[c as usize].tier == Tier::Untiered
}

/// `Card.get_base_stat_value`.
pub fn base_stat(game: &Game, st: &State, c: CardId, stat: Stat) -> i32 {
    let def = &game.cards[c as usize];
    let action = match stat {
        Stat::Initiative => return current_initiative(game, st, c),
        Stat::Range => return def.range_value.unwrap_or(0) as i32,
        Stat::Radius => return def.radius_value.unwrap_or(0) as i32,
        Stat::Movement => Action::Movement,
        Stat::Attack => Action::Attack,
        Stat::Defense => Action::Defense,
    };
    let primary = current_primary(game, st, c);
    if primary == Some(action) || (stat == Stat::Defense && primary == Some(Action::DefenseSkill)) {
        return current_primary_value(game, st, c).unwrap_or(0) as i32;
    }
    current_secondary(game, st, c).iter().find(|(a, _)| *a == action).map_or(0, |(_, v)| *v as i32)
}

/// `get_active_aura_effects`: a ultimate (nível 8+) e as cartas resolvidas viradas para cima.
pub fn active_aura_cards(game: &Game, st: &State, h: u8) -> Vec<CardId> {
    let hero = &st.heroes[h as usize];
    let mut out = Vec::new();
    if hero.level >= 8 {
        if let Some(u) = game.heroes[h as usize].ultimate {
            if !st.cards[u as usize].facedown {
                out.push(u);
            }
        }
    }
    for c in hero.played.iter().flatten() {
        let ci = st.cards[*c as usize];
        if ci.state == CardState::Resolved && !ci.facedown {
            out.push(*c);
        }
    }
    out
}

/// `get_computed_stat`: base + itens + efeitos ativos + auras + marcadores.
pub fn computed_stat(game: &Game, st: &State, unit: EntityId, stat: Stat, base: i32) -> i32 {
    let EntityKind::Hero(h) = st.entities[unit as usize].kind else {
        if !st.active_effects.is_empty() {
            not_ported!("valor calculado de lacaio com efeitos ativos");
        }
        return base;
    };
    let hero = &st.heroes[h as usize];
    let mut total = base + hero.items.iter().filter(|(s, _)| *s == stat).map(|(_, v)| *v as i32).sum::<i32>();
    if !st.active_effects.is_empty() {
        not_ported!("valor calculado com efeitos ativos (DOUBLE_ITEMS, AREA_STAT_MODIFIER, BASIC_ACTION_STAT_BONUS)");
    }
    for c in active_aura_cards(game, st, h) {
        total += effects::stat_auras(&game.cards[c as usize].effect_id, stat);
    }
    // Marcadores: nenhum herói portado coloca marcador ainda.
    total
}

/// `ValidationService.can_perform_action` sem efeitos ativos: só as auras de carta proíbem.
pub fn can_perform_action(game: &Game, st: &State, _actor: EntityId, _action: Action) -> bool {
    if !st.active_effects.is_empty() {
        not_ported!("can_perform_action com efeitos ativos");
    }
    for h in 0..st.heroes.len() as u8 {
        for c in active_aura_cards(game, st, h) {
            if effects::prevents_action(&game.cards[c as usize].effect_id) {
                return false;
            }
        }
    }
    true
}

/// `get_safe_zones_for_fast_travel` não vazio: zona de partida e alguma vizinha (ou ela
/// mesma) sem inimigos. Fichas não são inimigas.
pub fn fast_travel_has_safe_zone(game: &Game, st: &State, h: u8) -> bool {
    let team = game.heroes[h as usize].team;
    let Some(t) = st.hero_pos(h) else { return false };
    let Some(zone) = game.board.tile(t).zone else { return false };
    let has_enemy = |z: u8| {
        st.pos.iter().zip(&st.entities).any(|(p, e)| {
            let enemy = match e.kind {
                EntityKind::Hero(o) => game.heroes[o as usize].team != team,
                EntityKind::Minion { team: mt, .. } => mt != team,
                EntityKind::Token(_) => false,
            };
            enemy && p.is_some_and(|p| game.board.tile(p).zone == Some(z))
        })
    };
    if has_enemy(zone) {
        return false;
    }
    std::iter::once(zone).chain(game.board.zones[zone as usize].neighbors.iter().copied()).any(|z| !has_enemy(z))
}
