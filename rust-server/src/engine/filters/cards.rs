//! Filtros de `filters_cards.py`: o `apply` de cada um (os que têm preparo próprio ficam em `mod.rs`).

use super::{Cand, Filter};
use crate::data::CardState;
use crate::domain::state::{CardId, Game, State};
use crate::engine::rules;
use crate::engine::steps::CardContainer;
use crate::not_ported;

pub(super) fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        Filter::PlayedCard { action } => {
            let Cand::Entity(e) = c else { return false };
            let Some(h) = st.hero_of(e) else { return false };
            let hero = &st.heroes[h as usize];
            let slot = hero.played.get(st.turn as usize - 1).copied().flatten();
            slot.into_iter()
                .chain(hero.current)
                .any(|card| rules::current_primary(game, st, card) == Some(*action))
        }
        Filter::CardsInContainer {
            container,
            min_cards,
            max_cards,
            exclude_facedown,
        } => {
            let Cand::Entity(e) = c else { return false };
            let Some(h) = st.hero_of(e) else { return false };
            let hero = &st.heroes[h as usize];
            let cards: Vec<CardId> = match container {
                CardContainer::Hand => hero.hand.clone(),
                CardContainer::Discard => hero.discard.clone(),
                CardContainer::Played => hero.played.iter().flatten().copied().collect(),
                CardContainer::Deck => not_ported!("CardsInContainerFilter do baralho"),
            };
            let count = cards
                .iter()
                .filter(|c| !(*exclude_facedown && st.cards[**c as usize].facedown))
                .count();
            min_cards.is_none_or(|m| count >= m as usize)
                && max_cards.is_none_or(|m| count <= m as usize)
        }
        Filter::HasUnresolvedCard => {
            let Cand::Entity(e) = c else { return false };
            st.hero_of(e)
                .and_then(|h| st.heroes[h as usize].current)
                .is_some_and(|card| st.cards[card as usize].state == CardState::Unresolved)
        }
        _ => unreachable!("filtro de outro arquivo"),
    }
}
