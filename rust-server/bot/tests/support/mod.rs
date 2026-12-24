//! What the bot's tests share: how to start a game.

#![allow(dead_code)] // each test uses a piece

use goa2::data::HeroDef;
use goa2::domain::state::{Game, GameType, State};
use serde_json::Value;

pub fn heroes() -> Vec<HeroDef> {
    goa2::data::heroes().expect("heroes")
}

pub fn names(v: &Value) -> Vec<&str> {
    v.as_array()
        .expect("list")
        .iter()
        .map(|n| n.as_str().expect("text"))
        .collect()
}

pub fn game_type(v: &Value) -> GameType {
    match v.as_str() {
        Some("QUICK") => GameType::Quick,
        Some("LONG") => GameType::Long,
        other => panic!("game type {other:?}"),
    }
}

/// The game of a record: map, table, type and seed.
pub fn start(heroes: &[HeroDef], rec: &Value) -> (Game, State, u64) {
    let seed = rec["world_seed"].as_u64().expect("seed");
    let (mut game, st) = goa2_bot::create(
        heroes,
        rec["map"].as_str().expect("map"),
        &names(&rec["red"]),
        &names(&rec["blue"]),
        game_type(&rec["game_type"]),
        seed,
    )
    .unwrap_or_else(|e| panic!("creation of {}: {e}", rec["name"]));
    // The recorded games are the fork's, whose filter kept a skill that has something to choose and
    // changes nothing: this is the offer they were recorded with.
    game.idle_skills_hidden = false;
    (game, st, seed)
}
