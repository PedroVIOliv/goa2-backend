//! Razzle's filters. Kept out of `units::apply` on purpose (hot function): only she uses them.
//! Reference: `filters_units.py` (`HeroPieceFilter`, `CanRepeatFilter`).

use super::{Cand, Filter};
use crate::domain::state::{EntityKind, Game, State};
use crate::engine::steps::utility::can_repeat_action;

#[inline(never)]
pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    let Cand::Entity(e) = c else { return false };
    match f {
        // A piece of the acting hero; `exclude_acting` removes the one acting now.
        Filter::HeroPiece { exclude_acting } => {
            let EntityKind::HeroPiece { hero } = st.entities[e as usize].kind else {
                return false;
            };
            st.actor_hero() == Some(hero) && !(*exclude_acting && st.acting_piece() == Some(e))
        }
        Filter::CanRepeat => can_repeat_action(game, st, e),
        _ => unreachable!("filter from another file"),
    }
}
