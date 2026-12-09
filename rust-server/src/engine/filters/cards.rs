//! Filters from `filters_cards.py`: the `apply` of each (those with their own binding live in `mod.rs`).

use super::{Cand, Filter};
use crate::data::CardState;
use crate::domain::state::{CardId, Game, State};
use crate::engine::rules;
use crate::engine::steps::CardContainer;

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
        Filter::CardIn(allowed) => matches!(c, Cand::Card(card) if allowed.contains(&card)),
        Filter::CardsInContainer {
            container,
            min_cards,
            max_cards,
            exclude_facedown,
        } => {
            let Cand::Entity(e) = c else { return false };
            let Some(h) = st.hero_of(e) else { return false };
            let hero = &st.heroes[h as usize];
            let visible = |c: &CardId| !(*exclude_facedown && st.cards[*c as usize].facedown);
            let count = match container {
                CardContainer::Hand => hero.hand.iter().filter(|c| visible(c)).count(),
                CardContainer::Discard => hero.discard.iter().filter(|c| visible(c)).count(),
                CardContainer::Played => {
                    hero.played.iter().flatten().filter(|c| visible(c)).count()
                }
                // The hero's master list: all of his cards, wherever they are.
                CardContainer::Deck => game.heroes[h as usize]
                    .deck
                    .clone()
                    .filter(|c| visible(c))
                    .count(),
            };
            min_cards.is_none_or(|m| count >= m as usize)
                && max_cards.is_none_or(|m| count <= m as usize)
        }
        Filter::HasUnresolvedCard => {
            let Cand::Entity(e) = c else { return false };
            st.hero_of(e)
                .and_then(|h| st.heroes[h as usize].current)
                .is_some_and(|card| st.cards[card as usize].state == CardState::Unresolved)
        }
        _ => unreachable!("filter from another file"),
    }
}
