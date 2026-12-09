//! A parte da partida que fala com os bots (F13). Tudo aqui só existe numa partida criada com
//! `bots` (`Live::bot` é `None` nas outras): a partida sem bot não ganha tarefa, fila nem
//! trabalho nenhum, só um ponteiro nulo conferido uma vez por comando.
//!
//! O ciclo (`docs/pesquisa/servidor-rust.md`, seção 6). Depois de cada comando a tarefa da partida
//! pergunta "algum bot deve jogar?" (`poke_bots`). Se sim, manda uma `Job` para fora
//! (`bots::dispatch`) e **não espera**: continua atendendo os outros comandos. A resposta volta
//! como `Cmd::Bot`, na fila comum; `bot_answer` confere se ela ainda vale e, valendo, aplica a
//! jogada como o Python (`bots.py`):
//!
//! - o relógio para de cobrar o herói como numa decisão aceita, mas **não** se cobra o tempo
//!   corrido nem se marca ação humana (`prepare_timed_mutation` e `mark_human_action` ficam de
//!   fora);
//! - uma resposta de pedido na resolução congela o desfazer antes de ser aplicada
//!   (`Session::freeze_rollback`), e o registro do log leva `"automatic": true`;
//! - ninguém recebe `ACTION_RESULT`: todos recebem a `STATE_UPDATE` do seu ponto de vista;
//! - com humano na mesa, o bot espera `bot_pace` entre uma jogada e a seguinte.
//!
//! Uma resposta que não vale (o estado andou, outro lance é o devido, o rewind trocou a partida)
//! é descartada em silêncio e a pergunta é refeita. Uma que o motor recusa, um pânico ou um erro
//! do bot **param os bots daquela partida** até o próximo comando de fora, com o estado restaurado:
//! o jogo, os humanos e as outras partidas seguem.

use super::{
    AssertUnwindSafe, ClockStatus, Cmd, CommandError, Duration, GameLog, Instant, Live, Mutation,
    Phase, Value, catch_unwind, error, json, log, panic_message, stop_clock,
};
use crate::bot_spec::{BotKind, BotSpec};
use crate::bots::{self, Answer, Choice, Job, Owed, Policy};
use crate::bounded::{self, Bounds, Play};
use crate::brain::{BotEnv, Brain, Ctx};
use crate::model::HybridModel;
use goa2::domain::state::{Game, State};
use goa2::domain::wire::{Events, selection_json};
use goa2::py::PyRandom;
use goa2_bot::Thumb;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Semaphore, mpsc};

/// Quanto o bot espera por um cliente que não acompanha as jogadas antes de seguir sem ele.
const SLOW_CLIENT_WAIT: Duration = Duration::from_secs(30);
/// De quanto em quanto o bot olha de novo a fila do cliente lento.
const SLOW_CLIENT_RETRY: Duration = Duration::from_millis(5);

/// O que a partida guarda dos seus bots.
pub struct BotSide {
    /// Os heróis de bot (índice na mesa), na ordem da mesa.
    heroes: Vec<u8>,
    /// O gerador de cada herói de bot, na mesma ordem; `None` enquanto a `Job` o leva.
    rngs: Vec<Option<Box<PyRandom>>>,
    /// A semente de cada gerador, para refazê-lo se a `Job` o perdeu.
    seeds: Vec<u128>,
    /// O que cada herói de bot é (a declaração do `POST /games`), na mesma ordem.
    specs: Vec<BotSpec>,
    /// O agente de cada herói de `heuristic` ou `ismcts`; `None` enquanto a `Job` o leva, ou antes
    /// da primeira decisão (nasce no primeiro lance, quando a partida já existe).
    brains: Vec<Option<Box<Brain>>>,
    /// A regra de bolso simples de cada herói de `ismcts`, a de reserva do `bounded_compute`:
    /// nasce na primeira queda e fica (como o `_bot_fallback_agents` do Python).
    fallbacks: Vec<Option<Box<Thumb>>>,
    game_id: String,
    /// O que o processo dá à busca: `GOA2_SEARCH_WORKERS` (as threads que buscam cada decisão do
    /// `ismcts`) e a rede da folha hybrid.
    env: BotEnv,
    /// As vagas das buscas do `ismcts` (`GOA2_BOT_SEARCHES`); o `random` e o `heuristic` usam as
    /// `permits`, que são outras: uma busca longa não segura a jogada de um bot barato.
    search_permits: Arc<Semaphore>,
    /// Quanto uma busca espera a vaga antes de cair.
    queue_timeout: Duration,
    /// O pedido de parar da `Job` que está fora: a partida fechar ou o rewind a trocar o liga.
    cancel: Option<Arc<AtomicBool>>,
    /// Há um herói que não é de bot: o bot espera `pace` entre as jogadas.
    has_human: bool,
    pace: Duration,
    /// O bot só joga de novo a partir deste instante (a pausa depois de uma jogada).
    not_before: Option<Instant>,
    permits: Arc<Semaphore>,
    /// A fila da própria partida, por onde a resposta volta. Fraca: não segura a tarefa viva.
    back: Option<mpsc::WeakSender<Cmd>>,
    /// A `Job` que está fora (no máximo uma por partida).
    in_flight: Option<u64>,
    ticket: u64,
    /// Volta da partida: o rewind a troca e as `Job` de antes deixam de valer.
    epoch: u64,
    /// Parados depois de uma falha, até o próximo comando de fora.
    halted: bool,
    /// Desde quando uma conexão com a fila cheia faz o bot esperar.
    congested_since: Option<Instant>,
    policy: Policy,
}

impl BotSide {
    /// `heroes` são os índices dos heróis de bot, todos de sorteio (`random`). A semente de cada um
    /// é a da fábrica do Python: SHA-1 do id da partida, xor a posição do herói entre os de bot na
    /// ordem dos ids.
    pub fn new(
        game: &Game,
        game_id: &str,
        heroes: &[u8],
        pace: Duration,
        permits: Arc<Semaphore>,
    ) -> BotSide {
        let bots: Vec<(u8, BotSpec)> = heroes
            .iter()
            .map(|h| (*h, BotSpec::new(BotKind::Random)))
            .collect();
        BotSide::with_specs(game, game_id, &bots, pace, permits)
    }

    /// `bots` são os heróis de bot (índice na mesa) e o que cada um é.
    pub fn with_specs(
        game: &Game,
        game_id: &str,
        bots: &[(u8, BotSpec)],
        pace: Duration,
        permits: Arc<Semaphore>,
    ) -> BotSide {
        let mut bots = bots.to_vec();
        bots.sort_by_key(|(h, _)| *h);
        bots.dedup_by_key(|(h, _)| *h);
        let heroes: Vec<u8> = bots.iter().map(|(h, _)| *h).collect();
        let mut by_id = heroes.clone();
        by_id.sort_by(|a, b| {
            game.heroes[*a as usize]
                .id
                .cmp(&game.heroes[*b as usize].id)
        });
        let seeds: Vec<u128> = heroes
            .iter()
            .map(|h| {
                let index = by_id.iter().position(|x| x == h).unwrap_or(0);
                u128::from(bots::game_entropy(game_id) ^ index as u64)
            })
            .collect();
        BotSide {
            rngs: seeds
                .iter()
                .map(|s| Some(Box::new(PyRandom::from_int(*s))))
                .collect(),
            has_human: heroes.len() < game.heroes.len(),
            brains: heroes.iter().map(|_| None).collect(),
            fallbacks: heroes.iter().map(|_| None).collect(),
            specs: bots.into_iter().map(|(_, spec)| spec).collect(),
            heroes,
            seeds,
            game_id: game_id.to_string(),
            env: BotEnv::with_workers(1),
            search_permits: Arc::clone(&permits),
            queue_timeout: bounded::QUEUE_TIMEOUT,
            cancel: None,
            pace,
            not_before: None,
            permits,
            back: None,
            in_flight: None,
            ticket: 0,
            epoch: 0,
            halted: false,
            congested_since: None,
            policy: bots::random,
        }
    }

    /// As vagas e os trabalhadores do `ismcts` (o resto fica como `new` deixou).
    pub fn with_search(
        mut self,
        search_permits: Arc<Semaphore>,
        queue_timeout: Duration,
        workers: usize,
    ) -> BotSide {
        self.search_permits = search_permits;
        self.queue_timeout = queue_timeout;
        self.env.workers = workers;
        self
    }

    /// A rede do processo (`GOA2_HYBRID_VALUE_MODEL`): a folha hybrid do `ismcts`.
    pub fn with_model(mut self, hybrid: Option<Arc<HybridModel>>) -> BotSide {
        self.env.hybrid = hybrid;
        self
    }

    /// Algum herói é de `heuristic` ou `ismcts`: a partida guarda as cartas reveladas em público
    /// (`Game::tracks_reveals`), que a regra de bolso lê.
    pub fn reads_reveals(&self) -> bool {
        self.specs.iter().any(|s| s.kind != BotKind::Random)
    }

    /// Dá ao herói do `slot` um agente seu (os testes).
    pub fn with_brain(mut self, slot: usize, brain: Brain) -> BotSide {
        self.brains[slot] = Some(Box::new(brain));
        self
    }

    /// O pedido de parar da decisão que está fora, se há uma.
    fn stop_search(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Troca a política (os testes põem uma que entra em pânico ou erra).
    pub fn with_policy(mut self, policy: Policy) -> BotSide {
        self.policy = policy;
        self
    }

    /// Um comando de fora chegou: os bots que pararam numa falha tentam de novo.
    pub(super) fn resume(&mut self) {
        self.halted = false;
    }
}

impl Drop for BotSide {
    /// A partida acabou de existir (fechada, apagada): a busca que ainda roda para na próxima
    /// conferência e a thread termina; o resultado não tem para onde ir.
    fn drop(&mut self) {
        self.stop_search();
    }
}

/// A cópia do estado que o bot lê: a de sempre, sem coletar eventos (só os números do pedido, que
/// a regra de bolso pontua).
fn bot_view(st: &State) -> State {
    let mut copy = st.clone();
    copy.events = Events::numbers_only();
    copy
}

impl Live {
    /// Liga os bots da partida.
    pub fn with_bots(mut self, side: BotSide) -> Live {
        self.bot = Some(Box::new(side));
        self
    }

    /// Dá aos bots a fila da partida, por onde a resposta volta. Feito ao subir a tarefa.
    pub fn bind_bots(&mut self, back: mpsc::WeakSender<Cmd>) {
        if let Some(bot) = &mut self.bot {
            bot.back = Some(back);
        }
    }

    /// A partida tem bot?
    pub fn has_bots(&self) -> bool {
        self.bot.is_some()
    }

    /// Quando o bot pode jogar de novo, se está numa pausa (o prazo que a tarefa também espera).
    pub(super) fn bot_wake(&self) -> Option<Instant> {
        self.bot.as_ref().and_then(|b| b.not_before)
    }

    /// Há uma jogada de bot a caminho ou numa pausa: a partida não pode sair da memória agora.
    pub(super) fn bot_busy(&self) -> bool {
        self.bot
            .as_ref()
            .is_some_and(|b| b.in_flight.is_some() || b.not_before.is_some())
    }

    /// O rewind trocou a partida: a `Job` que estava fora e a pausa deixam de valer.
    pub(super) fn reset_bots(&mut self) {
        if let Some(bot) = &mut self.bot {
            bot.epoch += 1;
            bot.in_flight = None;
            bot.not_before = None;
            // A busca que ainda roda era sobre o futuro que o rewind desfez.
            bot.stop_search();
        }
    }

    /// Os bots podem jogar agora? `_is_runnable_for_bots`: a partida não acabou e, com relógio, ele
    /// está andando (esperando os jogadores, suspenso ou pausado, bot nenhum mexe).
    fn bots_may_play(&self) -> bool {
        self.st.phase != Phase::GameOver
            && self
                .timed
                .as_ref()
                .is_none_or(|t| t.clock.status == ClockStatus::Running)
    }

    /// Depois de um comando: se um bot deve jogar e nenhuma `Job` está fora, manda uma.
    pub(super) fn poke_bots(&mut self) {
        if self.bot.is_none() {
            return;
        }
        let may_play = self.bots_may_play() && !self.log.as_ref().is_some_and(GameLog::is_full);
        // Uma conexão com a fila pela metade é um cliente que não acompanha as jogadas.
        let congested = self
            .conns
            .iter()
            .any(|c| c.tx.capacity() * 2 < c.tx.max_capacity());
        let Live {
            bot,
            game,
            st,
            session,
            ..
        } = self;
        let Some(bot) = bot.as_deref_mut() else {
            return;
        };
        if let Some(until) = bot.not_before {
            if Instant::now() < until {
                return;
            }
            bot.not_before = None;
        }
        if !may_play || bot.in_flight.is_some() || bot.halted {
            return;
        }
        let Some(back) = bot.back.clone() else {
            return;
        };
        let Some(owed) = bots::next_owed(game, st, session, &bot.heroes) else {
            return;
        };
        let Some(task) = bots::task_for(game, st, &owed, &bot.heroes) else {
            return;
        };
        let Some(slot) = bot.heroes.iter().position(|h| *h == owed.hero()) else {
            return;
        };
        // Como o Python, que só joga de novo depois de o envio da jogada acabar: o bot espera o
        // cliente lento em vez de vê-lo fechado (a fila de 8 mensagens enche em milissegundos
        // numa partida só de bots). Passados `SLOW_CLIENT_WAIT`, segue sem ele e a regra de
        // sempre vale: a conexão de fila cheia é fechada.
        if congested {
            let now = Instant::now();
            let since = *bot.congested_since.get_or_insert(now);
            if now.duration_since(since) < SLOW_CLIENT_WAIT {
                bot.not_before = Some(now + SLOW_CLIENT_RETRY);
                return;
            }
        } else {
            bot.congested_since = None;
        }
        // O herói de `heuristic` ou `ismcts` decide com o agente dele sobre uma cópia do estado; o
        // de `random`, só com o sorteio.
        let kind = bot.specs[slot].kind;
        let mut play = None;
        let mut permits = Arc::clone(&bot.permits);
        if kind != BotKind::Random {
            let settings = bot.specs[slot].search_settings();
            let seed = bot.seeds[slot] as u64;
            let brain = match bot.brains[slot].take() {
                Some(brain) => brain,
                // A primeira decisão do herói, ou a thread perdeu o agente: nasce da semente.
                None => match Brain::build_in(game, kind, &settings, seed, &bot.env) {
                    Some(brain) => Box::new(brain),
                    None => return,
                },
            };
            let cancel = Arc::new(AtomicBool::new(false));
            bot.cancel = Some(Arc::clone(&cancel));
            let owner = game.heroes[owed.hero() as usize].id.clone();
            let bounded = kind == BotKind::Ismcts;
            if bounded {
                permits = Arc::clone(&bot.search_permits);
            }
            play = Some(Play {
                ctx: Ctx {
                    game: Arc::clone(game),
                    st: Arc::new(bot_view(st)),
                    owned: bots::owned_for(game, st, &owed, &bot.heroes),
                    owed: owed.clone(),
                },
                brain,
                fallback: bot.fallbacks[slot].take(),
                fallback_seed: bots::fallback_seed(&bot.game_id, &owner),
                cancel,
                game_id: bot.game_id.clone(),
                owner,
                bounds: bounded.then(|| Bounds {
                    queue: bot.queue_timeout,
                    search: Duration::from_secs_f64(settings.timeout_seconds),
                }),
            });
        }
        let rng = bot.rngs[slot]
            .take()
            .unwrap_or_else(|| Box::new(PyRandom::from_int(bot.seeds[slot])));
        bot.ticket += 1;
        bot.in_flight = Some(bot.ticket);
        bots::dispatch(
            permits,
            back,
            Job {
                ticket: bot.ticket,
                epoch: bot.epoch,
                owed,
                task,
                slot,
                rng,
                policy: bot.policy,
                play,
            },
        );
    }

    /// Os bots pararam: o motivo vai para o log do servidor e nada mais acontece até o próximo
    /// comando de fora.
    fn bots_halt(&mut self, why: &str) {
        log(&format!(
            "partida {}: o bot parou ({why}); volta a tentar no próximo comando",
            self.id
        ));
        if let Some(bot) = &mut self.bot {
            bot.halted = true;
        }
    }

    /// Chegou a resposta de uma `Job` (`Cmd::Bot`).
    pub(super) fn bot_answer(&mut self, answer: Answer) {
        let Answer {
            ticket,
            epoch,
            owed,
            slot,
            rng,
            brain,
            fallback,
            outcome,
        } = answer;
        let Some(bot) = self.bot.as_deref_mut() else {
            return;
        };
        if bot.in_flight != Some(ticket) || bot.epoch != epoch {
            return;
        }
        bot.in_flight = None;
        bot.cancel = None;
        if let (Some(rng), Some(cell)) = (rng, bot.rngs.get_mut(slot)) {
            *cell = Some(rng);
        }
        if let (Some(brain), Some(cell)) = (brain, bot.brains.get_mut(slot)) {
            *cell = Some(brain);
        }
        if let (Some(fallback), Some(cell)) = (fallback, bot.fallbacks.get_mut(slot)) {
            *cell = Some(fallback);
        }
        let choice = match outcome {
            Ok(choice) => choice,
            Err(why) => return self.bots_halt(&why),
        };
        // O estado pode ter andado enquanto o bot pensava: só vale se o lance devido é o mesmo.
        let heroes = bot.heroes.clone();
        if !self.bots_may_play()
            || bots::next_owed(&self.game, &self.st, &self.session, &heroes).as_ref() != Some(&owed)
        {
            return;
        }
        let Some((hero, mutation)) = self.bot_move(&owed, choice) else {
            return;
        };
        let accepted = self.apply_bot_move(hero, mutation);
        // Depois do fim da partida não há próxima jogada para esperar.
        if accepted
            && self.st.phase != Phase::GameOver
            && let Some(bot) = self.bot.as_deref_mut()
            && bot.has_human
            && !bot.pace.is_zero()
        {
            bot.not_before = Some(Instant::now() + bot.pace);
        }
    }

    /// A escolha do bot como o cliente a mandaria. `None` descarta a resposta (a mão ou as opções
    /// já não são as da `Job`, o que é o mesmo que o estado ter andado) ou, numa resposta que o
    /// pedido não aceita, para os bots.
    fn bot_move(&mut self, owed: &Owed, choice: Choice) -> Option<(u8, Mutation)> {
        let hero_id = |h: u8| self.game.heroes[h as usize].id.clone();
        match (owed, choice) {
            (Owed::Plan { hero, .. }, Choice::Card(card)) => {
                if !self.st.heroes[*hero as usize].hand.contains(&card) {
                    return None;
                }
                let id = self.game.cards[card as usize].id.clone();
                Some((*hero, Mutation::Commit(id)))
            }
            (Owed::Plan { hero, .. }, Choice::Pass) => Some((*hero, Mutation::Pass)),
            (Owed::Plan { hero, .. }, Choice::Finish) => Some((*hero, Mutation::FinishPlanning)),
            (Owed::Input { hero, request_id }, Choice::Option(i)) => {
                let option = self.st.request.as_ref()?.options.get(i).copied()?;
                let selection = selection_json(&self.game, &self.st, &option);
                Some((
                    *hero,
                    Mutation::Submit {
                        request_id: Some(request_id.clone()),
                        selection,
                    },
                ))
            }
            (Owed::Input { hero, request_id }, Choice::Skip) => Some((
                *hero,
                Mutation::Submit {
                    request_id: Some(request_id.clone()),
                    selection: json!("SKIP"),
                },
            )),
            // Quem decide e grava o lance é o `owner` (`decision.hero_id` do Python); a carta pode
            // ser de outro bot que ainda deve upgrade, e vai no `hero_id` da seleção.
            (Owed::Upgrade { owner, request_id }, Choice::Upgrade { hero, card }) => {
                let selection = json!({
                    "hero_id": hero_id(hero),
                    "card_id": self.game.cards[card as usize].id,
                });
                Some((
                    *owner,
                    Mutation::Submit {
                        request_id: Some(request_id.clone()),
                        selection,
                    },
                ))
            }
            _ => {
                self.bots_halt("the choice does not fit what was asked");
                None
            }
        }
    }

    /// Aplica a jogada do bot na partida, na transação de sempre (a foto, o `catch_unwind`, o
    /// log, o relógio, o envio). `true` se foi aceita.
    fn apply_bot_move(&mut self, hero: u8, mutation: Mutation) -> bool {
        let hero_id = self.game.heroes[hero as usize].id.clone();
        let at = (self.now)();
        let before = self.snapshot();
        let (round, turn) = (self.st.round, self.st.turn);
        let Live {
            game,
            st,
            session,
            timed,
            ..
        } = self;
        let hero_name = hero_id.as_str();
        let mut clock = timed.as_mut().map(|t| &mut t.clock);
        let applied = catch_unwind(AssertUnwindSafe(|| match &mutation {
            Mutation::Commit(card_id) => {
                stop_clock(&mut clock, hero_name, None, true, at);
                session.commit_card(game, st, hero, card_id)
            }
            Mutation::Pass => {
                stop_clock(&mut clock, hero_name, None, true, at);
                session.pass_turn(game, st, hero)
            }
            Mutation::Submit {
                request_id,
                selection,
            } => {
                stop_clock(&mut clock, hero_name, request_id.as_deref(), false, at);
                // Uma resposta automática da resolução é final: o desfazer congela antes dela.
                if st.phase == Phase::Resolution {
                    session.freeze_rollback(st);
                }
                session.advance(game, st, hero, selection)
            }
            _ => Err(CommandError::InvalidSelection),
        }));
        match applied {
            Ok(Ok(result)) => {
                self.save_swaps();
                // A resposta de pedido leva `"automatic": true`, como no Python: o refazer congela o
                // desfazer nela.
                let automatic = matches!(mutation, Mutation::Submit { .. });
                self.record_as(&mutation, hero, round, turn, automatic);
                if let Some(text) = &mut self.text {
                    match &mutation {
                        Mutation::Submit { selection, .. } => {
                            text.input_response(&hero_id, selection)
                        }
                        Mutation::Commit(card) => text.card_commit(&hero_id, card),
                        Mutation::Pass => text.pass_turn(&hero_id),
                        _ => {}
                    }
                    text.session_result(&result, self.st.round, self.st.turn);
                }
                self.finalize_clock();
                self.broadcast_events(&result.events);
                true
            }
            failed => {
                let why = match failed {
                    Ok(Err(e)) => e.to_string(),
                    Err(payload) => format!("panic: {}", panic_message(payload.as_ref())),
                    Ok(Ok(_)) => String::new(),
                };
                self.restore(before);
                self.finalize_clock();
                self.bots_halt(&format!("the game refused the move of {hero_id}: {why}"));
                false
            }
        }
    }

    // ---- O relógio e os bots ----------------------------------------------------------------

    /// `auto_ready_bot_heroes`: os heróis de bot marcam "pronto" numa partida com relógio que
    /// espera os jogadores (início, suspensão ou pausa). `Some(eventos)` se foi o último "pronto"
    /// que faltava e o relógio andou.
    pub(super) fn auto_ready_bots(&mut self, at: i64) -> Option<Vec<Value>> {
        let ids: Vec<String> = self
            .bot
            .as_ref()?
            .heroes
            .iter()
            .map(|h| self.game.heroes[*h as usize].id.clone())
            .collect();
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.clock_op(|t, _| {
                let mut started = false;
                if !t.clock.status.is_waiting() {
                    return started;
                }
                for id in &ids {
                    if t.clock.ready_hero_ids.contains(id) {
                        continue;
                    }
                    match t.set_player_ready(id, true, at) {
                        Ok(true) => started = true,
                        Ok(false) => {}
                        Err(e) => log(&format!("o bot {id} não pôde marcar pronto: {e}")),
                    }
                }
                started
            })
        }));
        match ran {
            Ok(Some((true, out))) => Some(self.absorb(out)),
            Ok(Some((false, out))) => {
                let _ = self.absorb(out);
                None
            }
            Ok(None) => None,
            Err(payload) => {
                error(&format!(
                    "partida {}: pânico ao marcar pronto o bot: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                None
            }
        }
    }

    /// `start_bot_lifecycle`: ao criar ou voltar uma partida, os bots marcam "pronto"; se isso
    /// começou o relógio, ele é gravado e todos recebem a visão antes de o bot jogar.
    pub(super) fn bot_lifecycle(&mut self) {
        if self.bot.is_none() || self.timed.is_none() {
            return;
        }
        let at = (self.now)();
        if let Some(events) = self.auto_ready_bots(at) {
            self.finalize_clock();
            self.broadcast_events(&events);
        }
    }
}
