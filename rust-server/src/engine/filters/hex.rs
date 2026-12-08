//! Filtros de `filters_hex.py`: o `apply` de cada um (os que têm preparo próprio ficam em `mod.rs`).

use super::{Cand, Filter, cand_tile, topology_guard};
use crate::domain::board::TileId;
use crate::domain::state::{EntityId, Game, State};
use crate::engine::rules;

pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        Filter::HasEmptyNeighbor => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "HasEmptyNeighborFilter");
            game.board.neighbors[t as usize]
                .iter()
                .flatten()
                .any(|n| !rules::is_obstacle_for_actor(game, st, *n, st.current_actor))
        }
        Filter::SpawnPoint {
            has_spawn_point,
            minion_only,
        } => match c {
            Cand::Tile(t) => spawn_counts(game, t, *minion_only) == *has_spawn_point,
            _ => false,
        },
        Filter::AdjacentSpawnPoint {
            is_empty,
            must_not_have,
            battle_zone_only,
            minion_only,
        } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "AdjacentSpawnPointFilter");
            let has_adj = game.board.neighbors[t as usize].iter().flatten().any(|n| {
                // "a Zona de Batalha" vale como "uma" em mapa de várias faixas.
                let in_battle = || {
                    actor_has_tide_of_darkness(game, st)
                        || game
                            .board
                            .tile(*n)
                            .zone
                            .is_some_and(|z| st.battle_zones.contains(&z))
                };
                spawn_counts(game, *n, *minion_only)
                    && (!*battle_zone_only || in_battle())
                    && (!*is_empty || !rules::is_obstacle_for_actor(game, st, *n, st.current_actor))
            });
            if *must_not_have { !has_adj } else { has_adj }
        }
        Filter::AdjacentToObstacles { min_count } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            if let Cand::Entity(e) = c
                && over_the_top_applies(game, st, e)
            {
                return true;
            }
            topology_guard(st, "AdjacentToObstaclesFilter");
            // A casa fora do mapa é a borda, que conta como obstáculo.
            let count = game.board.neighbors[t as usize]
                .iter()
                .filter(|n| {
                    n.is_none_or(|n| rules::is_obstacle_for_actor(game, st, n, st.current_actor))
                })
                .count();
            count >= *min_count as usize
        }
        Filter::AdjacentToTerrain { is_adjacent } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "AdjacentToTerrainFilter");
            // Fora do mapa é a borda, que conta como terreno.
            let has_terrain = game.board.neighbors[t as usize]
                .iter()
                .any(|n| n.is_none_or(|n| rules::is_terrain_hex(game, st, n)));
            has_terrain == *is_adjacent
        }
        Filter::Terrain { is_terrain } => match c {
            Cand::Tile(t) => rules::is_terrain_hex(game, st, t) == *is_terrain,
            _ => *is_terrain,
        },
        Filter::BattleZone => {
            let Cand::Tile(t) = c else { return false };
            actor_has_tide_of_darkness(game, st)
                || game
                    .board
                    .tile(t)
                    .zone
                    .is_some_and(|z| st.battle_zones.contains(&z))
        }
        Filter::SpawnPointTeam { friendly } => {
            let Cand::Tile(t) = c else { return false };
            let tile = game.board.tile(t);
            if actor_has_tide_of_darkness(game, st) {
                return *friendly && !tile.terrain;
            }
            let Some(sp) = tile.spawn.map(|i| game.board.spawn_points[i as usize]) else {
                return false;
            };
            if !matches!(sp.kind, crate::domain::board::SpawnKind::Minion(_)) {
                return false;
            }
            let Some(team) = st.current_actor.and_then(|a| st.team_of(game, a)) else {
                return false;
            };
            (sp.team == team) == *friendly
        }
        Filter::BatchCompletable { batch, slot } => {
            let Cand::Tile(t) = c else { return false };
            batch.completes_with(game, st, t, *slot as usize)
        }
        Filter::RemovalCompletable { batch, remaining } => {
            let Cand::Entity(token) = c else { return false };
            batch.completes_without(game, st, token, *remaining as usize)
        }
        _ => unreachable!("filtro de outro arquivo"),
    }
}

/// `_has_tide_of_darkness` (`scripts/dodger_effects.py`): o herói tem a ultimate do Dodger no
/// nível 8. Vale "enquanto ele faz uma ação": toda casa conta como zona de batalha e como
/// nascimento de lacaio amigo.
pub fn has_tide_of_darkness(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.cards[u as usize].effect_id == "tide_of_darkness")
}

/// `_count_empty_spawn_points` (`scripts/dodger_effects.py`): os pontos de nascimento vazios (só de
/// lacaio, com `minion_only`) de uma zona de batalha a `radius` do herói. Com a Tide of Darkness
/// toda casa sem obstáculo conta.
pub fn count_empty_spawn_points(
    game: &Game,
    st: &State,
    hero: u8,
    radius: i32,
    minion_only: bool,
) -> i32 {
    let me = st.hero_entity(hero);
    let Some(from) = st.pos[me as usize] else {
        return 0;
    };
    let tide = has_tide_of_darkness(game, st, hero);
    if st.battle_zones.is_empty() && !tide {
        return 0;
    }
    topology_guard(st, "TopologyService.distance");
    let from = game.board.tile(from).hex;
    let mut count = 0;
    for t in 0..game.board.tiles.len() as TileId {
        let tile = game.board.tile(t);
        if !tide
            && (!spawn_counts(game, t, minion_only)
                || !tile.zone.is_some_and(|z| st.battle_zones.contains(&z)))
        {
            continue;
        }
        if tile.terrain
            || st.occupant[t as usize].is_some()
            || tile.hex.distance(from) as i32 > radius
        {
            continue;
        }
        if !rules::is_obstacle_for_actor(game, st, t, Some(me)) {
            count += 1;
        }
    }
    count
}

/// `_is_adjacent_to_empty_spawn_in_battle_zone` (`scripts/dodger_effects.py`): a casa `at` (de um
/// inimigo, se for o caso) tem ao lado um nascimento vazio de zona de batalha. Com a Tide of
/// Darkness de `hero`, qualquer vizinha vazia serve.
pub fn adjacent_to_empty_spawn_in_battle_zone(
    game: &Game,
    st: &State,
    at: TileId,
    hero: u8,
) -> bool {
    topology_guard(st, "TopologyService.get_connected_neighbors");
    let me = st.hero_entity(hero);
    let tide = has_tide_of_darkness(game, st, hero);
    game.board.neighbors[at as usize]
        .iter()
        .flatten()
        .any(|&n| {
            let tile = game.board.tile(n);
            (tide
                || (tile.spawn.is_some()
                    && tile.zone.is_some_and(|z| st.battle_zones.contains(&z))))
                && !rules::is_obstacle_for_actor(game, st, n, Some(me))
        })
}

/// A casa tem ponto de nascimento (só de lacaio, com `minion_only`).
fn spawn_counts(game: &Game, t: TileId, minion_only: bool) -> bool {
    game.board.tile(t).spawn.is_some_and(|i| {
        !minion_only
            || matches!(
                game.board.spawn_points[i as usize].kind,
                crate::domain::board::SpawnKind::Minion(_)
            )
    })
}

/// `_actor_has_tide_of_darkness`: a forma dos filtros, sobre quem age.
fn actor_has_tide_of_darkness(game: &Game, st: &State) -> bool {
    st.current_actor
        .and_then(|a| st.hero_of(a))
        .is_some_and(|h| has_tide_of_darkness(game, st, h))
}

/// `AdjacentToObstaclesFilter._over_the_top_applies`: com a ultimate Over the Top virada para
/// cima (nível 8), quem age trata todo herói inimigo como ao lado de 3 obstáculos.
fn over_the_top_applies(game: &Game, st: &State, target: EntityId) -> bool {
    let Some(h) = st.current_actor.and_then(|a| st.hero_of(a)) else {
        return false;
    };
    if st.heroes[h as usize].level < 8 {
        return false;
    }
    let Some(ult) = game.heroes[h as usize].ultimate else {
        return false;
    };
    if st.cards[ult as usize].facedown || game.cards[ult as usize].effect_id != "over_the_top" {
        return false;
    }
    st.hero_of(target).is_some() && st.team_of(game, target) != st.team_of(game, st.hero_entity(h))
}
