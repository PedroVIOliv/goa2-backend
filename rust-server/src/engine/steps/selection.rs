//! Seleção de alvo e desempate. Referência: `goa2/engine/steps/selection.py`.

use crate::data::{Action, CardState};
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::domain::wire::{Prompt, V};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter};
use crate::engine::steps::Step;
use crate::engine::steps::phases::turn_steps;
use crate::engine::{
    Base, Choice, Frame, HeroRef, OptionInfo, Player, ReqKind, Request, Sel, StepResult,
};
use crate::not_ported;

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

/// Os candidatos que estão no tabuleiro (casas, unidades, unidades e fichas), na ordem do Python:
/// `board.tiles` e `entity_locations` são dicionários. É de onde partem o `SelectStep`, o
/// `CountStep`, o `CollectUnitsStep` e o `MultiSelectStep`.
pub fn board_candidates(target: TargetType, game: &Game, st: &State) -> Vec<Cand> {
    let tokens = target == TargetType::UnitOrToken;
    let on_board_kind = |e: &EntityId| match st.entities[*e as usize].kind {
        crate::domain::state::EntityKind::Token(crate::domain::state::TokenType::Illusion)
            if !tokens =>
        {
            not_ported!("seleção de unidade com ilusão")
        }
        crate::domain::state::EntityKind::Token(_) => tokens,
        _ => true,
    };
    match target {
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
            .filter(on_board_kind)
            .map(Cand::Entity)
            .collect(),
        TargetType::Card | TargetType::Number => Vec::new(),
    }
}

/// `_get_effective_filters`: os filtros que a seleção de unidade acrescenta aos da carta
/// (exclui quem age e os imunes), se a carta já não os trouxe.
pub fn implied_filters(
    target: TargetType,
    filters: &[Filter],
    skip_self: bool,
    skip_immunity: bool,
) -> Vec<Filter> {
    let mut extra = Vec::new();
    if matches!(target, TargetType::Unit | TargetType::UnitOrToken) {
        let has = |pred: fn(&Filter) -> bool| filters.iter().any(pred);
        let excludes_self = |f: &Filter| {
            matches!(
                f,
                Filter::ExcludeIdentity {
                    exclude_self: true,
                    ..
                }
            )
        };
        if !skip_self && !has(excludes_self) {
            extra.push(Filter::ExcludeIdentity {
                exclude_self: true,
                exclude_keys: Vec::new(),
            });
        }
        if !skip_immunity && !has(|f| matches!(f, Filter::Immunity)) {
            extra.push(Filter::Immunity);
        }
    }
    extra
}

/// `SelectStep` (`steps/selection.py`). Dos filtros de propriedade de carta, só
/// `card_action_types` está portado; os outros entram quando um efeito precisar deles.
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
    /// `card_action_types`: só cartas cuja ação primária impressa está na lista.
    pub card_action_types: Option<&'static [Action]>,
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
            card_action_types: None,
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

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        // Quem responde: quem age, ou o `override_player_id(_key)`.
        let actor_e = match self.override_player {
            Some(HeroRef::Id(h)) => Some(st.hero_entity(h)),
            Some(HeroRef::Key(k)) => st.ctx.entity(k).or(st.current_actor),
            None => st.current_actor,
        };
        let Some(actor) = actor_e.and_then(|e| st.hero_of(e)) else {
            not_ported!("SelectStep sem herói agindo")
        };
        let candidates: Vec<Cand> = match self.target {
            TargetType::Hex | TargetType::Unit | TargetType::UnitOrToken => {
                board_candidates(self.target, game, st)
            }
            TargetType::Number => self.number_options.iter().map(|n| Cand::Num(n.0)).collect(),
            TargetType::Card => {
                let hero = self
                    .context_hero
                    .and_then(|h| h.resolve(st))
                    .unwrap_or(actor);
                let h = &st.heroes[hero as usize];
                let played: Vec<CardId>;
                let list = match self.card_container {
                    CardContainer::Hand => &h.hand,
                    CardContainer::Discard => &h.discard,
                    CardContainer::Played => {
                        played = h.played.iter().flatten().copied().collect();
                        &played
                    }
                    CardContainer::Deck => not_ported!("SelectStep de carta no baralho"),
                };
                // Virada para baixo no descarte ou na mesa, a carta perdeu a identidade (sem
                // `include_facedown`).
                let in_discard = matches!(
                    self.card_container,
                    CardContainer::Discard | CardContainer::Played
                );
                list.iter()
                    .copied()
                    .filter(|c| {
                        let ci = st.cards[*c as usize];
                        !(in_discard
                            && ci.facedown
                            && matches!(ci.state, CardState::Discard | CardState::Resolved))
                    })
                    .filter(|c| {
                        self.card_action_types.is_none_or(|types| {
                            game.cards[*c as usize]
                                .primary_action
                                .is_some_and(|a| types.contains(&a))
                        })
                    })
                    .map(Cand::Card)
                    .collect()
            }
        };
        let implied = implied_filters(
            self.target,
            &self.filters,
            self.skip_self_filter,
            self.skip_immunity_filter,
        );
        let bound: Vec<(bool, crate::engine::filters::Bound)> = self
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
                        crate::domain::state::EntityKind::Token(_)
                    ) =>
                {
                    if crate::engine::active::has_type(
                        st,
                        crate::engine::active::EffectType::LosBlocker,
                    ) {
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
                crate::engine::probe::choice_does_something_from(
                    game,
                    st,
                    &frame,
                    Sel::Int(*n),
                    Some(0),
                )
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

/// `MultiSelectStep` (`steps/selection.py`): escolhe até `max_selections` unidades, uma por
/// pedido, e guarda a lista em `output_key`. Para com "DONE" (com o mínimo já escolhido), ao
/// chegar ao máximo ou quando acabam os candidatos.
#[derive(Clone, Debug)]
pub struct MultiSelect {
    /// `Unit` ou `UnitOrToken`: nenhuma carta escolhe várias casas.
    pub target: TargetType,
    /// O `prompt` do Python já com o fim que o passo acrescenta (" ({escolhidas}/{máximo})"):
    /// um `{}` para cada número.
    pub prompt: &'static str,
    pub output_key: Key,
    pub max_selections: u8,
    pub min_selections: u8,
    pub filters: Vec<Filter>,
    pub skip_immunity_filter: bool,
    pub skip_self_filter: bool,
    /// O que já foi escolhido (o passo volta para a pilha entre um pedido e outro).
    pub selections: Vec<EntityId>,
}

impl MultiSelect {
    /// `MultiSelectStep(target_type=TargetType.UNIT, prompt=..., output_key=...,
    /// max_selections=..., filters=[...])`, com os padrões do Python (mínimo 0).
    pub fn units(
        prompt: &'static str,
        output_key: Key,
        max_selections: u8,
        filters: Vec<Filter>,
    ) -> MultiSelect {
        MultiSelect {
            target: TargetType::Unit,
            prompt,
            output_key,
            max_selections,
            min_selections: 0,
            filters,
            skip_immunity_filter: false,
            skip_self_filter: false,
            selections: Vec::new(),
        }
    }

    /// `_get_candidates`: quem ainda pode ser escolhido.
    pub(crate) fn candidates(&self, game: &Game, st: &State, actor: EntityId) -> Vec<EntityId> {
        if !matches!(self.target, TargetType::Unit | TargetType::UnitOrToken) {
            not_ported!("MultiSelectStep de {:?}", self.target);
        }
        let implied = implied_filters(
            self.target,
            &self.filters,
            self.skip_self_filter,
            self.skip_immunity_filter,
        );
        let bound: Vec<crate::engine::filters::Bound> = self
            .filters
            .iter()
            .chain(&implied)
            .map(|f| f.bind(game, st))
            .collect();
        let is_token = |e: EntityId| {
            matches!(
                st.entities[e as usize].kind,
                crate::domain::state::EntityKind::Token(_)
            )
        };
        // `can_be_targeted`, só para unidades: os dois no tabuleiro e nada bloqueando a visão.
        let targetable = |e: EntityId| {
            if crate::engine::active::has_type(st, crate::engine::active::EffectType::LosBlocker) {
                not_ported!("can_be_targeted com LOS_BLOCKER");
            }
            st.pos[actor as usize].is_some() && st.pos[e as usize].is_some()
        };
        board_candidates(self.target, game, st)
            .into_iter()
            .filter_map(|c| match c {
                Cand::Entity(e) => Some(e),
                _ => None,
            })
            .filter(|e| !self.selections.contains(e))
            .filter(|e| is_token(*e) || targetable(*e))
            .filter(|e| bound.iter().all(|b| b.check(game, st, Cand::Entity(*e))))
            .collect()
    }

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let chosen = |s: &[EntityId]| Val::List(s.iter().map(|e| Val::Entity(*e)).collect());
        let Some(actor) = st.current_actor else {
            st.ctx.set(self.output_key, chosen(&self.selections));
            return StepResult::done();
        };
        let enough = |s: &[EntityId]| s.len() >= self.min_selections as usize;
        match base.pending.take() {
            // Terminar antes só vale com o mínimo escolhido; senão o passo pede de novo.
            Some(Sel::Choice(Choice::Done | Choice::Skip)) if enough(&self.selections) => {
                st.ctx.set(self.output_key, chosen(&self.selections));
                return StepResult::done();
            }
            Some(Sel::Entity(e)) if self.candidates(game, st, actor).contains(&e) => {
                self.selections.push(e);
                st.ctx.set(self.output_key, chosen(&self.selections));
                if self.selections.len() >= self.max_selections as usize {
                    return StepResult::done();
                }
            }
            _ => {}
        }
        let candidates = self.candidates(game, st, actor);
        if candidates.is_empty() {
            st.ctx.set(self.output_key, chosen(&self.selections));
            return StepResult::abort_if(!base.optional && !enough(&self.selections));
        }
        // `normalize_prompt_player_id`: quem responde é o herói que age.
        let Some(player) = st.hero_of(actor) else {
            not_ported!("MultiSelectStep de quem não é herói")
        };
        let prompt = Prompt::with(
            self.prompt,
            &[
                V::Int(self.selections.len() as i32),
                V::Int(self.max_selections as i32),
            ],
        );
        let options = candidates.into_iter().map(Sel::Entity).collect();
        st.ask(
            Request::new(ReqKind::SelectUnit, Player::Hero(player), prompt, options)
                .skippable(enough(&self.selections)),
        )
    }
}

/// `ResolveTieBreakerStep` (`steps/selection.py`).
pub fn resolve_tie_breaker(
    tied: &[u8],
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    if tied.is_empty() {
        return StepResult::done();
    }
    // Times na ordem em que aparecem entre os empatados.
    let mut teams: Vec<(crate::domain::board::Team, Vec<u8>)> = Vec::new();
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
