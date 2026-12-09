//! O agente de um herói de bot que não é o `random` (B11a): a regra de bolso do `heuristic` e o
//! `SearchBot` do `ismcts`, e a conferência da jogada deles contra o pedido, como o condutor do
//! Python faz antes de entregar uma decisão (`inspect_next_decision`).
//!
//! A montagem é a de `goa2/server/bot_factory.py` (`agent_for_spec`):
//!
//! - **`heuristic`**: `HeuristicAgent(seed, live_hints=True, exact_cards=True, try_upgrades=True)`;
//! - **`ismcts`** clássico: a regra de bolso de ambiente (`live_hints`), a do prior da raiz
//!   (`live_hints` e `exact_cards`) e a que decide sem busca, o upgrade (`live_hints` e
//!   `try_upgrades`), as três com a mesma semente; a busca com `iterations`, `horizon` e o prazo
//!   do `search`; `GOA2_SEARCH_WORKERS` trabalhadores.
//!
//! A semente de cada herói é `game_entropy(game_id) ^ posição entre os heróis de bot` (a do
//! `random`); a do agente de reserva (a regra de bolso simples que o `bounded_compute` usa quando a
//! busca cai) é `game_entropy ^ sha1(hero_id)[:8]`.

use crate::bot_spec::{BotKind, Search};
use crate::bots::{Choice, Owed};
use goa2::domain::state::{CardId, Game, State};
use goa2::engine::ReqKind;
use goa2_bot::search::{
    BotError, MAX_WORKERS, Material, SearchBot, SearchBotConfig, SearchConfig, SearchError,
};
use goa2_bot::{Agent, Answer, Ask, Config, Plan, Thumb};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Por que o agente não deu uma jogada. O `bounded_compute` traduz cada um na sua queda.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// O prazo da busca passou sem nenhuma simulação completa (`SearchDeadlineExceeded`).
    Deadline,
    /// Pediram para parar (a partida fechou, o rewind a trocou): o resultado não interessa.
    Cancelled,
    /// A jogada não serve ao pedido (`IllegalBotDecisionError`), com o motivo do Python.
    Illegal(String),
    /// Qualquer outro erro (a busca, o agente que recusa, o pânico).
    Error(String),
    /// O agente não tem o que oferecer agora (o upgrade sem oferta): sem erro e sem jogada.
    Abstain,
}

impl From<BotError> for Failure {
    fn from(e: BotError) -> Failure {
        match e {
            BotError::Search(SearchError::Deadline) => Failure::Deadline,
            BotError::Search(SearchError::Cancelled) => Failure::Cancelled,
            BotError::Illegal(why) => Failure::Illegal(why.to_string()),
            other => Failure::Error(other.to_string()),
        }
    }
}

/// Quem decide, visto pela jogada: o que o `Agent` do Python faz (`choose_planning`,
/// `choose_input`), mas com o erro de volta em vez de escondido.
pub trait Mind {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, Failure>;
    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>)
    -> Result<Option<Answer>, Failure>;
}

impl Mind for Thumb {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, Failure> {
        Ok(Agent::plan(self, game, st, hero))
    }

    fn answer(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
    ) -> Result<Option<Answer>, Failure> {
        Ok(Agent::answer(self, game, st, ask))
    }
}

impl Mind for SearchBot<Material> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Result<Plan, Failure> {
        Ok(self.decide_plan(game, st, hero)?)
    }

    fn answer(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
    ) -> Result<Option<Answer>, Failure> {
        Ok(self.decide_answer(game, st, ask)?)
    }
}

/// O agente de um herói de bot que não é o `random`.
pub enum Brain {
    /// `heuristic`: a regra de bolso do servidor ao vivo.
    Heuristic(Box<Thumb>),
    /// `ismcts` clássico: a busca com a folha de material.
    Search(Box<SearchBot<Material>>),
    /// Um agente qualquer (os testes põem um que erra, entra em pânico ou joga o que mandam).
    Custom(Box<dyn Mind + Send>),
}

/// A regra de bolso simples (`HeuristicAgent(seed=...)`, os padrões do Python): o agente de reserva
/// do `bounded_compute`.
pub fn fallback_config() -> Config {
    Config {
        live_hints: false,
        exact_cards: false,
        card_rules: true,
        try_options: true,
        try_upgrades: false,
    }
}

/// O agente de reserva de um herói (`fallback_agent_for_hero`): semente `game_entropy ^ salt`.
pub fn fallback_thumb(game: &Game, seed: u64) -> Box<Thumb> {
    Box::new(Thumb::for_team(
        game,
        &seed.to_be_bytes(),
        fallback_config(),
    ))
}

impl Brain {
    /// Monta o agente de um tipo de bot (`agent_for_spec`). `seed` é a do herói; `workers` os
    /// trabalhadores da busca (`GOA2_SEARCH_WORKERS`). `None` para o `random`, que não é um agente.
    pub fn build(
        game: &Game,
        kind: BotKind,
        search: &Search,
        seed: u64,
        workers: usize,
    ) -> Option<Brain> {
        let magnitude = seed.to_be_bytes();
        match kind {
            BotKind::Random => None,
            BotKind::Heuristic => Some(Brain::Heuristic(Box::new(Thumb::for_team(
                game,
                &magnitude,
                Config::live(),
            )))),
            BotKind::Ismcts => {
                let base = Config {
                    try_upgrades: false,
                    ..Config::production()
                };
                let cfg = SearchBotConfig {
                    search: SearchConfig::classic(search.iterations, search.horizon),
                    seed: magnitude.to_vec(),
                    workers: workers.clamp(1, MAX_WORKERS),
                    timeout: Some(Duration::from_secs_f64(search.timeout_seconds)),
                };
                Some(Brain::Search(Box::new(SearchBot::new(
                    game,
                    cfg,
                    Thumb::for_team(game, &magnitude, base),
                    Some(Thumb::for_team(
                        game,
                        &magnitude,
                        Config {
                            exact_cards: true,
                            ..base
                        },
                    )),
                    Thumb::for_team(
                        game,
                        &magnitude,
                        Config {
                            try_upgrades: true,
                            ..base
                        },
                    ),
                    Material,
                ))))
            }
        }
    }

    /// Dá o pedido de parar da decisão que vai começar (só a busca o lê).
    pub fn set_cancel(&mut self, cancel: &Arc<AtomicBool>) {
        if let Brain::Search(bot) = self {
            bot.set_cancel(Some(Arc::clone(cancel)));
        }
    }

    /// O aviso da última decisão (os trabalhadores da busca paralela que falharam), uma vez.
    pub fn take_warning(&mut self) -> Option<String> {
        match self {
            Brain::Search(bot) => bot.take_warning(),
            _ => None,
        }
    }

    /// Os bytes que o agente segura (as árvores da busca).
    pub fn bytes(&self) -> usize {
        match self {
            Brain::Search(bot) => bot.bytes(),
            _ => 0,
        }
    }

    pub fn decide(&mut self, ctx: &Ctx) -> Result<Choice, Failure> {
        match self {
            Brain::Heuristic(thumb) => decide(&mut **thumb, ctx),
            Brain::Search(bot) => decide(&mut **bot, ctx),
            Brain::Custom(mind) => decide(&mut **mind, ctx),
        }
    }
}

/// O que uma decisão de bot lê: a partida (por referência) e uma **cópia** do estado.
#[derive(Clone)]
pub struct Ctx {
    pub game: Arc<Game>,
    pub st: Arc<State>,
    pub owed: Owed,
    /// `owned_hero_ids`: os heróis de bot que podem responder ao pedido, na ordem da mesa.
    pub owned: Vec<u8>,
}

/// `card_id` legível para o motivo de uma jogada ilegal.
fn card_name(game: &Game, card: CardId) -> String {
    game.cards
        .get(card as usize)
        .map_or_else(|| format!("#{card}"), |c| c.id.clone())
}

/// A decisão do lance devido a `ctx.owed`: o agente decide e a jogada é conferida contra o estado
/// (`_inspect_planning` e `_inspect_input_request` do condutor).
pub fn decide<M: Mind + ?Sized>(mind: &mut M, ctx: &Ctx) -> Result<Choice, Failure> {
    let (game, st) = (&*ctx.game, &*ctx.st);
    match &ctx.owed {
        Owed::Plan { hero, .. } => {
            let hero = *hero;
            let plan = mind.plan(game, st, hero)?;
            let hand = &st.heroes[hero as usize].hand;
            let bad = |why: String| Err(Failure::Illegal(why));
            let not_in_hand = |card: CardId| {
                let ids: Vec<String> = hand
                    .iter()
                    .map(|c| format!("'{}'", card_name(game, *c)))
                    .collect();
                Failure::Illegal(format!(
                    "choose_planning returned card '{}' not in hand ([{}])",
                    card_name(game, card),
                    ids.join(", ")
                ))
            };
            // O segundo cartão aberto (Emmitt): outra carta ou o "terminei".
            if goa2::engine::phases::planning_open_for_second_card(game, st, hero) {
                return match plan {
                    Plan::Pass => bad("cannot pass during second-card planning".into()),
                    Plan::Commit(card) if !hand.contains(&card) => Err(not_in_hand(card)),
                    Plan::Commit(card) => Ok(Choice::Card(card)),
                    Plan::Finish => Ok(Choice::Finish),
                };
            }
            match plan {
                Plan::Finish => bad("cannot finish before first card".into()),
                Plan::Pass if !hand.is_empty() => bad("cannot pass with cards in hand".into()),
                Plan::Pass => Ok(Choice::Pass),
                Plan::Commit(card) if !hand.contains(&card) => Err(not_in_hand(card)),
                Plan::Commit(card) => Ok(Choice::Card(card)),
            }
        }
        Owed::Input { hero, request_id }
        | Owed::Upgrade {
            owner: hero,
            request_id,
        } => {
            let request = st
                .request
                .as_ref()
                .ok_or_else(|| Failure::Error("no open request to answer".into()))?;
            let ask = Ask {
                request,
                owned: &ctx.owned,
                owner: *hero,
            };
            let upgrade = request.kind == ReqKind::UpgradePhase;
            let Some(answer) = mind.answer(game, st, &ask)? else {
                return Err(if upgrade {
                    // O Python devolve "nenhuma decisão": o bot espera o próximo gatilho.
                    Failure::Abstain
                } else {
                    Failure::Illegal("choose_input returned no answer".into())
                });
            };
            // O upgrade não tem opções no pedido; o motor confere a oferta ao aplicar.
            if upgrade {
                return match answer {
                    Answer::Upgrade { hero, card } => Ok(Choice::Upgrade { hero, card }),
                    _ => Err(Failure::Illegal(
                        "an upgrade request is answered with an upgrade".into(),
                    )),
                };
            }
            let illegal = || {
                Failure::Illegal(format!(
                    "choose_input returned an answer which is not among the legal raw selection \
                     values for request '{request_id}' (request_type={:?}, can_skip={})",
                    request.kind, request.can_skip
                ))
            };
            match answer {
                Answer::Sel(sel) => request
                    .options
                    .iter()
                    .position(|o| *o == sel)
                    .map(Choice::Option)
                    .ok_or_else(illegal),
                Answer::Skip if request.can_skip => Ok(Choice::Skip),
                Answer::Skip | Answer::Upgrade { .. } => Err(illegal()),
            }
        }
    }
}
