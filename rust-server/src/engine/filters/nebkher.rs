//! Filtros da NebKher: a ficha ao lado do candidato e a carta da vaga anterior. Fora do
//! `units::apply` de propósito (função quente): ninguém além dela os usa. Referência:
//! `filters_units.py` (`AdjacentToTokenFilter`) e `filters_cards.py` (`HasPreviousSlotCardFilter`).

use super::{Cand, Filter, cand_tile};
use crate::domain::state::{EntityKind, Game, State};
use crate::engine::topology;

#[inline(never)]
pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        // O candidato está ao lado de uma ficha do tipo que, por sua vez, está a até `max_range`
        // de quem age (os dois olhares respeitam a topologia).
        Filter::AdjacentToToken {
            token_type,
            max_range,
        } => {
            let (Some(cand), Some(actor)) = (cand_tile(st, c), st.current_actor) else {
                return false;
            };
            let Some(actor_tile) = st.pos[actor as usize] else {
                return false;
            };
            let hex = |t| game.board.tile(t).hex;
            let (cand_hex, actor_hex) = (hex(cand), hex(actor_tile));
            topology::connected_neighbors(game, st, cand_hex, &[])
                .into_iter()
                .filter_map(|n| game.board.tile_at(n).map(|t| (n, t)))
                .any(|(n, t)| {
                    st.occupant[t as usize].is_some_and(|o| {
                        matches!(st.entities[o as usize].kind, EntityKind::Token(k) if k == *token_type)
                            && topology::distance(game, st, actor_hex, n, &[]) <= *max_range
                    })
                })
        }
        // A vaga do turno anterior tem carta (no primeiro turno não há vaga anterior).
        Filter::HasPreviousSlotCard => {
            let Cand::Entity(e) = c else { return false };
            let Some(h) = st.hero_of(e) else { return false };
            (st.turn as usize)
                .checked_sub(2)
                .and_then(|slot| st.heroes[h as usize].played.get(slot))
                .is_some_and(Option::is_some)
        }
        _ => unreachable!("filtro de outro arquivo"),
    }
}
