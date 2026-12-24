//! Where a tile stands across the lane: the three bands of the battle zone and the jungle's pockets
//! (the blunder notebook's types R1 and J, `docs/pesquisa/blunder-notebook.md`).
//!
//! **Bands.** The lane runs from the red heroes' spawn points to the blue ones'. The battle zone the
//! game opens in (`Mid` on the Forgotten Island) is as wide across that lane as it is long, so a team of
//! three can take a side each. The tiles' coordinate across the lane (the projection on the
//! perpendicular of the red-to-blue axis) is cut into three equal parts over the opening battle
//! zones' extent: band 0, 1 and 2. Every other tile gets the band its coordinate falls in, clamped
//! to the extent (the red jungle is all band 0, the red beach bands 1 and 2), so a hero can pick its
//! side from the base, before it reaches the zone.
//!
//! **Pockets.** A jungle tile none of whose neighbours is in another kind of zone (every neighbour is a
//! jungle tile, or the edge of the map): a hero standing there is out of the fight and out of the way
//! of everything. A zone is a jungle when its id says so (`RedJungle`, `BlueJungle1`, `Jungle`: every
//! map names them that way; the `River` of `across_the_river` is not one).
//!
//! The table is made once per game (`Thumb`, `Tracker`); nothing here depends on the state except
//! `Flanks::taken` and `Flanks::covered`, which read where the heroes stand.

use crate::thumb::hero_positions;
use goa2::domain::board::{SpawnKind, Team, TileId, ZoneId};
use goa2::domain::state::{Game, State};

/// The bands the battle zone is cut into.
pub const BANDS: u8 = 3;

/// The bands of a map, its jungle pockets and the zones that matter for them.
#[derive(Clone, Debug)]
pub struct Flanks {
    /// Per tile: its band (`BANDS` for a tile outside every zone).
    band: Box<[u8]>,
    /// Per tile: a jungle tile with no neighbour outside the jungle.
    pocket: Box<[bool]>,
    /// Per zone: one of the zones the game opens its battle in.
    fight: Box<[bool]>,
    /// Per zone: a hero spawns there (a base: a hero that stands in one has not set out yet).
    base: Box<[bool]>,
}

impl Flanks {
    pub fn new(game: &Game) -> Flanks {
        let board = &game.board;
        let mut fight = vec![false; board.zones.len()];
        for (lane, l) in board.lanes.iter().enumerate() {
            let opening = board
                .starting_battle_zones
                .iter()
                .find(|(i, _)| *i == lane)
                .map(|(_, z)| *z)
                .or_else(|| l.zones.get(l.zones.len() / 2).copied());
            if let Some(z) = opening {
                fight[z as usize] = true;
            }
        }
        let mut base = vec![false; board.zones.len()];
        let mut spawns = [(0.0, 0.0, 0u32); 2];
        for sp in &board.spawn_points {
            if sp.kind != SpawnKind::Hero {
                continue;
            }
            if let Some(zone) = board.tile_at(sp.hex).and_then(|t| board.tile(t).zone) {
                base[zone as usize] = true;
            }
            let (x, y) = cartesian(sp.hex.q, sp.hex.r);
            let side = &mut spawns[usize::from(sp.team == Team::Blue)];
            *side = (side.0 + x, side.1 + y, side.2 + 1);
        }
        // The unit vector across the lane; a map with no heroes' bases keeps the x axis' perpendicular.
        let across = match spawns {
            [(rx, ry, r @ 1..), (bx, by, b @ 1..)] => {
                let (dx, dy) = (
                    bx / f64::from(b) - rx / f64::from(r),
                    by / f64::from(b) - ry / f64::from(r),
                );
                let len = dx.hypot(dy).max(f64::EPSILON);
                (-dy / len, dx / len)
            }
            _ => (0.0, 1.0),
        };
        let lateral: Vec<f64> = board
            .tiles
            .iter()
            .map(|t| {
                let (x, y) = cartesian(t.hex.q, t.hex.r);
                x * across.0 + y * across.1
            })
            .collect();
        let in_fight = |zone: Option<ZoneId>| zone.is_some_and(|z| fight[z as usize]);
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for (t, &l) in board.tiles.iter().zip(&lateral) {
            if in_fight(t.zone) {
                lo = lo.min(l);
                hi = hi.max(l);
            }
        }
        let width = hi - lo;
        let band = board
            .tiles
            .iter()
            .zip(&lateral)
            .map(|(t, &l)| match t.zone {
                Some(_) if width > 0.0 => {
                    (f64::from(BANDS) * (l - lo) / width).clamp(0.0, f64::from(BANDS - 1)) as u8
                }
                _ => BANDS,
            })
            .collect();
        let jungle_zone: Vec<bool> = board
            .zones
            .iter()
            .map(|z| z.id.contains("Jungle"))
            .collect();
        let jungle = |zone: Option<ZoneId>| zone.is_some_and(|z| jungle_zone[z as usize]);
        let pocket = board
            .tiles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                jungle(t.zone)
                    && board.neighbors[i]
                        .iter()
                        .flatten()
                        .all(|&n| board.tile(n).zone.is_none() || jungle(board.tile(n).zone))
            })
            .collect();
        Flanks {
            band,
            pocket,
            fight: fight.into(),
            base: base.into(),
        }
    }

    /// The band of a tile, `None` outside every zone (or on a map whose battle zone has no width).
    #[inline]
    pub fn band(&self, tile: TileId) -> Option<u8> {
        Some(self.band[tile as usize]).filter(|&b| b < BANDS)
    }

    /// Is this a jungle tile with no neighbour outside the jungle?
    #[inline]
    pub fn is_pocket(&self, tile: TileId) -> bool {
        self.pocket[tile as usize]
    }

    /// The bands (a bit each) that the heroes of `team` other than `except` have set out to: the ones
    /// standing outside the heroes' bases.
    pub fn taken(&self, game: &Game, st: &State, team: Team, except: Option<u8>) -> u8 {
        let mut taken = 0;
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team != team || Some(h as u8) == except {
                continue;
            }
            for tile in hero_positions(game, st, h as u8) {
                let zone = game.board.tile(tile).zone;
                if zone.is_some_and(|z| !self.base[z as usize])
                    && let Some(b) = self.band(tile)
                {
                    taken |= 1 << b;
                }
            }
        }
        taken
    }

    /// How many bands the heroes of `team` cover: those with a hero standing in a battle zone the game
    /// opened in.
    pub fn covered(&self, game: &Game, st: &State, team: Team) -> u32 {
        let mut seen = 0u8;
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team != team {
                continue;
            }
            for tile in hero_positions(game, st, h as u8) {
                if self.in_opening_fight(game, tile)
                    && let Some(b) = self.band(tile)
                {
                    seen |= 1 << b;
                }
            }
        }
        seen.count_ones()
    }

    /// Is the tile in a zone the game opens its battle in?
    pub fn in_opening_fight(&self, game: &Game, tile: TileId) -> bool {
        game.board
            .tile(tile)
            .zone
            .is_some_and(|z| self.fight[z as usize])
    }
}

/// The axial coordinates as a point of the plane (a hex is `sqrt(3)/2` of a row tall).
fn cartesian(q: i8, r: i8) -> (f64, f64) {
    (
        f64::from(q) + f64::from(r) / 2.0,
        f64::from(r) * 0.866_025_403_784_438_6,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::domain::board::Hex;

    fn island() -> (Game, Flanks) {
        let heroes = goa2::data::heroes().expect("heroes");
        let (game, _) = crate::create(
            &heroes,
            "forgotten_island",
            &["Arien", "Brogan", "Wuk"],
            &["Rowenna", "Garrus", "Misa"],
            goa2::domain::state::GameType::Long,
            1,
        )
        .expect("game");
        let flanks = Flanks::new(&game);
        (game, flanks)
    }

    fn tile(game: &Game, q: i8, r: i8) -> TileId {
        game.board.tile_at(Hex::new(q, r)).expect("a tile")
    }

    /// The blue jungle's far corner is a pocket, and so is its red mirror; a jungle tile that touches
    /// the battle zone or a base is not, and no tile of another zone is.
    #[test]
    fn the_jungle_pockets_of_the_island() {
        let (game, flanks) = island();
        for (q, r) in [(-2, 4), (-1, 4), (5, -11), (4, -11)] {
            assert!(flanks.is_pocket(tile(&game, q, r)), "({q}, {r})");
        }
        // Touching Mid (-1, 3), the red jungle's tile next to Mid (-1, -7), and the beaches.
        for (q, r) in [(-1, 3), (-1, -7), (-4, 3), (8, -9)] {
            assert!(!flanks.is_pocket(tile(&game, q, r)), "({q}, {r})");
        }
        let pockets = (0..game.board.tiles.len() as TileId)
            .filter(|&t| flanks.is_pocket(t))
            .count();
        assert_eq!(pockets, 16);
        for t in (0..game.board.tiles.len() as TileId).filter(|&t| flanks.is_pocket(t)) {
            let zone = game.board.tile(t).zone.expect("a zone");
            assert!(game.board.zones[zone as usize].id.contains("Jungle"));
        }
    }

    /// The battle zone's three bands each hold a fair share of it, the sides of the map are in the
    /// outer bands, and the two beaches and the two jungles are on opposite sides.
    #[test]
    fn the_battle_zone_is_cut_in_three_bands_across_the_lane() {
        let (game, flanks) = island();
        let mid = game.board.zone_index("Mid").expect("Mid");
        let mut count = [0; 3];
        for &t in &game.board.zones[mid as usize].tiles {
            count[flanks.band(t).expect("a band") as usize] += 1;
        }
        assert!(count.iter().all(|&c| c >= 15), "{count:?}");
        assert_eq!(count.iter().sum::<i32>(), 60);
        let band_of = |q, r| flanks.band(tile(&game, q, r)).expect("a band");
        assert_eq!(band_of(-2, 4), 2, "the blue jungle's end");
        assert_eq!(band_of(5, -11), 0, "the red jungle's end");
        assert_ne!(
            band_of(-5, 1),
            band_of(8, -9),
            "the beaches face opposite ways"
        );
        assert!(flanks.in_opening_fight(&game, tile(&game, 1, -2)));
        assert!(!flanks.in_opening_fight(&game, tile(&game, -2, 4)));
    }
}
