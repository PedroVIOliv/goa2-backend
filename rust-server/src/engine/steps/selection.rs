//! Seleção de alvo e desempate. Referência: `goa2/engine/steps/selection.py`.

use crate::data::{Action, CardState, Color, Tier};
use crate::domain::state::{CardGuess, CardId, EntityId, Game, GuessAttempt, State};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::engine::active::EnumSet;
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
        crate::domain::state::EntityKind::Token(_) => tokens,
        // `get_units_and_tokens`: a Turret não é unidade nem ficha.
        crate::domain::state::EntityKind::Turret => false,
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
        TargetType::Unit | TargetType::UnitOrToken => {
            // `board_order` escrito direto na lista dos candidatos (uma alocação, não duas).
            let mut out = vec![Cand::Entity(0); st.pos.iter().flatten().count()];
            for (e, pos) in st.pos.iter().enumerate() {
                if pos.is_some() {
                    out[st.entities[e].rank as usize] = Cand::Entity(e as EntityId);
                }
            }
            out.retain(|c| matches!(c, Cand::Entity(e) if on_board_kind(e)));
            // As ilusões que contam como lacaios amigos também são oferecidas como unidade, no
            // fim da lista (o Python as acrescenta depois das unidades).
            if !tokens && crate::engine::active::illusion_minion_team(game, st).is_some() {
                out.extend(
                    st.board_order()
                        .into_iter()
                        .filter(|e| crate::engine::active::is_equivalent_illusion(game, st, *e))
                        .map(Cand::Entity),
                );
            }
            out
        }
        TargetType::Card | TargetType::Number => Vec::new(),
    }
}

/// As casas oferecidas numa seleção de casa, na ordem do Python (`Board::py_order`), já sem as
/// que algum filtro com lista barata (`Bound::tiles`) recusa: o resultado é o mesmo de varrer o
/// mapa inteiro e testar cada casa (os filtros rodam depois, nesta lista, como antes), só que
/// sem pagar o mapa todo (572 casas) por seleção.
fn hex_candidates<'a>(
    game: &Game,
    bound: impl Iterator<Item = &'a crate::engine::filters::Bound>,
) -> Vec<Cand> {
    let shortest = bound
        .filter_map(|b| b.tiles(game))
        .min_by_key(|tiles| tiles.len());
    let Some(tiles) = shortest else {
        return game.board.py_order.iter().map(|&t| Cand::Tile(t)).collect();
    };
    // Em ordem de `py_order` sem ordenar: um bit por posição (os mapas têm até 806 casas), lido
    // do menor para o maior. Passou de 1024 casas, ordena.
    let board = &game.board;
    if board.py_order.len() > 1024 {
        let mut tiles = tiles.into_owned();
        tiles.sort_unstable_by_key(|&t| board.py_rank[t as usize]);
        return tiles.into_iter().map(Cand::Tile).collect();
    }
    let mut bits = [0u64; 16];
    for &t in tiles.iter() {
        let rank = board.py_rank[t as usize] as usize;
        bits[rank >> 6] |= 1 << (rank & 63);
    }
    let mut out = Vec::with_capacity(tiles.len());
    for (w, mut word) in bits.into_iter().enumerate() {
        while word != 0 {
            let rank = w * 64 + word.trailing_zeros() as usize;
            out.push(Cand::Tile(board.py_order[rank]));
            word &= word - 1;
        }
    }
    out
}

/// `_get_effective_filters`: os filtros que a seleção de unidade acrescenta aos da carta
/// (exclui quem age e os imunes), se a carta já não os trouxe.
pub fn implied_filters(
    target: TargetType,
    filters: &[Filter],
    skip_self: bool,
    skip_immunity: bool,
) -> [Option<Filter>; 2] {
    // No máximo dois, e a lista era um `Vec` por seleção: cada vaga é um `Option` na pilha.
    let mut extra = [None, None];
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
            extra[0] = Some(Filter::ExcludeIdentity {
                exclude_self: true,
                exclude_keys: Vec::new(),
            });
        }
        if !skip_immunity && !has(|f| matches!(f, Filter::Immunity)) {
            extra[1] = Some(Filter::Immunity);
        }
    }
    extra
}

/// `SelectStep` (`steps/selection.py`). Dos filtros de propriedade de carta estão portados
/// `card_action_types`, `card_colors`, `card_color_key`, `card_is_basic`, `card_states` e
/// `card_is_active`; os
/// outros entram quando um efeito precisar deles.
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
    /// cada número é ensaiado antes de ser oferecido. `Box<[_]>` (16 bytes, não os 24 do `Vec`): com os
    /// campos de carta do Snorri o `SelectStep` só fica nos 128 bytes assim.
    pub number_options: Box<[(i64, &'static str)]>,
    pub card_container: CardContainer,
    /// `card_containers=[card_container, card_then]`: junta os candidatos de um segundo lugar,
    /// depois dos do primeiro (nenhum efeito usa mais de dois).
    pub card_then: Option<CardContainer>,
    /// `restrict_played_to_shields`: da mesa, só as cartas com um DISCARD_SHIELD ativo do herói
    /// (`get_active_shield_cards`) entram, e não todas as jogadas.
    pub restrict_played_to_shields: bool,
    /// `include_facedown`: no descarte e na mesa, a carta virada para baixo também entra (ela
    /// perdeu a identidade; só vale para quem apenas move a carta entre lugares).
    pub include_facedown: bool,
    /// `card_action_types`: só cartas cuja ação primária impressa está na lista (vazia: qualquer).
    pub card_action_types: EnumSet<Action>,
    /// `card_colors`: só cartas destas cores (vazia: qualquer).
    pub card_colors: EnumSet<Color>,
    /// `card_color_key`: a cor guardada no contexto entra na lista de `card_colors`.
    pub card_color_key: Option<Key>,
    /// `card_is_basic`: só cartas básicas (`true`) ou só as que não são (`false`).
    pub card_is_basic: Option<bool>,
    /// `card_states`: só cartas num destes estados (vazio: qualquer).
    pub card_states: EnumSet<CardState>,
    /// `card_is_active`: só cartas com efeito ativo (`true`) ou só as sem (`false`).
    pub card_is_active: Option<bool>,
    /// `selected_card_color_key`: recebe a cor da carta escolhida (`None` se ela não tem cor).
    pub selected_card_color_key: Option<Key>,
    /// `selected_card_tier_key`: recebe o nível da carta escolhida.
    pub selected_card_tier_key: Option<Key>,
    /// `card_tier_key`: só cartas do nível guardado no contexto (sem valor nele, qualquer um).
    pub card_tier_key: Option<Key>,
    /// `card_has_item`: só cartas com um atributo de item (`true`) ou só as sem (`false`).
    pub card_has_item: Option<bool>,
    /// `exclude_card_states`: tira as cartas num destes estados.
    pub exclude_card_states: EnumSet<CardState>,
    /// `exclude_card_id_keys` (só uma chave, o único uso: "escolha duas cartas diferentes"): a
    /// carta guardada nela não é oferecida.
    pub exclude_card_key: Option<Key>,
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
            number_options: Box::default(),
            card_container: CardContainer::Hand,
            card_then: None,
            restrict_played_to_shields: false,
            include_facedown: false,
            card_action_types: EnumSet::default(),
            card_colors: EnumSet::default(),
            card_color_key: None,
            card_is_basic: None,
            card_states: EnumSet::default(),
            card_is_active: None,
            selected_card_color_key: None,
            selected_card_tier_key: None,
            card_tier_key: None,
            card_has_item: None,
            exclude_card_states: EnumSet::default(),
            exclude_card_key: None,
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
            number_options: labelled.into(),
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

    /// As cartas que a seleção de carta considera, de `hero`: os lugares na ordem, depois os
    /// filtros de propriedade (`resolve` do Python, ramo `TargetType.CARD`). O baralho é a lista
    /// mestra do herói (todas as cartas dele), por isso quase sempre vem com `card_states`.
    fn card_candidates(&self, game: &Game, st: &State, hero: u8) -> Vec<Cand> {
        let h = &st.heroes[hero as usize];
        let containers = [Some(self.card_container), self.card_then];
        let key_color = match self.card_color_key.and_then(|k| st.ctx.some(k)) {
            Some(Val::Color(c)) => Some(*c),
            _ => None,
        };
        let key_tier = match self.card_tier_key.and_then(|k| st.ctx.some(k)) {
            Some(Val::Tier(t)) => Some(*t),
            _ => None,
        };
        let excluded = match self.exclude_card_key.and_then(|k| st.ctx.some(k)) {
            Some(Val::Card(c)) => Some(*c),
            _ => None,
        };
        let filters_color = !self.card_colors.is_empty() || key_color.is_some();
        // Virada para baixo no descarte ou na mesa, a carta perdeu a identidade: não é oferecida
        // (sem `include_facedown`) e nunca passa por um filtro de identidade.
        let wants_identity = !self.card_action_types.is_empty()
            || filters_color
            || key_tier.is_some()
            || self.card_is_basic.is_some();
        let drops_facedown = !self.include_facedown
            && containers
                .iter()
                .flatten()
                .any(|c| matches!(c, CardContainer::Discard | CardContainer::Played));
        let keep = |c: CardId| {
            let (def, inst) = (&game.cards[c as usize], st.cards[c as usize]);
            let lost =
                inst.facedown && matches!(inst.state, CardState::Discard | CardState::Resolved);
            !(lost && (drops_facedown || wants_identity))
                && excluded != Some(c)
                && (self.card_action_types.is_empty()
                    || def
                        .primary_action
                        .is_some_and(|a| self.card_action_types.contains(&a)))
                && (!filters_color
                    || def
                        .color
                        .is_some_and(|x| self.card_colors.contains(&x) || key_color == Some(x)))
                && key_tier.is_none_or(|t| def.tier == t)
                // Com `allowed_card_ids` do `ForceDiscardStep`, as cartas-escudo da mesa entram
                // quer sejam básicas ou não: a restrição é só da mão.
                && self.card_is_basic.is_none_or(|basic| {
                    (def.tier == Tier::Untiered) == basic
                        || (self.restrict_played_to_shields && inst.state != CardState::Hand)
                })
                && self
                    .card_has_item
                    .is_none_or(|item| def.item.is_some() == item)
                && (self.card_states.is_empty() || self.card_states.contains(&inst.state))
                && !self.exclude_card_states.contains(&inst.state)
                && self
                    .card_is_active
                    .is_none_or(|a| crate::engine::rules::card_is_active(game, st, c) == a)
        };
        let mut cards = Vec::new();
        let mut offer = |c: CardId| {
            if keep(c) {
                cards.push(Cand::Card(c));
            }
        };
        for container in containers.into_iter().flatten() {
            match container {
                CardContainer::Hand => h.hand.iter().for_each(|&c| offer(c)),
                CardContainer::Played if self.restrict_played_to_shields => {
                    crate::engine::active::active_shield_cards(st, hero)
                        .into_iter()
                        .for_each(&mut offer)
                }
                CardContainer::Played => h.played.iter().flatten().for_each(|&c| offer(c)),
                CardContainer::Discard => h.discard.iter().for_each(|&c| offer(c)),
                CardContainer::Deck => game.heroes[hero as usize].deck.clone().for_each(&mut offer),
            }
        }
        cards
    }

    /// `_store_selected_card_metadata`: a cor da carta escolhida vai para `selected_card_color_key`.
    fn store_selected_card(&self, game: &Game, st: &mut State, card: CardId) {
        if let Some(key) = self.selected_card_color_key {
            let v = game.cards[card as usize]
                .color
                .map_or(Val::None, Val::Color);
            st.ctx.set(key, v);
        }
        if let Some(key) = self.selected_card_tier_key {
            st.ctx.set(key, Val::Tier(game.cards[card as usize].tier));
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
        let implied = implied_filters(
            self.target,
            &self.filters,
            self.skip_self_filter,
            self.skip_immunity_filter,
        );
        // Os filtros de alcance primeiro, os outros depois, cada grupo na ordem de antes: a
        // seleção roda os de alcance, depois `can_be_targeted`, depois os outros, e assim não
        // pergunta a cada candidato de que grupo cada filtro é.
        let all = || self.filters.iter().chain(implied.iter().flatten());
        let bound: Vec<crate::engine::filters::Bound> = all()
            .filter(|f| f.is_range())
            .chain(all().filter(|f| !f.is_range()))
            .map(|f| f.bind(game, st))
            .collect();
        let (ranged, others) = bound.split_at(all().filter(|f| f.is_range()).count());
        let candidates: Vec<Cand> = match self.target {
            TargetType::Hex => hex_candidates(game, bound.iter()),
            TargetType::Unit | TargetType::UnitOrToken => board_candidates(self.target, game, st),
            TargetType::Number => self.number_options.iter().map(|n| Cand::Num(n.0)).collect(),
            TargetType::Card => {
                let hero = self
                    .context_hero
                    .and_then(|h| h.resolve(st))
                    .unwrap_or(actor);
                self.card_candidates(game, st, hero)
            }
        };
        let valid: Vec<Cand> = candidates
            .into_iter()
            .filter(|c| ranged.iter().all(|b| b.check(game, st, *c)))
            .filter(|c| match c {
                // `can_be_targeted`, só para unidades: os dois no tabuleiro e nada bloqueando a visão.
                Cand::Entity(e)
                    if !matches!(
                        st.entities[*e as usize].kind,
                        crate::domain::state::EntityKind::Token(_)
                    ) =>
                {
                    actor_e.is_some_and(|a| crate::engine::active::can_be_targeted(game, st, a, *e))
                }
                _ => true,
            })
            .filter(|c| others.iter().all(|b| b.check(game, st, *c)))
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
            if let Cand::Card(c) = valid[0] {
                self.store_selected_card(game, st, c);
            }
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
                if let Cand::Card(card) = c {
                    self.store_selected_card(game, st, card);
                }
                base.pending = None;
                return StepResult::done();
            }
        }
        let mut offered = valid;
        let labelled = self.target == TargetType::Number
            && self.number_options.iter().any(|n| !n.1.is_empty());
        if labelled && offered.len() > 1 && st.probe_depth <= 2 {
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
                offered
                    .iter()
                    .find(|c| does(c))
                    .into_iter()
                    .copied()
                    .collect()
            } else {
                offered.iter().filter(|c| does(c)).copied().collect()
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
            .chain(implied.iter().flatten())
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
            st.pos[actor as usize].is_some()
                && st.pos[e as usize].is_some()
                && !(crate::engine::active::has_type(
                    st,
                    crate::engine::active::EffectType::LosBlocker,
                ) && crate::engine::active::line_of_sight_blocked(game, st, actor, e))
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

/// `ChooseCardColorStep` (`steps/selection.py`): um jogador nomeia uma das cinco cores. Quem
/// responde é o herói da chave `player_key` (sem valor nela, quem age). Resposta que não é cor
/// pede de novo.
pub fn choose_card_color(
    output_key: Key,
    player_key: Option<Key>,
    prompt: &'static str,
    base: &mut Base,
    st: &mut State,
) -> StepResult {
    let player = match player_key.and_then(|k| st.ctx.entity(k)) {
        Some(e) => st.hero_of(e),
        None => st.actor_hero(),
    };
    let Some(player) = player else {
        return StepResult::done();
    };
    if let Some(Sel::Color(c)) = base.pending.take() {
        st.ctx.set(output_key, Val::Color(c));
        return StepResult::done();
    }
    st.ask(Request::new(
        ReqKind::SelectOption,
        Player::Hero(player),
        Prompt::new(prompt),
        Color::NAMEABLE.iter().map(|c| Sel::Color(*c)).collect(),
    ))
}

/// `_record_guess_attempt` (`steps/selection.py`): grava uma tentativa no palpite público do
/// estado. A tentativa 1, ou um palpite de outro herói, começa um palpite novo.
fn record_guess_attempt(st: &mut State, attempt: GuessAttempt) {
    let Some(guesser) = st.actor_hero() else {
        return;
    };
    let mut guess = match st.card_guess.take() {
        Some(g) if g.guesser == guesser && attempt.attempt != 1 => g,
        _ => Box::new(CardGuess {
            guesser,
            attempts: Vec::new(),
        }),
    };
    guess.attempts.retain(|a| a.attempt != attempt.attempt);
    guess.attempts.push(attempt);
    guess.attempts.sort_by_key(|a| a.attempt);
    st.card_guess = Some(guess);
}

/// `GuessCardColorStep` (`steps/selection.py`): quem age palpita a cor de uma carta virada do
/// alvo. As opções são as cores que podem estar na mão do alvo.
#[derive(Clone, Debug)]
pub struct GuessCardColor {
    pub output_key: Key,
    pub victim_key: Option<Key>,
    pub card_key: Option<Key>,
    pub attempt: u8,
    /// `selection_announced`: a carta posta para o palpite já foi anunciada.
    pub announced: bool,
}

impl GuessCardColor {
    /// As cores que podem estar na mão do alvo, do ponto de vista de quem palpita: as da mão e
    /// as cartas viradas para baixo fora dela (jogadas, descarte, carta da vez). O baralho
    /// nunca conta. Sem nenhuma, as cinco.
    fn valid_colors(&self, game: &Game, st: &State) -> Vec<Sel> {
        let victim = self
            .victim_key
            .and_then(|k| st.ctx.entity(k))
            .and_then(|e| st.hero_of(e));
        if let Some(v) = victim {
            let hs = &st.heroes[v as usize];
            let facedown = |c: &CardId| st.cards[*c as usize].facedown;
            let outside = hs
                .played
                .iter()
                .flatten()
                .chain(hs.discard.iter())
                .chain(hs.current.iter())
                .filter(|c| facedown(c));
            let possible: Vec<Color> = hs
                .hand
                .iter()
                .chain(outside)
                .filter_map(|c| game.cards[*c as usize].color)
                .collect();
            let restricted: Vec<Sel> = Color::NAMEABLE
                .iter()
                .filter(|c| possible.contains(c))
                .map(|c| Sel::Color(*c))
                .collect();
            if !restricted.is_empty() {
                return restricted;
            }
        }
        Color::NAMEABLE.iter().map(|c| Sel::Color(*c)).collect()
    }

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        if let Some(Sel::Color(c)) = base.pending.take() {
            st.ctx.set(self.output_key, Val::Color(c));
            return StepResult::done();
        }
        let Some(player) = st.actor_hero() else {
            return StepResult::done();
        };
        let options = self.valid_colors(game, st);
        let victim = self.victim_key.and_then(|k| st.ctx.entity(k));
        let card = match self.card_key.and_then(|k| st.ctx.some(k)) {
            Some(Val::Card(c)) => Some(*c),
            _ => None,
        };
        if let (false, Some(victim_e), Some(card)) = (self.announced, victim, card) {
            // Só o fato público de que uma carta virada foi posta para o palpite; a identidade
            // dela continua privada até a revelação.
            record_guess_attempt(
                st,
                GuessAttempt {
                    attempt: self.attempt,
                    victim: victim_e,
                    card,
                    guessed: None,
                    actual: None,
                    correct: None,
                },
            );
            let (actor, attempt) = (st.current_actor, i32::from(self.attempt));
            st.emit(|| {
                GameEvent::new(EventType::CardSelectedForGuess)
                    .actor(actor)
                    .target(victim_e)
                    .meta("attempt", attempt)
            });
            self.announced = true;
        }
        st.ask(Request::new(
            ReqKind::SelectOption,
            Player::Hero(player),
            "Guess the card's color",
            options,
        ))
    }
}

/// `RevealAndResolveGuessStep` (`steps/selection.py`): vira a carta escolhida e compara a cor com
/// o palpite. Guarda `True` em uma das duas chaves (a outra fica `None`).
#[derive(Clone, Debug)]
pub struct RevealAndResolveGuess {
    pub card_key: Key,
    pub guess_key: Key,
    pub victim_key: Key,
    pub correct_key: Key,
    pub wrong_key: Key,
    pub attempt: u8,
}

impl RevealAndResolveGuess {
    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        let card = match st.ctx.some(self.card_key) {
            Some(Val::Card(c)) => *c,
            _ => return StepResult::done(),
        };
        let guessed = match st.ctx.some(self.guess_key) {
            Some(Val::Color(c)) => *c,
            _ => return StepResult::done(),
        };
        let Some(victim_e) = st.ctx.entity(self.victim_key) else {
            return StepResult::done();
        };
        let Some(victim) = st.hero_of(victim_e) else {
            return StepResult::done();
        };
        if !st.heroes[victim as usize].hand.contains(&card) {
            return StepResult::done();
        }
        let actual = game.cards[card as usize].color;
        let correct = Some(guessed) == actual;
        st.record_reveal(game, victim, card);
        let flag = |on: bool| if on { Val::Bool(true) } else { Val::None };
        st.ctx.set(self.correct_key, flag(correct));
        st.ctx.set(self.wrong_key, flag(!correct));
        // A revelação vaza informação da mão para quem age: voltar atrás dela deixaria palpitar
        // de novo sabendo (uma fronteira de segmento, não um congelamento).
        st.ctx.set(Key::RollbackReanchorPending, Val::Bool(true));
        record_guess_attempt(
            st,
            GuessAttempt {
                attempt: self.attempt,
                victim: victim_e,
                card,
                guessed: Some(guessed),
                actual,
                correct: Some(correct),
            },
        );
        let (actor, attempt) = (st.current_actor, i32::from(self.attempt));
        st.emit(|| {
            GameEvent::new(EventType::GuessedCardRevealed)
                .actor(actor)
                .target(victim_e)
                .meta("attempt", attempt)
                .meta("card_id", V::Card(card))
                .meta("card_name", V::CardName(card))
                .meta("card_color", V::from(actual))
                .meta("guessed_color", V::Color(guessed))
                .meta("guess_correct", correct)
        });
        StepResult::done()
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
    StepResult::then(turn_steps(game, st, w, flip_after))
}
