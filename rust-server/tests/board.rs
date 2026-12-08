//! Conferência do tabuleiro: cada mapa carregado pelo Rust contra a foto tirada do Python
//! (`tools/conferencia/dump_board.py`).

use goa2::domain::board::{Board, Hex, MinionType, SpawnKind, Team};
use serde_json::Value;
use std::collections::BTreeSet;

fn hex(v: &Value) -> Hex {
    let a = v.as_array().unwrap();
    assert_eq!(
        a[0].as_i64().unwrap() + a[1].as_i64().unwrap() + a[2].as_i64().unwrap(),
        0
    );
    Hex::new(a[0].as_i64().unwrap() as i8, a[1].as_i64().unwrap() as i8)
}

/// (time, tipo, tipo de lacaio), como na foto do Python.
type SpawnJson = (String, String, Option<String>);

fn spawn_json(team: Team, kind: SpawnKind) -> SpawnJson {
    let team = match team {
        Team::Red => "RED",
        Team::Blue => "BLUE",
    };
    let (ty, m) = match kind {
        SpawnKind::Hero => ("HERO", None),
        SpawnKind::Minion(m) => (
            "MINION",
            Some(match m {
                MinionType::Melee => "MELEE",
                MinionType::Ranged => "RANGED",
                MinionType::Heavy => "HEAVY",
            }),
        ),
    };
    (team.into(), ty.into(), m.map(String::from))
}

fn spawn_of_fixture(v: &Value) -> SpawnJson {
    (
        v["team"].as_str().unwrap().into(),
        v["type"].as_str().unwrap().into(),
        v["minion_type"].as_str().map(String::from),
    )
}

#[test]
fn boards_match_the_reference() {
    let mut checked = 0;
    for entry in std::fs::read_dir("tests/fixtures/board").unwrap() {
        let path = entry.unwrap().path();
        let fx: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let b = Board::builtin(path.file_stem().unwrap().to_str().unwrap()).unwrap();
        let name = path.display();

        assert_eq!(b.map_id, fx["map_id"].as_str().unwrap(), "{name}");
        let zone_name = |z: Option<u8>| z.map(|z| b.zones[z as usize].id.clone());

        let tiles = fx["tiles"].as_array().unwrap();
        assert_eq!(b.tiles.len(), tiles.len(), "{name}: número de casas");
        for t in tiles {
            let h = hex(&t["hex"]);
            let id = b
                .tile_at(h)
                .unwrap_or_else(|| panic!("{name}: casa {h} faltando"));
            let tile = b.tile(id);
            assert_eq!(tile.hex, h);
            assert_eq!(
                zone_name(tile.zone).as_deref(),
                t["zone_id"].as_str(),
                "{name}: zona de {h}"
            );
            assert_eq!(
                tile.terrain,
                t["is_terrain"].as_bool().unwrap(),
                "{name}: terreno em {h}"
            );
            assert_eq!(
                (id < b.playable),
                !tile.terrain,
                "{name}: jogáveis primeiro"
            );
            let got = tile.spawn.map(|i| {
                let sp = b.spawn_points[i as usize];
                spawn_json(sp.team, sp.kind)
            });
            let want = (!t["spawn"].is_null()).then(|| spawn_of_fixture(&t["spawn"]));
            assert_eq!(got, want, "{name}: nascimento em {h}");
        }

        let order: Vec<&str> = fx["zone_order"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(
            b.zones.iter().map(|z| z.id.as_str()).collect::<Vec<_>>(),
            order,
            "{name}: zonas"
        );
        for z in &b.zones {
            let fz = &fx["zones"][&z.id];
            assert_eq!(
                z.label.as_deref(),
                fz["label"].as_str(),
                "{name}: rótulo de {}",
                z.id
            );
            let got: BTreeSet<Hex> = z.tiles.iter().map(|t| b.tile(*t).hex).collect();
            let want: BTreeSet<Hex> = fz["hexes"].as_array().unwrap().iter().map(hex).collect();
            assert_eq!(got, want, "{name}: casas de {}", z.id);
            let got: Vec<Hex> = z.py_order.iter().map(|t| b.tile(*t).hex).collect();
            let want: Vec<Hex> = fz["hexes_order"]
                .as_array()
                .unwrap()
                .iter()
                .map(hex)
                .collect();
            assert_eq!(got, want, "{name}: ordem do conjunto de {}", z.id);
            let got: Vec<String> = {
                let mut v: Vec<String> = z
                    .neighbors
                    .iter()
                    .map(|n| b.zones[*n as usize].id.clone())
                    .collect();
                v.sort();
                v
            };
            let want: Vec<String> = fz["neighbors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().into())
                .collect();
            assert_eq!(got, want, "{name}: vizinhas de {}", z.id);
            let got: Vec<Hex> = z
                .spawn_points
                .iter()
                .map(|i| b.spawn_points[*i as usize].hex)
                .collect();
            let want: Vec<Hex> = fz["spawn_points"]
                .as_array()
                .unwrap()
                .iter()
                .map(hex)
                .collect();
            assert_eq!(got, want, "{name}: nascimentos de {}", z.id);
        }

        let want: Vec<(Hex, SpawnJson)> = fx["spawn_points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| (hex(&v["hex"]), spawn_of_fixture(v)))
            .collect();
        let got: Vec<_> = b
            .spawn_points
            .iter()
            .map(|sp| (sp.hex, spawn_json(sp.team, sp.kind)))
            .collect();
        assert_eq!(got, want, "{name}: nascimentos");

        let want: Vec<(String, Vec<String>)> = fx["lanes"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|z| z.as_str().unwrap().into())
                        .collect(),
                )
            })
            .collect();
        let got: Vec<_> = b
            .lanes
            .iter()
            .map(|l| {
                (
                    l.id.clone(),
                    l.zones
                        .iter()
                        .map(|z| b.zones[*z as usize].id.clone())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(got, want, "{name}: faixas");

        let want: Vec<(String, String)> = fx["starting_battle_zones"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().into()))
            .collect();
        let got: Vec<_> = b
            .starting_battle_zones
            .iter()
            .map(|(l, z)| (b.lanes[*l].id.clone(), b.zones[*z as usize].id.clone()))
            .collect();
        assert_eq!(got, want, "{name}: zonas de batalha iniciais");
        checked += 1;
    }
    assert_eq!(checked, 6);
}

/// Linha reta como `domain/hex.py`: direção NE = 0 e o caminho sem a casa de partida.
#[test]
fn straight_lines() {
    let o = Hex::new(0, 0);
    assert_eq!(o.direction_to(Hex::new(3, 0)), Some(0));
    assert_eq!(o.direction_to(Hex::new(0, 2)), Some(5));
    assert_eq!(o.direction_to(Hex::new(1, 1)), None);
    assert_eq!(o.direction_to(o), None);
    assert_eq!(
        o.line_to(Hex::new(-2, 2)),
        Some(vec![Hex::new(-1, 1), Hex::new(-2, 2)])
    );
    assert_eq!(o.line_to(o), Some(Vec::new()));
    assert_eq!(o.line_to(Hex::new(1, 1)), None);
}

/// `py_rank` é a inversa de `py_order`, e `tiles_within` lista as mesmas casas que varrer o mapa
/// e medir a distância (de cada casa de cada mapa, alcances de -1 a 9).
#[test]
fn rank_and_disk_agree_with_a_scan() {
    for (name, _) in goa2::domain::board::BUILTIN_MAPS {
        let b = Board::builtin(name).unwrap();
        for (rank, &t) in b.py_order.iter().enumerate() {
            assert_eq!(b.py_rank[t as usize] as usize, rank, "{name}: posição");
        }
        for origin in b.tiles.iter().map(|t| t.hex) {
            for max in -1..=9 {
                let scan: BTreeSet<_> = (0..b.tiles.len() as u16)
                    .filter(|&t| max >= 0 && origin.distance(b.tile(t).hex) as i32 <= max)
                    .collect();
                if let Some(disk) = b.tiles_within(origin, max) {
                    let set: BTreeSet<_> = disk.iter().copied().collect();
                    assert_eq!(disk.len(), set.len(), "{name}: casa repetida");
                    assert_eq!(set, scan, "{name}: {origin:?} alcance {max}");
                }
            }
        }
    }
}
