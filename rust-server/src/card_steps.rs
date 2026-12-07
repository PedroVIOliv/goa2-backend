//! Passos genéricos que os efeitos de carta pedem. Cada função é o `resolve` de uma classe
//! `*Step` do Python, com os mesmos campos e chaves de contexto; o comentário aponta o arquivo
//! da referência.

use crate::active::{self, DisplacementType, EffectType};
use crate::context::{Key, Val};
use crate::data::{Action, Trigger};
use crate::engine::{
    Base, CardRef, Choice, Frame, HeroRef, Player, ReqKind, Request, Sel, StepResult, UnitRef,
};
use crate::filters::{Cand, Filter};
use crate::not_ported;
use crate::rules;
use crate::state::{EntityId, EntityKind, Game, State, TokenType};
use crate::steps::{CardContainer, SelectStep, Step};
use crate::wire::{EventType, GameEvent, Prompt, V};

fn mines_on_board(st: &State) -> bool {
    st.entities.iter().zip(&st.pos).any(|(e, p)| {
        p.is_some()
            && matches!(
                e.kind,
                EntityKind::Token(TokenType::MineBlast | TokenType::MineDud)
            )
    })
}

/// A casa de destino guardada no contexto (o Python guarda `Hex` ou o dicionário dele).
fn ctx_hex(st: &State, k: Key) -> Option<crate::board::Hex> {
    match st.ctx.get(k) {
        Some(Val::Hex(h)) => Some(*h),
        Some(v) if v.truthy() => not_ported!("chave {k} com {v:?} no lugar de casa"),
        _ => None,
    }
}

/// Quem desloca: `current_actor_id`; sem ele o Python passa "system", que não é entidade.
fn displacing_actor(st: &State) -> EntityId {
    st.current_actor
        .unwrap_or_else(|| not_ported!("deslocamento sem quem age (\"system\")"))
}

/// `RecordHexStep` (`steps/utility.py`).
pub fn record_hex(unit_key: Key, output_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(t) = st.ctx.entity(unit_key).and_then(|u| st.pos[u as usize]) else {
        return StepResult::done();
    };
    st.ctx.set(output_key, Val::Hex(game.board.tile(t).hex));
    StepResult::done()
}

/// `MoveUnitStep` (`steps/movement.py`). Os padrões são os do Python.
#[derive(Clone, Debug)]
pub struct MoveUnit {
    pub unit: UnitRef,
    pub destination_key: Key,
    /// `target_hex_arg`: tem precedência sobre `destination_key`.
    pub target_hex: Option<crate::board::Hex>,
    pub range: i32,
    pub is_movement_action: bool,
    pub pass_through: bool,
    pub force_straight_line: bool,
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
        }
    }
}

impl MoveUnit {
    pub fn resolve(&self, base: &Base, game: &Game, st: &mut State) -> StepResult {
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
            not_ported!("MoveUnitStep para fora do tabuleiro")
        };
        // `can_be_moved` e `can_move`. A distância de MOVEMENT_ZONE é a da topologia; sem
        // topologia, a geométrica (com topologia o caminho já para).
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
            rules::validate_movement_path(game, st, start, end, self.range, self.pass_through)
        };
        if valid && self.force_straight_line {
            valid = [
                Filter::InStraightLine { origin: Some(unit) },
                Filter::StraightLinePath { origin: Some(unit) },
            ]
            .iter()
            .all(|f| f.bind(game, st).check(game, st, Cand::Tile(end)));
        }
        if !valid {
            return StepResult::done();
        }
        if mines_on_board(st) {
            not_ported!("MoveUnitStep com minas no tabuleiro");
        }
        st.place(unit, end);
        let (from, range) = (game.board.tile(start).hex, self.range);
        st.emit(|| {
            GameEvent::new(EventType::UnitMoved)
                .actor(unit)
                .from(from)
                .to(dest)
                .meta("range", range)
        });
        StepResult::done()
    }
}

/// `PushUnitStep` (`steps/movement.py`), com origem em quem age e sem `ignore_obstacles`.
pub fn push_unit(
    target_key: Key,
    distance_key: Option<Key>,
    distance: i32,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(target) = st.ctx.entity(target_key) else {
        return StepResult::done();
    };
    let distance = match distance_key.and_then(|k| st.ctx.some(k)) {
        Some(Val::Int(n)) => *n as i32,
        Some(v) => not_ported!("distância de empurrão {v:?}"),
        None => distance,
    };
    let Some(target_loc) = st.pos[target as usize] else {
        return StepResult::done();
    };
    let Some(src) = st.current_actor.and_then(|a| st.pos[a as usize]) else {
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
    let hex = |t: crate::board::TileId| game.board.tile(t).hex;
    let Some(dir) = hex(src).direction_to(hex(target_loc)) else {
        return StepResult::done();
    };
    if mines_on_board(st) {
        not_ported!("PushUnitStep com minas no tabuleiro");
    }
    if active::topology_active(st) {
        not_ported!("PushUnitStep com topologia");
    }
    let mut end = target_loc;
    // `was_stopped_by_obstacle`: parou na borda do tabuleiro ou num obstáculo.
    let (mut pushed, mut collision) = (0, false);
    for _ in 0..distance {
        let next = game.board.tile_at(hex(end).neighbor(dir));
        let free = next.filter(|n| {
            !rules::is_obstacle_for_actor(game, st, *n, st.current_actor.or(Some(target)))
        });
        let Some(next) = free else {
            collision = true;
            break;
        };
        end = next;
        pushed += 1;
    }
    if end != target_loc {
        st.place(target, end);
    }
    st.ctx.set(Key::PushVictimId, Val::Entity(target));
    let is_token = matches!(st.entities[target as usize].kind, EntityKind::Token(_));
    let mut steps = Vec::new();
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

/// `SwapUnitsStep` (`steps/movement.py`) com a primeira unidade fixa.
pub fn swap_units(
    unit_a: EntityId,
    unit_b_key: Key,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(b) = st.ctx.entity(unit_b_key) else {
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
    let adjacent = locs.is_some_and(|(a, b)| {
        let d = game.board.tile(a).hex.distance(game.board.tile(b).hex);
        if d == 1 && active::topology_active(st) {
            not_ported!("CheckAdjacencyStep com topologia");
        }
        d == 1
    });
    st.ctx.set(output_key, Val::Bool(adjacent));
    StepResult::done()
}

fn card_select(prompt: Prompt, output_key: Key) -> SelectStep {
    SelectStep::card(prompt, output_key, CardContainer::Hand)
}

/// `ForceDiscardStep` (`steps/cards.py`) sem `card_is_basic` nem `immunity_source_id`.
pub fn force_discard(victim_key: Key, st: &mut State) -> StepResult {
    let Some(victim) = st.ctx.entity(victim_key).and_then(|e| st.hero_of(e)) else {
        return StepResult::done();
    };
    if st.heroes[victim as usize].hand.is_empty() {
        return StepResult::done();
    }
    if active::has_type(st, EffectType::DiscardShield) {
        not_ported!("ForceDiscardStep com cartas-escudo (DISCARD_SHIELD)");
    }
    let prompt = Prompt::with("{}, select a card to discard.", &[V::Hero(victim)]);
    let select = SelectStep {
        context_hero: Some(HeroRef::Id(victim)),
        override_player: Some(HeroRef::Id(victim)),
        ..card_select(prompt, Key::CardToDiscard)
    };
    StepResult::then(vec![
        Step::Select(Box::new(select)).into(),
        Step::DiscardCard {
            card: CardRef::Key(Key::CardToDiscard),
            hero: HeroRef::Id(victim),
        }
        .into(),
    ])
}

/// `ForceDiscardOrDefeatStep` (`steps/cards.py`) sem `killer_id` nem `immunity_source_id`.
pub fn force_discard_or_defeat(victim_key: Key, st: &mut State) -> StepResult {
    let Some(victim_e) = st.ctx.entity(victim_key) else {
        return StepResult::done();
    };
    let Some(victim) = st.hero_of(victim_e) else {
        return StepResult::done();
    };
    if st.pos[victim_e as usize].is_none() {
        return StepResult::done();
    }
    if st.heroes[victim as usize].hand.is_empty() {
        return StepResult::then(vec![
            Step::DefeatUnit {
                victim: victim_e,
                killer: st.current_actor,
            }
            .into(),
        ]);
    }
    let prompt = Prompt::with(
        "{}, select a card to discard (or be Defeated).",
        &[V::Unit(victim_e)],
    );
    let select = SelectStep {
        context_hero: Some(HeroRef::Key(victim_key)),
        override_player: Some(HeroRef::Key(victim_key)),
        ..card_select(prompt, Key::CardToDiscard)
    };
    StepResult::then(vec![
        Step::Select(Box::new(select)).into(),
        Step::DiscardCard {
            card: CardRef::Key(Key::CardToDiscard),
            hero: HeroRef::Key(victim_key),
        }
        .into(),
    ])
}

/// O `operator` do `CheckContextConditionStep` (só os usados por efeitos portados).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Comparison {
    /// `"=="`
    Eq,
    /// `">="`
    Ge,
}

/// `CheckContextConditionStep` (`steps/utility.py`): guarda `True` ou `None`.
pub fn check_context_condition(
    input_key: Key,
    operator: Comparison,
    threshold: i64,
    output_key: Key,
    st: &mut State,
) -> StepResult {
    // Número do Python (`bool` também é `int`); o resto conta como 0.
    let value = match st.ctx.get(input_key) {
        Some(Val::Int(n)) => *n,
        Some(Val::Bool(b)) => *b as i64,
        _ => 0,
    };
    let result = match operator {
        Comparison::Eq => value == threshold,
        Comparison::Ge => value >= threshold,
    };
    st.ctx
        .set(output_key, if result { Val::Bool(true) } else { Val::None });
    StepResult::done()
}

/// `GainCoinsStep` (`steps/cards.py`) com valor fixo.
pub fn gain_coins(hero_key: Key, amount: u8, st: &mut State) -> StepResult {
    let Some(h) = st.ctx.entity(hero_key).and_then(|e| st.hero_of(e)) else {
        return StepResult::done();
    };
    let gold = &mut st.heroes[h as usize].gold;
    *gold = gold.saturating_add(amount);
    let actor = st.hero_entity(h);
    st.emit(|| {
        GameEvent::new(EventType::GoldGained)
            .actor(actor)
            .meta("amount", amount as i32)
            .meta("reason", "effect")
    });
    StepResult::done()
}

/// `MayRepeatNTimesStep`/`MayRepeatOnceStep` (`steps/utility.py`), perguntando sempre (`ask`).
#[derive(Clone, Debug)]
pub struct MayRepeat {
    pub steps_template: Vec<Frame>,
    /// O `prompt` do Python já com o fim que o passo acrescenta (" ({feitas}/{máximo} done)"):
    /// um `{}` para cada número.
    pub prompt: &'static str,
    pub max_repeats: u8,
    pub repeats_done: u8,
    pub lane_push_checked: bool,
}

impl MayRepeat {
    pub fn once(steps_template: Vec<Frame>) -> MayRepeat {
        MayRepeat {
            steps_template,
            prompt: "Repeat action? ({}/{} done)",
            max_repeats: 1,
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
        // `can_repeat_action`.
        if st.ctx.truthy(Key::RepeatedAction) {
            return StepResult::done();
        }
        if active::has_type(st, EffectType::RepeatPrevention) {
            not_ported!("can_repeat_action com REPEAT_PREVENTION");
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
            && !crate::probe::choice_does_something(game, st, &frame, Sel::Choice(Choice::Yes))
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
    let mut out = crate::steps::action_checks_before(act);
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
    out.extend(steps);
    out.push(
        Step::SetContextFlag {
            key: Key::RepeatedAction,
            value: Val::Bool(true),
        }
        .into(),
    );
    let action = crate::steps::CardAction {
        hero: h,
        card,
        action: act,
        value: val,
        is_primary,
    };
    out.extend(crate::steps::action_checks_after(game, st, action));
    out.push(
        Step::SetContextFlag {
            key: Key::RepeatedAction,
            value: Val::None,
        }
        .into(),
    );
    out
}

/// A carta da passiva: jogada pelo herói ou a ultimate dele (`OfferPassiveStep`,
/// `MarkPassiveUsedStep`).
pub fn passive_card(
    game: &Game,
    st: &State,
    h: u8,
    card: crate::state::CardId,
) -> Option<crate::state::CardId> {
    let played = st.heroes[h as usize]
        .played
        .iter()
        .flatten()
        .copied()
        .find(|c| *c == card);
    played.or_else(|| game.heroes[h as usize].ultimate.filter(|u| *u == card))
}

/// `OfferPassiveStep` (`steps/effects.py`), sem passiva concedida por efeito ativo.
#[derive(Copy, Clone, Debug)]
pub struct OfferPassive {
    pub card: crate::state::CardId,
    pub trigger: Trigger,
    pub is_optional: bool,
    /// Qual `PassiveConfig` do efeito da carta (o índice em `EffectInfo::passives`): é dele
    /// que sai o texto do pedido. O texto pronto aqui faria todo `Step` crescer.
    pub config: u8,
    /// O `hero_id` dado ao `CheckPassiveAbilitiesStep` (senão, quem age).
    pub hero: Option<u8>,
}

impl OfferPassive {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let OfferPassive {
            card,
            trigger,
            is_optional,
            config,
            hero,
        } = *self;
        let Some(h) = hero.or_else(|| st.actor_hero()) else {
            return StepResult::done();
        };
        let Some(c) = passive_card(game, st, h, card) else {
            return StepResult::done();
        };
        // `current_effect_id`: carta virada não tem efeito.
        let Some(info) = game.effect(c).filter(|_| !st.cards[c as usize].facedown) else {
            return StepResult::done();
        };
        let execute = |st: &State| {
            let steps = crate::effects::get_passive_steps(game, st, h, c, trigger);
            if steps.is_empty() {
                return StepResult::done();
            }
            let mut steps = steps;
            steps.push(Step::MarkPassiveUsed { card }.into());
            StepResult::then(steps)
        };
        if !is_optional {
            return execute(st);
        }
        if let Some(sel) = base.pending.take() {
            return if sel == Sel::Choice(Choice::Yes) {
                execute(st)
            } else {
                StepResult::done()
            };
        }
        // `config.prompt or f"Use {card.name} passive ability?"`.
        let prompt = match info.passives.get(config as usize) {
            Some(config) if !config.prompt.is_empty() => Prompt::new(&config.prompt),
            _ => Prompt::with("Use {} passive ability?", &[V::CardName(c)]),
        };
        st.ask(
            Request::new(
                ReqKind::ConfirmPassive,
                Player::Hero(h),
                prompt,
                vec![Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)],
            )
            .live(st, |r| {
                r.context("card_id", V::Card(card))
                    .context("card_name", V::CardName(c))
            }),
        )
    }
}

/// `_clear_steps` (`steps/cards.py`): `MultiSelectStep` das fichas a até 1 casa e
/// `ForEachStep` de `RemoveTokenStep`. Só o caso sem ficha ao lado está portado.
pub fn clear(hero: u8, game: &Game, st: &mut State) -> StepResult {
    if !st.has_board_presence(hero) {
        return StepResult::done();
    }
    let Some(o) = st.current_actor.and_then(|a| st.pos[a as usize]) else {
        not_ported!("limpar sem quem age no tabuleiro")
    };
    let near_token = st.entities.iter().zip(&st.pos).any(|(e, p)| {
        matches!(e.kind, EntityKind::Token(_))
            && p.is_some_and(|p| game.board.tile(p).hex.distance(game.board.tile(o).hex) <= 1)
    });
    if near_token {
        not_ported!("limpar com ficha ao lado (MultiSelectStep, RemoveTokenStep)");
    }
    st.ctx.set(Key::ClearTargets, Val::List(Vec::new()));
    StepResult::done()
}
