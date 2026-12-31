//! Movement and displacement steps. Reference: `goa2/engine/steps/movement.py`.

use crate::data::{Stat, Trigger};
use crate::domain::state::{EntityId, EntityKind, Game, State, TokenType};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::engine::active::{self, DisplacementType};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter};
use crate::engine::rules;
use crate::engine::steps::{SelectStep, Step};
use crate::engine::{
    Base, Frame, HeroRef, OptionInfo, Player, ReqKind, Request, Sel, StepResult, UnitRef,
};
use crate::not_ported;

/// `MoveSequenceStep` (`steps/movement.py`): chooses the destination and moves. Only for movement
/// actions. The defaults are Python's (`MoveSequence::new`).
#[derive(Clone, Debug)]
pub struct MoveSequence {
    pub unit: u8,
    pub range: i32,
    /// Adds the computed movement value (`range_stat_type=MOVEMENT`).
    pub range_stat: bool,
    pub destination_key: Key,
    /// `pass_through_obstacles`.
    pub pass_through: bool,
    pub force_straight_line: bool,
    /// Only destinations at exactly the range.
    pub force_full_distance: bool,
    /// `unit_id` when it is a piece's raw id (the multi-piece defender who is forced to move):
    /// the piece moves, without going through the bound piece.
    pub piece: Option<EntityId>,
}

impl MoveSequence {
    /// `MoveSequenceStep(unit_id=..., range_val=..., destination_key=...)`.
    pub fn new(unit: u8, range: i32, destination_key: Key) -> MoveSequence {
        MoveSequence {
            unit,
            range,
            range_stat: false,
            destination_key,
            pass_through: false,
            force_straight_line: false,
            force_full_distance: false,
            piece: None,
        }
    }

    pub fn resolve(&self, optional: bool, game: &Game, st: &mut State) -> StepResult {
        let destination_key = self.destination_key;
        // `resolve_board_actor`: the multi-piece hero acts through the bound piece; a piece id counts
        // as itself.
        let actor = match self.piece {
            Some(piece) => piece,
            None => st.board_actor(st.hero_entity(self.unit)),
        };
        let action_range = if self.range_stat {
            rules::computed_stat(game, st, actor, Stat::Movement, self.range)
        } else {
            self.range
        };
        let range = effective_range(game, st, actor, action_range);
        // The movement aura (`get_movement_aura`) of an active card of the hero: the movement
        // passes through obstacles.
        let pass_through = self.pass_through
            || rules::active_aura_cards(game, st, self.unit)
                .any(|c| game.effect(c).is_some_and(|e| e.moves_through_obstacles));
        // MOVEMENT_AURA_ZONE (Trailblazer): measured at the start of the movement, on whoever is in
        // scope and does not ignore the effect through immunity.
        let pass_through = pass_through
            || (active::has_type(st, active::EffectType::MovementAuraZone)
                && movement_aura_zone_grants_slow(game, st, actor));
        let base = Base {
            optional,
            ..Default::default()
        };
        let mv = Frame {
            base: base.clone(),
            step: Step::MoveUnit(MoveUnit {
                unit: UnitRef::Id(actor),
                destination_key,
                range,
                is_movement_action: true,
                pass_through,
                force_straight_line: self.force_straight_line,
                ..Default::default()
            }),
        };
        if st.ctx.get(destination_key).is_some_and(Val::truthy) {
            return StepResult::then(vec![mv]);
        }
        let mut filters = vec![
            Filter::Obstacle {
                is_obstacle: false,
                exclude: Some(actor),
                exclude_key: None,
            },
            Filter::MovementPath {
                range,
                unit: UnitRef::Id(actor),
                pass_through,
            },
        ];
        if self.force_straight_line {
            filters.push(Filter::InStraightLine {
                origin: Some(actor),
            });
            filters.push(Filter::StraightLinePath {
                origin: Some(actor),
                origin_key: None,
                pass_through,
            });
        }
        if self.force_full_distance {
            filters.push(Filter::range(Some(range), Some(range)));
        }
        StepResult::then(vec![
            Frame {
                base,
                step: Step::Select(Box::new(SelectStep::hex(
                    Prompt::with("Select Movement Destination (Range {})", &[V::Int(range)]),
                    destination_key,
                    filters,
                ))),
            },
            mv,
        ])
    }
}

/// Does some active MOVEMENT_AURA_ZONE that gives `grants_pass_through_obstacles` cover `actor`?
/// The computation stays out of `resolve` (`#[inline(never)]`): there is almost never such an aura.
#[inline(never)]
fn movement_aura_zone_grants_slow(game: &Game, st: &State, actor: EntityId) -> bool {
    let Some(at) = st.tile_of(actor) else {
        return false;
    };
    st.active_effects.iter().any(|e| {
        e.effect_type == active::EffectType::MovementAuraZone
            && e.grants_pass_through_obstacles
            && active::is_effect_active(e, st)
            && active::is_in_scope(game, st, e, actor, at)
            && !active::unit_ignores_effect_due_to_immunity(game, st, e, actor)
    })
}

/// `MoveSequenceStep._get_effective_range`: the MOVEMENT_ZONE cap (it is always a movement action).
fn effective_range(game: &Game, st: &State, unit: EntityId, range: i32) -> i32 {
    let Some(loc) = st.pos[unit as usize] else {
        return range;
    };
    let mut max_range = range;
    for e in &st.active_effects {
        if e.effect_type != crate::engine::active::EffectType::MovementZone
            || !crate::engine::active::is_effect_active(e, st)
        {
            continue;
        }
        if !crate::engine::active::is_in_scope(game, st, e, unit, loc)
            || crate::engine::active::unit_ignores_effect_due_to_immunity(game, st, e, unit)
        {
            continue;
        }
        if let Some(m) = e.max_value {
            max_range = max_range.min(i32::from(m));
        }
    }
    max_range
}

/// Is there any mine on the board? (the 4 mine tokens, not all the entities)
pub(crate) fn mines_on_board(st: &State) -> bool {
    [TokenType::MineBlast, TokenType::MineDud]
        .into_iter()
        .any(|t| {
            st.token_pool[t as usize]
                .iter()
                .any(|m| st.pos[*m as usize].is_some())
        })
}

/// The destination tile stored in the context (Python stores a `Hex` or its dictionary).
pub(crate) fn ctx_hex(st: &State, k: Key) -> Option<crate::domain::board::Hex> {
    match st.ctx.get(k) {
        Some(Val::Hex(h)) => Some(*h),
        Some(v) if v.truthy() => not_ported!("key {k} with {v:?} where a tile was expected"),
        _ => None,
    }
}

/// Who displaces: `current_actor_id`; without it Python passes "system", which is not an entity.
fn displacing_actor(st: &State) -> EntityId {
    st.current_actor
        .unwrap_or_else(|| not_ported!("displacement with no one acting (\"system\")"))
}

/// `MoveUnitStep` (`steps/movement.py`). The defaults are Python's.
#[derive(Clone, Debug)]
pub struct MoveUnit {
    pub unit: UnitRef,
    pub destination_key: Key,
    /// `target_hex_arg`: takes precedence over `destination_key`.
    pub target_hex: Option<crate::domain::board::Hex>,
    pub range: i32,
    pub is_movement_action: bool,
    pub pass_through: bool,
    pub force_straight_line: bool,
    /// `crossed_obstacles_output_key`: stores the list of tiles passed through (without the arrival
    /// tile) that were obstacles, when the movement is in a straight line; empty in the others.
    pub crossed_obstacles_key: Option<Key>,
    /// `success_output_key`: `true` if the movement happened; the key is removed before each
    /// attempt (also when the step is skipped: `Step::on_skip`).
    pub success_key: Option<Key>,
    /// `mine_path_prechosen`: the copy that goes back to the stack after `MinePathChoiceStep`, which already
    /// chose the mines in `triggered_mine_ids`: does not detect again.
    pub mine_path_prechosen: bool,
}

impl Default for MoveUnit {
    fn default() -> MoveUnit {
        MoveUnit {
            unit: UnitRef::Actor,
            destination_key: Key::TargetHex,
            target_hex: None,
            range: 1,
            is_movement_action: false,
            pass_through: false,
            force_straight_line: false,
            crossed_obstacles_key: None,
            success_key: None,
            mine_path_prechosen: false,
        }
    }
}

impl MoveUnit {
    pub fn resolve(&self, base: &Base, game: &Game, st: &mut State) -> StepResult {
        if let Some(k) = self.success_key {
            st.ctx.remove(k);
        }
        let Some(unit) = self.unit.resolve(st) else {
            return StepResult::done();
        };
        let Some(dest) = self
            .target_hex
            .or_else(|| ctx_hex(st, self.destination_key))
        else {
            return StepResult::done();
        };
        let Some(start) = st.pos[unit as usize] else {
            return StepResult::done();
        };
        let Some(end) = game.board.tile_at(dest) else {
            not_ported!("MoveUnitStep to outside the board")
        };
        // `can_be_moved` and `can_move`. The MOVEMENT_ZONE distance is the topology's; without
        // topology, the geometric one (with topology the path already stops).
        let actor = st.current_actor.unwrap_or(unit);
        let distance = game.board.tile(start).hex.distance(dest) as i32;
        if !rules::can_be_displaced(game, st, unit, actor, DisplacementType::Move)
            || !rules::can_move(game, st, unit, distance, self.is_movement_action)
        {
            return StepResult::abort_if(!base.optional);
        }
        let mut valid = if start == end {
            self.range >= 0
        } else {
            rules::validate_movement_path(
                game,
                st,
                start,
                end,
                self.range,
                self.pass_through,
                None,
                Some(unit),
                None,
            )
        };
        if valid && self.force_straight_line {
            valid = [
                Filter::InStraightLine { origin: Some(unit) },
                Filter::StraightLinePath {
                    origin: Some(unit),
                    origin_key: None,
                    pass_through: self.pass_through,
                },
            ]
            .iter()
            .all(|f| f.bind(game, st).check(game, st, Cand::Tile(end)));
        }
        if !valid {
            return StepResult::done();
        }
        // Enemy mines: only a hero triggers them. With more than one path of different mines, the actor
        // chooses (`MinePathChoiceStep`) and this step goes back to the stack with the choice made.
        let mut mines: Vec<EntityId> = Vec::new();
        if self.mine_path_prechosen {
            mines = ctx_entities(st, Key::TriggeredMineIds);
        } else if start != end
            && let Some(team) = hero_team(game, st, unit)
            && mines_on_board(st)
            && rules::enemy_mine_on_board(game, st, team)
        {
            match self.mine_hits(game, st, (start, end), team, unit) {
                MineHits::Choose => {
                    let choice = Step::MinePathChoice {
                        destination_key: self.destination_key,
                        range: self.range,
                        unit,
                    };
                    let again = MoveUnit {
                        mine_path_prechosen: true,
                        ..self.clone()
                    };
                    return StepResult::then(vec![
                        choice.into(),
                        Frame {
                            base: base.clone(),
                            step: Step::MoveUnit(again),
                        },
                    ]);
                }
                MineHits::Hit(hit) => mines = hit,
            }
        }
        if let Some(k) = self.crossed_obstacles_key {
            let crossed = if self.force_straight_line {
                let between = game.board.tile(start).hex.line_to(dest).unwrap_or_default();
                let between = &between[..between.len().saturating_sub(1)];
                between
                    .iter()
                    .filter(|h| {
                        game.board
                            .tile_at(**h)
                            .is_some_and(|t| rules::is_obstacle_for_actor(game, st, t, Some(actor)))
                    })
                    .map(|h| Val::Hex(*h))
                    .collect()
            } else {
                Vec::new()
            };
            st.ctx.set(k, Val::List(crossed));
        }
        st.place(unit, end);
        if let Some(k) = self.success_key {
            st.ctx.set(k, Val::Bool(true));
        }
        let (from, range) = (game.board.tile(start).hex, self.range);
        st.emit(|| {
            GameEvent::new(EventType::UnitMoved)
                .actor(unit)
                .from(from)
                .to(dest)
                .meta("range", range)
        });
        if mines.is_empty() {
            return StepResult::done();
        }
        StepResult::then(vec![mine_trigger_step(st, mines, unit)])
    }

    /// The enemy mines this movement triggers (`MoveUnitStep`, "Mine detection"): in a straight
    /// line, those on the path (without the arrival tile); off it, those of the only possible path, or the
    /// choice among several.
    #[inline(never)]
    fn mine_hits(
        &self,
        game: &Game,
        st: &State,
        (start, end): (crate::domain::board::TileId, crate::domain::board::TileId),
        team: crate::domain::board::Team,
        unit: EntityId,
    ) -> MineHits {
        if self.force_straight_line {
            let hex = |t: crate::domain::board::TileId| game.board.tile(t).hex;
            let line = hex(start).line_to(hex(end)).unwrap_or_default();
            let hit = line[..line.len().saturating_sub(1)]
                .iter()
                .filter_map(|h| game.board.tile_at(*h))
                .filter(|t| rules::is_passable_token(st, *t))
                .filter_map(|t| st.occupant[t as usize])
                .filter(|m| {
                    st.entities[*m as usize].owner.is_some()
                        && rules::mine_is_enemy(game, st, *m, team, false)
                })
                .collect();
            return MineHits::Hit(hit);
        }
        let mut options = rules::mine_paths(game, st, start, end, self.range, team, unit);
        match options.len() {
            0 => MineHits::Hit(Vec::new()),
            1 => MineHits::Hit(options.swap_remove(0).mines),
            _ => MineHits::Choose,
        }
    }
}

/// What `MoveUnit::mine_hits` found.
enum MineHits {
    Hit(Vec<EntityId>),
    Choose,
}

/// `unit`'s team if it is a hero (only heroes trigger mines).
fn hero_team(game: &Game, st: &State, unit: EntityId) -> Option<crate::domain::board::Team> {
    st.hero_of(unit).map(|h| game.heroes[h as usize].team)
}

/// The units of the list stored in `key` (`triggered_mine_ids`).
fn ctx_entities(st: &State, key: Key) -> Vec<EntityId> {
    match st.ctx.get(key) {
        Some(Val::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                Val::Entity(e) => Some(*e),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Stores the usual keys (`triggered_mine_ids`, `mine_victim_id`) and gives the `TriggerMineStep`
/// of `mines` on `victim`.
fn mine_trigger_step(st: &mut State, mines: Vec<EntityId>, victim: EntityId) -> Frame {
    st.ctx.set(
        Key::TriggeredMineIds,
        Val::List(mines.iter().map(|m| Val::Entity(*m)).collect()),
    );
    st.ctx.set(Key::MineVictimId, Val::Entity(victim));
    Step::TriggerMine { mines, victim }.into()
}

/// `MinePathChoiceStep` (`steps/movement.py`): with more than one path of mines to the destination, the
/// actor chooses (by index) which mines to cross; the answer goes to `triggered_mine_ids`.
pub fn mine_path_choice(
    destination_key: Key,
    range: i32,
    unit: EntityId,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let none = |st: &mut State| {
        st.ctx.set(Key::TriggeredMineIds, Val::List(Vec::new()));
        StepResult::done()
    };
    let Some(dest) = ctx_hex(st, destination_key).and_then(|h| game.board.tile_at(h)) else {
        return none(st);
    };
    let (Some(team), Some(start)) = (hero_team(game, st, unit), st.pos[unit as usize]) else {
        return none(st);
    };
    let options = rules::mine_paths(game, st, start, dest, range, team, unit);
    if options.len() <= 1 {
        let mines = options.into_iter().next().map(|o| o.mines);
        st.ctx.set(
            Key::TriggeredMineIds,
            Val::List(
                mines
                    .unwrap_or_default()
                    .into_iter()
                    .map(Val::Entity)
                    .collect(),
            ),
        );
        return StepResult::done();
    }
    if let Some(Sel::Int(chosen)) = base.pending.take()
        && let Some(option) = usize::try_from(chosen).ok().and_then(|i| options.get(i))
    {
        st.ctx.set(
            Key::TriggeredMineIds,
            Val::List(option.mines.iter().map(|m| Val::Entity(*m)).collect()),
        );
        return StepResult::done();
    }
    let Some(actor) = st.actor_hero() else {
        not_ported!("MinePathChoiceStep with no actor");
    };
    let n = options.len();
    let info = options.iter().enumerate().map(|(i, o)| {
        OptionInfo::new(Prompt::with(
            "Path through {} mine(s)",
            &[V::Int(o.mines.len() as i32)],
        ))
        .meta(
            "metadata",
            V::MinePath {
                unit,
                dest,
                range: range.clamp(0, i32::from(u8::MAX)) as u8,
                option: i as u8,
            },
        )
    });
    st.ask(
        Request::new(
            ReqKind::SelectOption,
            Player::Hero(actor),
            "Choose which mines to move through",
            (0..n as i64).map(Sel::Int).collect(),
        )
        .live(st, |r| r.info(info)),
    )
}

/// `TriggerMineStep` (`steps/movement.py`): the mines leave the board (the explosive one gives the event
/// and a forced discard of the victim, which its owner makes immune to itself) and the reveal is an
/// undo boundary (`rollback_reanchor_pending`).
pub fn trigger_mine(mines: &[EntityId], game: &Game, st: &mut State) -> StepResult {
    if mines.is_empty() {
        return StepResult::done();
    }
    let mut blast_sources: Vec<Option<EntityId>> = Vec::new();
    for &mine in mines {
        let EntityKind::Token(token) = st.entities[mine as usize].kind else {
            continue;
        };
        let owner = st.entities[mine as usize].owner;
        let removed = super::markers::remove_token_from_board(st, mine);
        let is_blast = token == TokenType::MineBlast;
        if is_blast {
            blast_sources.push(owner.map(|h| st.hero_entity(h)));
        }
        if let Some((from, _)) = removed {
            let actor = st.current_actor;
            st.emit(|| {
                GameEvent::new(EventType::MineTriggered)
                    .actor(actor)
                    .target(mine)
                    .from(game.board.tile(from).hex)
                    .meta("token_type", token.name())
                    .meta("is_blast", is_blast)
            });
        }
    }
    st.ctx.set(Key::TriggeredMineIds, Val::List(Vec::new()));
    st.ctx.set(Key::RollbackReanchorPending, Val::Bool(true));
    StepResult::then(
        blast_sources
            .into_iter()
            .map(|immunity_source| {
                Step::ForceDiscard {
                    victim_key: Key::MineVictimId,
                    immunity_source,
                }
                .into()
            })
            .collect(),
    )
}

/// `MoveTowardTargetStep` (`steps/movement.py`): pulls the unit in a straight line to the tile of
/// `target_hex_key` until it is next to it (the tile closest to the target is not the target). With no straight
/// line, or already adjacent, does nothing. It is the card's selections that check the free path.
pub fn move_toward_target(
    target_hex_key: Key,
    unit: UnitRef,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(mover) = unit.resolve(st).map(|u| st.board_actor(u)) else {
        return StepResult::done();
    };
    let (Some(from), Some(target)) = (st.pos[mover as usize], ctx_hex(st, target_hex_key)) else {
        return StepResult::done();
    };
    let origin = game.board.tile(from).hex;
    // Off a straight line, `line_to` fails: nothing happens. The line goes from the origin (outside) to the target.
    let Some(path) = origin.line_to(target) else {
        return StepResult::done();
    };
    // The same reality (the split would block the pull).
    if !crate::engine::topology::are_connected(game, st, origin, target, &[mover]) {
        return StepResult::done();
    }
    if path.len() < 2 {
        return StepResult::done();
    }
    let dest = path[path.len() - 2];
    st.ctx.set(Key::TowardDest, Val::Hex(dest));
    StepResult::then(vec![
        MoveUnit {
            unit: UnitRef::Id(mover),
            destination_key: Key::TowardDest,
            range: origin.distance(dest) as i32,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
    ])
}

/// The path of a push with mines on the board: the mine lets the unit through, but it does not
/// land on one (the mines at the end of the path leave it and count as a collision). Returns the tiles, from
/// the starting one to the arrival one, and whether the push stopped before the end.
#[inline(never)]
fn push_path_with_mines(
    game: &Game,
    st: &State,
    (target, target_loc): (EntityId, crate::domain::board::TileId),
    dir: usize,
    distance: i32,
    ignore_obstacles: bool,
) -> (Vec<crate::domain::board::TileId>, bool) {
    let hex = |t: crate::domain::board::TileId| game.board.tile(t).hex;
    let blocked = |t| rules::is_obstacle_for_actor(game, st, t, st.current_actor.or(Some(target)));
    let mut path = vec![target_loc];
    let mut stopped = false;
    for _ in 0..distance {
        let prev = path[path.len() - 1];
        let Some(next) = game.board.tile_at(hex(prev).neighbor(dir)) else {
            stopped = true;
            break;
        };
        if !push_connected(game, st, (target, target_loc), prev, next) {
            stopped = true;
            break;
        }
        if blocked(next) {
            if rules::is_passable_token(st, next) || ignore_obstacles {
                path.push(next);
                continue;
            }
            stopped = true;
            break;
        }
        path.push(next);
    }
    let len = path.len();
    while path.len() > 1 && rules::is_passable_token(st, path[path.len() - 1]) {
        path.pop();
    }
    stopped |= path.len() != len;
    if ignore_obstacles {
        let len = path.len();
        while path.len() > 1 && blocked(path[path.len() - 1]) {
            path.pop();
        }
        stopped |= path.len() != len;
    }
    (path, stopped)
}

/// Each tile of the push must be in the reality of the starting tile and of the previous one: the
/// split line bridges, but no displacement crosses it (`are_connected` of
/// `PushUnitStep`, with the pushed unit in the query).
fn push_connected(
    game: &Game,
    st: &State,
    (target, start): (EntityId, crate::domain::board::TileId),
    prev: crate::domain::board::TileId,
    next: crate::domain::board::TileId,
) -> bool {
    let hex = |t: crate::domain::board::TileId| game.board.tile(t).hex;
    crate::engine::topology::are_connected(game, st, hex(start), hex(next), &[target])
        && crate::engine::topology::are_connected(game, st, hex(prev), hex(next), &[target])
}

/// The enemy mines the push crossed (the tiles in the middle of the path, without the starting and
/// arrival ones): only a pushed hero triggers them.
fn pushed_mines(
    game: &Game,
    st: &State,
    target: EntityId,
    path: &[crate::domain::board::TileId],
) -> Vec<EntityId> {
    let Some(team) = (path.len() > 1)
        .then(|| hero_team(game, st, target))
        .flatten()
    else {
        return Vec::new();
    };
    path[1..path.len() - 1]
        .iter()
        .filter(|t| rules::is_passable_token(st, **t))
        .filter_map(|t| st.occupant[*t as usize])
        .filter(|m| {
            st.entities[*m as usize].owner.is_some()
                && rules::mine_is_enemy(game, st, *m, team, false)
        })
        .collect()
}

/// `PushUnitStep` (`steps/movement.py`), without `source_hex`.
#[allow(clippy::too_many_arguments)]
pub fn push_unit(
    target_key: Key,
    distance_key: Option<Key>,
    distance: i32,
    collision_key: Option<Key>,
    source_key: Option<Key>,
    ignore_obstacles: bool,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(target) = st.ctx.entity(target_key) else {
        return StepResult::done();
    };
    let distance = match distance_key.and_then(|k| st.ctx.some(k)) {
        Some(Val::Int(n)) => *n as i32,
        Some(v) => not_ported!("push distance {v:?}"),
        None => distance,
    };
    let Some(target_loc) = st.pos[target as usize] else {
        return StepResult::done();
    };
    let source = source_key
        .and_then(|k| st.ctx.entity(k))
        .and_then(|s| st.position(s));
    let Some(src) = source.or_else(|| st.current_actor.and_then(|a| st.position(a))) else {
        return StepResult::done();
    };
    if src == target_loc {
        return StepResult::done();
    }
    if !rules::can_be_displaced(
        game,
        st,
        target,
        displacing_actor(st),
        DisplacementType::Push,
    ) {
        return StepResult::abort_if(!optional);
    }
    let hex = |t: crate::domain::board::TileId| game.board.tile(t).hex;
    let Some(dir) = hex(src).direction_to(hex(target_loc)) else {
        return StepResult::done();
    };
    let blocked = |t| rules::is_obstacle_for_actor(game, st, t, st.current_actor.or(Some(target)));
    // `end`: the last free tile of the path, where the unit stops (with `ignore_obstacles`, the
    // obstacles at the end of the path leave it). `was_stopped_by_obstacle`: stopped at the edge, at an
    // obstacle, or came back from obstacles at the end.
    let (mut path_end, mut end, mut pushed, mut collision) = (target_loc, target_loc, 0, false);
    let mut mines: Vec<EntityId> = Vec::new();
    if mines_on_board(st) {
        let (path, stopped) = push_path_with_mines(
            game,
            st,
            (target, target_loc),
            dir,
            distance,
            ignore_obstacles,
        );
        (end, pushed, collision) = (path[path.len() - 1], path.len() as i32 - 1, stopped);
        path_end = end;
        mines = pushed_mines(game, st, target, &path);
    } else {
        for step in 1..=distance {
            let Some(next) = game.board.tile_at(hex(path_end).neighbor(dir)) else {
                collision = true;
                break;
            };
            if !push_connected(game, st, (target, target_loc), path_end, next) {
                collision = true;
                break;
            }
            if !blocked(next) {
                end = next;
                pushed = step;
            } else if !ignore_obstacles {
                collision = true;
                break;
            }
            path_end = next;
        }
    }
    collision |= end != path_end;
    if end != target_loc {
        st.place(target, end);
    }
    if let Some(k) = collision_key {
        st.ctx.set(k, Val::Bool(collision));
    }
    st.ctx.set(Key::PushVictimId, Val::Entity(target));
    let is_token = matches!(st.entities[target as usize].kind, EntityKind::Token(_));
    let mut steps = Vec::new();
    if !mines.is_empty() {
        steps.push(mine_trigger_step(st, mines, target));
    }
    if !is_token {
        steps.push(
            Step::CheckPassiveAbilities {
                trigger: Trigger::AfterPush,
                hero: None,
            }
            .into(),
        );
    }
    let actor = st.current_actor;
    st.emit(|| {
        GameEvent::new(if is_token {
            EventType::TokenPushed
        } else {
            EventType::UnitPushed
        })
        .actor(actor)
        .target(target)
        .from(hex(target_loc))
        .to(hex(end))
        .meta("distance", pushed)
        .meta("collision", collision)
    });
    StepResult::then(steps)
}

/// `ResolvePreActionMovementStep` (`steps/movement.py`): with an active PRE_ACTION_MOVEMENT of the
/// hero (Misa's Focus, Discipline, Mastery), he may move before the action.
pub fn resolve_pre_action_movement(hero: HeroRef, st: &mut State) -> StepResult {
    let Some(unit) = hero.resolve(st).map(|h| st.hero_entity(h)) else {
        return StepResult::done();
    };
    let effect = st.active_effects.iter().find(|e| {
        e.effect_type == active::EffectType::PreActionMovement
            && e.source == unit
            && e.is_active
            && active::is_effect_active(e, st)
    });
    let Some(effect) = effect else {
        return StepResult::done();
    };
    // `effect.max_value or 1`.
    let range = effect.max_value.filter(|m| *m != 0).map_or(1, i32::from);
    let prompt = if range > 1 {
        "Pre-action movement (up to {} spaces)"
    } else {
        "Pre-action movement (up to {} space)"
    };
    let select = SelectStep::hex(
        Prompt::with(prompt, &[V::Int(range)]),
        Key::PreActionMoveHex,
        vec![
            Filter::Obstacle {
                is_obstacle: false,
                exclude: Some(unit),
                exclude_key: None,
            },
            Filter::MovementPath {
                range,
                unit: UnitRef::Id(unit),
                pass_through: false,
            },
        ],
    );
    let optional = |step: Step| Frame {
        base: Base {
            optional: true,
            ..Default::default()
        },
        step,
    };
    StepResult::then(vec![
        optional(select.into()),
        optional(Step::MoveUnit(MoveUnit {
            unit: UnitRef::Id(unit),
            destination_key: Key::PreActionMoveHex,
            range,
            ..Default::default()
        })),
    ])
}

/// `SwapUnitsStep` (`steps/movement.py`).
pub fn swap_units(
    unit_a: UnitRef,
    unit_b: UnitRef,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let (Some(unit_a), Some(b)) = (unit_a.given(st), unit_b.given(st)) else {
        return StepResult::done();
    };
    let (Some(loc_a), Some(loc_b)) = (st.pos[unit_a as usize], st.pos[b as usize]) else {
        return StepResult::done();
    };
    let actor = displacing_actor(st);
    if !rules::can_be_displaced(game, st, unit_a, actor, DisplacementType::Swap)
        || !rules::can_be_displaced(game, st, b, actor, DisplacementType::Swap)
    {
        return StepResult::abort_if(!optional);
    }
    st.remove(unit_a);
    st.remove(b);
    st.place(unit_a, loc_b);
    st.place(b, loc_a);
    st.emit(|| {
        GameEvent::new(EventType::UnitsSwapped)
            .actor(unit_a)
            .target(b)
            .from(game.board.tile(loc_a).hex)
            .to(game.board.tile(loc_b).hex)
    });
    StepResult::done()
}

/// `ResolveTurnStartHexStep` (`steps/movement.py`, Emmitt): publishes the tile the unit
/// was on at the turn change as the destination of a placement. The tile must be free: whoever never
/// left it occupies it, so "returning him" fails instead of doing nothing (aborts the action if the
/// step is mandatory).
#[inline(never)]
pub fn resolve_turn_start_hex(
    unit_key: Key,
    output_key: Key,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let fail = StepResult::abort_if(!optional);
    let Some(unit) = st.ctx.entity(unit_key) else {
        return fail;
    };
    let Some(tile) = crate::engine::filters::turn::start_position(st, unit) else {
        return fail;
    };
    if st.occupant[tile as usize].is_some() {
        return fail;
    }
    st.ctx.set(output_key, Val::Hex(game.board.tile(tile).hex));
    StepResult::done()
}

/// `CoDirectionalDragStep`: the partner's destination is his own plus the anchor's vector. Whoever is on the
/// anchor's path moves first, to clear the way. The anchor's tile was already validated by the selection's
/// `CoMoverValidHex`.
pub fn co_directional_drag(
    keys: [Key; 4],
    ignore_path_obstacles: bool,
    anchor_is_token: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let [anchor_key, partner_key, anchor_dest_key, partner_dest_key] = keys;
    let (Some(a), Some(p), Some(dest)) = (
        st.ctx.entity(anchor_key),
        st.ctx.entity(partner_key),
        ctx_hex(st, anchor_dest_key),
    ) else {
        return StepResult::done();
    };
    let (Some(at), Some(pt)) = (st.pos[a as usize], st.pos[p as usize]) else {
        return StepResult::done();
    };
    let (ah, ph) = (game.board.tile(at).hex, game.board.tile(pt).hex);
    let partner_dest = crate::domain::board::Hex::new(
        ph.q.wrapping_add(dest.q.wrapping_sub(ah.q)),
        ph.r.wrapping_add(dest.r.wrapping_sub(ah.r)),
    );
    let range = ah.distance(dest) as i32;
    st.ctx.set(partner_dest_key, Val::Hex(partner_dest));
    let unit_move = |unit: Key, destination_key: Key| -> Frame {
        MoveUnit {
            unit: UnitRef::Key(unit),
            destination_key,
            range,
            pass_through: ignore_path_obstacles,
            force_straight_line: true,
            ..Default::default()
        }
        .into()
    };
    let anchor_move = if anchor_is_token {
        crate::engine::steps::markers::MoveToken {
            pass_through: ignore_path_obstacles,
            force_straight_line: true,
            ..crate::engine::steps::markers::MoveToken::new(anchor_key, anchor_dest_key, range)
        }
        .into()
    } else {
        unit_move(anchor_key, anchor_dest_key)
    };
    let partner_move = unit_move(partner_key, partner_dest_key);
    let partner_first = ah.line_to(dest).is_some_and(|line| line.contains(&ph));
    StepResult::then(if partner_first {
        vec![partner_move, anchor_move]
    } else {
        vec![anchor_move, partner_move]
    })
}

/// `move_restrictions` (`steps/movement.py`): what the movement of the `steps` restricts, for a
/// repeat of the action to keep. Python's dictionary goes as a list of [field, true] pairs.
pub fn move_restrictions(steps: &[Frame]) -> Val {
    let mut found: Vec<&'static str> = Vec::new();
    for f in steps {
        if let Step::MoveSequence(m) = &f.step {
            for (name, on) in [
                ("force_straight_line", m.force_straight_line),
                ("force_full_distance", m.force_full_distance),
            ] {
                if on && !found.contains(&name) {
                    found.push(name);
                }
            }
        }
    }
    Val::List(
        found
            .into_iter()
            .map(|n| Val::List(vec![Val::Str(n), Val::Bool(true)]))
            .collect(),
    )
}

/// `DirectionalMoveUnitsStep` (`steps/movement.py`): the enemies of whoever acts in the radius move one
/// tile in the chosen direction, if able. All the movements come from the earlier snapshot: whoever moves
/// does not block the others, but whoever cannot move keeps blocking. Does not trigger a mine.
#[inline(never)]
pub fn directional_move_units(
    direction_key: Key,
    radius: i32,
    game: &Game,
    st: &mut State,
) -> StepResult {
    use crate::domain::board::TileId;
    let Some(direction) = st.ctx.some(direction_key).and_then(Val::int) else {
        return StepResult::done();
    };
    let direction = direction.rem_euclid(6) as usize;
    let Some(origin) = st.current_actor else {
        return StepResult::done();
    };
    let (Some(origin_tile), Some(origin_team)) = (st.tile_of(origin), st.team_of(game, origin))
    else {
        return StepResult::done();
    };
    let hex = |t: TileId| game.board.tile(t).hex;
    let origin_hex = hex(origin_tile);
    // `starts`: who can move one tile, in the order of the `entity_locations` keys.
    let mut starts: Vec<(EntityId, TileId)> = Vec::new();
    for unit in st.board_order() {
        let (Some(team), Some(at)) = (st.team_of(game, unit), st.pos[unit as usize]) else {
            continue;
        };
        if team == origin_team
            || crate::engine::topology::distance(game, st, origin_hex, hex(at), &[origin, unit])
                > radius
            || !Filter::Immunity
                .bind(game, st)
                .check(game, st, Cand::Entity(unit))
            || (active::has_type(st, active::EffectType::LosBlocker)
                && active::line_of_sight_blocked(game, st, origin, unit))
            || !rules::can_be_displaced(game, st, unit, origin, DisplacementType::Move)
            || !rules::can_move(game, st, unit, 1, false)
        {
            continue;
        }
        starts.push((unit, at));
    }
    let in_starts = |e: EntityId| starts.iter().any(|(s, _)| *s == e);
    let mut dests: Vec<(EntityId, TileId, TileId)> = Vec::new();
    for &(unit, at) in &starts {
        let Some(dest) = game.board.tile_at(hex(at).neighbor(direction)) else {
            continue;
        };
        if !crate::engine::topology::are_connected(game, st, hex(at), hex(dest), &[unit]) {
            continue;
        }
        if game.board.tile(dest).terrain {
            continue;
        }
        match st.occupant[dest as usize] {
            None if rules::is_obstacle_for_actor(game, st, dest, Some(origin)) => continue,
            Some(o) if !in_starts(o) => continue,
            _ => {}
        }
        dests.push((unit, at, dest));
    }
    // Whoever moves to the tile of someone who does not move does not move either (until it stabilizes).
    loop {
        let blocked = dests.iter().position(|(_, _, dest)| {
            st.occupant[*dest as usize]
                .is_some_and(|o| in_starts(o) && !dests.iter().any(|(m, _, _)| *m == o))
        });
        match blocked {
            Some(i) => {
                dests.remove(i);
            }
            None => break,
        }
    }
    if dests.is_empty() {
        return StepResult::done();
    }
    for (unit, _, _) in &dests {
        st.remove(*unit);
    }
    for &(unit, from, to) in &dests {
        st.place(unit, to);
        st.emit(|| {
            GameEvent::new(EventType::UnitMoved)
                .actor(unit)
                .from(hex(from))
                .to(hex(to))
                .meta("direction", direction as i32)
                .meta("simultaneous", true)
        });
    }
    StepResult::done()
}
