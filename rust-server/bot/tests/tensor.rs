//! B4, part (a): what the translation does without the engine, checked against what production Python computes
//! (`tests/fixtures/bot/traducao.json.gz`, from `tools/conferencia/bot/gravar_traducao.py`):
//! the hand-written BLAKE2b, the text hash of the `hashed` columns bit by bit, the canonical JSON, the
//! vocabulary indices, the numbering of the turned cards, the text order of the tiles, zones and lanes of each
//! map and the model's two schemas (digests and the 34 heroes).

mod support;

use goa2::domain::board::Board;
use goa2_bot::net::Net;
use goa2_bot::tensor::blake2b::blake2b;
use goa2_bot::tensor::canon::canonical;
use goa2_bot::tensor::hash::{HashCache, Scratch, hash_text};
use goa2_bot::tensor::map::tile_text;
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::tensor::translate::card_refs;
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use support::fixtures;

fn rede_dir() -> PathBuf {
    fixtures().join("../rede")
}

fn material() -> Value {
    let path = fixtures().join("traducao.json.gz");
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut text = String::new();
    flate2::read::GzDecoder::new(file)
        .read_to_string(&mut text)
        .expect("gzip");
    serde_json::from_str(&text).expect("JSON")
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn blake2b_matches_hashlib() {
    let m = material();
    let cases = m["blake2b"].as_array().expect("cases");
    assert!(cases.len() >= 10);
    for case in cases {
        let input = unhex(case["entrada"].as_str().expect("entry"));
        let d16 = blake2b(&input, 16);
        let d64 = blake2b(&input, 64);
        assert_eq!(
            hex(&d16[..16]),
            case["digest16"].as_str().expect("digest16"),
            "digest de 16 bytes de {} bytes",
            input.len()
        );
        assert!(d16[16..].iter().all(|&b| b == 0));
        assert_eq!(
            hex(&d64),
            case["digest64"].as_str().expect("digest64"),
            "digest de 64 bytes de {} bytes",
            input.len()
        );
    }
}

fn schemas() -> Schemas {
    Schemas::load(&rede_dir()).expect("schemas")
}

#[test]
fn text_hash_is_bit_exact_for_every_text_of_the_material() {
    let m = material();
    let schemas = schemas();
    let hashed: Vec<_> = schemas
        .decision
        .candidates
        .iter()
        .flat_map(|c| c.hashed.iter())
        .collect();
    assert_eq!(hashed.len(), 2, "ACTION e OPTION");
    let h = &m["hash"];
    assert_eq!(h["dimension"], 64);
    let texts = h["textos"].as_array().expect("texts");
    assert!(texts.len() > 300, "{} texts", texts.len());
    let mut scratch = Scratch::default();
    let mut caches = [HashCache::default(), HashCache::default()];
    let mut tmp = Vec::new();
    let mut checked = 0;
    for item in texts {
        let text = item["texto"].as_str().expect("text");
        for (col, cache) in hashed.iter().zip(caches.iter_mut()) {
            let expected: Vec<u32> = (0..64)
                .map(|i| {
                    let word =
                        &item[col.namespace.name()].as_str().expect("vector")[8 * i..8 * i + 8];
                    u32::from_str_radix(word, 16).expect("hex")
                })
                .collect();
            let mut out = [0f32; 64];
            hash_text(col, text, &mut scratch, &mut out).expect("hash");
            for (i, (a, b)) in out.iter().zip(&expected).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    *b,
                    "text {text:?}, {}, position {i}: Rust {a} against Python {}",
                    col.namespace.name(),
                    f32::from_bits(*b)
                );
            }
            // The cache returns the same vector (the first time it computes, the second it reads).
            for _ in 0..2 {
                let cached = cache
                    .vector(col, text, &mut scratch, &mut tmp)
                    .expect("cache");
                assert_eq!(
                    cached.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                    expected
                );
            }
            checked += 1;
        }
    }
    assert!(checked >= 600, "{checked} vectors checked");
}

#[test]
fn empty_text_has_no_hash() {
    let schemas = schemas();
    let col = schemas
        .decision
        .candidates
        .iter()
        .flat_map(|c| &c.hashed)
        .next()
        .expect("column");
    let mut out = [0f32; 64];
    assert!(hash_text(col, "", &mut Scratch::default(), &mut out).is_err());
}

#[test]
fn canonical_json_matches_python() {
    let m = material();
    for case in m["canonico"].as_array().expect("cases") {
        let mut out = String::new();
        canonical(&case["valor"], &mut out);
        assert_eq!(
            out,
            case["texto"].as_str().expect("text"),
            "valor {}",
            case["valor"]
        );
    }
}

#[test]
fn vocabulary_indexes_match_python() {
    let m = material();
    let schemas = schemas();
    let mut checked = 0;
    for case in m["vocabulario"].as_array().expect("cases") {
        let kind = case["tipo"].as_str().expect("type");
        let source = case["coluna"].as_str().expect("column");
        let record = schemas
            .decision
            .tokens
            .iter()
            .chain(&schemas.decision.candidates)
            .find(|r| r.kind == kind && r.categorical.iter().any(|c| c.source == source))
            .unwrap_or_else(|| panic!("{kind}.{source} is not in the schema"));
        let col = record
            .categorical
            .iter()
            .find(|c| c.source == source)
            .expect("column");
        let text = case["texto"].as_str().expect("text");
        assert_eq!(
            u64::from(col.index_of(text)),
            case["indice"].as_u64().expect("index"),
            "{kind}.{source}: {text:?}"
        );
        checked += 1;
    }
    assert!(checked > 100, "{checked} indices checked");
}

#[test]
fn schemas_match_the_model_and_know_every_hero() {
    let schemas = schemas();
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(rede_dir().join("manifest.json")).expect("manifest"),
    )
    .expect("JSON");
    let text = manifest.to_string();
    for digest in [&schemas.decision.digest, &schemas.value.digest] {
        assert!(
            text.contains(digest.as_str()),
            "the manifest does not cite the digest {digest}"
        );
    }
    assert_eq!(schemas.decision.id, "goa2-tensor-features-v5");
    assert_eq!(schemas.value.id, "goa2-stable-value-tensor-v3");
    // The network and the translator speak of the same schema.
    let net = Net::load(&rede_dir().join("h3-b.goa2net")).expect("network");
    assert_eq!(
        net.schema_digests(),
        (
            schemas.decision.digest.as_str(),
            schemas.value.digest.as_str()
        )
    );
    // The 34 ported heroes (minus the beta, which is left out) have their own index in the vocabulary.
    let hero = schemas
        .decision
        .tokens
        .iter()
        .find(|r| r.kind == "HERO")
        .and_then(|r| r.categorical.iter().find(|c| c.source == "name"))
        .expect("HERO.name");
    let heroes = support::heroes();
    assert!(heroes.len() >= 34, "{} heroes", heroes.len());
    for def in &heroes {
        assert!(
            hero.index_of(&def.name) > 2,
            "{} without an index in the vocabulary",
            def.name
        );
    }
}

/// The numbering of the turned and faceless cards: `card:anonymous_back:owner:area:N` and
/// `card:count_only:owner:area:N` follow the order of the card's canonical JSON (Python's adds up the
/// cards sorted by owner, area, visibility, JSON and count). The scenarios come from the real
/// `_GraphBuilder._cards`, with equal cards, lists with a hole, count only and a
/// single card outside a list.
#[test]
fn face_down_card_numbering_matches_python() {
    let material = material();
    let scenarios = material["cartas"].as_array().expect("cards");
    assert!(scenarios.len() >= 2);
    for scenario in scenarios {
        let name = scenario["nome"].as_str().expect("name");
        let mut heroes: Vec<(&str, u32, &Value)> = Vec::new();
        for team in scenario["equipes"].as_object().expect("teams").values() {
            for hero in team.as_array().expect("heroes") {
                let row = heroes.len() as u32;
                heroes.push((hero["id"].as_str().expect("id"), row, hero));
            }
        }
        let mut text = String::new();
        let ours = card_refs(&heroes, &mut text).expect("cards");
        let theirs = scenario["cartas"].as_array().expect("Python's cards");
        assert_eq!(ours.len(), theirs.len(), "{name}: how many cards");
        for (rec, py) in ours.iter().zip(theirs) {
            let id = rec.card.and_then(|c| c.get("id")).and_then(Value::as_str);
            let reference = rec.reference(&text);
            assert_eq!(reference, py["ref"].as_str().expect("ref"), "{name}");
            assert_eq!(rec.area, py["area"].as_str().expect("area"), "{name}");
            assert_eq!(
                rec.visibility,
                py["visibilidade"].as_str().expect("visibility"),
                "{name}: {}",
                reference
            );
            assert_eq!(rec.count, py["contagem"].as_i64().expect("count"));
            assert_eq!(id, py["id"].as_str(), "{name}: {}", reference);
        }
        eprintln!("{name}: {} cards, references equal", ours.len());
    }
}

/// The order of the tiles, zones and lanes of each embedded map is Python's byte-wise text order
/// (`-10` comes before `-1`, which comes before `0`), and each lane's zone list is the same.
#[test]
fn board_order_is_text_order_for_every_map() {
    let material = material();
    let maps = material["mapas"].as_array().expect("maps");
    assert_eq!(maps.len(), 6);
    for map in maps {
        let name = map["mapa"].as_str().expect("map");
        let board = Board::builtin(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let strings = |key: &str| -> Vec<String> {
            map[key]
                .as_array()
                .expect(key)
                .iter()
                .map(|v| v.as_str().expect("text").to_string())
                .collect()
        };
        let mut tiles: Vec<String> = board.tiles.iter().map(|t| tile_text(t.hex)).collect();
        tiles.sort();
        assert_eq!(tiles, strings("casas"), "{name}: tiles");
        let mut zones: Vec<String> = board.zones.iter().map(|z| z.id.clone()).collect();
        zones.sort();
        assert_eq!(zones, strings("zonas"), "{name}: zones");
        let mut lanes: Vec<(String, Vec<String>)> = board
            .lanes
            .iter()
            .map(|l| {
                let ids = l.zones.iter().map(|&z| board.zones[z as usize].id.clone());
                (l.id.clone(), ids.collect())
            })
            .collect();
        lanes.sort();
        let theirs: Vec<(String, Vec<String>)> = map["faixas"]
            .as_array()
            .expect("lanes")
            .iter()
            .map(|l| {
                let ids = l["zonas"].as_array().expect("zones").iter();
                (
                    l["id"].as_str().expect("id").to_string(),
                    ids.map(|z| z.as_str().expect("zone").to_string()).collect(),
                )
            })
            .collect();
        assert_eq!(lanes, theirs, "{name}: lanes");
    }
}
