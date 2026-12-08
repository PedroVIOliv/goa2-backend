//! Filtro do Gydion. Fora do `units::apply` de propósito (função quente): só o Banishment o usa.
//! Referência: `filters_units.py` (`CanBePlacedByActorFilter`).

use super::{Cand, Filter};
use crate::domain::state::{Game, State};
use crate::engine::active::DisplacementType;
use crate::engine::rules;

#[inline(never)]
pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        // Sem ator, passa. Com ele, só a prevenção de deslocamento (`PLACEMENT_PREVENTION`) que
        // bloqueia `PLACE` impede (`can_be_placed` sem destino).
        Filter::CanBePlacedByActor => {
            let Cand::Entity(e) = c else { return false };
            st.current_actor
                .is_none_or(|a| rules::can_be_displaced(game, st, e, a, DisplacementType::Place))
        }
        _ => unreachable!("filtro de outro arquivo"),
    }
}
