//! NebKher's filters: the token next to the candidate and the card in the previous slot. Kept out of
//! `units::apply` on purpose (hot function): nobody besides her uses them. Reference:
//! `filters_units.py` (`AdjacentToTokenFilter`) and `filters_cards.py` (`HasPreviousSlotCardFilter`).

use super::{Cand, Filter, cand_tile};
use crate::domain::state::{EntityKind, Game, State};
use crate::engine::topology;

#[inline(never)]
pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        // The candidate is next to a token of the type that, in turn, is within `max_range`
        // of whoever acts (both looks respect the topology).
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
        // The previous turn's slot has a card (on the first turn there is no previous slot).
        Filter::HasPreviousSlotCard => {
            let Cand::Entity(e) = c else { return false };
            let Some(h) = st.hero_of(e) else { return false };
            (st.turn as usize)
                .checked_sub(2)
                .and_then(|slot| st.heroes[h as usize].played.get(slot))
                .is_some_and(Option::is_some)
        }
        _ => unreachable!("filter from another file"),
    }
}
