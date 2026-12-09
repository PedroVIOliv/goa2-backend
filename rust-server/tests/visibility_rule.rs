//! `visibility::card_visible_to`, the single rule for "what hero X sees" (the server's, the bot's
//! `determinize` and the bot's translation): the turn's second card (`extra`, Emmitt and
//! Alternative Timelines) follows the same rule as the current turn's card, as in Python's `_card_location`
//! (`extra_turn`): the owner sees it; the others only after it is turned face up.

use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::visibility::card_visible_to;

#[test]
fn the_extra_card_follows_the_rule_of_the_current_card() {
    let heroes = goa2::data::heroes().unwrap();
    let (game, mut st) = create_game(
        Board::builtin("forgotten_island").unwrap(),
        &heroes,
        &["Arien"],
        &["Brogan"],
        GameType::Quick,
        1,
    )
    .unwrap();
    let card = game.heroes[0].deck.start;
    st.heroes[0].hand.retain(|&c| c != card);
    st.heroes[0].extra = Some(card);

    // Face down: only the owner sees it (and not the spectator or the opponent).
    st.cards[card as usize].facedown = true;
    assert_eq!(card_visible_to(&game, &st, card, Some(0)), Some(true));
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(false));
    assert_eq!(card_visible_to(&game, &st, card, None), Some(false));

    // Face up (revealed): everyone sees it.
    st.cards[card as usize].facedown = false;
    assert_eq!(card_visible_to(&game, &st, card, Some(0)), Some(true));
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(true));
    assert_eq!(card_visible_to(&game, &st, card, None), Some(true));

    // The current turn's card is the same.
    st.heroes[0].extra = None;
    st.heroes[0].current = Some(card);
    st.cards[card as usize].facedown = true;
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(false));
    st.cards[card as usize].facedown = false;
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(true));
}
