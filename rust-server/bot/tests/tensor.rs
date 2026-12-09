//! B4, parte (a): o que a tradução faz sem motor, conferido com o que o Python de produção calcula
//! (`tests/fixtures/bot/traducao.json.gz`, de `tools/conferencia/bot/gravar_traducao.py`):
//! o BLAKE2b à mão, o hash de texto das colunas `hashed` bit a bit, o JSON canônico, os índices de
//! vocabulário, a numeração das cartas viradas, a ordem de texto das casas, zonas e faixas de cada
//! mapa e os dois esquemas do modelo (digests e os 34 heróis).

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
    let cases = m["blake2b"].as_array().expect("casos");
    assert!(cases.len() >= 10);
    for case in cases {
        let input = unhex(case["entrada"].as_str().expect("entrada"));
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
    Schemas::load(&rede_dir()).expect("esquemas")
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
    let texts = h["textos"].as_array().expect("textos");
    assert!(texts.len() > 300, "{} textos", texts.len());
    let mut scratch = Scratch::default();
    let mut caches = [HashCache::default(), HashCache::default()];
    let mut tmp = Vec::new();
    let mut checked = 0;
    for item in texts {
        let text = item["texto"].as_str().expect("texto");
        for (col, cache) in hashed.iter().zip(caches.iter_mut()) {
            let expected: Vec<u32> = (0..64)
                .map(|i| {
                    let word =
                        &item[col.namespace.name()].as_str().expect("vetor")[8 * i..8 * i + 8];
                    u32::from_str_radix(word, 16).expect("hex")
                })
                .collect();
            let mut out = [0f32; 64];
            hash_text(col, text, &mut scratch, &mut out).expect("hash");
            for (i, (a, b)) in out.iter().zip(&expected).enumerate() {
                assert_eq!(
                    a.to_bits(),
                    *b,
                    "texto {text:?}, {}, posição {i}: Rust {a} contra Python {}",
                    col.namespace.name(),
                    f32::from_bits(*b)
                );
            }
            // O cache devolve o mesmo vetor (na primeira vez calcula, na segunda lê).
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
    assert!(checked >= 600, "{checked} vetores conferidos");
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
        .expect("coluna");
    let mut out = [0f32; 64];
    assert!(hash_text(col, "", &mut Scratch::default(), &mut out).is_err());
}

#[test]
fn canonical_json_matches_python() {
    let m = material();
    for case in m["canonico"].as_array().expect("casos") {
        let mut out = String::new();
        canonical(&case["valor"], &mut out);
        assert_eq!(
            out,
            case["texto"].as_str().expect("texto"),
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
    for case in m["vocabulario"].as_array().expect("casos") {
        let kind = case["tipo"].as_str().expect("tipo");
        let source = case["coluna"].as_str().expect("coluna");
        let record = schemas
            .decision
            .tokens
            .iter()
            .chain(&schemas.decision.candidates)
            .find(|r| r.kind == kind && r.categorical.iter().any(|c| c.source == source))
            .unwrap_or_else(|| panic!("{kind}.{source} não está no esquema"));
        let col = record
            .categorical
            .iter()
            .find(|c| c.source == source)
            .expect("coluna");
        let text = case["texto"].as_str().expect("texto");
        assert_eq!(
            u64::from(col.index_of(text)),
            case["indice"].as_u64().expect("índice"),
            "{kind}.{source}: {text:?}"
        );
        checked += 1;
    }
    assert!(checked > 100, "{checked} índices conferidos");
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
            "o manifesto não cita o digest {digest}"
        );
    }
    assert_eq!(schemas.decision.id, "goa2-tensor-features-v5");
    assert_eq!(schemas.value.id, "goa2-stable-value-tensor-v3");
    // A rede e o tradutor falam do mesmo esquema.
    let net = Net::load(&rede_dir().join("h3-b.goa2net")).expect("rede");
    assert_eq!(
        net.schema_digests(),
        (
            schemas.decision.digest.as_str(),
            schemas.value.digest.as_str()
        )
    );
    // Os 34 heróis portados (menos o beta, que fica de fora) têm índice próprio no vocabulário.
    let hero = schemas
        .decision
        .tokens
        .iter()
        .find(|r| r.kind == "HERO")
        .and_then(|r| r.categorical.iter().find(|c| c.source == "name"))
        .expect("HERO.name");
    let heroes = support::heroes();
    assert!(heroes.len() >= 34, "{} heróis", heroes.len());
    for def in &heroes {
        assert!(
            hero.index_of(&def.name) > 2,
            "{} sem índice no vocabulário",
            def.name
        );
    }
}

/// A numeração das cartas viradas e sem rosto: `card:anonymous_back:dono:área:N` e
/// `card:count_only:dono:área:N` seguem a ordem do JSON canônico da carta (a do Python soma as
/// cartas ordenadas por dono, área, visibilidade, JSON e contagem). Os cenários vêm do
/// `_GraphBuilder._cards` de verdade, com cartas iguais, listas com buraco, contagem só e carta
/// única fora de lista.
#[test]
fn face_down_card_numbering_matches_python() {
    let material = material();
    let scenarios = material["cartas"].as_array().expect("cartas");
    assert!(scenarios.len() >= 2);
    for scenario in scenarios {
        let name = scenario["nome"].as_str().expect("nome");
        let mut heroes: Vec<(&str, u32, &Value)> = Vec::new();
        for team in scenario["equipes"].as_object().expect("equipes").values() {
            for hero in team.as_array().expect("heróis") {
                let row = heroes.len() as u32;
                heroes.push((hero["id"].as_str().expect("id"), row, hero));
            }
        }
        let mut text = String::new();
        let ours = card_refs(&heroes, &mut text).expect("cartas");
        let theirs = scenario["cartas"].as_array().expect("cartas do Python");
        assert_eq!(ours.len(), theirs.len(), "{name}: quantas cartas");
        for (rec, py) in ours.iter().zip(theirs) {
            let id = rec.card.and_then(|c| c.get("id")).and_then(Value::as_str);
            let reference = rec.reference(&text);
            assert_eq!(reference, py["ref"].as_str().expect("ref"), "{name}");
            assert_eq!(rec.area, py["area"].as_str().expect("área"), "{name}");
            assert_eq!(
                rec.visibility,
                py["visibilidade"].as_str().expect("visibilidade"),
                "{name}: {}",
                reference
            );
            assert_eq!(rec.count, py["contagem"].as_i64().expect("contagem"));
            assert_eq!(id, py["id"].as_str(), "{name}: {}", reference);
        }
        eprintln!("{name}: {} cartas, referências iguais", ours.len());
    }
}

/// A ordem das casas, zonas e faixas de cada mapa embutido é a de texto por bytes do Python
/// (`-10` vem antes de `-1`, que vem antes de `0`), e a lista de zonas de cada faixa é a mesma.
#[test]
fn board_order_is_text_order_for_every_map() {
    let material = material();
    let maps = material["mapas"].as_array().expect("mapas");
    assert_eq!(maps.len(), 6);
    for map in maps {
        let name = map["mapa"].as_str().expect("mapa");
        let board = Board::builtin(name).unwrap_or_else(|e| panic!("{name}: {e}"));
        let strings = |key: &str| -> Vec<String> {
            map[key]
                .as_array()
                .expect(key)
                .iter()
                .map(|v| v.as_str().expect("texto").to_string())
                .collect()
        };
        let mut tiles: Vec<String> = board.tiles.iter().map(|t| tile_text(t.hex)).collect();
        tiles.sort();
        assert_eq!(tiles, strings("casas"), "{name}: casas");
        let mut zones: Vec<String> = board.zones.iter().map(|z| z.id.clone()).collect();
        zones.sort();
        assert_eq!(zones, strings("zonas"), "{name}: zonas");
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
            .expect("faixas")
            .iter()
            .map(|l| {
                let ids = l["zonas"].as_array().expect("zonas").iter();
                (
                    l["id"].as_str().expect("id").to_string(),
                    ids.map(|z| z.as_str().expect("zona").to_string()).collect(),
                )
            })
            .collect();
        assert_eq!(lanes, theirs, "{name}: faixas");
    }
}
