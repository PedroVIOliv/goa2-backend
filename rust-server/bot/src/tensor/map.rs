//! O que o tabuleiro fixa para a partida toda e o tradutor guarda por mapa: a ordem das casas, das
//! zonas e das faixas (a do texto da referência, `tile:q:r:s`), as linhas já prontas das casas e as
//! ligações de tabuleiro (casa vizinha de casa, casa na zona, zona vizinha, zona na faixa).
//!
//! No Python é o `_BOARD_EDGES` (cerca de 3.500 ligações por posição, montadas e ordenadas uma vez
//! por mapa). Aqui as linhas das casas também ficam prontas; por posição só muda `has_occupant`.

use super::kinds::{EdgeKind, Tile as TileSlot, TokenKind};
use super::plan::{Sink, TranslateError, V, blank};
use super::translate::GraphPlans;
use goa2::domain::board::{Board, Hex, SpawnKind, Team, TileId, ZoneId};

/// Uma lista de ligações entre peças de um tipo, em linhas das tabelas (já ordenada).
#[derive(Default, Clone)]
pub struct EdgeList {
    pub source: Vec<u32>,
    pub target: Vec<u32>,
}

/// As linhas das casas, prontas.
#[derive(Default, Clone)]
pub struct TileRows {
    pub numeric: Vec<f32>,
    pub valid: Vec<bool>,
    pub categorical: Vec<u32>,
    /// A coluna numérica de `has_occupant`, se o esquema a tem.
    pub occupant_column: Option<usize>,
    pub numeric_width: usize,
}

/// O que o mapa fixa.
pub struct MapCache {
    pub map_id: String,
    pub tiles: usize,
    pub zones: usize,
    pub lanes: usize,
    /// Para qual cabeça (política ou valor) as linhas estão prontas (o vocabulário pode diferir).
    pub head: usize,
    /// Linha de cada casa (por `TileId`) e a casa de cada linha.
    pub tile_row: Vec<u32>,
    pub tile_order: Vec<TileId>,
    pub tile_rows: TileRows,
    /// Linha de cada zona (por `ZoneId`) e a zona de cada linha.
    pub zone_row: Vec<u32>,
    pub zone_order: Vec<ZoneId>,
    /// Linha de cada faixa (por índice em `Board::lanes`) e a faixa de cada linha.
    pub lane_row: Vec<u32>,
    pub lane_order: Vec<usize>,
    /// Por zona (`ZoneId`): a primeira faixa, em ordem de id, que a contém (linha da faixa).
    pub zone_lane: Vec<Option<u32>>,
    pub playable: usize,
    pub hex_adjacent: EdgeList,
    pub tile_in_zone: EdgeList,
    pub zone_adjacent: EdgeList,
    pub zone_in_lane: EdgeList,
}

/// A `local_ref` da casa (`_tile_ref`).
pub fn tile_text(h: Hex) -> String {
    format!("tile:{}:{}:{}", h.q, h.r, h.s())
}

impl MapCache {
    pub fn matches(&self, board: &Board, head: usize) -> bool {
        self.head == head
            && self.map_id == board.map_id
            && self.tiles == board.tiles.len()
            && self.zones == board.zones.len()
            && self.lanes == board.lanes.len()
    }

    pub fn build(
        board: &Board,
        plans: &mut GraphPlans,
        head: usize,
        scratch: &mut super::hash::Scratch,
        tmp: &mut Vec<f32>,
    ) -> Result<MapCache, TranslateError> {
        // As casas na ordem do texto da referência.
        let mut tile_order: Vec<TileId> = (0..board.tiles.len() as TileId).collect();
        let refs: Vec<String> = board.tiles.iter().map(|t| tile_text(t.hex)).collect();
        tile_order.sort_unstable_by(|&a, &b| refs[a as usize].cmp(&refs[b as usize]));
        let mut tile_row = vec![0u32; board.tiles.len()];
        for (row, &t) in tile_order.iter().enumerate() {
            tile_row[t as usize] = row as u32;
        }
        // As zonas e as faixas, pelo id.
        let mut zone_order: Vec<ZoneId> = (0..board.zones.len() as ZoneId).collect();
        zone_order
            .sort_unstable_by(|&a, &b| board.zones[a as usize].id.cmp(&board.zones[b as usize].id));
        let mut zone_row = vec![0u32; board.zones.len()];
        for (row, &z) in zone_order.iter().enumerate() {
            zone_row[z as usize] = row as u32;
        }
        let mut lane_order: Vec<usize> = (0..board.lanes.len()).collect();
        lane_order.sort_unstable_by(|&a, &b| board.lanes[a].id.cmp(&board.lanes[b].id));
        let mut lane_row = vec![0u32; board.lanes.len()];
        for (row, &l) in lane_order.iter().enumerate() {
            lane_row[l] = row as u32;
        }
        let mut zone_lane: Vec<Option<u32>> = vec![None; board.zones.len()];
        for (row, &l) in lane_order.iter().enumerate() {
            for &z in &board.lanes[l].zones {
                zone_lane[z as usize].get_or_insert(row as u32);
            }
        }
        // As linhas das casas.
        let k = plans.token_index[TokenKind::Tile as usize] as usize;
        let numeric_width = plans.tokens.plans[k].numeric_width;
        let occupant_column = plans.tokens.records[k]
            .numeric
            .iter()
            .position(|c| c.source == "has_occupant");
        let mut rows = TileRows {
            occupant_column,
            numeric_width,
            ..TileRows::default()
        };
        {
            let (mut ref_index, mut ref_kind) = (Vec::new(), Vec::new());
            for &t in &tile_order {
                let tile = board.tile(t);
                let mut v = blank();
                v[TileSlot::Q as usize] = V::Int(i64::from(tile.hex.q));
                v[TileSlot::R as usize] = V::Int(i64::from(tile.hex.r));
                v[TileSlot::S as usize] = V::Int(i64::from(tile.hex.s()));
                v[TileSlot::IsTerrain as usize] = V::Bool(tile.terrain);
                v[TileSlot::HasOccupant as usize] = V::Bool(false);
                if let Some(i) = tile.spawn {
                    let sp = &board.spawn_points[i as usize];
                    v[TileSlot::SpawnTeam as usize] = V::Str(match sp.team {
                        Team::Red => "RED",
                        Team::Blue => "BLUE",
                    });
                    v[TileSlot::SpawnType as usize] = V::Str(match sp.kind {
                        SpawnKind::Hero => "HERO",
                        SpawnKind::Minion(_) => "MINION",
                    });
                }
                let mut sink = Sink {
                    numeric: &mut rows.numeric,
                    valid: &mut rows.valid,
                    categorical: &mut rows.categorical,
                    ref_index: &mut ref_index,
                    ref_kind: &mut ref_kind,
                };
                plans.tokens.push(k, &v, scratch, tmp, &mut sink)?;
            }
        }
        // As ligações de tabuleiro, ordenadas por (origem, destino) em linhas.
        let mut hex_adjacent = EdgeList::default();
        for (row, &t) in tile_order.iter().enumerate() {
            // Pela coordenada, como o Python: vizinha é a casa que existe nos seis deslocamentos.
            let hex = board.tile(t).hex;
            let mut targets: Vec<u32> = (0..6)
                .filter_map(|d| board.tile_at(hex.neighbor(d)))
                .map(|n| tile_row[n as usize])
                .collect();
            targets.sort_unstable();
            for target in targets {
                hex_adjacent.source.push(row as u32);
                hex_adjacent.target.push(target);
            }
        }
        let mut tile_in_zone = EdgeList::default();
        for (row, &t) in tile_order.iter().enumerate() {
            if let Some(z) = board.tile(t).zone {
                tile_in_zone.source.push(row as u32);
                tile_in_zone.target.push(zone_row[z as usize]);
            }
        }
        let mut zone_adjacent = EdgeList::default();
        for (row, &z) in zone_order.iter().enumerate() {
            let mut targets: Vec<u32> = board.zones[z as usize]
                .py_neighbors
                .iter()
                .map(|&n| zone_row[n as usize])
                .collect();
            targets.sort_unstable();
            targets.dedup();
            for target in targets {
                zone_adjacent.source.push(row as u32);
                zone_adjacent.target.push(target);
            }
        }
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for (lane, l) in lane_order.iter().enumerate() {
            for &z in &board.lanes[*l].zones {
                pairs.push((zone_row[z as usize], lane as u32));
            }
        }
        pairs.sort_unstable();
        let zone_in_lane = EdgeList {
            source: pairs.iter().map(|p| p.0).collect(),
            target: pairs.iter().map(|p| p.1).collect(),
        };
        Ok(MapCache {
            map_id: board.map_id.clone(),
            tiles: board.tiles.len(),
            zones: board.zones.len(),
            lanes: board.lanes.len(),
            head,
            tile_row,
            tile_order,
            tile_rows: rows,
            zone_row,
            zone_order,
            lane_row,
            lane_order,
            zone_lane,
            playable: board.tiles.iter().filter(|t| !t.terrain).count(),
            hex_adjacent,
            tile_in_zone,
            zone_adjacent,
            zone_in_lane,
        })
    }

    /// A linha da casa em `hex`, se há casa ali.
    pub fn tile_at(&self, board: &Board, hex: Hex) -> Option<(TileId, u32)> {
        board.tile_at(hex).map(|t| (t, self.tile_row[t as usize]))
    }
}

impl EdgeKind {
    /// As listas fixas do mapa para este tipo de ligação, se ele é de tabuleiro.
    pub fn board_list(self, map: &MapCache) -> Option<(&EdgeList, TokenKind, TokenKind)> {
        match self {
            EdgeKind::HexAdjacent => Some((&map.hex_adjacent, TokenKind::Tile, TokenKind::Tile)),
            EdgeKind::TileInZone => Some((&map.tile_in_zone, TokenKind::Tile, TokenKind::Zone)),
            EdgeKind::ZoneAdjacent => Some((&map.zone_adjacent, TokenKind::Zone, TokenKind::Zone)),
            EdgeKind::ZoneInLane => Some((&map.zone_in_lane, TokenKind::Zone, TokenKind::Lane)),
            _ => None,
        }
    }
}
