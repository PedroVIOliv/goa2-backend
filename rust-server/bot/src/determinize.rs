//! The hidden draw: the search plays on a copy of the state in which what the perspective hero does not
//! see was drawn again among the hypotheses the public supports.
//!
//! Reference: `automata/runtime/determinize.py` (`determinize`, `_determinize_hero`,
//! `_apply_loadout_hypothesis`) and `goa2/domain/card_knowledge.py` (the hypotheses, in
//! `knowledge::hypotheses`). The draw spends the same words of CPython's `random.Random`, in the
//! same order (`PyRandom`). **Since B12 (09/12/2026) it does not equal Python's draw any more**
//! where Python's was wrong: see "What the perspective sees stays" below. The Rust is the reference
//! for the bot and the generation; the draw is checked against its own record (`tests/hidden.rs`).
//!
//! **What is drawn.** Only in planning (the only phase with hidden commitments); in
//! any other it is just a copy, without spending a word. For each hero who is not the perspective,
//! teammates included, in table order: (1) the cards they confirmed and the perspective does not see
//! go back to the hand (`uncommit_card`, the engine's undo); (2) draws a deck among the upgrade hypotheses
//! that the level, the items and the cards revealed in public allow (the hand, the discard, the
//! played slots and the state of each ordinary card are redone); (3) each card they had
//! confirmed is drawn again from the new hand and confirmed (`commit_card`). The perspective's
//! own confirmation leaves the list while the others recommit and comes back at the end: without that, the
//! last confirmation would close planning and reveal the cards on the copy.
//!
//! **What the perspective sees stays (B12).** The cards a hero has played face up (the played slots)
//! or discarded this round are public, and the hypotheses of `knowledge::hypotheses` only look at the
//! revealed tier II and III cards. Python drew a loadout that contradicted a tier I card on the table
//! (Brogan upgraded green and played `brutal_jab`, blue tier I; the world upgraded blue) and
//! `_apply_loadout_hypothesis` took the card off the table: 833 of 4,879 calls recorded from Python.
//! Now `seen_on_table` lists the ordinary cards of the hero the perspective sees on the table, every
//! rung of the item ladder keeps only the hypotheses that have them in play (`keeps`), and `apply`
//! leaves the discard pile in its order (it is public). Where no hypothesis is contradicted the draw
//! is the same words as before.
//!
//! **A single rule for "what hero X sees".** The rule is `visibility::card_visible_to`, the same one that
//! filters the server's events; the frontend hides the same cards in the view (`view::build`).
//! Here it decides which confirmations are secret for the perspective. The test (`tests/hidden.rs`)
//! checks the inverse: what the perspective sees (each card with `Some(true)` and the frontend view
//! of it) is equal in the copy and in the true state.
//!
//! **Who calls.** It needs `Game::tracks_reveals` on (`goa2_bot::create` turns it on) for the
//! revealed cards to limit the hypotheses; without it the public seems to have seen nothing and the
//! hypotheses are wider (the result is valid, only less informed than Python's). The
//! true state never changes (`st` is a shared reference).

use crate::knowledge::{self, Hypothesis, Items};
use goa2::data::{CardState, Color, Tier};
use goa2::domain::state::{CardId, Game, Phase, State};
use goa2::domain::visibility::card_visible_to;
use goa2::engine::phases::{commit_card, uncommit_card};
use goa2::error::InputError;
use goa2::py::PyRandom;
use std::fmt;

/// Why the draw did not come out. Neither happens in a real game: Python raises
/// `ValueError` and `IndexError` in the same cases.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The perspective is not a hero of the game.
    UnknownHero(u8),
    /// The drawn hand ended up empty with a card left to confirm.
    EmptyHand(u8),
    /// The engine refused to go back or to confirm a card.
    Engine(InputError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnknownHero(h) => write!(f, "unknown perspective: hero {h}"),
            Error::EmptyHand(h) => write!(f, "hero {h} has no hand left to confirm the card"),
            Error::Engine(e) => write!(f, "the engine refused the draw: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<InputError> for Error {
    fn from(e: InputError) -> Error {
        Error::Engine(e)
    }
}

/// `determinize`: a copy of `st` in which what `perspective` does not see was drawn from `rng`.
///
/// Outside planning it is just the copy (no word spent).
pub fn determinize(
    game: &Game,
    st: &State,
    perspective: u8,
    rng: &mut PyRandom,
) -> Result<State, Error> {
    draw(game, st, perspective, rng, 0)
}

/// `determinize` pretending that the first `skipped` attempts to find hypotheses (exact items,
/// then items with leftover effect) found none. The two fallback paths are defenses
/// that a real game almost never triggers; the regression test (`tests/hidden.rs`) forces them
/// so that they stay covered. Not for the search's use.
#[doc(hidden)]
pub fn determinize_after_failed_attempts(
    game: &Game,
    st: &State,
    perspective: u8,
    rng: &mut PyRandom,
    skipped: usize,
) -> Result<State, Error> {
    draw(game, st, perspective, rng, skipped)
}

fn draw(
    game: &Game,
    st: &State,
    perspective: u8,
    rng: &mut PyRandom,
    skipped: usize,
) -> Result<State, Error> {
    let mut world = st.clone();
    if world.phase != Phase::Planning {
        return Ok(world);
    }
    if perspective as usize >= game.heroes.len() {
        return Err(Error::UnknownHero(perspective));
    }
    // The perspective's slot stays open: re-confirming the last hidden card cannot close
    // planning on the copy (Python's `pending_inputs.pop`; the return is at the end of the list).
    let own = world
        .pending_inputs
        .iter()
        .position(|(h, _)| *h == perspective)
        .map(|at| world.pending_inputs.remove(at));
    for hero in 0..game.heroes.len() as u8 {
        if hero != perspective {
            resample_hero(game, &mut world, perspective, hero, rng, skipped)?;
        }
    }
    if let Some(entry) = own {
        world.pending_inputs.push(entry);
    }
    Ok(world)
}

/// `_determinize_hero`: `hero`'s deck and confirmed cards, drawn again.
fn resample_hero(
    game: &Game,
    st: &mut State,
    perspective: u8,
    hero: u8,
    rng: &mut PyRandom,
    skipped: usize,
) -> Result<(), Error> {
    let first = st
        .pending_inputs
        .iter()
        .find(|(h, _)| *h == hero)
        .and_then(|entry| entry.1);
    let second = st.heroes[hero as usize].pending_second;
    let was_done = st.heroes[hero as usize].planning_done;
    // Only what the perspective does not see is drawn again: in planning every confirmation is secret.
    let hidden = [first, second]
        .into_iter()
        .flatten()
        .filter(|&c| card_visible_to(game, st, c, Some(perspective)) != Some(true))
        .count();
    // The engine's return in order (the second card before the first): everything stays coherent.
    for _ in 0..hidden {
        uncommit_card(st, hero)?;
    }

    // What the perspective sees lying on the table is public: every hypothesis has to keep it there
    // (B12). The revealed tier I cards do not limit `knowledge::hypotheses` (a tier I card shown in
    // an earlier round does not say the colour is still at tier I), but a tier I card on the table
    // this round does.
    let seen = seen_on_table(game, st, hero, perspective);
    let fit = |found: Option<Vec<Hypothesis>>| {
        found.map(|mut list| {
            list.retain(|h| seen.iter().all(|&c| keeps(game, h, c)));
            list
        })
    };
    let name = game.heroes[hero as usize].name.as_str();
    let hypotheses = if knowledge::has_standard_loadout(name) {
        // The public (items and revealed cards) limits the deck; if nothing matches, it tries to accept an item
        // coming from an effect and, last, only the revealed cards.
        let mut found = Some(Vec::new());
        for (rung, items) in [Items::Exactly, Items::AtMost, Items::Any]
            .into_iter()
            .enumerate()
        {
            if found.as_ref().is_some_and(Vec::is_empty) {
                found = if rung < skipped {
                    Some(Vec::new())
                } else {
                    fit(knowledge::hypotheses(game, st, hero, items, true))
                };
            }
        }
        found
    } else {
        // Min, Dodger and Snorri swap or derive cards: revealed ones and items do not say the deck.
        fit(knowledge::hypotheses(game, st, hero, Items::Any, false))
    };
    if let Some(list) = hypotheses
        && !list.is_empty()
    {
        let pick = rng.randbelow(list.len() as u32) as usize;
        apply(game, st, hero, &list[pick]);
    }
    // A structure the public does not explain: the deck stays as it is and only the confirmations are
    // drawn, from the hand the hero already has.

    for _ in 0..hidden {
        let hand = &st.heroes[hero as usize].hand;
        if hand.is_empty() {
            return Err(Error::EmptyHand(hero));
        }
        let card = hand[rng.randbelow(hand.len() as u32) as usize];
        commit_card(game, st, hero, card)?;
    }
    if was_done {
        st.heroes[hero as usize].planning_done = true;
    }
    Ok(())
}

/// Red, blue or green, tier I to III: the cards a loadout hypothesis redraws (`apply`).
fn ordinary(game: &Game, c: CardId) -> bool {
    let def = &game.cards[c as usize];
    matches!(def.color, Some(Color::Red | Color::Blue | Color::Green))
        && matches!(def.tier, Tier::I | Tier::Ii | Tier::Iii)
}

/// Does the loadout of `hypothesis` have `c` in play? An upgrade card (tier II or III) is when the
/// hypothesis lists it; a tier I card is while its colour was not upgraded.
fn keeps(game: &Game, hypothesis: &Hypothesis, c: CardId) -> bool {
    let def = &game.cards[c as usize];
    hypothesis.active.contains(&c)
        || (def.tier == Tier::I
            && ordinary(game, c)
            && !hypothesis
                .active
                .iter()
                .any(|&a| game.cards[a as usize].color == def.color))
}

/// The ordinary cards of `hero` that `perspective` sees on the table: the played slots and the
/// discard pile, face up. Cards go back to the hand and the upgrades happen at the end of the round,
/// so in planning these are all from this round and in the loadout that is playing now. (A card in
/// the turn slot or the second slot is face down in planning: it is the confirmation, already back
/// in the hand.)
fn seen_on_table(game: &Game, st: &State, hero: u8, perspective: u8) -> Vec<CardId> {
    let hs = &st.heroes[hero as usize];
    hs.played
        .iter()
        .flatten()
        .chain(&hs.discard)
        .copied()
        .filter(|&c| {
            ordinary(game, c) && card_visible_to(game, st, c, Some(perspective)) == Some(true)
        })
        .collect()
}

/// `_apply_loadout_hypothesis`: redoes the hero's ordinary cards (the three colors, levels I to III)
/// from the drawn deck, keeping the special ones and what was already played or discarded.
fn apply(game: &Game, st: &mut State, hero: u8, hypothesis: &Hypothesis) {
    let def = |c: CardId| &game.cards[c as usize];
    let ordinary = |c: CardId| ordinary(game, c);
    let tier_number = |c: CardId| match def(c).tier {
        Tier::I => 1u8,
        Tier::Ii => 2,
        _ => 3,
    };
    let color_slot = |c: CardId| match def(c).color {
        Some(Color::Red) => 0,
        Some(Color::Blue) => 1,
        _ => 2,
    };
    let is_active = |c: CardId| keeps(game, hypothesis, c);
    let deck = game.heroes[hero as usize].deck.clone();
    let mut active_tiers = [0u8; 3];
    for c in deck.clone().filter(|&c| ordinary(c) && is_active(c)) {
        active_tiers[color_slot(c)] = tier_number(c);
    }

    let hs = &mut st.heroes[hero as usize];
    // Where each already-played active card was (the slot).
    let played_at: Vec<(CardId, usize)> = hs
        .played
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.filter(|&c| is_active(c)).map(|c| (c, i)))
        .collect();

    hs.hand.retain(|&c| !ordinary(c));
    // The discard pile is public and in order (B12): its active cards stay where they are.
    hs.discard.retain(|&c| !ordinary(c) || is_active(c));
    for slot in hs.played.iter_mut() {
        if slot.is_some_and(ordinary) {
            *slot = None;
        }
    }
    if hs.current.is_some_and(ordinary) {
        hs.current = None;
    }
    if hs.extra.is_some_and(ordinary) {
        hs.extra = None;
    }
    for c in deck.filter(|&c| ordinary(c)) {
        let card = &mut st.cards[c as usize];
        card.facedown = false;
        card.played_this_round = false;
        if hypothesis.items.contains(&c) {
            card.set_state(CardState::Item);
        } else if is_active(c) {
            if let Some(&(_, at)) = played_at.iter().find(|(p, _)| *p == c) {
                card.set_state(CardState::Resolved);
                card.played_this_round = true;
                hs.played[at] = Some(c);
            } else if hs.discard.contains(&c) {
                card.set_state(CardState::Discard);
                card.played_this_round = true;
            } else {
                card.set_state(CardState::Hand);
                hs.hand.push(c);
            }
        } else if tier_number(c) < active_tiers[color_slot(c)] {
            card.set_state(CardState::Retired);
        } else {
            card.set_state(CardState::Deck);
        }
    }
}
