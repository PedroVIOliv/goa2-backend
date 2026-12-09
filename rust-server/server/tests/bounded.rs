//! The bounded decision of `ismcts` (B11a, `goa2/server/bounded_compute.py`): each fallback to the rule of
//! thumb forced by an agent that errs, takes too long or plays what it cannot, with the reserve move, the
//! Python log line and the metrics; the abandoned search that stops; the cancelled decision; the
//! panic that takes nothing down; and the game that goes on (and closes) with the fallback in the middle.
//!
//! The metrics and the log are the process's and the tests run together: each takes the `SERIAL` and filters the
//! lines by its game's `game=`.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2::engine::session::GameOptions;
use goa2_bot::{Answer, Ask, Memos, Plan};
use goa2_server::bot_spec::{BotKind, BotSpec, Search};
use goa2_server::bots::{self, Choice, Owed};
use goa2_server::bounded::{self, Bounds, Finished, Play};
use goa2_server::brain::{Brain, Ctx, Failure, Mind, decide, fallback_thumb};
use goa2_server::live::{BotSide, Cmd, Live, Out, Seat};
use goa2_server::logging::{self, Level};
use serde_json::Map;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// One test at a time touches the process's metrics and log.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const HERO: u8 = 1;
const HERO_ID: &str = "hero_brogan";

/// What the fake agent does instead of deciding.
#[derive(Clone)]
enum Act {
    Fail(Failure),
    Panic,
    /// Sleeps and then plays the first card (the search that went past the deadline).
    Sleep(Duration),
    /// Plays the pass with cards in hand: a move the request does not accept.
    PassWithCards,
}

struct Scripted(Act);

impl Mind for Scripted {
    fn plan(
        &mut self,
        game: &goa2::domain::state::Game,
        st: &goa2::domain::state::State,
        hero: u8,
    ) -> Result<Plan, Failure> {
        match &self.0 {
            Act::Fail(f) => Err(f.clone()),
            Act::Panic => panic!("the search broke"),
            Act::Sleep(d) => {
                std::thread::sleep(*d);
                Ok(Plan::Commit(st.heroes[hero as usize].hand[0]))
            }
            Act::PassWithCards => {
                let _ = game;
                Ok(Plan::Pass)
            }
        }
    }

    fn answer(
        &mut self,
        _: &goa2::domain::state::Game,
        _: &goa2::domain::state::State,
        _: &Ask<'_>,
    ) -> Result<Option<Answer>, Failure> {
        Err(Failure::Error("the test only plans".into()))
    }
}

/// The first planning of a 1x1 game: the one who decides is Brogan.
fn planning_ctx() -> Ctx {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Quick, 7).expect("game");
    st.events = Events::numbers_only();
    let owed = Owed::Plan {
        hero: HERO,
        round: st.round,
        turn: st.turn,
    };
    Ctx {
        memos: Memos::new(&game),
        game: Arc::new(game),
        st: Arc::new(st),
        owed,
        owned: Vec::new(),
    }
}

fn play(ctx: &Ctx, game_id: &str, act: Act, bounds: Bounds) -> Play {
    Play {
        ctx: ctx.clone(),
        brain: Box::new(Brain::Custom(Box::new(Scripted(act)))),
        fallback: None,
        fallback_seed: 99,
        cancel: Arc::new(AtomicBool::new(false)),
        game_id: game_id.into(),
        owner: HERO_ID.into(),
        bounds: Some(bounds),
    }
}

/// The reserve move of a new agent: the one Python gives with `HeuristicAgent(seed)`.
fn reserve_move(ctx: &Ctx) -> Choice {
    let mut thumb = fallback_thumb(&ctx.game, 99, ctx.memos.clone());
    decide(&mut *thumb, ctx).expect("the rule of thumb plays")
}

fn lines_of(game_id: &str) -> Vec<String> {
    logging::captured()
        .into_iter()
        .filter(|l| l.contains(&format!("game={game_id}")))
        .collect()
}

fn bounds(queue_ms: u64, search_ms: u64) -> Bounds {
    Bounds {
        queue: Duration::from_millis(queue_ms),
        search: Duration::from_millis(search_ms),
    }
}

/// Turns on capture and zeroes the metrics; returns the test's lock.
async fn begin() -> tokio::sync::MutexGuard<'static, ()> {
    let guard = SERIAL.lock().await;
    logging::set_level(Level::Debug);
    logging::capture(true);
    bounded::reset_metrics();
    guard
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_that_decides_in_time_answers_without_a_fallback() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    // The search plays the first card: what it returns is what counts, and nothing falls back.
    let first = ctx.st.heroes[HERO as usize].hand[0];
    let done = bounded::run_bounded(
        bots::permits(1),
        play(&ctx, "ok1", Act::Sleep(Duration::ZERO), bounds(1000, 5000)),
    )
    .await;
    assert_eq!(done.outcome, Ok(Choice::Card(first)));
    assert!(done.brain.is_some());
    let m = bounded::metrics();
    assert_eq!(
        (
            m.total_calls,
            m.fallback_queue_timeout,
            m.fallback_search_timeout
        ),
        (1, 0, 0)
    );
    assert_eq!((m.fallback_error, m.fallback_invalid_decision), (0, 0));
    let lines = lines_of("ok1");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0]
            .starts_with("DEBUG: goa2-server: ismcts: ok game=ok1 owner=hero_brogan queue_wait="),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_free_slot_in_the_queue_timeout_falls_back_to_the_pocket_rule() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    let started = Instant::now();
    // No slot: the decision waits `queue` and falls back, without touching the search.
    let done = bounded::run_bounded(
        Arc::new(tokio::sync::Semaphore::new(0)),
        play(&ctx, "qt1", Act::Panic, bounds(60, 5000)),
    )
    .await;
    assert!(started.elapsed() >= Duration::from_millis(60));
    assert_eq!(done.outcome, Ok(reserve_move(&ctx)));
    assert!(
        done.fallback.is_some(),
        "the spare agent stays for the next one"
    );
    let m = bounded::metrics();
    assert_eq!((m.total_calls, m.fallback_queue_timeout), (1, 1));
    assert!(m.total_queue_wait_seconds >= 0.06);
    assert_eq!(m.current_queue_depth, 0);
    let lines = lines_of("qt1");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "INFO: goa2-server: ismcts: fallback=queue_timeout game=qt1 owner=hero_brogan queue_wait=0.0"
        ),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_without_a_finished_simulation_falls_back_as_internal_deadline() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    let done = bounded::run_bounded(
        bots::permits(1),
        play(
            &ctx,
            "id1",
            Act::Fail(Failure::Deadline),
            bounds(1000, 2500),
        ),
    )
    .await;
    assert_eq!(done.outcome, Ok(reserve_move(&ctx)));
    let m = bounded::metrics();
    assert_eq!(
        (m.total_calls, m.fallback_search_timeout, m.late_completions),
        (1, 1, 0)
    );
    let lines = lines_of("id1");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "INFO: goa2-server: ismcts: fallback=search_timeout source=internal_deadline \
             game=id1 owner=hero_brogan search_wait=0.0"
        ) && lines[0].ends_with("timeout=2.500s"),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_that_overruns_the_timeout_falls_back_and_its_late_result_is_dropped() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    let permits = bots::permits(1);
    let started = Instant::now();
    // The search sleeps 400 ms and the deadline is 100 ms: the decision falls back at the deadline, the thread ends later.
    let done = bounded::run_bounded(
        Arc::clone(&permits),
        play(
            &ctx,
            "st1",
            Act::Sleep(Duration::from_millis(400)),
            bounds(1000, 100),
        ),
    )
    .await;
    assert!(
        started.elapsed() >= Duration::from_millis(400),
        "wait for the thread to finish"
    );
    assert_eq!(
        done.outcome,
        Ok(reserve_move(&ctx)),
        "the spare one counts, not the late one"
    );
    assert!(
        done.brain.is_some(),
        "the agent comes back along with the discarded result"
    );
    let m = bounded::metrics();
    assert_eq!((m.fallback_search_timeout, m.late_completions), (1, 1));
    // The slot only comes back when the abandoned thread ends: it is the process's cap on searches.
    assert_eq!(permits.available_permits(), 1);
    let lines = lines_of("st1");
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "INFO: goa2-server: ismcts: fallback=search_timeout game=st1 owner=hero_brogan search_wait=0.1"
        ) && lines[0].ends_with("timeout=0.100s")
            && !lines[0].contains("source="),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with("INFO: goa2-server: ismcts: late_completion (dropped) game=st1 owner=hero_brogan search_wall=0.4"),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_the_request_does_not_take_falls_back_as_invalid_decision() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    // Python checks the move before delivering it: passing with cards in hand is not allowed.
    let done = bounded::run_bounded(
        bots::permits(1),
        play(&ctx, "iv1", Act::PassWithCards, bounds(1000, 5000)),
    )
    .await;
    assert_eq!(done.outcome, Ok(reserve_move(&ctx)));
    let m = bounded::metrics();
    assert_eq!(
        (m.total_calls, m.fallback_invalid_decision, m.fallback_error),
        (1, 1, 0)
    );
    let lines = lines_of("iv1");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "WARNING: goa2-server: ismcts: fallback=invalid_decision game=iv1 owner=hero_brogan \
             reason=cannot pass with cards in hand search_wall=0.0"
        ),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_error_or_a_panic_of_the_search_falls_back_as_error() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    for (id, act, text) in [
        (
            "er1",
            Act::Fail(Failure::Error("the search did not know".into())),
            "the search did not know",
        ),
        ("er2", Act::Panic, "the bot panicked: the search broke"),
    ] {
        let done =
            bounded::run_bounded(bots::permits(1), play(&ctx, id, act, bounds(1000, 5000))).await;
        assert_eq!(done.outcome, Ok(reserve_move(&ctx)), "{id}");
        assert!(
            done.brain.is_some(),
            "the panic does not take the agent away ({id})"
        );
        let lines = lines_of(id);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with(&format!(
                "ERROR: goa2-server: ismcts: fallback=error game={id} owner=hero_brogan search_wall=0.0"
            )) && lines[0].ends_with(&format!("\n{text}")),
            "{lines:?}"
        );
    }
    assert_eq!(bounded::metrics().fallback_error, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn when_the_pocket_rule_fails_too_the_bot_gives_up_with_the_log_line() {
    let _guard = begin().await;
    let mut ctx = planning_ctx();
    // A request move with no open request: neither the search nor the rule of thumb has anything to answer.
    ctx.owed = Owed::Input {
        hero: HERO,
        request_id: "r1".into(),
    };
    let done = bounded::run_bounded(
        bots::permits(1),
        play(
            &ctx,
            "ff1",
            Act::Fail(Failure::Error("failed".into())),
            bounds(1000, 5000),
        ),
    )
    .await;
    assert_eq!(done.outcome, Err("no open request to answer".to_string()));
    let lines = lines_of("ff1");
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[0].contains("fallback=error"), "{lines:?}");
    assert!(
        lines[1].starts_with(
            "ERROR: goa2-server: ismcts: heuristic fallback also failed game=ff1 owner=hero_brogan reason=error\n"
        ),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_decision_answers_nothing_and_does_not_count_as_a_fallback() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    let p = play(&ctx, "cn1", Act::Panic, bounds(1000, 5000));
    p.cancel.store(true, Ordering::Relaxed);
    let done = bounded::run_bounded(bots::permits(1), p).await;
    assert_eq!(done.outcome, Err("the decision was cancelled".to_string()));
    let m = bounded::metrics();
    assert_eq!(
        (
            m.fallback_queue_timeout,
            m.fallback_search_timeout,
            m.fallback_error,
            m.fallback_invalid_decision
        ),
        (0, 0, 0, 0)
    );
    assert!(lines_of("cn1").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plain_bot_has_no_fallback_and_a_panic_is_only_an_error() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    let Finished { outcome, brain, .. } = bounded::run_plain(
        bots::permits(1),
        play(&ctx, "pl1", Act::Panic, bounds(1000, 5000)),
    )
    .await;
    assert_eq!(
        outcome,
        Err("the bot panicked: the search broke".to_string())
    );
    assert!(brain.is_some());
    // The `heuristic` does not enter the metrics nor the search log.
    assert_eq!(bounded::metrics().total_calls, 0);
    assert!(lines_of("pl1").is_empty());
}

/// The real abandoned search stops when the deadline passes: it does not go on to the end of the iterations.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_abandoned_real_search_stops_at_the_cancel_instead_of_running_on() {
    let _guard = begin().await;
    let ctx = planning_ctx();
    let search = Search {
        iterations: 4096,
        timeout_seconds: 60.0,
        ..Search::default()
    };
    let brain = Brain::build(&ctx.game, BotKind::Ismcts, &search, 5, 2).expect("search");
    let mut p = play(&ctx, "rs1", Act::Panic, bounds(1000, 30));
    p.brain = Box::new(brain);
    let started = Instant::now();
    let done = bounded::run_bounded(bots::permits(1), p).await;
    // 30 ms deadline against 4096 iterations in 60 s: it only ends early if the stop request arrived.
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(done.outcome, Ok(reserve_move(&ctx)));
    assert_eq!(bounded::metrics().late_completions, 1);
}

// ---- The game goes on (and closes) with the fallback in the middle ------------------------------

fn live_with(
    brain: Brain,
    spec: BotSpec,
    id: &str,
) -> (
    Live,
    mpsc::Receiver<Out>,
    mpsc::Sender<Cmd>,
    mpsc::Receiver<Cmd>,
) {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (mut game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Quick, 7).expect("game");
    game.tracks_reveals = true;
    st.events = Events::on();
    let side = BotSide::with_specs(&game, id, &[(HERO, spec)], Duration::ZERO, bots::permits(2))
        .with_brain(0, brain);
    let mut live = Live::new(
        id.into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions::default(),
    )
    .with_bots(side);
    let (tx, rx) = mpsc::channel(64);
    live.bind_bots(tx.downgrade());
    let (out, out_rx) = mpsc::channel(4096);
    live.handle(Cmd::Join {
        seat: Seat::Hero(1 - HERO),
        conn: 1,
        tx: out,
    });
    (live, out_rx, tx, rx)
}

fn ismcts_spec(timeout: f64) -> BotSpec {
    let mut spec = BotSpec::new(BotKind::Ismcts);
    spec.search = Some(Search {
        timeout_seconds: timeout,
        ..Search::default()
    });
    spec
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_game_applies_the_reserve_move_and_keeps_playing_after_a_fallback() {
    let _guard = begin().await;
    let (mut live, mut out, _tx, mut rx) = live_with(
        Brain::Custom(Box::new(Scripted(Act::Fail(Failure::Error(
            "failed".into(),
        ))))),
        ismcts_spec(5.0),
        "lv1",
    );
    while out.try_recv().is_ok() {}
    live.handle(Cmd::Poke);
    let answer = match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
        Ok(Some(Cmd::Bot(answer))) => answer,
        _ => panic!("expected the bot's answer"),
    };
    // The fallback is the move: a card from the hand, and the reserve agent comes back with the answer.
    assert!(
        matches!(answer.outcome, Ok(Choice::Card(_))),
        "{:?}",
        answer.outcome
    );
    assert!(answer.fallback.is_some());
    live.handle(Cmd::Bot(answer));
    let mut views = 0;
    while let Ok(item) = out.try_recv() {
        if let Out::Text(text) = item {
            let v: serde_json::Value = serde_json::from_slice(&text).expect("JSON");
            views += usize::from(v["type"] == "STATE_UPDATE");
        }
    }
    assert_eq!(
        views, 1,
        "the human sees the bot's move as a `STATE_UPDATE`"
    );
    let lines = lines_of("lv1");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("fallback=error game=lv1 owner=hero_brogan"),
        "{lines:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_the_game_stops_the_search_that_is_still_running() {
    let _guard = begin().await;
    // A real search that, on its own, would take a minute.
    let search = Search {
        iterations: 4096,
        timeout_seconds: 60.0,
        ..Search::default()
    };
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, _) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Quick, 7).expect("game");
    let brain = Brain::build(&game, BotKind::Ismcts, &search, 5, 2).expect("search");
    let mut spec = BotSpec::new(BotKind::Ismcts);
    spec.search = Some(search);
    let (mut live, _out, _tx, mut rx) = live_with(brain, spec, "cl1");
    live.handle(Cmd::Poke);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let before = Instant::now();
    drop(live);
    // The thread sees the stop request and ends soon (without that it would occupy the slot for a minute): the answer
    // that comes back is that of the cancelled decision. In the real game the queue has already closed and it is lost.
    let answer = match tokio::time::timeout(Duration::from_secs(5), rx.recv()).await {
        Ok(Some(Cmd::Bot(answer))) => answer,
        _ => panic!("the closed search should return the cancelled decision"),
    };
    assert!(
        before.elapsed() < Duration::from_secs(5),
        "{:?}",
        before.elapsed()
    );
    assert_eq!(
        answer.outcome,
        Err("the decision was cancelled".to_string())
    );
}

#[test]
fn the_reserve_seed_is_the_python_one() {
    // The numbers come from Python: `game_entropy("game-x")` and `game_entropy ^ (sha1(hero_id)[:8] & mask63)`.
    assert_eq!(bots::game_entropy("game-x"), 3_635_014_676_952_283_890);
    assert_eq!(
        bots::fallback_seed("game-x", HERO_ID),
        2_449_768_155_019_139_058
    );
}
