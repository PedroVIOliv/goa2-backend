//! Filtros do Emmitt: o que um herói já resolveu neste turno e onde as unidades estavam no começo
//! dele. Fora do `units::apply` de propósito (função quente): ninguém além do Emmitt os usa.
//! Referência: `filters_cards.py` (`HasResolvedCardFilter`) e `filters_units.py`
//! (`HasTurnStartPositionFilter`, `RemainedInPlaceFilter`).

use super::{Cand, Filter};
use crate::data::CardState;
use crate::domain::state::{Game, State};

#[inline(never)]
pub(super) fn apply(f: &Filter, _game: &Game, st: &State, c: Cand) -> bool {
    let Cand::Entity(e) = c else { return false };
    match f {
        // Resolveu neste turno: a vaga do turno está preenchida, ou a carta da vez já está
        // RESOLVIDA mas ainda não foi guardada (a janela do próprio turno e a do controle de ação).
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
        // Estava no tabuleiro na virada do turno, tenha andado depois ou não.
        Filter::HasTurnStartPosition => start_position(st, e).is_some(),
        // Está na casa exata em que estava na virada do turno (sair e voltar conta como ficar;
        // ser deslocado por outro conta como ter saído).
        Filter::RemainedInPlace => {
            start_position(st, e).is_some_and(|t| st.pos[e as usize] == Some(t))
        }
        _ => unreachable!("filtro de outro arquivo"),
    }
}

/// `state.last_turn_positions.get(unit)`.
pub(crate) fn start_position(
    st: &State,
    e: crate::domain::state::EntityId,
) -> Option<crate::domain::board::TileId> {
    st.last_turn_positions.get(e as usize).copied().flatten()
}
