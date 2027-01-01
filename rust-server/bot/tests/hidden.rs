//! The draw of the hidden cards (`goa2_bot::determinize`): the visibility rule, and the order of the discard pile.

mod support;

use goa2::data::{CardState, Stat};
use goa2::domain::state::{Game, Phase, State};
use goa2::py::PyRandom;
use goa2_bot::determinize;
use serde_json::json;
use support::{heroes, start};

/// Python's two errors (`ValueError` and nothing to draw outside planning) without spending a word.
#[test]
fn an_unknown_perspective_fails_in_planning_and_outside_it_is_only_a_copy() {
    let (game, mut st, _) = start(
        &heroes(),
        &json!({
            "name": "borda", "world_seed": 970001, "map": "forgotten_island", "game_type": "LONG",
            "red": ["Arien"], "blue": ["Brogan"],
        }),
    );
    assert_eq!(st.phase, Phase::Planning);
    let mut rng = PyRandom::from_int(5);
    assert_eq!(
        determinize(&game, &st, 9, &mut rng).err(),
        Some(goa2_bot::determinize::Error::UnknownHero(9))
    );
    // Outside planning the perspective is not even looked at: it is the copy, without a draw.
    st.phase = Phase::Resolution;
    let world = determinize(&game, &st, 9, &mut rng).expect("copy");
    assert_eq!(format!("{world:?}"), format!("{st:?}"));
    assert_eq!(rng.words_drawn(), 0);
}

/// The situation of the defect (B12): Brogan, level 2, upgraded green (`war_drummer` in the hand,
/// `bolster` an item, `brogan_shield` retired) and has played `brutal_jab`, a tier I blue card, face
/// up in the first slot. The two loadouts the public allows are the green upgrade (the true one) and
/// the blue one (`mighty_punch`, with `shield_bash` as the item): the blue one contradicts the table.
struct Brogan {
    game: Game,
    st: State,
    arien: u8,
    brogan: u8,
    jab: u16,
    war_drummer: u16,
    mighty_punch: u16,
}

fn brogan_with_a_card_on_the_table() -> Brogan {
    let (game, mut st, _) = start(
        &heroes(),
        &json!({
            "name": "brogan", "world_seed": 970002, "map": "forgotten_island", "game_type": "LONG",
            "red": ["Arien"], "blue": ["Brogan"],
        }),
    );
    let at = |name: &str| {
        game.heroes
            .iter()
            .position(|h| h.name == name)
            .expect("hero") as u8
    };
    let (arien, brogan) = (at("Arien"), at("Brogan"));
    let card = |id: &str| {
        game.heroes[brogan as usize]
            .deck
            .clone()
            .find(|&c| game.cards[c as usize].id == id)
            .unwrap_or_else(|| panic!("card {id}"))
    };
    let (jab, shield) = (card("brutal_jab"), card("brogan_shield"));
    let (war_drummer, bolster, mighty_punch) =
        (card("war_drummer"), card("bolster"), card("mighty_punch"));
    let hs = &mut st.heroes[brogan as usize];
    hs.level = 2;
    hs.items = vec![(Stat::Attack, 1)];
    hs.hand.retain(|&c| c != jab && c != shield);
    hs.hand.push(war_drummer);
    hs.played = vec![Some(jab)];
    st.cards[shield as usize].set_state(CardState::Retired);
    st.cards[war_drummer as usize].set_state(CardState::Hand);
    st.cards[bolster as usize].set_state(CardState::Item);
    st.cards[jab as usize].set_state(CardState::Resolved);
    st.cards[jab as usize].played_this_round = true;
    st.turn = 2;
    Brogan {
        game,
        st,
        arien,
        brogan,
        jab,
        war_drummer,
        mighty_punch,
    }
}

/// Fails with the defect (about half of the draws took `brutal_jab` off the table and put
/// `mighty_punch` in the hand) and passes with the fix.
#[test]
fn a_tier_one_card_played_face_up_stays_on_the_table() {
    let b = brogan_with_a_card_on_the_table();
    let mut rng = PyRandom::from_int(11);
    for call in 0..1000 {
        let world = determinize(&b.game, &b.st, b.arien, &mut rng).expect("draw");
        let hs = &world.heroes[b.brogan as usize];
        assert_eq!(
            hs.played,
            vec![Some(b.jab)],
            "call {call}: the table changed"
        );
        assert_eq!(world.cards[b.jab as usize].state, CardState::Resolved);
        assert!(
            hs.hand.contains(&b.war_drummer) && !hs.hand.contains(&b.mighty_punch),
            "call {call}: the green upgrade is the only loadout that keeps brutal_jab"
        );
    }
}

/// The other side of the same situation: with nothing on the table the public still allows both
/// loadouts, and the draw takes both (the filter does not prune what the table does not contradict).
#[test]
fn with_nothing_on_the_table_both_loadouts_are_drawn() {
    let mut b = brogan_with_a_card_on_the_table();
    let hs = &mut b.st.heroes[b.brogan as usize];
    hs.played.clear();
    hs.hand.push(b.jab);
    b.st.cards[b.jab as usize].set_state(CardState::Hand);
    b.st.cards[b.jab as usize].played_this_round = false;
    let mut rng = PyRandom::from_int(11);
    let (mut green, mut blue) = (0, 0);
    for _ in 0..1000 {
        let world = determinize(&b.game, &b.st, b.arien, &mut rng).expect("draw");
        let hand = &world.heroes[b.brogan as usize].hand;
        green += usize::from(hand.contains(&b.war_drummer));
        blue += usize::from(hand.contains(&b.mighty_punch));
    }
    assert_eq!(green + blue, 1000, "one upgrade per draw");
    assert!(green > 350 && blue > 350, "green {green}, blue {blue}");
}

/// The discard pile is public and in order: the draw leaves it as it is.
#[test]
fn the_discard_pile_keeps_its_order() {
    let mut b = brogan_with_a_card_on_the_table();
    let other = b.game.heroes[b.brogan as usize]
        .deck
        .clone()
        .find(|&c| b.game.cards[c as usize].id == "mad_dash")
        .expect("mad_dash");
    // Two tier I cards in the pile, in the opposite order of the deck (`brutal_jab` comes first there).
    let hs = &mut b.st.heroes[b.brogan as usize];
    hs.hand.retain(|&c| c != other);
    hs.discard = vec![other, b.jab];
    hs.played.clear();
    for c in [b.jab, other] {
        b.st.cards[c as usize].set_state(CardState::Discard);
        b.st.cards[c as usize].played_this_round = true;
    }
    let mut rng = PyRandom::from_int(3);
    for _ in 0..200 {
        let world = determinize(&b.game, &b.st, b.arien, &mut rng).expect("draw");
        assert_eq!(world.heroes[b.brogan as usize].discard, vec![other, b.jab]);
    }
}

// ---- The benchmark ----------------------------------------------------------------------------------
