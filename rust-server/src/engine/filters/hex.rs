//! Filters from `filters_hex.py`: the `apply` of each (those with their own binding live in `mod.rs`).

use super::{Cand, Filter, cand_tile};
use crate::domain::board::TileId;
use crate::domain::rules_version;
use crate::domain::state::{EntityId, Game, State};
use crate::engine::rules;
use crate::engine::topology;

pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        Filter::HasEmptyNeighbor => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology::neighbor_slots(game, st, t)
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
            let has_adj = topology::neighbor_slots(game, st, t)
                .iter()
                .flatten()
                .any(|n| {
                    // "the Battle Zone" counts as "one" on a multi-lane map.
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
                        && (!*is_empty
                            || !rules::is_obstacle_for_actor(game, st, *n, st.current_actor))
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
            // A tile off the map is the edge, which counts as an obstacle.
            let count = topology::neighbor_slots(game, st, t)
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
            // Off the map is the edge, which counts as terrain.
            let has_terrain = topology::neighbor_slots(game, st, t)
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
        _ => unreachable!("filter from another file"),
    }
}

/// `_has_tide_of_darkness` (`scripts/dodger_effects.py`): the hero has Dodger's ultimate at
/// level 8. It counts "while he does an action": every tile counts as a battle zone and as a
/// friendly minion spawn point.
pub fn has_tide_of_darkness(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.cards[u as usize].effect_id == "tide_of_darkness")
}

/// `_count_empty_spawn_points` (`scripts/dodger_effects.py`): the empty spawn points (minion-only,
/// with `minion_only`) of a battle zone within `radius` of the hero. With Tide of Darkness
/// every tile without an obstacle counts.
pub fn count_empty_spawn_points(
    game: &Game,
    st: &State,
    hero: u8,
    radius: i32,
    minion_only: bool,
) -> i32 {
    let me = st.hero_entity(hero);
    let Some(from) = st.hero_pos(hero) else {
        return 0;
    };
    let tide = has_tide_of_darkness(game, st, hero);
    if st.battle_zones.is_empty() && !tide {
        return 0;
    }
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
            || topology::distance(game, st, from, tile.hex, &[]) > radius
        {
            continue;
        }
        if is_empty_for(game, st, t, me) {
            count += 1;
        }
    }
    count
}

/// `_is_empty_for` (`scripts/dodger_effects.py`): empty from the point of view of `hero`. From
/// `EMPTY_MEANS_NOT_OBSTACLE` on, a tile that is an obstacle only for the performer (Static Barrier,
/// Takahide's Spinning Blade) is not empty; before it, empty meant no terrain and no occupant.
fn is_empty_for(game: &Game, st: &State, t: TileId, hero: EntityId) -> bool {
    if game.rules_since(rules_version::EMPTY_MEANS_NOT_OBSTACLE) {
        !rules::is_obstacle_for_actor(game, st, t, Some(hero))
    } else {
        !game.board.tile(t).terrain && st.occupant[t as usize].is_none()
    }
}

/// `_is_adjacent_to_empty_spawn_in_battle_zone` (`scripts/dodger_effects.py`): the tile `at` (of an
/// enemy, if so) has an empty battle-zone spawn point next to it. With `hero`'s Tide of
/// Darkness, any empty neighbor will do.
pub fn adjacent_to_empty_spawn_in_battle_zone(
    game: &Game,
    st: &State,
    at: TileId,
    hero: u8,
) -> bool {
    let me = st.hero_entity(hero);
    let tide = has_tide_of_darkness(game, st, hero);
    topology::neighbor_slots(game, st, at)
        .iter()
        .flatten()
        .any(|&n| {
            let tile = game.board.tile(n);
            (tide
                || (tile.spawn.is_some()
                    && tile.zone.is_some_and(|z| st.battle_zones.contains(&z))))
                && is_empty_for(game, st, n, me)
        })
}

/// The tile has a spawn point (minion-only, with `minion_only`).
fn spawn_counts(game: &Game, t: TileId, minion_only: bool) -> bool {
    game.board.tile(t).spawn.is_some_and(|i| {
        !minion_only
            || matches!(
                game.board.spawn_points[i as usize].kind,
                crate::domain::board::SpawnKind::Minion(_)
            )
    })
}

/// `_actor_has_tide_of_darkness`: the filters' form, on whoever acts.
fn actor_has_tide_of_darkness(game: &Game, st: &State) -> bool {
    st.current_actor
        .and_then(|a| st.hero_of(a))
        .is_some_and(|h| has_tide_of_darkness(game, st, h))
}

/// `AdjacentToObstaclesFilter._over_the_top_applies`: with the Over the Top ultimate face
/// up (level 8), whoever acts treats every enemy hero as next to 3 obstacles.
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
