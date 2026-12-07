//! Conferência de regras pelas partidas gravadas do Python (`tools/conferencia/trace_games.py`).
//!
//! Por enquanto confere a posição inicial; cada etapa do motor estende a conferência
//! decisão a decisão.

use goa2::board::Board;
use goa2::data::load_heroes;
use goa2::state::{GameType, create_game, digest};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::Path;

fn traces() -> Vec<(String, Value)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir("tests/fixtures/traces").unwrap() {
        let path = entry.unwrap().path();
        let file = std::fs::File::open(&path).unwrap();
        for line in BufReader::new(flate2::read::GzDecoder::new(file)).lines() {
            out.push((path.file_name().unwrap().to_string_lossy().into_owned(), serde_json::from_str(&line.unwrap()).unwrap()));
        }
    }
    out
}

#[test]
fn initial_state_matches_the_reference() {
    let heroes = load_heroes(Path::new("data/heroes.json")).unwrap();
    let all = traces();
    assert!(!all.is_empty());
    for (file, g) in &all {
        let head = &g["game"];
        let names = |k: &str| -> Vec<String> { head[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().into()).collect() };
        let (red, blue) = (names("red"), names("blue"));
        let board = Board::load(&Path::new("data/maps").join(format!("{}.json", head["map"].as_str().unwrap()))).unwrap();
        let game_type = if head["game_type"] == "QUICK" { GameType::Quick } else { GameType::Long };
        let seed = head["seed"].as_u64().unwrap() as u128;
        let (game, st) = create_game(
            board,
            &heroes,
            &red.iter().map(String::as_str).collect::<Vec<_>>(),
            &blue.iter().map(String::as_str).collect::<Vec<_>>(),
            game_type,
            seed,
        )
        .unwrap();
        assert_eq!(digest(&game, &st), head["initial"], "{file} semente {seed}");
    }
}
