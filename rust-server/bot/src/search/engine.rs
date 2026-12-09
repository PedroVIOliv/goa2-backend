//! O laço da busca: o simulador, a descida, a continuação, a retropropagação e a trava.
//!
//! Referência: `ismcts/engine.py` (`_Simulator.advance`, `apply_ours`, `_rollout`, `_simulate`,
//! `search`) e `strategy.py` (`ISMCTSStrategy.select`). Os nomes do Python estão nos comentários
//! onde a conta é a mesma.

use super::guard::progress;
use super::key::{Key, hand_keys, request_keys};
use super::leaf::{Leaf, LeafAt};
use super::lock::{self, Stat};
use super::tree::{NodeId, ROOT, Rule, Tree};
use super::{
    Control, Outcome, Root, RootKind, Scratch, SearchConfig, SearchError, SimTrace, Skipped, Watch,
    team_of,
};
use crate::agent::{Answer, Plan};
use crate::determinize::determinize;
use crate::driver::{Winner, winner_of};
use crate::thumb::Thumb;
use goa2::domain::board::Team;
use goa2::domain::state::{Game, Phase, State};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Player, ReqKind, Request, Sel, process_stack, submit_input};
use goa2::py::PyRandom;

/// `DecisionDescriptor`: o que o simulador entrega à busca.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Decision {
    /// O planejamento de um herói nosso; `window` é a janela da segunda carta (o "terminei").
    Card { hero: u8, window: bool },
    /// O pedido em aberto (`State::request`), dirigido a um herói nosso.
    Input,
    /// O jogo acabou.
    Over,
}

/// `terminal_reward`: 1 se `team` ganhou, 0 se perdeu; falha fechada sem vencedor.
pub(crate) fn terminal_reward(game: &Game, st: &State, team: Team) -> Result<f64, SearchError> {
    let side = match winner_of(st) {
        Some(Winner::Team(t)) => t,
        Some(Winner::Hero(h)) => {
            team_of(game, h).ok_or(SearchError::Internal("an unknown winning hero"))?
        }
        None => return Err(SearchError::NoWinner),
    };
    Ok(if side == team { 1.0 } else { 0.0 })
}

/// `AgentContinuationPolicy.choose`: o lance que `thumb` escolhe numa decisão; tem de ser um dos
/// `legal` (a ordem e a chave são as da árvore). A folha hybrid usa a mesma conta com a regra de
/// bolso dela.
pub(crate) fn continuation_key(
    thumb: &mut Thumb,
    game: &Game,
    st: &State,
    decision: Decision,
    legal: &[Key],
) -> Result<Key, SearchError> {
    let key = match decision {
        Decision::Card { hero, .. } => match thumb.choose_planning(game, st, hero) {
            Plan::Commit(card) => Key::Card(card),
            Plan::Finish | Plan::Pass => Key::Finish,
        },
        Decision::Input => {
            let req = st
                .request
                .as_ref()
                .ok_or(SearchError::Internal("an input decision without a request"))?;
            match thumb.respond(game, st, req) {
                Some(Answer::Sel(sel)) => Key::of(sel),
                Some(Answer::Skip) => Key::Skip,
                _ => return Err(SearchError::NoAnswer("the continuation")),
            }
        }
        Decision::Over => return Err(SearchError::Internal("a continuation after the end")),
    };
    if legal.contains(&key) {
        Ok(key)
    } else {
        Err(SearchError::IllegalContinuation)
    }
}

/// `legal_keys(decision)`: os lances da decisão, na ordem do motor (`out` é limpo antes).
pub(crate) fn legal_keys(st: &State, decision: Decision, out: &mut Vec<Key>) {
    match decision {
        Decision::Card { hero, window } => hand_keys(&st.heroes[hero as usize].hand, window, out),
        Decision::Input => match st.request.as_ref() {
            Some(req) => request_keys(req, out),
            None => out.clear(),
        },
        Decision::Over => out.clear(),
    }
}

/// O que uma simulação devolve para quem conta.
struct SimOut {
    child: Option<usize>,
    value: f64,
    depth: usize,
}

/// `_branchable`: a busca só ramifica onde a escolha está nas opções. O pedido de upgrade do
/// Python não tem opções (o do motor lista as cartas de todos os pares): nunca é nó.
fn branchable(req: &Request) -> bool {
    !req.options.is_empty() && req.kind != ReqKind::UpgradePhase
}

/// `_next_uncommitted` (a ordem de `_inspect_planning`): o primeiro herói, na ordem da mesa, que
/// deve uma carta, uma segunda carta ou o "terminei".
pub(crate) fn next_uncommitted(game: &Game, st: &State) -> Option<(u8, bool)> {
    for hero in 0..st.heroes.len() as u8 {
        if planning_open_for_second_card(game, st, hero) {
            return Some((hero, true));
        }
        if st.pending_inputs.iter().any(|(h, _)| *h == hero) {
            continue;
        }
        return Some((hero, false));
    }
    None
}

/// O simulador e a busca de uma decisão. Vive o tempo de uma chamada de `Search::run`.
pub(crate) struct Engine<'a> {
    pub(crate) game: &'a Game,
    pub(crate) thumb: &'a mut Thumb,
    /// A regra de bolso só do prior da raiz (`root_prior` do Python), se o agente tem uma.
    pub(crate) root_thumb: Option<&'a mut Thumb>,
    pub(crate) leaf: &'a mut dyn Leaf,
    /// O prazo e o pedido de parar (do servidor ao vivo).
    pub(crate) control: Control<'a>,
    /// Quantas conferências de prazo já passaram: o relógio só é lido a cada 8.
    pub(crate) ticks: u32,
    pub(crate) cfg: &'a SearchConfig,
    pub(crate) tree: &'a mut Tree,
    pub(crate) s: &'a mut Scratch,
    pub(crate) rng: PyRandom,
    pub(crate) owned: &'a [u8],
    pub(crate) owner: u8,
    /// `our_team`.
    pub(crate) team: Team,
    /// `context.current_owner_id`: o dono da última decisão vista.
    pub(crate) cur_owner: u8,
}

impl Engine<'_> {
    // --- o prazo ------------------------------------------------------------------------------

    /// `_check_deadline` e o pedido de parar, a cada passo do simulador. Sem prazo nem pedido
    /// (a geração) é um desvio só; com, o relógio é lido a cada 8 passos (um passo custa
    /// microssegundos, e a leitura uns 20 ns).
    #[inline]
    fn check(&mut self) -> Result<(), SearchError> {
        if !self.control.active() {
            return Ok(());
        }
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks & 7 != 0 {
            return Ok(());
        }
        self.check_now()
    }

    /// A conferência de verdade: o pedido de parar e depois o prazo.
    fn check_now(&self) -> Result<(), SearchError> {
        use std::sync::atomic::Ordering;
        if self
            .control
            .cancel
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            return Err(SearchError::Cancelled);
        }
        if self
            .control
            .deadline
            .is_some_and(|d| std::time::Instant::now() >= d)
        {
            return Err(SearchError::Deadline);
        }
        Ok(())
    }

    // --- o simulador ---------------------------------------------------------------------

    /// `_is_owned_request`: o pedido é de um herói que o time busca controla (num pedido de time,
    /// basta um deles estar nele). O pedido simultâneo (upgrade) nunca é nosso.
    fn owned_request(&self, req: &Request) -> bool {
        match req.player {
            Player::Hero(h) => self.owned.contains(&h),
            Player::Team(t) => self.owned.iter().any(|&h| team_of(self.game, h) == Some(t)),
            Player::Simultaneous => false,
        }
    }

    /// `_Simulator.advance`: anda até uma decisão nossa ou o fim do jogo. O que não é nosso
    /// (o planejamento dos outros, os pedidos que não são nossos ou não ramificam) a regra de
    /// bolso do time responde. `resp` é a resposta que o avanço aplica primeiro.
    fn advance(&mut self, st: &mut State, mut resp: Option<Sel>) -> Result<Decision, SearchError> {
        self.s.guard.begin_advance();
        loop {
            self.s.guard.step()?;
            // `_check_deadline` dentro do laço do simulador (`engine.py:603`).
            self.check()?;
            if let Some(sel) = resp.take() {
                self.s.guard.transition(st)?;
                submit_input(st, sel).map_err(SearchError::Engine)?;
                process_stack(self.game, st);
            }
            if st.phase == Phase::GameOver {
                return Ok(Decision::Over);
            }
            if let Some(req) = st.request.as_ref() {
                if self.owned_request(req) && branchable(req) {
                    return Ok(Decision::Input);
                }
                // Pedido de outro (ou sem ramo, como o upgrade): a regra de bolso responde. A
                // resposta só é aplicada na volta seguinte (o `known_fingerprint` do Python).
                let fp = self.s.guard.fingerprint(st);
                self.s.guard.transition(st)?;
                if self.s.guard.repeated_input(fp) {
                    return Err(progress("repeated environment input decision", st));
                }
                let kind = req.kind;
                match self.thumb.respond(self.game, st, req) {
                    Some(Answer::Sel(sel)) => resp = Some(sel),
                    Some(Answer::Skip) => resp = Some(Sel::Choice(Choice::Skip)),
                    Some(Answer::Upgrade { card, .. }) => resp = Some(Sel::Card(card)),
                    // O upgrade se abstém quando não há o que oferecer agora: o condutor avança a
                    // pilha e pergunta de novo (a guarda acima pega o laço).
                    None if kind == ReqKind::UpgradePhase => process_stack(self.game, st),
                    None => return Err(SearchError::NoAnswer("an environment request")),
                }
                continue;
            }
            if st.phase == Phase::Planning
                && let Some((hero, window)) = next_uncommitted(self.game, st)
            {
                if self.owned.contains(&hero) {
                    return Ok(Decision::Card { hero, window });
                }
                // O compromisso de quem não é nosso (colega ou inimigo): a regra de bolso do time.
                let fp = self.s.guard.fingerprint(st);
                self.s.guard.transition(st)?;
                if self.s.guard.repeated_planning(fp, hero, window) {
                    return Err(progress("repeated environment planning decision", st));
                }
                let plan = self.thumb.choose_planning(self.game, st, hero);
                self.apply_plan(st, hero, plan)?;
                continue;
            }
            // Ninguém deve nada: empurra a pilha (`session.advance()` sem resposta).
            self.s.guard.transition(st)?;
            let before = self.s.guard.fingerprint(st);
            process_stack(self.game, st);
            if st.phase != Phase::GameOver && st.request.is_none() {
                let after = self.s.guard.fingerprint(st);
                if before == after {
                    return Err(progress("unchanged ACTION_COMPLETE", st));
                }
            }
        }
    }

    /// Aplica o planejamento de `hero` (o da regra de bolso ou o nosso) e, se fechou a fase, roda a
    /// pilha: o que o condutor faz em `apply`.
    fn apply_plan(&mut self, st: &mut State, hero: u8, plan: Plan) -> Result<(), SearchError> {
        match plan {
            Plan::Commit(card) => commit_card(self.game, st, hero, card),
            Plan::Finish => finish_planning(self.game, st, hero),
            Plan::Pass => pass_turn(self.game, st, hero),
        }
        .map_err(SearchError::Engine)?;
        if st.phase != Phase::Planning {
            process_stack(self.game, st);
        }
        Ok(())
    }

    /// `_Simulator.apply_ours`: aplica o lance `key` da decisão (`None`: a decisão forçada, o
    /// passe da mão vazia) e anda até a próxima.
    fn apply_ours(
        &mut self,
        st: &mut State,
        decision: Decision,
        key: Option<Key>,
    ) -> Result<Decision, SearchError> {
        match decision {
            Decision::Card { hero, .. } => {
                let hand = &st.heroes[hero as usize].hand;
                let card = match key {
                    Some(Key::Card(c)) if hand.contains(&c) => Some(c),
                    _ => None,
                };
                let plan = if card.is_none() && planning_open_for_second_card(self.game, st, hero) {
                    Plan::Finish
                } else {
                    match card {
                        Some(c) if !hand.is_empty() => Plan::Commit(c),
                        _ => Plan::Pass,
                    }
                };
                self.apply_plan(st, hero, plan)?;
                self.advance(st, None)
            }
            Decision::Input => {
                let req = st
                    .request
                    .as_ref()
                    .ok_or(SearchError::Internal("an input decision without a request"))?;
                let sel = match key {
                    Some(k) => k
                        .selection()
                        .ok_or(SearchError::Internal("a planning key at a request"))?,
                    None if req.can_skip => Sel::Choice(Choice::Skip),
                    None => return Err(SearchError::Internal("a forced request that cannot skip")),
                };
                self.advance(st, Some(sel))
            }
            Decision::Over => Err(SearchError::Internal("a move after the game is over")),
        }
    }

    /// `legal_keys(decision)`.
    fn legal_of(&self, st: &State, decision: Decision, out: &mut Vec<Key>) {
        legal_keys(st, decision, out);
    }

    /// `_decision_owner_id`: o dono da decisão. Num pedido de time, quem já era o dono, se é do
    /// time, senão o dono da raiz.
    fn track_owner(&mut self, st: &State, decision: Decision) {
        match decision {
            Decision::Card { hero, .. } => self.cur_owner = hero,
            Decision::Input => {
                if let Some(req) = st.request.as_ref() {
                    match req.player {
                        Player::Hero(h) => self.cur_owner = h,
                        Player::Team(t) => {
                            if team_of(self.game, self.cur_owner) != Some(t)
                                && team_of(self.game, self.owner) == Some(t)
                            {
                                self.cur_owner = self.owner;
                            }
                        }
                        Player::Simultaneous => {}
                    }
                }
            }
            Decision::Over => {}
        }
    }

    /// `terminal_reward`: 1 se o time que busca ganhou, 0 se perdeu; falha fechada sem vencedor.
    fn terminal_reward(&self, st: &State) -> Result<f64, SearchError> {
        terminal_reward(self.game, st, self.team)
    }

    // --- a continuação ----------------------------------------------------------------------

    /// `AgentContinuationPolicy.choose`: o lance da regra de bolso numa decisão nossa; tem de ser
    /// um dos legais.
    fn continuation(
        &mut self,
        st: &State,
        decision: Decision,
        legal: &[Key],
    ) -> Result<Key, SearchError> {
        continuation_key(self.thumb, self.game, st, decision, legal)
    }

    /// `_rollout` (`BOUNDED_CONTINUATION`): a regra de bolso joga por nós até `cutoff_rounds`
    /// rodadas passarem; depois a folha dá a nota. Devolve a recompensa em [0, 1].
    fn rollout(&mut self, st: &mut State, decision: Decision) -> Result<f64, SearchError> {
        self.s.guard.begin_rollout();
        let mut legal = std::mem::take(&mut self.s.legal_roll);
        let out = self.rollout_with(st, decision, &mut legal);
        self.s.legal_roll = legal;
        out
    }

    fn rollout_with(
        &mut self,
        st: &mut State,
        mut decision: Decision,
        legal: &mut Vec<Key>,
    ) -> Result<f64, SearchError> {
        let start_round = st.round;
        while decision != Decision::Over
            && st.round.saturating_sub(start_round) < self.cfg.cutoff_rounds
        {
            self.track_owner(st, decision);
            self.legal_of(st, decision, legal);
            if legal.is_empty() {
                let fp = self.s.guard.fingerprint(st);
                self.s.guard.forced(fp, true, st)?;
                decision = self.apply_ours(st, decision, None)?;
                continue;
            }
            let key = self.continuation(st, decision, legal)?;
            decision = self.apply_ours(st, decision, Some(key))?;
        }
        // O passe forçado da mão vazia é transição do motor, não decisão: passa por ele mesmo com
        // a continuação encerrada, para a folha nunca avaliar uma posição antes dele.
        while decision != Decision::Over {
            self.track_owner(st, decision);
            self.legal_of(st, decision, legal);
            if !legal.is_empty() {
                break;
            }
            let fp = self.s.guard.fingerprint(st);
            self.s.guard.forced(fp, true, st)?;
            decision = self.apply_ours(st, decision, None)?;
        }
        if decision == Decision::Over {
            return self.terminal_reward(st);
        }
        let at = LeafAt {
            game: self.game,
            st,
            perspective: self.team,
            root_viewer: self.owner,
            owner: self.cur_owner,
            decision,
        };
        let value = self.leaf.value(&at)?;
        if !(value.is_finite() && (-1.0..=1.0).contains(&value)) {
            return Err(SearchError::LeafRange(value));
        }
        self.s.leaves.push(value);
        // `_value_to_reward`.
        Ok(0.5 * (value + 1.0))
    }

    // --- o prior -----------------------------------------------------------------------------

    /// `HeuristicPrior.score`: a nota estática da regra de bolso para cada lance de `legal`
    /// (0 onde o lance não tem nota: o "terminei", o "SKIP" de `can_skip`). `out` é limpo antes.
    ///
    /// `root`: a nota é a do prior da raiz, que pode ter regra de bolso própria (`root_prior`).
    fn scores_for(
        &mut self,
        st: &State,
        decision: Decision,
        legal: &[Key],
        out: &mut Vec<f64>,
        root: bool,
    ) {
        out.clear();
        let thumb: &mut Thumb = match self.root_thumb.as_deref_mut() {
            Some(t) if root => t,
            _ => &mut *self.thumb,
        };
        match decision {
            Decision::Card { hero, .. } => {
                thumb.score_hand(self.game, st, hero, &mut self.s.option_scores);
                let hand = &st.heroes[hero as usize].hand;
                for key in legal {
                    let score = match key {
                        Key::Card(c) => hand
                            .iter()
                            .position(|h| h == c)
                            .map_or(0.0, |i| self.s.option_scores[i]),
                        _ => 0.0,
                    };
                    out.push(score);
                }
            }
            Decision::Input => {
                let Some(req) = st.request.as_ref() else {
                    out.resize(legal.len(), 0.0);
                    return;
                };
                thumb.score_options(self.game, st, req, &mut self.s.option_scores);
                for key in legal {
                    // A primeira opção com a chave (`key not in scores`).
                    let score = req
                        .options
                        .iter()
                        .position(|&o| Key::of(o) == *key)
                        .map_or(0.0, |i| self.s.option_scores[i]);
                    out.push(score);
                }
            }
            Decision::Over => out.resize(legal.len(), 0.0),
        }
    }

    /// `sorted(legal, key=weights, reverse=True)`: os índices de `legal` do maior ao menor peso,
    /// os empatados na ordem de `legal` (a ordenação é estável).
    fn order_by(weights: &[f64], order: &mut Vec<u32>) {
        order.clear();
        order.extend(0..weights.len() as u32);
        order.sort_by(|&a, &b| weights[b as usize].total_cmp(&weights[a as usize]));
    }

    // --- uma simulação -----------------------------------------------------------------------

    fn matches_root(&self, st: &State, decision: Decision, kind: RootKind) -> bool {
        match (kind, decision) {
            (RootKind::Card { hero }, Decision::Card { hero: h, .. }) => hero == h,
            (RootKind::Input { kind, player }, Decision::Input) => st
                .request
                .as_ref()
                .is_some_and(|r| r.kind == kind && r.player == player),
            _ => false,
        }
    }

    /// `_simulate`: uma iteração do ISMCTS numa cópia sorteada do estado.
    fn simulate(
        &mut self,
        st: &State,
        kind: RootKind,
        root_legal: &[Key],
        root_has_prior: bool,
    ) -> Result<SimOut, SearchError> {
        let mut legal = std::mem::take(&mut self.s.legal);
        let out = self.simulate_with(st, kind, root_legal, root_has_prior, &mut legal);
        self.s.legal = legal;
        out
    }

    fn simulate_with(
        &mut self,
        st: &State,
        kind: RootKind,
        root_legal: &[Key],
        root_has_prior: bool,
        legal: &mut Vec<Key>,
    ) -> Result<SimOut, SearchError> {
        let mut world = determinize(self.game, st, self.owner, &mut self.rng)?;
        self.s.guard.begin_sim();
        let mut decision = self.advance(&mut world, None)?;
        if !self.matches_root(&world, decision, kind) {
            return Err(SearchError::RootMismatch(
                "the simulation surfaced another decision than the root target",
            ));
        }
        self.cur_owner = self.owner;
        self.s.leaves.clear();
        self.s.path.clear();
        self.s.path.push(ROOT);
        let mut node: NodeId = ROOT;
        let mut value: Option<f64> = None;
        let mut child_of_root: Option<usize> = None;

        while decision != Decision::Over {
            let is_root = node == ROOT;
            self.track_owner(&world, decision);
            if is_root {
                legal.clear();
                legal.extend_from_slice(root_legal);
            } else {
                self.legal_of(&world, decision, legal);
            }
            if legal.is_empty() {
                // Decisão forçada (a mão vazia): sem ramo, só avança.
                let fp = self.s.guard.fingerprint(&world);
                self.s.guard.forced(fp, false, &world)?;
                decision = self.apply_ours(&mut world, decision, None)?;
                continue;
            }

            let (widen_c, widen_alpha) = if is_root {
                (
                    self.cfg.root_widening_c.unwrap_or(self.cfg.widening_c),
                    self.cfg
                        .root_widening_alpha
                        .unwrap_or(self.cfg.widening_alpha),
                )
            } else {
                (self.cfg.widening_c, self.cfg.widening_alpha)
            };

            if self.tree.should_expand(node, legal, widen_c, widen_alpha) {
                // A abertura mostra primeiro o lance que o prior nota mais alto.
                let ordered = if self.cfg.use_prior {
                    if is_root {
                        Self::order_by(&self.s.root_weights, &mut self.s.order);
                    } else {
                        let mut weights = std::mem::take(&mut self.s.weights);
                        self.scores_for(&world, decision, legal, &mut weights, false);
                        Self::order_by(&weights, &mut self.s.order);
                        self.s.weights = weights;
                    }
                    true
                } else {
                    false
                };
                let order = ordered.then_some(self.s.order.as_slice());
                let (at, child) = self.tree.expand(node, legal, &mut self.rng, order)?;
                self.s.path.push(child);
                if is_root {
                    child_of_root = Some(at);
                }
                // `_evaluate_selected_edge`: o lance e a continuação.
                let reached = self.apply_ours(&mut world, decision, Some(legal[at]))?;
                value = Some(self.rollout(&mut world, reached)?);
                break;
            }

            // `node.select`: o root usa o prior (PUCT); fora dele, o UCB1 (ou o PUCT, com
            // `puct_c` positivo, sobre o softmax das notas do nó).
            let (puct_c, use_priors) = if is_root {
                (
                    self.cfg.root_puct_c.unwrap_or(self.cfg.puct_c),
                    root_has_prior,
                )
            } else {
                (self.cfg.puct_c, self.cfg.use_prior && self.cfg.puct_c > 0.0)
            };
            let mut node_priors = std::mem::take(&mut self.s.node_priors);
            let priors: Option<&[f64]> = if use_priors {
                if is_root {
                    Some(&self.s.priors)
                } else {
                    let mut weights = std::mem::take(&mut self.s.weights);
                    self.scores_for(&world, decision, legal, &mut weights, false);
                    let ok = lock::softmax(&weights, &mut node_priors);
                    self.s.weights = weights;
                    ok.then_some(node_priors.as_slice())
                }
            } else {
                None
            };
            let rule = Rule {
                uct_c: self.cfg.uct_c,
                puct_c,
                priors,
            };
            let picked = self
                .tree
                .select(node, legal, rule, &mut self.rng, &mut self.s.top);
            self.s.node_priors = node_priors;
            let at = picked?;
            let child = self
                .tree
                .child(node, legal[at])
                .ok_or(SearchError::Internal(
                    "a selected child that does not exist",
                ))?;
            self.s.path.push(child);
            if is_root {
                child_of_root = Some(at);
            }
            node = child;
            decision = self.apply_ours(&mut world, decision, Some(legal[at]))?;
        }

        let value = match value {
            Some(v) => v,
            None => self.terminal_reward(&world)?,
        };
        for &n in &self.s.path {
            self.tree.update(n, value);
        }
        Ok(SimOut {
            child: child_of_root,
            value,
            depth: self.s.path.len() - 1,
        })
    }

    // --- a busca -----------------------------------------------------------------------------

    /// `search` e `ISMCTSStrategy.select`: valida a raiz, pontua o prior, roda as simulações e
    /// aplica a trava.
    pub(crate) fn search<W: Watch>(
        &mut self,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
        watch: &mut W,
        has_priors: &mut bool,
    ) -> Result<Outcome, SearchError> {
        if legal.is_empty() {
            return Err(SearchError::NoLegal);
        }
        self.tree.reset(self.cfg.iterations as usize + 1);
        self.s.root_stats.clear();
        self.s.root_stats.resize(legal.len(), None);

        // A raiz é validada numa cópia só: o simulador tem de chegar à decisão dita, e os lances
        // de quem chama têm de ser os do motor (o mesmo conjunto, em qualquer ordem).
        let mut validation = st.clone();
        self.s.guard.begin_sim();
        let surfaced = self.advance(&mut validation, None)?;
        if !self.matches_root(&validation, surfaced, root.kind) {
            return Err(SearchError::RootMismatch(
                "the simulator surfaced another decision than the root target",
            ));
        }
        let mut canonical = std::mem::take(&mut self.s.legal);
        self.legal_of(&validation, surfaced, &mut canonical);
        let same = canonical.len() == legal.len()
            && canonical.iter().all(|k| {
                canonical.iter().filter(|c| *c == k).count()
                    == legal.iter().filter(|c| *c == k).count()
            });
        self.s.legal = canonical;
        if !same {
            return Err(SearchError::RootMismatch(
                "the caller's legal moves disagree with the engine's",
            ));
        }
        if legal.len() == 1 {
            return Ok(Outcome {
                best: 0,
                selected: 0,
                skipped: Some(Skipped::Singleton),
                simulations: 0,
            });
        }

        // O prior da raiz, uma vez, na posição de verdade.
        if self.cfg.use_prior {
            let mut weights = std::mem::take(&mut self.s.root_weights);
            self.scores_for(&validation, surfaced, legal, &mut weights, true);
            let mut priors = std::mem::take(&mut self.s.priors);
            let ok = lock::softmax(&weights, &mut priors);
            self.s.root_weights = weights;
            self.s.priors = priors;
            *has_priors = ok;
        }
        if self.cfg.skip_settled_roots && *has_priors {
            let favourites = lock::favourites(&self.s.priors);
            if favourites.len() == 1 {
                return Ok(Outcome {
                    best: favourites[0],
                    selected: favourites[0],
                    skipped: Some(Skipped::Settled),
                    simulations: 0,
                });
            }
        }

        let root_has_prior = *has_priors;
        let mut simulations = 0;
        for _ in 0..self.cfg.iterations {
            // Cada simulação começa conferindo o prazo (`_check_deadline` do laço de `search`).
            let sim = if self.control.active() {
                self.check_now().and_then(|()| {
                    self.simulate_watched(st, root.kind, legal, root_has_prior, watch)
                })
            } else {
                self.simulate_watched(st, root.kind, legal, root_has_prior, watch)
            };
            match sim {
                Ok(()) => simulations += 1,
                // O prazo passou no meio da busca: fica o que já foi somado (a retropropagação só
                // acontece depois de uma simulação inteira), a não ser que nada tenha acabado.
                Err(SearchError::Deadline) if self.tree.node(ROOT).visits > 0 => break,
                Err(e) => return Err(e),
            }
        }

        // `choose_root_action(root, legal, None, None)`: o filho mais robusto.
        for (i, key) in legal.iter().enumerate() {
            self.s.root_stats[i] = self.tree.child(ROOT, *key).map(|c| {
                let n = self.tree.node(c);
                Stat {
                    visits: n.visits,
                    total: n.total,
                    total_sq: n.total_sq,
                }
            });
        }
        let best = lock::robust(&self.s.root_stats).unwrap_or(0);
        let mut selected = best;
        if let Some(z) = self.cfg.evidence_z
            && legal.len() > 1
            && self.tree.node(ROOT).visits > 0
            && root_has_prior
        {
            let defense = matches!(
                root.kind,
                RootKind::Input {
                    kind: ReqKind::SelectCardOrPass,
                    ..
                }
            );
            selected = lock::choose(
                &self.s.root_stats,
                &self.s.priors,
                z,
                defense,
                legal.iter().position(|k| k.is_pass()),
            );
        }
        Ok(Outcome {
            best,
            selected,
            skipped: None,
            simulations,
        })
    }

    /// Uma simulação e o aviso a quem a observa.
    fn simulate_watched<W: Watch>(
        &mut self,
        st: &State,
        kind: RootKind,
        legal: &[Key],
        root_has_prior: bool,
        watch: &mut W,
    ) -> Result<(), SearchError> {
        {
            let words = self.rng.words_drawn();
            let agent = self.thumb.words_drawn(self.owner);
            let sim = self.simulate(st, kind, legal, root_has_prior)?;
            watch.simulated(&SimTrace {
                words: (words, self.rng.words_drawn()),
                agent_words: (agent, self.thumb.words_drawn(self.owner)),
                child: sim.child,
                value: sim.value,
                depth: sim.depth,
                leaves: &self.s.leaves,
            });
        }
        Ok(())
    }
}
