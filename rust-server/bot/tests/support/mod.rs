//! O que os testes do bot dividem: onde ficam as fixtures do B0 e do B2 e como ler uma.

#![allow(dead_code)] // cada teste usa um pedaço

use goa2::data::HeroDef;
use goa2::domain::state::{Game, GameType, State};
use goa2_bot::tape::{Recorded, Seen};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/bot")
}

/// As linhas de um `.jsonl.gz` das fixtures, cada uma como JSON (a primeira é o cabeçalho).
pub fn lines(file: &str) -> Vec<Value> {
    let path = fixtures().join(file);
    let f = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    BufReader::new(flate2::read::GzDecoder::new(f))
        .lines()
        .map(|l| serde_json::from_str(&l.expect("linha")).expect("JSON"))
        .collect()
}

/// O `meta.json` da pasta `train/<dir>` de uma partida gravada.
pub fn meta(dir: &str) -> Value {
    let path = fixtures().join("train").join(dir).join("meta.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("meta.json")
}

pub fn heroes() -> Vec<HeroDef> {
    goa2::data::heroes().expect("heróis")
}

pub fn names(v: &Value) -> Vec<&str> {
    v.as_array()
        .expect("lista")
        .iter()
        .map(|n| n.as_str().expect("texto"))
        .collect()
}

pub fn game_type(v: &Value) -> GameType {
    match v.as_str() {
        Some("QUICK") => GameType::Quick,
        Some("LONG") => GameType::Long,
        other => panic!("tipo de partida {other:?}"),
    }
}

/// A partida de um registro de fixture: mapa, mesa, tipo e semente.
pub fn start(heroes: &[HeroDef], rec: &Value) -> (Game, State, u64) {
    let seed = rec["world_seed"].as_u64().expect("semente");
    let (game, st) = goa2_bot::create(
        heroes,
        rec["map"].as_str().expect("mapa"),
        &names(&rec["red"]),
        &names(&rec["blue"]),
        game_type(&rec["game_type"]),
        seed,
    )
    .unwrap_or_else(|e| panic!("criação de {}: {e}", rec["name"]));
    (game, st, seed)
}

/// Onde duas listas de lances começam a diferir, com a vizinhança, ou `None` se são iguais.
pub fn first_difference(mine: &[Value], theirs: &[Value]) -> Option<String> {
    let at = mine.iter().zip(theirs).position(|(a, b)| a != b);
    let at = match at {
        Some(at) => at,
        None if mine.len() == theirs.len() => return None,
        None => mine.len().min(theirs.len()),
    };
    let show = |l: &[Value]| {
        (at.saturating_sub(2)..(at + 2).min(l.len()))
            .map(|i| format!("  {i}: {}", l[i]))
            .collect::<Vec<_>>()
            .join("\n")
    };
    Some(format!(
        "primeira diferença no lance {at} (Rust {} lances, Python {}):\nRust:\n{}\nPython:\n{}",
        mine.len(),
        theirs.len(),
        show(mine),
        show(theirs)
    ))
}

pub fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("lista")
        .iter()
        .map(|s| s.as_str().expect("texto").to_string())
        .collect()
}

/// `UPGRADE_PHASE`: por herói com upgrade a fazer, na ordem do pedido, os pares de cartas.
pub fn upgrades(req: &Value) -> Seen {
    let players = req["players"].as_object().expect("players");
    Seen::Upgrades(
        players
            .iter()
            .filter(|(_, info)| info["remaining"].as_u64().unwrap_or(0) > 0)
            .map(|(hero, info)| {
                let pairs = info["options"]
                    .as_array()
                    .expect("ofertas")
                    .iter()
                    .map(|group| {
                        let pair = strings(&group["pair"]);
                        [pair[0].clone(), pair[1].clone()]
                    })
                    .collect();
                (hero.clone(), pairs)
            })
            .collect(),
    )
}

/// A chave de ação da busca (`["hex", q, r, s]`) como o `selection_value` do pedido.
pub fn selection_of(key: &Value) -> Value {
    match key.as_array() {
        Some(k) if k.first().is_some_and(|t| t == "hex") => {
            json!({"q": k[1], "r": k[2], "s": k[3]})
        }
        _ => key.clone(),
    }
}

/// Uma decisão gravada, de qualquer um dos três gravadores.
pub fn recorded(x: &Value) -> Recorded {
    let who = x["who"].as_str().expect("who").to_string();
    let answer = x["answer"].clone();
    let seen = match (x["tipo"].as_str(), x["kind"].as_str()) {
        (Some("planning"), _) | (Some("search"), Some("CARD")) => Seen::Hand(strings(&x["hand"])),
        (Some("input"), _) if x["req"]["type"] == "UPGRADE_PHASE" => upgrades(&x["req"]),
        (Some("input"), _) => Seen::Options {
            kind: x["req"]["type"].as_str().expect("tipo").to_string(),
            options: x["opts"].as_array().expect("opts").clone(),
            can_skip: x["skip"].as_bool().expect("skip"),
        },
        // Na busca, as opções são as chaves de ação, com o "SKIP" no fim quando o pedido deixa pular.
        (Some("search"), Some("INPUT")) => {
            let can_skip = x["req"]["can_skip"].as_bool().unwrap_or(false);
            let mut options: Vec<Value> = x["legal"]
                .as_array()
                .expect("legal")
                .iter()
                .map(selection_of)
                .collect();
            if can_skip && options.last().is_some_and(|o| o == "SKIP") {
                options.pop();
            }
            Seen::Options {
                kind: x["request_type"].as_str().expect("tipo").to_string(),
                options,
                can_skip,
            }
        }
        other => panic!("decisão gravada de um tipo que o teste não conhece: {other:?}"),
    };
    Recorded { who, seen, answer }
}
