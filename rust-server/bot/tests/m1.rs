//! M1 do bot: as partidas do B0 (regra de bolso e busca) refeitas pelo condutor, seguindo os lances
//! gravados, e em cada decisão as opções gravadas (ordem crua, inclusive a mão do planejamento e as
//! ofertas do `UPGRADE_PHASE`) comparadas com as do Rust.
//!
//! O Python grava, por decisão, o que o agente viu (`hand`, `opts`, `skip`, ou os pares de cada
//! herói no upgrade) e o que respondeu. O `Tape` toca as respostas e acusa a primeira diferença
//! de oferta com o número da decisão; no fim a lista de lances do Rust tem de ser a do `meta.json`.

mod support;

use goa2_bot::moves::moves_json;
use goa2_bot::tape::Tape;
use goa2_bot::{Limits, MoveLog, Reason, play};
use serde_json::Value;
use support::{first_difference, heroes, lines, meta, recorded, start};

/// Refaz cada partida de uma fixture pelo condutor, guiada pelos lances gravados.
fn follow(file: &str) -> (usize, usize) {
    let heroes = heroes();
    let recorded_games = lines(file);
    assert_eq!(recorded_games[0]["type"], "header", "{file}");
    let (mut games, mut decisions) = (0, 0);
    for rec in &recorded_games[1..] {
        let name = rec["name"].as_str().expect("nome");
        let (game, mut st, _) = start(&heroes, rec);
        let mut tape = Tape::new(
            rec["decisions"]
                .as_array()
                .expect("decisões")
                .iter()
                .map(recorded)
                .collect(),
        );
        let mut log = MoveLog::default();
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        let outcome = play(&game, &mut st, &mut tape, limits, &mut log);
        assert!(
            tape.mismatches.is_empty(),
            "{file} {name}: o Rust ofereceu o que o Python não viu:\n{}",
            tape.mismatches.join("\n")
        );
        let outcome = outcome.unwrap_or_else(|e| panic!("{file} {name}: {e}"));
        assert_eq!(tape.played(), tape.len(), "{file} {name}: decisões tocadas");

        // A lista de lances do Rust é a do `meta.json` (sem as notas do ensaio de upgrade).
        let mine = moves_json(&game, &st, &log.0);
        let theirs: Vec<Value> = meta(rec["dir"].as_str().expect("pasta"))["moves"]
            .as_array()
            .expect("lances")
            .iter()
            .map(|m| Value::Array(m.as_array().expect("lance")[..4].to_vec()))
            .collect();
        if let Some(diff) = first_difference(mine.as_array().expect("lista"), &theirs) {
            panic!("{file} {name}: {diff}");
        }

        // O fim: partida acabada com vencedor, ou cortada pelo teto de rodadas, como no Python.
        let ended = rec["winner"].is_string();
        assert_eq!(
            outcome.reason,
            if ended {
                Reason::GameOver
            } else {
                Reason::MaxRounds
            },
            "{file} {name}"
        );
        assert_eq!(
            u64::from(outcome.rounds),
            rec["rounds"].as_u64().expect("rodadas"),
            "{file} {name}"
        );
        games += 1;
        decisions += tape.len();
    }
    (games, decisions)
}

#[test]
fn the_rule_of_thumb_games_replay_with_the_recorded_offers() {
    let (games, decisions) = follow("regra-de-bolso.jsonl.gz");
    assert_eq!(games, 12);
    eprintln!("regra de bolso: {games} partidas, {decisions} decisões");
}

#[test]
fn the_search_games_with_the_network_replay_with_the_recorded_offers() {
    let (games, decisions) = follow("busca-rede.jsonl.gz");
    assert_eq!(games, 5);
    eprintln!("busca com a rede: {games} partidas, {decisions} decisões");
}

#[test]
fn the_search_games_with_the_material_leaf_replay_with_the_recorded_offers() {
    let (games, decisions) = follow("busca-material.jsonl.gz");
    assert_eq!(games, 5);
    eprintln!("busca com a nota de material: {games} partidas, {decisions} decisões");
}
