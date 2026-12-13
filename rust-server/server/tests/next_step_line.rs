//! The lock reads a line only when it is the next step of the same action (docs/pesquisa/blunder-notebook.md,
//! "The lock read a line that was the next turn's planning"): game 5b3051a7ad94, 3v3 on `forgotten_island`,
//! round 6, turn 4. Swift answers Mobile Scout's end-of-turn placement ("Place yourself into a space in
//! radius not in a straight line from you. You may then fast travel, if able") with a choice among three
//! hexes. Under (9,-7), the one the rule of thumb prefers, the search finds no fast travel: what comes
//! next is the next round's planning, and its best card reads 0.5 on a hundred and some visits. Under the
//! other two it finds thirty-four fast travel destinations. Read by that card as if it were the hex's own
//! continuation, (9,-7) kept the lock's favourite against means seven standard errors apart; Swift took
//! it, could not fast travel, and Tali defeated her on the next turn.
//!
//! The tests redo the replay to that request and ask the server's own brain (`Brain::build_in`, two
//! workers, the h3-b network as the leaf, `SearchConfig::classic` with the lock, as live) what it plays.
//! `Reading` is the measurement switch: the old readings are kept to show the position still reproduces
//! the old play.

use goa2::engine::Sel;
use goa2_bot::Style;
use goa2_server::model::HybridModel;
use serde_json::Value;
use std::sync::Arc;
#[path = "support/menu.rs"]
mod menu;
use menu::{Menu, Model, Reading};

const GAME: &str = "5b3051a7ad94";

/// Swift's `SelectHex` of round 6, turn 4: the first of her requests of that kind in the turn.
fn swift() -> Menu {
    menu::menu(GAME, true, "hero_swift", |st, record| {
        st.round == 6
            && st.turn == 4
            && record.get("type").and_then(Value::as_str) == Some("input")
            && st
                .request
                .as_ref()
                .is_some_and(|q| format!("{:?}", q.kind) == "SelectHex")
    })
}

/// The three hexes, as the request lists them.
fn hexes() -> [(i8, i8); 3] {
    [(9, -7), (10, -6), (12, -7)]
}

fn hex(sel: Sel) -> (i8, i8) {
    match sel {
        Sel::Hex(h) => (h.q, h.r),
        other => panic!("a hex menu offered {other:?}"),
    }
}

/// Simulations per worker (`LINE_ITERATIONS` to try another): 800 per worker is the 1,600 of the notebook's
/// probe, where the old reading kept (9,-7) at four seeds of four.
fn iterations() -> u32 {
    std::env::var("LINE_ITERATIONS").map_or(800, |s| s.parse().expect("a number"))
}

const SEEDS: u64 = 3;

fn plays(reading: Reading) -> Vec<(u64, (i8, i8))> {
    let menu = swift();
    let model = Model::new();
    let loaded: Arc<HybridModel> = model.load();
    (0..SEEDS)
        .map(|seed| {
            let sel = menu.plays(
                &loaded,
                1000 + seed,
                iterations(),
                Style::default(),
                reading,
            );
            (seed, hex(sel))
        })
        .collect()
}

#[test]
fn the_menu_offers_three_hexes_and_the_game_took_the_first() {
    let menu = swift();
    let offered: Vec<(i8, i8)> = menu.request().options.iter().map(|&s| hex(s)).collect();
    assert_eq!(offered, hexes());
    assert_eq!(
        (menu.recorded["q"].as_i64(), menu.recorded["r"].as_i64()),
        (Some(9), Some(-7))
    );
}

/// The fix: the live search (the lock reads a line only when it is the next step of the action) leaves
/// (9,-7) for a hex with a fast travel at every seed.
#[test]
fn the_live_search_leaves_the_hex_that_ends_the_turn() {
    for (seed, at) in plays(Reading::NextStep) {
        assert_ne!(at, (9, -7), "seed {seed}");
    }
}

/// Where the lock's other readings stand on this menu. By the means alone the favourite is seven
/// standard errors worse than the others, and the search leaves it. With the best line read whatever it
/// is, the line under (9,-7) (the next round's planning) holds it at some seed: without that the
/// test above would pass for nothing.
#[test]
fn read_by_any_line_the_search_still_keeps_it() {
    for (seed, at) in plays(Reading::Flat) {
        assert_ne!(at, (9, -7), "the means, seed {seed}");
    }
    let kept: Vec<_> = plays(Reading::Any)
        .into_iter()
        .filter(|p| p.1 == (9, -7))
        .collect();
    assert!(
        !kept.is_empty(),
        "the old reading left (9,-7) at every seed"
    );
    eprintln!("the old line kept (9,-7) at {kept:?}");
}
