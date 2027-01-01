//! The bot-only offer filter on the bot side: every game the bot crate creates has it on for every seat
//! (self-play, generation, arena, benchmarks). The engine's own behaviour with the filter on and off is in
//! `tests/offer_filter.rs`.

mod support;

use goa2::domain::state::GameType;

#[test]
fn a_game_created_for_the_bots_has_the_filter_on_for_every_seat() {
    let heroes = support::heroes();
    for (red, blue) in [
        (vec!["Arien"], vec!["Brogan"]),
        (vec!["Arien", "Wasp"], vec!["Brogan", "Garrus"]),
        (
            vec!["Arien", "Wasp", "Misa"],
            vec!["Brogan", "Garrus", "Rowenna"],
        ),
    ] {
        let (game, _) =
            goa2_bot::create(&heroes, "forgotten_island", &red, &blue, GameType::Quick, 3)
                .expect("a game");
        let seats = red.len() + blue.len();
        assert!(
            (0..seats as u8).all(|h| game.offer_filtered(h)),
            "{seats} seats: {:#b}",
            game.offer_filter
        );
        assert!(!game.offer_filtered(seats as u8), "no seat past the table");
    }
}
