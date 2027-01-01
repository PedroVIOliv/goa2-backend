//! Tokens on the board (placing, removing and moving) and markers. Reference:
//! `goa2/engine/steps/markers.py`.
//!
//! Mind Grip's type swap (`effective_token_type`, NebKher's) applies to the four ways of
//! placing a token (one, batch, trail and row) and to the markers (`skip_markers`).

use crate::data::Trigger;
use crate::domain::board::{Hex, TileId};
use crate::domain::state::{
    EntityId, EntityKind, Game, Marker, MarkerType, State, TOKEN_SUPPLY, TokenType,
};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::engine::context::{Key, Val};
use crate::engine::filters::geometry::farthest_empty_adjacent;
use crate::engine::filters::{Cand, Filter, RangeFilter, UnitKind};
use crate::engine::rules;
use crate::engine::steps::movement::ctx_hex;
use crate::engine::steps::utility::{Comparison, ForEach};
use crate::engine::steps::{SelectStep, Step, TargetType};
use crate::engine::topology;
use crate::engine::{Base, Frame, HeroRef, StepResult, UnitRef};
use crate::not_ported;

/// The token's type, if the entity is one.
pub fn token_type(st: &State, e: EntityId) -> Option<TokenType> {
    match st.entities[e as usize].kind {
        EntityKind::Token(t) => Some(t),
        _ => None,
    }
}

/// `substitution_applies` (`steps/markers.py`): Mind Grip's swap belongs to whoever copies the action, not
/// to whoever reacts to it (the acting unit is his).
pub fn substitution_applies(st: &State) -> bool {
    matches!(
        (st.current_actor, st.ctx.some(Key::SubstitutionActorId)),
        (Some(actor), Some(Val::Entity(sub))) if *sub == actor
    )
}

/// `effective_token_type`: the type that the copied action places in place of the one written in the step.
pub fn effective_token_type(st: &State, default: TokenType) -> TokenType {
    if !substitution_applies(st) {
        return default;
    }
    match st.ctx.some(Key::TokenTypeOverride) {
        Some(Val::Str(name)) => TOKEN_SUPPLY
            .iter()
            .find(|(_, _, n)| n == name)
            .map_or(default, |(t, _, _)| *t),
        _ => default,
    }
}

/// `_remove_token_from_board`: the token leaves the board and takes the effects attached to it (those that
/// have it as source or as scope origin). Returns where it left from and how many effects it took;
/// `None` if it was not on the board.
pub fn remove_token_from_board(st: &mut State, token: EntityId) -> Option<(TileId, i32)> {
    let from = st.pos[token as usize]?;
    st.remove(token);
    let before = st.active_effects.len();
    st.active_effects
        .retain(|e| e.token != Some(token) && e.source != token && e.scope.origin != Some(token));
    crate::engine::active::sync_topology(st);
    Some((from, (before - st.active_effects.len()) as i32))
}

/// `RemoveTokenStep`: removes the token (`token_id` or `token_key`). With no token, nothing happens.
pub fn remove_token(token: UnitRef, game: &Game, st: &mut State) -> StepResult {
    let Some(token) = token.given(st).filter(|t| token_type(st, *t).is_some()) else {
        return StepResult::done();
    };
    let Some((from, removed)) = remove_token_from_board(st, token) else {
        return StepResult::done();
    };
    let actor = st.current_actor;
    st.emit(|| {
        GameEvent::new(EventType::TokenRemoved)
            .actor(actor)
            .target(token)
            .from(game.board.tile(from).hex)
            .meta("effects_removed", removed)
    });
    StepResult::done()
}

/// The `SelectStep` that chooses which token of the type leaves the board to free the supply
/// (`PlaceTokenStep` with no free token and `_token_shortfall_removal_steps`).
pub fn overflow_select(token_type: TokenType, output_key: Key, owner: Option<Key>) -> SelectStep {
    SelectStep {
        skip_immunity_filter: true,
        skip_self_filter: true,
        override_player: owner.map(HeroRef::Key),
        ..SelectStep::new(
            TargetType::UnitOrToken,
            Prompt::with(
                "Select a {} token to remove from the board.",
                &[V::Token(token_type)],
            ),
            output_key,
            vec![
                Filter::UnitType(UnitKind::Token),
                Filter::TokenType(Some(token_type)),
            ],
        )
    }
}

/// `PlaceTokenStep`. The defaults are Python's (`PlaceToken::new`).
#[derive(Clone, Debug)]
pub struct PlaceToken {
    pub token_type: TokenType,
    pub hex_key: Key,
    /// `owner_id_key`: the owner; without the key (or with no value in it), whoever acts.
    pub owner_key: Option<Key>,
    /// Receives the placed token.
    pub output_key: Option<Key>,
    /// `existing_token_key`: replaces this token, which is already on the board, without removing it (the
    /// effects attached to it continue).
    pub existing_token_key: Option<Key>,
    /// `is_immune_to_enemy_actions`.
    pub immune: bool,
}

impl PlaceToken {
    /// `PlaceTokenStep(token_type=..., hex_key=...)`.
    pub fn new(token_type: TokenType, hex_key: Key) -> PlaceToken {
        PlaceToken {
            token_type,
            hex_key,
            owner_key: None,
            output_key: None,
            existing_token_key: None,
            immune: false,
        }
    }

    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        let Some(dest_hex) = ctx_hex(st, self.hex_key) else {
            return StepResult::done();
        };
        let Some(dest) = game.board.tile_at(dest_hex) else {
            not_ported!("PlaceTokenStep to outside the board")
        };
        if st.occupant[dest as usize].is_some() {
            return StepResult::done();
        }
        let owner = self
            .owner_key
            .and_then(|k| st.ctx.entity(k))
            .or(st.current_actor);
        let hex = |t: TileId| game.board.tile(t).hex;
        // The token that Mind Grip places in its stead does not inherit the properties of the one written in the step.
        let tt = effective_token_type(st, self.token_type);
        let name = tt.name();

        if let Some(existing) = self.existing_token_key.and_then(|k| st.ctx.entity(k)) {
            let Some(from) =
                st.pos[existing as usize].filter(|_| token_type(st, existing) == Some(tt))
            else {
                return StepResult::done();
            };
            if let Some(k) = self.output_key {
                st.ctx.set(k, Val::Entity(existing));
            }
            if from != dest {
                st.place(existing, dest);
                st.emit(|| {
                    GameEvent::new(EventType::TokenMoved)
                        .actor(owner)
                        .target(existing)
                        .from(hex(from))
                        .to(dest_hex)
                        .meta("token_type", name)
                        .meta("replaced", true)
                });
            }
            return StepResult::done();
        }

        let pool = &st.token_pool[tt as usize];
        let Some(available) = pool.iter().copied().find(|t| st.pos[*t as usize].is_none()) else {
            if pool.is_empty() {
                return StepResult::done();
            }
            // No free token: the owner removes one from the board and the step runs again.
            let remove: Frame = Step::RemoveToken {
                token: UnitRef::Key(Key::OverflowTokenToRemove),
            }
            .into();
            // The redone step carries the already swapped type (`token_type=token_type` in Python): when
            // Mind Grip swapped the type, the new token stops counting as swapped and inherits the
            // `is_immune_to_enemy_actions` of the original write (the Illusion in place of the Totem comes out
            // immune after the discard of the surplus, as there).
            let mut again = self.clone();
            again.token_type = tt;
            return StepResult::then(vec![
                overflow_select(tt, Key::OverflowTokenToRemove, self.owner_key).into(),
                remove,
                again.into(),
            ]);
        };

        if let Some(owner) = owner {
            let Some(h) = st.hero_of(owner) else {
                not_ported!("token of a non-hero")
            };
            std::sync::Arc::make_mut(&mut st.entities)[available as usize].owner = Some(h);
        }
        std::sync::Arc::make_mut(&mut st.entities)[available as usize].immune =
            tt == self.token_type && self.immune;
        st.place(available, dest);
        if let Some(k) = self.output_key {
            st.ctx.set(k, Val::Entity(available));
        }
        st.emit(|| {
            GameEvent::new(EventType::TokenPlaced)
                .actor(owner)
                .target(available)
                .to(dest_hex)
                .meta("token_type", name)
        });
        StepResult::done()
    }
}

/// `MoveTokenStep`: the token moves up to `range` tiles to the tile in `destination_key`. An
/// invalid movement (occupied, no path, off the line) does not happen, without aborting.
#[derive(Clone, Debug)]
pub struct MoveToken {
    pub token_key: Key,
    pub destination_key: Key,
    pub range: i32,
    pub pass_through: bool,
    pub force_straight_line: bool,
}

impl MoveToken {
    /// `MoveTokenStep(token_key=..., destination_key=..., range_val=...)`.
    pub fn new(token_key: Key, destination_key: Key, range: i32) -> MoveToken {
        MoveToken {
            token_key,
            destination_key,
            range,
            pass_through: false,
            force_straight_line: false,
        }
    }

    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        let token = st
            .ctx
            .entity(self.token_key)
            .filter(|t| token_type(st, *t).is_some());
        let (Some(token), Some(dest_hex)) = (token, ctx_hex(st, self.destination_key)) else {
            return StepResult::done();
        };
        let Some(from) = st.pos[token as usize] else {
            return StepResult::done();
        };
        let Some(dest) = game.board.tile_at(dest_hex) else {
            not_ported!("MoveTokenStep to outside the board")
        };
        if from == dest
            || st.occupant[dest as usize].is_some()
            || !rules::validate_movement_path(
                game,
                st,
                from,
                dest,
                self.range,
                self.pass_through,
                Some(token),
                None,
                None,
            )
        {
            return StepResult::done();
        }
        if self.force_straight_line
            && !(Filter::StraightLinePath {
                origin: Some(token),
                origin_key: None,
                pass_through: self.pass_through,
            })
            .bind(game, st)
            .check(game, st, Cand::Tile(dest))
        {
            return StepResult::done();
        }
        st.place(token, dest);
        let (actor, from_hex, range) = (st.current_actor, game.board.tile(from).hex, self.range);
        st.emit(|| {
            GameEvent::new(EventType::TokenMoved)
                .actor(actor)
                .target(token)
                .from(from_hex)
                .to(dest_hex)
                .meta("range", range)
        });
        StepResult::done()
    }
}

/// `_token_shortfall_removal_steps`: if the free supply does not cover `needed` tokens, the owner removes
/// from the board the ones that are missing (one choice and one removal per token), before any placement.
fn shortfall_removals(
    st: &State,
    token_type: TokenType,
    needed: usize,
    owner: Option<Key>,
) -> Vec<Frame> {
    let pool = &st.token_pool[token_type as usize];
    let on_board = pool
        .iter()
        .filter(|t| st.pos[**t as usize].is_some())
        .count();
    let free = pool.len() - on_board;
    let removals = needed.saturating_sub(free).min(on_board);
    let mut steps = Vec::with_capacity(2 * removals);
    for _ in 0..removals {
        steps.push(overflow_select(token_type, Key::OverflowTokenToRemove, owner).into());
        steps.push(
            Step::RemoveToken {
                token: UnitRef::Key(Key::OverflowTokenToRemove),
            }
            .into(),
        );
    }
    steps
}

/// `PlaceTokenTrailStep`: a token on each tile of the straight line from the origin to the destination, with the
/// origin ("left from") and without the destination ("arrived at"); nothing if origin and destination are the same tile or
/// are not in a straight line. The tiles of `excluded_hexes_key` (a list) are left out. If the
/// supply does not cover, the owner removes the missing ones before placing any.
#[derive(Clone, Debug)]
pub struct PlaceTokenTrail {
    pub token_type: TokenType,
    pub origin_hex_key: Key,
    pub dest_key: Key,
    pub owner_key: Option<Key>,
    pub excluded_hexes_key: Option<Key>,
}

impl PlaceTokenTrail {
    pub fn resolve(&self, st: &mut State) -> StepResult {
        // The keys where the trail stores the tiles for the `PlaceToken`s it queues: Python's
        // `_trail_hex_{i}` (the longest trail, Path of Flames', has 4 tiles).
        const HEX_KEYS: [Key; 4] = [
            Key::TrailHex0,
            Key::TrailHex1,
            Key::TrailHex2,
            Key::TrailHex3,
        ];
        let (Some(origin), Some(dest)) =
            (ctx_hex(st, self.origin_hex_key), ctx_hex(st, self.dest_key))
        else {
            return StepResult::done();
        };
        if origin == dest || !origin.is_straight_line(dest) {
            return StepResult::done();
        }
        let dist = origin.distance(dest) as i8;
        let (dq, dr) = ((dest.q - origin.q) / dist, (dest.r - origin.r) / dist);
        let excluded: Vec<Hex> = match self.excluded_hexes_key.and_then(|k| st.ctx.get(k)) {
            Some(Val::List(hexes)) => hexes
                .iter()
                .filter_map(|v| match v {
                    Val::Hex(h) => Some(*h),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut targets = Vec::with_capacity(HEX_KEYS.len());
        let mut current = origin;
        for _ in 0..dist {
            if !excluded.contains(&current) {
                targets.push(current);
            }
            current = Hex::new(current.q + dq, current.r + dr);
        }
        let tt = effective_token_type(st, self.token_type);
        let removals = shortfall_removals(st, tt, targets.len(), self.owner_key);
        if !removals.is_empty() {
            let mut steps = removals;
            steps.push(self.clone().into());
            return StepResult::then(steps);
        }
        let mut steps = Vec::with_capacity(targets.len());
        for (&key, hex) in HEX_KEYS.iter().zip(&targets) {
            st.ctx.set(key, Val::Hex(*hex));
            steps.push(
                PlaceToken {
                    owner_key: self.owner_key,
                    ..PlaceToken::new(tt, key)
                }
                .into(),
            );
        }
        StepResult::then(steps)
    }
}

/// `PlaceMarkerStep`: the marker goes to the target and leaves whoever had it (each type is a single one).
pub fn place_marker(marker: MarkerType, target: UnitRef, value: i8, st: &mut State) -> StepResult {
    // Copied action that skips the markers (Mind Grip): the rest of the effect continues.
    if st.ctx.truthy(Key::SkipMarkers) && substitution_applies(st) {
        return StepResult::done();
    }
    let Some(target) = target.given(st) else {
        return StepResult::done();
    };
    let Some(source) = st.current_actor else {
        not_ported!("PlaceMarkerStep with no one acting (\"system\")")
    };
    st.markers[marker as usize] = Some(Marker {
        target,
        value,
        source: Some(source),
    });
    // `get_marker`: the first placement creates the entry, which the view lists afterwards.
    st.marker_order.insert(marker);
    st.ctx.set(Key::MarkerTargetId, Val::Entity(target));
    st.emit(|| {
        GameEvent::new(EventType::MarkerPlaced)
            .actor(source)
            .target(target)
            .meta("marker_type", marker.name())
            .meta("value", value as i32)
    });
    StepResult::then(vec![
        Step::CheckPassiveAbilities {
            trigger: Trigger::AfterPlaceMarker,
            hero: None,
        }
        .into(),
    ])
}

/// `RemoveMarkerStep`: the marker goes back to the supply. Python always warns when the marker already
/// existed (the entry stays after the first placement), even in the supply.
pub fn remove_marker(marker: MarkerType, st: &mut State) -> StepResult {
    st.markers[marker as usize] = None;
    if st.marker_order.contains(marker) {
        st.emit(|| GameEvent::new(EventType::MarkerRemoved).meta("marker_type", marker.name()));
    }
    StepResult::done()
}

/// The tile filter of each slot of a batch (Python's `slot_filters`).
#[derive(Debug)]
pub enum SlotRule {
    /// Stone Grip (Mrak): `FarthestEmptyAdjacentFilter`, the empty tile next to the hero of
    /// `anchor_key` that is farthest from the origin.
    Farthest { origin: UnitRef, anchor_key: Key },
    /// Glitch tokens (Emmitt): within the radius stored in `radius_key` (the card leaves it in the context,
    /// because it changes with the items) of whoever acts and, slot by slot, at least `gap` tiles
    /// (geometric distance) from the tiles of the earlier slots.
    Spaced { radius_key: Key, gap: i32 },
}

/// The batch's "you may place" (`opt_in_prompt`): a yes or no question before any
/// placement. `choice` stores the answer and `go` the "yes", which turns on the rest of the batch's steps.
#[derive(Debug)]
pub struct OptIn {
    pub prompt: &'static str,
    pub choice: Key,
    pub go: Key,
}

/// A batch of tokens of `PlaceTokenBatchStep`: everything Python keeps in `slot_filters`, in
/// `key_prefix` and in the token type. The number of tokens is that of tiles. The ported batches are Stone
/// Grip's (Mrak) and the Glitch tokens' (Emmitt); the `ObstacleFilter(is_obstacle=False)` that the
/// step always adds applies to both.
#[derive(Debug)]
pub struct TokenBatch {
    pub token_type: TokenType,
    /// `{key_prefix}_hex_{i}`: where each token's chosen tile stays in the context.
    pub hex_keys: &'static [Key],
    pub rule: SlotRule,
    /// `opt_in_prompt`: without it, the batch goes straight to the placements.
    pub opt_in: Option<OptIn>,
    /// `placed_flag_key`: becomes true only when the whole batch was placed.
    pub placed_flag: Option<Key>,
}

/// The search of `HexBatchCompletableFilter` (`_can_complete`): is there an assignment of distinct
/// tiles to the missing slots, slot by slot, counting the tiles of the tokens that can still
/// leave (`removable`, each one spends a unit of `budget`) and those that are already leaving (`free`)?
struct Search<'a> {
    batch: &'a TokenBatch,
    free: &'a [TileId],
    removable: &'a [TileId],
    budget: usize,
}

impl Search<'_> {
    /// `_hex_cost`.
    fn cost(&self, t: TileId) -> usize {
        usize::from(!self.free.contains(&t) && self.removable.contains(&t))
    }

    /// `_extend_freed`: the tiles the hypothesis empties, plus those of `hexes` that cost a removal.
    fn extend_freed(&self, freed: &[TileId], hexes: &[TileId]) -> Vec<TileId> {
        let mut out = freed.to_vec();
        out.extend(
            hexes
                .iter()
                .copied()
                .filter(|h| self.cost(*h) > 0 && !freed.contains(h)),
        );
        out
    }

    /// `_definitely_freed`: the removals already decided and, if the budget covers all the
    /// removable tokens, their tiles (all the removals are then mandatory).
    fn definitely_freed(&self) -> Vec<TileId> {
        if self.budget >= self.removable.len() {
            self.extend_freed(self.free, self.removable)
        } else {
            self.free.to_vec()
        }
    }

    /// `feasible`: is there any complete assignment, starting from slot 0?
    fn feasible(&self, game: &Game, st: &State) -> bool {
        let freed = self.definitely_freed();
        self.can_complete(game, st, 0, &mut Vec::new(), self.budget, &freed)
    }

    /// `_passes_slot_filters`: the slot's `FarthestEmptyAdjacentFilter` and, for the tile that will not
    /// be left empty by a removal, the `ObstacleFilter(is_obstacle=False)`.
    fn passes(
        &self,
        game: &Game,
        st: &State,
        t: TileId,
        slot: usize,
        chosen: &[TileId],
        freed: &[TileId],
    ) -> bool {
        let b = self.batch;
        b.rule_passes(game, st, t, &chosen[..slot], freed)
            && (self.free.contains(&t)
                || self.removable.contains(&t)
                || !rules::is_obstacle_for_actor(game, st, t, st.current_actor))
    }

    fn can_complete(
        &self,
        game: &Game,
        st: &State,
        slot: usize,
        chosen: &mut Vec<TileId>,
        budget_left: usize,
        freed: &[TileId],
    ) -> bool {
        if slot >= self.batch.hex_keys.len() {
            return true;
        }
        for t in 0..game.board.tiles.len() as TileId {
            let cost = self.cost(t);
            if chosen.contains(&t) || cost > budget_left {
                continue;
            }
            let freed_here = if cost > 0 {
                self.extend_freed(freed, &[t])
            } else {
                freed.to_vec()
            };
            if !self.passes(game, st, t, slot, chosen, &freed_here) {
                continue;
            }
            chosen.push(t);
            let done =
                self.can_complete(game, st, slot + 1, chosen, budget_left - cost, &freed_here);
            chosen.pop();
            if done {
                return true;
            }
        }
        false
    }
}

impl TokenBatch {
    /// The tile filter of slot `slot` (the earlier slots' tiles already have a tile in the context).
    fn slot_filter(&'static self, slot: usize) -> Filter {
        match self.rule {
            SlotRule::Farthest { origin, anchor_key } => Filter::FarthestEmptyAdjacent {
                origin,
                anchor_key,
                occupied: &self.hex_keys[..slot],
            },
            SlotRule::Spaced { radius_key, gap } => {
                let mut filters = vec![Filter::Range(RangeFilter {
                    max_key: Some(radius_key),
                    ..Default::default()
                })];
                filters.extend(self.hex_keys[..slot].iter().map(|key| {
                    Filter::Range(RangeFilter {
                        min: Some(gap),
                        origin_hex_key: Some(*key),
                        geometric: true,
                        ..Default::default()
                    })
                }));
                Filter::And(filters)
            }
        }
    }

    /// The same filter, for the batch search: `chosen` are the earlier slots' tiles and `freed`
    /// those the search assumes free.
    fn rule_passes(
        &self,
        game: &Game,
        st: &State,
        t: TileId,
        chosen: &[TileId],
        freed: &[TileId],
    ) -> bool {
        match self.rule {
            SlotRule::Farthest { origin, anchor_key } => {
                farthest_empty_adjacent(game, st, t, origin, anchor_key, chosen, freed)
            }
            SlotRule::Spaced { radius_key, gap } => {
                let Some(actor) = UnitRef::Actor.resolve(st) else {
                    return false;
                };
                let Some(from) = st.tile_of(actor) else {
                    return false;
                };
                let hex = |t: TileId| game.board.tile(t).hex;
                let radius = match st.ctx.get(radius_key) {
                    Some(Val::Int(n)) => *n as i32,
                    _ => i32::MAX,
                };
                i32::from(hex(from).distance(hex(t))) <= radius
                    && topology::are_connected(game, st, hex(from), hex(t), &[actor])
                    && chosen
                        .iter()
                        .all(|c| i32::from(hex(*c).distance(hex(t))) >= gap)
            }
        }
    }

    /// `HexBatchCompletableFilter.apply`, when choosing the tile of slot `slot`: the earlier
    /// slots already have a (distinct) tile in the context, `t` is this one's, and the missing ones still need to
    /// fit.
    pub fn completes_with(&self, game: &Game, st: &State, t: TileId, slot: usize) -> bool {
        let mut chosen = Vec::with_capacity(self.hex_keys.len());
        for key in &self.hex_keys[..slot] {
            match ctx_hex(st, *key).and_then(|h| game.board.tile_at(h)) {
                Some(c) if !chosen.contains(&c) => chosen.push(c),
                _ => return false,
            }
        }
        if chosen.contains(&t) {
            return false;
        }
        chosen.push(t);
        let search = Search {
            batch: self,
            free: &[],
            removable: &[],
            budget: 0,
        };
        search.can_complete(game, st, slot + 1, &mut chosen, 0, &[])
    }

    /// `TokenRemovalCompletableFilter.apply`: removing `token` and `remaining - 1` more of the other
    /// tokens of the type still leaves the batch able to fit?
    pub fn completes_without(
        &self,
        game: &Game,
        st: &State,
        token: EntityId,
        remaining: usize,
    ) -> bool {
        let Some(freed) = st.pos[token as usize] else {
            return false;
        };
        let others: Vec<TileId> = st.token_pool[effective_token_type(st, self.token_type) as usize]
            .iter()
            .filter(|t| **t != token)
            .filter_map(|t| st.pos[*t as usize])
            .collect();
        let search = Search {
            batch: self,
            free: &[freed],
            removable: &others,
            budget: remaining.saturating_sub(1),
        };
        search.feasible(game, st)
    }
}

/// `PlaceTokenBatchStep`: all the batch's tokens at once, or none. The batch does not fit (more
/// tokens than the supply, or no assignment of tiles, counting those the removals would free):
/// the step ends without placing anything (aborts the action if mandatory). If the free supply does not
/// cover, the owner removes from the board the tokens that are missing before any placement (only tokens
/// that were already there, never the batch's), each removal only among those that leave the batch able to fit; then
/// a tile choice and a placement per token, each choice only among the tiles from which the following slots
/// still fit.
#[derive(Clone, Debug)]
pub struct PlaceTokenBatch {
    pub batch: &'static TokenBatch,
}

impl PlaceTokenBatch {
    pub fn resolve(&self, optional: bool, game: &Game, st: &State) -> StepResult {
        let batch = self.batch;
        let count = batch.hex_keys.len();
        let tt = effective_token_type(st, batch.token_type);
        let pool = &st.token_pool[tt as usize];
        if count > pool.len() {
            return StepResult::abort_if(!optional);
        }
        let on_board: Vec<TileId> = pool.iter().filter_map(|t| st.pos[*t as usize]).collect();
        let removals = count.saturating_sub(pool.len() - on_board.len());
        let search = Search {
            batch,
            free: &[],
            removable: &on_board,
            budget: removals,
        };
        if !search.feasible(game, st) {
            return StepResult::abort_if(!optional);
        }
        let mut steps: Vec<Frame> = Vec::with_capacity(2 * (removals + count) + 3);
        // With the "you may place", everything that comes after only runs if the answer is yes.
        let gate = batch.opt_in.as_ref().map(|o| o.go);
        let gated = |mut f: Frame| {
            f.base.active_if = gate;
            f
        };
        if let Some(o) = &batch.opt_in {
            steps.push(
                SelectStep::number(o.prompt, o.choice, &[(1, "Place tokens"), (0, "Skip")]).into(),
            );
            steps.push(
                Step::CheckContextCondition {
                    input_key: o.choice,
                    operator: Comparison::Eq,
                    threshold: 1,
                    output_key: o.go,
                }
                .into(),
            );
        }
        for j in 0..removals {
            let mut select = overflow_select(tt, Key::OverflowTokenToRemove, None);
            select.filters.push(Filter::RemovalCompletable {
                batch,
                remaining: (removals - j) as u8,
            });
            steps.push(gated(select.into()));
            steps.push(gated(
                Step::RemoveToken {
                    token: UnitRef::Key(Key::OverflowTokenToRemove),
                }
                .into(),
            ));
        }
        for (i, key) in batch.hex_keys.iter().enumerate() {
            let prompt = Prompt::with(
                "Place {} token {}/{}",
                &[V::Token(tt), V::Int(i as i32 + 1), V::Int(count as i32)],
            );
            let filters = vec![
                batch.slot_filter(i),
                Filter::empty(),
                Filter::BatchCompletable {
                    batch,
                    slot: i as u8,
                },
            ];
            steps.push(gated(SelectStep::hex(prompt, *key, filters).into()));
            steps.push(gated(PlaceToken::new(tt, *key).into()));
        }
        if let Some(flag) = batch.placed_flag {
            steps.push(gated(
                Step::SetContextFlag {
                    key: flag,
                    value: Val::Bool(true),
                }
                .into(),
            ));
        }
        StepResult::then(steps)
    }
}

/// Fissure's `PlaceTokensInLineStep`: a token on each of the first 3 free tiles of the
/// straight line leaving the origin in the direction of the tile of `direction_ref_key` (tiles with
/// an obstacle are skipped, and the search only stops at the map's edge). If the supply does not cover, the owner
/// removes the missing ones and the step runs again: the removed token may have occupied one of the tiles.
#[derive(Clone, Debug)]
pub struct PlaceTokensInLine {
    pub token_type: TokenType,
    pub origin: UnitRef,
    pub direction_ref_key: Key,
    /// Stores the list of tiles that receive a token.
    pub output_key: Option<Key>,
}

impl PlaceTokensInLine {
    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        // `count=3` (the only use), with the keys `_line_rock_hex_{i}`.
        const HEX_KEYS: [Key; 3] = [Key::LineRockHex0, Key::LineRockHex1, Key::LineRockHex2];
        let origin = self.origin.resolve(st).and_then(|u| st.tile_of(u));
        let (Some(origin), Some(reference)) = (origin, ctx_hex(st, self.direction_ref_key)) else {
            return StepResult::done();
        };
        let origin = game.board.tile(origin).hex;
        if origin == reference || !origin.is_straight_line(reference) {
            return StepResult::done();
        }
        let dist = origin.distance(reference) as i8;
        let (dq, dr) = (
            (reference.q - origin.q) / dist,
            (reference.r - origin.r) / dist,
        );
        let mut targets: Vec<Hex> = Vec::with_capacity(HEX_KEYS.len());
        let mut current = origin;
        // Up to the map's edge (Python limits it to 50 steps); `Tile.is_obstacle` is terrain or
        // an occupied tile.
        for _ in 0..50 {
            current = Hex::new(current.q + dq, current.r + dr);
            let Some(t) = game.board.tile_at(current) else {
                break;
            };
            if !(game.board.tile(t).terrain || st.occupant[t as usize].is_some()) {
                targets.push(current);
                if targets.len() >= HEX_KEYS.len() {
                    break;
                }
            }
        }
        let tt = effective_token_type(st, self.token_type);
        let removals = shortfall_removals(st, tt, targets.len(), None);
        if !removals.is_empty() {
            let mut steps = removals;
            steps.push(self.clone().into());
            return StepResult::then(steps);
        }
        let mut steps = Vec::with_capacity(targets.len());
        for (key, hex) in HEX_KEYS.iter().zip(&targets) {
            st.ctx.set(*key, Val::Hex(*hex));
            steps.push(PlaceToken::new(tt, *key).into());
        }
        if let Some(k) = self.output_key {
            let hexes = targets.iter().map(|h| Val::Hex(*h)).collect();
            st.ctx.set(k, Val::List(hexes));
        }
        StepResult::then(steps)
    }
}

/// `OfferRockUltimateStep`: Mrak's ultimate (Rock and a Hard Place, from level 8), offered
/// after each group of Rock tokens placed: each enemy hero next to one of them
/// discards a card, if able. It is optional and once per turn. The group's tiles come from
/// `hex_keys` (one tile in each key) and from `hexes_key` (a list of tiles).
#[derive(Clone, Debug)]
pub struct OfferRockUltimate {
    pub hex_keys: &'static [Key],
    pub hexes_key: Option<Key>,
}

impl OfferRockUltimate {
    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        let Some(actor) = st.current_actor else {
            return StepResult::done();
        };
        let Some(hero) = st.hero_of(actor) else {
            return StepResult::done();
        };
        if st.heroes[hero as usize].level < 8
            || game.heroes[hero as usize].ultimate.is_none()
            || st.ctx.truthy(Key::RockUltimateUsed)
        {
            return StepResult::done();
        }
        let mut hexes: Vec<Hex> = Vec::new();
        for key in self.hex_keys {
            if let Some(Val::Hex(h)) = st.ctx.get(*key) {
                hexes.push(*h);
            }
        }
        if let Some(Val::List(list)) = self.hexes_key.and_then(|k| st.ctx.get(k)) {
            hexes.extend(list.iter().filter_map(|v| match v {
                Val::Hex(h) => Some(*h),
                _ => None,
            }));
        }
        if hexes.is_empty() {
            return StepResult::done();
        }
        // The enemy heroes next to some tile of the group, each one once, who are not
        // immune to whoever acts.
        let team = game.heroes[hero as usize].team;
        let mut affected = Vec::new();
        for (h, enemy) in game.heroes.iter().enumerate() {
            if enemy.team == team {
                continue;
            }
            // `get_piece_ids`: each piece on the board counts.
            for e in st.piece_ids(game, h as u8) {
                let Some(at) = st.pos[e as usize] else {
                    continue;
                };
                let at = game.board.tile(at).hex;
                if hexes
                    .iter()
                    .any(|rock| topology::distance(game, st, at, *rock, &[]) == 1)
                    && !crate::engine::combat::is_immune_to_actor(game, st, e, Some(actor))
                {
                    affected.push(Val::Entity(e));
                }
            }
        }
        if affected.is_empty() {
            return StepResult::done();
        }
        st.ctx.set(Key::RockUltAffected, Val::List(affected));
        let if_yes = |step: Step| Frame {
            base: Base {
                active_if: Some(Key::RockUltYes),
                ..Default::default()
            },
            step,
        };
        let discard = Step::ForceDiscard {
            victim_key: Key::RockUltVictim,
            immunity_source: None,
        };
        StepResult::then(vec![
            SelectStep::number(
                "Rock and a Hard Place: each enemy hero adjacent to a placed Rock discards a card. Apply?",
                Key::RockUltChoice,
                &[(1, "Apply"), (0, "Skip")],
            )
            .into(),
            Step::CheckContextCondition {
                input_key: Key::RockUltChoice,
                operator: Comparison::Eq,
                threshold: 1,
                output_key: Key::RockUltYes,
            }
            .into(),
            if_yes(Step::SetContextFlag {
                key: Key::RockUltimateUsed,
                value: Val::Bool(true),
            }),
            if_yes(Step::ForEach(Box::new(ForEach::new(
                Key::RockUltAffected,
                Key::RockUltVictim,
                vec![discard.into()],
            )))),
        ])
    }
}

/// `PlaceTurretStep` (`steps/markers.py`): places the Turret (or moves it) on the tile of
/// `hex_key`. `owner`: the owner hero (`owner_id`); without it, whoever acts. Occupied by something else, the
/// action aborts if the step was mandatory. The first placement "registers" the Turret (the `Entity`'s
/// `owner`), and the view only lists it from then on.
pub fn place_turret(
    hex_key: Key,
    owner: Option<u8>,
    output_key: Option<Key>,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(dest) = ctx_hex(st, hex_key) else {
        return StepResult::abort_if(!optional);
    };
    let Some(tile) = game.board.tile_at(dest) else {
        return StepResult::abort_if(!optional);
    };
    let Some(turret) = st.turret() else {
        not_ported!("PlaceTurretStep without Trinkets in the game");
    };
    if st.occupant[tile as usize].is_some_and(|o| o != turret) {
        return StepResult::abort_if(!optional);
    }
    let owner = owner.or_else(|| st.actor_hero());
    let old = st.pos[turret as usize].map(|t| game.board.tile(t).hex);
    std::sync::Arc::make_mut(&mut st.entities)[turret as usize].owner = owner;
    st.place(turret, tile);
    if let Some(key) = output_key {
        st.ctx.set(key, Val::Entity(turret));
    }
    let owner_entity = owner.map(|h| st.hero_entity(h));
    st.emit(|| {
        GameEvent::new(EventType::BoardEntityPlaced)
            .actor(owner_entity)
            .target(turret)
            .from(old)
            .to(dest)
            .meta("entity_kind", "turret")
            .meta("is_obstacle", true)
    });
    StepResult::done()
}

/// `RemoveTurretStep` (`steps/markers.py`): removes the Turret from the board. With it not on the board, the
/// action aborts if the step was mandatory.
pub fn remove_turret(
    output_key: Option<Key>,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(turret) = st.turret().filter(|t| st.pos[*t as usize].is_some()) else {
        return StepResult::abort_if(!optional);
    };
    let from = st.pos[turret as usize].map(|t| game.board.tile(t).hex);
    st.remove(turret);
    if let Some(key) = output_key {
        st.ctx.set(key, Val::Entity(turret));
    }
    let actor = st.current_actor;
    st.emit(|| {
        GameEvent::new(EventType::BoardEntityRemoved)
            .actor(actor)
            .target(turret)
            .from(from)
            .meta("entity_kind", "turret")
    });
    StepResult::done()
}
