//! Utility steps: context, counting, checking and flow control. Reference:
//! `goa2/engine/steps/utility.py`.

use crate::data::Action;
use crate::domain::board::Hex;
use crate::domain::rules_version;
use crate::domain::state::{EntityId, Game, State};
use crate::domain::wire::{Prompt, V};
use crate::engine::active::{self, EffectType};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Bound, Cand, Filter, UnitKind};
use crate::engine::rules;
use crate::engine::steps::{Step, TargetType, selection};
use crate::engine::topology;
use crate::engine::{
    Base, Choice, Disabled, DisabledReason, Frame, Player, ReqKind, Request, Sel, StepResult,
    UnitRef,
};
use crate::not_ported;

/// `RecordHexStep` (`steps/utility.py`).
pub fn record_hex(unit: UnitRef, output_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(t) = unit.given(st).and_then(|u| st.pos[u as usize]) else {
        return StepResult::done();
    };
    st.ctx.set(output_key, Val::Hex(game.board.tile(t).hex));
    StepResult::done()
}

/// `CheckAdjacencyStep` (`steps/utility.py`) with the first unit fixed.
pub fn check_adjacency(
    unit_a: EntityId,
    unit_b_key: Key,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let locs = st
        .ctx
        .entity(unit_b_key)
        .and_then(|b| Some((st.pos[unit_a as usize]?, st.pos[b as usize]?)));
    // `are_adjacent`: next to each other and in the same reality.
    let adjacent = locs.is_some_and(|(a, b)| {
        let (a, b) = (game.board.tile(a).hex, game.board.tile(b).hex);
        a.distance(b) == 1 && topology::are_connected(game, st, a, b, &[])
    });
    st.ctx.set(output_key, Val::Bool(adjacent));
    StepResult::done()
}

/// The `operator` of `CheckContextConditionStep` and `CheckDistanceStep`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Comparison {
    /// `"=="`
    Eq,
    /// `"!="`
    Ne,
    /// `">="`
    Ge,
    /// `">"`
    Gt,
    /// `"<="`
    Le,
    /// `"<"`
    Lt,
}

impl Comparison {
    pub fn holds(self, value: i64, threshold: i64) -> bool {
        match self {
            Comparison::Eq => value == threshold,
            Comparison::Ne => value != threshold,
            Comparison::Ge => value >= threshold,
            Comparison::Gt => value > threshold,
            Comparison::Le => value <= threshold,
            Comparison::Lt => value < threshold,
        }
    }
}

/// The result of a check as Python stores it for `active_if_key`: `True` or `None`.
fn flag(result: bool) -> Val {
    if result { Val::Bool(true) } else { Val::None }
}

/// A number from the context as Python reads it (`bool` is also `int`); the rest counts as 0.
fn ctx_number(st: &State, key: Key) -> i64 {
    match st.ctx.get(key) {
        Some(Val::Int(n)) => *n,
        Some(Val::Bool(b)) => *b as i64,
        _ => 0,
    }
}

/// `CheckContextConditionStep` (`steps/utility.py`): stores `True` or `None`.
pub fn check_context_condition(
    input_key: Key,
    operator: Comparison,
    threshold: i64,
    output_key: Key,
    st: &mut State,
) -> StepResult {
    let result = operator.holds(ctx_number(st, input_key), threshold);
    st.ctx.set(output_key, flag(result));
    StepResult::done()
}

/// `CountStep` and `CollectUnitsStep` (`steps/utility.py`): the candidates that pass the filters,
/// without asking the player anything. Both have the same fields; `CountStep` stores how many there are and,
/// by default, counts the immune; `CollectUnitsStep` stores the list and, by default, removes them.
#[derive(Clone, Debug)]
pub struct CountStep {
    pub target: TargetType,
    pub filters: Vec<Filter>,
    pub output_key: Key,
    pub skip_immunity_filter: bool,
    pub skip_self_filter: bool,
}

impl CountStep {
    /// `CountStep(target_type=TargetType.UNIT, filters=[...], output_key="...")`.
    pub fn units(filters: Vec<Filter>, output_key: Key) -> CountStep {
        CountStep {
            target: TargetType::Unit,
            filters,
            output_key,
            skip_immunity_filter: true,
            skip_self_filter: false,
        }
    }

    /// `CollectUnitsStep(filters=[...], output_key="...")`, already as a step.
    pub fn collect(filters: Vec<Filter>, output_key: Key) -> Step {
        Step::CollectUnits(Box::new(CountStep {
            skip_immunity_filter: false,
            ..CountStep::units(filters, output_key)
        }))
    }

    /// The candidates that pass all the filters, in Python's order. Unlike
    /// `SelectStep`, it does not consult `can_be_targeted`.
    fn matching(&self, game: &Game, st: &State) -> Vec<Cand> {
        let implied = selection::implied_filters(
            self.target,
            &self.filters,
            self.skip_self_filter,
            self.skip_immunity_filter,
        );
        let bound: Vec<Bound> = self
            .filters
            .iter()
            .chain(implied.iter().flatten())
            .map(|f| f.bind(game, st))
            .collect();
        let mut found = selection::board_candidates(self.target, game, st);
        found.retain(|c| bound.iter().all(|b| b.check(game, st, *c)));
        found
    }

    /// `CountStep.resolve`.
    pub fn count(&self, game: &Game, st: &mut State) -> StepResult {
        let n = self.matching(game, st).len();
        st.ctx.set(self.output_key, Val::Int(n as i64));
        StepResult::done()
    }

    /// `CollectUnitsStep.resolve`: only units (and tokens); with tiles the list comes out empty.
    pub fn collect_units(&self, game: &Game, st: &mut State) -> StepResult {
        let units = match self.target {
            TargetType::Unit | TargetType::UnitOrToken => self.matching(game, st),
            _ => Vec::new(),
        };
        let ids = units.into_iter().map(|c| match c {
            Cand::Entity(e) => Val::Entity(e),
            _ => unreachable!("unit candidate"),
        });
        st.ctx.set(self.output_key, Val::List(ids.collect()));
        StepResult::done()
    }
}

/// `ForEachStep` (`steps/utility.py`): runs the step template once for each item of a
/// context list, with the item in `item_key`.
#[derive(Clone, Debug)]
pub struct ForEach {
    pub list_key: Key,
    pub item_key: Key,
    pub steps_template: Vec<Frame>,
    pub current_index: usize,
}

impl ForEach {
    /// Na ordem do Python: `list_key`, `item_key`, `steps_template`.
    pub fn new(list_key: Key, item_key: Key, steps_template: Vec<Frame>) -> ForEach {
        ForEach {
            list_key,
            item_key,
            steps_template,
            current_index: 0,
        }
    }

    pub fn resolve(&mut self, st: &mut State) -> StepResult {
        // `context.get(list_key, [])`: with no key, nothing to walk.
        let (item, len) = match st.ctx.get(self.list_key) {
            Some(Val::List(items)) => (items.get(self.current_index).cloned(), items.len()),
            _ => (None, 0),
        };
        let Some(item) = item else {
            return StepResult::done();
        };
        st.ctx.set(self.item_key, item);
        self.current_index += 1;
        StepResult {
            // With items to come, the step stays on the stack, under this item's steps.
            unfinished: self.current_index < len,
            new_steps: self.steps_template.clone(),
            ..Default::default()
        }
    }
}

/// `CheckUnitOnBoardStep` (`steps/utility.py`): `True` if the key's unit is still on the
/// board, otherwise `None`.
pub fn check_unit_on_board(unit_key: Key, output_key: Key, st: &mut State) -> StepResult {
    let on_board = st
        .ctx
        .entity(unit_key)
        .is_some_and(|u| st.pos[u as usize].is_some());
    st.ctx.set(
        output_key,
        if on_board { Val::Bool(true) } else { Val::None },
    );
    StepResult::done()
}

/// `CheckUnitTypeStep` (`steps/utility.py`): stores `True` or `False`. `MINION` means "not
/// a hero", as in Python. With no unit in the key, `False`.
pub fn check_unit_type(
    unit: UnitRef,
    expected: UnitKind,
    output_key: Key,
    st: &mut State,
) -> StepResult {
    let result = unit.given(st).is_some_and(|u| {
        let is_hero = st.hero_of(u).is_some();
        match expected {
            UnitKind::Hero => is_hero,
            UnitKind::Minion => !is_hero,
            UnitKind::Token => false,
        }
    });
    st.ctx.set(output_key, Val::Bool(result));
    StepResult::done()
}

/// `CheckUnitFiltersStep` (`steps/utility.py`): does the key's unit pass all the filters?
pub fn check_unit_filters(
    unit_key: Key,
    filters: &[Filter],
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let result = st.ctx.entity(unit_key).is_some_and(|u| {
        filters
            .iter()
            .all(|f| f.bind(game, st).check(game, st, Cand::Entity(u)))
    });
    st.ctx.set(output_key, flag(result));
    StepResult::done()
}

/// `CheckDistanceStep` (`steps/utility.py`): compares the distance between two units.
pub fn check_distance(
    units: (UnitRef, UnitRef),
    operator: Comparison,
    threshold: i32,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let tile = |u: UnitRef| u.given(st).and_then(|e| st.pos[e as usize]);
    let result = tile(units.0).zip(tile(units.1)).is_some_and(|(a, b)| {
        let d = topology::distance(
            game,
            st,
            game.board.tile(a).hex,
            game.board.tile(b).hex,
            &[],
        );
        operator.holds(i64::from(d), i64::from(threshold))
    });
    st.ctx.set(output_key, flag(result));
    StepResult::done()
}

/// `CheckZoneChangeStep` (`steps/utility.py`): `True` or `None`, as `active_if_key` reads it.
pub fn check_zone_change(
    unit_key: Key,
    before_hex_key: Key,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let zone = |h: Hex| game.board.tile_at(h).and_then(|t| game.board.tile(t).zone);
    let before = crate::engine::steps::movement::ctx_hex(st, before_hex_key);
    let after = st
        .ctx
        .entity(unit_key)
        .zip(before)
        .and_then(|(u, b)| Some((b, game.board.tile(st.pos[u as usize]?).hex)));
    let changed = after.is_some_and(|(before, after)| zone(before) != zone(after));
    st.ctx.set(output_key, flag(changed));
    StepResult::done()
}

/// `ComputeDistanceStep` (`steps/utility.py`): the distance from the unit (`unit`) to another unit
/// (`other`) or to the tile of `hex_key`; 0 if the unit, the tile or the position is missing.
pub fn compute_distance(
    (unit, other): (UnitRef, UnitRef),
    hex_key: Option<Key>,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let tile_of = |u: UnitRef| {
        u.given(st)
            .and_then(|e| st.pos[e as usize])
            .map(|t| game.board.tile(t).hex)
    };
    let a = tile_of(unit);
    let b = match hex_key {
        Some(k) => crate::engine::steps::movement::ctx_hex(st, k),
        None => tile_of(other),
    };
    let distance = match a.zip(b) {
        // Between separate realities Python stores `math.inf`; here, the largest integer.
        Some((a, b)) => i64::from(topology::distance(game, st, a, b, &[])),
        None => 0,
    };
    st.ctx.set(output_key, Val::Int(distance));
    StepResult::done()
}

/// `ComputeHexStep` (`steps/utility.py`): the tile `scale` steps behind the target, in the direction of
/// whoever is at the origin (`None`: whoever acts).
pub fn compute_hex(
    origin_key: Option<Key>,
    target_key: Key,
    scale: i32,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let origin = match origin_key {
        Some(k) => st.ctx.entity(k),
        None => st.current_actor,
    };
    let hex = |e: Option<EntityId>| {
        e.and_then(|e| st.pos[e as usize])
            .map(|t| game.board.tile(t).hex)
    };
    let (Some(from), Some(to)) = (hex(origin), hex(st.ctx.entity(target_key))) else {
        return StepResult::done();
    };
    // Off a straight line Python divides the vector by an integer and `Hex` refuses the sum (error): the
    // cards only call this with the target in line. Here the step stores nothing.
    let Some(dir) = from.direction_to(to) else {
        return StepResult::done();
    };
    let (dq, dr) = crate::domain::board::DIRECTIONS[dir];
    let result = Hex::new(to.q + dq * scale as i8, to.r + dr * scale as i8);
    st.ctx.set(output_key, Val::Hex(result));
    StepResult::done()
}

/// `AddContextValueStep` (`steps/utility.py`).
pub fn add_context_value(key: Key, amount: i64, st: &mut State) -> StepResult {
    st.ctx.set(key, Val::Int(ctx_number(st, key) + amount));
    StepResult::done()
}

/// `CombineBooleanContextStep` (`steps/utility.py`): `and` is the operation `"AND"`; otherwise, `"OR"`.
pub fn combine_boolean_context(
    keys: (Key, Key),
    output_key: Key,
    and: bool,
    st: &mut State,
) -> StepResult {
    let (a, b) = (st.ctx.truthy(keys.0), st.ctx.truthy(keys.1));
    let result = if and { a && b } else { a || b };
    st.ctx.set(output_key, Val::Bool(result));
    StepResult::done()
}

/// `RecordTargetStep` (`steps/utility.py`): appends the key's target to a context list.
pub fn record_target(input_key: Key, output_list_key: Key, st: &mut State) -> StepResult {
    let Some(target) = st.ctx.get(input_key).filter(|v| v.truthy()).cloned() else {
        return StepResult::done();
    };
    match st.ctx.remove(output_list_key) {
        None => st.ctx.set(output_list_key, Val::List(vec![target])),
        Some(Val::List(mut list)) => {
            list.push(target);
            st.ctx.set(output_list_key, Val::List(list));
        }
        // The key already stores something else: Python does not touch it.
        Some(other) => st.ctx.set(output_list_key, other),
    }
    StepResult::done()
}

/// `target_defeated_in_attack` (`steps/combat.py`): was the key's target defeated since its
/// attack began? With `by_actor`, it only counts a defeat by whoever acts.
pub fn target_defeated_in_attack(st: &State, target_key: Key, by_actor: bool) -> bool {
    let target = st.ctx.entity(target_key);
    // `DEFEAT_MARKS_KEY`: where the defeat record was when this key's attack began.
    let mark = match st.ctx.get(Key::DefeatMarks) {
        Some(Val::List(marks)) => marks.iter().find_map(|m| match m {
            Val::List(pair) if pair[0] == Val::Key(target_key) => pair[1].int(),
            _ => None,
        }),
        _ => None,
    };
    match (target, mark, st.ctx.get(Key::DefeatLog)) {
        (Some(target), Some(mark), Some(Val::List(log))) => {
            log.iter().skip(mark as usize).any(|entry| {
                let Val::List(pair) = entry else { return false };
                pair[0] == Val::Entity(target)
                    && (!by_actor || (pair[1] != Val::None && pair[1].entity() == st.current_actor))
            })
        }
        _ => false,
    }
}

/// `CheckTargetDefeatedStep` (`steps/combat.py`): stores `target_defeated_in_attack` in
/// `output_key`.
pub fn check_target_defeated(
    target_key: Key,
    output_key: Key,
    by_actor: bool,
    st: &mut State,
) -> StepResult {
    let defeated = target_defeated_in_attack(st, target_key, by_actor);
    st.ctx.set(output_key, Val::Bool(defeated));
    StepResult::done()
}

/// `ValidationService.can_repeat_action` (`validation_actions.py`) of `actor`: a repeated action
/// is not repeated, and a REPEAT_PREVENTION in the actor's scope (Dodger's Enfeeblement) forbids it. The
/// multi-piece hero with no bound piece counts for any of them (`can_repeat_action_pieces`).
pub fn can_repeat_action(game: &Game, st: &State, actor: EntityId) -> bool {
    if st.ctx.truthy(Key::RepeatedAction) {
        return false;
    }
    if !active::has_type(st, EffectType::RepeatPrevention) {
        return true;
    }
    let Some(at) = st.position(actor) else {
        return can_repeat_action_pieces(game, st, actor);
    };
    !repeat_blocked_at(game, st, actor, at)
}

/// Does some REPEAT_PREVENTION cover `check` (and the tile `at`) and bar whoever acts?
fn repeat_blocked_at(
    game: &Game,
    st: &State,
    check: EntityId,
    at: crate::domain::board::TileId,
) -> bool {
    st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::RepeatPrevention
            && active::is_effect_active(e, st)
            && active::is_in_scope(game, st, e, check, at)
            && !active::unit_ignores_effect_due_to_immunity(game, st, e, check)
            && active::actor_blocked_by_effect(game, st, e, Some(check))
    })
}

/// The multi-piece hero with no bound piece (each piece is an independent actor): can repeat if
/// some piece on the board can; only cannot if all are barred. The other heroes, off the
/// board, are not barred.
#[inline(never)]
fn can_repeat_action_pieces(game: &Game, st: &State, actor: EntityId) -> bool {
    let Some(h) = st.hero_of(actor) else {
        return true;
    };
    let mut blocked_any = false;
    for p in st.piece_ids(game, h) {
        let Some(at) = st.pos[p as usize] else {
            continue;
        };
        if !repeat_blocked_at(game, st, p, at) {
            return true;
        }
        blocked_any = true;
    }
    !blocked_any
}

/// `ValidateRepeatStep` (`steps/utility.py`): `can_repeat_action` of whoever acts, and (`and_with_key`)
/// the key's value, in `output_key`. With nobody acting, `False`.
pub fn validate_repeat(
    and_with_key: Option<Key>,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let val = match st.current_actor {
        Some(actor) if can_repeat_action(game, st, actor) => match and_with_key {
            Some(k) => st.ctx.get(k).cloned().unwrap_or(Val::Bool(false)),
            None => Val::Bool(true),
        },
        _ => Val::Bool(false),
    };
    st.ctx.set(output_key, val);
    StepResult::done()
}

/// `MayRepeatNTimesStep`/`MayRepeatOnceStep` (`steps/utility.py`).
#[derive(Clone, Debug)]
pub struct MayRepeat {
    pub steps_template: Vec<Frame>,
    /// Python's `prompt` already with the ending the step adds (" ({done}/{maximum} done)"):
    /// one `{}` for each number.
    pub prompt: &'static str,
    pub max_repeats: u8,
    /// `ask=False`: repeats without asking (the text gives no choice, or the choice is already the model's
    /// own optional selection).
    pub ask: bool,
    pub repeats_done: u8,
    pub lane_push_checked: bool,
}

impl MayRepeat {
    /// `MayRepeatOnceStep(steps_template=[...])`.
    pub fn once(steps_template: Vec<Frame>) -> MayRepeat {
        MayRepeat::times(1, steps_template)
    }

    /// `MayRepeatNTimesStep(max_repeats=n, steps_template=[...])`.
    pub fn times(max_repeats: u8, steps_template: Vec<Frame>) -> MayRepeat {
        MayRepeat {
            steps_template,
            prompt: "Repeat action? ({}/{} done)",
            max_repeats,
            ask: true,
            repeats_done: 0,
            lane_push_checked: false,
        }
    }

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        if self.repeats_done >= self.max_repeats {
            return StepResult::done();
        }
        let Some(actor) = st.current_actor else {
            return StepResult::done();
        };
        if !st.battle_zones.is_empty() && !self.lane_push_checked {
            self.lane_push_checked = true;
            return StepResult {
                unfinished: true,
                new_steps: vec![Step::CheckLanePush.into()],
                ..Default::default()
            };
        }
        if !can_repeat_action(game, st, actor) {
            return StepResult::done();
        }
        if !self.ask {
            base.pending = Some(Sel::Choice(Choice::Yes));
        }
        if let Some(sel) = base.pending.take() {
            if sel != Sel::Choice(Choice::Yes) {
                return StepResult::done();
            }
            self.repeats_done += 1;
            // Before `SHARED_ACTION_LIFECYCLE` a repeat is the template alone, not an action of its own.
            let mut new_steps = self.steps_template.clone();
            if game.rules_since(rules_version::SHARED_ACTION_LIFECYCLE) {
                new_steps = as_separate_action(game, st, new_steps);
            }
            if self.repeats_done < self.max_repeats {
                self.lane_push_checked = false;
                return StepResult {
                    unfinished: true,
                    new_steps,
                    ..Default::default()
                };
            }
            return StepResult::then(new_steps);
        }
        let Some(h) = st.hero_of(actor) else {
            not_ported!("MayRepeatOnceStep of a non-hero")
        };
        // Production always asks. A seat with the offer filter on is asked "no" only, and the question is
        // forced, when the repeat's first choice has nothing to choose (the fork did not ask it).
        // A human seat (`probe::marks`) is asked YES/NO as production asks it, with the YES disabled.
        let mut marks = false;
        let idle = st.probe_depth <= 1 && crate::engine::probe::narrows(game, st, h) && {
            marks = crate::engine::probe::marks(game, st, h);
            let frame = Frame {
                base: base.clone(),
                step: Step::MayRepeatOnce(Box::new(self.clone())),
            };
            let does = |st: &State| {
                crate::engine::probe::choice_does_something(
                    game,
                    st,
                    &frame,
                    Sel::Choice(Choice::Yes),
                )
            };
            !if marks {
                crate::engine::probe::marking(st, does)
            } else {
                does(st)
            }
        };
        let options = if idle && !marks {
            vec![Sel::Choice(Choice::No)]
        } else {
            vec![Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)]
        };
        let disabled = if idle && marks {
            vec![Disabled {
                option: Sel::Choice(Choice::Yes),
                reason: DisabledReason::NothingToRepeat,
            }]
        } else {
            Vec::new()
        };
        let request = Request::new(
            ReqKind::SelectOption,
            Player::Hero(h),
            Prompt::with(
                self.prompt,
                &[
                    V::Int(self.repeats_done as i32),
                    V::Int(self.max_repeats as i32),
                ],
            ),
            options,
        )
        .disabled(disabled);
        // Forced only for a bot: a human seat is never forced.
        let forced = idle && crate::engine::probe::bot_only(game, st, h);
        st.ask(if forced { request.forced() } else { request })
    }
}

/// `_as_separate_action` (`steps/utility.py`): each repeat is an action, with the action
/// passives around it (rules >= `SHARED_ACTION_LIFECYCLE`).
fn as_separate_action(game: &Game, st: &State, steps: Vec<Frame>) -> Vec<Frame> {
    let act = match st.ctx.some(Key::CurrentActionType) {
        Some(Val::Action(a)) => Some(*a),
        _ => None,
    };
    let mut out = crate::engine::steps::cards::action_checks_before(act);
    let hero = st.actor_hero();
    let card = match (hero, st.ctx.some(Key::CurrentCardId)) {
        (Some(h), Some(Val::Card(c))) => {
            let hs = &st.heroes[h as usize];
            hs.current
                .into_iter()
                .chain(hs.played.iter().flatten().copied())
                .chain(hs.discard.iter().copied())
                .find(|x| x == c)
        }
        _ => None,
    };
    let (Some(act), Some(card), Some(h)) = (act, card, hero) else {
        out.extend(steps);
        return out;
    };
    let primary = rules::current_primary(game, st, card);
    let is_primary =
        primary == Some(act) || (primary == Some(Action::DefenseSkill) && act == Action::Skill);
    let val = if is_primary {
        crate::effects::compute_card_stats(game, st, st.hero_entity(h), card).primary_value
    } else {
        0
    };
    let restrictions = crate::engine::steps::movement::move_restrictions(&steps);
    out.extend(steps);
    out.push(
        Step::SetContextFlag {
            key: Key::RepeatedAction,
            value: Val::Bool(true),
        }
        .into(),
    );
    let action = crate::engine::steps::cards::CardAction {
        hero: h,
        card,
        action: act,
        value: val,
        is_primary,
    };
    out.extend(crate::engine::steps::cards::action_checks_after(
        game,
        st,
        action,
        restrictions,
    ));
    out.push(
        Step::SetContextFlag {
            key: Key::RepeatedAction,
            value: Val::None,
        }
        .into(),
    );
    out
}

/// `CountAdjacentEnemiesStep`: `max(0, enemies next to whoever acts - subtract) * multiplier`
/// in the context. An enemy is a hero or minion of the other team (a token does not count); without topology.
pub fn count_adjacent_enemies(
    output_key: Key,
    multiplier: i32,
    subtract: i32,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let count = st
        .current_actor
        .and_then(|a| Some((st.team_of(game, a)?, st.pos[a as usize]?)))
        .map_or(0, |(team, t)| {
            game.board.neighbors[t as usize]
                .iter()
                .flatten()
                .filter_map(|n| st.occupant[*n as usize])
                .filter(|o| st.team_of(game, *o).is_some_and(|other| other != team))
                .count() as i32
        });
    let bonus = (count - subtract).max(0) * multiplier;
    st.ctx.set(output_key, Val::Int(bonus as i64));
    StepResult::done()
}
