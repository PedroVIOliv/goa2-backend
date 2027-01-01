//! Emmitt's filters: what a hero has already resolved this turn and where the units were at the start
//! of it. Kept out of `units::apply` on purpose (hot function): nobody besides Emmitt uses them.
//! Reference: `filters_cards.py` (`HasResolvedCardFilter`) and `filters_units.py`
//! (`HasTurnStartPositionFilter`, `RemainedInPlaceFilter`).

use super::{Cand, Filter};
use crate::data::CardState;
use crate::domain::state::{Game, State};

#[inline(never)]
pub(super) fn apply(f: &Filter, _game: &Game, st: &State, c: Cand) -> bool {
    let Cand::Entity(e) = c else { return false };
    match f {
        // Resolved this turn: the turn's slot is filled, or the turn's card is already
        // RESOLVED but not yet stored (the window of the turn itself and that of the action control).
        Filter::HasResolvedCard => {
            let Some(h) = st.hero_of(e) else { return false };
            let hero = &st.heroes[h as usize];
            hero.current
                .is_some_and(|card| st.cards[card as usize].state == CardState::Resolved)
                || (st.turn as usize)
                    .checked_sub(1)
                    .and_then(|slot| hero.played.get(slot))
                    .is_some_and(Option::is_some)
        }
        // Was on the board at the turn change, whether it moved afterwards or not.
        Filter::HasTurnStartPosition => start_position(st, e).is_some(),
        // Is on the exact tile it was on at the turn change (leaving and coming back counts as staying;
        // being displaced by another counts as having left).
        Filter::RemainedInPlace => {
            start_position(st, e).is_some_and(|t| st.pos[e as usize] == Some(t))
        }
        _ => unreachable!("filter from another file"),
    }
}

/// `state.last_turn_positions.get(unit)`.
pub(crate) fn start_position(
    st: &State,
    e: crate::domain::state::EntityId,
) -> Option<crate::domain::board::TileId> {
    st.last_turn_positions.get(e as usize).copied().flatten()
}
