//! Régua de velocidade, lado Rust: as partidas da régua do Python, lance a lance.
//!
//! O Rust não sorteia: refaz as respostas gravadas por `tools/regua/record_answers.py`, que são
//! as mesmas partidas que `tools/regua/python_random_games.py` mede. Fora do tempo medido, cada
//! partida é preparada uma vez: as respostas viram `Sel` do Rust, conferindo o tipo do pedido e
//! o número de opções e, no fim, o vencedor, a rodada e o resumo final do estado; a partida para
//! no primeiro "não portado". Na medição, o motor só aplica as respostas preparadas, sem
//! conferir nada. Partidas/s e rodadas/s só saem com as partidas todas completas.
//!
//! Uso (da raiz do repo; medição oficial em um núcleo, com a gêmea vazia):
//!   cargo build --release --example regua
//!   taskset -c 5 target/release/examples/regua [--secs 5] [--events] [--diag] [arquivo]
//!
//! `--events` mede com a coleta de eventos ligada, como no jogo ao vivo: os eventos são montados
//! e levados a cada decisão. Sem ela, a coleta fica desligada, como no treino.
//!
//! `--diag` mede, em vez da régua, o custo de copiar o estado, de listar as opções e de aplicar
//! uma decisão, em cada ponto de decisão das partidas.
//!
//! `--mesa` troca as partidas gravadas por mesas 2v2 e 3v3 de heróis sorteados por semente (os
//! prontos), em 4 mapas (2 de uma faixa, 2 de duas), jogadas com respostas aleatórias de
//! semente fixa: são as mesmas em toda execução, enquanto o motor não mudar de comportamento
//! (a linha de cada mesa traz um resumo do estado final para conferir isso). A régua de sempre
//! só joga Arien contra Brogan; o treino joga mesas com todos os heróis, e é aqui que
//! aparecem os custos de topologia, de várias peças, do livro de feitiços etc. Não confere nada
//! contra o Python (as mesas não têm gravação). `--diag` e `--events` valem nos dois modos.

use goa2::domain::board::Board;
use goa2::domain::state::{CardId, Game, GameType, Phase, State, create_game, digest};
use goa2::domain::wire::{Events, selection_json};
use goa2::engine::{Choice, ReqKind, Sel, process_stack, submit_input};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::time::{Duration, Instant};

const DEFAULT_FILE: &str = "tests/fixtures/regua/arien-brogan.jsonl.gz";

/// Uma resposta já no tipo do Rust.
enum Answer {
    Commit(u8, CardId),
    Pass(u8),
    /// Terminar o planejamento depois da primeira carta (só as mesas sorteiam, para o Emmitt).
    Finish(u8),
    Input(Sel),
}

/// Uma partida pronta para medir.
struct Prepared {
    seed: u64,
    game: Game,
    start: State,
    /// As respostas que o Rust consegue aplicar (todas, se a partida está completa).
    answers: Vec<Answer>,
    total: usize,
    complete: bool,
    /// Rodada em que o Rust parou (a última, se completa) e a do Python.
    round: u16,
    py_rounds: u64,
    stop: String,
}

fn field<'a>(v: &'a Value, k: &str) -> Result<&'a Value, String> {
    v.get(k).ok_or_else(|| format!("campo `{k}` ausente"))
}

fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    field(v, k)?
        .as_str()
        .ok_or_else(|| format!("campo `{k}` não é texto"))
}

fn names(v: &Value, k: &str) -> Result<Vec<String>, String> {
    let list = field(v, k)?
        .as_array()
        .ok_or_else(|| format!("campo `{k}` não é lista"))?;
    list.iter()
        .map(|n| {
            n.as_str()
                .map(String::from)
                .ok_or_else(|| format!("`{k}` com item que não é texto"))
        })
        .collect()
}

/// Roda a pilha até a próxima decisão (pedido em aberto ou planejamento) ou o fim.
fn advance(game: &Game, st: &mut State) -> Result<(), String> {
    while st.phase != Phase::Planning && st.request.is_none() && st.phase != Phase::GameOver {
        if st.stack.is_empty() {
            return Err("pilha vazia sem decisão".into());
        }
        process_stack(game, st);
    }
    Ok(())
}

fn apply(game: &Game, st: &mut State, a: &Answer) -> Result<(), String> {
    let planning = match a {
        Answer::Input(sel) => submit_input(st, *sel).map(|()| false),
        Answer::Commit(h, c) => goa2::engine::phases::commit_card(game, st, *h, *c).map(|()| true),
        Answer::Pass(h) => goa2::engine::phases::pass_turn(game, st, *h).map(|()| true),
        Answer::Finish(h) => goa2::engine::phases::finish_planning(game, st, *h).map(|()| true),
    }
    .map_err(|e| e.to_string())?;
    if !planning || st.phase != Phase::Planning {
        process_stack(game, st);
    }
    Ok(())
}

/// Converte a resposta gravada `d` para o Rust, no ponto de decisão atual, conferindo o tipo do
/// pedido e o número de opções.
fn resolve(game: &Game, st: &State, d: &Value) -> Result<Answer, String> {
    let d = d.as_array().ok_or("decisão que não é lista")?;
    let kind = d
        .first()
        .and_then(Value::as_str)
        .ok_or("decisão sem tipo")?;
    if kind == "P" {
        if st.phase != Phase::Planning {
            return Err(format!("python planeja, rust está em {:?}", st.phase));
        }
        let hid = d
            .get(1)
            .and_then(Value::as_str)
            .ok_or("planejamento sem herói")?;
        let h = game
            .heroes
            .iter()
            .position(|g| g.id == hid)
            .ok_or_else(|| format!("herói {hid} não existe"))? as u8;
        let hand = &st.heroes[h as usize].hand;
        if Some(hand.len() as u64) != d.get(3).and_then(Value::as_u64) {
            return Err(format!(
                "mão de {hid} com {} cartas, python {:?}",
                hand.len(),
                d.get(3)
            ));
        }
        return match d.get(2).and_then(Value::as_str) {
            None => Ok(Answer::Pass(h)),
            Some(cid) => {
                let c = hand
                    .iter()
                    .copied()
                    .find(|c| game.cards[*c as usize].id == cid);
                c.map(|c| Answer::Commit(h, c))
                    .ok_or_else(|| format!("carta {cid} fora da mão de {hid}"))
            }
        };
    }
    let req = st
        .request
        .as_ref()
        .ok_or_else(|| format!("python pede {kind} e o rust não tem pedido"))?;
    if req.kind.name() != kind {
        return Err(format!("python pede {kind}, rust pede {}", req.kind.name()));
    }
    let answer = d.get(2).ok_or("pedido sem resposta")?;
    if req.kind == ReqKind::UpgradePhase {
        let cid = answer
            .get("card_id")
            .and_then(Value::as_str)
            .ok_or("upgrade sem carta")?;
        let sel = req
            .options
            .iter()
            .find(|o| matches!(o, Sel::Card(c) if game.cards[*c as usize].id == cid));
        return sel
            .cloned()
            .map(Answer::Input)
            .ok_or_else(|| format!("upgrade {cid} fora das opções"));
    }
    if Some(req.options.len() as u64) != d.get(1).and_then(Value::as_u64) {
        return Err(format!(
            "{kind}: rust oferece {} opções, python {:?}",
            req.options.len(),
            d.get(1)
        ));
    }
    if let Some(o) = req
        .options
        .iter()
        .find(|o| selection_json(game, st, o) == *answer)
    {
        return Ok(Answer::Input(*o));
    }
    if answer == "SKIP" && req.can_skip {
        return Ok(Answer::Input(Sel::Choice(Choice::Skip)));
    }
    Err(format!("{kind}: resposta {answer} fora das opções"))
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// Prepara uma partida: refaz conferindo até o fim ou até o primeiro "não portado". Diferença
/// com o Python é erro: a régua não mede outra partida.
fn prepare(heroes: &[goa2::data::HeroDef], rec: &Value) -> Result<Prepared, String> {
    let seed = field(rec, "seed")?.as_u64().ok_or("semente não é número")?;
    let board = Board::builtin(text(rec, "map")?).map_err(|e| e.to_string())?;
    let game_type = if text(rec, "game_type")? == "QUICK" {
        GameType::Quick
    } else {
        GameType::Long
    };
    let (red, blue) = (names(rec, "red")?, names(rec, "blue")?);
    let red: Vec<&str> = red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = blue.iter().map(String::as_str).collect();
    let (game, start) = create_game(board, heroes, &red, &blue, game_type, seed as u128)
        .map_err(|e| e.to_string())?;
    let decisions = field(rec, "decisions")?
        .as_array()
        .ok_or("`decisions` não é lista")?;
    let py_rounds = field(rec, "rounds")?
        .as_u64()
        .ok_or("`rounds` não é número")?;

    let mut st = start.clone();
    let mut answers = Vec::with_capacity(decisions.len());
    let mut stop = String::new();
    for (i, d) in decisions.iter().enumerate() {
        let step = catch_unwind(AssertUnwindSafe(|| -> Result<Answer, String> {
            advance(&game, &mut st)?;
            let a = resolve(&game, &st, d)?;
            apply(&game, &mut st, &a)?;
            Ok(a)
        }));
        match step {
            Ok(Ok(a)) => answers.push(a),
            Ok(Err(e)) => return Err(format!("semente {seed}, decisão {i}: {e}")),
            Err(panic) => {
                let msg = panic_message(panic);
                if !msg.starts_with("não portado") {
                    return Err(format!("semente {seed}, decisão {i}: pânico: {msg}"));
                }
                stop = msg;
                break;
            }
        }
    }
    let mut complete = false;
    if answers.len() == decisions.len() {
        match catch_unwind(AssertUnwindSafe(|| advance(&game, &mut st))) {
            Ok(r) => r.map_err(|e| format!("semente {seed}, depois da última decisão: {e}"))?,
            Err(panic) => stop = panic_message(panic),
        }
        if stop.is_empty() {
            let winner = st.winner.map(|t| t.name());
            let fin = digest(&game, &st);
            if st.phase != Phase::GameOver
                || json!(winner) != rec["winner"]
                || u64::from(st.round) != py_rounds
                || fin != *field(rec, "final")?
            {
                return Err(format!(
                    "semente {seed}: fim diferente\n  rust:   {:?} {winner:?} {fin}\n  python: {} {}",
                    st.phase, rec["winner"], rec["final"]
                ));
            }
            complete = true;
            stop = "fim da partida igual (vencedor, rodada e resumo final)".into();
        }
    }
    Ok(Prepared {
        seed,
        game,
        start,
        answers,
        total: decisions.len(),
        complete,
        round: st.round,
        py_rounds,
        stop,
    })
}

/// xorshift64*: o sorteio das mesas, sem dependência (o mesmo de `tests/random_games.rs`).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// Os mapas da régua de mesa: dois de uma faixa e dois de duas.
const TABLE_MAPS: [&str; 4] = [
    "forgotten_island",
    "vexing_cliffs_v2",
    "magma_and_ice",
    "across_the_river",
];
/// Heróis por time.
const TABLE_SIZES: [usize; 2] = [2, 3];
/// Mesas por mapa e tamanho (3 sementes: 24 partidas, ~100 mil decisões).
const TABLES_PER_KIND: u64 = 3;
/// Teto de decisões de uma mesa: uma partida longa tem alguns milhares.
const TABLE_CAP: usize = 100_000;

/// Uma decisão aleatória: no planejamento, o primeiro herói que falta joga uma carta da mão (ou
/// passa, ou termina, se é a segunda); fora dele, uma das opções do pedido (ou pular).
fn pick_answer(game: &Game, st: &State, rng: &mut Rng) -> Result<Answer, String> {
    if st.phase == Phase::Planning {
        let hero = (0..st.heroes.len() as u8)
            .find(|h| {
                !st.pending_inputs.iter().any(|(p, _)| p == h)
                    || goa2::engine::phases::planning_open_for_second_card(game, st, *h)
            })
            .ok_or("planejamento sem herói por jogar")?;
        let hand = &st.heroes[hero as usize].hand;
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        return Ok(if second && rng.below(3) == 0 {
            Answer::Finish(hero)
        } else if hand.is_empty() {
            Answer::Pass(hero)
        } else {
            Answer::Commit(hero, hand[rng.below(hand.len())])
        });
    }
    let req = st
        .request
        .as_ref()
        .ok_or("sem pedido fora do planejamento")?;
    let n = req.options.len() + usize::from(req.can_skip);
    if n == 0 {
        return Err(format!("pedido sem opção: {:?}", req.kind));
    }
    Ok(Answer::Input(
        req.options
            .get(rng.below(n))
            .copied()
            .unwrap_or(Sel::Choice(Choice::Skip)),
    ))
}

/// Uma mesa: sorteia os heróis da semente, joga a partida com respostas aleatórias até o fim e
/// guarda as respostas, como `prepare` faz com as gravadas. A segunda parte é a linha da mesa.
fn prepare_table(
    heroes: &[goa2::data::HeroDef],
    pool: &[&str],
    map: &str,
    size: usize,
    seed: u64,
) -> Result<(Prepared, String), String> {
    let mut rng = Rng::new(seed);
    let mut drawn = pool.to_vec();
    for i in 0..2 * size {
        let j = i + rng.below(drawn.len() - i);
        drawn.swap(i, j);
    }
    let (red, blue) = drawn[..2 * size].split_at(size);
    let board = Board::builtin(map).map_err(|e| e.to_string())?;
    let (game, start) = create_game(board, heroes, red, blue, GameType::Long, seed as u128)
        .map_err(|e| format!("mesa {map} {red:?} x {blue:?}: {e}"))?;
    let mut st = start.clone();
    let mut answers = Vec::new();
    let played = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
        loop {
            advance(&game, &mut st)?;
            if st.phase == Phase::GameOver {
                return Ok(());
            }
            if answers.len() >= TABLE_CAP {
                return Err(format!("mais de {TABLE_CAP} decisões"));
            }
            let a = pick_answer(&game, &st, &mut rng)?;
            apply(&game, &mut st, &a)?;
            answers.push(a);
        }
    }));
    let at = format!("mesa {map} {size}x{size} semente {seed} {red:?} x {blue:?}");
    match played {
        Ok(r) => r.map_err(|e| format!("{at}: {e}"))?,
        Err(panic) => return Err(format!("{at}: pânico: {}", panic_message(panic))),
    }
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&digest(&game, &st).to_string(), &mut hasher);
    let line = format!(
        "{at}: {} decisões, rodada {}, vencedor {:?}, resumo {:016x}",
        answers.len(),
        st.round,
        st.winner.map(|t| t.name()),
        std::hash::Hasher::finish(&hasher)
    );
    let total = answers.len();
    Ok((
        Prepared {
            seed,
            game,
            start,
            answers,
            total,
            complete: true,
            round: st.round,
            py_rounds: 0,
            stop: String::new(),
        },
        line,
    ))
}

/// As mesas da régua de mesa (`--mesa`), com a linha de cada uma.
fn prepare_tables(heroes: &[goa2::data::HeroDef]) -> Result<Vec<(Prepared, String)>, String> {
    let mut pool = Vec::new();
    for h in heroes {
        if goa2::effects::hero_is_ready(h).map_err(|e| e.to_string())? {
            pool.push(h.name.as_str());
        }
    }
    let mut tables = Vec::new();
    for map in TABLE_MAPS {
        for size in TABLE_SIZES {
            for _ in 0..TABLES_PER_KIND {
                let seed = 1_000 + tables.len() as u64;
                tables.push(prepare_table(heroes, &pool, map, size, seed)?);
            }
        }
    }
    Ok(tables)
}

/// O caminho medido: só o motor, aplicando as respostas preparadas. Com a coleta ligada, os
/// eventos são levados a cada decisão, como o servidor faz a cada comando.
fn run(p: &Prepared, st: &mut State) -> Result<(), String> {
    for a in &p.answers {
        advance(&p.game, st)?;
        black_box(st.take_events());
        apply(&p.game, st, a)?;
    }
    if p.complete {
        advance(&p.game, st)?;
        black_box(st.take_events());
    }
    Ok(())
}

/// Tempo de cpu desta thread, de `/proc/thread-self/stat` (resolução de 10 ms). Fora do Linux,
/// `None`.
fn cpu_time() -> Option<Duration> {
    let stat = std::fs::read_to_string("/proc/thread-self/stat").ok()?;
    let fields: Vec<&str> = stat
        .get(stat.rfind(')')? + 2..)?
        .split_whitespace()
        .collect();
    // utime e stime (campos 14 e 15), em USER_HZ, que no /proc do Linux é sempre 100.
    let ticks = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    Some(Duration::from_millis(ticks * 10))
}

/// Uma linha da régua: as taxas para um tempo por passada.
fn rates(name: &str, games: &[Prepared], per_pass: Duration) {
    let secs = per_pass.as_secs_f64();
    let decisions: usize = games.iter().map(|p| p.answers.len()).sum();
    let mut line = format!("{name}: {:.0} decisões/s", decisions as f64 / secs);
    if games.iter().all(|p| p.complete) {
        let rounds: f64 = games.iter().map(|p| f64::from(p.round)).sum();
        line += &format!(
            ", {:.1} partidas/s, {:.0} rodadas/s",
            games.len() as f64 / secs,
            rounds / secs
        );
    }
    println!("{line}");
}

fn measure(games: &[Prepared], secs: f64, events: bool) -> Result<(), String> {
    let mut passes: Vec<Duration> = Vec::new();
    let (wall, cpu) = (Instant::now(), cpu_time());
    while passes.iter().sum::<Duration>().as_secs_f64() < secs {
        let mut pass = Duration::ZERO;
        for p in games {
            let mut st = p.start.clone();
            if events {
                st.events = Events::on();
            }
            let t0 = Instant::now();
            run(p, &mut st)?;
            pass += t0.elapsed();
            black_box(&st);
        }
        passes.push(pass);
    }
    let (wall, cpu) = (wall.elapsed(), cpu_time().zip(cpu).map(|(b, a)| b - a));
    let n = passes.len() as u32;
    let total: Duration = passes.iter().sum();
    passes.sort();
    println!(
        "{n} passadas, {:.2} s medidos, coleta de eventos {}",
        total.as_secs_f64(),
        if events { "ligada" } else { "desligada" }
    );
    rates("relógio, todas as passadas", games, total / n);
    rates("relógio, passada mediana", games, passes[passes.len() / 2]);
    rates("relógio, melhor passada", games, passes[0]);
    if let Some(cpu) = cpu {
        // O tempo de cpu cobre também as cópias do estado inicial, fora do tempo medido.
        let share = 100.0 * cpu.as_secs_f64() / wall.as_secs_f64();
        rates(
            &format!("tempo de cpu ({share:.0}% da cpu)"),
            games,
            cpu / n,
        );
    }
    if !games.iter().all(|p| p.complete) {
        let done = games.iter().filter(|p| p.complete).count();
        println!(
            "partidas/s e rodadas/s: só com as partidas completas ({done} de {} agora)",
            games.len()
        );
    }
    Ok(())
}

/// Média e máximo, em ns.
fn summary(name: &str, v: &[Duration]) {
    if v.is_empty() {
        println!("{name}: nenhum caso");
        return;
    }
    let mean = v.iter().sum::<Duration>().as_nanos() / v.len() as u128;
    let max = v.iter().max().map_or(0, Duration::as_nanos);
    println!(
        "{name}: média {mean} ns, máximo {max} ns, {} casos",
        v.len()
    );
}

/// Conta bytes e blocos pedidos ao alocador, só enquanto `COUNTING` está ligado (no `--diag`):
/// fora dele, o custo é uma leitura de flag por alocação.
struct CountingAlloc;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOC_BYTES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_BLOCKS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Relaxed) {
            ALLOC_BYTES.fetch_add(layout.size(), Relaxed);
            ALLOC_BLOCKS.fetch_add(1, Relaxed);
        }
        // SAFETY: repassa ao alocador do sistema o mesmo pedido, com o mesmo contrato.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` veio de `System.alloc` com este `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

/// Roda `f` contando bytes e blocos pedidos ao alocador.
fn counted<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
    ALLOC_BYTES.store(0, Relaxed);
    ALLOC_BLOCKS.store(0, Relaxed);
    COUNTING.store(true, Relaxed);
    let out = f();
    COUNTING.store(false, Relaxed);
    (out, ALLOC_BYTES.load(Relaxed), ALLOC_BLOCKS.load(Relaxed))
}

/// Blocos e bytes que a cópia de cada campo do estado pede ao alocador (campo vazio não pede).
fn field_heap(st: &State) -> Vec<(&'static str, usize, usize)> {
    macro_rules! fields {
        ($($name:literal => $e:expr),* $(,)?) => {
            vec![$({
                let (v, bytes, n) = counted(|| $e);
                drop(black_box(v));
                ($name, n, bytes)
            }),*]
        };
    }
    fields![
        "waves" => st.waves.clone(),
        "battle_zones" => st.battle_zones.clone(),
        "entities" => st.entities.clone(),
        "pos" => st.pos.clone(),
        "occupant" => st.occupant.clone(),
        "heroes" => st.heroes.clone(),
        "cards" => st.cards.clone(),
        "minions" => st.minions.clone(),
        "token_pool" => st.token_pool.clone(),
        "last_turn_positions" => st.last_turn_positions.clone(),
        "stack" => st.stack.clone(),
        "ctx" => st.ctx.clone(),
        "request" => st.request.clone(),
        "pending_inputs" => st.pending_inputs.clone(),
        "unresolved" => st.unresolved.clone(),
        "active_effects" => st.active_effects.clone(),
        "heroes_defeated_this_round" => st.heroes_defeated_this_round.clone(),
        "card_guess" => st.card_guess.clone(),
        "pending_upgrades" => st.pending_upgrades.clone(),
        "upgrade_reveal" => st.upgrade_reveal.clone(),
        "events" => st.events.clone(),
    ]
}

/// Custo de copiar o estado, de listar as opções e de aplicar uma decisão, em cada ponto de
/// decisão de cada partida.
fn diagnose(games: &[Prepared]) -> Result<(), String> {
    let (mut copy, mut list, mut apply_t) = (Vec::new(), Vec::new(), Vec::new());
    let (mut heap, mut blocks, mut heap_max, mut mismatched) = (0, 0, 0, 0);
    let (mut apply_bytes, mut apply_blocks) = (0, 0);
    let mut per_field: Vec<(&'static str, usize, usize)> = Vec::new();
    for p in games {
        let mut st = p.start.clone();
        for a in &p.answers {
            advance(&p.game, &mut st)?;
            // O heap do `State` é o que uma cópia pede ao alocador.
            let (twin, bytes, n) = counted(|| st.clone());
            (heap, blocks, heap_max) = (heap + bytes, blocks + n, heap_max.max(bytes));
            drop(twin);
            for (i, (name, n, bytes)) in field_heap(&st).into_iter().enumerate() {
                match per_field.get_mut(i) {
                    Some(f) => (f.1, f.2) = (f.1 + n, f.2 + bytes),
                    None => per_field.push((name, n, bytes)),
                }
            }
            // Alocações de uma decisão, numa cópia (contar não entra no tempo de aplicar).
            let mut trial = st.clone();
            let (r, bytes, n) = counted(|| {
                apply(&p.game, &mut trial, a)?;
                advance(&p.game, &mut trial)
            });
            r?;
            (apply_bytes, apply_blocks) = (apply_bytes + bytes, apply_blocks + n);
            let t0 = Instant::now();
            drop(black_box(st.clone()));
            copy.push(t0.elapsed());
            if let (Some(req), Answer::Input(_)) = (&st.request, a) {
                // Sem o pedido, o passo do topo roda de novo e o gera outra vez, numa cópia
                // (como o Python, que roda o passo do começo a cada resposta).
                let mut trial = st.clone();
                trial.request = None;
                let t0 = Instant::now();
                process_stack(&p.game, &mut trial);
                list.push(t0.elapsed());
                mismatched += usize::from(
                    trial
                        .request
                        .as_ref()
                        .is_none_or(|r| r.options.len() != req.options.len()),
                );
            }
            let t0 = Instant::now();
            apply(&p.game, &mut st, a)?;
            advance(&p.game, &mut st)?;
            apply_t.push(t0.elapsed());
        }
    }
    let points = copy.len().max(1);
    println!(
        "State: {} bytes no lugar; no heap, média {} bytes em {} blocos, máximo {heap_max} bytes",
        size_of::<State>(),
        heap / points,
        blocks / points
    );
    println!("heap por campo (média por ponto de decisão):");
    for (name, n, bytes) in &per_field {
        println!(
            "  {name}: {:.2} blocos, {:.0} bytes",
            *n as f64 / points as f64,
            *bytes as f64 / points as f64
        );
    }
    summary("copiar o estado (clonar e soltar)", &copy);
    summary("listar as opções (gerar o pedido de novo)", &list);
    summary(
        "aplicar uma decisão (até a próxima decisão, listagem dela incluída)",
        &apply_t,
    );
    println!(
        "alocações ao aplicar uma decisão: média {} blocos, {} bytes",
        apply_blocks / points,
        apply_bytes / points
    );
    if mismatched > 0 {
        println!("aviso: {mismatched} pedidos gerados de novo com outro número de opções");
    }
    Ok(())
}

/// As partidas gravadas, uma a uma: só uma fica em JSON na memória por vez.
fn read_records(path: &Path) -> Result<impl Iterator<Item = Result<Value, String>>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reader: Box<dyn BufRead> = if path.extension().is_some_and(|e| e == "gz") {
        Box::new(BufReader::new(flate2::read::GzDecoder::new(file)))
    } else {
        Box::new(BufReader::new(file))
    };
    let name = path.display().to_string();
    Ok(reader.lines().enumerate().map(move |(i, line)| {
        let line = line.map_err(|e| format!("{name}: linha {}: {e}", i + 1))?;
        serde_json::from_str(&line).map_err(|e| format!("{name}: linha {}: {e}", i + 1))
    }))
}

/// O pânico de "não portado" é o fim esperado da preparação: não suja a saída.
fn quiet_not_ported() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = info
            .payload()
            .downcast_ref::<String>()
            .map(String::as_str)
            .unwrap_or("");
        if !msg.starts_with("não portado") {
            default(info);
        }
    }));
}

fn main_inner() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (mut secs, mut diag, mut file) = (5.0, false, DEFAULT_FILE.to_string());
    let (mut events, mut mesa) = (false, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--diag" => diag = true,
            "--mesa" => mesa = true,
            "--events" => events = true,
            "--secs" => {
                secs = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or("--secs pede um número")?
            }
            _ if a.starts_with("--") => return Err(format!("opção desconhecida {a}")),
            _ => file = a,
        }
    }
    quiet_not_ported();
    let heroes = goa2::data::heroes().map_err(|e| e.to_string())?;
    let mut games = Vec::new();
    if mesa {
        for (p, line) in prepare_tables(&heroes)? {
            println!("{line}");
            games.push(p);
        }
        let decisions: usize = games.iter().map(|p| p.answers.len()).sum();
        println!(
            "mesas: {} partidas completas, {decisions} decisões",
            games.len()
        );
    } else {
        for rec in read_records(Path::new(&file))? {
            games.push(prepare(&heroes, &rec?)?);
        }
        let (covered, total): (usize, usize) = games
            .iter()
            .fold((0, 0), |(c, t), p| (c + p.answers.len(), t + p.total));
        for p in &games {
            println!(
                "semente {}: {} de {} decisões, rodada {} de {}; {}",
                p.seed,
                p.answers.len(),
                p.total,
                p.round,
                p.py_rounds,
                p.stop
            );
        }
        println!(
            "cobertura: {covered} de {total} decisões ({:.1}%), {} de {} partidas completas",
            100.0 * covered as f64 / total.max(1) as f64,
            games.iter().filter(|p| p.complete).count(),
            games.len()
        );
    }
    if diag {
        diagnose(&games)
    } else {
        measure(&games, secs, events)
    }
}

fn main() {
    if let Err(e) = main_inner() {
        eprintln!("régua: {e}");
        std::process::exit(1);
    }
}
