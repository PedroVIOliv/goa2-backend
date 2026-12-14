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
use goa2_bot::search::{
    BotError, FullRoot, FullSearch, Leaf, LeafAt, Material, SearchBot, SearchBotConfig,
    SearchConfig, SearchError,
};
use goa2_bot::{Agent, Answer, Ask, Config, Limits, MoveLog, Plan, Reason, Style, Thumb, play};
use serde_json::Value;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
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
    // The Python games were played with the rule of thumb as it was: the legacy style.
    let thumb =
        |config: Config| Thumb::for_team(game, &magnitude, config).with_style(Style::legacy());
    SearchBot::new(
        game,
        cfg,
        thumb(base),
        Some(thumb(Config {
            exact_cards: true,
            ..base
        })),
        thumb(Config {
            try_upgrades: true,
            ..base
        }),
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

/// A bot that notes, after each decision, the root its full search left (`None`: it did not run one).
struct Watched {
    bot: SearchBot<Material>,
    roots: Vec<Option<FullRoot>>,
}

impl Agent for Watched {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let plan = self.bot.plan(game, st, hero);
        self.roots.push(self.bot.take_full_root());
        plan
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let answer = self.bot.answer(game, st, ask);
        self.roots.push(self.bot.take_full_root());
        answer
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// Plays 3 rounds with a bot whose full search is `share` of the decisions, 16 simulations without the
/// lock (`None`: no full search): the roots it left, and the counts.
fn full_rounds(share: Option<f64>) -> (Vec<Option<FullRoot>>, (u64, u64)) {
    let (game, mut st) = table(970_031);
    let mut bot = bot(&game, 6, 1, None);
    if let Some(share) = share {
        let search = SearchConfig::classic(16, 2).without_lock();
        bot.set_full_search(FullSearch { share, search })
            .expect("the full search turns on");
    }
    let mut watched = Watched {
        bot,
        roots: Vec::new(),
    };
    let limits = Limits {
        max_rounds: Some(3),
        ..Limits::default()
    };
    let mut log = MoveLog::default();
    play(&game, &mut st, &mut watched, limits, &mut log).expect("plays");
    assert_eq!(
        watched.bot.take_failure(),
        None,
        "the bot failed in a decision"
    );
    (watched.roots, watched.bot.full_counts())
}

#[test]
fn the_full_search_runs_on_a_share_of_the_decisions_and_leaves_its_root() {
    let (roots, (decisions, full)) = full_rounds(Some(0.25));
    assert!(decisions > 20, "few decisions: {decisions}");
    let left = roots.iter().flatten().count() as u64;
    assert_eq!(left, full, "one root for each full decision");
    assert!(full > 0 && full < decisions, "{full} of {decisions}");
    for root in roots.iter().flatten() {
        let visits: u32 = root.iter().map(|&(_, n)| n).sum();
        assert!((1..=16).contains(&visits), "{visits} visits");
        assert!(root.len() >= 2, "a root with one move does not search");
    }
    // The draw is the seed's and the index's: the same game draws the same decisions.
    assert_eq!(full_rounds(Some(0.25)), (roots, (decisions, full)));
}

#[test]
fn a_share_of_one_searches_every_decision_in_full_and_none_leaves_the_bot_as_it_was() {
    let (roots, (decisions, full)) = full_rounds(Some(1.0));
    assert!(decisions > 20, "few decisions: {decisions}");
    assert_eq!(full, decisions);
    assert_eq!(roots.iter().flatten().count() as u64, decisions);
    let (roots, counts) = full_rounds(None);
    assert_eq!(counts, (0, 0));
    assert!(roots.iter().all(Option::is_none));
}

#[test]
fn the_full_search_refuses_a_bad_share_a_bad_search_and_the_parallel_bot() {
    let (game, _) = table(970_031);
    let full = |share: f64, iterations: u32| FullSearch {
        share,
        search: SearchConfig::classic(iterations, 2).without_lock(),
    };
    let mut one = bot(&game, 6, 1, None);
    for share in [0.0, -0.5, 1.5, f64::NAN] {
        assert!(one.set_full_search(full(share, 16)).is_err(), "{share}");
    }
    assert!(one.set_full_search(full(0.5, 0)).is_err());
    assert!(one.set_full_search(full(0.5, 16)).is_ok());
    let mut two = bot(&game, 6, 2, None);
    assert!(two.set_full_search(full(0.5, 16)).is_err());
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

/// The effort counts the simulations a decision completed against the budget it had: all of it with
/// no deadline (a root with a single move is not a search), and a cut when the deadline came first.
#[test]
fn the_effort_counts_simulations_and_the_searches_a_deadline_cut() {
    for workers in [1, 2] {
        let (game, mut st) = table(970_031);
        let mut whole = bot(&game, 6, workers, None);
        let limits = Limits {
            max_rounds: Some(2),
            ..Limits::default()
        };
        play(&game, &mut st, &mut whole, limits, &mut ()).expect("plays");
        let e = whole.effort();
        assert!(e.decisions > 10, "{workers} worker(s): {e:?}");
        assert_eq!(e.simulations, 6 * workers as u64 * e.decisions, "{e:?}");
        assert_eq!(e.cut, 0, "{e:?}");

        let (game, mut st) = table(970_033);
        st.events.numbers = true;
        let mut short = bot(&game, 4000, workers, Some(Duration::from_millis(100)));
        short.decide_plan(&game, &st, 0).expect("decides");
        let e = short.effort();
        assert_eq!((e.decisions, e.cut), (1, 1), "{workers} worker(s): {e:?}");
        assert!((1..4000 * workers as u64).contains(&e.simulations), "{e:?}");
    }
}

/// `without_lock` takes the lock off and leaves the rest of the configuration as it was.
#[test]
fn without_the_lock_the_bot_keeps_the_rest_of_its_search() {
    let (game, _) = table(970_031);
    let mut bot = bot(&game, 6, 2, None);
    assert_eq!(bot.search_config(), &SearchConfig::classic(6, 2));
    assert!(bot.search_config().evidence_z.is_some());
    bot.without_lock();
    assert_eq!(
        bot.search_config(),
        &SearchConfig::classic(6, 2).without_lock()
    );
    assert_eq!(bot.search_config().evidence_z, None);
    assert_eq!(bot.workers(), 2);
}

/// A leaf that scores 0 and keeps the styles each simulation handed it.
struct Spy(Arc<Mutex<Vec<Option<Vec<Style>>>>>);

impl Leaf for Spy {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        self.0
            .lock()
            .expect("the spy's list")
            .push(at.styles.map(<[Style]>::to_vec));
        Ok(0.0)
    }
}

/// The searching team's own heroes keep its style in every simulation, and each simulation gives
/// the enemy hero a style from the pool (`Thumb::imagining`); without the pool the leaf is handed
/// no styles at all.
#[test]
fn a_search_that_imagines_its_enemies_hands_the_leaf_their_styles() {
    let pool: Arc<[Style]> = Arc::from(vec![Style::brawler(), Style::pusher()]);
    let (own, spy) = (Style::farmer(), Arc::new(Mutex::new(Vec::new())));
    let mut searched = Vec::new();
    for imagining in [false, true] {
        let (game, mut st) = table(970_034);
        st.events.numbers = true;
        let magnitude = 5_u64.to_be_bytes();
        let base = Config {
            try_upgrades: false,
            ..Config::production()
        };
        let mut policy = Thumb::for_team(&game, &magnitude, base).with_style(own);
        if imagining {
            policy = policy.imagining(Arc::clone(&pool));
        }
        let cfg = SearchBotConfig {
            search: SearchConfig::classic(32, 2),
            seed: magnitude.to_vec(),
            workers: 1,
            timeout: None,
        };
        let decision = Thumb::for_team(&game, &magnitude, base);
        let mut bot = SearchBot::single(cfg, policy, None, decision, Spy(Arc::clone(&spy)));
        bot.decide_plan(&game, &st, 0).expect("decides");
        searched.push(std::mem::take(&mut *spy.lock().expect("the spy's list")));
    }
    let [plain, imagined] = &searched[..] else {
        unreachable!("two searches")
    };
    assert!(!plain.is_empty() && plain.iter().all(Option::is_none));
    assert!(imagined.len() >= 16, "{} leaves", imagined.len());
    let mut seen = [false; 2];
    for styles in imagined {
        let [mine, theirs] = styles.as_deref().expect("styles") else {
            panic!("two heroes at the table");
        };
        assert_eq!(*mine, own, "hero 0 is the team's");
        seen[pool
            .iter()
            .position(|p| p == theirs)
            .expect("from the pool")] = true;
    }
    assert_eq!(
        seen, [true; 2],
        "32 simulations never drew one of the styles"
    );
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
