//! Filtros de `filters_composite.py`: o `apply` de cada um (os que têm preparo próprio ficam em `mod.rs`).

use super::{Bound, Cand, Filter, cand_tile};
use crate::domain::board::TileId;
use crate::domain::state::{EntityId, EntityKind, Game, State};
use crate::engine::topology;

pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    match f {
        Filter::ChargeAnchor { heroes_only } => {
            let Some(o) = cand_tile(st, c) else {
                return false;
            };
            let team = Filter::Team {
                relation: crate::engine::combat::Relation::Enemy,
            }
            .bind(game, st);
            let immunity = Filter::Immunity.bind(game, st);
            (0..st.entities.len() as EntityId).any(|e| {
                // Só unidades: nem ficha nem a Turret (`get_unit`).
                if matches!(
                    st.entities[e as usize].kind,
                    crate::domain::state::EntityKind::Token(_)
                        | crate::domain::state::EntityKind::Turret
                ) {
                    return false;
                }
                let Some(p) = st.pos[e as usize] else {
                    return false;
                };
                // `RangeFilter(max_range=1, origin_hex_key=...)`: ao lado e na mesma realidade
                // (a unidade candidata conta na consulta da topologia).
                if hex(o).distance(hex(p)) > 1
                    || !topology::are_connected(game, st, hex(o), hex(p), &[e])
                {
                    return false;
                }
                (!*heroes_only || st.hero_of(e).is_some())
                    && team.check(game, st, Cand::Entity(e))
                    && immunity.check(game, st, Cand::Entity(e))
            })
        }
        Filter::CountMatch {
            sub_filters,
            min_count,
            max_count,
            include_tokens,
        } => {
            let Some(origin) = cand_tile(st, c) else {
                return false;
            };
            // Os sub-filtros medem a partir da casa do candidato: um preparo por candidato.
            let bound: Vec<Bound> = sub_filters
                .iter()
                .map(|f| f.bind_at(game, st, Some(hex(origin))))
                .collect();
            let count = (0..st.entities.len() as EntityId)
                .filter(|e| st.pos[*e as usize].is_some())
                // `get_unit` ou `get_units_and_tokens`: a Turret não é unidade nem ficha.
                .filter(|e| match st.entities[*e as usize].kind {
                    EntityKind::Turret => false,
                    EntityKind::Token(_) => *include_tokens,
                    _ => true,
                })
                .filter(|e| bound.iter().all(|b| b.check(game, st, Cand::Entity(*e))))
                .count();
            count >= *min_count as usize && max_count.is_none_or(|m| count <= m as usize)
        }
        _ => unreachable!("filtro de outro arquivo"),
    }
}
