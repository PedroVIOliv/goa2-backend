//! `visibility::card_visible_to`, a regra única de "o que o herói X vê" (a do servidor, a do
//! `determinize` do bot e a da tradução do bot): a segunda carta do turno (`extra`, Emmitt e
//! Alternative Timelines) segue a mesma regra da carta da vez, como em `_card_location` do Python
//! (`extra_turn`): o dono a vê; os outros só depois de virada para cima.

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

    // Virada para baixo: só o dono vê (e o espectador e o adversário, não).
    st.cards[card as usize].facedown = true;
    assert_eq!(card_visible_to(&game, &st, card, Some(0)), Some(true));
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(false));
    assert_eq!(card_visible_to(&game, &st, card, None), Some(false));

    // Virada para cima (revelada): todos veem.
    st.cards[card as usize].facedown = false;
    assert_eq!(card_visible_to(&game, &st, card, Some(0)), Some(true));
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(true));
    assert_eq!(card_visible_to(&game, &st, card, None), Some(true));

    // A carta da vez é igual.
    st.heroes[0].extra = None;
    st.heroes[0].current = Some(card);
    st.cards[card as usize].facedown = true;
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(false));
    st.cards[card as usize].facedown = false;
    assert_eq!(card_visible_to(&game, &st, card, Some(1)), Some(true));
}
