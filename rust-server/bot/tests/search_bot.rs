//! B11a: the `SearchBot` (the `ISMCTSAgent` with the `ISMCTSStrategy` and, with several workers, the
//! `RootParallelStrategy`) plays whole games, is reproducible, respects the deadline and the stop
//! request, and does not grow with the number of decisions.
//!
//! The decision-by-decision check with Python is the server probe's
//! (`tools/servidor/gravar_bots.py`): it needs the `ismcts` on the server on both sides. Here we
//! prove what does not depend on it.

mod support;

use goa2::domain::state::{Game, State};
use goa2_bot::moves::moves_json;
use goa2_bot::search::{BotError, Material, SearchBot, SearchBotConfig, SearchConfig, SearchError};
use goa2_bot::{Config, Limits, MoveLog, Plan, Reason, Thumb, play};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use support::{first_difference, heroes, lines, start};

fn table(seed: u64) -> (Game, State) {
    let (game, st, _) = start(
        &heroes(),
        &serde_json::json!({
            "name": "busca", "world_seed": seed, "map": "forgotten_island", "game_type": "LONG",
            "red": ["Arien"], "blue": ["Brogan"],
        }),
    );
    (game, st)
}

/// The three rules of thumb of the server's `ismcts` (`bot_factory.agent_for_spec`): the environment with
/// the live hints, the root's prior with `exact_cards` and what is decided without search (the upgrade) with
/// `try_upgrades`.
fn bot(
    game: &Game,
    iterations: u32,
    workers: usize,
    timeout: Option<Duration>,
) -> SearchBot<Material> {
    bot_for(game, 0x0123_4567_89ab_cdef, iterations, 2, workers, timeout)
}

fn bot_for(
    game: &Game,
    seed: u64,
    iterations: u32,
    horizon: u16,
    workers: usize,
    timeout: Option<Duration>,
) -> SearchBot<Material> {
    let magnitude = seed.to_be_bytes();
    let base = Config {
        try_upgrades: false,
        ..Config::production()
    };
    let cfg = SearchBotConfig {
        search: SearchConfig::classic(iterations, horizon),
        seed: magnitude.to_vec(),
        workers,
        timeout,
    };
    SearchBot::new(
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
    )
}

/// Plays `rounds` rounds with the bot for all the heroes and returns the list of moves.
fn rounds(rounds: u16, iterations: u32, workers: usize) -> (Vec<Value>, usize) {
    let (game, mut st) = table(970_031);
    let mut bot = bot(&game, iterations, workers, None);
    let mut log = MoveLog::default();
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    let outcome = play(&game, &mut st, &mut bot, limits, &mut log).expect("plays");
    assert_eq!(outcome.reason, Reason::MaxRounds);
    assert_eq!(bot.take_failure(), None, "the bot failed in a decision");
    let moves = moves_json(&game, &st, &log.0);
    (moves.as_array().expect("list").clone(), bot.bytes())
}

#[test]
fn one_worker_plays_and_repeats_itself() {
    let (a, _) = rounds(2, 6, 1);
    let (b, _) = rounds(2, 6, 1);
    assert!(a.len() > 10, "few decisions: {}", a.len());
    assert_eq!(a, b);
}

#[test]
fn two_workers_play_and_repeat_themselves() {
    // The workers search on threads, but the sum is in their order: the game comes out equal.
    let (a, _) = rounds(2, 6, 2);
    let (b, _) = rounds(2, 6, 2);
    assert!(a.len() > 10, "few decisions: {}", a.len());
    assert_eq!(a, b);
}

#[test]
fn the_memory_does_not_grow_with_the_decisions() {
    let (_, short) = rounds(1, 8, 2);
    let (_, long) = rounds(3, 8, 2);
    assert!(long < 8 << 20, "{long} bytes");
    // Three rounds see larger positions than one, but the tree's cap is the same.
    assert!(long <= short * 2, "{short} bytes in 1 round, {long} in 3");
}

fn plan_error(workers: usize, timeout: Option<Duration>, cancel: bool) -> BotError {
    let (game, mut st) = table(970_032);
    st.events.numbers = true;
    let mut bot = bot(&game, 64, workers, timeout);
    let flag = Arc::new(AtomicBool::new(cancel));
    bot.set_cancel(Some(flag));
    bot.decide_plan(&game, &st, 0).expect_err("does not decide")
}

#[test]
fn a_deadline_with_no_simulation_done_is_an_error() {
    let past = Some(Duration::from_nanos(1));
    assert_eq!(
        plan_error(1, past, false),
        BotError::Search(SearchError::Deadline)
    );
    // With workers, each one gives up on seeing the deadline passed and the error gathers the reasons.
    assert!(matches!(plan_error(2, past, false), BotError::Workers(_)));
}

#[test]
fn a_cancelled_search_stops_with_cancelled() {
    for workers in [1, 2] {
        assert_eq!(
            plan_error(workers, None, true),
            BotError::Search(SearchError::Cancelled),
            "{workers} worker(s)"
        );
    }
}

#[test]
fn a_short_deadline_returns_what_the_simulations_did() {
    for workers in [1, 2] {
        let (game, mut st) = table(970_033);
        st.events.numbers = true;
        let mut bot = bot(&game, 4000, workers, Some(Duration::from_millis(300)));
        let started = Instant::now();
        let plan = bot
            .decide_plan(&game, &st, 0)
            .expect("decides within the deadline");
        assert!(matches!(plan, Plan::Commit(_)), "{plan:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{workers} worker(s): {:?}",
            started.elapsed()
        );
    }
}

/// Python's recording of these games ran on the fork's engine at rules version 11 (production's rules). The Rust
/// has two deliberate differences from it that reach a search: the hidden draw keeps on the table the
/// tier I card the perspective sees face up (B12; Python's took it off) and the dry run does not count the optional
/// discard of Brogan's Throwing Axe as "does something" (production-rules, 10/12/2026). In these games the moves
/// are equal until the index given and the Rust's agent goes its own way after it. Checked when the fixtures were
/// recorded: with the draw's filter and the Axe fix switched off, the whole of both games equals Python's.
const THE_RUST_AGENT_LEAVES_PYTHONS_AT: [(&str, usize); 2] = [
    ("s-1v1-arien-brogan-n9", 41),
    ("s-1v1-arien-brogan-n9-w2", 41),
];

/// The server's `ismcts`, built by Python's factory (`agent_for_spec`) and played by a single agent
/// for all the heroes (`gravar_agente_busca.py`), with 1 search per decision and with 2 workers
/// (`RootParallelStrategy`): the `SearchBot` with the same seed plays the same game, move by move. It covers the root's prior with `exact_cards`, the environment rule of thumb, the
/// upgrade without search, the lock, the two-card hero and horizon 0.
#[test]
fn the_server_search_agent_plays_the_python_games_move_by_move() {
    let heroes = heroes();
    let recorded = lines("agente-busca.jsonl.gz");
    assert_eq!(recorded[0]["type"], "header");
    assert!(recorded.len() > 1, "no recorded games");
    for rec in &recorded[1..] {
        let name = rec["name"].as_str().expect("name");
        let (game, mut st, _) = start(&heroes, rec);
        let mut bot = bot_for(
            &game,
            rec["agent_seed"].as_u64().expect("agent seed"),
            rec["iterations"].as_u64().expect("simulations") as u32,
            rec["horizon"].as_u64().expect("horizon") as u16,
            rec["workers"].as_u64().expect("workers") as usize,
            None,
        );
        let limits = Limits {
            max_rounds: Some(rec["max_rounds"].as_u64().expect("rounds") as u16),
            ..Limits::default()
        };
        let mut log = MoveLog::default();
        let outcome = play(&game, &mut st, &mut bot, limits, &mut log)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(bot.take_failure(), None, "{name}");
        let mine = moves_json(&game, &st, &log.0);
        let mine = mine.as_array().expect("list");
        // Python puts the upgrade rehearsal's scores as the move's fifth element; Rust's
        // list is the four-element one (the `Move` does not carry them: the `SearchBot` checks them through the rule of thumb).
        let theirs: Vec<Value> = rec["moves"]
            .as_array()
            .expect("moves")
            .iter()
            .map(|m| {
                Value::Array(
                    m.as_array()
                        .expect("move")
                        .iter()
                        .take(4)
                        .cloned()
                        .collect(),
                )
            })
            .collect();
        if let Some(&(_, cut)) = THE_RUST_AGENT_LEAVES_PYTHONS_AT
            .iter()
            .find(|(game, _)| *game == name)
        {
            assert!(mine.len() >= cut && theirs.len() >= cut, "{name}");
            if let Some(diff) = first_difference(&mine[..cut], &theirs[..cut]) {
                panic!("{name}: {diff}");
            }
            println!(
                "{name}: {cut} equal moves, then the Rust's agent goes its own way ({} worker(s))",
                rec["workers"]
            );
            continue;
        }
        if let Some(diff) = first_difference(mine, &theirs) {
            panic!("{name}: {diff}");
        }
        assert_eq!(
            mine.len() as u64,
            rec["decisions"].as_u64().expect("n"),
            "{name}"
        );
        assert_eq!(
            u64::from(outcome.rounds),
            rec["rounds"].as_u64().expect("r"),
            "{name}"
        );
        println!(
            "{name}: {} equal moves ({} worker(s))",
            mine.len(),
            rec["workers"]
        );
    }
}
