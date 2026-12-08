//! Passos utilitários: contexto, contagem, checagem e controle de fluxo. Referência:
//! `goa2/engine/steps/utility.py`.

use crate::data::Action;
use crate::domain::board::Hex;
use crate::domain::state::{EntityId, Game, State};
use crate::domain::wire::{Prompt, V};
use crate::engine::active::{self, EffectType};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Bound, Cand, Filter, UnitKind};
use crate::engine::rules;
use crate::engine::steps::{Step, TargetType, selection};
use crate::engine::topology;
use crate::engine::{Base, Choice, Frame, Player, ReqKind, Request, Sel, StepResult, UnitRef};
use crate::not_ported;

/// `RecordHexStep` (`steps/utility.py`).
pub fn record_hex(unit: UnitRef, output_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(t) = unit.given(st).and_then(|u| st.pos[u as usize]) else {
        return StepResult::done();
    };
    st.ctx.set(output_key, Val::Hex(game.board.tile(t).hex));
    StepResult::done()
}

/// `CheckAdjacencyStep` (`steps/utility.py`) com a primeira unidade fixa.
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
    // `are_adjacent`: ao lado e na mesma realidade.
    let adjacent = locs.is_some_and(|(a, b)| {
        let (a, b) = (game.board.tile(a).hex, game.board.tile(b).hex);
        a.distance(b) == 1 && topology::are_connected(game, st, a, b, &[])
    });
    st.ctx.set(output_key, Val::Bool(adjacent));
    StepResult::done()
}

/// O `operator` do `CheckContextConditionStep` e do `CheckDistanceStep`.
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

/// O resultado de uma checagem como o Python o guarda para o `active_if_key`: `True` ou `None`.
fn flag(result: bool) -> Val {
    if result { Val::Bool(true) } else { Val::None }
}

/// Um número do contexto como o Python o lê (`bool` também é `int`); o resto conta como 0.
fn ctx_number(st: &State, key: Key) -> i64 {
    match st.ctx.get(key) {
        Some(Val::Int(n)) => *n,
        Some(Val::Bool(b)) => *b as i64,
        _ => 0,
    }
}

/// `CheckContextConditionStep` (`steps/utility.py`): guarda `True` ou `None`.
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

/// `CountStep` e `CollectUnitsStep` (`steps/utility.py`): os candidatos que passam nos filtros,
/// sem pedir nada ao jogador. Os dois têm os mesmos campos; o `CountStep` guarda quantos são e,
/// por padrão, conta os imunes; o `CollectUnitsStep` guarda a lista e, por padrão, os tira.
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

    /// `CollectUnitsStep(filters=[...], output_key="...")`, já como passo.
    pub fn collect(filters: Vec<Filter>, output_key: Key) -> Step {
        Step::CollectUnits(Box::new(CountStep {
            skip_immunity_filter: false,
            ..CountStep::units(filters, output_key)
        }))
    }

    /// Os candidatos que passam em todos os filtros, na ordem do Python. Diferente do
    /// `SelectStep`, não consulta `can_be_targeted`.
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

    /// `CollectUnitsStep.resolve`: só unidades (e fichas); com casas a lista sai vazia.
    pub fn collect_units(&self, game: &Game, st: &mut State) -> StepResult {
        let units = match self.target {
            TargetType::Unit | TargetType::UnitOrToken => self.matching(game, st),
            _ => Vec::new(),
        };
        let ids = units.into_iter().map(|c| match c {
            Cand::Entity(e) => Val::Entity(e),
            _ => unreachable!("candidato de unidade"),
        });
        st.ctx.set(self.output_key, Val::List(ids.collect()));
        StepResult::done()
    }
}

/// `ForEachStep` (`steps/utility.py`): roda o modelo de passos uma vez para cada item de uma
/// lista do contexto, com o item em `item_key`.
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
        // `context.get(list_key, [])`: sem a chave, nada a percorrer.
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
            // Com itens por vir, o passo fica na pilha, debaixo dos passos deste item.
            unfinished: self.current_index < len,
            new_steps: self.steps_template.clone(),
            ..Default::default()
        }
    }
}

/// `CheckUnitOnBoardStep` (`steps/utility.py`): `True` se a unidade da chave ainda está no
/// tabuleiro, senão `None`.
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

/// `CheckUnitTypeStep` (`steps/utility.py`): guarda `True` ou `False`. `MINION` quer dizer "não
/// é herói", como no Python. Sem unidade na chave, `False`.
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

/// `CheckUnitFiltersStep` (`steps/utility.py`): a unidade da chave passa em todos os filtros?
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

/// `CheckDistanceStep` (`steps/utility.py`): compara a distância entre duas unidades.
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

/// `CheckZoneChangeStep` (`steps/utility.py`): `True` ou `None`, como o `active_if_key` lê.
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

/// `ComputeDistanceStep` (`steps/utility.py`): a distância da unidade (`unit`) até outra unidade
/// (`other`) ou até a casa de `hex_key`; 0 se faltar a unidade, a casa ou a posição.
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
        // Entre realidades separadas o Python guarda `math.inf`; aqui, o maior inteiro.
        Some((a, b)) => i64::from(topology::distance(game, st, a, b, &[])),
        None => 0,
    };
    st.ctx.set(output_key, Val::Int(distance));
    StepResult::done()
}

/// `ComputeHexStep` (`steps/utility.py`): a casa a `scale` passos atrás do alvo, na direção de
/// quem está na origem (`None`: quem age).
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
    // Fora de linha reta o Python divide o vetor por inteiro e o `Hex` recusa a soma (erro): as
    // cartas só chamam isto com o alvo em linha. Aqui o passo não guarda nada.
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

/// `CombineBooleanContextStep` (`steps/utility.py`): `and` é a operação `"AND"`; senão, `"OR"`.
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

/// `RecordTargetStep` (`steps/utility.py`): acrescenta o alvo da chave a uma lista do contexto.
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
        // A chave já guarda outra coisa: o Python não mexe.
        Some(other) => st.ctx.set(output_list_key, other),
    }
    StepResult::done()
}

/// `target_defeated_in_attack` (`steps/combat.py`): o alvo da chave foi derrotado desde que o
/// ataque dele começou? Com `by_actor`, só conta a derrota por quem age.
pub fn target_defeated_in_attack(st: &State, target_key: Key, by_actor: bool) -> bool {
    let target = st.ctx.entity(target_key);
    // `DEFEAT_MARKS_KEY`: onde o registro de derrotas estava quando o ataque desta chave começou.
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

/// `CheckTargetDefeatedStep` (`steps/combat.py`): guarda `target_defeated_in_attack` em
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

/// `ValidationService.can_repeat_action` (`validation_actions.py`) de `actor`: uma ação repetida
/// não se repete, e um REPEAT_PREVENTION no escopo do ator (Enfeeblement do Dodger) proíbe. O
/// herói de várias peças sem peça ligada vale por qualquer uma delas (`can_repeat_action_pieces`).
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

/// Algum REPEAT_PREVENTION cobre `check` (e a casa `at`) e barra quem age?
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

/// O herói de várias peças sem peça ligada (cada peça é um ator independente): pode repetir se
/// alguma peça no tabuleiro pode; só não pode se todas estão barradas. Os outros heróis, fora do
/// tabuleiro, não são barrados.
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

/// `ValidateRepeatStep` (`steps/utility.py`): `can_repeat_action` de quem age, e (`and_with_key`)
/// o valor da chave, em `output_key`. Sem quem aja, `False`.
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
    /// O `prompt` do Python já com o fim que o passo acrescenta (" ({feitas}/{máximo} done)"):
    /// um `{}` para cada número.
    pub prompt: &'static str,
    pub max_repeats: u8,
    /// `ask=False`: repete sem perguntar (o texto não dá escolha, ou a escolha já é a seleção
    /// opcional do próprio modelo).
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
            let new_steps = as_separate_action(game, st, self.steps_template.clone());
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
        // Repetição cuja primeira escolha não tem o que escolher não é oferecida.
        let frame = Frame {
            base: base.clone(),
            step: Step::MayRepeatOnce(Box::new(self.clone())),
        };
        if st.probe_depth <= 1
            && !crate::engine::probe::choice_does_something(
                game,
                st,
                &frame,
                Sel::Choice(Choice::Yes),
            )
        {
            return StepResult::done();
        }
        let Some(h) = st.hero_of(actor) else {
            not_ported!("MayRepeatOnceStep de quem não é herói")
        };
        st.ask(Request::new(
            ReqKind::SelectOption,
            Player::Hero(h),
            Prompt::with(
                self.prompt,
                &[
                    V::Int(self.repeats_done as i32),
                    V::Int(self.max_repeats as i32),
                ],
            ),
            vec![Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)],
        ))
    }
}

/// `_as_separate_action` (`steps/utility.py`): cada repetição é uma ação, com as passivas de
/// ação em volta (regras ≥ `SHARED_ACTION_LIFECYCLE`).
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

/// `CountAdjacentEnemiesStep`: `max(0, inimigos ao lado de quem age - subtract) * multiplier`
/// no contexto. Inimigo é herói ou lacaio do outro time (ficha não conta); sem topologia.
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
