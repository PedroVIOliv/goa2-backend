//! Régua do bot (B2 e B3): partidas por segundo num núcleo e o pico de memória.
//!
//! Joga as partidas do bot aleatório de `tests/fixtures/bot/aleatorio.jsonl.gz` ou, com
//! `--regra`, as da regra de bolso de `regra-de-bolso.jsonl.gz` (as mesmas que o
//! `tools/conferencia/bot/regua.py` joga no Python, com as mesmas sementes), pelo caminho todo:
//! cria a partida pela semente, joga até o fim (ou o corte de rodadas gravado) com o agente e
//! guarda a lista de lances. Antes de medir, confere (fora do tempo) que a lista de lances de cada
//! partida é a do Python (na regra de bolso, sem as notas do ensaio que o gerador anexa ao lance
//! do upgrade).
//!
//! Uso (da raiz do repo; medição oficial em um núcleo):
//!   cargo build --release -p goa2-bot --example regua_bot
//!   taskset -c 5 target/release/examples/regua_bot [--regra] [--secs 10] [--sem-lances]
//!
//! `--sem-lances` joga sem guardar a lista de lances (o observador `()`), para ver quanto ela custa.
//! `--sem-conferir` não lê nem confere os lances do Python antes de medir (a conferência guarda
//! alguns MB de JSON): é a medida de memória do jogo sozinho.
//! A saída traz as taxas (tempo de parede e de cpu), o tempo médio por partida de cada tamanho de
//! mesa, quanto do tempo é criação da partida, e o pico de memória residente (`VmHWM`, só no
//! Linux) com o que o processo já ocupava antes da primeira partida.

use goa2::data::HeroDef;
use goa2::domain::state::{Game, GameType, State};
use goa2_bot::moves::moves_json;
use goa2_bot::{Config, Limits, MoveLog, Outcome, RandomBot, Thumb, play};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant};

struct Table {
    name: String,
    size: usize,
    map: String,
    red: Vec<String>,
    blue: Vec<String>,
    game_type: GameType,
    seed: u64,
    max_rounds: u16,
    /// A pasta da partida em `train/`, de onde vêm os lances do Python para a conferência.
    dir: String,
}

/// O que `one` devolve: o resultado, quantos lances (ou voltas, sem lista), o tempo de criação e,
/// se pediu, a partida inteira para a conferência.
struct Played {
    outcome: Outcome,
    moves: usize,
    created: Duration,
    kept: Option<(Game, State, MoveLog)>,
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str()
        .unwrap_or_else(|| panic!("campo `{k}` ausente"))
}

fn names(v: &Value, k: &str) -> Vec<String> {
    v[k].as_array()
        .unwrap_or_else(|| panic!("campo `{k}` ausente"))
        .iter()
        .map(|n| n.as_str().expect("nome").to_string())
        .collect()
}

fn tables(root: &Path, file: &str) -> Vec<Table> {
    let file = std::fs::File::open(root.join(file)).expect("arquivo de partidas");
    let mut out = Vec::new();
    for line in BufReader::new(flate2::read::GzDecoder::new(file))
        .lines()
        .skip(1)
    {
        let rec: Value = serde_json::from_str(&line.expect("linha")).expect("JSON");
        let red = names(&rec, "red");
        out.push(Table {
            name: text(&rec, "name").to_string(),
            size: red.len(),
            map: text(&rec, "map").to_string(),
            red,
            blue: names(&rec, "blue"),
            game_type: match text(&rec, "game_type") {
                "QUICK" => GameType::Quick,
                _ => GameType::Long,
            },
            seed: rec["world_seed"].as_u64().expect("semente"),
            max_rounds: rec["max_rounds"].as_u64().expect("rodadas") as u16,
            dir: text(&rec, "dir").to_string(),
        });
    }
    out
}

/// Cria e joga uma partida (`thumb`: a regra de bolso de produção; senão, o bot aleatório).
fn one(heroes: &[HeroDef], t: &Table, keep: bool, thumb: bool) -> Played {
    let started = Instant::now();
    let red: Vec<&str> = t.red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = t.blue.iter().map(String::as_str).collect();
    let (game, mut st) =
        goa2_bot::create(heroes, &t.map, &red, &blue, t.game_type, t.seed).expect("criação");
    let created = started.elapsed();
    let limits = Limits {
        max_rounds: Some(t.max_rounds),
        ..Limits::default()
    };
    let mut bot: Box<dyn goa2_bot::Agent> = if thumb {
        Box::new(Thumb::new(&game, t.seed, Config::production()))
    } else {
        Box::new(RandomBot::for_game(&game, t.seed))
    };
    let bot = bot.as_mut();
    if keep {
        let mut log = MoveLog::default();
        let outcome = play(&game, &mut st, bot, limits, &mut log).expect("a partida acaba");
        Played {
            outcome,
            moves: log.0.len(),
            created,
            kept: Some((game, st, log)),
        }
    } else {
        let outcome = play(&game, &mut st, bot, limits, &mut ()).expect("a partida acaba");
        // Sem a lista, o número de lances é o de voltas do laço menos os avanços sem decisão: aqui
        // só interessa a taxa de partidas e rodadas, então vai o de voltas.
        Played {
            outcome,
            moves: outcome.steps as usize,
            created,
            kept: None,
        }
    }
}

/// Tempo de cpu desta thread, de `/proc/thread-self/stat` (resolução de 10 ms). Fora do Linux, `None`.
fn cpu_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
    let fields: Vec<&str> = stat
        .get(stat.rfind(')')? + 2..)?
        .split_whitespace()
        .collect();
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    Some(Duration::from_millis(ticks * 10))
}

/// `(VmHWM, VmRSS)` em KB, de `/proc/self/status` (só no Linux).
fn memory_kb() -> Option<(u64, u64)> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb = |key: &str| -> Option<u64> {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    };
    Some((kb("VmHWM:")?, kb("VmRSS:")?))
}

fn main() {
    let mut secs = 10.0f64;
    let (mut keep, mut check, mut thumb) = (true, true, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--secs" => secs = args.next().and_then(|s| s.parse().ok()).expect("--secs N"),
            "--sem-lances" => keep = false,
            "--sem-conferir" => check = false,
            "--regra" => thumb = true,
            other => panic!("opção desconhecida: {other}"),
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/bot");
    let tables = tables(
        &root,
        if thumb {
            "regra-de-bolso.jsonl.gz"
        } else {
            "aleatorio.jsonl.gz"
        },
    );
    let heroes = goa2::data::heroes().expect("heróis");

    // Antes de medir: a lista de lances de cada partida é a do Python.
    for t in tables.iter().filter(|_| check) {
        let (game, st, log) = one(&heroes, t, true, thumb).kept.expect("lances");
        let theirs = std::fs::read_to_string(root.join("train").join(&t.dir).join("meta.json"))
            .expect("meta.json");
        let mut theirs: Value = serde_json::from_str(&theirs).expect("meta.json");
        // O gerador anexa ao lance do upgrade as notas do ensaio (um quinto elemento): não é parte
        // do lance, é o alvo de treino, e o teste `free` o confere à parte.
        for mv in theirs["moves"].as_array_mut().expect("lances") {
            mv.as_array_mut().expect("lance").truncate(4);
        }
        assert_eq!(
            moves_json(&game, &st, &log.0),
            theirs["moves"],
            "{}: lances diferentes do Python",
            t.name
        );
    }
    let baseline = memory_kb();

    let (wall, cpu) = (Instant::now(), cpu_time());
    let (mut games, mut rounds, mut moves) = (0u64, 0u64, 0u64);
    let mut created = Duration::ZERO;
    let mut by_size = [(0u64, Duration::ZERO); 4];
    let budget = Duration::from_secs_f64(secs);
    let mut passes = 0;
    while wall.elapsed() < budget {
        for t in &tables {
            let started = Instant::now();
            let played = one(&heroes, t, keep, thumb);
            std::hint::black_box(&played.kept);
            let spent = started.elapsed();
            created += played.created;
            games += 1;
            rounds += u64::from(played.outcome.rounds);
            moves += played.moves as u64;
            let slot = &mut by_size[t.size.min(3)];
            slot.0 += 1;
            slot.1 += spent;
        }
        passes += 1;
    }
    let (wall, cpu) = (wall.elapsed(), cpu_time().zip(cpu).map(|(b, a)| b - a));
    let per = |n: u64, d: Duration| n as f64 / d.as_secs_f64();
    println!(
        "{passes} passadas de {} partidas, {games} partidas em {:.2} s, lances guardados: {keep}",
        tables.len(),
        wall.as_secs_f64()
    );
    println!(
        "relógio: {:.1} partidas/s, {:.0} rodadas/s, {:.0} {}/s",
        per(games, wall),
        per(rounds, wall),
        per(moves, wall),
        if keep { "lances" } else { "voltas" }
    );
    if let Some(cpu) = cpu {
        println!(
            "tempo de cpu ({:.0}% da cpu): {:.1} partidas/s, {:.0} rodadas/s",
            100.0 * cpu.as_secs_f64() / wall.as_secs_f64(),
            per(games, cpu),
            per(rounds, cpu)
        );
    }
    println!(
        "criação da partida: {:.1}% do tempo ({:.2} ms por partida)",
        100.0 * created.as_secs_f64() / wall.as_secs_f64(),
        1000.0 * created.as_secs_f64() / games as f64
    );
    for (size, (n, d)) in by_size.iter().enumerate().skip(1) {
        if *n > 0 {
            println!(
                "{size}v{size}: {:.2} ms por partida ({n} partidas)",
                1000.0 * d.as_secs_f64() / *n as f64
            );
        }
    }
    if let (Some((hwm, rss)), Some((base_hwm, base_rss))) = (memory_kb(), baseline) {
        println!(
            "memória: pico (VmHWM) {:.1} MB, no fim {:.1} MB; antes de medir {:.1} MB (pico {:.1} MB)",
            hwm as f64 / 1024.0,
            rss as f64 / 1024.0,
            base_rss as f64 / 1024.0,
            base_hwm as f64 / 1024.0
        );
    }
}
