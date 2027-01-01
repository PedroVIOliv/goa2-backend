//! The board's geometry: straight lines, and the distance index against a scan.

use goa2::domain::board::{Board, Hex};
use std::collections::BTreeSet;

/// Straight line like `domain/hex.py`: direction NE = 0 and the path without the starting tile.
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

/// `py_rank` is the inverse of `py_order`, and `tiles_within` lists the same tiles as sweeping the map
/// and measuring distance (from each tile of each map, ranges from -1 to 9).
#[test]
fn rank_and_disk_agree_with_a_scan() {
    for (name, _) in goa2::domain::board::BUILTIN_MAPS {
        let b = Board::builtin(name).unwrap();
        for (rank, &t) in b.py_order.iter().enumerate() {
            assert_eq!(b.py_rank[t as usize] as usize, rank, "{name}: position");
        }
        for origin in b.tiles.iter().map(|t| t.hex) {
            for max in -1..=9 {
                let scan: BTreeSet<_> = (0..b.tiles.len() as u16)
                    .filter(|&t| max >= 0 && origin.distance(b.tile(t).hex) as i32 <= max)
                    .collect();
                if let Some(disk) = b.tiles_within(origin, max) {
                    let set: BTreeSet<_> = disk.iter().copied().collect();
                    assert_eq!(disk.len(), set.len(), "{name}: repeated tile");
                    assert_eq!(set, scan, "{name}: {origin:?} range {max}");
                }
            }
        }
    }
}
