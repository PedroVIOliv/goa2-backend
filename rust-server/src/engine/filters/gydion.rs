//! Gydion's filter. Kept out of `units::apply` on purpose (hot function): only Banishment uses it.
//! Reference: `filters_units.py` (`CanBePlacedByActorFilter`).

use super::{Cand, Filter};
use crate::domain::state::{Game, State};
use crate::engine::active::DisplacementType;
use crate::engine::rules;

#[inline(never)]
pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        // With no actor, it passes. With one, only the displacement prevention (`PLACEMENT_PREVENTION`) that
        // blocks `PLACE` stops it (`can_be_placed` with no destination).
        Filter::CanBePlacedByActor => {
            let Cand::Entity(e) = c else { return false };
            st.current_actor
                .is_none_or(|a| rules::can_be_displaced(game, st, e, a, DisplacementType::Place))
        }
        _ => unreachable!("filter from another file"),
    }
}
