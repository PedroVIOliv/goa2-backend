//! Seleção de alvo. Referência: `goa2/engine/steps/selection.py`.

use crate::context::{Key, Val};
use crate::data::CardState;
use crate::engine::{
    Base, Choice, Frame, HeroRef, OptionInfo, Player, ReqKind, Request, Sel, StepResult,
};
use crate::filters::{Cand, Filter};
use crate::not_ported;
use crate::state::{EntityId, Game, State};
use crate::steps::Step;
use crate::wire::{Prompt, V};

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
