//! What the bot's tests share: where the B0 and B2 fixtures live and how to read one.

#![allow(dead_code)] // each test uses a piece

use goa2::data::HeroDef;
use goa2::domain::state::{Game, GameType, State};
use goa2_bot::tape::{Recorded, Seen};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/bot")
}

/// The rows of a fixtures `.jsonl.gz`, each as JSON (the first is the header).
pub fn lines(file: &str) -> Vec<Value> {
    let path = fixtures().join(file);
    let f = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    BufReader::new(flate2::read::GzDecoder::new(f))
        .lines()
        .map(|l| serde_json::from_str(&l.expect("row")).expect("JSON"))
        .collect()
}

/// The `meta.json` of the `train/<dir>` folder of a recorded game.
pub fn meta(dir: &str) -> Value {
    let path = fixtures().join("train").join(dir).join("meta.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).expect("meta.json")
}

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

/// The game of a fixture record: map, table, type and seed.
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

/// Where two lists of moves start to differ, with the neighborhood, or `None` if they are equal.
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
        "first difference at move {at} (Rust {} moves, Python {}):\nRust:\n{}\nPython:\n{}",
        mine.len(),
        theirs.len(),
        show(mine),
        show(theirs)
    ))
}

pub fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .expect("list")
        .iter()
        .map(|s| s.as_str().expect("text").to_string())
        .collect()
}

/// `UPGRADE_PHASE`: per hero with an upgrade to make, in the request's order, the card pairs.
pub fn upgrades(req: &Value) -> Seen {
    let players = req["players"].as_object().expect("players");
    Seen::Upgrades(
        players
            .iter()
            .filter(|(_, info)| info["remaining"].as_u64().unwrap_or(0) > 0)
            .map(|(hero, info)| {
                let pairs = info["options"]
                    .as_array()
                    .expect("offers")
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

/// The search's action key (`["hex", q, r, s]`) as the request's `selection_value`.
pub fn selection_of(key: &Value) -> Value {
    match key.as_array() {
        Some(k) if k.first().is_some_and(|t| t == "hex") => {
            json!({"q": k[1], "r": k[2], "s": k[3]})
        }
        _ => key.clone(),
    }
}

/// A recorded decision, from any of the three recorders.
pub fn recorded(x: &Value) -> Recorded {
    let who = x["who"].as_str().expect("who").to_string();
    let answer = x["answer"].clone();
    let seen = match (x["tipo"].as_str(), x["kind"].as_str()) {
        (Some("planning"), _) | (Some("search"), Some("CARD")) => Seen::Hand(strings(&x["hand"])),
        (Some("input"), _) if x["req"]["type"] == "UPGRADE_PHASE" => upgrades(&x["req"]),
        (Some("input"), _) => Seen::Options {
            kind: x["req"]["type"].as_str().expect("type").to_string(),
            options: x["opts"].as_array().expect("opts").clone(),
            can_skip: x["skip"].as_bool().expect("skip"),
        },
        // In the search, the options are the action keys, with the "SKIP" at the end when the request allows skipping.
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
                kind: x["request_type"].as_str().expect("type").to_string(),
                options,
                can_skip,
            }
        }
        other => panic!("recorded decision of a type the test does not know: {other:?}"),
    };
    Recorded { who, seen, answer }
}

/// The fixture network `h3-b` with the named tensors negated (weights and biases), written to `path`: the same
/// schemas and shapes, and a head that answers the other way round (`value_head.3.*` the value,
/// `policy_head.3.*` the score of each move). The block's CRC is redone in the header, as `mutated` in
/// `bot/tests/net.rs` does.
pub fn write_negated(path: &Path, names: &[&str]) {
    let rede = fixtures().join("../rede/h3-b.goa2net");
    let mut bytes = std::fs::read(rede).expect("the network");
    let hlen = u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes")) as usize;
    let header: Value = serde_json::from_slice(&bytes[12..12 + hlen]).expect("the header");
    for name in names {
        let tensor = header["tensors"]
            .as_array()
            .expect("tensors")
            .iter()
            .find(|t| t["name"] == *name)
            .expect("the tensor");
        let offset = tensor["offset"].as_u64().expect("offset") as usize;
        let count: usize = tensor["shape"]
            .as_array()
            .expect("shape")
            .iter()
            .map(|d| d.as_u64().expect("dimension") as usize)
            .product();
        for k in 0..count {
            let at = 12 + hlen + offset + 4 * k;
            let w = f32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
            bytes[at..at + 4].copy_from_slice(&(-w).to_le_bytes());
        }
    }
    let mut crc = flate2::Crc::new();
    crc.update(&bytes[12 + hlen..]);
    let old = header["blob"]["crc32"].as_str().expect("crc").to_string();
    let head = std::str::from_utf8(&bytes[12..12 + hlen])
        .expect("utf8")
        .replace(
            &format!("\"crc32\":\"{old}\""),
            &format!("\"crc32\":\"{:08x}\"", crc.sum()),
        );
    bytes[12..12 + hlen].copy_from_slice(head.as_bytes());
    std::fs::write(path, &bytes).expect("written");
}
