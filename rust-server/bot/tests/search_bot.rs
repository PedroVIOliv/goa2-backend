//! B11a: o `SearchBot` (o `ISMCTSAgent` com a `ISMCTSStrategy` e, com vários trabalhadores, a
//! `RootParallelStrategy`) joga partidas inteiras, é reprodutível, respeita o prazo e o pedido de
//! parar, e não cresce com o número de decisões.
//!
//! A conferência decisão a decisão com o Python é da sonda do servidor
//! (`tools/servidor/gravar_bots.py`): ela precisa do `ismcts` no servidor dos dois lados. Aqui se
//! prova o que não depende dele.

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

/// As três regras de bolso do `ismcts` do servidor (`bot_factory.agent_for_spec`): o ambiente com
/// as dicas ao vivo, o prior da raiz com `exact_cards` e o que se decide sem busca (o upgrade) com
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

/// Joga `rounds` rodadas com o bot por todos os heróis e devolve a lista de lances.
fn rounds(rounds: u16, iterations: u32, workers: usize) -> (Vec<Value>, usize) {
    let (game, mut st) = table(970_031);
    let mut bot = bot(&game, iterations, workers, None);
    let mut log = MoveLog::default();
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    let outcome = play(&game, &mut st, &mut bot, limits, &mut log).expect("joga");
    assert_eq!(outcome.reason, Reason::MaxRounds);
    assert_eq!(bot.take_failure(), None, "o bot falhou numa decisão");
    let moves = moves_json(&game, &st, &log.0);
    (moves.as_array().expect("lista").clone(), bot.bytes())
}

#[test]
fn one_worker_plays_and_repeats_itself() {
    let (a, _) = rounds(2, 6, 1);
    let (b, _) = rounds(2, 6, 1);
    assert!(a.len() > 10, "poucas decisões: {}", a.len());
    assert_eq!(a, b);
}

#[test]
fn two_workers_play_and_repeat_themselves() {
    // Os trabalhadores buscam em threads, mas a soma é na ordem deles: a partida sai igual.
    let (a, _) = rounds(2, 6, 2);
    let (b, _) = rounds(2, 6, 2);
    assert!(a.len() > 10, "poucas decisões: {}", a.len());
    assert_eq!(a, b);
}

#[test]
fn the_memory_does_not_grow_with_the_decisions() {
    let (_, short) = rounds(1, 8, 2);
    let (_, long) = rounds(3, 8, 2);
    assert!(long < 8 << 20, "{long} bytes");
    // Três rodadas veem posições maiores que uma, mas o teto da árvore é o mesmo.
    assert!(long <= short * 2, "{short} bytes em 1 rodada, {long} em 3");
}

fn plan_error(workers: usize, timeout: Option<Duration>, cancel: bool) -> BotError {
    let (game, mut st) = table(970_032);
    st.events.numbers = true;
    let mut bot = bot(&game, 64, workers, timeout);
    let flag = Arc::new(AtomicBool::new(cancel));
    bot.set_cancel(Some(flag));
    bot.decide_plan(&game, &st, 0).expect_err("não decide")
}

#[test]
fn a_deadline_with_no_simulation_done_is_an_error() {
    let past = Some(Duration::from_nanos(1));
    assert_eq!(
        plan_error(1, past, false),
        BotError::Search(SearchError::Deadline)
    );
    // Com trabalhadores, cada um desiste ao ver o prazo passado e o erro junta os motivos.
    assert!(matches!(plan_error(2, past, false), BotError::Workers(_)));
}

#[test]
fn a_cancelled_search_stops_with_cancelled() {
    for workers in [1, 2] {
        assert_eq!(
            plan_error(workers, None, true),
            BotError::Search(SearchError::Cancelled),
            "{workers} trabalhador(es)"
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
        let plan = bot.decide_plan(&game, &st, 0).expect("decide no prazo");
        assert!(matches!(plan, Plan::Commit(_)), "{plan:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{workers} trabalhador(es): {:?}",
            started.elapsed()
        );
    }
}

/// O `ismcts` do servidor, montado pela fábrica do Python (`agent_for_spec`) e jogado por um agente
/// só em todos os heróis (`gravar_agente_busca.py`), com 1 busca por decisão e com 2 trabalhadores
/// (`RootParallelStrategy`): o `SearchBot` da mesma semente joga a mesma partida, lance a lance. Cobre o prior da raiz com `exact_cards`, a regra de bolso de ambiente, o
/// upgrade sem busca, a trava, o herói de duas cartas e o horizonte 0.
#[test]
fn the_server_search_agent_plays_the_python_games_move_by_move() {
    let heroes = heroes();
    let recorded = lines("agente-busca.jsonl.gz");
    assert_eq!(recorded[0]["type"], "header");
    assert!(recorded.len() > 1, "sem partidas gravadas");
    for rec in &recorded[1..] {
        let name = rec["name"].as_str().expect("nome");
        let (game, mut st, _) = start(&heroes, rec);
        let mut bot = bot_for(
            &game,
            rec["agent_seed"].as_u64().expect("semente do agente"),
            rec["iterations"].as_u64().expect("simulações") as u32,
            rec["horizon"].as_u64().expect("horizonte") as u16,
            rec["workers"].as_u64().expect("trabalhadores") as usize,
            None,
        );
        let limits = Limits {
            max_rounds: Some(rec["max_rounds"].as_u64().expect("rodadas") as u16),
            ..Limits::default()
        };
        let mut log = MoveLog::default();
        let outcome = play(&game, &mut st, &mut bot, limits, &mut log)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(bot.take_failure(), None, "{name}");
        let mine = moves_json(&game, &st, &log.0);
        let mine = mine.as_array().expect("lista");
        // O Python põe as notas do ensaio do upgrade como quinto elemento do lance; a lista do
        // Rust é a de quatro (o `Move` não as leva: o `SearchBot` as confere pela regra de bolso).
        let theirs: Vec<Value> = rec["moves"]
            .as_array()
            .expect("lances")
            .iter()
            .map(|m| {
                Value::Array(
                    m.as_array()
                        .expect("lance")
                        .iter()
                        .take(4)
                        .cloned()
                        .collect(),
                )
            })
            .collect();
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
            "{name}: {} lances iguais ({} trabalhador(es))",
            mine.len(),
            rec["workers"]
        );
    }
}
