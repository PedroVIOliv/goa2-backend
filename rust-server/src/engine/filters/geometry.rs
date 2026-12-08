//! Filtros de `filters_geometry.py`: o `apply` de cada um (os que têm preparo próprio ficam em `mod.rs`).

use super::{Cand, Filter, cand_tile, ctx_entity};
use crate::domain::board::{Hex, TileId};
use crate::domain::state::{EntityId, EntityKind, Game, State};
use crate::engine::UnitRef;
use crate::engine::context::{Key, Val};
use crate::engine::rules;
use crate::engine::steps::movement::ctx_hex;
use crate::engine::topology;

/// `InStraightLineFilter.apply`: a origem dada, ou quem age.
fn in_straight_line(game: &Game, st: &State, c: Cand, origin: Option<EntityId>) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    let Some(o) = origin.or(st.current_actor).and_then(|u| st.position(u)) else {
        return false;
    };
    let Some(t) = cand_tile(st, c) else {
        return false;
    };
    // Em linha reta e na mesma realidade (`TopologyService.is_straight_line`).
    hex(o).is_straight_line(hex(t)) && topology::are_connected(game, st, hex(o), hex(t), &[])
}

/// `FarthestEmptyAdjacentFilter.apply` da casa `t`. `occupied` são as casas já escolhidas do
/// lote (contam como ocupadas) e `freed` as que a busca do lote supõe livres (contam como
/// vazias); fora da busca, `freed` é vazio.
pub(crate) fn farthest_empty_adjacent(
    game: &Game,
    st: &State,
    t: TileId,
    origin: UnitRef,
    anchor_key: Key,
    occupied: &[TileId],
    freed: &[TileId],
) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    let origin = origin.resolve(st).and_then(|u| st.position(u));
    let anchor = ctx_entity(st, anchor_key).and_then(|u| st.position(u));
    let (Some(origin), Some(anchor)) = (origin, anchor) else {
        return false;
    };
    // As casas vazias ao lado da âncora, no mapa: `Tile.is_obstacle` (terreno ou ocupada), sem
    // o PETRIFY nem as barreiras. Só as conectadas à âncora (`get_connected_ring`), e a distância
    // até a origem é a da topologia (infinita entre realidades separadas).
    let mut farthest = None;
    let mut candidate_is_empty = false;
    for n in topology::connected_slots(game, st, anchor, &[])
        .into_iter()
        .flatten()
    {
        let blocked = game.board.tile(n).terrain || st.occupant[n as usize].is_some();
        if occupied.contains(&n) || (blocked && !freed.contains(&n)) {
            continue;
        }
        candidate_is_empty |= n == t;
        let d = topology::distance(game, st, hex(origin), hex(n), &[]);
        farthest = Some(farthest.map_or(d, |m: i32| m.max(d)));
    }
    candidate_is_empty && farthest == Some(topology::distance(game, st, hex(origin), hex(t), &[]))
}

pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    match f {
        Filter::FarthestEmptyAdjacent {
            origin,
            anchor_key,
            occupied,
        } => {
            let Cand::Tile(t) = c else { return false };
            // As casas das vagas de antes, guardadas no contexto pelas seleções do lote.
            let occupied: Vec<TileId> = occupied
                .iter()
                .filter_map(|k| ctx_hex(st, *k).and_then(|h| game.board.tile_at(h)))
                .collect();
            farthest_empty_adjacent(game, st, t, *origin, *anchor_key, &occupied, &[])
        }
        Filter::MaxEmptySpacesInLine { origin, max_empty } => {
            let Cand::Tile(t) = c else { return false };
            let Some(origin) = origin.resolve(st) else {
                return false;
            };
            let Some(o) = st.position(origin) else {
                return false;
            };
            // Fora de linha reta, `line_to` falha: não passa.
            let Some(path) = hex(o).line_to(hex(t)) else {
                return false;
            };
            // Só as casas do meio contam (a de chegada fica de fora), no mapa e vazias para
            // quem anda: obstáculo atravessado não gasta o limite.
            let empties = path[..path.len().saturating_sub(1)]
                .iter()
                .filter_map(|h| game.board.tile_at(*h))
                .filter(|p| !rules::is_obstacle_for_actor(game, st, *p, Some(origin)))
                .count();
            empties <= *max_empty as usize
        }
        Filter::InStraightLine { origin } => in_straight_line(game, st, c, *origin),
        Filter::InStraightLineFrom { origin_key } => {
            in_straight_line(game, st, c, st.ctx.entity(*origin_key))
        }
        Filter::StraightLinePath {
            origin,
            origin_key,
            pass_through,
        } => {
            let Cand::Tile(t) = c else { return false };
            // `origin_id`, depois `origin_key`, depois quem age; a unidade de origem também é
            // quem o Python passa como ator na checagem de obstáculos.
            let origin = origin
                .or_else(|| origin_key.and_then(|k| st.ctx.entity(k)))
                .or(st.current_actor);
            let Some(o) = origin.and_then(|u| st.position(u)) else {
                return false;
            };
            let Some(path) = hex(o).line_to(hex(t)) else {
                return false;
            };
            // As casas do meio têm de existir; atravessando obstáculos, é só isso.
            path[..path.len().saturating_sub(1)]
                .iter()
                .all(|h| match game.board.tile_at(*h) {
                    None => false,
                    Some(p) => {
                        *pass_through
                            || !rules::is_obstacle_for_actor(game, st, p, origin)
                            || rules::is_passable_token_for(st, p, origin)
                    }
                })
        }
        Filter::CoMoverValidHex {
            anchor_key,
            partner_key,
            ignore_path_obstacles,
        } => {
            let Cand::Tile(c) = c else { return false };
            let (Some(a), Some(p)) = (st.ctx.entity(*anchor_key), st.ctx.entity(*partner_key))
            else {
                return false;
            };
            let (Some(at), Some(pt)) = (st.pos[a as usize], st.pos[p as usize]) else {
                return false;
            };
            let hex = |t: TileId| game.board.tile(t).hex;
            let (ah, ph, ch) = (hex(at), hex(pt), hex(c));
            if at == pt || ch == ah || !ah.is_straight_line(ch) {
                return false;
            }
            let pd = Hex::new(
                ph.q.wrapping_add(ch.q.wrapping_sub(ah.q)),
                ph.r.wrapping_add(ch.r.wrapping_sub(ah.r)),
            );
            let actor = st.current_actor;
            // `_landing_ok`: no tabuleiro, sem outro ocupante, não terreno e, vazia, não obstáculo.
            let landing_ok = |t: Option<TileId>| {
                t.is_some_and(|t| match st.occupant[t as usize] {
                    Some(o) if o != a && o != p => false,
                    occupant => {
                        !rules::is_terrain_hex(game, st, t)
                            && (occupant.is_some()
                                || !rules::is_obstacle_for_actor(game, st, t, actor))
                    }
                })
            };
            // `_path_clear`: as casas do caminho (sem a última) livres, contando a casa de onde
            // o outro sai como vazia; mina deixa passar unidade, não ficha.
            let path_clear = |from: Hex, to: Hex, moved: EntityId, other: EntityId| {
                let Some(path) = from.line_to(to) else {
                    return false;
                };
                let moved_is_token = matches!(
                    st.entities[moved as usize].kind,
                    crate::domain::state::EntityKind::Token(_)
                );
                path[..path.len().saturating_sub(1)]
                    .iter()
                    .all(|h| match game.board.tile_at(*h) {
                        None => false,
                        Some(t) => {
                            st.occupant[t as usize] == Some(other)
                                || !rules::is_obstacle_for_actor(game, st, t, actor)
                                || (!moved_is_token && rules::is_passable_token(st, t))
                        }
                    })
            };
            landing_ok(Some(c))
                && landing_ok(game.board.tile_at(pd))
                && (*ignore_path_obstacles
                    || (path_clear(ah, ch, a, p) && path_clear(ph, pd, p, a)))
        }
        Filter::LineBehindTarget { target_key, length } => {
            let Some(target) = ctx_entity(st, *target_key).and_then(|e| st.position(e)) else {
                return false;
            };
            let Some(o) = st.current_actor.and_then(|a| st.position(a)) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            let Some(dir) = hex(o).direction_to(hex(target)) else {
                return false;
            };
            if t == target || hex(target).direction_to(hex(t)) != Some(dir) {
                return false;
            }
            topology::distance(game, st, hex(target), hex(t), &[]) <= *length
        }
        Filter::NotInStraightLine { origin } => {
            let Some(o) = origin.resolve(st).and_then(|u| st.position(u)) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            !(hex(o).is_straight_line(hex(t))
                && topology::are_connected(game, st, hex(o), hex(t), &[]))
        }
        Filter::RelativeDistance {
            reference_key,
            origin,
            operator,
        } => {
            let Some(o) = origin.resolve(st).and_then(|u| st.position(u)) else {
                return false;
            };
            let Some(reference) = ctx_entity(st, *reference_key).and_then(|e| st.position(e))
            else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            let new = topology::distance(game, st, hex(o), hex(t), &[]);
            let current = topology::distance(game, st, hex(o), hex(reference), &[]);
            operator.holds(i64::from(new), i64::from(current))
        }
        Filter::BetweenHexes {
            from_hex_key,
            to_hex_key,
        } => {
            let ctx_hex = |k: Key| match st.ctx.get(k) {
                Some(Val::Hex(h)) => Some(*h),
                _ => None,
            };
            let (Some(from), Some(to)) = (ctx_hex(*from_hex_key), ctx_hex(*to_hex_key)) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            // `line_to` vai até a casa de chegada, que não conta; fora de linha reta, nada passa.
            from != to
                && from
                    .line_to(to)
                    .is_some_and(|path| path[..path.len() - 1].contains(&hex(t)))
        }
        Filter::HasStraightLineDestination {
            distance,
            max_distance,
            pass_through,
        } => {
            let Cand::Entity(e) = c else { return false };
            let Some(origin) = st.pos[e as usize] else {
                return false;
            };
            let path_clear = Filter::StraightLinePath {
                origin: Some(e),
                origin_key: None,
                pass_through: *pass_through,
            };
            (0..6).any(|dir| {
                let mut h = hex(origin);
                for step in 1..=max_distance.unwrap_or(*distance) {
                    h = h.neighbor(dir);
                    // Fora do mapa, o resto do raio também não existe.
                    let Some(dest) = game.board.tile_at(h) else {
                        return false;
                    };
                    if step < *distance {
                        continue;
                    }
                    // `in_range`: o `RangeFilter` com topologia; fora da realidade, só pula.
                    if !topology::are_connected(game, st, hex(origin), h, &[e]) {
                        continue;
                    }
                    if !apply(&path_clear, game, st, Cand::Tile(dest)) {
                        return false;
                    }
                    if !rules::is_obstacle_for_actor(game, st, dest, st.current_actor) {
                        return true;
                    }
                }
                false
            })
        }
        Filter::ClearLineOfSight {
            blocked_by_units,
            blocked_by_terrain,
            blocked_by_obstacles,
            origin,
        } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            let Some(origin) = origin.resolve(st) else {
                return false;
            };
            let Some(o) = st.position(origin) else {
                return false;
            };
            // Fora de linha reta, `line_to` falha (o `ValueError`): não passa.
            let Some(path) = hex(o).line_to(hex(t)) else {
                return false;
            };
            // Só as casas do meio: a de chegada nunca bloqueia.
            path[..path.len().saturating_sub(1)].iter().all(|h| {
                let Some(p) = game.board.tile_at(*h) else {
                    return false;
                };
                if *blocked_by_terrain && rules::is_terrain_hex(game, st, p) {
                    return false;
                }
                if *blocked_by_units && let Some(occupant) = st.occupant[p as usize] {
                    // `get_unit`: herói e lacaio; ficha não bloqueia por aqui.
                    match st.entities[occupant as usize].kind {
                        EntityKind::Hero(_)
                        | EntityKind::HeroPiece { .. }
                        | EntityKind::Minion { .. } => {
                            return false;
                        }
                        // `get_unit`: a ficha (a ilusão também) não bloqueia a visão.
                        EntityKind::Token(_) | EntityKind::Turret => {}
                    }
                }
                !(*blocked_by_obstacles && rules::is_obstacle_for_actor(game, st, p, Some(origin)))
            })
        }
        Filter::SpaceBehindEmpty { origin } => {
            let Cand::Entity(e) = c else { return false };
            let Some(origin) = origin.resolve(st) else {
                return false;
            };
            let (Some(o), Some(t)) = (st.position(origin), st.pos[e as usize]) else {
                return false;
            };
            // O candidato mais a diferença para a origem, dentro do mapa e livre para a origem.
            let (o, t) = (hex(o), hex(t));
            let behind = |a: i8, b: i8| i8::try_from(2 * i16::from(a) - i16::from(b)).ok();
            let (Some(q), Some(r)) = (behind(t.q, o.q), behind(t.r, o.r)) else {
                return false;
            };
            game.board
                .tile_at(Hex::new(q, r))
                .is_some_and(|b| !rules::is_obstacle_for_actor(game, st, b, Some(origin)))
        }
        Filter::SameDirectionFromOrigin {
            origin,
            origin_hex_key,
            reference_key,
        } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            let origin_hex = match origin_hex_key {
                Some(k) => ctx_hex(st, *k),
                None => origin.resolve(st).and_then(|u| st.position(u)).map(&hex),
            };
            let Some(origin_hex) = origin_hex else {
                return false;
            };
            let Some(reference) = ctx_hex(st, *reference_key) else {
                return false;
            };
            // A mesma realidade da origem: a divisão bloqueia "a direção do movimento".
            if !topology::are_connected(game, st, origin_hex, hex(t), &[]) {
                return false;
            }
            let dir = origin_hex.direction_to(reference);
            dir.is_some() && origin_hex.direction_to(hex(t)) == dir
        }
        _ => unreachable!("filtro de outro arquivo"),
    }
}
