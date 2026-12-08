//! Filtros da Razzle. Fora do `units::apply` de propósito (função quente): só ela os usa.
//! Referência: `filters_units.py` (`HeroPieceFilter`, `CanRepeatFilter`).

use super::{Cand, Filter};
use crate::domain::state::{EntityKind, Game, State};
use crate::engine::steps::utility::can_repeat_action;

#[inline(never)]
pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    let Cand::Entity(e) = c else { return false };
    match f {
        // Uma peça do herói que age; `exclude_acting` tira a que age agora.
        Filter::HeroPiece { exclude_acting } => {
            let EntityKind::HeroPiece { hero } = st.entities[e as usize].kind else {
                return false;
            };
            st.actor_hero() == Some(hero) && !(*exclude_acting && st.acting_piece() == Some(e))
        }
        Filter::CanRepeat => can_repeat_action(game, st, e),
        _ => unreachable!("filtro de outro arquivo"),
    }
}
