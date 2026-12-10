//! The bot-only offer filter (`Game::offer_filter`): per seat, off by default, and what the engine
//! offers with it on and off. Production's questions are the default; the filter only narrows what a
//! seat with it on is offered.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game};
use goa2::engine::probe::narrows;

fn table() -> (Game, State) {
    let all = heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    create_game(
        board,
        &all,
        &["Arien", "Wasp"],
        &["Brogan", "Garrus"],
        GameType::Quick,
        1,
    )
    .unwrap()
}

#[test]
fn the_filter_is_off_for_every_seat_by_default() {
    let (game, st) = table();
    assert_eq!(game.offer_filter, 0);
    for h in 0..4 {
        assert!(!game.offer_filtered(h));
        assert!(!narrows(&game, &st, h));
    }
}

#[test]
fn the_filter_is_set_and_read_per_seat() {
    let (mut game, mut st) = table();
    game.set_offer_filter([1, 3]);
    assert_eq!(game.offer_filter, 0b1010);
    assert_eq!(
        (0..4).map(|h| game.offer_filtered(h)).collect::<Vec<_>>(),
        [false, true, false, true]
    );
    // A later call replaces the set, it does not add to it.
    game.set_offer_filter([0]);
    assert_eq!(game.offer_filter, 0b0001);
    game.filter_offers_of_all();
    assert_eq!(game.offer_filter, 0b1111);
    // Seats that do not fit the mask are ignored, and reading them gives no.
    game.set_offer_filter([2, 16, 200]);
    assert_eq!(game.offer_filter, 0b0100);
    assert!(!game.offer_filtered(16) && !game.offer_filtered(255));
    // Inside a rehearsal the filter always applies (the rehearsal only started for a seat that has it).
    game.set_offer_filter([]);
    assert!(!narrows(&game, &st, 0));
    st.probe_depth = 1;
    assert!(narrows(&game, &st, 0));
}
