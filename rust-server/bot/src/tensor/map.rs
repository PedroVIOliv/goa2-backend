//! What the board fixes for the whole game and the translator keeps per map: the order of the tiles, zones
//! and lanes (that of the reference's text, `tile:q:r:s`), the tiles' ready rows and the
//! board edges (tile next to tile, tile in zone, neighboring zone, zone in lane).
//!
//! In Python it is `_BOARD_EDGES` (about 3,500 edges per position, built and sorted once
//! per map). Here the tiles' rows are also ready; per position only `has_occupant` changes.

use super::kinds::{EdgeKind, Tile as TileSlot, TokenKind};
use super::plan::{Sink, TranslateError, V, blank};
use super::translate::GraphPlans;
use goa2::domain::board::{Board, Hex, SpawnKind, Team, TileId, ZoneId};

/// A list of edges between pieces of a type, in table rows (already sorted).
#[derive(Default, Clone)]
pub struct EdgeList {
    pub source: Vec<u32>,
    pub target: Vec<u32>,
}

/// The tiles' rows, ready.
#[derive(Default, Clone)]
pub struct TileRows {
    pub numeric: Vec<f32>,
    pub valid: Vec<bool>,
    pub categorical: Vec<u32>,
    /// The numeric column of `has_occupant`, if the schema has it.
    pub occupant_column: Option<usize>,
    pub numeric_width: usize,
}

/// What the map fixes.
pub struct MapCache {
    pub map_id: String,
    pub tiles: usize,
    pub zones: usize,
    pub lanes: usize,
    /// For which head (policy or value) the rows are ready (the vocabulary may differ).
    pub head: usize,
    /// Each tile's row (by `TileId`) and each row's tile.
    pub tile_row: Vec<u32>,
    pub tile_order: Vec<TileId>,
    pub tile_rows: TileRows,
    /// Each zone's row (by `ZoneId`) and each row's zone.
    pub zone_row: Vec<u32>,
    pub zone_order: Vec<ZoneId>,
    /// Each lane's row (by index in `Board::lanes`) and each row's lane.
    pub lane_row: Vec<u32>,
    pub lane_order: Vec<usize>,
    /// Per zone (`ZoneId`): the first lane, in id order, that contains it (the lane's row).
    pub zone_lane: Vec<Option<u32>>,
    pub playable: usize,
    pub hex_adjacent: EdgeList,
    pub tile_in_zone: EdgeList,
    pub zone_adjacent: EdgeList,
    pub zone_in_lane: EdgeList,
}

/// The tile's `local_ref` (`_tile_ref`).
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
        // The tiles in the order of the reference's text.
        let mut tile_order: Vec<TileId> = (0..board.tiles.len() as TileId).collect();
        let refs: Vec<String> = board.tiles.iter().map(|t| tile_text(t.hex)).collect();
        tile_order.sort_unstable_by(|&a, &b| refs[a as usize].cmp(&refs[b as usize]));
        let mut tile_row = vec![0u32; board.tiles.len()];
        for (row, &t) in tile_order.iter().enumerate() {
            tile_row[t as usize] = row as u32;
        }
        // The zones and the lanes, by id.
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
        // The tiles' rows.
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
        // The board edges, sorted by (origin, destination) in rows.
        let mut hex_adjacent = EdgeList::default();
        for (row, &t) in tile_order.iter().enumerate() {
            // By coordinate, like Python: a neighbor is the tile that exists in the six displacements.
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

    /// The row of the tile at `hex`, if there is a tile there.
    pub fn tile_at(&self, board: &Board, hex: Hex) -> Option<(TileId, u32)> {
        board.tile_at(hex).map(|t| (t, self.tile_row[t as usize]))
    }
}

impl EdgeKind {
    /// The map's fixed lists for this edge type, if it is a board one.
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
