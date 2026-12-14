//! The part of the game that talks to the bots (F13). Everything here only exists in a game created with
//! `bots` (`Live::bot` is `None` in the others): the game without a bot gets no task, queue or
//! work at all, only a null pointer checked once per command.
//!
//! The cycle (`docs/pesquisa/servidor-rust.md`, section 6). After each command the game task
//! asks "must any bot play?" (`poke_bots`). If so, it sends a `Job` out
//! (`bots::dispatch`) and **does not wait**: it keeps serving the other commands. The answer comes back
//! as `Cmd::Bot`, in the ordinary queue; `bot_answer` checks whether it still counts and, if so, applies the
//! move like Python (`bots.py`):
//!
//! - the clock stops charging the hero as in an accepted decision, but the elapsed time is **not** charged
//!   nor is a human action marked (`prepare_timed_mutation` and `mark_human_action` stay
//!   out);
//! - an answer to a request in resolution freezes the undo before it is applied
//!   (`Session::freeze_rollback`), and the log record carries `"automatic": true`;
//! - nobody receives `ACTION_RESULT`: everyone receives the `STATE_UPDATE` from their point of view;
//! - with a human at the table, the bot waits `bot_pace` between one move and the next.
//!
//! An answer that does not count (the state moved on, another move is owed, the rewind swapped the game)
//! is discarded silently and the question is asked again. One that the engine refuses, a panic or an error
//! from the bot **stops that game's bots** until the next outside command, with the state restored:
//! the game, the humans and the other games go on.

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
use goa2_bot::{Memos, Thumb};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Semaphore, mpsc};

/// How long the bot waits for a client that does not keep up with the moves before going on without it.
const SLOW_CLIENT_WAIT: Duration = Duration::from_secs(30);
/// How often the bot looks again at the slow client's queue.
const SLOW_CLIENT_RETRY: Duration = Duration::from_millis(5);

/// What the game keeps of its bots.
pub struct BotSide {
    /// The bot heroes (index at the table), in table order.
    heroes: Vec<u8>,
    /// Each bot hero's generator, in the same order; `None` while the `Job` carries it.
    rngs: Vec<Option<Box<PyRandom>>>,
    /// Each generator's seed, to redo it if the `Job` lost it.
    seeds: Vec<u128>,
    /// What each bot hero is (the `POST /games` declaration), in the same order.
    specs: Vec<BotSpec>,
    /// Each `heuristic` or `ismcts` hero's agent; `None` while the `Job` carries it, or before
    /// the first decision (born on the first move, when the game already exists).
    brains: Vec<Option<Box<Brain>>>,
    /// The simple rule of thumb of each `ismcts` hero, `bounded_compute`'s fallback one:
    /// born on the first fallback and stays (like Python's `_bot_fallback_agents`).
    fallbacks: Vec<Option<Box<Thumb>>>,
    /// The game's text notebooks, one for the whole game: the rules of thumb of all its bot heroes
    /// (and the fallbacks) drink from the same ones, as the generator's agent does. Born on the first
    /// decision of a `heuristic` or `ismcts` hero (a game of `random` bots never has them) and bounded
    /// (a few bytes per card); they die with the game.
    memos: Option<Memos>,
    game_id: String,
    /// What the process gives the search: `GOA2_SEARCH_WORKERS` (the threads that search each `ismcts`
    /// decision) and the hybrid leaf's network.
    env: BotEnv,
    /// The `ismcts` search slots (`GOA2_BOT_SEARCHES`); `random` and `heuristic` use the
    /// `permits`, which are other ones: a long search does not hold up a cheap bot's move.
    search_permits: Arc<Semaphore>,
    /// How long a search waits for the slot before falling back.
    queue_timeout: Duration,
    /// The stop request of the `Job` that is out: the game closing or the rewind swapping it turns it on.
    cancel: Option<Arc<AtomicBool>>,
    /// There is a hero who is not a bot: the bot waits `pace` between moves.
    has_human: bool,
    pace: Duration,
    /// The bot only plays again from this instant (the pause after a move).
    not_before: Option<Instant>,
    permits: Arc<Semaphore>,
    /// The game's own queue, through which the answer comes back. Weak: does not keep the task alive.
    back: Option<mpsc::WeakSender<Cmd>>,
    /// The `Job` that is out (at most one per game).
    in_flight: Option<u64>,
    ticket: u64,
    /// The game's lap: the rewind swaps it and the earlier `Job`s stop counting.
    epoch: u64,
    /// Stopped after a failure, until the next outside command.
    halted: bool,
    /// Since when a connection with a full queue has made the bot wait.
    congested_since: Option<Instant>,
    policy: Policy,
}

impl BotSide {
    /// `heroes` are the indices of the bot heroes, all draw ones (`random`). Each one's seed
    /// is the Python factory's: SHA-1 of the game id, xor the hero's position among the bot ones in the
    /// id order.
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

    /// `bots` are the bot heroes (index at the table) and what each one is.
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
            memos: None,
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

    /// The slots and workers of `ismcts` (the rest stays as `new` left it).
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

    /// The process's network (`GOA2_HYBRID_VALUE_MODEL`): the `ismcts` hybrid leaf.
    pub fn with_model(mut self, hybrid: Option<Arc<HybridModel>>) -> BotSide {
        self.env.hybrid = hybrid;
        self
    }

    /// Some hero is `heuristic` or `ismcts`: the game keeps the publicly revealed cards
    /// (`Game::tracks_reveals`), which the rule of thumb reads.
    pub fn reads_reveals(&self) -> bool {
        self.specs.iter().any(|s| s.kind != BotKind::Random)
    }

    /// Gives the hero in `slot` an agent of their own (the tests).
    pub fn with_brain(mut self, slot: usize, brain: Brain) -> BotSide {
        self.brains[slot] = Some(Box::new(brain));
        self
    }

    /// The stop request of the decision that is out, if there is one.
    fn stop_search(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Swaps the policy (the tests put one that panics or errs).
    pub fn with_policy(mut self, policy: Policy) -> BotSide {
        self.policy = policy;
        self
    }

    /// An outside command arrived: the bots that stopped on a failure try again.
    pub(super) fn resume(&mut self) {
        self.halted = false;
    }
}

impl Drop for BotSide {
    /// The game just ceased to exist (closed, deleted): the search that is still running stops at the next
    /// check and the thread ends; the result has nowhere to go.
    fn drop(&mut self) {
        self.stop_search();
    }
}

/// The copy of the state the bot reads: the usual one, without collecting events (only the request's numbers, which
/// the rule of thumb scores).
fn bot_view(st: &State) -> State {
    let mut copy = st.clone();
    copy.events = Events::numbers_only();
    // The bot never sees a question that the offer filter narrowed to its only option: the copy answers
    // it by itself (the live game's own question is answered by `poke_bots`, as a recorded input).
    copy.answer_forced = true;
    copy
}

impl Live {
    /// Turns on the game's bots.
    pub fn with_bots(mut self, side: BotSide) -> Live {
        self.bot = Some(Box::new(side));
        self
    }

    /// Gives the bots the game's queue, through which the answer comes back. Done when starting the task.
    pub fn bind_bots(&mut self, back: mpsc::WeakSender<Cmd>) {
        if let Some(bot) = &mut self.bot {
            bot.back = Some(back);
        }
    }

    /// Does the game have a bot?
    pub fn has_bots(&self) -> bool {
        self.bot.is_some()
    }

    /// When the bot can play again, if it is in a pause (the deadline the task also waits for).
    pub(super) fn bot_wake(&self) -> Option<Instant> {
        self.bot.as_ref().and_then(|b| b.not_before)
    }

    /// A bot move is on its way or in a pause: the game cannot leave memory now.
    pub(super) fn bot_busy(&self) -> bool {
        self.bot
            .as_ref()
            .is_some_and(|b| b.in_flight.is_some() || b.not_before.is_some())
    }

    /// The rewind swapped the game: the `Job` that was out and the pause stop counting.
    pub(super) fn reset_bots(&mut self) {
        if let Some(bot) = &mut self.bot {
            bot.epoch += 1;
            bot.in_flight = None;
            bot.not_before = None;
            // The search that is still running was about the future that the rewind undid.
            bot.stop_search();
        }
    }

    /// Can the bots play now? `_is_runnable_for_bots`: the game has not ended and, with a clock, it
    /// is running (waiting for the players, suspended or paused, no bot moves).
    fn bots_may_play(&self) -> bool {
        self.st.phase != Phase::GameOver
            && self
                .timed
                .as_ref()
                .is_none_or(|t| t.clock.status == ClockStatus::Running)
    }

    /// After a command: if a bot must play and no `Job` is out, sends one.
    pub(super) fn poke_bots(&mut self) {
        if self.bot.is_none() {
            return;
        }
        let may_play = self.bots_may_play() && !self.log.as_ref().is_some_and(GameLog::is_full);
        // A connection with a half-full queue is a client that does not keep up with the moves.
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
        // A question the offer filter narrowed to its only option (NebKher's laugh, a repeat that does
        // nothing) is not a decision: it is answered here, with no search and no draw, and recorded as an
        // automatic input like any other bot answer.
        if matches!(owed, Owed::Input { .. }) && st.request.as_ref().is_some_and(|q| q.forced) {
            if let Some((hero, mutation)) = self.bot_move(&owed, Choice::Option(0))
                && self.apply_bot_move(hero, mutation)
            {
                self.poke_bots();
            }
            return;
        }
        let Some(task) = bots::task_for(game, st, &owed, &bot.heroes) else {
            return;
        };
        let Some(slot) = bot.heroes.iter().position(|h| *h == owed.hero()) else {
            return;
        };
        // As in Python, which only plays again after the sending of the move finishes: the bot waits for the
        // slow client instead of seeing it closed (the queue of 8 messages fills in milliseconds
        // in a game of only bots). After `SLOW_CLIENT_WAIT`, it goes on without it and the
        // usual rule holds: the full-queue connection is closed.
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
        // The `heuristic` or `ismcts` hero decides with their agent on a copy of the state; the
        // `random` one, only with the draw.
        let kind = bot.specs[slot].kind;
        let mut play = None;
        let mut permits = Arc::clone(&bot.permits);
        if kind != BotKind::Random {
            let settings = bot.specs[slot].search_settings();
            let seed = bot.seeds[slot] as u64;
            let memos = bot.memos.get_or_insert_with(|| Memos::new(game)).clone();
            let brain = match bot.brains[slot].take() {
                Some(brain) => brain,
                // The hero's first decision, or the thread lost the agent: it is born from the seed.
                None => match Brain::build_in(game, kind, &settings, seed, &bot.env, &memos) {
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
                    memos,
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

    /// The bots stopped: the reason goes to the server log and nothing else happens until the next
    /// outside command.
    fn bots_halt(&mut self, why: &str) {
        log(&format!(
            "game {}: the bot stopped ({why}); it will try again on the next command",
            self.id
        ));
        if let Some(bot) = &mut self.bot {
            bot.halted = true;
        }
    }

    /// The answer of a `Job` arrived (`Cmd::Bot`).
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
        // The state may have moved on while the bot thought: it only counts if the owed move is the same.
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
        // After the end of the game there is no next move to wait for.
        if accepted
            && self.st.phase != Phase::GameOver
            && let Some(bot) = self.bot.as_deref_mut()
            && bot.has_human
            && !bot.pace.is_zero()
        {
            bot.not_before = Some(Instant::now() + bot.pace);
        }
    }

    /// The bot's choice as the client would send it. `None` discards the answer (the hand or the options
    /// are no longer the `Job`'s, which is the same as the state having moved on) or, in an answer the
    /// request does not accept, stops the bots.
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
            // Whoever decides and writes the move is the `owner` (Python's `decision.hero_id`); the card may
            // be another bot's who still owes an upgrade, and goes in the selection's `hero_id`.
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

    /// Applies the bot's move to the game, in the usual transaction (the snapshot, the `catch_unwind`, the
    /// log, the clock, the sending). `true` if it was accepted.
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
                // An automatic answer in resolution is final: the undo freezes before it.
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
                // The request answer carries `"automatic": true`, as in Python: the redo freezes the
                // undo on it.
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

    // ---- The clock and the bots ------------------------------------------------------------------

    /// `auto_ready_bot_heroes`: the bot heroes mark "ready" in a game with a clock that
    /// waits for the players (start, suspension or pause). `Some(events)` if it was the last "ready"
    /// missing and the clock ran.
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
                        Err(e) => log(&format!("bot {id} could not mark ready: {e}")),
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
                    "game {}: panic while marking the bot ready: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                None
            }
        }
    }

    /// `start_bot_lifecycle`: on creating or returning a game, the bots mark "ready"; if that
    /// started the clock, it is written and everyone receives the view before the bot plays.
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
