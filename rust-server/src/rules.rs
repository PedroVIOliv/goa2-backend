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

/// `get_safe_zones_for_fast_travel`: a zona de partida e as vizinhas sem inimigos (fichas não
/// são inimigas); nenhuma se a de partida tiver inimigo.
pub fn safe_zones_for_fast_travel(game: &Game, st: &State, team: crate::board::Team, zone: u8) -> Vec<u8> {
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
        return Vec::new();
    }
    std::iter::once(zone).chain(game.board.zones[zone as usize].neighbors.iter().copied()).filter(|z| !has_enemy(*z)).collect()
}

/// `_fast_travel_has_safe_zone` (`steps/cards.py`).
pub fn fast_travel_has_safe_zone(game: &Game, st: &State, h: u8) -> bool {
    let Some(t) = st.hero_pos(h) else { return false };
    let Some(zone) = game.board.tile(t).zone else { return false };
    !safe_zones_for_fast_travel(game, st, game.heroes[h as usize].team, zone).is_empty()
}

/// `ValidationService.can_fast_travel` sem efeitos ativos.
pub fn can_fast_travel(game: &Game, st: &State, unit: EntityId) -> bool {
    can_perform_action(game, st, unit, Action::FastTravel)
}

/// `can_be_moved` e `can_move`: só efeitos ativos impedem.
pub fn can_be_moved_and_move(game: &Game, st: &State, unit: EntityId, is_movement_action: bool) -> bool {
    if !st.active_effects.is_empty() {
        not_ported!("can_be_moved/can_move com efeitos ativos");
    }
    if is_movement_action && !can_perform_action(game, st, unit, Action::Movement) {
        return false;
    }
    st.pos[unit as usize].is_some()
}

/// `is_obstacle_for_actor`: terreno ou casa ocupada (barreiras vêm de efeitos ativos).
pub fn is_obstacle_for_actor(game: &Game, st: &State, t: crate::board::TileId, _actor: Option<EntityId>) -> bool {
    if game.board.tile(t).terrain || st.occupant[t as usize].is_some() {
        return true;
    }
    if !st.active_effects.is_empty() {
        not_ported!("is_obstacle_for_actor com efeitos de barreira");
    }
    false
}

/// `is_passable_token`: uma mina deixa passar (sem pousar).
pub fn is_passable_token(st: &State, t: crate::board::TileId) -> bool {
    match st.occupant[t as usize].map(|e| st.entities[e as usize].kind) {
        Some(EntityKind::Token(crate::state::TokenType::MineBlast | crate::state::TokenType::MineDud)) => true,
        _ => false,
    }
}

/// `find_reachable_hexes` (BFS; casas de obstáculo atravessáveis só por mina).
pub fn find_reachable(
    game: &Game,
    st: &State,
    start: crate::board::TileId,
    max_steps: i32,
    pass_through: bool,
    _moved: Option<EntityId>,
) -> Vec<crate::board::TileId> {
    let actor = st.current_actor;
    let mut reachable = vec![start];
    if max_steps <= 0 {
        return reachable;
    }
    let n = game.board.tiles.len();
    let mut visited = vec![false; n];
    visited[start as usize] = true;
    let mut queue = std::collections::VecDeque::from([(start, 0)]);
    while let Some((cur, dist)) = queue.pop_front() {
        if dist >= max_steps {
            continue;
        }
        for nb in game.board.neighbors[cur as usize].iter().flatten().copied() {
            if visited[nb as usize] {
                continue;
            }
            let obstacle = !pass_through && is_obstacle_for_actor(game, st, nb, actor);
            if obstacle {
                // `get_traversable_neighbors` já descarta obstáculo que não é mina.
                visited[nb as usize] = true;
                if is_passable_token(st, nb) {
                    queue.push_back((nb, dist + 1));
                }
                continue;
            }
            reachable.push(nb);
            visited[nb as usize] = true;
            queue.push_back((nb, dist + 1));
        }
    }
    reachable
}

/// `validate_movement_path`: existe caminho de até `max_steps` passos até `end`.
pub fn validate_movement_path(
    game: &Game,
    st: &State,
    start: crate::board::TileId,
    end: crate::board::TileId,
    max_steps: i32,
    pass_through: bool,
) -> bool {
    let actor = st.current_actor;
    if max_steps <= 0 || start == end || is_obstacle_for_actor(game, st, end, actor) {
        return false;
    }
    let mut visited = vec![false; game.board.tiles.len()];
    visited[start as usize] = true;
    let mut queue = std::collections::VecDeque::from([(start, 0)]);
    while let Some((cur, dist)) = queue.pop_front() {
        if cur == end {
            return true;
        }
        if dist >= max_steps {
            continue;
        }
        for nb in game.board.neighbors[cur as usize].iter().flatten().copied() {
            if visited[nb as usize] {
                continue;
            }
            if !pass_through && nb != end && is_obstacle_for_actor(game, st, nb, actor) && !is_passable_token(st, nb) {
                continue;
            }
            visited[nb as usize] = true;
            queue.push_back((nb, dist + 1));
        }
    }
    false
}

/// `can_be_moved`/`can_be_pushed`/`can_be_swapped`/`can_be_placed` (`validation_displacement.py`)
/// sem a casa de destino: só `PLACEMENT_PREVENTION` impede (`kind` é o `DisplacementType`).
pub fn can_be_displaced(st: &State, _unit: EntityId, kind: &str) -> bool {
    if !st.active_effects.is_empty() {
        not_ported!("deslocamento ({kind}) com efeitos ativos (PLACEMENT_PREVENTION)");
    }
    true
}
