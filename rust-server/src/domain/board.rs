//! O tabuleiro: fixo depois da criação da partida.
//!
//! Referência: `goa2/engine/map_loader.py`, `goa2/domain/board.py`, `goa2/domain/hex.py`.
//! As casas viram números (`TileId`): as jogáveis primeiro, depois as de terreno, cada grupo
//! em ordem de (q, r). Assim um conjunto de casas jogáveis cabe em poucos `u64`.

use crate::error::DataError;
use serde::Deserialize;
use std::collections::HashMap;
use std::fmt;

/// Coordenadas cúbicas; `s = -q - r`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Hex {
    pub q: i8,
    pub r: i8,
}

/// Sentido horário a partir de NE, igual ao `HexDirection` da referência.
pub const DIRECTIONS: [(i8, i8); 6] = [(1, 0), (1, -1), (0, -1), (-1, 0), (-1, 1), (0, 1)];

impl Hex {
    pub const fn new(q: i8, r: i8) -> Hex {
        Hex { q, r }
    }

    pub const fn s(self) -> i8 {
        -self.q - self.r
    }

    pub fn distance(self, o: Hex) -> u8 {
        let dq = (self.q - o.q).unsigned_abs();
        let dr = (self.r - o.r).unsigned_abs();
        let ds = (self.s() - o.s()).unsigned_abs();
        dq.max(dr).max(ds)
    }

    pub fn neighbor(self, dir: usize) -> Hex {
        let (dq, dr) = DIRECTIONS[dir % 6];
        Hex::new(self.q + dq, self.r + dr)
    }
}

impl fmt::Display for Hex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {}, {})", self.q, self.r, self.s())
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Team {
    Red,
    Blue,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MinionType {
    Melee,
    Ranged,
    Heavy,
}

impl MinionType {
    pub fn name(self) -> &'static str {
        match self {
            MinionType::Melee => "MELEE",
            MinionType::Ranged => "RANGED",
            MinionType::Heavy => "HEAVY",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SpawnKind {
    Hero,
    Minion(MinionType),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SpawnPoint {
    pub hex: Hex,
    pub team: Team,
    pub kind: SpawnKind,
}

pub type TileId = u16;
pub type ZoneId = u8;

#[derive(Clone, Debug)]
pub struct Tile {
    pub hex: Hex,
    pub zone: Option<ZoneId>,
    pub terrain: bool,
    /// Índice em `Board::spawn_points`.
    pub spawn: Option<u8>,
}

#[derive(Clone, Debug)]
pub struct Zone {
    pub id: String,
    pub label: Option<String>,
    pub tiles: Vec<TileId>,
    /// Em ordem de zona. A referência guarda na ordem em que encontrou; ninguém depende dela
    /// (`py_neighbors` é a ordem dela, para a visão).
    pub neighbors: Vec<ZoneId>,
    /// `Zone.neighbors` do Python, na ordem em que o `map_loader` as achou: percorrendo as casas
    /// na ordem de `Board::py_order` e, de cada uma, as 6 vizinhas, cada par de zonas entra nas
    /// duas listas na primeira vez que aparece. É a ordem que a visão (`board.zones`) mostra.
    pub py_neighbors: Vec<ZoneId>,
    /// Índices em `Board::spawn_points`, na ordem do arquivo.
    pub spawn_points: Vec<u8>,
    /// As casas na ordem em que o Python percorre o conjunto `Zone.hexes` (os lacaios
    /// iniciais são numerados nela).
    pub py_order: Vec<TileId>,
}

#[derive(Clone, Debug)]
pub struct Lane {
    pub id: String,
    /// Do trono vermelho ao azul.
    pub zones: Vec<ZoneId>,
}

#[derive(Clone, Debug)]
pub struct Board {
    pub map_id: String,
    pub tiles: Vec<Tile>,
    /// Todas as casas na ordem do dicionário `Board.tiles` do Python: as de cada zona, na ordem
    /// das zonas e do conjunto `Zone.hexes`, e depois o terreno de fora das zonas. É a ordem em
    /// que as casas são oferecidas numa escolha. O terreno de fora das zonas (margem e buracos)
    /// sai de uma união de conjuntos no Python; aqui fica em ordem de id, e nenhuma escolha
    /// portada o oferece.
    pub py_order: Vec<TileId>,
    /// A posição de cada casa em `py_order` (a inversa), para ordenar uma lista de casas sem
    /// varrer o mapa.
    pub py_rank: Vec<u16>,
    /// Casas jogáveis (sem terreno): os ids `0..playable`.
    pub playable: u16,
    pub neighbors: Vec<[Option<TileId>; 6]>,
    pub zones: Vec<Zone>,
    pub spawn_points: Vec<SpawnPoint>,
    pub lanes: Vec<Lane>,
    /// Zona de batalha inicial por faixa (índice em `lanes`), quando o mapa diz.
    pub starting_battle_zones: Vec<(usize, ZoneId)>,
    // A referência cobre com casas um paralelogramo (as do mapa mais 2 de margem);
    // a busca por coordenada é conta, não dicionário.
    q0: i8,
    r0: i8,
    width: u8,
    height: u8,
    grid: Vec<TileId>,
}

impl Board {
    pub fn tile_at(&self, h: Hex) -> Option<TileId> {
        let (dq, dr) = (h.q as i16 - self.q0 as i16, h.r as i16 - self.r0 as i16);
        if dq < 0 || dr < 0 || dq >= self.width as i16 || dr >= self.height as i16 {
            return None;
        }
        Some(self.grid[dq as usize * self.height as usize + dr as usize])
    }

    /// As casas a até `max` casas de `origin` (as do disco), sem ordem. `None` quando o disco é
    /// grande demais para valer mais que varrer o mapa.
    pub fn tiles_within(&self, origin: Hex, max: i32) -> Option<Vec<TileId>> {
        if max < 0 {
            return Some(Vec::new());
        }
        if 3 * max * (max + 1) + 1 > self.tiles.len() as i32 / 4 {
            return None;
        }
        let mut tiles = Vec::with_capacity((3 * max * (max + 1) + 1) as usize);
        for dq in -max..=max {
            for dr in (-max).max(-dq - max)..=max.min(-dq + max) {
                let q = i8::try_from(origin.q as i32 + dq);
                let r = i8::try_from(origin.r as i32 + dr);
                if let (Ok(q), Ok(r)) = (q, r)
                    && let Some(t) = self.tile_at(Hex::new(q, r))
                {
                    tiles.push(t);
                }
            }
        }
        Some(tiles)
    }

    /// `Board.is_on_map` da referência: as casas de margem contam.
    pub fn is_on_map(&self, h: Hex) -> bool {
        self.tile_at(h).is_some()
    }

    pub fn tile(&self, id: TileId) -> &Tile {
        &self.tiles[id as usize]
    }

    pub fn zone_index(&self, id: &str) -> Option<ZoneId> {
        self.zones
            .iter()
            .position(|z| z.id == id)
            .map(|i| i as ZoneId)
    }

    /// Um dos mapas embutidos no binário (`BUILTIN_MAPS`), pelo nome.
    pub fn builtin(map_id: &str) -> Result<Board, DataError> {
        let (_, text) = BUILTIN_MAPS
            .iter()
            .find(|(id, _)| *id == map_id)
            .ok_or_else(|| DataError::UnknownMap(map_id.to_string()))?;
        Board::from_json(text, map_id)
    }

    /// Um mapa no formato de `data/maps/`.
    pub fn from_json(text: &str, map_id: &str) -> Result<Board, DataError> {
        let file: MapFile = serde_json::from_str(text).map_err(|source| DataError::Json {
            name: format!("mapa {map_id}"),
            source,
        })?;
        build(file, map_id.to_string()).map_err(|problem| DataError::Map {
            map: map_id.to_string(),
            problem,
        })
    }
}

/// Os mapas de `data/maps/`, embutidos no binário: (nome, JSON).
pub const BUILTIN_MAPS: [(&str, &str); 6] = [
    (
        "across_the_river",
        include_str!("../../data/maps/across_the_river.json"),
    ),
    (
        "forgotten_island",
        include_str!("../../data/maps/forgotten_island.json"),
    ),
    (
        "magma_and_ice",
        include_str!("../../data/maps/magma_and_ice.json"),
    ),
    (
        "narrow_passages",
        include_str!("../../data/maps/narrow_passages.json"),
    ),
    (
        "vexing_cliffs",
        include_str!("../../data/maps/vexing_cliffs.json"),
    ),
    (
        "vexing_cliffs_v2",
        include_str!("../../data/maps/vexing_cliffs_v2.json"),
    ),
];

#[derive(Deserialize)]
struct MapFile {
    #[serde(default)]
    zone_definitions: Vec<ZoneDef>,
    #[serde(default)]
    hex_map: Vec<HexDef>,
    #[serde(default)]
    lanes: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    lane: Option<Vec<String>>,
    #[serde(default)]
    battle_zones: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize)]
struct ZoneDef {
    id: String,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Deserialize)]
struct HexDef {
    q: i8,
    r: i8,
    s: i8,
    #[serde(default)]
    zone_id: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

/// Lê uma marca de nascimento como a referência: "Spawn" no nome, time e tipo por substring.
fn parse_spawn(tag: &str, hex: Hex) -> Result<Option<SpawnPoint>, String> {
    if !tag.contains("Spawn") {
        return Ok(None);
    }
    let lower = tag.to_lowercase();
    let mut team = None;
    if lower.contains("red") {
        team = Some(Team::Red);
    }
    if lower.contains("blue") {
        team = Some(Team::Blue);
    }
    let Some(team) = team else { return Ok(None) };
    let kind = if lower.contains("hero") {
        SpawnKind::Hero
    } else {
        let mut m = None;
        if lower.contains("heavy") {
            m = Some(MinionType::Heavy);
        }
        if lower.contains("melee") {
            m = Some(MinionType::Melee);
        }
        if lower.contains("ranged") {
            m = Some(MinionType::Ranged);
        }
        SpawnKind::Minion(m.ok_or_else(|| format!("marca {tag} sem tipo de lacaio"))?)
    };
    Ok(Some(SpawnPoint { hex, team, kind }))
}

/// A maior coordenada (em módulo) que um mapa pode ter.
const MAX_COORD: i8 = 60;

fn build(file: MapFile, map_id: String) -> Result<Board, String> {
    let zone_ix: HashMap<&str, ZoneId> = file
        .zone_definitions
        .iter()
        .enumerate()
        .map(|(i, z)| (z.id.as_str(), i as ZoneId))
        .collect();
    if zone_ix.len() != file.zone_definitions.len() {
        return Err("zona repetida em zone_definitions".into());
    }
    // Os ids de zona e de nascimento cabem num byte; as coordenadas, com a margem, num `i8`.
    if file.zone_definitions.len() > ZoneId::MAX as usize {
        return Err(format!(
            "{} zonas: o limite é {}",
            file.zone_definitions.len(),
            ZoneId::MAX
        ));
    }
    if let Some(d) = file
        .hex_map
        .iter()
        .find(|d| d.q.abs().max(d.r.abs()) > MAX_COORD)
    {
        return Err(format!(
            "casa ({}, {}, {}) além de {MAX_COORD}",
            d.q, d.r, d.s
        ));
    }

    // Casas de cada zona (a referência usa conjuntos: repetição não conta duas vezes).
    let mut zone_hexes: Vec<Vec<Hex>> = vec![Vec::new(); file.zone_definitions.len()];
    let mut obstacles = Vec::new();
    let mut spawn_points = Vec::new();
    for d in &file.hex_map {
        if d.q as i16 + d.r as i16 + d.s as i16 != 0 {
            return Err(format!("casa ({}, {}, {}) não soma 0", d.q, d.r, d.s));
        }
        let h = Hex::new(d.q, d.r);
        if let Some(z) = d.zone_id.as_deref().and_then(|z| zone_ix.get(z))
            && !zone_hexes[*z as usize].contains(&h)
        {
            zone_hexes[*z as usize].push(h);
        }
        if d.tags.iter().any(|t| t == "Terrain") {
            obstacles.push(h);
        }
        for tag in &d.tags {
            if let Some(sp) = parse_spawn(tag, h)? {
                spawn_points.push(sp);
            }
        }
    }

    // Casa → zona, na ordem das zonas (a última vence, como `populate_tiles_from_zones`).
    let mut zone_of: HashMap<Hex, ZoneId> = HashMap::new();
    for (z, hexes) in zone_hexes.iter().enumerate() {
        for h in hexes {
            zone_of.insert(*h, z as ZoneId);
        }
    }
    if zone_of.is_empty() {
        return Err("mapa sem casas".into());
    }

    // Paralelogramo coberto: as casas do mapa mais 2 de margem em q e em r. Fora do mapa,
    // tudo é terreno: margem e buracos dão no mesmo.
    let (mut qmin, mut qmax, mut rmin, mut rmax) = (i8::MAX, i8::MIN, i8::MAX, i8::MIN);
    for h in zone_of.keys() {
        (qmin, qmax, rmin, rmax) = (qmin.min(h.q), qmax.max(h.q), rmin.min(h.r), rmax.max(h.r));
    }
    let (q0, r0) = (qmin - 2, rmin - 2);
    let (width, height) = ((qmax - qmin + 5) as u8, (rmax - rmin + 5) as u8);
    let inside =
        |h: Hex| h.q >= q0 && h.r >= r0 && h.q < q0 + width as i8 && h.r < r0 + height as i8;
    if let Some(h) = obstacles.iter().find(|h| !inside(**h)) {
        return Err(format!("terreno {h} fora do mapa"));
    }
    if let Some(sp) = spawn_points.iter().find(|sp| !inside(sp.hex)) {
        return Err(format!("nascimento {} fora do mapa", sp.hex));
    }
    if spawn_points.len() > u8::MAX as usize {
        return Err(format!(
            "{} nascimentos: o limite é {}",
            spawn_points.len(),
            u8::MAX
        ));
    }

    let mut all: Vec<Hex> = (0..width as i8)
        .flat_map(|dq| (0..height as i8).map(move |dr| Hex::new(q0 + dq, r0 + dr)))
        .collect();
    let terrain = |h: &Hex| !zone_of.contains_key(h) || obstacles.contains(h);
    all.sort_by_key(|h| (terrain(h), *h));
    let playable = all.iter().filter(|h| !terrain(h)).count() as u16;

    let mut grid = vec![0 as TileId; all.len()];
    let mut tiles = Vec::with_capacity(all.len());
    for (id, h) in all.iter().enumerate() {
        grid[(h.q - q0) as usize * height as usize + (h.r - r0) as usize] = id as TileId;
        tiles.push(Tile {
            hex: *h,
            zone: zone_of.get(h).copied(),
            terrain: terrain(h),
            spawn: None,
        });
    }
    let tile_at = |h: Hex| {
        inside(h).then(|| grid[(h.q - q0) as usize * height as usize + (h.r - r0) as usize])
    };

    for (i, sp) in spawn_points.iter().enumerate() {
        if let Some(t) = tile_at(sp.hex) {
            tiles[t as usize].spawn = Some(i as u8);
        }
    }
    let neighbors: Vec<[Option<TileId>; 6]> = tiles
        .iter()
        .map(|t| std::array::from_fn(|d| tile_at(t.hex.neighbor(d))))
        .collect();

    let mut zones: Vec<Zone> = file
        .zone_definitions
        .iter()
        .zip(&zone_hexes)
        .map(|(z, hexes)| {
            let inserted: Vec<(i64, Hex)> = hexes
                .iter()
                .map(|h| (crate::py::hex_hash(h.q, h.r, h.s()), *h))
                .collect();
            let py_order = crate::py::set_order(&inserted)
                .into_iter()
                .map(|h| tile_at(h).unwrap())
                .collect();
            Zone {
                id: z.id.clone(),
                label: z.label.clone(),
                tiles: Vec::new(),
                neighbors: Vec::new(),
                spawn_points: Vec::new(),
                py_order,
                py_neighbors: Vec::new(),
            }
        })
        .collect();
    for (id, t) in tiles.iter().enumerate() {
        let Some(z) = t.zone else { continue };
        zones[z as usize].tiles.push(id as TileId);
        for n in neighbors[id].iter().flatten() {
            if let Some(nz) = tiles[*n as usize].zone
                && nz != z
                && !zones[z as usize].neighbors.contains(&nz)
            {
                zones[z as usize].neighbors.push(nz);
            }
        }
    }
    for z in &mut zones {
        z.neighbors.sort();
    }
    // Cada nascimento vai para a primeira zona (na ordem do arquivo) que contém a casa.
    for (i, sp) in spawn_points.iter().enumerate() {
        if let Some(z) = zone_hexes.iter().position(|hs| hs.contains(&sp.hex)) {
            zones[z].spawn_points.push(i as u8);
        }
    }

    // Faixas: "lanes" (rótulos) ou o "lane" antigo ou o padrão; rótulo desconhecido é pulado.
    let mut label_to_zone: HashMap<&str, ZoneId> = HashMap::new();
    for (i, z) in file.zone_definitions.iter().enumerate() {
        if let Some(l) = z.label.as_deref().filter(|l| !l.is_empty()) {
            label_to_zone.insert(l, i as ZoneId);
        }
    }
    let resolve = |labels: &[String]| -> Vec<ZoneId> {
        labels
            .iter()
            .filter_map(|l| label_to_zone.get(l.as_str()).copied())
            .collect()
    };
    let labels_of = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut lanes = Vec::new();
    match file.lanes.as_ref().filter(|m| !m.is_empty()) {
        Some(m) => {
            for (id, v) in m {
                let zs = resolve(&labels_of(v));
                if zs.len() >= 3 {
                    lanes.push(Lane {
                        id: id.clone(),
                        zones: zs,
                    });
                }
            }
        }
        None => {
            let default = ["RedBase", "RedBeach", "Mid", "BlueBeach", "BlueBase"]
                .map(String::from)
                .to_vec();
            let labels = file
                .lane
                .clone()
                .filter(|l| !l.is_empty())
                .unwrap_or(default);
            let zs = resolve(&labels);
            if zs.len() >= 3 {
                lanes.push(Lane {
                    id: "lane_1".into(),
                    zones: zs,
                });
            }
        }
    }

    let mut starting_battle_zones = Vec::new();
    for (lane_id, v) in file.battle_zones.iter().flatten() {
        let Some(li) = lanes.iter().position(|l| &l.id == lane_id) else {
            continue;
        };
        let Some(z) = v.as_str().and_then(|l| label_to_zone.get(l).copied()) else {
            continue;
        };
        if lanes[li].zones.contains(&z) {
            starting_battle_zones.push((li, z));
        }
    }

    // `_add_terrain_padding_and_holes`: o terreno fora das zonas entra em `holes | padding_hexes`
    // (dois `set`), e a visão o lista na ordem em que o CPython percorre essa união. Margem é a
    // casa fora do mapa de onde se chega, só por casas fora do mapa, ao lado de fora do
    // paralelogramo; buraco, a que não chega.
    let in_map = |h: Hex| zone_of.contains_key(&h);
    let slot = |h: Hex| (h.q - q0) as usize * height as usize + (h.r - r0) as usize;
    let mut outer = vec![false; all.len()];
    let mut queue: Vec<Hex> = Vec::new();
    for h in &all {
        if !in_map(*h) && (0..6).any(|d| !inside(h.neighbor(d))) {
            outer[slot(*h)] = true;
            queue.push(*h);
        }
    }
    while let Some(h) = queue.pop() {
        for d in 0..6 {
            let n = h.neighbor(d);
            if inside(n) && !in_map(n) && !std::mem::replace(&mut outer[slot(n)], true) {
                queue.push(n);
            }
        }
    }
    let (mut holes, mut padding) = (Vec::new(), Vec::new());
    for q in q0..q0 + width as i8 {
        for r in r0..r0 + height as i8 {
            let h = Hex::new(q, r);
            if !in_map(h) {
                let entry = (crate::py::hex_hash(h.q, h.r, h.s()), h);
                if outer[slot(h)] {
                    padding.push(entry);
                } else {
                    holes.push(entry);
                }
            }
        }
    }
    let outside_tiles: Vec<TileId> = crate::py::union_order(&holes, &padding)
        .into_iter()
        .filter_map(tile_at)
        .collect();

    let mut listed = vec![false; tiles.len()];
    let mut py_order = Vec::with_capacity(tiles.len());
    let zone_tiles = zones.iter().flat_map(|z| z.py_order.iter().copied());
    for t in zone_tiles
        .chain(outside_tiles)
        .chain(0..tiles.len() as TileId)
    {
        if !std::mem::replace(&mut listed[t as usize], true) {
            py_order.push(t);
        }
    }

    // `Zone.neighbors` do Python: a ordem em que o `map_loader` achou cada par de zonas.
    for &t in &py_order {
        let Some(z) = tiles[t as usize].zone else {
            continue;
        };
        for n in neighbors[t as usize].iter().flatten() {
            let Some(nz) = tiles[*n as usize].zone else {
                continue;
            };
            if nz == z {
                continue;
            }
            if !zones[z as usize].py_neighbors.contains(&nz) {
                zones[z as usize].py_neighbors.push(nz);
            }
            if !zones[nz as usize].py_neighbors.contains(&z) {
                zones[nz as usize].py_neighbors.push(z);
            }
        }
    }

    let mut py_rank = vec![0; tiles.len()];
    for (rank, &t) in py_order.iter().enumerate() {
        py_rank[t as usize] = rank as u16;
    }

    Ok(Board {
        map_id,
        tiles,
        py_order,
        py_rank,
        playable,
        neighbors,
        zones,
        spawn_points,
        lanes,
        starting_battle_zones,
        q0,
        r0,
        width,
        height,
        grid,
    })
}

/// Linha reta (`domain/hex.py`).
impl Hex {
    /// `is_straight_line`: alguma coordenada cúbica igual.
    pub fn is_straight_line(self, o: Hex) -> bool {
        self.q == o.q || self.r == o.r || self.s() == o.s()
    }

    /// `direction_to`: a direção de `self` até `o`, se estiverem em linha reta.
    pub fn direction_to(self, o: Hex) -> Option<usize> {
        if self == o || !self.is_straight_line(o) {
            return None;
        }
        let n = self.distance(o) as i8;
        let unit = ((o.q - self.q) / n, (o.r - self.r) / n);
        DIRECTIONS.iter().position(|d| *d == unit)
    }

    /// `line_to`: as casas depois de `self` até `o`, inclusive; `None` fora de linha reta (o
    /// `ValueError` do Python).
    pub fn line_to(self, o: Hex) -> Option<Vec<Hex>> {
        if !self.is_straight_line(o) {
            return None;
        }
        let Some(d) = self.direction_to(o) else {
            return Some(Vec::new());
        };
        let mut h = self;
        Some(
            (0..self.distance(o))
                .map(|_| {
                    h = h.neighbor(d);
                    h
                })
                .collect(),
        )
    }
}
