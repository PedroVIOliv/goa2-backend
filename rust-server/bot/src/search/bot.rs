//! O `SearchBot`: o agente de busca (`ISMCTSAgent` com a `ISMCTSStrategy` e, com vários
//! trabalhadores, a `RootParallelStrategy`) sobre a `Search` do B8.
//!
//! Referência: `automata/agents/ismcts_agent.py`, `search/ismcts/strategy.py`,
//! `search/ismcts/root_parallel.py` e a montagem em `goa2/server/bot_factory.py`
//! (`agent_for_spec`). O que o agente decide e como:
//!
//! - **planejamento** (`choose_planning`): mão vazia, passa sem buscar; senão a raiz é a carta do
//!   herói (`RootTarget.card`, só ele é nó MAX) e os lances são a mão, mais o "terminei" na janela
//!   da segunda carta;
//! - **pedido** (`choose_input`): o `UPGRADE_PHASE` e o que não tem opção nunca são buscados: o
//!   upgrade é uma decisão de verdade, ensaiada numa cópia (`decision_policy`), e o resto recusa
//!   (`ValueError`); qualquer outro pedido é a raiz da busca (`RootTarget.input`), dono e herói de
//!   bot que podem responder (`owned`) dados por quem pergunta;
//! - **a busca** roda com a regra de bolso de ambiente, continuação e prior (`policy`), o prior da
//!   raiz pode ter a sua (`root_prior`, `exact_cards`), a folha (`Leaf`) dá a nota e a trava
//!   (`evidence_z`) escolhe o lance. **As três instâncias da regra de bolso são do chamador**: o
//!   servidor monta as do `agent_for_spec`, a geração (B10) monta as do `_hybrid_agent`.
//!
//! **Vários trabalhadores** (`GOA2_SEARCH_WORKERS`, `root_parallel.py`): cada um busca a mesma raiz
//! com a sua semente (as sorteadas por `getrandbits(63)` do gerador do agente, uma por trabalhador a
//! cada decisão de dois lances ou mais), a sua regra de bolso nascida dela e o seu estado de busca,
//! tudo em **threads** que dividem o `Game` e o `State` por referência (sem `pickle`, sem cópia
//! além da de cada simulação). As visitas e as duas somas de cada opção são somadas na ordem dos
//! trabalhadores, e o lance sai da mesma `choose_root_action` sobre as somas. Todos buscam até o
//! mesmo prazo (`_DEADLINE_FRACTION`, 90% do prazo da decisão).
//!
//! **Memória.** Cada trabalhador é uma `Search` (árvore de no máximo `simulações + 1` nós e
//! espaços reaproveitados), duas regras de bolso e uma folha: tudo com teto e nada cresce com o
//! número de decisões. O número de trabalhadores tem teto (`MAX_WORKERS`).

use super::lock::{self, Stat};
use super::{
    Control, Key, Leaf, Query, Root, RootKind, Search, SearchConfig, SearchError, Thumbs,
    hand_keys, request_keys,
};
use crate::agent::{Agent, Answer, Ask, Plan};
use crate::thumb::Thumb;
use goa2::domain::state::{Game, State};
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::{Player, ReqKind};
use goa2::py::PyRandom;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

/// O teto de trabalhadores por decisão (o Python não tem; cada um é uma thread com árvore, regra
/// de bolso e folha próprias, e o servidor roda até `GOA2_BOT_SEARCHES` decisões ao mesmo tempo).
pub const MAX_WORKERS: usize = 16;

/// Os trabalhadores buscam até esta fração do prazo da decisão (`_DEADLINE_FRACTION` e o `0.9` de
/// `search()`): o resto é a margem para entregar a resposta.
pub const DEADLINE_FRACTION: f64 = 0.9;

/// Por que o agente não decidiu. O servidor traduz cada um na queda do Python
/// (`bounded_compute.py`): `Deadline` é `search_timeout`, `Illegal` é `invalid_decision`,
/// `Cancelled` descarta o resultado, e o resto é `error`.
#[derive(Clone, Debug, PartialEq)]
pub enum BotError {
    /// A busca falhou (o `SearchProgressionError` e companhia do Python, o prazo sem nenhuma
    /// simulação completa, o pedido de parar).
    Search(SearchError),
    /// O agente recusou a pergunta (os `ValueError` de `ISMCTSAgent.choose_input`: quem pergunta
    /// não é um responsável, ou o pedido não tem opção e não é o upgrade).
    Refused(&'static str),
    /// A resposta que o agente deu não serve ao pedido (`IllegalBotDecisionError`).
    Illegal(&'static str),
    /// Nenhum trabalhador completou uma simulação (`RuntimeError` de `root_parallel.py`), com os
    /// motivos de cada um.
    Workers(String),
}

impl fmt::Display for BotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BotError::Search(e) => write!(f, "{e}"),
            BotError::Refused(why) => write!(f, "o agente recusou a pergunta: {why}"),
            BotError::Illegal(why) => write!(f, "decisão ilegal: {why}"),
            BotError::Workers(why) => {
                write!(f, "root-parallel search completed no simulation: {why}")
            }
        }
    }
}

impl std::error::Error for BotError {}

impl From<SearchError> for BotError {
    fn from(e: SearchError) -> BotError {
        BotError::Search(e)
    }
}

/// Como o agente busca.
#[derive(Clone, Debug)]
pub struct SearchBotConfig {
    /// A configuração da busca (`SearchConfig::classic` no servidor, `production` na geração).
    pub search: SearchConfig,
    /// `SearchConfig.seed` em bytes, o mais significativo primeiro: o gerador da busca nasce dela a
    /// cada decisão e o gerador das sementes dos trabalhadores, uma vez.
    pub seed: Vec<u8>,
    /// Quantas threads buscam cada decisão: 1 é a `ISMCTSStrategy` (a busca roda na thread de quem
    /// pergunta), 2 ou mais a `RootParallelStrategy`. Passa de `MAX_WORKERS`, fica no teto.
    pub workers: usize,
    /// `decision_timeout_seconds`: a busca para em 90% dele e devolve o que simulou. `None`: sem
    /// prazo (a geração).
    pub timeout: Option<Duration>,
}

/// Um trabalhador da busca paralela: o que uma decisão dele usa e deixa para a seguinte.
struct Worker<L> {
    search: Search,
    policy: Thumb,
    root_prior: Option<Thumb>,
    leaf: L,
}

/// O que um trabalhador devolve: as estatísticas de cada opção da raiz e o prior dela, ou por que
/// não saiu.
type WorkerResult = Result<(Vec<Option<Stat>>, Vec<f64>), String>;

impl<L: Leaf + Send> Worker<L> {
    /// `_search_root`: uma busca independente da mesma raiz com a semente do trabalhador. A regra de
    /// bolso nasce de novo dela (`HeuristicAgent(seed=seed)` a cada decisão).
    fn run(&mut self, query: &Query<'_>, seed: u64, control: Control<'_>) -> WorkerResult {
        if control.deadline.is_some_and(|d| Instant::now() >= d) {
            return Err("no time left when the worker started".into());
        }
        let bytes = seed.to_be_bytes();
        self.leaf.restart();
        self.policy.reseed_team(&bytes);
        if let Some(root) = self.root_prior.as_mut() {
            root.reseed_team(&bytes);
        }
        let query = Query {
            seed: &bytes,
            ..*query
        };
        let thumbs = Thumbs {
            policy: &mut self.policy,
            root: self.root_prior.as_mut(),
        };
        match self
            .search
            .run_with(&query, thumbs, &mut self.leaf, &mut (), control)
        {
            Ok(_) => Ok((
                self.search.root_stats().to_vec(),
                self.search.priors().to_vec(),
            )),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// O agente de busca. Genérico na folha: o servidor usa `Material`, o gerador a folha da rede.
pub struct SearchBot<L: Leaf + Send> {
    cfg: SearchBotConfig,
    /// A regra de bolso de ambiente, continuação e prior (`environment_policy` do Python).
    policy: Thumb,
    /// A regra de bolso só do prior da raiz (`root_prior`): `None` usa a `policy`.
    root_prior: Option<Thumb>,
    /// A regra de bolso do que o agente decide sem busca: o upgrade (`decision_policy`).
    decision: Thumb,
    leaf: L,
    search: Search,
    /// Os trabalhadores, quando `workers > 1`.
    workers: Vec<Worker<L>>,
    /// O gerador das sementes dos trabalhadores (`RootParallelStrategy._rng`).
    seeds: PyRandom,
    /// O pedido de parar da partida fechada, se alguém deu um.
    cancel: Option<Arc<AtomicBool>>,
    /// O que a última decisão achou digno de aviso (`logger.warning` do `root_parallel`).
    warning: Option<String>,
    /// O erro da última decisão pelo `Agent` (que não tem como devolvê-lo).
    failure: Option<BotError>,
}

impl<L: Leaf + Clone + Send> SearchBot<L> {
    /// Monta o agente com uma folha que se copia: cada trabalhador da busca paralela ganha uma cópia.
    /// `policy`, `root_prior` e `decision` são as três instâncias da regra de bolso (cada uma com o
    /// gerador e a configuração do chamador); com `workers > 1` cada trabalhador ganha as suas, com
    /// a mesma configuração.
    pub fn new(
        game: &Game,
        cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
    ) -> SearchBot<L> {
        let copy = leaf.clone();
        SearchBot::build(game, cfg, policy, root_prior, decision, leaf, move || {
            copy.clone()
        })
    }
}

impl<L: Leaf + Send> SearchBot<L> {
    /// `build` de uma thread só (`workers == 1`, a busca na thread de quem pergunta), para a folha
    /// que não se copia e não precisa de uma por trabalhador: é o agente do gerador (B10).
    pub fn single(
        cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
    ) -> SearchBot<L> {
        SearchBot::assemble(
            SearchBotConfig { workers: 1, ..cfg },
            policy,
            root_prior,
            decision,
            leaf,
            Vec::new(),
        )
    }

    /// As notas do último upgrade ensaiado pela regra de bolso de `decision` (o herói e as vidas à
    /// frente de cada carta oferecida), ou `None` se o último foi sorteado: o gerador as grava no
    /// lance e como alvo da linha de jogada (`_record_upgrade`).
    pub fn upgrade_scores(&self) -> Option<&(u8, Vec<(goa2::domain::state::CardId, f64)>)> {
        self.decision.upgrade_scores()
    }

    /// `new` para a folha que não se copia (uma rede que carrega pesos, por exemplo): `worker_leaf`
    /// dá a folha de cada trabalhador, chamada uma vez por trabalhador (nenhuma com `workers == 1`).
    pub fn build(
        game: &Game,
        mut cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
        mut worker_leaf: impl FnMut() -> L,
    ) -> SearchBot<L> {
        cfg.workers = cfg.workers.clamp(1, MAX_WORKERS);
        let workers = if cfg.workers > 1 {
            (0..cfg.workers)
                .map(|_| Worker {
                    search: Search::new(),
                    policy: Thumb::for_team(game, &[0], policy.config),
                    root_prior: root_prior
                        .as_ref()
                        .map(|r| Thumb::for_team(game, &[0], r.config)),
                    leaf: worker_leaf(),
                })
                .collect()
        } else {
            Vec::new()
        };
        SearchBot::assemble(cfg, policy, root_prior, decision, leaf, workers)
    }

    fn assemble(
        cfg: SearchBotConfig,
        policy: Thumb,
        root_prior: Option<Thumb>,
        decision: Thumb,
        leaf: L,
        workers: Vec<Worker<L>>,
    ) -> SearchBot<L> {
        SearchBot {
            seeds: PyRandom::from_magnitude_be(&cfg.seed),
            cfg,
            policy,
            root_prior,
            decision,
            leaf,
            search: Search::new(),
            workers,
            cancel: None,
            warning: None,
            failure: None,
        }
    }

    /// Dá (ou tira) o pedido de parar: ligado, a busca em curso acaba com `Cancelled`.
    pub fn set_cancel(&mut self, cancel: Option<Arc<AtomicBool>>) {
        self.cancel = cancel;
    }

    /// Troca o prazo da decisão (`decision_timeout_seconds`).
    pub fn set_timeout(&mut self, timeout: Option<Duration>) {
        self.cfg.timeout = timeout;
    }

    /// Os trabalhadores de verdade (1 é a busca na thread de quem pergunta).
    pub fn workers(&self) -> usize {
        self.cfg.workers
    }

    /// O aviso da última decisão (os trabalhadores que falharam ou se atrasaram), uma vez.
    pub fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }

    /// O erro da última decisão feita pelo `Agent` (que devolve uma jogada, não um `Result`), uma
    /// vez. Quem joga uma partida inteira com o agente confere depois de cada partida.
    pub fn take_failure(&mut self) -> Option<BotError> {
        self.failure.take()
    }

    /// Os bytes que o agente segura (as árvores e os espaços de trabalho, a capacidade reservada).
    pub fn bytes(&self) -> usize {
        self.search.bytes() + self.workers.iter().map(|w| w.search.bytes()).sum::<usize>()
    }

    /// `choose_planning`: a carta que `hero` confirma, ou o "terminei" na janela da segunda carta.
    pub fn decide_plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, BotError> {
        self.warning = None;
        let hand = &st.heroes[hero as usize].hand;
        if hand.is_empty() {
            return Ok(Plan::Pass);
        }
        let mut legal = Vec::with_capacity(hand.len() + 1);
        hand_keys(
            hand,
            planning_open_for_second_card(game, st, hero),
            &mut legal,
        );
        let owned = [hero];
        let root = Root {
            kind: RootKind::Card { hero },
            owned: &owned,
            owner: hero,
        };
        let at = self.select(game, st, root, &legal)?;
        match legal[at] {
            Key::Card(card) => Ok(Plan::Commit(card)),
            Key::Finish => Ok(Plan::Finish),
            _ => Err(BotError::Illegal("a planning key that is not a card")),
        }
    }

    /// `choose_input`: a resposta ao pedido em aberto. `Ok(None)` só no upgrade, quando a regra de
    /// bolso não tem o que oferecer agora (o condutor avança a pilha e pergunta de novo).
    pub fn decide_answer(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
    ) -> Result<Option<Answer>, BotError> {
        self.warning = None;
        let req = ask.request;
        if ask.owned.is_empty() {
            return Err(BotError::Refused("owned_hero_ids must be non-empty"));
        }
        if !ask.owned.contains(&ask.owner) {
            return Err(BotError::Refused(
                "decision owner must be in owned_hero_ids",
            ));
        }
        let owner_team = game.heroes.get(ask.owner as usize).map(|h| h.team);
        let addressed = match req.player {
            Player::Hero(h) => {
                if !ask.owned.contains(&h) {
                    return Err(BotError::Refused(
                        "the bot does not control the hero addressed by this request",
                    ));
                }
                game.heroes.get(h as usize).map(|g| g.team)
            }
            Player::Team(team) => {
                if !ask
                    .owned
                    .iter()
                    .any(|&h| game.heroes.get(h as usize).map(|g| g.team) == Some(team))
                {
                    return Err(BotError::Refused(
                        "the bot is not an eligible responder for the team-scoped request",
                    ));
                }
                Some(team)
            }
            Player::Simultaneous => None,
        };
        if addressed.is_some() && owner_team != addressed {
            return Err(BotError::Refused(
                "the decision owner is not on the request's addressed team",
            ));
        }
        // Os pedidos que a busca não ramifica: só o global (o upgrade) tem resposta, e vem da
        // `decision_policy`, sem busca. Um pedido de herói ou de time sem opção é erro de quem
        // chama ou do motor.
        if req.options.is_empty() || req.kind == ReqKind::UpgradePhase {
            if req.player == Player::Simultaneous {
                return Ok(self.decision_answer(game, st, ask));
            }
            return Err(BotError::Refused(
                "a non-branchable request addressed to a hero or team has no options",
            ));
        }
        let mut legal = Vec::with_capacity(req.options.len() + 1);
        request_keys(req, &mut legal);
        let root = Root {
            kind: RootKind::Input {
                kind: req.kind,
                player: req.player,
            },
            owned: ask.owned,
            owner: ask.owner,
        };
        let at = self.select(game, st, root, &legal)?;
        match legal[at] {
            Key::Skip => Ok(Some(Answer::Skip)),
            Key::Finish => Err(BotError::Illegal("a planning key at a request")),
            key => Ok(key.selection().map(Answer::Sel)),
        }
    }

    /// A resposta da `decision_policy` (a regra de bolso com os ensaios de upgrade), sobre o pedido
    /// que só mostra os heróis de bot (`ask.owned`).
    fn decision_answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.decision.answer(game, st, ask)
    }

    /// Escolhe o lance da raiz: a busca de uma thread só, ou a paralela. Devolve o índice em `legal`.
    fn select(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
    ) -> Result<usize, BotError> {
        if self.workers.is_empty() || legal.len() < 2 {
            return self.select_alone(game, st, root, legal);
        }
        self.select_parallel(game, st, root, legal)
    }

    /// `ISMCTSStrategy.select`: a busca na thread de quem pergunta, com a regra de bolso do agente.
    fn select_alone(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
    ) -> Result<usize, BotError> {
        let SearchBot {
            cfg,
            policy,
            root_prior,
            leaf,
            search,
            cancel,
            ..
        } = self;
        let control = control(cfg.timeout, cancel.as_ref());
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg: &cfg.search,
            seed: &cfg.seed,
        };
        let thumbs = Thumbs {
            policy,
            root: root_prior.as_mut(),
        };
        let outcome = search.run_with(&query, thumbs, leaf, &mut (), control)?;
        Ok(outcome.selected)
    }

    /// `RootParallelStrategy.select`: uma busca por trabalhador, somadas, e a trava sobre a soma.
    fn select_parallel(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
    ) -> Result<usize, BotError> {
        let control = control(self.cfg.timeout, self.cancel.as_ref());
        let seeds: Vec<u64> = (0..self.workers.len())
            .map(|_| {
                self.seeds
                    .getrandbits_u128(63)
                    .map_or(0, |bits| bits as u64)
            })
            .collect();
        let cfg = &self.cfg.search;
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg,
            // Cada trabalhador troca a semente pela dele.
            seed: &[],
        };
        let results: Vec<WorkerResult> = thread::scope(|scope| {
            let spawned: Vec<_> = self
                .workers
                .iter_mut()
                .zip(&seeds)
                .enumerate()
                .map(|(i, (worker, &seed))| {
                    thread::Builder::new()
                        .name(format!("goa2-search-{i}"))
                        .spawn_scoped(scope, move || worker.run(&query, seed, control))
                })
                .collect();
            spawned
                .into_iter()
                .map(|spawn| match spawn {
                    Err(e) => Err(format!("the worker thread did not start: {e}")),
                    Ok(handle) => handle.join().unwrap_or_else(|payload| {
                        Err(format!("the worker panicked: {}", panic_text(&payload)))
                    }),
                })
                .collect()
        });

        // Soma na ordem dos trabalhadores, como o Python soma os futuros na ordem do envio.
        let mut merged: Vec<Option<Stat>> = vec![None; legal.len()];
        let mut priors: Vec<f64> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut visits = 0u64;
        for result in results {
            let (stats, worker_priors) = match result {
                Ok(ok) => ok,
                Err(why) => {
                    errors.push(why);
                    continue;
                }
            };
            if priors.is_empty() {
                priors = worker_priors;
            }
            for (slot, stat) in merged.iter_mut().zip(&stats) {
                let Some(stat) = stat else { continue };
                visits += u64::from(stat.visits);
                *slot = Some(match *slot {
                    None => *stat,
                    Some(sum) => Stat {
                        visits: sum.visits + stat.visits,
                        total: sum.total + stat.total,
                        total_sq: sum.total_sq + stat.total_sq,
                    },
                });
            }
        }
        if visits == 0 {
            // O pedido de parar vale mais que o motivo dos trabalhadores.
            if self
                .cancel
                .as_deref()
                .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
            {
                return Err(SearchError::Cancelled.into());
            }
            return Err(BotError::Workers(errors.join("; ")));
        }
        if !errors.is_empty() {
            self.warning = Some(format!("root-parallel search: {}", errors.join("; ")));
        }
        let defense = matches!(
            root.kind,
            RootKind::Input {
                kind: ReqKind::SelectCardOrPass,
                ..
            }
        );
        let chosen = match self.cfg.search.evidence_z {
            Some(z) if !priors.is_empty() => lock::choose(
                &merged,
                &priors,
                z,
                defense,
                legal.iter().position(|k| k.is_pass()),
            ),
            _ => lock::robust(&merged).unwrap_or(0),
        };
        Ok(chosen)
    }
}

/// O `Control` de uma decisão: o prazo (90% do prazo da decisão, contado daqui) e o pedido de
/// parar.
fn control(timeout: Option<Duration>, cancel: Option<&Arc<AtomicBool>>) -> Control<'_> {
    Control {
        deadline: timeout.map(|t| Instant::now() + t.mul_f64(DEADLINE_FRACTION)),
        cancel: cancel.map(|c| &**c),
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "pânico sem mensagem".into())
}

impl<L: Leaf + Send> Agent for SearchBot<L> {
    /// O erro vai para `take_failure` e a jogada devolvida é um passe, que o condutor recusa com a
    /// mão cheia: a partida para em vez de seguir com uma jogada inventada.
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        match self.decide_plan(game, st, hero) {
            Ok(plan) => plan,
            Err(e) => {
                self.failure = Some(e);
                Plan::Pass
            }
        }
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        match self.decide_answer(game, st, ask) {
            Ok(answer) => answer,
            Err(e) => {
                self.failure = Some(e);
                None
            }
        }
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}
