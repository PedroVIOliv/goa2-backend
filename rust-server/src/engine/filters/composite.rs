//! Filters from `filters_composite.py`: the `apply` of each (those with their own binding live in `mod.rs`).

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
                // Units only: neither token nor the Turret (`get_unit`).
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
                // `RangeFilter(max_range=1, origin_hex_key=...)`: adjacent and in the same reality
                // (the candidate unit counts in the topology query).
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
            // The sub-filters measure from the candidate's tile: one binding per candidate.
            let bound: Vec<Bound> = sub_filters
                .iter()
                .map(|f| f.bind_at(game, st, Some(hex(origin))))
                .collect();
            let count = (0..st.entities.len() as EntityId)
                .filter(|e| st.pos[*e as usize].is_some())
                // `get_unit` or `get_units_and_tokens`: the Turret is neither a unit nor a token.
                .filter(|e| match st.entities[*e as usize].kind {
                    EntityKind::Turret => false,
                    EntityKind::Token(_) => *include_tokens,
                    _ => true,
                })
                .filter(|e| bound.iter().all(|b| b.check(game, st, Cand::Entity(*e))))
                .count();
            count >= *min_count as usize && max_count.is_none_or(|m| count <= m as usize)
        }
        _ => unreachable!("filter from another file"),
    }
}
