//! Round 1, turn 1 on the live server's search (docs/pesquisa/blunder-notebook.md, "The search valued
//! the fast travel by its average destination"): game 44c0f0bad03c, 3v3 on `forgotten_island`, five bots
//! of `ismcts`, three of which chose HOLD on their action menu and stayed in base.
//!
//! Each test redoes the replay to a bot's `ChooseAction` and asks the server's own brain
//! (`Brain::build_in`, two workers, the h3-b network as the leaf) what it plays there. The search is
//! `SearchConfig::classic` with the lock, as live; `SearchBot::without_lines` is the one measurement
//! switch, to show the position still reproduces the old play.

use goa2::data::Action;
use goa2::engine::Sel;
use goa2_bot::Style;
use goa2_server::model::HybridModel;
use serde_json::Value;
use std::sync::Arc;
#[path = "support/menu.rs"]
mod menu;
use menu::{Menu, Model, Reading};

const GAME: &str = "44c0f0bad03c";

/// A bot's `ChooseAction` of round 1, turn 1 in the recorded game.
fn menu(hero_id: &str) -> Menu {
    menu::menu(GAME, false, hero_id, |st, record| {
        st.round == 1
            && st.turn == 1
            && record.get("type").and_then(Value::as_str) == Some("input")
            && st
                .request
                .as_ref()
                .is_some_and(|q| format!("{:?}", q.kind) == "ChooseAction")
    })
}

/// What the live brain plays on a menu: `lines` whether the lock reads the options' best lines (the
/// live server: yes).
fn plays(
    menu: &Menu,
    model: &Arc<HybridModel>,
    seed: u64,
    iterations: u32,
    style: Style,
    lines: bool,
) -> Action {
    let reading = if lines {
        Reading::NextStep
    } else {
        Reading::Flat
    };
    match menu.plays(model, seed, iterations, style, reading) {
        Sel::Action(a) => a,
        other => panic!("an action menu offered {other:?}"),
    }
}

/// Where the notebook's three holds were: Sabina's menu, and Rowenna's and Bain's after it.
const MENUS: [&str; 3] = ["hero_sabina", "hero_rowenna", "hero_bain"];

#[test]
fn the_recorded_menus_offer_a_move_a_hold_and_a_fast_travel() {
    for hero in MENUS {
        let menu = menu(hero);
        assert_eq!(
            menu.request().options,
            [
                Sel::Action(Action::Movement),
                Sel::Action(Action::Hold),
                Sel::Action(Action::FastTravel)
            ],
            "{hero}"
        );
        assert_eq!(menu.recorded, "HOLD", "{hero} held in the recorded game");
    }
}

/// Simulations per worker: the live game's 800 (`R1T1_ITERATIONS` to try another). The best line
/// needs some destination of the fast travel with `MIN_VISITS` visits, and at 200 the fifty-odd
/// destinations get about five each: Sabina's menu still holds at some seeds there.
fn iterations() -> u32 {
    std::env::var("R1T1_ITERATIONS").map_or(800, |s| s.parse().expect("a number"))
}

const SEEDS: u64 = 2;

/// What the live game played: the style with the band knob on (`spread` was on then; it is off by
/// default since 12/12 and the fix has to hold either way).
fn live_game_style() -> Style {
    Style {
        spread: 2.0,
        ..Style::default()
    }
}

/// What the brain plays on each of the three menus, over `SEEDS` seeds: `(hero, seed, action)`.
fn plays_over_seeds(style: Style, lines: bool) -> Vec<(&'static str, u64, Action)> {
    let model = Model::new();
    let loaded = model.load();
    let mut out = Vec::new();
    for hero in MENUS {
        let menu = menu(hero);
        for seed in 0..SEEDS {
            let action = plays(&menu, &loaded, 1000 + seed, iterations(), style, lines);
            out.push((hero, seed, action));
        }
    }
    out
}

/// The fix: on the three menus where the bots held in base, the live search (the lock reading each
/// option's best line) fast travels with every seed, with the style of the game and the default one.
#[test]
fn the_live_search_fast_travels_where_the_bots_held() {
    for style in [live_game_style(), Style::default()] {
        for (hero, seed, action) in plays_over_seeds(style, true) {
            assert_eq!(action, Action::FastTravel, "{hero}, seed {seed}, {style:?}");
        }
    }
}

/// The cause, still there with the old reading (each option worth its mean over everything explored
/// below it): the same search on the same positions with the line off leaves the fast travel for the
/// Hold, or the Movement, at some seed of some menu. Without it the test above would pass for nothing.
#[test]
fn read_by_the_means_the_search_leaves_the_fast_travel_on_these_menus() {
    let left: Vec<_> = plays_over_seeds(live_game_style(), false)
        .into_iter()
        .filter(|p| p.2 != Action::FastTravel)
        .collect();
    assert!(
        !left.is_empty(),
        "the old reading fast travelled every time"
    );
    eprintln!("left the fast travel: {left:?}");
}
