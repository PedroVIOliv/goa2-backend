//! `portao`: o portão do gerador (B10), o agente de produção contra a regra de bolso pura.
//!
//! 30 pares de semente (`--first-seed`, 50000 no `d2_vs_heuristic.py`), cada um jogado duas vezes
//! com os mesmos heróis e os lados trocados: 60 partidas 3 contra 3. O gerador passa se o agente
//! ganha 30 ou mais. Opções: `portao --help`. Com `--compare ARQUIVO.json` confere partida a
//! partida o resultado do Python (`gate-hybrid-h3b.json`, mesmas sementes).

use goa2::domain::state::GameType;
use goa2_bot::generate::arena::{ArenaGame, Opponent, Pairing, Variant, play_pairing};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use goa2_bot::generate::{GenerateError, Shared};
use goa2_bot::net::Net;
use goa2_bot::tensor::schema::Schemas;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const HELP: &str = "\
portao --model ARQUIVO.goa2net [opções]

  --model ARQUIVO       a rede (goa2-net-v1)
  --schemas PASTA       os esquemas (padrão: a pasta da rede)
  --pairs N             pares de semente (30)
  --first-seed N        a primeira semente (50000)
  --iterations N        simulações por decisão (9)
  --format NvN          o tamanho do time, 3v3 por padrão
  --threads N           partidas ao mesmo tempo (1)
  --max-rounds N        teto de rodadas (40)
  --variant NOME        production (a busca do gerador, padrão) ou script (a do d2_vs_heuristic.py)
  --opponent NAME       thumb (the plain rule of thumb, default) or classic (the classic material search with the same simulations: the pairwise strength ruler)
  --pool A,B,...        os heróis sorteáveis (os 32 oficiais)
  --compare ARQUIVO     o JSON do Python para conferir partida a partida
";

struct Args {
    model: Option<PathBuf>,
    schemas: Option<PathBuf>,
    pairs: u64,
    first_seed: u64,
    iterations: u32,
    size: usize,
    threads: usize,
    max_rounds: u16,
    variant: Variant,
    opponent: Opponent,
    pool: String,
    compare: Option<PathBuf>,
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, GenerateError> {
    value
        .parse()
        .map_err(|_| GenerateError::Option(format!("{flag}: {value:?} não é um número válido")))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, GenerateError> {
    let mut a = Args {
        model: None,
        schemas: None,
        pairs: 30,
        first_seed: 50_000,
        iterations: 9,
        size: 3,
        threads: 1,
        max_rounds: 40,
        variant: Variant::Production,
        opponent: Opponent::Thumb,
        pool: PRODUCTION_POOL.into(),
        compare: None,
    };
    let mut args = args;
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(None);
        }
        let value = args
            .next()
            .ok_or_else(|| GenerateError::Option(format!("{arg} pede um valor")))?;
        match arg.as_str() {
            "--model" => a.model = Some(value.into()),
            "--schemas" => a.schemas = Some(value.into()),
            "--pairs" => a.pairs = number(&arg, &value)?,
            "--first-seed" => a.first_seed = number(&arg, &value)?,
            "--iterations" => a.iterations = number(&arg, &value)?,
            "--format" => {
                a.size = match value.split_once('v') {
                    Some((l, r)) if l == r => number(&arg, l)?,
                    _ => return Err(GenerateError::Option("--format: use NvN".into())),
                }
            }
            "--threads" => a.threads = number(&arg, &value)?,
            "--max-rounds" => a.max_rounds = number(&arg, &value)?,
            "--variant" => {
                a.variant = match value.as_str() {
                    "production" => Variant::Production,
                    "script" => Variant::Script,
                    other => {
                        return Err(GenerateError::Option(format!(
                            "--variant: {other:?} (production ou script)"
                        )));
                    }
                }
            }
            "--opponent" => {
                a.opponent = match value.as_str() {
                    "thumb" => Opponent::Thumb,
                    "classic" => Opponent::Classic,
                    other => {
                        return Err(GenerateError::Option(format!(
                            "--opponent: {other:?} (thumb or classic)"
                        )));
                    }
                }
            }
            "--pool" => a.pool = value,
            "--compare" => a.compare = Some(value.into()),
            other => {
                return Err(GenerateError::Option(format!(
                    "opção desconhecida: {other}"
                )));
            }
        }
    }
    Ok(Some(a))
}

/// O JSON do Python: `(semente, agente no vermelho)` para o vencedor e se o modelo ganhou.
fn python_results(path: &Path) -> Result<Vec<(u64, bool, Option<String>)>, GenerateError> {
    let text = std::fs::read_to_string(path)?;
    let v: Value = serde_json::from_str(&text).map_err(|e| GenerateError::Option(e.to_string()))?;
    let list = v
        .as_array()
        .ok_or_else(|| GenerateError::Option("o JSON do Python não é uma lista".into()))?;
    Ok(list
        .iter()
        .filter_map(|r| {
            Some((
                r["seed"].as_u64()?,
                r["model_is_red"].as_bool()?,
                r["winner"].as_str().map(str::to_string),
            ))
        })
        .collect())
}

/// The 95% Wilson interval for `won` out of `total` (as `_wilson` in the Python script).
fn wilson(won: usize, total: usize) -> (f64, f64) {
    if total == 0 {
        return (0.0, 1.0);
    }
    let (n, p, z) = (total as f64, won as f64 / total as f64, 1.96_f64);
    let center = p + z * z / (2.0 * n);
    let margin = z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt();
    (
        (center - margin) / (1.0 + z * z / n),
        (center + margin) / (1.0 + z * z / n),
    )
}

fn real_main() -> Result<(), GenerateError> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let model = a
        .model
        .clone()
        .ok_or_else(|| GenerateError::Option("falta --model".into()))?;
    let net = Net::load(&model)?;
    let schema_dir = a
        .schemas
        .as_deref()
        .or_else(|| model.parent())
        .unwrap_or_else(|| Path::new("."));
    let shared = Shared {
        model_digest: net.source().model_digest.clone(),
        net: Arc::new(net),
        schemas: Schemas::load(schema_dir)?,
        heroes: goa2::data::heroes().map_err(|e| GenerateError::Setup(e.to_string()))?,
        namespace: "portao".into(),
        iterations: a.iterations,
        map: "forgotten_island".into(),
        game_type: GameType::Long,
        max_rounds: a.max_rounds,
        max_steps: 50_000,
        generation_id: "portao".into(),
        source_revision: String::new(),
        dirty_tree_hash: String::new(),
    };
    let pool = parse_pool(&a.pool);
    let jobs: Vec<Pairing> = (0..a.pairs)
        .flat_map(|p| {
            [true, false].map(|agent_red| Pairing {
                seed: a.first_seed + p,
                agent_red,
            })
        })
        .collect();
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Result<ArenaGame, (Pairing, GenerateError)>>> = Mutex::new(Vec::new());
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..a.threads.clamp(1, 64) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&pairing) = jobs.get(at) else { break };
                    let begun = Instant::now();
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        play_pairing(&shared, &pool, a.size, a.variant, a.opponent, pairing)
                    }))
                    .unwrap_or_else(|_| Err(GenerateError::Game("pânico".into())))
                    .map_err(|e| (pairing, e));
                    let mut all = match done.lock() {
                        Ok(all) => all,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    let minutes = begun.elapsed().as_secs_f64() / 60.0;
                    let line = match &result {
                        Ok(g) => format!(
                            "seed {} {}: winner {} agent_won {:?} rounds {} ({minutes:.1} min)",
                            g.pairing.seed,
                            if g.pairing.agent_red { "red " } else { "blue" },
                            g.winner.unwrap_or("-"),
                            g.agent_won,
                            g.rounds
                        ),
                        Err((p, e)) => format!("seed {} FAILED {e}", p.seed),
                    };
                    all.push(result);
                    let won = all
                        .iter()
                        .filter(|r| matches!(r, Ok(g) if g.agent_won == Some(true)))
                        .count();
                    println!("{}/{} won {won}: {line}", all.len(), jobs.len());
                }
            });
        }
    });
    let all = match done.into_inner() {
        Ok(all) => all,
        Err(poisoned) => poisoned.into_inner(),
    };
    let games: Vec<&ArenaGame> = all.iter().filter_map(|r| r.as_ref().ok()).collect();
    let decided = games.iter().filter(|g| g.agent_won.is_some()).count();
    let won = games.iter().filter(|g| g.agent_won == Some(true)).count();
    let failed = all.len() - games.len();
    let minutes = started.elapsed().as_secs_f64() / 60.0;
    match a.opponent {
        // The gate: 30 wins in 60 against the plain rule of thumb.
        Opponent::Thumb => println!(
            "gate: agent won {won}/{decided} ({failed} failed, {} games, {minutes:.1} min); needs 30 of 60: {}",
            all.len(),
            if won >= 30 { "PASSED" } else { "NOT PASSED" }
        ),
        // The strength ruler: no pass mark, only the score and the 95% (Wilson) interval.
        Opponent::Classic => {
            let (low, high) = wilson(won, decided);
            println!(
                "strength: agent won {won}/{decided} against the classic material search ({failed} failed, {} games, {minutes:.1} min); win rate {:.1}% (95% interval {:.1}% to {:.1}%)",
                all.len(),
                100.0 * won as f64 / decided.max(1) as f64,
                100.0 * low,
                100.0 * high
            );
        }
    }
    if let Some(path) = &a.compare {
        let python = python_results(path)?;
        let (mut same, mut total) = (0, 0);
        for g in &games {
            if let Some((_, _, winner)) = python
                .iter()
                .find(|(s, red, _)| *s == g.pairing.seed && *red == g.pairing.agent_red)
            {
                total += 1;
                same += usize::from(winner.as_deref() == g.winner);
            }
        }
        println!("compare: {same} of {total} games with the same winner as the Python gate file");
    }
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("portao: {e}");
        std::process::exit(2);
    }
}
