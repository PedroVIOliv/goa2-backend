//! Os passos. Cada variante de `Step` é uma classe `*Step` do Python, com o mesmo nome e os
//! mesmos campos; o comentário de cada uma aponta o arquivo da referência.

use crate::card_steps::MoveUnit;
use crate::context::{Key, Val};
use crate::data::{Action, CardState, Color, Stat, Trigger};
use crate::effects;
use crate::engine::{
    Base, CardRef, Choice, Frame, HeroRef, OptionInfo, Player, ReqKind, Request, Sel, StepResult,
    UnitRef,
};
use crate::filters::{Cand, Filter};
use crate::not_ported;
use crate::rules;
use crate::state::{CardId, EntityId, Game, State};
use crate::wire::{EventType, GameEvent, Prompt, V};

/// `TargetType` da referência.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TargetType {
    Unit,
    UnitOrToken,
    Hex,
    Card,
    Number,
}

/// `CardContainerType` (`domain/models/enums.py`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardContainer {
    Hand,
    Played,
    Discard,
    Deck,
}

/// `SelectStep` (`steps/selection.py`). Os filtros de propriedade de carta entram quando um
/// efeito portado precisar deles.
#[derive(Clone, Debug)]
pub struct SelectStep {
    pub target: TargetType,
    pub prompt: Prompt,
    pub output_key: Key,
    pub filters: Vec<Filter>,
    pub auto_select_if_one: bool,
    pub skip_self_filter: bool,
    pub skip_immunity_filter: bool,
    /// `number_options`, cada número com o seu `number_labels` (`""`: sem rótulo). Com rótulos,
    /// cada número é ensaiado antes de ser oferecido.
    pub number_options: Vec<(i64, &'static str)>,
    pub card_container: CardContainer,
    /// `context_hero_id`/`context_hero_key`: de quem são as cartas (sem ele, de quem responde).
    pub context_hero: Option<HeroRef>,
    /// `override_player_id`/`override_player_key`: quem responde (sem ele, quem age).
    pub override_player: Option<HeroRef>,
}

impl SelectStep {
    /// Na ordem do Python: `target_type`, `prompt`, `output_key`, `filters`.
    pub fn new(
        target: TargetType,
        prompt: impl Into<Prompt>,
        output_key: Key,
        filters: Vec<Filter>,
    ) -> SelectStep {
        SelectStep {
            target,
            prompt: prompt.into(),
            output_key,
            filters,
            auto_select_if_one: false,
            skip_self_filter: false,
            skip_immunity_filter: false,
            number_options: Vec::new(),
            card_container: CardContainer::Hand,
            context_hero: None,
            override_player: None,
        }
    }

    pub fn hex(prompt: impl Into<Prompt>, output_key: Key, filters: Vec<Filter>) -> SelectStep {
        SelectStep::new(TargetType::Hex, prompt, output_key, filters)
    }

    pub fn unit(prompt: impl Into<Prompt>, output_key: Key, filters: Vec<Filter>) -> SelectStep {
        SelectStep::new(TargetType::Unit, prompt, output_key, filters)
    }

    /// Número com rótulos: `number_options` e `number_labels` num par (número, texto) por opção.
    pub fn number(
        prompt: impl Into<Prompt>,
        output_key: Key,
        labelled: &[(i64, &'static str)],
    ) -> SelectStep {
        SelectStep {
            number_options: labelled.to_vec(),
            ..SelectStep::new(TargetType::Number, prompt, output_key, Vec::new())
        }
    }

    /// Carta, sem filtros de propriedade de carta.
    pub fn card(
        prompt: impl Into<Prompt>,
        output_key: Key,
        card_container: CardContainer,
    ) -> SelectStep {
        SelectStep {
            card_container,
            ..SelectStep::new(TargetType::Card, prompt, output_key, Vec::new())
        }
    }

    /// `_get_effective_filters`: os filtros que a seleção de unidade acrescenta aos da carta
    /// (exclui quem age e os imunes), se a carta já não os trouxe.
    fn implied_filters(&self) -> Vec<Filter> {
        let mut extra = Vec::new();
        if matches!(self.target, TargetType::Unit | TargetType::UnitOrToken) {
            let has = |pred: fn(&Filter) -> bool| self.filters.iter().any(pred);
            let excludes_self = |f: &Filter| {
                matches!(
                    f,
                    Filter::ExcludeIdentity {
                        exclude_self: true,
                        ..
                    }
                )
            };
            if !self.skip_self_filter && !has(excludes_self) {
                extra.push(Filter::ExcludeIdentity {
                    exclude_self: true,
                    exclude_keys: Vec::new(),
                });
            }
            if !self.skip_immunity_filter && !has(|f| matches!(f, Filter::Immunity)) {
                extra.push(Filter::Immunity);
            }
        }
        extra
    }

    fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        // Quem responde: quem age, ou o `override_player_id(_key)`.
        let actor_e = match self.override_player {
            Some(HeroRef::Id(h)) => Some(st.hero_entity(h)),
            Some(HeroRef::Key(k)) => st.ctx.entity(k).or(st.current_actor),
            None => st.current_actor,
        };
        let Some(actor) = actor_e.and_then(|e| st.hero_of(e)) else {
            not_ported!("SelectStep sem herói agindo")
        };
        let on_board_kind = |e: EntityId, tokens: bool| match st.entities[e as usize].kind {
            crate::state::EntityKind::Token(crate::state::TokenType::Illusion) if !tokens => {
                not_ported!("SelectStep de unidade com ilusão")
            }
            crate::state::EntityKind::Token(_) => tokens,
            _ => true,
        };
        let candidates: Vec<Cand> = match self.target {
            // Na ordem do Python: `board.tiles` e `entity_locations` são dicionários.
            TargetType::Hex => game
                .board
                .py_order
                .iter()
                .copied()
                .map(Cand::Tile)
                .collect(),
            TargetType::Unit | TargetType::UnitOrToken => st
                .board_order()
                .into_iter()
                .filter(|e| on_board_kind(*e, self.target == TargetType::UnitOrToken))
                .map(Cand::Entity)
                .collect(),
            TargetType::Number => self.number_options.iter().map(|n| Cand::Num(n.0)).collect(),
            TargetType::Card => {
                let hero = self
                    .context_hero
                    .and_then(|h| h.resolve(st))
                    .unwrap_or(actor);
                let h = &st.heroes[hero as usize];
                let list = match self.card_container {
                    CardContainer::Hand => &h.hand,
                    CardContainer::Discard => &h.discard,
                    c => not_ported!("SelectStep de carta em {c:?}"),
                };
                // Virada para baixo no descarte, a carta perdeu a identidade (sem `include_facedown`).
                let in_discard = self.card_container == CardContainer::Discard;
                list.iter()
                    .copied()
                    .filter(|c| {
                        let ci = st.cards[*c as usize];
                        !(in_discard
                            && ci.facedown
                            && matches!(ci.state, CardState::Discard | CardState::Resolved))
                    })
                    .map(Cand::Card)
                    .collect()
            }
        };
        let implied = self.implied_filters();
        let bound: Vec<(bool, crate::filters::Bound)> = self
            .filters
            .iter()
            .chain(&implied)
            .map(|f| (f.is_range(), f.bind(game, st)))
            .collect();
        let valid: Vec<Cand> = candidates
            .into_iter()
            .filter(|c| {
                bound
                    .iter()
                    .filter(|b| b.0)
                    .all(|b| b.1.check(game, st, *c))
            })
            .filter(|c| match c {
                // `can_be_targeted`, só para unidades: os dois no tabuleiro e nada bloqueando a visão.
                Cand::Entity(e)
                    if !matches!(
                        st.entities[*e as usize].kind,
                        crate::state::EntityKind::Token(_)
                    ) =>
                {
                    if crate::active::has_type(st, crate::active::EffectType::LosBlocker) {
                        not_ported!("can_be_targeted com LOS_BLOCKER");
                    }
                    actor_e.is_some_and(|a| st.pos[a as usize].is_some())
                        && st.pos[*e as usize].is_some()
                }
                _ => true,
            })
            .filter(|c| {
                bound
                    .iter()
                    .filter(|b| !b.0)
                    .all(|b| b.1.check(game, st, *c))
            })
            .collect();
        let mandatory = !base.optional;
        if valid.is_empty() {
            if mandatory {
                return StepResult::abort();
            }
            st.ctx.remove(self.output_key);
            return StepResult::done();
        }
        let value = |c: Cand| match c {
            Cand::Tile(t) => Val::Hex(game.board.tile(t).hex),
            Cand::Entity(e) => Val::Entity(e),
            Cand::Card(c) => Val::Card(c),
            Cand::Num(n) => Val::Int(n),
        };
        if self.auto_select_if_one && valid.len() == 1 && mandatory {
            st.ctx.set(self.output_key, value(valid[0]));
            base.pending = None;
            return StepResult::done();
        }
        if let Some(sel) = base.pending {
            if sel == Sel::Choice(Choice::Skip) && !mandatory {
                st.ctx.remove(self.output_key);
                base.pending = None;
                return StepResult::done();
            }
            let chosen = match sel {
                Sel::Hex(h) => game.board.tile_at(h).map(Cand::Tile),
                Sel::Entity(e) => Some(Cand::Entity(e)),
                Sel::Card(c) => Some(Cand::Card(c)),
                Sel::Int(n) => Some(Cand::Num(n)),
                _ => None,
            };
            if let Some(c) = chosen.filter(|c| valid.contains(c)) {
                st.ctx.set(self.output_key, value(c));
                base.pending = None;
                return StepResult::done();
            }
        }
        let mut offered = valid.clone();
        let labelled = self.target == TargetType::Number
            && self.number_options.iter().any(|n| !n.1.is_empty());
        if labelled && valid.len() > 1 && st.probe_depth <= 2 {
            // "Escolha um": modo que pararia por falta de alvo antes de qualquer coisa não é
            // oferecido; dentro de um ensaio basta saber se algum modo faz algo.
            let frame = Frame {
                base: base.clone(),
                step: Step::Select(Box::new(self.clone())),
            };
            let does = |c: &Cand| {
                let Cand::Num(n) = c else { unreachable!() };
                crate::probe::choice_does_something_from(game, st, &frame, Sel::Int(*n), Some(0))
            };
            let useful: Vec<Cand> = if st.probe_depth > 0 {
                valid
                    .iter()
                    .find(|c| does(c))
                    .into_iter()
                    .copied()
                    .collect()
            } else {
                valid.iter().filter(|c| does(c)).copied().collect()
            };
            if useful.is_empty() && st.probe_depth > 0 {
                return StepResult::abort();
            }
            if !useful.is_empty() {
                offered = useful;
            }
        }
        let options = offered
            .iter()
            .map(|c| match c {
                Cand::Tile(t) => Sel::Hex(game.board.tile(*t).hex),
                Cand::Entity(e) => Sel::Entity(*e),
                Cand::Card(c) => Sel::Card(*c),
                Cand::Num(n) => Sel::Int(*n),
            })
            .collect();
        let kind = match self.target {
            TargetType::Hex => ReqKind::SelectHex,
            TargetType::UnitOrToken => ReqKind::SelectUnitOrToken,
            TargetType::Card => ReqKind::SelectCard,
            TargetType::Number => ReqKind::SelectNumber,
            TargetType::Unit => ReqKind::SelectUnit,
        };
        // `number_labels.get(n, str(n))`.
        let label = |c: &Cand| {
            let Cand::Num(n) = *c else { unreachable!() };
            match self.number_options.iter().find(|l| l.0 == n) {
                Some(l) if !l.1.is_empty() => OptionInfo::new(l.1),
                _ => OptionInfo::new(Prompt::with("{}", &[V::Int(n as i32)])),
            }
        };
        let req = Request::new(kind, Player::Hero(actor), self.prompt, options)
            .skippable(!mandatory)
            .live(st, |r| match labelled {
                true => r.info(offered.iter().map(label)),
                false => r,
            });
        st.ask(req)
    }
}

/// `MoveSequenceStep` (`steps/movement.py`).
fn move_sequence(
    unit: u8,
    range: i32,
    range_stat: bool,
    destination_key: Key,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let actor = st.hero_entity(unit);
    let action_range = if range_stat {
        rules::computed_stat(game, st, actor, Stat::Movement, range)
    } else {
        range
    };
    let range = effective_range(game, st, actor, action_range);
    for c in rules::active_aura_cards(game, st, unit) {
        if game.effect(c).is_some_and(|e| e.movement_aura) {
            not_ported!("aura de movimento ({})", game.cards[c as usize].effect_id);
        }
    }
    if crate::active::has_type(st, crate::active::EffectType::MovementAuraZone) {
        not_ported!("MoveSequenceStep com MOVEMENT_AURA_ZONE");
    }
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
            ..Default::default()
        }),
    };
    if st.ctx.get(destination_key).is_some_and(Val::truthy) {
        return StepResult::then(vec![mv]);
    }
    let filters = vec![
        Filter::Obstacle {
            is_obstacle: false,
            exclude: Some(actor),
            exclude_key: None,
        },
        Filter::MovementPath {
            range,
            unit: UnitRef::Id(actor),
            pass_through: false,
        },
    ];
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

/// `MoveSequenceStep._get_effective_range`: o teto de MOVEMENT_ZONE (é sempre ação de movimento).
fn effective_range(game: &Game, st: &State, unit: EntityId, range: i32) -> i32 {
    let Some(loc) = st.pos[unit as usize] else {
        return range;
    };
    let mut max_range = range;
    for e in &st.active_effects {
        if e.effect_type != crate::active::EffectType::MovementZone
            || !crate::active::is_effect_active(e, st)
        {
            continue;
        }
        if !crate::active::is_in_scope(game, st, e, unit, loc)
            || crate::active::unit_ignores_effect_due_to_immunity(game, st, e, unit)
        {
            continue;
        }
        if let Some(m) = e.max_value {
            max_range = max_range.min(m);
        }
    }
    max_range
}

#[derive(Clone, Debug)]
pub enum Step {
    // steps/selection.py
    ResolveTieBreaker {
        tied: Vec<u8>,
    },
    // steps/cards.py
    ResolveCard {
        hero: u8,
    },
    ResolveCardText {
        card: CardId,
        hero: u8,
    },
    ResolvePreActionDiscard {
        hero: HeroRef,
        abort_on_defeat: bool,
    },
    /// `DiscardCardStep`: a carta e o herói fixos ou vindos do contexto.
    DiscardCard {
        card: CardRef,
        hero: HeroRef,
    },
    // steps/reactions.py
    ConfirmResolution {
        hero: u8,
    },
    // steps/phases.py
    FinalizeHeroTurn {
        hero: u8,
    },
    FindNextActor,
    // steps/combat.py
    RespawnHero {
        hero: u8,
    },
    ReturnMinionToZone {
        processed: Vec<EntityId>,
    },
    CheckLanePush,
    AttackSequence(Box<crate::combat::AttackSequence>),
    ResolveCombat {
        damage: i32,
        target_key: Key,
    },
    DefeatUnit {
        victim: EntityId,
        killer: Option<EntityId>,
    },
    RemoveUnit {
        unit: EntityId,
    },
    TriggerGameOver {
        winner: crate::board::Team,
        condition: crate::combat::Victory,
    },
    // steps/reactions.py
    ReactionWindow {
        target_key: Key,
    },
    ResolveDefenseText,
    ResolveOnBlockEffect,
    // steps/phases.py (2)
    RestoreActionType,
    // steps/utility.py
    FlipTieBreakerCoin,
    LogMessage,
    SetContextFlag {
        key: Key,
        value: Val,
    },
    SetActor {
        actor: UnitRef,
        save_key: Key,
    },
    // steps/effects.py
    CheckPassiveAbilities {
        trigger: Trigger,
        hero: Option<u8>,
    },
    // steps/pieces.py
    ChooseActingPiece {
        hero: u8,
    },
    // steps/selection.py
    Select(Box<SelectStep>),
    // steps/movement.py
    ResolvePreActionMovement {
        hero: HeroRef,
    },
    /// `range_stat`: soma o valor calculado de movimento (`range_stat_type=MOVEMENT`).
    MoveSequence {
        unit: u8,
        range: i32,
        range_stat: bool,
        destination_key: Key,
    },
    MoveUnit(MoveUnit),
    FastTravelSequence {
        unit: u8,
        card: CardId,
    },
    FastTravelUnit {
        unit: EntityId,
        destination_key: Key,
    },
    /// As ações de limpar (`_clear_steps`).
    Clear {
        hero: u8,
    },
    // Passos dos efeitos de carta (`card_steps.rs`).
    // steps/utility.py
    RecordHex {
        unit_key: Key,
        output_key: Key,
    },
    CheckAdjacency {
        unit_a: EntityId,
        unit_b_key: Key,
        output_key: Key,
    },
    CheckContextCondition {
        input_key: Key,
        operator: crate::card_steps::Comparison,
        threshold: i64,
        output_key: Key,
    },
    CheckHeroDefeatedThisRound {
        output_key: Key,
    },
    MayRepeatOnce(Box<crate::card_steps::MayRepeat>),
    // steps/movement.py
    PushUnit {
        target_key: Key,
        distance_key: Option<Key>,
        distance: i32,
    },
    SwapUnits {
        unit_a: EntityId,
        unit_b_key: Key,
    },
    // steps/cards.py
    ForceDiscard {
        victim_key: Key,
    },
    ForceDiscardOrDefeat {
        victim_key: Key,
    },
    /// `CountCardsStep` do descarte (o único `card_container` usado).
    CountCards {
        hero: u8,
        output_key: Key,
    },
    GainCoins {
        hero_key: Key,
        amount: u8,
    },
    // steps/effects.py
    OfferPassive(crate::card_steps::OfferPassive),
    MarkPassiveUsed {
        card: CardId,
    },
    // steps/effects.py
    CreateEffect(Box<crate::active::CreateEffectStep>),
    // steps/combat.py
    CheckMinionProtection {
        minion: EntityId,
        killer: Option<EntityId>,
        tried: Vec<u16>,
    },
    // steps/cards.py: só `card_key`, do herói que age (o mínimo do Bulwark).
    RetrieveCard {
        card_key: Key,
    },
    // Fim da rodada (`src/end_phase.rs`): steps/phases.py, steps/combat.py, steps/selection.py,
    // steps/cards.py, steps/movement.py
    EndPhase,
    MinionBattle,
    ChooseMinionRemoval {
        losing_team: crate::board::Team,
        remaining_to_remove: u8,
        zone: crate::board::ZoneId,
    },
    LanePush {
        lane: u8,
        losing_team: crate::board::Team,
        target_zone: Option<crate::board::ZoneId>,
        skip_wave_counter: bool,
    },
    EndPhaseCleanup,
    ResolveUpgrades,
    RoundReset,
    ResolveDisplacement {
        displacements: Vec<(EntityId, crate::board::Hex)>,
    },
    PlaceUnit {
        unit: UnitRef,
        destination_key: Key,
        target_hex: Option<crate::board::Hex>,
    },
}

impl From<SelectStep> for Step {
    fn from(s: SelectStep) -> Step {
        Step::Select(Box::new(s))
    }
}

impl From<crate::combat::AttackSequence> for Step {
    fn from(a: crate::combat::AttackSequence) -> Step {
        Step::AttackSequence(Box::new(a))
    }
}

impl From<MoveUnit> for Step {
    fn from(m: MoveUnit) -> Step {
        Step::MoveUnit(m)
    }
}

impl From<crate::card_steps::MayRepeat> for Step {
    fn from(m: crate::card_steps::MayRepeat) -> Step {
        Step::MayRepeatOnce(Box::new(m))
    }
}

impl From<crate::active::CreateEffectStep> for Step {
    fn from(c: crate::active::CreateEffectStep) -> Step {
        Step::CreateEffect(Box::new(c))
    }
}

impl Step {
    /// Fronteira onde o aborto de uma ação para (`_clear_to_finalize`).
    pub fn is_abort_boundary(&self) -> bool {
        matches!(
            self,
            Step::ConfirmResolution { .. } | Step::FinalizeHeroTurn { .. }
        )
    }

    pub fn is_restore_action_context(&self) -> bool {
        false
    }

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        match self {
            Step::ResolveTieBreaker { tied } => resolve_tie_breaker(tied, base, game, st),
            Step::ResolveCard { hero } => resolve_card(*hero, base, game, st),
            Step::ResolveCardText { card, hero } => resolve_card_text(*card, *hero, game, st),
            Step::ResolvePreActionDiscard {
                hero,
                abort_on_defeat,
            } => {
                let Some(h) = hero.resolve(st) else {
                    return StepResult::done();
                };
                if !st.has_board_presence(h) {
                    return StepResult::abort_if(*abort_on_defeat);
                }
                if crate::active::has_type(st, crate::active::EffectType::PreActionDiscard) {
                    not_ported!("ResolvePreActionDiscardStep com PRE_ACTION_DISCARD");
                }
                StepResult::done()
            }
            Step::DiscardCard { card, hero } => match (card.resolve(st), hero.resolve(st)) {
                (Some(c), Some(h)) => crate::combat::discard_card(c, h, st),
                _ => StepResult::done(),
            },
            Step::AttackSequence(a) => a.resolve(base, game, st),
            Step::ResolveCombat { damage, target_key } => {
                crate::combat::resolve_combat(*damage, *target_key, game, st)
            }
            Step::DefeatUnit { victim, killer } => {
                crate::combat::defeat_unit(*victim, *killer, game, st)
            }
            Step::RemoveUnit { unit } => {
                // O evento sai mesmo que a unidade já esteja fora do tabuleiro (sem casa).
                let (unit, from) = (*unit, st.pos[*unit as usize]);
                st.remove(unit);
                st.emit(|| {
                    GameEvent::new(EventType::UnitRemoved)
                        .target(unit)
                        .from(from.map(|t| game.board.tile(t).hex))
                });
                StepResult::done()
            }
            Step::TriggerGameOver { winner, condition } => {
                crate::combat::trigger_game_over(*winner, *condition, st)
            }
            Step::ReactionWindow { target_key } => {
                crate::combat::reaction_window(*target_key, base, game, st)
            }
            Step::ResolveDefenseText => crate::combat::resolve_defense_text(game, st),
            Step::ResolveOnBlockEffect => crate::combat::resolve_on_block(game, st),
            Step::RestoreActionType => {
                if let Some(Val::List(mut stack)) = st.ctx.remove(Key::ActionTypeStack) {
                    if let Some(prev) = stack.pop() {
                        st.ctx.set(Key::CurrentActionType, prev);
                    }
                    st.ctx.set(Key::ActionTypeStack, Val::List(stack));
                }
                StepResult::done()
            }
            Step::SetActor { actor, save_key } => crate::combat::set_actor(*actor, *save_key, st),
            Step::ConfirmResolution { hero } => {
                if st.ctx.get(Key::RollbackFrozen).is_some_and(Val::truthy)
                    || st
                        .ctx
                        .get(Key::RollbackReanchorPending)
                        .is_some_and(Val::truthy)
                {
                    return StepResult::done();
                }
                if base.pending.take() == Some(Sel::Choice(Choice::Confirm)) {
                    return StepResult::done();
                }
                st.ask(Request::new(
                    ReqKind::ChooseAction,
                    Player::Hero(*hero),
                    "Confirm your action.",
                    vec![Sel::Choice(Choice::Confirm)],
                ))
            }
            Step::FinalizeHeroTurn { hero } => finalize_hero_turn(*hero, game, st),
            Step::FindNextActor => {
                crate::phases::resolve_next_action(game, st);
                StepResult::done()
            }
            Step::RespawnHero { hero } => crate::end_phase::respawn_hero(*hero, base, game, st),
            Step::ReturnMinionToZone { processed } => {
                crate::end_phase::return_minion_to_zone(processed, base, game, st)
            }
            Step::CheckLanePush => crate::end_phase::check_lane_push(game, st),
            Step::FlipTieBreakerCoin => {
                let team = st.tie_breaker.other();
                st.tie_breaker = team;
                // `coin_face`: a moeda a favor do azul mostra a face azul; do vermelho, a laranja.
                let face = match team {
                    crate::board::Team::Blue => "BLUE",
                    crate::board::Team::Red => "ORANGE",
                };
                st.emit(|| {
                    GameEvent::new(EventType::TieBreakerFlipped)
                        .meta("tie_breaker_team", team)
                        .meta("coin_face", face)
                });
                StepResult::done()
            }
            Step::LogMessage => StepResult::done(),
            Step::SetContextFlag { key, value } => {
                st.ctx.set(*key, value.clone());
                StepResult::done()
            }
            Step::CheckPassiveAbilities { trigger, hero } => {
                check_passive_abilities(*trigger, *hero, game, st)
            }
            Step::ChooseActingPiece { .. } => StepResult::done(), // só heróis de várias peças
            Step::ResolvePreActionMovement { .. } => {
                if crate::active::has_type(st, crate::active::EffectType::PreActionMovement) {
                    not_ported!("ResolvePreActionMovementStep com PRE_ACTION_MOVEMENT");
                }
                StepResult::done()
            }
            Step::Select(s) => s.resolve(base, game, st),
            Step::MoveSequence {
                unit,
                range,
                range_stat,
                destination_key,
            } => move_sequence(
                *unit,
                *range,
                *range_stat,
                *destination_key,
                base.optional,
                game,
                st,
            ),
            Step::MoveUnit(m) => m.resolve(base, game, st),
            Step::FastTravelSequence { unit, .. } => {
                let actor = st.hero_entity(*unit);
                if !rules::can_fast_travel(game, st, actor) {
                    return StepResult::done();
                }
                let unit_step = Frame {
                    base: Base {
                        optional: true,
                        ..Default::default()
                    },
                    step: Step::FastTravelUnit {
                        unit: actor,
                        destination_key: Key::TargetHex,
                    },
                };
                if st.ctx.get(Key::TargetHex).is_some_and(Val::truthy) {
                    return StepResult::then(vec![unit_step]);
                }
                let select = SelectStep::hex(
                    "Select Fast Travel Destination",
                    Key::TargetHex,
                    vec![Filter::FastTravelDestination {
                        unit: Some(actor),
                        require_zone_change: false,
                    }],
                );
                StepResult::then(vec![
                    Frame {
                        base: Base {
                            optional: true,
                            ..Default::default()
                        },
                        step: Step::Select(Box::new(select)),
                    },
                    unit_step,
                ])
            }
            Step::FastTravelUnit {
                unit,
                destination_key,
            } => {
                let Some(Val::Hex(dest)) = st.ctx.get(*destination_key).cloned() else {
                    return StepResult::done();
                };
                let Some(t) = game.board.tile_at(dest) else {
                    return StepResult::done();
                };
                let bound = Filter::FastTravelDestination {
                    unit: Some(*unit),
                    require_zone_change: false,
                }
                .bind(game, st);
                if !bound.check(game, st, Cand::Tile(t)) {
                    return StepResult::abort_if(!base.optional);
                }
                let (unit, from) = (*unit, st.pos[*unit as usize]);
                st.place(unit, t);
                // O frontend anima a viagem rápida pelo UNIT_PLACED.
                st.emit(|| {
                    GameEvent::new(EventType::UnitPlaced)
                        .actor(unit)
                        .from(from.map(|f| game.board.tile(f).hex))
                        .to(dest)
                });
                StepResult::done()
            }
            Step::Clear { hero } => crate::card_steps::clear(*hero, game, st),
            Step::RecordHex {
                unit_key,
                output_key,
            } => crate::card_steps::record_hex(*unit_key, *output_key, game, st),
            Step::CheckAdjacency {
                unit_a,
                unit_b_key,
                output_key,
            } => crate::card_steps::check_adjacency(*unit_a, *unit_b_key, *output_key, game, st),
            Step::CheckContextCondition {
                input_key,
                operator,
                threshold,
                output_key,
            } => crate::card_steps::check_context_condition(
                *input_key,
                *operator,
                *threshold,
                *output_key,
                st,
            ),
            Step::CheckHeroDefeatedThisRound { output_key } => {
                let v = if st.heroes_defeated_this_round.is_empty() {
                    Val::None
                } else {
                    Val::Bool(true)
                };
                st.ctx.set(*output_key, v);
                StepResult::done()
            }
            Step::MayRepeatOnce(m) => m.resolve(base, game, st),
            Step::PushUnit {
                target_key,
                distance_key,
                distance,
            } => crate::card_steps::push_unit(
                *target_key,
                *distance_key,
                *distance,
                base.optional,
                game,
                st,
            ),
            Step::SwapUnits { unit_a, unit_b_key } => {
                crate::card_steps::swap_units(*unit_a, *unit_b_key, base.optional, game, st)
            }
            Step::ForceDiscard { victim_key } => crate::card_steps::force_discard(*victim_key, st),
            Step::ForceDiscardOrDefeat { victim_key } => {
                crate::card_steps::force_discard_or_defeat(*victim_key, st)
            }
            Step::CountCards { hero, output_key } => {
                let n = st.heroes[*hero as usize].discard.len();
                st.ctx.set(*output_key, Val::Int(n as i64));
                StepResult::done()
            }
            Step::GainCoins { hero_key, amount } => {
                crate::card_steps::gain_coins(*hero_key, *amount, st)
            }
            Step::OfferPassive(offer) => offer.resolve(base, game, st),
            Step::MarkPassiveUsed { card } => {
                if let Some(c) = st
                    .actor_hero()
                    .and_then(|h| crate::card_steps::passive_card(game, st, h, *card))
                {
                    st.cards[c as usize].passive_uses_this_turn += 1;
                }
                StepResult::done()
            }
            Step::CreateEffect(s) => s.resolve(game, st),
            Step::CheckMinionProtection {
                minion,
                killer,
                tried,
            } => crate::combat::check_minion_protection(*minion, *killer, tried, base, game, st),
            Step::RetrieveCard { card_key } => retrieve_card(*card_key, st),
            Step::EndPhase => crate::end_phase::end_phase(st),
            Step::MinionBattle => crate::end_phase::minion_battle(game, st),
            Step::ChooseMinionRemoval {
                losing_team,
                remaining_to_remove,
                zone,
            } => crate::end_phase::choose_minion_removal(
                *losing_team,
                *remaining_to_remove,
                *zone,
                base,
                game,
                st,
            ),
            Step::LanePush {
                lane,
                losing_team,
                target_zone,
                skip_wave_counter,
            } => crate::end_phase::lane_push(
                *lane,
                *losing_team,
                *target_zone,
                *skip_wave_counter,
                game,
                st,
            ),
            Step::EndPhaseCleanup => crate::end_phase::end_phase_cleanup(game, st),
            Step::ResolveUpgrades => crate::end_phase::resolve_upgrades(base, game, st),
            Step::RoundReset => crate::end_phase::round_reset(st),
            Step::ResolveDisplacement { displacements } => {
                crate::end_phase::resolve_displacement(displacements, base, game, st)
            }
            Step::PlaceUnit {
                unit,
                destination_key,
                target_hex,
            } => crate::end_phase::place_unit(*unit, *destination_key, *target_hex, base, game, st),
        }
    }
}

/// `check_lane_push_trigger`: o time sem lacaios na zona de batalha (com o outro tendo) perde.
pub fn lane_push_loser(game: &Game, st: &State, zone: u8) -> Option<crate::board::Team> {
    let count = |t: usize| {
        st.minions[t]
            .iter()
            .filter(|m| st.pos[**m as usize].is_some_and(|p| game.board.tile(p).zone == Some(zone)))
            .count()
    };
    let (red, blue) = (count(0), count(1));
    if red == 0 && blue > 0 {
        Some(crate::board::Team::Red)
    } else if blue == 0 && red > 0 {
        Some(crate::board::Team::Blue)
    } else {
        None
    }
}

fn turn_steps(st: &State, hero: u8, flip_after: bool) -> Vec<Frame> {
    let mut steps: Vec<Frame> = Vec::new();
    if !st.has_board_presence(hero) {
        steps.push(Step::RespawnHero { hero }.into());
    }
    steps.push(Step::ResolveCard { hero }.into());
    steps.push(Step::ConfirmResolution { hero }.into());
    if flip_after {
        steps.push(Step::FlipTieBreakerCoin.into());
    }
    steps.push(Step::FinalizeHeroTurn { hero }.into());
    steps
}

/// `ResolveTieBreakerStep` (`steps/selection.py`).
fn resolve_tie_breaker(tied: &[u8], base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    if tied.is_empty() {
        return StepResult::done();
    }
    // Times na ordem em que aparecem entre os empatados.
    let mut teams: Vec<(crate::board::Team, Vec<u8>)> = Vec::new();
    for &h in tied {
        let t = game.heroes[h as usize].team;
        match teams.iter_mut().find(|(tt, _)| *tt == t) {
            Some((_, v)) => v.push(h),
            None => teams.push((t, vec![h])),
        }
    }
    let multiple = teams.len() > 1;
    let (target, candidates) = if multiple {
        teams
            .iter()
            .find(|(t, _)| *t == st.tie_breaker)
            .cloned()
            .unwrap_or_else(|| teams[0].clone())
    } else {
        teams[0].clone()
    };
    let mut winner = None;
    let mut flip_after = false;
    if candidates.len() > 1 {
        if let Some(sel) = base.pending.take()
            && let Sel::Entity(e) = sel
            && let Some(&h) = candidates.iter().find(|h| st.hero_entity(**h) == e)
        {
            winner = Some(h);
            flip_after = multiple;
        }
        if winner.is_none() {
            let options = candidates
                .iter()
                .map(|h| Sel::Entity(st.hero_entity(*h)))
                .collect();
            let prompt = Prompt::with(
                "Team {}, choose who acts first between {}.",
                &[V::Team(target), V::Offered],
            );
            return st.ask(
                Request::new(ReqKind::ChooseActor, Player::Team(target), prompt, options)
                    .live(st, |r| r.context("team", target)),
            );
        }
    } else {
        winner = Some(candidates[0]);
        flip_after = multiple;
    }
    let w = winner.unwrap();
    st.unresolved.retain(|h| *h != w);
    st.current_actor = Some(st.hero_entity(w));
    st.resolution_owner = Some(w);
    StepResult::then(turn_steps(st, w, flip_after))
}

/// `resolve_next_action` empilha isto para um vencedor único.
pub fn hero_turn_steps(st: &State, hero: u8) -> Vec<Frame> {
    turn_steps(st, hero, false)
}

/// Uma opção do menu de ação.
#[derive(Copy, Clone)]
struct MenuOption {
    action: Action,
    value: i32,
    primary: bool,
    /// A carta não traz valor e a ação não tem um calculado: o texto mostra "-".
    no_value: bool,
}

impl MenuOption {
    /// O que o Python manda junto: o texto "Primary: ATTACK (4)" e os metadados `type` e `value`.
    fn info(self) -> OptionInfo {
        let text = match (self.primary, self.no_value) {
            (true, false) => "Primary: {} ({})",
            (true, true) => "Primary: {} (-)",
            (false, false) => "Secondary: {} ({})",
            (false, true) => "Secondary: {} (-)",
        };
        OptionInfo::new(Prompt::with(
            text,
            &[V::Action(self.action), V::Int(self.value)],
        ))
        .meta("type", self.action)
        .meta("value", self.value)
    }
}

/// As opções do menu de ação, na ordem do Python: a primária e as secundárias na ordem da carta.
fn action_options(hero: u8, game: &Game, st: &State, card: CardId) -> Vec<MenuOption> {
    let unit = st.hero_entity(hero);
    let available = |a: Action| -> bool {
        if !rules::can_perform_action(game, st, unit, a, Some(card)) {
            return false;
        }
        a != Action::FastTravel || rules::fast_travel_has_safe_zone(game, st, hero)
    };
    // `compute_option`.
    let option = |a: Action, base: Option<i8>, primary: bool| {
        let stat = match a {
            Action::Movement => Some(Stat::Movement),
            Action::Attack => Some(Stat::Attack),
            Action::Defense | Action::DefenseSkill => Some(Stat::Defense),
            _ => None,
        };
        let b = base.unwrap_or(0) as i32;
        let value = match stat {
            Some(s) => rules::computed_stat(game, st, unit, s, b),
            None => b,
        };
        MenuOption {
            action: a,
            value,
            primary,
            no_value: base.is_none() && stat.is_none(),
        }
    };
    let mut options = Vec::new();
    let primary = rules::current_primary(game, st, card);
    match primary {
        Some(a) if a != Action::Defense && a != Action::DefenseSkill => {
            if available(a) {
                options.push(option(
                    a,
                    rules::current_primary_value(game, st, card),
                    true,
                ));
            }
        }
        Some(Action::DefenseSkill) if available(Action::Skill) => {
            options.push(option(
                Action::Skill,
                rules::current_primary_value(game, st, card),
                true,
            ));
        }
        _ => {}
    }
    for &(a, v) in rules::current_secondary(game, st, card) {
        if a != Action::Defense && available(a) {
            options.push(option(a, Some(v), false));
        }
    }
    options
}

/// `ResolveCardStep` (`steps/cards.py`): o menu de ação do turno.
fn resolve_card(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    let Some(card) = st.heroes[hero as usize].current else {
        return StepResult::done();
    };
    if !st.has_board_presence(hero) {
        return StepResult::done();
    }
    st.ctx.set(Key::CurrentCardId, Val::Card(card));
    let mut options = action_options(hero, game, st, card);
    if base.pending.is_none() && st.probe_depth == 0 {
        // Regra: sem ataque ou habilidade cuja primeira escolha obrigatória não tem o que
        // escolher (`goa2.engine.probe`).
        let frame = Frame {
            base: base.clone(),
            step: Step::ResolveCard { hero },
        };
        options.retain(|o| {
            !matches!(o.action, Action::Attack | Action::Skill)
                || crate::probe::choice_does_something(game, st, &frame, Sel::Action(o.action))
        });
    }
    if let Some(Sel::Action(choice)) = base.pending
        && let Some(&MenuOption {
            action: act,
            value: val,
            ..
        }) = options.iter().find(|o| o.action == choice)
    {
        let primary = rules::current_primary(game, st, card);
        let is_primary =
            Some(act) == primary || (primary == Some(Action::DefenseSkill) && act == Action::Skill);
        st.ctx.set(Key::CurrentActionType, Val::Action(act));
        let secondary = |a: Action| {
            rules::current_secondary(game, st, card)
                .iter()
                .find(|(x, _)| *x == a)
                .map(|(_, v)| *v as i32)
        };
        let action_steps: Vec<Frame> = if is_primary {
            vec![Step::ResolveCardText { card, hero }.into()]
        } else {
            match act {
                Action::Movement => vec![
                    Step::MoveSequence {
                        unit: hero,
                        range: secondary(act).unwrap_or(val),
                        range_stat: true,
                        destination_key: Key::TargetHex,
                    }
                    .into(),
                ],
                Action::FastTravel => {
                    vec![Step::FastTravelSequence { unit: hero, card }.into()]
                }
                Action::Attack => {
                    let mut range = rules::base_stat(game, st, card, Stat::Range);
                    if range == 0 {
                        range = 1;
                    }
                    let mut atk =
                        crate::combat::AttackSequence::new(secondary(act).unwrap_or(val), range);
                    atk.damage_stat = true;
                    atk.range_stat = true;
                    vec![Step::AttackSequence(Box::new(atk)).into()]
                }
                Action::Clear => vec![Step::Clear { hero }.into()],
                _ => vec![Step::LogMessage.into()],
            }
        };
        let action = CardAction {
            hero,
            card,
            action: act,
            value: val,
            is_primary,
        };
        return StepResult::then(card_action_lifecycle(game, st, action, action_steps));
    }
    let req = Request::new(
        ReqKind::ChooseAction,
        Player::Hero(hero),
        Prompt::with("Choose action for card {}", &[V::CardName(card)]),
        options.iter().map(|o| Sel::Action(o.action)).collect(),
    )
    .live(st, |r| r.info(options.iter().map(|o| o.info())));
    st.ask(req)
}

/// A ação de carta em resolução: quem, com que carta, que ação, o valor dela e se é a primária.
#[derive(Copy, Clone, Debug)]
pub struct CardAction {
    pub hero: u8,
    pub card: CardId,
    pub action: Action,
    pub value: i32,
    pub is_primary: bool,
}

/// `build_card_action_lifecycle` (`steps/cards.py`).
pub fn card_action_lifecycle(
    game: &Game,
    st: &State,
    action: CardAction,
    action_steps: Vec<Frame>,
) -> Vec<Frame> {
    let hero = action.hero;
    let mut steps: Vec<Frame> = vec![Step::ChooseActingPiece { hero }.into()];
    steps.extend(action_checks_before(Some(action.action)));
    if action.is_primary {
        steps.push(
            Step::ResolvePreActionMovement {
                hero: HeroRef::Id(hero),
            }
            .into(),
        );
        steps.push(
            Step::ResolvePreActionDiscard {
                hero: HeroRef::Id(hero),
                abort_on_defeat: true,
            }
            .into(),
        );
    }
    steps.extend(action_steps);
    steps.extend(action_checks_after(game, st, action));
    steps.push(passive(Trigger::AfterResolveCard));
    steps
}

fn passive(trigger: Trigger) -> Frame {
    Step::CheckPassiveAbilities {
        trigger,
        hero: None,
    }
    .into()
}

fn flag(key: Key, value: Val) -> Frame {
    Step::SetContextFlag { key, value }.into()
}

/// `action_checks_before`.
pub fn action_checks_before(act: Option<Action>) -> Vec<Frame> {
    let mut steps = vec![passive(Trigger::BeforeAction)];
    match act {
        Some(Action::Attack) => steps.push(passive(Trigger::BeforeAttack)),
        Some(Action::Movement) => steps.push(passive(Trigger::BeforeMovement)),
        Some(Action::Skill) => steps.push(passive(Trigger::BeforeSkill)),
        _ => {}
    }
    steps
}

/// `action_checks_after`.
pub fn action_checks_after(game: &Game, st: &State, action: CardAction) -> Vec<Frame> {
    let CardAction {
        hero,
        card,
        action: act,
        value: val,
        is_primary,
    } = action;
    let faceup = !st.cards[card as usize].facedown;
    let mut steps = Vec::new();
    if act == Action::Attack && is_primary && faceup {
        steps.push(flag(Key::AttackEffectId, Val::Card(card)));
        steps.push(flag(Key::AttackCardId, Val::Card(card)));
    }
    match act {
        Action::Attack => steps.push(passive(Trigger::AfterAttack)),
        Action::Movement => steps.push(passive(Trigger::AfterMovement)),
        _ => {}
    }
    let color = if faceup {
        game.cards[card as usize].color
    } else {
        None
    };
    if act == Action::Skill && matches!(color, Some(Color::Gold | Color::Silver)) {
        steps.push(passive(Trigger::AfterBasicSkill));
    }
    if rules::is_basic(game, card)
        && matches!(act, Action::Attack | Action::Movement | Action::Skill)
    {
        steps.push(flag(Key::BasicActionType, Val::Action(act)));
        steps.push(flag(Key::BasicActionValue, Val::Int(val as i64)));
        if act == Action::Attack {
            let mut r = rules::base_stat(game, st, card, Stat::Range);
            if r == 0 {
                r = 1;
            }
            let computed = rules::computed_stat(game, st, st.hero_entity(hero), Stat::Range, r);
            steps.push(flag(Key::BasicActionRange, Val::Int(computed as i64)));
        }
        if is_primary && faceup {
            steps.push(flag(Key::BasicActionEffectId, Val::Card(card)));
        }
        steps.push(flag(Key::BasicActionCardId, Val::Card(card)));
        // `move_restrictions` só lista `force_straight_line`/`force_full_distance` verdadeiros de
        // um `MoveSequenceStep`; o `Step::MoveSequence` ainda não tem esses campos, então fica vazio.
        steps.push(flag(
            Key::BasicActionMoveRestrictions,
            Val::List(Vec::new()),
        ));
        steps.push(passive(Trigger::AfterBasicAction));
    }
    if is_primary {
        steps.push(passive(Trigger::AfterPrimaryAction));
    }
    steps
}

/// `ResolveCardTextStep` (`steps/cards.py`): a ação primária roda o efeito da carta.
fn resolve_card_text(_card: CardId, hero: u8, game: &Game, st: &mut State) -> StepResult {
    let Some(card) = st.heroes[hero as usize].current else {
        return StepResult::done();
    };
    st.ctx.set(Key::CurrentCardId, Val::Card(card));
    if st.cards[card as usize].facedown {
        return StepResult::done();
    }
    if game.effect(card).is_some() {
        return StepResult::then(effects::get_steps(game, st, hero, card));
    }
    not_ported!(
        "ResolveCardTextStep sem efeito registrado ({})",
        game.cards[card as usize].effect_id
    )
}

/// `FinalizeHeroTurnStep` (`steps/phases.py`).
fn finalize_hero_turn(hero: u8, game: &Game, st: &mut State) -> StepResult {
    let card = st.heroes[hero as usize].current;
    crate::phases::resolve_current_card(st, hero);
    if let Some(c) = card {
        crate::active::activate_effects_by_card(st, c);
    }
    // `effect.passive_uses_this_turn`: só efeito com passiva concedida usa; nenhum portado.
    let h = &st.heroes[hero as usize];
    let mut reset: Vec<CardId> = h.played.iter().flatten().copied().collect();
    reset.extend(game.heroes[hero as usize].ultimate);
    for c in reset {
        st.cards[c as usize].passive_uses_this_turn = 0;
    }
    st.ctx.clear();
    st.current_actor = None;
    st.resolution_owner = None;
    let actor = st.hero_entity(hero);
    st.emit(|| GameEvent::new(EventType::TurnEnded).actor(actor));
    StepResult::then(vec![
        Step::ReturnMinionToZone {
            processed: Vec::new(),
        }
        .into(),
        Step::CheckLanePush.into(),
        Step::FindNextActor.into(),
    ])
}

/// `CheckPassiveAbilitiesStep` (`steps/effects.py`).
fn check_passive_abilities(
    trigger: Trigger,
    hero: Option<u8>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(h) = hero.or_else(|| st.actor_hero()) else {
        return StepResult::done();
    };
    let mut cards: Vec<CardId> = st.heroes[h as usize]
        .played
        .iter()
        .flatten()
        .copied()
        .filter(|c| {
            st.cards[*c as usize].state == CardState::Resolved && !st.cards[*c as usize].facedown
        })
        .collect();
    if st.heroes[h as usize].level >= 8 {
        cards.extend(game.heroes[h as usize].ultimate);
    }
    // 3. Passiva concedida por efeito ativo (`granted_passive_effect_id`): nenhum efeito portado concede.
    let mut offers: Vec<Frame> = Vec::new();
    for c in cards {
        if st.cards[c as usize].facedown {
            continue;
        }
        let Some(info) = game.effect(c) else {
            continue;
        };
        for (i, config) in info.passives.iter().enumerate() {
            if config.trigger != trigger {
                continue;
            }
            if config.uses_per_turn > 0
                && st.cards[c as usize].passive_uses_this_turn as i8 >= config.uses_per_turn
            {
                continue;
            }
            if info.should_offer_passive {
                not_ported!(
                    "should_offer_passive ({})",
                    game.cards[c as usize].effect_id
                );
            }
            offers.push(
                Step::OfferPassive(crate::card_steps::OfferPassive {
                    card: c,
                    trigger,
                    is_optional: config.is_optional,
                    config: i as u8,
                    hero,
                })
                .into(),
            );
        }
    }
    StepResult::then(offers)
}

/// `RetrieveCardStep` (`steps/cards.py`): da mesa, do descarte ou do turno de volta à mão.
fn retrieve_card(card_key: Key, st: &mut State) -> StepResult {
    let Some(h) = st.actor_hero() else {
        return StepResult::done();
    };
    let Some(Val::Card(card)) = st.ctx.some(card_key).cloned() else {
        return StepResult::done();
    };
    let hero = &st.heroes[h as usize];
    if !hero.played.contains(&Some(card))
        && !hero.discard.contains(&card)
        && hero.current != Some(card)
    {
        return StepResult::done();
    }
    st.return_card_to_hand(h, card);
    crate::active::expire_by_card(st, card);
    let actor = st.hero_entity(h);
    st.emit(|| {
        GameEvent::new(EventType::CardRetrieved)
            .actor(actor)
            .meta("card_id", V::Card(card))
            .meta("card_name", V::CardName(card))
    });
    StepResult::done()
}
