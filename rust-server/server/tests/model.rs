//! A rede do servidor (B11b): `GOA2_HYBRID_VALUE_MODEL`. A cadeia de conferência do digest, o
//! servidor que se recusa a subir sem o modelo, o escopo, o teto de entrada, a decisão do servidor
//! igual à do `SearchBot` do crate com a folha hybrid chamada direto (a igualdade do crate com o
//! Python já está provada, B9 e B11a) e partidas inteiras só de bots hybrid.
//!
//! O artefato é o `tests/fixtures/rede` (manifesto, esquemas e o `.goa2net` do h3-b de produção)
//! montado numa pasta temporária no lugar em que o servidor o espera: a pasta do artefato e, ao
//! lado dela, o arquivo convertido.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game};
use goa2::domain::wire::Events;
use goa2_bot::net::Net;
use goa2_bot::search::{HybridLeaf, NetValue, SearchBot, SearchBotConfig, SearchConfig};
use goa2_bot::tensor::decision::Translator;
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::{Config as ThumbConfig, Limits, MoveLog, Reason, Thumb, play};
use goa2_server::bot_spec::{BotKind, Search};
use goa2_server::brain::{BotEnv, Brain, Failure, Mind};
use goa2_server::config::Config;
use goa2_server::model::{HybridModel, weights_file};
use goa2_server::registry::Registry;
#[path = "support/net.rs"]
mod net;
use net::{Ws, http, json_of, start, ws_path};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// O digest do modelo h3-b de produção (o do manifesto da fixture).
const DIGEST: &str = "e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37";
const SEED: u64 = 5;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/rede")
}

/// Uma pasta só deste teste, apagada no fim pelo nome exato.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "goa2-b11b-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("pasta temporária");
        Dir(dir)
    }

    /// A pasta do artefato (`<dir>/h3-b-model`) com o manifesto e os esquemas, e o `.goa2net` ao lado.
    fn artifact(&self) -> PathBuf {
        let model = self.0.join("h3-b-model");
        fs::create_dir_all(&model).expect("pasta do artefato");
        for name in [
            "manifest.json",
            "decision_schema.json",
            "stable_value_schema.json",
        ] {
            fs::copy(fixtures().join(name), model.join(name)).expect("cópia da fixture");
        }
        fs::copy(fixtures().join("h3-b.goa2net"), weights_file(&model)).expect("pesos convertidos");
        model
    }

    fn spec(&self) -> String {
        format!("{}:{DIGEST}", self.0.join("h3-b-model").display())
    }

    fn config(&self) -> Config {
        Config {
            hybrid_model: Some(self.spec()),
            bot_pace: Duration::ZERO,
            create_limit_per_hour: 1000,
            ..Config::default()
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Reescreve o manifesto da pasta com `edit`.
fn edit_manifest(model: &Path, edit: impl FnOnce(&mut Value)) {
    let path = model.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    edit(&mut manifest);
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
}

fn load(dir: &Dir) -> Result<HybridModel, String> {
    HybridModel::load(&dir.spec(), None)
}

fn failure(result: Result<HybridModel, String>) -> String {
    match result {
        Ok(_) => panic!("o modelo carregou, mas devia falhar"),
        Err(why) => why,
    }
}

// ---- A cadeia de conferência --------------------------------------------------------------------

#[test]
fn the_converted_net_loads_with_the_original_digest() {
    let dir = Dir::new("load");
    dir.artifact();
    let model = load(&dir).expect("o modelo de produção carrega");
    assert_eq!(model.digest(), DIGEST);
    // Os pesos são um só: o pool já tem a `NetValue` de prova do carregamento.
    assert_eq!(model.pool().made(), 1);
}

#[test]
fn a_wrong_digest_is_refused() {
    let dir = Dir::new("digest");
    dir.artifact();
    let spec = format!("{}:{}", dir.0.join("h3-b-model").display(), "0".repeat(64));
    let why = failure(HybridModel::load(&spec, None));
    assert!(why.contains("digest mismatch"), "{why}");
    // Sem `:`, o digest é o texto todo e o caminho fica vazio.
    let why = failure(HybridModel::load("sem-dois-pontos", None));
    assert!(why.contains("path:digest"), "{why}");
}

#[test]
fn a_missing_artifact_or_converted_file_is_refused() {
    let dir = Dir::new("missing");
    let why = failure(load(&dir));
    assert!(why.contains("manifest.json"), "{why}");
    let model = dir.artifact();
    fs::remove_file(weights_file(&model)).unwrap();
    let why = failure(load(&dir));
    assert!(why.contains("h3-b-model.goa2net"), "{why}");
    assert!(why.contains("exportar_rede.py"), "{why}");
}

#[test]
fn tampered_files_are_refused() {
    // Um esquema alterado não bate com o sha256 do manifesto.
    let dir = Dir::new("schema");
    let model = dir.artifact();
    let mut text = fs::read(model.join("decision_schema.json")).unwrap();
    text.push(b' ');
    fs::write(model.join("decision_schema.json"), text).unwrap();
    let why = failure(load(&dir));
    assert!(why.contains("integrity hash or length mismatch"), "{why}");

    // O `weights.pt` da pasta (o do Python), se existe, também tem de ser o do manifesto.
    let dir = Dir::new("weights");
    let model = dir.artifact();
    fs::write(model.join("weights.pt"), b"nao sou o modelo").unwrap();
    let why = failure(load(&dir));
    assert!(why.contains("weights.pt"), "{why}");

    // O arquivo convertido de outro modelo (o manifesto diz outro `weights.pt`).
    let dir = Dir::new("other-net");
    let model = dir.artifact();
    edit_manifest(&model, |m| {
        m["files"]["weights.pt"]["sha256"] = json!("0".repeat(64));
    });
    let why = failure(load(&dir));
    assert!(why.contains("was not exported from the artifact"), "{why}");

    // Um artefato de outro tipo.
    let dir = Dir::new("kind");
    let model = dir.artifact();
    edit_manifest(&model, |m| m["artifact_kind"] = json!("OTHER"));
    let why = failure(load(&dir));
    assert!(why.contains("GEN1_POLICY_STABLE_VALUE"), "{why}");
}

#[test]
fn the_server_refuses_to_start_without_a_good_model() {
    let dir = Dir::new("start");
    // O artefato que não existe: o registro não nasce, e o motivo diz o que está errado.
    let why = Registry::new(dir.config())
        .err()
        .expect("sem artefato não sobe");
    assert!(why.contains("GOA2_HYBRID_VALUE_MODEL"), "{why}");
    assert!(why.contains("manifest.json"), "{why}");
    // O digest errado.
    dir.artifact();
    let wrong = Config {
        hybrid_model: Some(format!(
            "{}:{}",
            dir.0.join("h3-b-model").display(),
            "f".repeat(64)
        )),
        ..dir.config()
    };
    let why = Registry::new(wrong).err().expect("digest errado não sobe");
    assert!(why.contains("digest mismatch"), "{why}");
    // Com o modelo certo, e sem a variável, sobe.
    assert!(Registry::new(dir.config()).is_ok());
    assert!(Registry::new(Config::default()).is_ok());
}

// ---- O escopo -----------------------------------------------------------------------------------

fn table(kind: GameType) -> (Game, State) {
    let heroes = heroes().expect("dados embutidos");
    let board = Board::builtin("forgotten_island").expect("mapa embutido");
    let (game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], kind, 7).expect("partida");
    st.events = Events::numbers_only();
    (game, st)
}

#[test]
fn the_scope_is_the_pythons() {
    let dir = Dir::new("scope");
    let model = dir.artifact();
    let loaded = load(&dir).unwrap();
    let (long, _) = table(GameType::Long);
    assert_eq!(loaded.scope(&long), Ok(()));
    let (quick, _) = table(GameType::Quick);
    let why = loaded.scope(&quick).unwrap_err();
    assert!(why.contains("game type"), "{why}");

    // Um herói fora do manifesto.
    edit_manifest(&model, |m| m["supported_heroes"] = json!(["Arien"]));
    let narrow = load(&dir).unwrap();
    let why = narrow.scope(&long).unwrap_err();
    assert!(
        why.contains("unsupported required hero scope (Brogan)"),
        "{why}"
    );
}

// ---- O `ismcts` do servidor contra o `SearchBot` do crate ----------------------------------------

fn search_settings(iterations: u32) -> Search {
    Search {
        iterations,
        horizon: 2,
        timeout_seconds: 60.0,
        ..Search::default()
    }
}

fn model_env(dir: &Dir, workers: usize, ceiling: Option<(usize, usize)>) -> BotEnv {
    dir.artifact();
    let model = HybridModel::load(&dir.spec(), ceiling).expect("o modelo carrega");
    BotEnv {
        workers,
        hybrid: Some(Arc::new(model)),
    }
}

/// A partida do servidor: o agente de busca que `Brain::build_in` monta, jogando `rounds` rodadas.
fn server_moves(kind: GameType, env: &BotEnv, iterations: u32, rounds: u16) -> (String, Reason) {
    let (game, mut st) = table(kind);
    let brain = Brain::build_in(
        &game,
        BotKind::Ismcts,
        &search_settings(iterations),
        SEED,
        env,
    )
    .expect("busca");
    let Brain::Search(mut bot) = brain else {
        panic!("o ismcts é uma busca");
    };
    let mut log = MoveLog::default();
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    let outcome = play(&game, &mut st, &mut *bot, limits, &mut log).expect("joga");
    assert_eq!(bot.take_failure(), None, "o bot falhou numa decisão");
    (format!("{:?}", log.0), outcome.reason)
}

/// O mesmo agente montado direto pelas peças do crate (sem pool, sem `ServerLeaf`): uma `NetValue`
/// por folha, como o gerador de partidas faz.
fn crate_moves(
    workers: usize,
    ceiling: Option<(usize, usize)>,
    iterations: u32,
    rounds: u16,
) -> String {
    let (game, mut st) = table(GameType::Long);
    let magnitude = SEED.to_be_bytes();
    let base = ThumbConfig {
        try_upgrades: false,
        ..ThumbConfig::production()
    };
    let weights = Arc::new(Net::load(&fixtures().join("h3-b.goa2net")).expect("rede"));
    let schemas = Schemas::load(&fixtures()).expect("esquemas");
    let value = || {
        let net = NetValue::new(
            Arc::clone(&weights),
            Translator::new(&schemas).expect("tradutor"),
        )
        .expect("a rede combina com os esquemas");
        match ceiling {
            Some((records, edges)) => net.with_ceiling(records, edges),
            None => net,
        }
    };
    let leaf = |worker: bool| {
        let leaf = HybridLeaf::new(Thumb::for_team(&game, &magnitude, base), value());
        if worker {
            leaf.restarting_from(&magnitude)
        } else {
            leaf
        }
    };
    let cfg = SearchBotConfig {
        search: SearchConfig::classic(iterations, 2),
        seed: magnitude.to_vec(),
        workers,
        timeout: Some(Duration::from_secs(60)),
    };
    let mut bot = SearchBot::build(
        &game,
        cfg,
        Thumb::for_team(&game, &magnitude, base),
        Some(Thumb::for_team(
            &game,
            &magnitude,
            ThumbConfig {
                exact_cards: true,
                ..base
            },
        )),
        Thumb::for_team(
            &game,
            &magnitude,
            ThumbConfig {
                try_upgrades: true,
                ..base
            },
        ),
        leaf(false),
        || leaf(true),
    );
    let mut log = MoveLog::default();
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    play(&game, &mut st, &mut bot, limits, &mut log).expect("joga");
    assert_eq!(bot.take_failure(), None, "o bot falhou numa decisão");
    format!("{:?}", log.0)
}

fn same_as_the_crate(workers: usize) {
    let dir = Dir::new("same");
    let ceiling = Some((2048, 12_288));
    let env = model_env(&dir, workers, ceiling);
    let (server, reason) = server_moves(GameType::Long, &env, 6, 2);
    assert_eq!(reason, Reason::MaxRounds);
    let direct = crate_moves(workers, ceiling, 6, 2);
    assert!(server.len() > 200, "poucas decisões: {server}");
    assert_eq!(server, direct, "{workers} trabalhador(es)");
    // Com o modelo o agente joga outra partida que sem ele (a folha de material): a rede conta.
    let (material, _) = server_moves(GameType::Long, &BotEnv::with_workers(workers), 6, 2);
    assert_ne!(
        server, material,
        "a rede não mudou nenhuma jogada em 2 rodadas"
    );
}

#[test]
fn the_server_decides_like_the_crate_with_one_worker() {
    same_as_the_crate(1);
}

#[test]
fn the_server_decides_like_the_crate_with_two_workers() {
    same_as_the_crate(2);
}

#[test]
fn the_server_decides_like_the_crate_with_four_workers() {
    same_as_the_crate(4);
}

/// Oito trabalhadores: no Mac e no PC com todas as cpus (`--ignored`).
/// A régua do pool, à mão (`--ignored --nocapture`): a mesma partida (as mesmas jogadas, conferido)
/// com o agente do servidor (a folha empresta a `NetValue` de um pool) e com o montado direto (uma
/// `NetValue` por folha), alternados, e a mediana do tempo de cada um.
#[test]
#[ignore = "régua: roda à mão (docs/construcao.md)"]
fn the_pool_costs_the_same_as_a_direct_net() {
    let dir = Dir::new("ruler");
    let ceiling = Some((2048, 12_288));
    let env = model_env(&dir, 1, ceiling);
    let (mut pooled, mut direct) = (Vec::new(), Vec::new());
    for _ in 0..7 {
        let start = Instant::now();
        let (server, _) = server_moves(GameType::Long, &env, 60, 3);
        pooled.push(start.elapsed().as_secs_f64());
        let start = Instant::now();
        let crate_side = crate_moves(1, ceiling, 60, 3);
        direct.push(start.elapsed().as_secs_f64());
        assert_eq!(server, crate_side);
    }
    let median = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let (pooled, direct) = (median(&mut pooled), median(&mut direct));
    println!(
        "pool {pooled:.3} s, direta {direct:.3} s, razão {:.3}",
        pooled / direct
    );
}

#[test]
#[ignore = "oito threads de busca: roda no Mac (docs/construcao.md)"]
fn the_server_decides_like_the_crate_with_eight_workers() {
    same_as_the_crate(8);
}

#[test]
fn outside_the_scope_the_search_plays_with_the_material_leaf() {
    let dir = Dir::new("quick");
    let env = model_env(&dir, 1, None);
    let with_net = server_moves(GameType::Quick, &env, 6, 2);
    let without = server_moves(GameType::Quick, &BotEnv::with_workers(1), 6, 2);
    assert_eq!(with_net, without);
}

#[test]
fn a_position_over_the_ceiling_is_an_error_for_the_fallback() {
    let dir = Dir::new("ceiling");
    // Um teto de 1 registro: nenhuma posição cabe, e cada folha falha com o motivo do teto.
    let env = model_env(&dir, 1, Some((1, 1)));
    let (game, st) = table(GameType::Long);
    let Brain::Search(mut bot) =
        Brain::build_in(&game, BotKind::Ismcts, &search_settings(6), SEED, &env).expect("busca")
    else {
        panic!("o ismcts é uma busca");
    };
    // Quem planeja primeiro é o Brogan (posição 1).
    let why = bot
        .plan(&game, &st, 1)
        .expect_err("acima do teto a busca falha");
    let Failure::Error(text) = why else {
        panic!("{why:?}")
    };
    assert!(text.contains("leaf ceiling"), "{text}");
}

// ---- Partidas inteiras, pelo servidor -----------------------------------------------------------

fn long_bots_body(search: &Value) -> String {
    json!({
        "map_name": "forgotten_island",
        "red_heroes": ["Arien"],
        "blue_heroes": ["Brogan"],
        "game_type": "LONG",
        "bots": {"hero_arien": {"kind": "ismcts", "search": search},
                 "hero_brogan": {"kind": "ismcts", "search": search}},
    })
    .to_string()
}

/// Lê o espectador até `GAME_OVER` (ou o tempo estourar): quantas atualizações vieram.
fn watch_to_the_end(spectator: &mut Ws, within: Duration) -> usize {
    let deadline = Instant::now() + within;
    let mut updates = 0;
    while Instant::now() < deadline {
        let Some(next) = spectator.try_next() else {
            continue;
        };
        let message = next.expect("o servidor não fecha o espectador");
        if message["type"] == "STATE_UPDATE" {
            updates += 1;
            if message["view"]["phase"] == "GAME_OVER" {
                return updates;
            }
        }
    }
    panic!("a partida só de bots hybrid não acabou em {within:?} ({updates} atualizações)");
}

/// `games` partidas LONG só de bots `ismcts` com a rede, ao mesmo tempo, cada uma até o fim.
async fn hybrid_games_reach_the_end(
    games: usize,
    searches: usize,
    workers: usize,
    iterations: u32,
) {
    let dir = Dir::new("games");
    dir.artifact();
    let addr = start(Config {
        bot_searches: searches,
        search_workers: workers,
        ..dir.config()
    })
    .await;
    let timeout = knob("GOA2_B11B_TIMEOUT", 15);
    let search = json!({"iterations": iterations, "decision_timeout_seconds": timeout});
    let watchers: Vec<_> = (0..games)
        .map(|_| {
            let (status, text) = http(addr, "POST", "/games", Some(&long_bots_body(&search)), None);
            assert_eq!(status, 201, "{text}");
            let created = json_of(&text);
            let path = ws_path(
                created["game_id"].as_str().unwrap(),
                created["spectator_token"].as_str().unwrap(),
            );
            std::thread::spawn(move || {
                let mut spectator = Ws::connect(addr, &path);
                watch_to_the_end(&mut spectator, Duration::from_secs(3000))
            })
        })
        .collect();
    for watcher in watchers {
        assert!(watcher.join().expect("o espectador") > 10);
    }
}

/// Um número de uma variável de ambiente, ou o padrão.
fn knob(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// A partida inteira de bots com a rede, à mão (`--ignored`): `GOA2_B11B_GAMES` partidas ao mesmo
/// tempo (padrão 1), `GOA2_B11B_WORKERS` trabalhadores (padrão 2), `GOA2_B11B_SEARCHES` buscas
/// simultâneas (padrão 2), `GOA2_B11B_ITERATIONS` simulações (padrão 9) e `GOA2_B11B_TIMEOUT` o prazo
/// de cada decisão em segundos (padrão 15, o máximo que o `POST /games` aceita). Com `GOA2_B11B_LOG=1` o
/// servidor loga cada decisão (`search_wall=`) no `stderr`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "uma partida inteira com a rede: minutos (docs/construcao.md)"]
async fn hybrid_games_of_bots_reach_the_end() {
    if knob("GOA2_B11B_LOG", 0) == 1 {
        goa2_server::logging::set_level(goa2_server::logging::Level::Debug);
    }
    hybrid_games_reach_the_end(
        knob("GOA2_B11B_GAMES", 1),
        knob("GOA2_B11B_SEARCHES", 2),
        knob("GOA2_B11B_WORKERS", 2),
        knob("GOA2_B11B_ITERATIONS", 9) as u32,
    )
    .await;
}
