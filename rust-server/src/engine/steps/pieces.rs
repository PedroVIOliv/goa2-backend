//! Steps of the multi-piece hero (Razzle): choosing the acting piece, binding a piece, placing pieces
//! from the supply on the board, removing them and the mirrored push. Reference: `goa2/engine/steps/
//! pieces.py`.
//!
//! Only Razzle uses it. None of these steps enter the path of the other 31 heroes: the single-piece
//! hero leaves `choose_acting_piece` on the first line.

use crate::domain::board::{Hex, TileId};
use crate::domain::state::{EntityId, Game, State};
use crate::domain::wire::{EventType, GameEvent, Meta, Prompt, V};
use crate::engine::active::{self, DisplacementType};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter};
use crate::engine::steps::Step;
use crate::engine::{Base, Choice, Frame, Player, ReqKind, Request, Sel, StepResult, topology};
use crate::engine::{rules, steps::movement::MoveUnit};

/// What `RemoveHeroPieceStep` does (`mode`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RemoveMode {
    /// Removes one piece of your choice (`"choose_one"`).
    ChooseOne,
    /// Removes all but the one acting, without asking (`"all_others"`).
    AllOthers,
    /// Removes pieces of your choice, one by one, until `min_remaining` are left (`"choose_any"`).
    ChooseAny,
}

/// `RemoveHeroPieceStep(hero_id, mode, min_remaining)`.
#[derive(Copy, Clone, Debug)]
pub struct RemoveHeroPiece {
    pub hero: u8,
    pub mode: RemoveMode,
    pub min_remaining: u8,
}

/// `ChooseActingPieceStep`: binds the piece that does the action (`acting_piece_id`). Only the pieces that can
/// do the action in progress enter the choice (a piece inside a forbidden zone cannot), and
/// with a single one it is bound without asking.
pub fn choose_acting_piece(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    // The other 31 heroes: no piece to choose.
    if game.heroes[hero as usize].pieces.is_empty() {
        return StepResult::done();
    }
    choose_acting_piece_slow(hero, base, game, st)
}

#[inline(never)]
fn choose_acting_piece_slow(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    let mut pieces = st.piece_ids(game, hero);
    if pieces.is_empty() {
        return StepResult::done();
    }
    if let Some(Val::Action(act)) = st.ctx.some(Key::CurrentActionType) {
        let card = st.heroes[hero as usize].current;
        let legal: Vec<EntityId> = pieces
            .iter()
            .copied()
            .filter(|&p| rules::can_perform_action(game, st, p, *act, card))
            .collect();
        if !legal.is_empty() {
            pieces = legal;
        }
    }
    if let [only] = pieces[..] {
        st.set_acting_piece(Some(only));
        return StepResult::done();
    }
    if let Some(Sel::Entity(p)) = base.pending.take()
        && pieces.contains(&p)
    {
        st.set_acting_piece(Some(p));
        return StepResult::done();
    }
    // "{name} at ({q}, {r}, {s})": each option's text does not go on the wire (`SELECT_UNIT`).
    let options = pieces.into_iter().map(Sel::Entity).collect();
    st.ask(Request::new(
        ReqKind::SelectUnit,
        Player::Hero(hero),
        Prompt::new("Choose which of you performs this action."),
        options,
    ))
}

/// `SetActingPieceStep(hero_id, piece_key=...)`: binds the piece stored in the context. With no piece, or
/// one that is not a piece on the hero's board, nothing happens (mandatory: aborts the action).
pub fn set_acting_piece(
    hero: u8,
    piece_key: Key,
    base: &Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(piece) = st.ctx.entity(piece_key) else {
        return StepResult::done();
    };
    if !st.piece_ids(game, hero).contains(&piece) {
        return StepResult::abort_if(!base.optional);
    }
    st.set_acting_piece(Some(piece));
    StepResult::done()
}

/// `SpawnHeroPieceStep(hero_id, max_count, radius)`: up to `max_count` pieces from the supply go to
/// empty tiles in the radius of the acting piece, one question at a time (may skip).
#[derive(Copy, Clone, Debug)]
pub struct SpawnHeroPiece {
    pub hero: u8,
    pub max_count: u8,
    pub radius: u8,
}

impl SpawnHeroPiece {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let pieces = &game.heroes[self.hero as usize].pieces;
        if pieces.is_empty() || self.max_count == 0 {
            return StepResult::done();
        }
        let Some(&new_piece) = pieces.iter().find(|&&p| st.pos[p as usize].is_none()) else {
            return StepResult::done();
        };
        let supply = pieces
            .iter()
            .filter(|&&p| st.pos[p as usize].is_none())
            .count();
        let valid = self.valid_hexes(game, st);
        if valid.is_empty() {
            return StepResult::done();
        }
        match base.pending.take() {
            Some(Sel::Choice(Choice::Skip)) => return StepResult::done(),
            Some(Sel::Hex(target)) if valid.contains(&target) => {
                let tile = game
                    .board
                    .tile_at(target)
                    .expect("a valid tile is on the board");
                st.place(new_piece, tile);
                let hero_entity = st.hero_entity(self.hero);
                let hero = self.hero;
                st.emit(|| {
                    GameEvent::new(EventType::UnitPlaced)
                        .actor(hero_entity)
                        .target(new_piece)
                        .to(target)
                        .meta("owner_hero_id", V::Hero(hero))
                });
                return StepResult::then(vec![
                    Step::SpawnHeroPiece(SpawnHeroPiece {
                        max_count: self.max_count - 1,
                        ..*self
                    })
                    .into(),
                ]);
            }
            _ => {}
        }
        let name = V::UnitName(st.hero_entity(self.hero));
        st.ask(
            Request::new(
                ReqKind::SelectHex,
                Player::Hero(self.hero),
                Prompt::with(
                    "Spawn another {}? ({} in supply)",
                    &[name, V::Int(supply as i32)],
                ),
                valid.into_iter().map(Sel::Hex).collect(),
            )
            .skippable(true),
        )
    }

    /// `_valid_hexes`: the tiles within `radius` (by topology) of the acting piece, without an obstacle for
    /// whoever acts; in Python's `board.tiles` order.
    fn valid_hexes(&self, game: &Game, st: &State) -> Vec<Hex> {
        let Some(origin) = st.hero_pos(self.hero) else {
            return Vec::new();
        };
        let origin_hex = game.board.tile(origin).hex;
        let actor = st.current_actor.unwrap_or(st.hero_entity(self.hero));
        game.board
            .py_order
            .iter()
            .copied()
            .filter(|&t| t != origin)
            .filter(|&t| {
                topology::distance(game, st, origin_hex, game.board.tile(t).hex, &[])
                    <= i32::from(self.radius)
            })
            .filter(|&t| !rules::is_obstacle_for_actor(game, st, t, Some(actor)))
            .map(|t| game.board.tile(t).hex)
            .collect()
    }
}

impl RemoveHeroPiece {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        if game.heroes[self.hero as usize].pieces.is_empty() {
            return StepResult::done();
        }
        let pieces = st.piece_ids(game, self.hero);
        if self.mode == RemoveMode::AllOthers {
            let keep = st
                .acting_piece()
                .filter(|p| pieces.contains(p))
                .or_else(|| pieces.first().copied());
            for &p in pieces.iter().filter(|&&p| Some(p) != keep) {
                self.remove_piece(p, game, st);
            }
            return StepResult::done();
        }
        if pieces.len() <= self.min_remaining as usize {
            return StepResult::done();
        }
        match base.pending.take() {
            Some(Sel::Choice(Choice::Skip)) => return StepResult::done(),
            Some(Sel::Entity(p)) if pieces.contains(&p) => {
                self.remove_piece(p, game, st);
                let again = (self.mode == RemoveMode::ChooseAny)
                    .then(|| Step::RemoveHeroPiece(*self).into())
                    .into_iter()
                    .collect();
                return StepResult::then(again);
            }
            _ => {}
        }
        let mut options: Vec<Sel> = pieces.iter().map(|&p| Sel::Entity(p)).collect();
        options.push(Sel::Choice(Choice::Skip));
        st.ask(
            Request::new(
                ReqKind::SelectUnit,
                Player::Hero(self.hero),
                Prompt::with(
                    "Remove one of you? ({} in play)",
                    &[V::Int(pieces.len() as i32)],
                ),
                options,
            )
            .skippable(true),
        )
    }

    /// `remove_piece`: the markers placed on the piece go back to the supply, the piece leaves the board (without
    /// defeat or reward) and, if it was the acting one, is released.
    fn remove_piece(&self, piece: EntityId, game: &Game, st: &mut State) {
        let from = st.pos[piece as usize].map(|t| game.board.tile(t).hex);
        for m in st.markers.iter_mut() {
            if m.is_some_and(|m| m.target == piece) {
                *m = None;
            }
        }
        st.remove(piece);
        if st.acting_piece() == Some(piece) {
            st.set_acting_piece(None);
        }
        let (hero, hero_entity) = (self.hero, st.hero_entity(self.hero));
        st.emit(|| {
            GameEvent::new(EventType::UnitRemoved)
                .actor(hero_entity)
                .target(piece)
                .from(from)
                .meta("owner_hero_id", V::Hero(hero))
                .meta("voluntary", Meta::from(true))
        });
    }
}

/// `RazzleMirroredPushStep(hero_id, max_distance)`: pushes a unit next to the acting piece and
/// moves the piece, to the opposite side, the distance the push actually gave. The chosen distance
/// is an intention: obstacle, edge and topology stop the pushed one earlier, and the piece must be able to
/// move exactly that distance back.
#[derive(Copy, Clone, Debug)]
pub struct RazzleMirroredPush {
    pub hero: u8,
    pub max_distance: u8,
    pub selected: Option<EntityId>,
}

/// `_PushPreview` plus the mirror's destination (`legal[distance] = (preview, mirror_dest)`).
#[derive(Copy, Clone)]
struct Legal {
    distance: u8,
    moved: u8,
    mirror: Option<Hex>,
}

impl RazzleMirroredPush {
    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let mandatory = !base.optional;
        let actor_piece = st.board_actor(st.hero_entity(self.hero));
        let Some(actor_tile) = st.position(actor_piece) else {
            return StepResult::abort_if(mandatory);
        };
        let actor_hex = game.board.tile(actor_tile).hex;
        let pending = base.pending.take();
        if self.selected.is_none() {
            let targets = self.valid_targets(game, st, actor_piece, actor_hex);
            if targets.is_empty() {
                return StepResult::abort_if(mandatory);
            }
            match pending {
                Some(Sel::Entity(t)) if targets.contains(&t) => self.selected = Some(t),
                _ => return self.target_request(st, targets),
            }
            // Python reads the target's answer and goes straight on to the distances: the next question is
            // the distance one, in the same pass.
            return self.after_target(base, game, st, actor_piece, actor_hex, None);
        }
        self.after_target(base, game, st, actor_piece, actor_hex, pending)
    }

    fn after_target(
        &mut self,
        base: &Base,
        game: &Game,
        st: &mut State,
        actor_piece: EntityId,
        actor_hex: Hex,
        pending: Option<Sel>,
    ) -> StepResult {
        let Some(target) = self.selected else {
            return StepResult::abort_if(!base.optional);
        };
        let legal = self.legal_distances(game, st, actor_piece, actor_hex, target);
        if legal.is_empty() {
            return StepResult::abort_if(!base.optional);
        }
        if let Some(Sel::Int(d)) = pending
            && let Some(l) = legal.iter().find(|l| i64::from(l.distance) == d)
        {
            let mut steps: Vec<Frame> = Vec::new();
            if l.distance > 0 {
                st.ctx.set(Key::RazzleMirrorTarget, Val::Entity(target));
                steps.push(
                    Step::PushUnit {
                        target_key: Key::RazzleMirrorTarget,
                        distance_key: None,
                        distance: i32::from(l.distance),
                        collision_key: None,
                        source_key: None,
                        ignore_obstacles: false,
                    }
                    .into(),
                );
            }
            if l.moved > 0
                && let Some(dest) = l.mirror
            {
                st.ctx.set(Key::RazzleMirrorDest, Val::Hex(dest));
                steps.push(
                    MoveUnit {
                        unit: crate::engine::UnitRef::Id(actor_piece),
                        destination_key: Key::RazzleMirrorDest,
                        range: i32::from(l.moved),
                        is_movement_action: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
            return StepResult::then(steps);
        }
        // An answer that is not a number ("int(selection)" fails) and one that is not legal ask again.
        let options = legal
            .iter()
            .map(|l| Sel::Int(i64::from(l.distance)))
            .collect();
        st.ask(Request::new(
            ReqKind::SelectNumber,
            Player::Hero(self.hero),
            Prompt::new("Choose push distance"),
            options,
        ))
    }

    fn target_request(&self, st: &mut State, targets: Vec<EntityId>) -> StepResult {
        st.ask(Request::new(
            ReqKind::SelectUnit,
            Player::Hero(self.hero),
            Prompt::new("Select an adjacent unit to push"),
            targets.into_iter().map(Sel::Entity).collect(),
        ))
    }

    /// `_valid_targets`: the units (hero, piece, minion) next to the acting piece, in the order of the
    /// `entity_locations` keys, that can be targeted, pushed and are not immune to whoever acts.
    fn valid_targets(
        &self,
        game: &Game,
        st: &State,
        actor_piece: EntityId,
        actor_hex: Hex,
    ) -> Vec<EntityId> {
        let actor = st.current_actor.unwrap_or(st.hero_entity(self.hero));
        let immunity = Filter::Immunity.bind(game, st);
        let mut out = Vec::new();
        for e in st.board_order() {
            if e == actor_piece || !st.entities[e as usize].kind.is_unit() {
                continue;
            }
            let Some(tile) = st.position(e) else { continue };
            let hex = game.board.tile(tile).hex;
            if !topology::are_adjacent(game, st, actor_hex, hex, &[])
                || !active::can_be_targeted(game, st, actor, e)
                || !rules::can_be_displaced(game, st, e, actor, DisplacementType::Push)
                || !immunity.check(game, st, Cand::Entity(e))
            {
                continue;
            }
            out.push(e);
        }
        out
    }

    /// `_legal_distances`: from 0 to `max_distance`, those the push gives and the piece follows.
    fn legal_distances(
        &self,
        game: &Game,
        st: &State,
        actor_piece: EntityId,
        actor_hex: Hex,
        target: EntityId,
    ) -> Vec<Legal> {
        let mut legal = Vec::new();
        for distance in 0..=self.max_distance {
            let Some((moved, dir)) = self.preview_push(game, st, actor_hex, target, distance)
            else {
                continue;
            };
            let mirror = self.mirror_destination(game, st, actor_piece, actor_hex, dir, moved);
            if moved == 0 || mirror.is_some() {
                legal.push(Legal {
                    distance,
                    moved,
                    mirror,
                });
            }
        }
        legal
    }

    /// `_preview_push`: how many tiles the push of `distance` actually moves, and the direction.
    fn preview_push(
        &self,
        game: &Game,
        st: &State,
        source: Hex,
        target: EntityId,
        distance: u8,
    ) -> Option<(u8, usize)> {
        let target_tile = st.position(target)?;
        let target_hex = game.board.tile(target_tile).hex;
        let dir = source.direction_to(target_hex)?;
        let actor = st.current_actor.unwrap_or(target);
        let mut path: Vec<TileId> = vec![target_tile];
        for _ in 0..distance {
            let prev = game.board.tile(*path.last()?).hex;
            let next_hex = prev.neighbor(dir);
            let Some(next) = game.board.tile_at(next_hex) else {
                break;
            };
            if !topology::are_connected(game, st, prev, next_hex, &[target]) {
                break;
            }
            if rules::is_obstacle_for_actor(game, st, next, Some(actor)) {
                if rules::is_passable_token(st, next) {
                    path.push(next);
                    continue;
                }
                break;
            }
            path.push(next);
        }
        while path.len() > 1 && rules::is_passable_token(st, *path.last()?) {
            path.pop();
        }
        Some(((path.len() - 1) as u8, dir))
    }

    /// `_mirror_destination`: the tile where the piece stops after moving `distance` in the opposite
    /// direction, or `None` if it cannot be moved, cannot move that far or the path is not free.
    fn mirror_destination(
        &self,
        game: &Game,
        st: &State,
        actor_piece: EntityId,
        actor_hex: Hex,
        push_dir: usize,
        distance: u8,
    ) -> Option<Hex> {
        if distance == 0 {
            return None;
        }
        let actor = st.current_actor.unwrap_or(st.hero_entity(self.hero));
        if !rules::can_be_displaced(game, st, actor_piece, actor, DisplacementType::Move)
            || !rules::can_move(game, st, actor_piece, i32::from(distance), false)
        {
            return None;
        }
        let dir = (push_dir + 3) % 6;
        let mut current = actor_hex;
        for _ in 0..distance {
            let next_hex = current.neighbor(dir);
            let next = game.board.tile_at(next_hex)?;
            if !topology::are_connected(game, st, current, next_hex, &[actor_piece])
                || rules::is_obstacle_for_actor(game, st, next, Some(actor))
            {
                return None;
            }
            current = next_hex;
        }
        Some(current)
    }
}
