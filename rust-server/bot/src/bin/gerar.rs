//! `gerar`: o gerador de partidas de produção (B10), o `gen1_selfplay_npz.py --hybrid` em Rust.
//!
//! Joga partidas de bot contra bot (a busca hybrid sobre a regra de bolso, a rede julgando onde a
//! continuação para) e grava `policy-*.npz`, `value-*.npz` e `meta.json` em
//! `<saida>/train/<semente>-<n>v<n>/` (e `<saida>/validation/`), o formato que o
//! `train_gen1_npz.py` lê sem mudar. Uso e opções: `gerar --help`. Receita completa em
//! `docs/construcao.md`.

use goa2::domain::state::GameType;
use goa2_bot::generate::plan::{PlanOptions, parse_formats, parse_pool, plan_games};
use goa2_bot::generate::run::{RunOptions, run};
use goa2_bot::generate::{GenerateError, Shared};
use goa2_bot::net::Net;
use goa2_bot::tensor::schema::Schemas;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const HELP: &str = "\
gerar --out PASTA --model ARQUIVO.goa2net [opções]

  --out PASTA              onde gravar (train/ e validation/ dentro); partida com pasta pronta não se refaz
  --model ARQUIVO          a rede (formato goa2-net-v1, de tools/conferencia/bot/exportar_rede.py)
  --schemas PASTA          decision_schema.json e stable_value_schema.json (padrão: a pasta da rede)
  --games N                partidas de treino (100)
  --validation-games N     partidas de validação (10)
  --first-seed N           deslocamento nas duas faixas de semente (0)
  --threads N              partidas ao mesmo tempo, no mesmo processo (1)
  --iterations N           simulações por decisão (9, a da produção)
  --formats 3v3,3v3,2v2    formatos, em ciclo (3v3,3v3,2v2)
  --pool A,B,...           heróis sorteáveis (os 11 do padrão do Python; `todos` são os 32 oficiais)
  --map NOME               mapa (forgotten_island)
  --game-type LONG|QUICK   tipo de partida (LONG)
  --max-rounds N           teto de rodadas por partida (40)
  --namespace TEXTO        espaço de nomes das sementes e da identidade (gen1-npz-v1)
  --source-revision TEXTO  a revisão que a identidade das partidas declara (GOA2_SOURCE_REVISION ou goa2-bot-<versão>)
  --dirty-tree-hash TEXTO  idem, o hash da árvore suja (GOA2_DIRTY_TREE_HASH ou clean)
  --plan                   só mostra as partidas do plano e sai
";

/// Os heróis do `DEFAULT_POOL` de `run_native_pool.py`.
const DEFAULT_POOL: &str =
    "Min,Wasp,Tigerclaw,Garrus,Brogan,Silverarrow,Swift,Xargatha,Gydion,Misa,Wuk";

struct Args {
    out: Option<PathBuf>,
    model: Option<PathBuf>,
    schemas: Option<PathBuf>,
    games: u64,
    validation_games: u64,
    first_seed: u64,
    threads: usize,
    iterations: u32,
    formats: String,
    pool: String,
    map: String,
    game_type: GameType,
    max_rounds: u16,
    namespace: String,
    source_revision: Option<String>,
    dirty_tree_hash: Option<String>,
    plan_only: bool,
}

fn number<T: std::str::FromStr>(flag: &str, value: &str) -> Result<T, GenerateError> {
    value
        .parse()
        .map_err(|_| GenerateError::Option(format!("{flag}: {value:?} não é um número válido")))
}

fn parse(args: impl Iterator<Item = String>) -> Result<Option<Args>, GenerateError> {
    let mut a = Args {
        out: None,
        model: None,
        schemas: None,
        games: 100,
        validation_games: 10,
        first_seed: 0,
        threads: 1,
        iterations: 9,
        formats: "3v3,3v3,2v2".into(),
        pool: DEFAULT_POOL.into(),
        map: "forgotten_island".into(),
        game_type: GameType::Long,
        max_rounds: 40,
        namespace: "gen1-npz-v1".into(),
        source_revision: None,
        dirty_tree_hash: None,
        plan_only: false,
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) => (f.to_string(), Some(v.to_string())),
            None => (arg, None),
        };
        match flag.as_str() {
            "--help" | "-h" => return Ok(None),
            "--plan" => {
                a.plan_only = true;
                continue;
            }
            _ => {}
        }
        let value = match inline {
            Some(v) => v,
            None => args
                .next()
                .ok_or_else(|| GenerateError::Option(format!("{flag} pede um valor")))?,
        };
        match flag.as_str() {
            "--out" => a.out = Some(value.into()),
            "--model" => a.model = Some(value.into()),
            "--schemas" => a.schemas = Some(value.into()),
            "--games" => a.games = number(&flag, &value)?,
            "--validation-games" => a.validation_games = number(&flag, &value)?,
            "--first-seed" => a.first_seed = number(&flag, &value)?,
            "--threads" => a.threads = number(&flag, &value)?,
            "--iterations" => a.iterations = number(&flag, &value)?,
            "--formats" => a.formats = value,
            "--pool" => a.pool = value,
            "--map" => a.map = value,
            "--game-type" => {
                a.game_type = match value.as_str() {
                    "LONG" => GameType::Long,
                    "QUICK" => GameType::Quick,
                    other => {
                        return Err(GenerateError::Option(format!(
                            "--game-type: {other:?} (LONG ou QUICK)"
                        )));
                    }
                }
            }
            "--max-rounds" => a.max_rounds = number(&flag, &value)?,
            "--namespace" => a.namespace = value,
            "--source-revision" => a.source_revision = Some(value),
            "--dirty-tree-hash" => a.dirty_tree_hash = Some(value),
            other => {
                return Err(GenerateError::Option(format!(
                    "opção desconhecida: {other}"
                )));
            }
        }
    }
    Ok(Some(a))
}

fn real_main() -> Result<(), GenerateError> {
    let Some(a) = parse(std::env::args().skip(1))? else {
        print!("{HELP}");
        return Ok(());
    };
    let need = |what: &str, v: &Option<PathBuf>| {
        v.clone()
            .ok_or_else(|| GenerateError::Option(format!("falta {what}")))
    };
    let out = need("--out", &a.out)?;
    let model = need("--model", &a.model)?;
    if a.iterations == 0 {
        return Err(GenerateError::Option(
            "--iterations precisa ser positivo".into(),
        ));
    }
    if a.max_rounds == 0 {
        return Err(GenerateError::Option(
            "--max-rounds precisa ser positivo".into(),
        ));
    }
    let plan = plan_games(&PlanOptions {
        out: out.clone(),
        games: a.games,
        validation_games: a.validation_games,
        first_seed: a.first_seed,
        formats: parse_formats(&a.formats)?,
        pool: parse_pool(&a.pool),
        namespace: a.namespace.clone(),
    })?;
    let heroes = goa2::data::heroes().map_err(|e| GenerateError::Setup(e.to_string()))?;
    for hero in parse_pool(&a.pool) {
        if !heroes.iter().any(|h| h.name == hero) {
            return Err(GenerateError::Option(format!(
                "o herói {hero} não existe neste motor (os de teste não são portados)"
            )));
        }
    }
    goa2::domain::board::Board::builtin(&a.map)
        .map_err(|e| GenerateError::Option(format!("--map: {e}")))?;
    if a.plan_only {
        for g in &plan {
            println!(
                "{} {} {}: {} contra {}",
                g.purpose.split(),
                g.dir.display(),
                if g.dir.exists() { "(pronta)" } else { "" },
                g.red.join(","),
                g.blue.join(",")
            );
        }
        return Ok(());
    }
    std::fs::create_dir_all(&out)?;
    let net = Net::load(&model)?;
    let schema_dir: &Path = a
        .schemas
        .as_deref()
        .or_else(|| model.parent())
        .unwrap_or_else(|| Path::new("."));
    let schemas = Schemas::load(schema_dir)?;
    let out_name = out
        .file_name()
        .map_or_else(|| "out".into(), |n| n.to_string_lossy().into_owned());
    let shared = Shared {
        model_digest: net.source().model_digest.clone(),
        net: Arc::new(net),
        schemas,
        heroes,
        iterations: a.iterations,
        map: a.map.clone(),
        game_type: a.game_type,
        max_rounds: a.max_rounds,
        max_steps: 50_000,
        generation_id: format!("{}:{out_name}", a.namespace),
        source_revision: a
            .source_revision
            .or_else(|| std::env::var("GOA2_SOURCE_REVISION").ok())
            .unwrap_or_else(|| format!("goa2-bot-{}", env!("CARGO_PKG_VERSION"))),
        dirty_tree_hash: a
            .dirty_tree_hash
            .or_else(|| std::env::var("GOA2_DIRTY_TREE_HASH").ok())
            .unwrap_or_else(|| "clean".into()),
        namespace: a.namespace,
    };
    let todo = plan.iter().filter(|g| !g.dir.exists()).count();
    println!(
        "{todo} games to play with {} threads -> {}",
        a.threads,
        out.display()
    );
    let summary = run(
        &shared,
        &plan,
        &RunOptions {
            threads: a.threads,
            failures: Some(out.join("falhas.jsonl")),
        },
        &|line| println!("{line}"),
    );
    println!(
        "done: {} played, {} failed, {} cut ({} already done) in {:.2} h; red {} blue {}, {} rounds, {} policy and {} value rows",
        summary.played,
        summary.failed,
        summary.cut,
        summary.skipped,
        summary.hours,
        summary.red_wins,
        summary.blue_wins,
        summary.rounds,
        summary.policy_rows,
        summary.value_rows
    );
    Ok(())
}

fn main() {
    if let Err(e) = real_main() {
        eprintln!("gerar: {e}");
        std::process::exit(2);
    }
}
