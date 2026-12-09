//! A folha hybrid (B9): `HybridLeaf` do Python (`search/learned.py`).
//!
//! Onde a continuação de 2 rodadas para, a mesma regra de bolso joga até a **próxima fronteira
//! estável** (o começo da vez de um herói ou o planejamento assentado, `tensor::boundary`) e a
//! cabeça de valor da rede dá a nota dessa posição, do ponto de vista de quem busca. A rede só foi
//! treinada em fronteiras estáveis, por isso a folha nunca lhe mostra uma posição no meio de um
//! passo. Se a continuação já parou numa fronteira, a rede a avalia direto, sem jogar nada. Se
//! alguém ganha no caminho, a nota é +1 ou -1, sem rede.
//!
//! **A regra de bolso da folha é uma à parte** (`HeuristicAgent(semente_de_ambiente, live_hints=True)`
//! no `_hybrid_agent` da geração): outro objeto que o `policy` do time, com a mesma semente e o
//! gerador dele, que vive a partida inteira e gasta palavras só aqui. É um `Thumb::for_team` próprio
//! da folha. No Python a folha cria um `_Simulator` com **nenhum** herói "nosso": o primeiro lance
//! (o da decisão em que a continuação parou) sai da continuação e tudo depois, do ambiente; os dois
//! são a mesma regra de bolso, com o mesmo gerador.
//!
//! Referência: `HybridLeaf.evaluate` e `_Simulator.apply_stable_transition_root`
//! (`ismcts/engine.py`). Tudo o que a folha usa de memória é dela, por thread de busca: o rascunho
//! da tradução, o da rede e a regra de bolso; nenhuma alocação por chamada depois da primeira de
//! cada tamanho.

use super::engine::{Decision, continuation_key, legal_keys, next_uncommitted, terminal_reward};
use super::guard::{Guard, progress};
use super::key::{Key, request_keys};
use super::leaf::{Leaf, LeafAt};
use super::{SearchConfig, SearchError};
use crate::agent::{Answer, Plan};
use crate::net::{MAX_EDGES, MAX_RECORDS, Net, Scratch};
use crate::tensor::boundary::{Anchor, Boundary, detect};
use crate::tensor::decision::Translator;
use crate::tensor::translate::Translated;
use crate::thumb::Thumb;
use goa2::domain::state::{Game, Phase, State};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Player, ReqKind, Sel, process_stack_until, submit_input};
use std::sync::Arc;

/// A nota de uma posição numa fronteira estável: a cabeça de valor (`evaluate_stable_value`).
/// `viewer` é o herói dono da raiz (`root_viewer_id`): de quem é a visão da posição.
pub trait StableValue {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError>;
}

/// A rede de verdade: tradução do valor (`Translator::value`) e a cabeça de valor (`Net::value`).
/// Os pesos são só leitura e dividem-se entre as threads (`Arc`); o tradutor (com os caches dele)
/// e os rascunhos são de quem a tem.
pub struct NetValue {
    net: Arc<Net>,
    translator: Translator,
    out: Translated,
    scratch: Scratch,
    /// O teto de entrada desta folha: registros e ligações que uma posição pode ter. Acima dele a
    /// folha devolve erro, em vez de deixar o rascunho da rede crescer até o teto da própria rede.
    ceiling: (usize, usize),
}

impl NetValue {
    /// Os esquemas do tradutor têm de ser os que a rede foi treinada com (`schema_digests`).
    pub fn new(net: Arc<Net>, translator: Translator) -> Result<NetValue, SearchError> {
        if net.schema_digests() != translator.schema_digests() {
            return Err(SearchError::Leaf(
                "the translator schemas are not the ones the net was trained with",
            ));
        }
        let out = translator.blank(crate::tensor::decision::Head::Value);
        Ok(NetValue {
            net,
            translator,
            out,
            scratch: Scratch::new(),
            ceiling: (MAX_RECORDS, MAX_EDGES),
        })
    }

    /// Baixa o teto de entrada da folha (o padrão é o da própria rede: `MAX_RECORDS` registros e
    /// `MAX_EDGES` ligações). O rascunho da rede cresce com a posição, então o teto é o que limita
    /// a memória de cada thread de busca (seção 4.4 do desenho).
    pub fn with_ceiling(mut self, records: usize, edges: usize) -> NetValue {
        self.ceiling = (records.min(MAX_RECORDS), edges.min(MAX_EDGES));
        self
    }

    /// Os bytes que o rascunho da rede tem reservados agora (a capacidade, que só sobe até a maior
    /// posição vista). Os outros rascunhos (a tradução e as tabelas) são medidos pelo alocador no
    /// teste `bot/tests/hybrid.rs`.
    pub fn scratch_bytes(&self) -> usize {
        self.scratch.bytes()
    }

    /// Para as provas: a posição traduzida da última avaliação.
    pub fn last_position(&self) -> &Translated {
        &self.out
    }
}

impl StableValue for NetValue {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        self.translator
            .value(game, st, boundary, viewer, &mut self.out)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        let position = &self.out.position;
        let records: usize = position.tokens.iter().map(|t| t.rows).sum();
        let edges: usize = position.edges.iter().map(|e| e.table.rows).sum();
        if records > self.ceiling.0 || edges > self.ceiling.1 {
            return Err(SearchError::Value(format!(
                "a position of {records} records and {edges} edges is over the leaf ceiling \
                 ({} and {})",
                self.ceiling.0, self.ceiling.1
            )));
        }
        let value = self
            .net
            .value(&self.out.position, &mut self.scratch)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        Ok(f64::from(value))
    }
}

/// Como a folha chegou à posição que vai avaliar.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// A continuação já parou numa fronteira estável: nada foi jogado.
    Already,
    /// A regra de bolso jogou até a fronteira.
    Played,
    /// Alguém ganhou no caminho: a nota é +1 ou -1, sem rede.
    Over,
}

/// A folha hybrid.
pub struct HybridLeaf<V: StableValue> {
    thumb: Thumb,
    /// A semente da regra de bolso da folha, quando a folha recomeça a cada decisão do trabalhador
    /// (`Leaf::restart`).
    seed: Option<Vec<u8>>,
    value: V,
    guard: Guard,
    legal: Vec<Key>,
    /// Como a última avaliação chegou à posição, e qual fronteira (para as provas).
    last: Option<(Reach, Option<Boundary>)>,
}

impl<V: StableValue> HybridLeaf<V> {
    /// `thumb`: a regra de bolso da folha (`Thumb::for_team` com a semente de ambiente do time e
    /// `try_upgrades` desligado: o `HeuristicAgent(seed, live_hints=True)` do `_hybrid_agent`).
    pub fn new(thumb: Thumb, value: V) -> HybridLeaf<V> {
        let cfg = SearchConfig::production(1);
        let mut guard = Guard::default();
        guard.max_steps = cfg.max_advance_steps;
        guard.max_transitions = cfg.max_advance_transitions;
        guard.max_forced = cfg.max_forced_decisions;
        HybridLeaf {
            thumb,
            seed: None,
            value,
            guard,
            legal: Vec::new(),
            last: None,
        }
    }

    /// A folha de um trabalhador da busca paralela: a regra de bolso volta a `seed` no começo de
    /// cada decisão dele (`Leaf::restart`), como a `ArtifactHybridLeaf` que o `root_parallel.py`
    /// manda a cada trabalhador por `pickle`. A de quem busca sozinho vive a partida inteira.
    pub fn restarting_from(mut self, seed: &[u8]) -> HybridLeaf<V> {
        self.seed = Some(seed.to_vec());
        self
    }

    /// Palavras de 32 bits que o gerador da regra de bolso da folha já gastou (o que a conferência
    /// compara com a posição do gerador do Python depois de cada folha).
    pub fn words_drawn(&self) -> u64 {
        self.thumb.words_drawn(0)
    }

    /// Como a última avaliação chegou à posição e em que fronteira.
    pub fn last(&self) -> Option<(Reach, Option<Boundary>)> {
        self.last
    }

    /// O avaliador de valor (o rascunho dele, para medir).
    pub fn value_source(&self) -> &V {
        &self.value
    }

    /// O avaliador de valor, para quem o alimenta de fora (as provas com a nota gravada).
    pub fn value_source_mut(&mut self) -> &mut V {
        &mut self.value
    }

    /// Os bytes que a folha segura entre as chamadas, fora o avaliador: os espaços da guarda e a
    /// lista de lances.
    pub fn bytes(&self) -> usize {
        self.guard.bytes() + self.legal.capacity() * std::mem::size_of::<Key>()
    }

    /// `apply_stable_transition_root`: aplica o lance da regra de bolso em `decision` e joga até a
    /// próxima fronteira estável (ou o fim do jogo). `st` é a cópia da folha.
    fn play_to_boundary(
        &mut self,
        game: &Game,
        st: &mut State,
        decision: Decision,
    ) -> Result<Option<Boundary>, SearchError> {
        // Um `_Simulator` novo: os resumos baratos vistos, as voltas e as decisões repetidas zeram.
        self.guard.begin_sim();
        self.guard.begin_advance();
        let anchor = Anchor::capture(st);
        let stop = |st: &State, _: &goa2::engine::Frame| anchor.reached(st).is_some();

        legal_keys(st, decision, &mut self.legal);
        let key = if self.legal.is_empty() {
            None
        } else {
            Some(continuation_key(
                &mut self.thumb,
                game,
                st,
                decision,
                &self.legal,
            )?)
        };
        let mut resp: Option<Sel> = None;
        match decision {
            Decision::Card { hero, .. } => {
                self.guard.step()?;
                let before = self.guard.fingerprint(st);
                self.guard.transition(st)?;
                let plan = match key {
                    Some(Key::Card(card)) if st.heroes[hero as usize].hand.contains(&card) => {
                        Plan::Commit(card)
                    }
                    Some(Key::Finish) | None if planning_open_for_second_card(game, st, hero) => {
                        Plan::Finish
                    }
                    Some(Key::Finish) | None if st.heroes[hero as usize].hand.is_empty() => {
                        Plan::Pass
                    }
                    _ => {
                        return Err(SearchError::Internal(
                            "a planning key outside canonical legality",
                        ));
                    }
                };
                apply_plan(game, st, hero, plan, stop)?;
                if st.phase != Phase::GameOver && st.request.is_none() {
                    let after = self.guard.fingerprint(st);
                    if before == after {
                        return Err(progress(
                            "unchanged stable-transition planning ACTION_COMPLETE",
                            st,
                        ));
                    }
                }
            }
            Decision::Input => {
                resp = Some(
                    key.and_then(Key::selection)
                        .ok_or(SearchError::Internal("a stable-transition input key"))?,
                );
            }
            Decision::Over => return Err(SearchError::Internal("a leaf at the end of the game")),
        }

        loop {
            if let Some(boundary) = anchor.reached(st) {
                return Ok(Some(boundary));
            }
            if st.phase == Phase::GameOver {
                return Ok(None);
            }
            if resp.is_none() {
                if let Some(req) = st.request.as_ref() {
                    // O pedido de alguém (aqui ninguém é "nosso"): a regra de bolso responde.
                    let fp = self.guard.fingerprint(st);
                    self.guard.forced(fp, false, st)?;
                    self.guard.transition(st)?;
                    let kind = req.kind;
                    if kind != ReqKind::UpgradePhase {
                        if req.player == Player::Simultaneous {
                            return Err(progress(
                                "unsupported simultaneous stable-transition request",
                                st,
                            ));
                        }
                        request_keys(req, &mut self.legal);
                        if self.legal.is_empty() {
                            return Err(progress(
                                "unencodable stable-transition input request",
                                st,
                            ));
                        }
                    }
                    match self.thumb.respond(game, st, req) {
                        Some(Answer::Sel(sel)) => resp = Some(sel),
                        Some(Answer::Skip) => resp = Some(Sel::Choice(Choice::Skip)),
                        Some(Answer::Upgrade { card, .. }) => resp = Some(Sel::Card(card)),
                        // O upgrade se abstém quando não há o que oferecer: a pilha anda e o
                        // pedido volta (a guarda acima pega o laço).
                        None if kind == ReqKind::UpgradePhase => {}
                        None => return Err(SearchError::NoAnswer("a stable-transition request")),
                    }
                    if kind != ReqKind::UpgradePhase
                        && let Some(sel) = resp
                        && !self.legal.contains(&Key::of(sel))
                    {
                        return Err(SearchError::IllegalContinuation);
                    }
                } else if st.phase == Phase::Planning {
                    let Some((hero, window)) = next_uncommitted(game, st) else {
                        return Err(progress(
                            "planning state has no pending hero and is not a stable boundary",
                            st,
                        ));
                    };
                    let fp = self.guard.fingerprint(st);
                    self.guard.forced(fp, false, st)?;
                    let _ = window;
                    self.guard.step()?;
                    self.guard.transition(st)?;
                    let before = fp;
                    let plan = self.thumb.choose_planning(game, st, hero);
                    apply_plan(game, st, hero, plan, stop)?;
                    if st.phase != Phase::GameOver && st.request.is_none() {
                        let after = self.guard.fingerprint(st);
                        if before == after {
                            return Err(progress(
                                "unchanged stable-transition planning ACTION_COMPLETE",
                                st,
                            ));
                        }
                    }
                    continue;
                }
            }
            // `session.advance(response, stop_before_step=...)`.
            self.guard.step()?;
            let before = self.guard.fingerprint(st);
            self.guard.transition(st)?;
            if let Some(sel) = resp.take() {
                submit_input(st, sel).map_err(SearchError::Engine)?;
            }
            process_stack_until(game, st, stop);
            if st.phase != Phase::GameOver
                && st.request.is_none()
                && anchor.reached(st).is_none()
                && before == self.guard.fingerprint(st)
            {
                return Err(progress("unchanged stable-transition ACTION_COMPLETE", st));
            }
        }
    }
}

/// Aplica o planejamento de `hero` e, se fechou a fase, roda a pilha parando na fronteira
/// (`_check_after_planning(stop_before_step=...)`).
fn apply_plan(
    game: &Game,
    st: &mut State,
    hero: u8,
    plan: Plan,
    stop: impl FnMut(&State, &goa2::engine::Frame) -> bool,
) -> Result<(), SearchError> {
    match plan {
        Plan::Commit(card) => commit_card(game, st, hero, card),
        Plan::Finish => finish_planning(game, st, hero),
        Plan::Pass => pass_turn(game, st, hero),
    }
    .map_err(SearchError::Engine)?;
    if st.phase != Phase::Planning {
        process_stack_until(game, st, stop);
    }
    Ok(())
}

impl<V: StableValue> Leaf for HybridLeaf<V> {
    fn restart(&mut self) {
        if let Some(seed) = &self.seed {
            self.thumb.reseed_team(seed);
        }
    }

    /// `HybridLeaf.evaluate`.
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        if let Some(boundary) = detect(at.st) {
            self.last = Some((Reach::Already, Some(boundary)));
            return self.value.value(at.game, at.st, &boundary, at.root_viewer);
        }
        // A posição da folha fica como a busca a deixou: a regra de bolso joga numa cópia.
        let mut st = at.st.clone();
        match self.play_to_boundary(at.game, &mut st, at.decision)? {
            Some(boundary) => {
                self.last = Some((Reach::Played, Some(boundary)));
                self.value.value(at.game, &st, &boundary, at.root_viewer)
            }
            None => {
                self.last = Some((Reach::Over, None));
                Ok(2.0 * terminal_reward(at.game, &st, at.perspective)? - 1.0)
            }
        }
    }
}
