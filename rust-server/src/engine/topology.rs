//! Topology: the board's dynamic connectivity (NebKher, Crack in Reality and Shift Reality).
//! Reference: `goa2/engine/topology.py`.
//!
//! Without a TOPOLOGY_SPLIT or TOPOLOGY_ISOLATION effect all tiles see each other and nothing here
//! costs more than the search in the effects list (`active::topology_active`). With one, the query
//! is DIRECTIONAL: `origin` is whoever acts and `target` whoever suffers; swapping the two can change the answer
//! (in isolation, whoever cast reaches everything, but only the line reaches whoever cast).

use crate::domain::board::{Hex, TileId};
use crate::domain::state::{EntityId, Game, State};
use crate::engine::active::{self, ActiveEffect, EffectType};

/// `math.inf`: the distance between disconnected tiles.
pub const INF: i32 = i32::MAX;

/// A tile's region relative to the split line: -1 below, 0 on the line (the bridge), 1 above.
fn region(h: Hex, e: &ActiveEffect) -> i8 {
    match e.split_axis {
        Some(axis) => (axis.of(h) - e.split_value).signum(),
        None => 0,
    }
}

/// `_check_split`: the lower side and the upper side do not reach each other; the line reaches both.
fn check_split(origin: Hex, target: Hex, e: &ActiveEffect) -> bool {
    region(origin, e) * region(target, e) >= 0
}

/// `_check_isolation`: the split plus the tile of whoever cast, which only the line reaches. The
/// restriction is one-way: whoever cast ignores their own effect. The tile is the current one of whoever
/// cast (the casting's anchor only counts with no position).
fn check_isolation(game: &Game, st: &State, origin: Hex, target: Hex, e: &ActiveEffect) -> bool {
    let isolated = st
        .tile_of(e.source)
        .map(|t| game.board.tile(t).hex)
        .or(e.isolated_hex);
    if isolated == Some(origin) {
        return true;
    }
    if !check_split(origin, target, e) {
        return false;
    }
    if isolated == Some(target) {
        return region(origin, e) == 0;
    }
    true
}

/// `are_connected`: does `origin` act on `target`? `unit_ids` are the query's units, besides those
/// that are on the two tiles: whoever is immune to the effect's owner ignores it.
#[inline(always)]
pub fn are_connected(
    game: &Game,
    st: &State,
    origin: Hex,
    target: Hex,
    unit_ids: &[EntityId],
) -> bool {
    !active::topology_active(st) || are_connected_slow(game, st, origin, target, unit_ids)
}

/// The topology case of `are_connected`, off the hot path.
#[inline(never)]
fn are_connected_slow(
    game: &Game,
    st: &State,
    origin: Hex,
    target: Hex,
    unit_ids: &[EntityId],
) -> bool {
    let mut ids: Vec<EntityId> = Vec::with_capacity(unit_ids.len() + 2);
    for &u in unit_ids {
        if !ids.contains(&u) {
            ids.push(u);
        }
    }
    for h in [origin, target] {
        if let Some(t) = game.board.tile_at(h)
            && let Some(o) = st.occupant[t as usize]
            && !ids.contains(&o)
        {
            ids.push(o);
        }
    }
    st.active_effects.iter().all(|e| {
        if !matches!(
            e.effect_type,
            EffectType::TopologySplit | EffectType::TopologyIsolation
        ) {
            return true;
        }
        if ids.iter().any(|&u| ignores(game, st, e, u)) {
            return true;
        }
        match e.effect_type {
            EffectType::TopologySplit => check_split(origin, target, e),
            _ => check_isolation(game, st, origin, target, e),
        }
    })
}

thread_local! {
    /// The topology effects that a unit is being asked whether it ignores right now, on this thread
    /// (the question is a call stack inside a single game, so nothing gets mixed up).
    static ASKING: std::cell::RefCell<Vec<(usize, EntityId)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `_ignored_for_units`, for one unit: is `u` immune to the topology effect `e`? Immunity can itself
/// depend on connectivity (the reach of Emmitt's Future Proof), which asks this again for the same unit.
/// The nested question is answered with "the effect applies": a unit ignores the effect only if its
/// immunity holds with the effect in place. Without this the stack overflows, and the server with it.
fn ignores(game: &Game, st: &State, e: &ActiveEffect, u: EntityId) -> bool {
    let question = (std::ptr::from_ref(e) as usize, u);
    if ASKING.with_borrow(|asking| asking.contains(&question)) {
        return false;
    }
    ASKING.with_borrow_mut(|asking| asking.push(question));
    let _answered = Answered;
    active::unit_ignores_effect_due_to_immunity(game, st, e, u)
}

/// Takes the last question off `ASKING` when dropped, a panic included: the server goes on after one.
struct Answered;

impl Drop for Answered {
    fn drop(&mut self) {
        ASKING.with_borrow_mut(|asking| asking.pop());
    }
}

/// `are_connected` without units: the public topology that the bot puts in the network
/// (the Python projector's `_public_topology` strips the occupants from the tiles and passes `unit_ids=()`),
/// so nobody is immune to anything and the query only looks at the topology effects.
pub fn are_connected_neutral(game: &Game, st: &State, origin: Hex, target: Hex) -> bool {
    !active::topology_active(st)
        || st.active_effects.iter().all(|e| match e.effect_type {
            EffectType::TopologySplit => check_split(origin, target, e),
            EffectType::TopologyIsolation => check_isolation(game, st, origin, target, e),
            _ => true,
        })
}

/// `distance`: the geometric distance if connected, otherwise `INF`.
pub fn distance(game: &Game, st: &State, origin: Hex, target: Hex, unit_ids: &[EntityId]) -> i32 {
    if are_connected(game, st, origin, target, unit_ids) {
        i32::from(origin.distance(target))
    } else {
        INF
    }
}

/// `are_adjacent`: next to each other and connected.
pub fn are_adjacent(game: &Game, st: &State, a: Hex, b: Hex, unit_ids: &[EntityId]) -> bool {
    a.distance(b) == 1 && are_connected(game, st, a, b, unit_ids)
}

/// `is_straight_line`: in a straight line and connected.
pub fn is_straight_line(
    game: &Game,
    st: &State,
    origin: Hex,
    target: Hex,
    unit_ids: &[EntityId],
) -> bool {
    origin.is_straight_line(target) && are_connected(game, st, origin, target, unit_ids)
}

/// `get_connected_neighbors`: the six geometric neighbors that are connected (off the map
/// too: the computation only looks at the coordinates), in the order of the directions.
pub fn connected_neighbors(game: &Game, st: &State, h: Hex, unit_ids: &[EntityId]) -> Vec<Hex> {
    (0..6)
        .map(|d| h.neighbor(d))
        .filter(|n| are_connected(game, st, h, *n, unit_ids))
        .collect()
}

/// The neighbors of tile `t` connected to it, in the order of the directions: `None` is the map's edge
/// (the neighboring tile does not exist), which the connection also tests because it only looks at the coordinates.
pub fn connected_slots(
    game: &Game,
    st: &State,
    t: TileId,
    unit_ids: &[EntityId],
) -> Vec<Option<TileId>> {
    let h = game.board.tile(t).hex;
    (0..6)
        .filter(|&d| are_connected(game, st, h, h.neighbor(d), unit_ids))
        .map(|d| game.board.neighbors[t as usize][d])
        .collect()
}

/// `get_connected_ring`: the tiles (on the map or not) at exactly `radius` from `center` that are
/// connected to it.
pub fn connected_ring(
    game: &Game,
    st: &State,
    center: Hex,
    radius: i8,
    unit_ids: &[EntityId],
) -> Vec<Hex> {
    let mut out = Vec::new();
    for dq in -radius..=radius {
        for dr in (-radius).max(-dq - radius)..=radius.min(-dq + radius) {
            let h = Hex::new(center.q + dq, center.r + dr);
            if h.distance(center) as i8 == radius && are_connected(game, st, center, h, unit_ids) {
                out.push(h);
            }
        }
    }
    out
}

/// The neighbors of tile `t` in the order of the directions (`None`: off the map), only those connected to it
/// when topology is active. Without topology it is the board's list, without a copy.
pub fn neighbor_slots<'a>(
    game: &'a Game,
    st: &State,
    t: TileId,
) -> std::borrow::Cow<'a, [Option<TileId>]> {
    neighbor_slots_for(game, st, t, &[])
}

/// `neighbor_slots` with the query's units (whoever is immune to the effect's owner ignores it).
#[inline]
pub fn neighbor_slots_for<'a>(
    game: &'a Game,
    st: &State,
    t: TileId,
    unit_ids: &[EntityId],
) -> std::borrow::Cow<'a, [Option<TileId>]> {
    if active::topology_active(st) {
        std::borrow::Cow::Owned(connected_slots(game, st, t, unit_ids))
    } else {
        std::borrow::Cow::Borrowed(&game.board.neighbors[t as usize])
    }
}
