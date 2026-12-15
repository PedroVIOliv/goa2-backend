//! Filters from `filters_units.py`: the `apply` of each (those with their own binding live in `mod.rs`).

use super::{Cand, Filter, Tag, cand_tile, ctx_entity};
use crate::domain::board::TileId;
use crate::domain::state::{EntityKind, Game, State};
use crate::engine::context::{Key, Val};
use crate::engine::rules;
use crate::engine::topology;

pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    match f {
        Filter::HasMarker(m) => {
            matches!(c, Cand::Entity(e) if st.markers[*m as usize].is_some_and(|x| x.target == e))
        }
        Filter::ContextIds { ids_key } => context_ids(st, *ids_key, c),
        Filter::AdjacencyToContext { target_key } => {
            let Some(target) = ctx_entity(st, *target_key).and_then(|e| st.pos[e as usize]) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            // `are_adjacent`: next to each other and in the same reality.
            hex(t).distance(hex(target)) == 1
                && topology::are_connected(game, st, hex(t), hex(target), &[])
        }
        Filter::CanBeMovedByActor => {
            let Cand::Entity(e) = c else { return false };
            st.current_actor.is_none_or(|a| {
                rules::can_be_displaced(
                    game,
                    st,
                    e,
                    a,
                    crate::engine::active::DisplacementType::Move,
                )
            })
        }
        Filter::UnitOnSpawnPoint => match c {
            Cand::Entity(e) => {
                st.pos[e as usize].is_some_and(|t| game.board.tile(t).spawn.is_some())
            }
            _ => false,
        },
        Filter::Adjacency(tags) => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            let Some(actor) = st.current_actor else {
                return false;
            };
            let actor_team = st.team_of(game, actor);
            topology::neighbor_slots(game, st, t)
                .iter()
                .flatten()
                .any(|n| {
                    let Some(occupant) = st.occupant[*n as usize] else {
                        return false;
                    };
                    let team = st.team_of(game, occupant);
                    let teams = team.is_some() && actor_team.is_some();
                    tags.iter().all(|tag| match tag {
                        Tag::Friendly => teams && team == actor_team && occupant != actor,
                        Tag::Enemy => teams && team != actor_team,
                        Tag::Hero => matches!(
                            st.entities[occupant as usize].kind,
                            EntityKind::Hero(_) | EntityKind::HeroPiece { .. }
                        ),
                        Tag::Minion => matches!(
                            st.entities[occupant as usize].kind,
                            EntityKind::Minion { .. }
                        ),
                    })
                })
        }
        Filter::TokenType(token_type) => {
            let Cand::Entity(e) = c else { return false };
            match st.entities[e as usize].kind {
                EntityKind::Token(t) => token_type.is_none_or(|want| want == t),
                _ => false,
            }
        }
        Filter::MinionTypes(types) => {
            let Cand::Entity(e) = c else { return false };
            match st.entities[e as usize].kind {
                EntityKind::Minion { kind, .. } => types.contains(&kind),
                // The illusion counts as a melee minion with ILLUSION_MINION_EQUIVALENCE.
                EntityKind::Token(crate::domain::state::TokenType::Illusion) => {
                    types.contains(&crate::domain::board::MinionType::Melee)
                        && crate::engine::active::is_equivalent_illusion(game, st, e)
                }
                _ => false,
            }
        }
        _ => unreachable!("filter from another file"),
    }
}

/// `ContextIdsFilter`: the unit is in the list stored in the key (the snapshot of
/// `SnapshotAdjacentHeroesStep`). Out of line: inside `apply`, the arm cost 3% on the benchmark
/// (the function is the hottest of the unit filters and the compiler inlines it differently).
#[inline(never)]
fn context_ids(st: &State, ids_key: Key, c: Cand) -> bool {
    match (c, st.ctx.some(ids_key)) {
        (Cand::Entity(e), Some(Val::List(ids))) => ids.contains(&Val::Entity(e)),
        _ => false,
    }
}
