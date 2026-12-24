//! The starting positions: changing the starting tile, asking for and answering a swap of places.
//!
//! Reference: `goa2/engine/starting_positions.py`. In R1T1, while the hero has not committed a
//! card, he can change tile or swap places with an ally; his view lists the tiles and
//! the possible allies (`position_view`), and `apply_position` applies the change, the same function of the
//! live game and of the log replay.
//!
//! The **pending swap requests** (`starting_position_requests`) are screen state, not a game
//! decision: in Python they live in the `GameState`, here they live in the `Session` (outside the `State`, so training
//! does not pay anything) and reach the view as a parameter. Only the accepted swap goes to the log
//! (`starting_position` with `swap_with`); the request itself does not, and so it does not survive a
//! restart nor a rewind (Python also loses it on rewind, which replays from the log).

use crate::domain::board::{Hex, SpawnKind, Team, ZoneId};
use crate::domain::state::{EntityId, EntityKind, Game, Phase, State};
use crate::domain::wire::hex_json;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt;

/// `eligible`: R1T1 in planning, the hero with no committed card and with the piece on the board
/// (`len(get_piece_ids) == 1`: an override can remove it; the multi-piece hero counts with a single one
/// on the board).
pub(crate) fn eligible(st: &State, hero: u8) -> bool {
    st.phase == Phase::Planning
        && st.round == 1
        && st.turn == 1
        && !st.pending_inputs.iter().any(|(h, _)| *h == hero)
        && start_piece(st, hero).is_some()
}

/// `_piece`: the hero's only piece on the board (himself, if he has just one). The multi-piece
/// hero stays out of the common path: pieces are only looked at when he is not on the board.
fn start_piece(st: &State, hero: u8) -> Option<EntityId> {
    let me = st.hero_entity(hero);
    if st.pos[me as usize].is_some() {
        return Some(me);
    }
    single_piece(st, hero)
}

#[cold]
#[inline(never)]
fn single_piece(st: &State, hero: u8) -> Option<EntityId> {
    let mut on_board = (0..st.entities.len() as EntityId).filter(|&e| {
        matches!(st.entities[e as usize].kind, EntityKind::HeroPiece { hero: h } if h == hero)
            && st.pos[e as usize].is_some()
    });
    let first = on_board.next()?;
    on_board.next().is_none().then_some(first)
}

/// `_legal_arrangement`: the arrangement that results from putting each entity of `changes` on the tile next to it.
fn legal_arrangement(game: &Game, st: &State, hero: u8, changes: &[(EntityId, Hex)]) -> bool {
    let board = &game.board;
    let team = game.heroes[hero as usize].team;
    let spawns: BTreeSet<Hex> = board
        .spawn_points
        .iter()
        .filter(|sp| sp.kind == SpawnKind::Hero && sp.team == team)
        .map(|sp| sp.hex)
        .collect();
    let throne_zones: Vec<ZoneId> = board
        .lanes
        .iter()
        .filter_map(|lane| match team {
            Team::Red => lane.zones.first(),
            Team::Blue => lane.zones.last(),
        })
        .copied()
        .collect();
    let mut occupied: BTreeSet<Hex> = st
        .pos
        .iter()
        .enumerate()
        .filter(|(e, _)| !changes.iter().any(|(c, _)| *c as usize == *e))
        .filter_map(|(_, p)| p.map(|t| board.tile(t).hex))
        .collect();
    let dests: BTreeSet<Hex> = changes.iter().map(|(_, h)| *h).collect();
    if dests.len() != changes.len() {
        return false;
    }
    for dest in &dests {
        let Some(tile) = board.tile_at(*dest).map(|t| board.tile(t)) else {
            return false;
        };
        if tile.terrain || occupied.contains(dest) {
            return false;
        }
    }
    occupied.extend(dests.iter().copied());
    let free_spawn = spawns.iter().any(|s| !occupied.contains(s));
    for dest in &dests {
        if spawns.contains(dest) {
            continue;
        }
        let zone = board.tile_at(*dest).and_then(|t| board.tile(t).zone);
        let next_to_spawn = spawns
            .iter()
            .any(|s| (0..6).any(|d| s.neighbor(d) == *dest));
        if free_spawn || !zone.is_some_and(|z| throne_zones.contains(&z)) || !next_to_spawn {
            return false;
        }
    }
    // Leaving a spawn point cannot leave an excess hero on the throne with the spawn point free.
    if free_spawn {
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team != team {
                continue;
            }
            // `get_piece_ids`: the pieces on the board (none, if the hero is not).
            for piece in st.piece_ids(game, h as u8) {
                let at = changes
                    .iter()
                    .find(|(e, _)| *e == piece)
                    .map(|(_, h)| *h)
                    .or_else(|| st.pos[piece as usize].map(|t| board.tile(t).hex));
                if !at.is_some_and(|p| spawns.contains(&p)) {
                    return false;
                }
            }
        }
    }
    true
}

/// `destinations`: the tiles the hero can go to, in (q, r, s) order.
fn destinations(game: &Game, st: &State, hero: u8) -> Vec<Hex> {
    let board = &game.board;
    let team = game.heroes[hero as usize].team;
    let Some(piece) = start_piece(st, hero) else {
        return Vec::new();
    };
    let origin = st.pos[piece as usize].map(|t| board.tile(t).hex);
    let mut candidates = BTreeSet::new();
    for sp in &board.spawn_points {
        if sp.kind == SpawnKind::Hero && sp.team == team {
            candidates.insert(sp.hex);
            candidates.extend((0..6).map(|d| sp.hex.neighbor(d)));
        }
    }
    candidates
        .into_iter()
        .filter(|h| Some(*h) != origin && legal_arrangement(game, st, hero, &[(piece, *h)]))
        .collect()
}

/// `_swap_changes` without raising an error: is swapping places with `target` possible?
fn can_swap(game: &Game, st: &State, hero: u8, target: u8) -> bool {
    if hero == target
        || game.heroes[hero as usize].team != game.heroes[target as usize].team
        || !eligible(st, hero)
        || !eligible(st, target)
    {
        return false;
    }
    let (Some(mine), Some(theirs)) = (start_piece(st, hero), start_piece(st, target)) else {
        return false;
    };
    let (Some(mine_at), Some(theirs_at)) = (st.pos[mine as usize], st.pos[theirs as usize]) else {
        return false;
    };
    let changes = [
        (mine, game.board.tile(theirs_at).hex),
        (theirs, game.board.tile(mine_at).hex),
    ];
    legal_arrangement(game, st, hero, &changes)
}

/// `position_view`: what the hero sees of the starting positions, or `None` outside the window. `requests`
/// are the table's pending swap requests; those of the hero come out (of whoever asked or of whoever was
/// asked), in the order they were made.
pub fn position_view(game: &Game, st: &State, hero: u8, requests: &[SwapRequest]) -> Option<Value> {
    if !eligible(st, hero) {
        return None;
    }
    let team = game.heroes[hero as usize].team;
    let targets: Vec<&str> = game
        .heroes
        .iter()
        .enumerate()
        .filter(|(h, g)| g.team == team && can_swap(game, st, hero, *h as u8))
        .map(|(_, g)| g.id.as_str())
        .collect();
    let destinations: Vec<Value> = destinations(game, st, hero)
        .into_iter()
        .map(hex_json)
        .collect();
    let requests: Vec<Value> = requests
        .iter()
        .filter(|r| r.from == hero || r.to == hero)
        .map(|r| {
            json!({
                "id": id_hex(r.id),
                "from": game.heroes[r.from as usize].id,
                "to": game.heroes[r.to as usize].id,
            })
        })
        .collect();
    Some(json!({
        "destinations": destinations,
        "swap_targets": targets,
        "requests": requests,
    }))
}

/// A request's id like Python's `uuid4().hex`: 32 hexadecimal digits.
pub fn id_hex(id: u128) -> String {
    format!("{id:032x}")
}

/// A pending swap request (`starting_position_requests[id] = {from, to}`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SwapRequest {
    pub id: u128,
    /// Who asked.
    pub from: u8,
    /// Who was asked (only they answer).
    pub to: u8,
}

/// Why a position change was refused. `Display` is Python's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PositionError {
    /// Outside R1T1, or the hero already confirmed a card (or the hero does not exist).
    NotEligible,
    /// Swapping with someone not on the same team, or with oneself.
    NotTeammate,
    /// The swap would leave the arrangement illegal.
    InvalidSwap,
    /// Moving to the tile one is already on.
    SameSpace,
    /// The tile is neither a team spawn point nor a legal overflow onto the throne.
    InvalidSpace,
    /// The request no longer exists, or was not made to this hero.
    NoLongerAvailable,
}

impl fmt::Display for PositionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PositionError::NotEligible => {
                "Starting positions can only change during R1T1 planning with no committed card"
            }
            PositionError::NotTeammate => "Starting positions may only be swapped with a teammate",
            PositionError::InvalidSwap => "Invalid starting-position swap",
            PositionError::SameSpace => "Choose a different starting space",
            PositionError::InvalidSpace => {
                "Invalid starting space: use your team's spawn or legal throne overflow"
            }
            PositionError::NoLongerAvailable => "Starting-position request is no longer available",
        })
    }
}

impl std::error::Error for PositionError {}

/// `_swap_changes`: the two pieces swap tiles; error if either cannot change, if they
/// are not on the same team or if the arrangement becomes illegal. The order is Python's: eligibility of both,
/// then team, then arrangement.
fn swap_changes(
    game: &Game,
    st: &State,
    hero: u8,
    target: u8,
) -> Result<[(EntityId, Hex); 2], PositionError> {
    if !eligible(st, hero) || !eligible(st, target) {
        return Err(PositionError::NotEligible);
    }
    if hero == target || game.heroes[hero as usize].team != game.heroes[target as usize].team {
        return Err(PositionError::NotTeammate);
    }
    let (Some(mine), Some(theirs)) = (start_piece(st, hero), start_piece(st, target)) else {
        return Err(PositionError::InvalidSwap);
    };
    let (Some(mine_at), Some(theirs_at)) = (st.pos[mine as usize], st.pos[theirs as usize]) else {
        return Err(PositionError::InvalidSwap);
    };
    let changes = [
        (mine, game.board.tile(theirs_at).hex),
        (theirs, game.board.tile(mine_at).hex),
    ];
    if legal_arrangement(game, st, hero, &changes) {
        Ok(changes)
    } else {
        Err(PositionError::InvalidSwap)
    }
}

/// `apply_position`: an atomic change, validated before lifting any piece. It is also the one
/// that the log replay uses (`starting_position`). `swap_with` wins over `destination`. It does not touch
/// the pending requests: whoever has the list (the `Session`) clears them after an accepted change.
pub fn apply_position(
    game: &Game,
    st: &mut State,
    hero: u8,
    destination: Option<Hex>,
    swap_with: Option<u8>,
) -> Result<(), PositionError> {
    if !eligible(st, hero) {
        return Err(PositionError::NotEligible);
    }
    let changes: Vec<(EntityId, Hex)> = match swap_with {
        Some(target) => swap_changes(game, st, hero, target)?.to_vec(),
        None => {
            let piece = start_piece(st, hero).ok_or(PositionError::NotEligible)?;
            let at = st.pos[piece as usize].map(|t| game.board.tile(t).hex);
            let Some(dest) = destination.filter(|d| Some(*d) != at) else {
                return Err(PositionError::SameSpace);
            };
            let changes = vec![(piece, dest)];
            if !legal_arrangement(game, st, hero, &changes) {
                return Err(PositionError::InvalidSpace);
            }
            changes
        }
    };
    // The tiles were already checked (they are on the board, free): all the pieces leave and then
    // all enter, in the order of the changes, like Python.
    let tiles: Vec<_> = changes
        .iter()
        .map(|(_, h)| game.board.tile_at(*h))
        .collect::<Option<_>>()
        .ok_or(PositionError::InvalidSpace)?;
    for (e, _) in &changes {
        st.remove(*e);
    }
    for ((e, _), t) in changes.iter().zip(tiles) {
        st.place(*e, t);
    }
    // `record_position_snapshot`: after touching the positions, the turn "starts" again.
    st.last_turn_positions = st.pos.clone();
    Ok(())
}

/// `request_swap`: checks the swap and **only then** clears the hero's requests (one per requester) and
/// stores the new one. On error nothing changes. `target` is `None` for an id that is not a hero at the table (never
/// eligible).
pub fn request_swap(
    game: &Game,
    st: &State,
    requests: &mut Vec<SwapRequest>,
    hero: u8,
    target: Option<u8>,
    id: u128,
) -> Result<(), PositionError> {
    let Some(target) = target else {
        return Err(PositionError::NotEligible);
    };
    swap_changes(game, st, hero, target)?;
    clear_requests(requests, hero);
    requests.push(SwapRequest {
        id,
        from: hero,
        to: target,
    });
    Ok(())
}

/// `respond_swap`: returns who asked when the swap was accepted (it is he who goes to the log) or
/// `None` when it was refused. Only the requested hero answers. Accepting applies the swap (which the arrangement
/// may refuse: the request stays) and clears both heroes' requests.
pub fn respond_swap(
    game: &Game,
    st: &mut State,
    requests: &mut Vec<SwapRequest>,
    hero: u8,
    request_id: &str,
    accept: bool,
) -> Result<Option<u8>, PositionError> {
    let Some(at) = requests
        .iter()
        .position(|r| r.to == hero && id_hex(r.id) == request_id)
    else {
        return Err(PositionError::NoLongerAvailable);
    };
    if !accept {
        requests.remove(at);
        return Ok(None);
    }
    let from = requests[at].from;
    apply_position(game, st, from, None, Some(hero))?;
    clear_requests(requests, from);
    clear_requests(requests, hero);
    Ok(Some(from))
}

/// `clear_requests`: removes every request in which the hero asked or was asked.
pub fn clear_requests(requests: &mut Vec<SwapRequest>, hero: u8) {
    requests.retain(|r| r.from != hero && r.to != hero);
}
