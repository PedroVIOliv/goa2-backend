//! The end of the round (minion battle, wave push, cards returning, leveling up,
//! upgrades) and the hero's respawn.
//!
//! Reference: `goa2/engine/steps/phases.py` (`EndPhaseStep`, `EndPhaseCleanupStep`),
//! `steps/combat.py` (`MinionBattleStep`, `CheckLanePushStep`, `LanePushStep`,
//! `RespawnHeroStep`, `_wipe_minions_in_zone`, `_respawn_minions_at_spawn_points`),
//! `steps/selection.py` (`ChooseMinionRemovalStep`), `steps/cards.py` (`ResolveUpgradesStep`,
//! `RoundResetStep`, `apply_hero_upgrade`), `steps/movement.py` (`ResolveDisplacementStep`,
//! `PlaceUnitStep`), `engine/map_logic.py`, `domain/models/unit.py` (`Hero.retrieve_cards`).

use crate::data::{CardState, Color, Stat, Tier};
use crate::domain::board::{Hex, MinionType, SpawnKind, Team, TileId, ZoneId};
use crate::domain::rules_version;
use crate::domain::state::{CardId, EntityId, EntityKind, Game, Phase, State};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::engine::active::{self, DurationType, EffectType};
use crate::engine::combat::Victory;
use crate::engine::context::{Key, Val};
use crate::engine::steps::Step;
use crate::engine::steps::movement::MoveUnit;
use crate::engine::{Base, Choice, Frame, Player, ReqKind, Request, Sel, StepResult, UnitRef};
use crate::not_ported;

/// `EndPhaseStep`: expires the round's effects and queues the battle, push and cleanup.
pub fn end_phase(st: &mut State) -> StepResult {
    let mut steps = active::finishing_frames(active::expire_effects(st, DurationType::ThisRound));
    steps.extend([
        Step::MinionBattle.into(),
        Step::CheckLanePush.into(),
        Step::EndPhaseCleanup.into(),
    ]);
    StepResult::then(steps)
}

fn is_minion(st: &State, e: EntityId) -> Option<(Team, MinionType)> {
    match st.entities[e as usize].kind {
        EntityKind::Minion { team, kind, .. } => Some((team, kind)),
        _ => None,
    }
}

/// The units on the zone's tiles (`state.unit_locations` filtered by the zone), in the order of
/// Python's dictionary.
fn units_in_zone(game: &Game, st: &State, zone: ZoneId) -> Vec<EntityId> {
    let mut units = st.board_order();
    units.retain(|e| st.pos[*e as usize].is_some_and(|t| game.board.tile(t).zone == Some(zone)));
    units
}

/// `MinionBattleStep`: in each lane, the team with fewer minions in the battle zone loses the
/// difference.
pub fn minion_battle(game: &Game, st: &mut State) -> StepResult {
    let mut steps = Vec::new();
    for lane in 0..st.battle_zones.len() {
        let zone = st.battle_zones[lane];
        let mut count = [0i32; 2];
        for e in units_in_zone(game, st, zone) {
            if let Some((team, _)) = is_minion(st, e) {
                count[team.index()] += 1;
            }
        }
        // `_one_man_army_bonus`: a hero with the One Man Army ultimate counts as a minion.
        for h in 0..st.heroes.len() as u8 {
            let Some(u) = game.heroes[h as usize].ultimate else {
                continue;
            };
            if st.heroes[h as usize].level < 8 || game.cards[u as usize].effect_id != "one_man_army"
            {
                continue;
            }
            if st
                .hero_pos(h)
                .is_some_and(|t| game.board.tile(t).zone == Some(zone))
            {
                count[game.heroes[h as usize].team.index()] += 1;
            }
        }
        let excluded = battle_exclusion_reductions(game, st, zone);
        count[0] -= excluded[0];
        count[1] -= excluded[1];
        let diff = (count[0] - count[1]).unsigned_abs();
        if diff == 0 {
            continue;
        }
        let loser = if count[0] < count[1] {
            Team::Red
        } else {
            Team::Blue
        };
        steps.push(
            Step::ChooseMinionRemoval {
                losing_team: loser,
                remaining_to_remove: diff as u8,
                zone,
            }
            .into(),
        );
    }
    StepResult::then(steps)
}

/// `_battle_exclusion_reductions`: how many minions of each team do not count in the battle, per
/// MINION_BATTLE_EXCLUSION (Wuk's Claim and Assert Dominance). Per origin hero: up to the sum
/// of the caps of his effects, among the enemy minions next to him inside the zone (immune ones
/// too); the same minion does not leave twice.
fn battle_exclusion_reductions(game: &Game, st: &State, zone: ZoneId) -> [i32; 2] {
    let mut reductions = [0; 2];
    // The caps summed per origin, in the order the effects appear.
    let mut caps: Vec<(EntityId, i32)> = Vec::new();
    for e in &st.active_effects {
        if e.effect_type != EffectType::MinionBattleExclusion || !e.is_active {
            continue;
        }
        let cap = e.max_value.map_or(0, i32::from);
        match caps.iter_mut().find(|c| c.0 == e.source) {
            Some(c) => c.1 += cap,
            None => caps.push((e.source, cap)),
        }
    }
    if caps.is_empty() {
        return reductions;
    }
    let mut excluded: Vec<EntityId> = Vec::new();
    for (origin, cap) in caps {
        let (Some(team), Some(loc)) = (st.team_of(game, origin), st.tile_of(origin)) else {
            continue;
        };
        let enemy = team.other();
        let adjacent: Vec<EntityId> = crate::engine::topology::neighbor_slots(game, st, loc)
            .iter()
            .flatten()
            .filter(|n| game.board.tile(**n).zone == Some(zone))
            .filter_map(|n| st.occupant[*n as usize])
            .filter(|o| is_minion(st, *o).is_some_and(|(t, _)| t == enemy))
            .filter(|o| !excluded.contains(o))
            .collect();
        let take = (cap.max(0) as usize).min(adjacent.len());
        excluded.extend(&adjacent[..take]);
        reductions[enemy.index()] += take as i32;
    }
    reductions
}

/// `ChooseMinionRemovalStep`: the losing team chooses which minion leaves; heavy only when no
/// other remains.
pub fn choose_minion_removal(
    losing_team: Team,
    remaining: u8,
    zone: ZoneId,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    if remaining == 0 {
        return StepResult::done();
    }
    let minions: Vec<(EntityId, MinionType)> = units_in_zone(game, st, zone)
        .into_iter()
        .filter_map(|e| {
            is_minion(st, e)
                .filter(|(t, _)| *t == losing_team)
                .map(|(_, k)| (e, k))
        })
        .collect();
    if minions.is_empty() {
        return StepResult::done();
    }
    let non_heavy: Vec<EntityId> = minions
        .iter()
        .filter(|m| m.1 != MinionType::Heavy)
        .map(|m| m.0)
        .collect();
    let valid = if non_heavy.is_empty() {
        minions.iter().map(|m| m.0).collect()
    } else {
        non_heavy
    };
    if valid.len() == 1 || remaining as usize >= valid.len() {
        let forced = &valid[..(remaining as usize).min(valid.len())];
        let mut steps: Vec<Frame> = forced
            .iter()
            .map(|m| {
                Step::RemoveUnit {
                    unit: UnitRef::Id(*m),
                }
                .into()
            })
            .collect();
        let left = remaining - forced.len() as u8;
        if left > 0 {
            steps.push(
                Step::ChooseMinionRemoval {
                    losing_team,
                    remaining_to_remove: left,
                    zone,
                }
                .into(),
            );
        }
        return StepResult::then(steps);
    }
    if let Some(sel) = base.pending.take()
        && let Sel::Entity(e) = sel
        && valid.contains(&e)
    {
        return StepResult::then(vec![
            Step::RemoveUnit {
                unit: UnitRef::Id(e),
            }
            .into(),
            Step::ChooseMinionRemoval {
                losing_team,
                remaining_to_remove: remaining - 1,
                zone,
            }
            .into(),
        ]);
    }
    st.ask(Request::new(
        ReqKind::SelectUnit,
        Player::Team(losing_team),
        Prompt::with(
            "Team {}, choose a minion to remove ({} remaining).",
            &[V::Team(losing_team), V::Int(remaining as i32)],
        ),
        valid.into_iter().map(Sel::Entity).collect(),
    ))
}

/// `CheckLanePushStep`: the lane whose battle zone was left without minions of a team pushes.
pub fn check_lane_push(game: &Game, st: &mut State) -> StepResult {
    let mut triggered = Vec::new();
    for lane in 0..st.battle_zones.len() {
        if let Some(loser) = lane_push_loser(game, st, st.battle_zones[lane]) {
            triggered.push((lane as u8, loser));
        }
    }
    if triggered.is_empty() {
        return StepResult::done();
    }
    if game.board.lanes.len() > 1 {
        return resolve_multi_lane(game, st, &triggered);
    }
    StepResult::then(
        triggered
            .into_iter()
            .map(|(lane, losing_team)| {
                Step::LanePush {
                    lane,
                    losing_team,
                    target_zone: None,
                    skip_wave_counter: false,
                }
                .into()
            })
            .collect(),
    )
}

/// `get_push_target_zone_id`: (next zone, reached the throne). The lane goes from the red
/// base to the blue.
fn push_target_zone(
    game: &Game,
    st: &State,
    losing_team: Team,
    lane: u8,
) -> (Option<ZoneId>, bool) {
    let zones = &game.board.lanes[lane as usize].zones;
    let Some(idx) = zones
        .iter()
        .position(|z| *z == st.battle_zones[lane as usize])
    else {
        return (None, false);
    };
    let idx = idx as i32;
    let new_idx = if losing_team == Team::Red {
        idx - 1
    } else {
        idx + 1
    };
    if (losing_team == Team::Red && new_idx <= 0)
        || (losing_team == Team::Blue && new_idx >= zones.len() as i32 - 1)
    {
        return (None, true);
    }
    (Some(zones[new_idx as usize]), false)
}

/// `LanePushStep` (one lane): removes a wave, moves the battle zone, sweeps the minions of the
/// old zone and spawns those of the new one.
pub fn lane_push(
    lane: u8,
    losing_team: Team,
    target_zone: Option<ZoneId>,
    skip_wave_counter: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let game_over = |condition: Victory| {
        StepResult::then(vec![
            Step::TriggerGameOver {
                winner: crate::engine::combat::Winner::Team(losing_team.other()),
                condition,
            }
            .into(),
        ])
    };
    if !skip_wave_counter {
        let remaining = st.waves[lane as usize] as i32 - 1;
        std::sync::Arc::make_mut(&mut st.waves)[lane as usize] = remaining.max(0) as u8;
        if remaining <= 0 {
            return game_over(Victory::LastPush);
        }
    }
    let next = match target_zone {
        Some(z) => z,
        None => match push_target_zone(game, st, losing_team, lane) {
            (_, true) => return game_over(Victory::LanePush),
            (None, false) => return StepResult::done(),
            (Some(z), false) => z,
        },
    };
    wipe_minions_in_zone(game, st, st.battle_zones[lane as usize]);
    std::sync::Arc::make_mut(&mut st.battle_zones)[lane as usize] = next;
    let displacements = respawn_minions_at_spawn_points(game, st, lane, next);
    if displacements.is_empty() {
        return StepResult::done();
    }
    StepResult::then(vec![Step::ResolveDisplacement { displacements }.into()])
}

/// `_wipe_minions_in_zone`.
fn wipe_minions_in_zone(game: &Game, st: &mut State, zone: ZoneId) {
    for e in units_in_zone(game, st, zone) {
        if is_minion(st, e).is_some() {
            st.remove(e);
        }
    }
}

/// `_respawn_minions_at_spawn_points`: minions off the board of that lane spawn on the
/// zone's spawn points; a spawn point occupied by a unit becomes a pending displacement.
fn respawn_minions_at_spawn_points(
    game: &Game,
    st: &mut State,
    lane: u8,
    zone: ZoneId,
) -> Vec<(EntityId, Hex)> {
    let next_candidate =
        |st: &State, team: Team, kind: MinionType, reserved: &[EntityId]| -> Option<EntityId> {
            st.minions[team.index()].iter().copied().find(|m| {
                let EntityKind::Minion {
                    kind: k, lane: l, ..
                } = st.entities[*m as usize].kind
                else {
                    unreachable!()
                };
                k == kind && l == lane && st.pos[*m as usize].is_none() && !reserved.contains(m)
            })
        };
    let mut blocked = Vec::new();
    for &spi in &game.board.zones[zone as usize].spawn_points {
        let sp = game.board.spawn_points[spi as usize];
        let SpawnKind::Minion(kind) = sp.kind else {
            continue;
        };
        let tile = game
            .board
            .tile_at(sp.hex)
            .expect("spawn point outside the board");
        match st.occupant[tile as usize] {
            None => {
                if let Some(c) = next_candidate(st, sp.team, kind, &[]) {
                    st.place(c, tile);
                }
            }
            // A token on the spawn point leaves so the minion can spawn (no event, as in Python).
            Some(o) if matches!(st.entities[o as usize].kind, EntityKind::Token(_)) => {
                if let Some(c) = next_candidate(st, sp.team, kind, &[]) {
                    crate::engine::steps::markers::remove_token_from_board(st, o);
                    st.place(c, tile);
                }
            }
            Some(_) => blocked.push((sp.team, kind, sp.hex)),
        }
    }
    let mut reserved = Vec::new();
    let mut pending = Vec::new();
    for (team, kind, hex) in blocked {
        let Some(c) = next_candidate(st, team, kind, &reserved) else {
            continue;
        };
        reserved.push(c);
        pending.push((c, hex));
    }
    pending
}

/// `find_nearest_empty_hexes`: the nearest empty tiles, within the zone, in the order of the
/// breadth-first search. With `respect_obstacles`, the search only crosses free tiles (or mines), as in
/// movement (`get_traversable_neighbors`).
pub fn find_nearest_empty_hexes(
    game: &Game,
    st: &State,
    start: Hex,
    zone: ZoneId,
    respect_obstacles: bool,
    actor: Option<EntityId>,
    allowed: &dyn Fn(TileId) -> bool,
) -> Vec<Hex> {
    let start_hex = start;
    let Some(start) = game.board.tile_at(start) else {
        return Vec::new();
    };
    // The units of the topology query: whoever moves (`unit_ids=[actor_id]`).
    let ids = actor.as_slice();
    let mut visited = vec![false; game.board.tiles.len()];
    visited[start as usize] = true;
    let mut queue = std::collections::VecDeque::from([(start, 0)]);
    let mut candidates = Vec::new();
    let mut found: Option<i32> = None;
    while let Some((cur, dist)) = queue.pop_front() {
        if found.is_some_and(|f| dist > f) {
            break;
        }
        let tile = game.board.tile(cur);
        if dist > 0
            && tile.zone == Some(zone)
            && !tile.terrain
            && st.occupant[cur as usize].is_none()
            && allowed(cur)
        {
            candidates.push(tile.hex);
            found = Some(dist);
        }
        if found.is_none() {
            for nb in crate::engine::topology::neighbor_slots_for(game, st, cur, ids)
                .iter()
                .flatten()
                .copied()
            {
                // `get_traversable_neighbors(movement_origin=start)`: every tile of the path must
                // be visible from the start tile, not only from the previous one.
                if respect_obstacles
                    && !crate::engine::topology::are_connected(
                        game,
                        st,
                        start_hex,
                        game.board.tile(nb).hex,
                        ids,
                    )
                {
                    continue;
                }
                if respect_obstacles
                    && crate::engine::rules::is_obstacle_for_actor(game, st, nb, actor)
                    && !crate::engine::rules::is_passable_token(st, nb)
                {
                    continue;
                }
                if !visited[nb as usize] {
                    visited[nb as usize] = true;
                    queue.push_back((nb, dist + 1));
                }
            }
        }
    }
    candidates
}

/// `ResolveDisplacementStep`: places the minions that could not spawn on the nearest empty tile
/// to the lane's battle zone; the team favored by the coin resolves first.
pub fn resolve_displacement(
    displacements: &[(EntityId, Hex)],
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    if displacements.is_empty() {
        return StepResult::done();
    }
    let group = |t: Team| -> Vec<(EntityId, Hex)> {
        displacements
            .iter()
            .copied()
            .filter(|(u, _)| st.team_of(game, *u) == Some(t))
            .collect()
    };
    let (first, second) = (group(st.tie_breaker), group(st.tie_breaker.other()));
    let active_is_first = !first.is_empty();
    let active = if active_is_first {
        first
    } else {
        second.clone()
    };
    if active.is_empty() {
        return StepResult::done();
    }
    let rest = |except: usize| -> Vec<(EntityId, Hex)> {
        let mut r: Vec<_> = active
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != except)
            .map(|(_, u)| *u)
            .collect();
        if active_is_first {
            r.extend(second.iter().copied());
        }
        r
    };
    if active.len() > 1 {
        if let Some(sel) = base.pending {
            let chosen = match sel {
                Sel::Hex(h) => active.iter().position(|(_, o)| *o == h),
                Sel::Entity(e) => active.iter().position(|(u, _)| *u == e),
                _ => None,
            };
            if let Some(i) = chosen {
                return StepResult::then(vec![
                    Step::ResolveDisplacement {
                        displacements: vec![active[i]],
                    }
                    .into(),
                    Step::ResolveDisplacement {
                        displacements: rest(i),
                    }
                    .into(),
                ]);
            }
        }
        let team = st.team_of(game, active[0].0).unwrap_or(Team::Red);
        // One minion per blocked spawn point: the origin tile identifies the minion.
        let mut origins: Vec<(i8, i8)> = active.iter().map(|(_, o)| (o.q, o.r)).collect();
        origins.sort();
        origins.dedup();
        if origins.len() == active.len() {
            return st.ask(Request::new(
                ReqKind::SelectHex,
                Player::Team(team),
                Prompt::with(
                    "Team {}, choose which blocked spawn point to resolve first.",
                    &[V::Team(team)],
                ),
                active.iter().map(|(_, o)| Sel::Hex(*o)).collect(),
            ));
        }
        return st.ask(Request::new(
            ReqKind::SelectUnit,
            Player::Team(team),
            Prompt::with(
                "Team {}, choose which displaced unit to place first.",
                &[V::Team(team)],
            ),
            active.iter().map(|(u, _)| Sel::Entity(*u)).collect(),
        ));
    }
    let (uid, origin) = active[0];
    let remaining = rest(0);
    let EntityKind::Minion { lane, .. } = st.entities[uid as usize].kind else {
        not_ported!("ResolveDisplacementStep of a non-minion")
    };
    let zone = st.battle_zones[lane as usize];
    let candidates = find_nearest_empty_hexes(game, st, origin, zone, false, None, &|_| true);
    if candidates.is_empty() {
        return StepResult::then(vec![
            Step::ResolveDisplacement {
                displacements: remaining,
            }
            .into(),
        ]);
    }
    let place = |h: Hex| -> Frame {
        Frame {
            base: Base::default(),
            step: Step::PlaceUnit {
                unit: UnitRef::Id(uid),
                destination_key: Key::TargetHex,
                target_hex: Some(h),
            },
        }
    };
    if let Some(sel) = base.pending.take()
        && let Sel::Hex(h) = sel
        && candidates.contains(&h)
    {
        return StepResult::then(vec![
            place(h),
            Step::ResolveDisplacement {
                displacements: remaining,
            }
            .into(),
        ]);
    }
    if candidates.len() == 1 {
        return StepResult::then(vec![
            place(candidates[0]),
            Step::ResolveDisplacement {
                displacements: remaining,
            }
            .into(),
        ]);
    }
    let team = st.team_of(game, uid).unwrap_or(Team::Red);
    st.ask(
        Request::new(
            ReqKind::SelectHex,
            Player::Team(team),
            Prompt::with(
                "Team {}, choose displacement for {}.",
                &[V::Team(team), V::UnitName(uid)],
            ),
            candidates.into_iter().map(Sel::Hex).collect(),
        )
        .live(st, |r| r.context("context_unit_id", V::Unit(uid))),
    )
}

/// `PlaceUnitStep`: places the unit directly on the tile (no path).
pub fn place_unit(
    unit: UnitRef,
    destination_key: Key,
    target_hex: Option<Hex>,
    base: &Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(target) = unit.resolve(st) else {
        return StepResult::done();
    };
    let dest = match target_hex {
        Some(h) => h,
        None => match st.ctx.get(destination_key) {
            Some(Val::Hex(h)) => *h,
            _ => return StepResult::done(),
        },
    };
    let tile = game.board.tile_at(dest);
    if tile.is_some_and(|t| st.occupant[t as usize].is_some_and(|o| o != target)) {
        return StepResult::done();
    }
    // `can_be_placed`: tile on the board and empty; off the board, it always can; otherwise only
    // the displacement prevention (active effect) stops it.
    let allowed = match tile {
        None => false,
        Some(t) if st.occupant[t as usize].is_some() => false,
        Some(_) if st.pos[target as usize].is_none() => true,
        // With no actor (the end-of-round displacement), whoever acts is the unit itself:
        // `actor_id = state.current_actor_id or target_unit_id`.
        Some(_) => crate::engine::rules::can_be_displaced(
            game,
            st,
            target,
            st.current_actor.unwrap_or(target),
            active::DisplacementType::Place,
        ),
    };
    if !allowed {
        return StepResult::abort_if(!base.optional);
    }
    let from = st.pos[target as usize].map(|t| game.board.tile(t).hex);
    st.place(target, tile.unwrap());
    // A placed token comes out as TOKEN_MOVED, so the frontend animates it correctly.
    let is_token = matches!(st.entities[target as usize].kind, EntityKind::Token(_));
    let actor = st.current_actor;
    st.emit(|| {
        let event = if is_token {
            GameEvent::new(EventType::TokenMoved)
                .actor(actor)
                .target(target)
        } else {
            GameEvent::new(EventType::UnitPlaced).actor(target)
        };
        event.from(from).to(dest)
    });
    StepResult::done()
}

/// `Hero.retrieve_cards`: played, discarded and the turn's cards go back to hand.
fn retrieve_cards(st: &mut State, h: u8) {
    let expiring: Vec<CardId> = st.heroes[h as usize]
        .played
        .iter()
        .flatten()
        .chain(&st.heroes[h as usize].current)
        .copied()
        .collect();
    for c in expiring {
        active::expire_by_card(st, c);
    }
    let hero = &st.heroes[h as usize];
    let mut back: Vec<CardId> = hero.played.iter().flatten().copied().collect();
    back.extend(hero.discard.iter().copied());
    back.extend(hero.current);
    for c in back {
        st.cards[c as usize].facedown = false;
        st.cards[c as usize].played_this_round = false;
        st.return_card_to_hand(h, c);
    }
    st.heroes[h as usize].played.clear();
    st.heroes[h as usize].resolved_turn_count = 0;
}

/// `EndPhaseCleanupStep`: cards return, tokens leave, level up; with upgrades to do,
/// opens the upgrade phase, otherwise starts the next round.
pub fn end_phase_cleanup(game: &Game, st: &mut State) -> StepResult {
    // What was born in the battle ends without the closing steps (as in Python).
    active::expire_effects(st, DurationType::ThisRound);
    st.markers = [None; 3];
    active::cleanup_stale_effects(st);
    for h in 0..st.heroes.len() as u8 {
        retrieve_cards(st, h);
    }
    clear_tokens(game, st);
    level_up(game, st);
    if !st.pending_upgrades.is_empty() {
        return StepResult::then(vec![Step::ResolveUpgrades.into()]);
    }
    st.round += 1;
    st.turn = 1;
    st.last_turn_positions = st.pos.clone();
    st.phase = Phase::Planning;
    StepResult::done()
}

/// `_clear_tokens`: the tokens that do not persist leave the board, in `token_pool` order.
fn clear_tokens(game: &Game, st: &mut State) {
    for ti in 0..st.token_pool.len() {
        if crate::domain::state::TOKEN_SUPPLY[ti]
            .0
            .persists_end_of_round()
        {
            continue;
        }
        for i in 0..st.token_pool[ti].len() {
            let token = st.token_pool[ti][i];
            let Some((from, removed)) =
                crate::engine::steps::markers::remove_token_from_board(st, token)
            else {
                continue;
            };
            st.emit(|| {
                GameEvent::new(EventType::TokenRemoved)
                    .target(token)
                    .from(game.board.tile(from).hex)
                    .meta("effects_removed", removed)
            });
        }
    }
}

/// `_level_up`: gold buys levels (mandatory); whoever does not level up gains 1 coin.
fn level_up(game: &Game, st: &mut State) {
    const COSTS: [u16; 9] = [0, 0, 1, 2, 3, 4, 5, 6, 7];
    let mut any = false;
    for h in 0..st.heroes.len() as u8 {
        let mut upgrades = 0;
        let mut unlocked = false;
        while st.heroes[h as usize].level < 8 {
            let next = st.heroes[h as usize].level + 1;
            let cost = COSTS[next as usize];
            if st.heroes[h as usize].gold < cost {
                break;
            }
            st.heroes[h as usize].gold -= cost;
            st.heroes[h as usize].level = next;
            any = true;
            if next == 8 {
                unlocked = true;
                if let Some(u) = game.heroes[h as usize].ultimate
                    && game.effect(u).is_some_and(|e| e.on_ultimate_unlocked)
                {
                    crate::effects::on_ultimate_unlocked(game, st, h, u);
                }
            } else {
                upgrades += 1;
            }
        }
        if upgrades > 0 {
            st.pending_upgrades.push((h, upgrades));
            // `upgrade_reveal_snapshot[hero.id] = dict(hero.items)`
            let items = st.heroes[h as usize].items.clone();
            st.upgrade_reveal
                .get_or_insert_with(Default::default)
                .0
                .push((h, items));
        } else if !unlocked {
            let gold = &mut st.heroes[h as usize].gold;
            *gold = gold.saturating_add(1);
        }
    }
    if any {
        st.phase = Phase::LevelUp;
    }
}

fn tier_value(t: Tier) -> u8 {
    match t {
        Tier::I => 1,
        Tier::Ii => 2,
        Tier::Iii => 3,
        _ => 99,
    }
}

/// `ResolveUpgradesStep._get_upgrade_options`: the pairs of the next level, by color of the
/// lowest-level cards in hand.
pub fn upgrade_options(game: &Game, st: &State, h: u8) -> Vec<[CardId; 2]> {
    let hand: Vec<CardId> = st.heroes[h as usize]
        .hand
        .iter()
        .copied()
        .filter(|c| {
            matches!(
                game.cards[*c as usize].color,
                Some(Color::Red | Color::Blue | Color::Green)
            )
        })
        .collect();
    let Some(min_tier) = hand
        .iter()
        .map(|c| tier_value(game.cards[*c as usize].tier))
        .min()
    else {
        return Vec::new();
    };
    let target = match min_tier {
        1 => Tier::Ii,
        2 => Tier::Iii,
        _ => return Vec::new(),
    };
    let mut options = Vec::new();
    for c in hand
        .iter()
        .filter(|c| tier_value(game.cards[**c as usize].tier) == min_tier)
    {
        let color = game.cards[*c as usize].color;
        let pair: Vec<CardId> = game.heroes[h as usize]
            .deck
            .clone()
            .filter(|d| {
                game.cards[*d as usize].color == color
                    && game.cards[*d as usize].tier == target
                    && st.cards[*d as usize].state == CardState::Deck
            })
            .collect();
        if pair.len() == 2 {
            options.push([pair[0], pair[1]]);
        }
    }
    options
}

/// `apply_hero_upgrade`: the chosen card replaces the one of the same color; the pair becomes an item.
fn apply_hero_upgrade(game: &Game, st: &mut State, h: u8, chosen: CardId) {
    let def = &game.cards[chosen as usize];
    let ultimate = def.tier == Tier::Iv;
    let hero = &st.heroes[h as usize];
    let prev = if ultimate {
        None
    } else {
        hero.hand
            .iter()
            .copied()
            .find(|c| game.cards[*c as usize].color == def.color)
    };
    let pair = if ultimate {
        None
    } else {
        game.heroes[h as usize].deck.clone().find(|c| {
            *c != chosen
                && game.cards[*c as usize].color == def.color
                && game.cards[*c as usize].tier == def.tier
        })
    };
    if let Some(p) = prev {
        st.heroes[h as usize].hand.retain(|c| *c != p);
        st.cards[p as usize].set_state(CardState::Retired);
    }
    st.cards[chosen as usize].set_state(CardState::Hand);
    st.cards[chosen as usize].facedown = false;
    st.heroes[h as usize].hand.push(chosen);
    if let Some(p) = pair {
        if let Some(stat) = game.cards[p as usize].item {
            add_item(st, h, stat);
        }
        st.cards[p as usize].set_state(CardState::Item);
    }
    if let Some(i) = st.pending_upgrades.iter().position(|(x, _)| *x == h) {
        st.pending_upgrades[i].1 -= 1;
        if st.pending_upgrades[i].1 == 0 {
            st.pending_upgrades.remove(i);
        }
    }
}

/// `hero.items[stat] = hero.items.get(stat, 0) + 1` (the dictionary keeps the order).
fn add_item(st: &mut State, h: u8, stat: Stat) {
    let items = &mut st.heroes[h as usize].items;
    match items.iter_mut().find(|(s, _)| *s == stat) {
        Some(slot) => slot.1 += 1,
        None => items.push((stat, 1)),
    }
}

/// `ResolveUpgradesStep`: simultaneous request; each answer applies one hero's upgrade,
/// until none remain. The options are the cards of all the offered pairs.
pub fn resolve_upgrades(base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    if let Some(Sel::Card(c)) = base.pending.take()
        && let Some(h) = game.card_owner(c)
    {
        let legal = st.pending_upgrades.iter().any(|(x, _)| *x == h)
            && upgrade_options(game, st, h)
                .iter()
                .flatten()
                .any(|x| *x == c);
        if legal {
            apply_hero_upgrade(game, st, h, c);
        }
    }
    if st.pending_upgrades.is_empty() {
        st.upgrade_reveal = None;
        return StepResult::then(vec![Step::RoundReset.into()]);
    }
    let options: Vec<Sel> = st
        .pending_upgrades
        .iter()
        .flat_map(|(h, _)| upgrade_options(game, st, *h))
        .flatten()
        .map(Sel::Card)
        .collect();
    // With no options (every pending hero with only level III cards, which only an override creates) Python
    // asks anyway, and the answer, whatever it is, makes it ask again.
    st.ask(Request::new(
        ReqKind::UpgradePhase,
        Player::Simultaneous,
        "Mandatory Upgrade Phase",
        options,
    ))
}

/// `RoundResetStep`.
pub fn round_reset(st: &mut State) -> StepResult {
    st.round += 1;
    st.turn = 1;
    st.last_turn_positions = st.pos.clone();
    st.phase = Phase::Planning;
    st.heroes_defeated_this_round.clear();
    StepResult::done()
}

/// `_token_on_hex`: the token that occupies the tile (no terrain).
fn token_on(game: &Game, st: &State, t: TileId) -> Option<EntityId> {
    if game.board.tile(t).terrain {
        return None;
    }
    st.occupant[t as usize]
        .filter(|o| matches!(st.entities[*o as usize].kind, EntityKind::Token(_)))
}

/// `RespawnHeroStep`: the defeated hero chooses to respawn (and where) or pass. From version 11 on a
/// token on the spawn point blocks it (only minions clear a token); before, the hero respawned onto it.
pub fn respawn_hero(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    if st.has_board_presence(game, hero) {
        return StepResult::done();
    }
    if base.pending == Some(Sel::Choice(Choice::Pass)) {
        st.ctx.set(Key::SkippedRespawn, Val::Bool(true));
        return StepResult::done();
    }
    let team = game.heroes[hero as usize].team;
    let entity = st.hero_entity(hero);
    let mut valid: Vec<Hex> = Vec::new();
    let mut team_spawns: Vec<Hex> = Vec::new();
    for sp in &game.board.spawn_points {
        if sp.kind == SpawnKind::Hero && sp.team == team {
            team_spawns.push(sp.hex);
            let t = game
                .board
                .tile_at(sp.hex)
                .expect("spawn point outside the board");
            let mut blocked =
                crate::engine::rules::is_obstacle_for_actor(game, st, t, Some(entity));
            // Before `TOKENS_BLOCK_HERO_RESPAWN` a token never blocked a respawn space: the hero
            // respawned onto it and cleared the token.
            if blocked
                && !game.rules_since(rules_version::TOKENS_BLOCK_HERO_RESPAWN)
                && token_on(game, st, t).is_some()
            {
                blocked = false;
            }
            if !blocked {
                valid.push(sp.hex);
            }
        }
    }
    if valid.is_empty() {
        for h in &team_spawns {
            if let Some(zone) = game.board.tile(game.board.tile_at(*h).unwrap()).zone {
                let found = find_nearest_empty_hexes(game, st, *h, zone, false, None, &|_| true);
                if !found.is_empty() {
                    valid.extend(found);
                    break;
                }
            }
        }
    }
    if valid.is_empty() {
        return StepResult::done();
    }
    let hex_request = |st: &mut State, valid: Vec<Hex>| {
        st.ask(Request::new(
            ReqKind::ChooseRespawnHex,
            Player::Hero(hero),
            Prompt::with("Select spawn location for {}", &[V::UnitName(entity)]),
            valid.into_iter().map(Sel::Hex).collect(),
        ))
    };
    match base.pending {
        Some(Sel::Hex(h)) => {
            if !valid.contains(&h) {
                return hex_request(st, valid);
            }
            let t = game.board.tile_at(h).unwrap();
            if let Some(token) = token_on(game, st, t)
                && let Some((from, _)) =
                    crate::engine::steps::markers::remove_token_from_board(st, token)
            {
                st.emit(|| {
                    GameEvent::new(EventType::TokenRemoved)
                        .actor(entity)
                        .target(token)
                        .from(game.board.tile(from).hex)
                        .meta("reason", "respawn")
                });
            }
            // The multi-piece hero spawns through the first piece in the supply.
            let body = st.supply_piece(game, hero).unwrap_or(entity);
            st.place(body, t);
            StepResult::done()
        }
        Some(Sel::Choice(Choice::Respawn)) => hex_request(st, valid),
        _ => st.ask(
            Request::new(
                ReqKind::ChooseRespawn,
                Player::Hero(hero),
                Prompt::with(
                    "{} is defeated. Respawn at an empty spawn point?",
                    &[V::UnitName(entity)],
                ),
                vec![Sel::Choice(Choice::Respawn), Sel::Choice(Choice::Pass)],
            )
            .live(st, |r| {
                let valid: Vec<V> = valid.into_iter().map(V::Hex).collect();
                r.context("valid_hexes", valid)
            }),
        ),
    }
}

/// `RespawnMinionAtHexStep` (`steps/combat.py`): a minion spawns on a tile chosen among those
/// that pass the filters.
///
/// Two modes. With `unit_key` (old mode) the minion was already chosen before and the step only
/// asks for the tile. With `lane_bound` (Dodger's Necromancy and Necromastery) the tile comes first and
/// the minion comes out of the supply of its lane, one per type and only of the types the zone can still hold;
/// with more than one possible type the step asks which (`Key::LaneRespawnHex` stores the tile
/// meanwhile). Tiles outside any lane (Tide of Darkness) use the whole supply.
#[derive(Clone, Debug)]
pub struct RespawnMinionAtHex {
    pub team: Team,
    pub unit_key: Option<Key>,
    pub lane_bound: bool,
    pub hex_filters: Vec<crate::engine::filters::Filter>,
}

impl RespawnMinionAtHex {
    /// `RespawnMinionAtHexStep(team=..., lane_bound=True, hex_filters=[...])`.
    pub fn lane_bound(team: Team, hex_filters: Vec<crate::engine::filters::Filter>) -> Self {
        RespawnMinionAtHex {
            team,
            unit_key: None,
            lane_bound: true,
            hex_filters,
        }
    }

    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        if self.lane_bound {
            self.resolve_lane_bound(base, game, st)
        } else {
            self.resolve_legacy(base, game, st)
        }
    }

    /// `_hex_passes_filters` and the list of offered tiles: a free tile that passes all the
    /// filters, in the order of Python's `board.tiles`.
    fn offered_hexes(&self, game: &Game, st: &State) -> Vec<TileId> {
        let bound: Vec<_> = self.hex_filters.iter().map(|f| f.bind(game, st)).collect();
        game.board
            .py_order
            .iter()
            .copied()
            .filter(|&t| {
                st.occupant[t as usize].is_none()
                    && bound
                        .iter()
                        .all(|b| b.check(game, st, crate::engine::filters::Cand::Tile(t)))
            })
            .collect()
    }

    /// `_hex_passes_filters` of a tile the player sent: on the board, free and within the
    /// filters.
    fn passes_filters(&self, game: &Game, st: &State, hex: Hex) -> Option<TileId> {
        let t = game.board.tile_at(hex)?;
        let bound: Vec<_> = self.hex_filters.iter().map(|f| f.bind(game, st)).collect();
        (st.occupant[t as usize].is_none()
            && bound
                .iter()
                .all(|b| b.check(game, st, crate::engine::filters::Cand::Tile(t))))
        .then_some(t)
    }

    /// `_zone_type_headroom`: per minion type, the team's spawn points in the zone minus its
    /// minions already there. `None` outside a zone (no cap).
    fn zone_headroom(&self, game: &Game, st: &State, zone: Option<ZoneId>) -> Option<[i32; 3]> {
        let zone = zone?;
        let mut room = [0i32; 3];
        for &spi in &game.board.zones[zone as usize].spawn_points {
            let sp = game.board.spawn_points[spi as usize];
            if let SpawnKind::Minion(kind) = sp.kind
                && sp.team == self.team
            {
                room[kind as usize] += 1;
            }
        }
        for &m in &st.minions[self.team.index()] {
            if let EntityKind::Minion { kind, .. } = st.entities[m as usize].kind
                && st.pos[m as usize].is_some_and(|p| game.board.tile(p).zone == Some(zone))
            {
                room[kind as usize] -= 1;
            }
        }
        Some(room)
    }

    /// `_limbo_minions_for_hex`: the minions in the supply that can spawn on the tile, one per type.
    fn limbo_minions(&self, game: &Game, st: &State, tile: TileId) -> Vec<EntityId> {
        let zone = game.board.tile(tile).zone;
        // `state.lane_of_zone`: the lane whose battle zone this is, otherwise the map's.
        let lane = zone.and_then(|z| {
            st.battle_zones
                .iter()
                .position(|&b| b == z)
                .or_else(|| game.board.lanes.iter().position(|l| l.zones.contains(&z)))
        });
        let room = self.zone_headroom(game, st, zone);
        let mut seen = [false; 3];
        let mut result = Vec::new();
        for &m in &st.minions[self.team.index()] {
            let EntityKind::Minion { kind, lane: l, .. } = st.entities[m as usize].kind else {
                continue;
            };
            if st.pos[m as usize].is_some()
                || lane.is_some_and(|lane| lane != l as usize)
                || seen[kind as usize]
                || room.is_some_and(|r| r[kind as usize] <= 0)
            {
                continue;
            }
            seen[kind as usize] = true;
            result.push(m);
        }
        result
    }

    /// `_place_minion`: an occupied tile only ends the step; otherwise the minion enters (`UNIT_PLACED`).
    fn place(minion: EntityId, tile: TileId, game: &Game, st: &mut State) -> StepResult {
        if st.occupant[tile as usize].is_some() {
            return StepResult::done();
        }
        st.place(minion, tile);
        let to = game.board.tile(tile).hex;
        st.emit(|| GameEvent::new(EventType::UnitPlaced).actor(minion).to(to));
        StepResult::done()
    }

    /// Who answers: whoever acts (Python's `current_actor_id`; the step belongs to a hero card).
    fn player(st: &State) -> Player {
        match st.actor_hero() {
            Some(h) => Player::Hero(h),
            None => not_ported!("RespawnMinionAtHexStep of a non-hero"),
        }
    }

    fn ask_minion(st: &mut State, candidates: Vec<EntityId>) -> StepResult {
        let player = Self::player(st);
        // `f"{m.type.value} Minion"`.
        let text = |m: EntityId| match st.entities[m as usize].kind {
            EntityKind::Minion {
                kind: MinionType::Melee,
                ..
            } => "MELEE Minion",
            EntityKind::Minion {
                kind: MinionType::Ranged,
                ..
            } => "RANGED Minion",
            _ => "HEAVY Minion",
        };
        let request = Request::new(
            ReqKind::SelectOption,
            player,
            "Choose a minion to respawn.",
            candidates.iter().copied().map(Sel::Entity).collect(),
        )
        .live(st, |r| {
            r.info(
                candidates
                    .iter()
                    .map(|&m| crate::engine::OptionInfo::new(text(m))),
            )
        });
        st.ask(request)
    }

    fn resolve_lane_bound(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let stored = match st.ctx.get(Key::LaneRespawnHex) {
            Some(Val::Hex(h)) => Some(*h),
            _ => None,
        };
        match (base.pending.take(), stored) {
            // Round 1: the tile. Only a tile that passes the filters counts; another asks again.
            (Some(Sel::Hex(hex)), None) => {
                if let Some(t) = self.passes_filters(game, st, hex) {
                    let candidates = self.limbo_minions(game, st, t);
                    match candidates[..] {
                        [] => return StepResult::done(),
                        [only] => return Self::place(only, t, game, st),
                        _ => {
                            st.ctx.set(Key::LaneRespawnHex, Val::Hex(hex));
                            return Self::ask_minion(st, candidates);
                        }
                    }
                }
            }
            // Round 2: the minion.
            (Some(Sel::Entity(chosen)), Some(hex)) => {
                st.ctx.remove(Key::LaneRespawnHex);
                let Some(t) = game.board.tile_at(hex) else {
                    return StepResult::done();
                };
                return match self.limbo_minions(game, st, t).contains(&chosen) {
                    true => Self::place(chosen, t, game, st),
                    false => StepResult::done(),
                };
            }
            _ => {}
        }
        // The tile already chosen and the minion not: redoing the step (undo, or a search that
        // reopens the request) asks for the minion again, not the tile.
        if let Some(hex) = stored {
            let candidates = game
                .board
                .tile_at(hex)
                .map(|t| self.limbo_minions(game, st, t))
                .unwrap_or_default();
            if candidates.len() > 1 {
                return Self::ask_minion(st, candidates);
            }
            st.ctx.remove(Key::LaneRespawnHex);
        }
        // Round 0: the free tiles that pass the filters and whose lane has a minion in the supply.
        let valid: Vec<Sel> = self
            .offered_hexes(game, st)
            .into_iter()
            .filter(|&t| !self.limbo_minions(game, st, t).is_empty())
            .map(|t| Sel::Hex(game.board.tile(t).hex))
            .collect();
        if valid.is_empty() {
            return StepResult::done();
        }
        let player = Self::player(st);
        st.ask(Request::new(
            ReqKind::SelectHex,
            player,
            "Select space to respawn a minion.",
            valid,
        ))
    }

    fn resolve_legacy(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let Some(minion) = self.unit_key.and_then(|k| st.ctx.entity(k)) else {
            return StepResult::done();
        };
        // The minion must be of the team and off the board.
        let in_limbo =
            st.minions[self.team.index()].contains(&minion) && st.pos[minion as usize].is_none();
        if !in_limbo {
            return StepResult::done();
        }
        if let Some(Sel::Hex(hex)) = base.pending.take()
            && let Some(t) = self.passes_filters(game, st, hex)
        {
            return Self::place(minion, t, game, st);
        }
        let valid: Vec<Sel> = self
            .offered_hexes(game, st)
            .into_iter()
            .map(|t| Sel::Hex(game.board.tile(t).hex))
            .collect();
        if valid.is_empty() {
            return StepResult::done();
        }
        let player = Self::player(st);
        st.ask(Request::new(
            ReqKind::SelectHex,
            player,
            Prompt::with("Select space to respawn {}.", &[V::UnitName(minion)]),
            valid,
        ))
    }
}

/// `ReturnMinionToZoneStep`: after each action, a minion outside its lane's battle zone
/// goes back along the shortest path of empty tiles (or, with no path, is placed on the nearest empty
/// tile). One minion at a time, those of the team favored by the coin first; on a tile tie, the
/// team chooses.
pub fn return_minion_to_zone(
    processed: &[EntityId],
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let lane_of = |st: &State, m: EntityId| match st.entities[m as usize].kind {
        EntityKind::Minion { lane, .. } => lane,
        _ => unreachable!(),
    };
    let mut outside: Vec<(EntityId, Team)> = Vec::new();
    for team in [Team::Red, Team::Blue] {
        for &m in &st.minions[team.index()] {
            let zone = st.battle_zones[lane_of(st, m) as usize];
            if !processed.contains(&m)
                && st.pos[m as usize].is_some_and(|p| game.board.tile(p).zone != Some(zone))
            {
                outside.push((m, team));
            }
        }
    }
    if outside.is_empty() {
        return StepResult::done();
    }
    let favored = st.tie_breaker;
    outside.sort_by_key(|(m, t)| (*t != favored, game.entity_py_id(&st.entities[*m as usize])));
    let (minion, team) = outside[0];
    let continuation: Vec<Frame> = if outside.len() > 1 {
        let mut p = processed.to_vec();
        p.push(minion);
        vec![Step::ReturnMinionToZone { processed: p }.into()]
    } else {
        Vec::new()
    };
    let Some(loc) = st.pos[minion as usize] else {
        return StepResult::then(continuation);
    };
    let home = st.battle_zones[lane_of(st, minion) as usize];
    let loc_hex = game.board.tile(loc).hex;
    // `can_walk_to` (`can_be_moved` and `can_move`) and `can_place_at` (`are_connected` and
    // `can_be_placed`). The search already requires an empty tile and stops with topology active.
    let actor = st.current_actor.unwrap_or(minion);
    let can_walk_to = |t: TileId| {
        crate::engine::rules::can_be_displaced(
            game,
            st,
            minion,
            actor,
            active::DisplacementType::Move,
        ) && crate::engine::rules::can_move(
            game,
            st,
            minion,
            game.board.tile(t).hex.distance(loc_hex) as i32,
            false,
        )
    };
    let mut candidates =
        find_nearest_empty_hexes(game, st, loc_hex, home, true, Some(minion), &can_walk_to);
    let fallback = candidates.is_empty();
    if fallback {
        let can_place_at = |t: TileId| {
            crate::engine::topology::are_connected(
                game,
                st,
                loc_hex,
                game.board.tile(t).hex,
                &[minion],
            ) && crate::engine::rules::can_be_displaced(
                game,
                st,
                minion,
                actor,
                active::DisplacementType::Place,
            )
        };
        candidates =
            find_nearest_empty_hexes(game, st, loc_hex, home, false, Some(minion), &can_place_at);
    }
    if candidates.is_empty() {
        return StepResult::then(continuation);
    }
    let return_step = |st: &State, target: Hex| -> Frame {
        let optional = Base {
            optional: true,
            ..Default::default()
        };
        if fallback {
            return Frame {
                base: optional,
                step: Step::PlaceUnit {
                    unit: UnitRef::Id(minion),
                    destination_key: Key::TargetHex,
                    target_hex: Some(target),
                },
            };
        }
        // The length of the shortest path of empty tiles (not the distance on the map).
        let end = game.board.tile_at(target).unwrap();
        let tiles = game.board.tiles.len() as i32;
        let range = (1..=tiles)
            .find(|d| {
                crate::engine::rules::validate_movement_path(
                    game,
                    st,
                    loc,
                    end,
                    *d,
                    false,
                    None,
                    Some(minion),
                    Some(minion),
                )
            })
            .unwrap_or(tiles);
        Frame {
            base: optional,
            step: Step::MoveUnit(MoveUnit {
                unit: UnitRef::Id(minion),
                target_hex: Some(target),
                range,
                ..Default::default()
            }),
        }
    };
    let chosen = match base.pending.take() {
        Some(Sel::Hex(h)) if candidates.contains(&h) => Some(h),
        _ if candidates.len() == 1 => Some(candidates[0]),
        _ => None,
    };
    if let Some(h) = chosen {
        let mut steps = vec![return_step(st, h)];
        steps.extend(continuation);
        return StepResult::then(steps);
    }
    st.ask(Request::new(
        ReqKind::SelectHex,
        Player::Team(team),
        Prompt::with(
            "Team {}, choose destination for {} to return to Battle Zone.",
            &[V::Team(team), V::UnitName(minion)],
        ),
        candidates.into_iter().map(Sel::Hex).collect(),
    ))
}

/// `check_lane_push_trigger`: the team with no minions in the battle zone (with the other having some) loses.
pub fn lane_push_loser(game: &Game, st: &State, zone: u8) -> Option<crate::domain::board::Team> {
    let count = |t: usize| {
        st.minions[t]
            .iter()
            .filter(|m| st.pos[**m as usize].is_some_and(|p| game.board.tile(p).zone == Some(zone)))
            .count()
    };
    let (red, blue) = (count(0), count(1));
    if red == 0 && blue > 0 {
        Some(crate::domain::board::Team::Red)
    } else if blue == 0 && red > 0 {
        Some(crate::domain::board::Team::Blue)
    } else {
        None
    }
}

/// `CheckLanePushStep._resolve_multi_lane`: with several lanes the push is simultaneous and the end
/// of the game is decided before touching any zone. The results all come out before the
/// first change; then: throne on both sides, tie; throne on one side, victory
/// (`LANE_PUSH`); some wave at 0, comparison of the zones between each throne and the
/// already pushed battle zones (`LAST_PUSH`, or tie); otherwise, only the mechanics of each push.
/// Off the hot path (only a multi-lane map, at the end of the round).
#[cold]
#[inline(never)]
fn resolve_multi_lane(game: &Game, st: &mut State, triggered: &[(u8, Team)]) -> StepResult {
    let outcomes: Vec<(u8, Team, Option<ZoneId>, bool)> = triggered
        .iter()
        .map(|&(lane, loser)| {
            let (target, throne) = push_target_zone(game, st, loser, lane);
            (lane, loser, target, throne)
        })
        .collect();
    // The waves of the triggered lanes turn over, even on a tie.
    let waves = std::sync::Arc::make_mut(&mut st.waves);
    for o in &outcomes {
        waves[o.0 as usize] = waves[o.0 as usize].saturating_sub(1);
    }
    let game_over = |winner: Team, condition| {
        StepResult::then(vec![
            Step::TriggerGameOver {
                winner: crate::engine::combat::Winner::Team(winner),
                condition,
            }
            .into(),
        ])
    };
    let mut throne_winners = [false; 2];
    for o in outcomes.iter().filter(|o| o.3) {
        throne_winners[o.1.other().index()] = true;
    }
    match throne_winners {
        [true, true] => return tie_remedy(game, st, &outcomes),
        [true, false] => return game_over(Team::Red, Victory::LanePush),
        [false, true] => return game_over(Team::Blue, Victory::LanePush),
        [false, false] => {}
    }
    if st.waves.contains(&0) {
        let mut totals = [0i32; 2];
        for lane in 0..st.battle_zones.len() {
            let zone = outcomes
                .iter()
                .find(|o| o.0 as usize == lane)
                .and_then(|o| o.2)
                .unwrap_or(st.battle_zones[lane]);
            for team in [Team::Red, Team::Blue] {
                totals[team.index()] += zones_between(game, team, lane, zone);
            }
        }
        if totals[0] != totals[1] {
            let winner = if totals[0] > totals[1] {
                Team::Red
            } else {
                Team::Blue
            };
            return game_over(winner, Victory::LastPush);
        }
        return tie_remedy(game, st, &outcomes);
    }
    StepResult::then(
        outcomes
            .iter()
            .filter_map(|&(lane, losing_team, target, _)| {
                Some(
                    Step::LanePush {
                        lane,
                        losing_team,
                        target_zone: Some(target?),
                        skip_wave_counter: true,
                    }
                    .into(),
                )
            })
            .collect(),
    )
}

/// `CheckLanePushStep._tie_remedy`: the zones do not change; each triggered lane sweeps the minions
/// of its own battle zone and makes them spawn again.
fn tie_remedy(
    game: &Game,
    st: &mut State,
    outcomes: &[(u8, Team, Option<ZoneId>, bool)],
) -> StepResult {
    let mut displacements = Vec::new();
    for o in outcomes {
        let zone = st.battle_zones[o.0 as usize];
        wipe_minions_in_zone(game, st, zone);
        displacements.extend(respawn_minions_at_spawn_points(game, st, o.0, zone));
    }
    if displacements.is_empty() {
        return StepResult::done();
    }
    StepResult::then(vec![Step::ResolveDisplacement { displacements }.into()])
}

/// `zones_between`: the zones between the team's throne and the given zone, in the lane (0 if the zone is not
/// in it).
fn zones_between(game: &Game, team: Team, lane: usize, zone: ZoneId) -> i32 {
    let zones = &game.board.lanes[lane].zones;
    let Some(idx) = zones.iter().position(|z| *z == zone) else {
        return 0;
    };
    let idx = idx as i32;
    match team {
        Team::Red => (idx - 1).max(0),
        Team::Blue => (zones.len() as i32 - 2 - idx).max(0),
    }
}
