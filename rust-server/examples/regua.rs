//! Régua de velocidade, lado Rust: as partidas da régua do Python, lance a lance.
//!
//! O Rust não sorteia: refaz as respostas gravadas por `tools/regua/record_answers.py`, que são
//! as mesmas partidas que `tools/regua/python_random_games.py` mede. Fora do tempo medido, cada
//! partida é preparada uma vez: as respostas viram `Sel` do Rust, conferindo o tipo do pedido e
//! o número de opções; a partida para no primeiro "não portado". Na medição, o motor só aplica
//! as respostas preparadas, sem conferir nada.
//!
//! Uso (da raiz do repo; medição oficial em um núcleo, com a gêmea vazia):
//!   cargo build --release --example regua
//!   taskset -c 5 target/release/examples/regua [--secs 5] [--diag] [arquivo]
//!
//! `--diag` mede, em vez da régua, o custo de copiar o estado, de listar as opções e de aplicar
//! uma decisão, em cada ponto de decisão das partidas.

use goa2::board::Board;
use goa2::data::load_heroes;
use goa2::engine::{ReqKind, Sel, process_stack, submit_input};
use goa2::state::{CardId, Game, GameType, Phase, State, create_game};
use serde_json::{Value, json};
use std::hint::black_box;
use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::{Duration, Instant};

const DEFAULT_FILE: &str = "tests/fixtures/regua/arien-brogan.jsonl.gz";

/// Uma resposta já no tipo do Rust.
enum Answer {
    Commit(u8, CardId),
    Pass(u8),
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

/// `selection_value` do Python para uma opção do Rust.
fn sel_json(game: &Game, st: &State, s: &Sel) -> Value {
    match s {
        Sel::Action(a) => json!(a.name()),
        Sel::Entity(e) => json!(game.entity_py_id(&st.entities[*e as usize])),
        Sel::Card(c) => json!(game.cards[*c as usize].id),
        Sel::Hex(h) => json!({"q": h.q, "r": h.r, "s": h.s()}),
        Sel::Int(n) => json!(n),
        Sel::Tag(t) => json!(t),
    }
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

fn apply(game: &Game, st: &mut State, a: &Answer) {
    match a {
        Answer::Input(sel) => {
            submit_input(st, sel.clone());
            process_stack(game, st);
        }
        Answer::Commit(h, c) => {
            goa2::phases::commit_card(game, st, *h, *c);
            if st.phase != Phase::Planning {
                process_stack(game, st);
            }
        }
        Answer::Pass(h) => {
            goa2::phases::pass_turn(game, st, *h);
            if st.phase != Phase::Planning {
                process_stack(game, st);
            }
        }
    }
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
        .find(|o| sel_json(game, st, o) == *answer)
    {
        return Ok(Answer::Input(o.clone()));
    }
    if answer == "SKIP" && req.can_skip {
        return Ok(Answer::Input(Sel::Tag("SKIP")));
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
    let board = Board::load(&Path::new("data/maps").join(format!("{}.json", text(rec, "map")?)))?;
    let game_type = if text(rec, "game_type")? == "QUICK" {
        GameType::Quick
    } else {
        GameType::Long
    };
    let (red, blue) = (names(rec, "red")?, names(rec, "blue")?);
    let red: Vec<&str> = red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = blue.iter().map(String::as_str).collect();
    let (game, start) = create_game(board, heroes, &red, &blue, game_type, seed as u128)?;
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
            apply(&game, &mut st, &a);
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
            if st.phase != Phase::GameOver
                || json!(winner) != rec["winner"]
                || u64::from(st.round) != py_rounds
            {
                return Err(format!(
                    "semente {seed}: fim diferente: rust {:?} {winner:?} rodada {}, python {} rodada {py_rounds}",
                    st.phase, st.round, rec["winner"]
                ));
            }
            complete = true;
            stop = "fim da partida igual".into();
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

/// O caminho medido: só o motor, aplicando as respostas preparadas.
fn run(p: &Prepared, st: &mut State) -> Result<(), String> {
    for a in &p.answers {
        advance(&p.game, st)?;
        apply(&p.game, st, a);
    }
    if p.complete {
        advance(&p.game, st)?;
    }
    Ok(())
}

fn measure(games: &[Prepared], secs: f64) -> Result<(), String> {
    let decisions: usize = games.iter().map(|p| p.answers.len()).sum();
    let (mut passes, mut total) = (0u32, Duration::ZERO);
    let (mut best, mut worst) = (Duration::MAX, Duration::ZERO);
    while total.as_secs_f64() < secs {
        let mut pass = Duration::ZERO;
        for p in games {
            let mut st = p.start.clone();
            let t0 = Instant::now();
            run(p, &mut st)?;
            pass += t0.elapsed();
            black_box(&st);
        }
        passes += 1;
        total += pass;
        best = best.min(pass);
        worst = worst.max(pass);
    }
    let rate = |n: f64, d: Duration| n / d.as_secs_f64();
    let n = decisions as f64;
    println!(
        "{passes} passadas em {:.2} s: {:.0} decisões/s (melhor passada {:.0}, pior {:.0})",
        total.as_secs_f64(),
        rate(n * passes as f64, total),
        rate(n, best),
        rate(n, worst)
    );
    if games.iter().all(|p| p.complete) {
        let rounds: f64 = games.iter().map(|p| f64::from(p.round)).sum();
        let per_pass = total.as_secs_f64() / passes as f64;
        println!(
            "{:.3} partidas/s, {:.1} rodadas/s",
            games.len() as f64 / per_pass,
            rounds / per_pass
        );
    } else {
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

/// Bytes no heap das listas do estado (aproximado: não desce nos passos da pilha nem nos efeitos).
fn heap_bytes(st: &State) -> usize {
    use std::mem::size_of_val;
    let v = |n: usize, one: usize| n * one;
    v(st.waves.capacity(), 1)
        + v(
            st.battle_zones.capacity(),
            size_of_val(&st.battle_zones.first()),
        )
        + v(st.entities.capacity(), size_of::<goa2::state::Entity>())
        + v(
            st.pos.capacity() + st.occupant.capacity() + st.last_turn_positions.capacity(),
            size_of::<Option<u16>>(),
        )
        + st.heroes
            .iter()
            .map(|h| {
                2 * (h.hand.capacity() + h.discard.capacity() + 2 * h.played.capacity())
                    + 2 * h.items.capacity()
            })
            .sum::<usize>()
        + v(st.heroes.capacity(), size_of::<goa2::state::HeroState>())
        + v(st.cards.capacity(), size_of::<goa2::state::CardInst>())
        + 2 * (st.minions[0].capacity() + st.minions[1].capacity())
        + st.token_pool
            .iter()
            .map(|t| 2 * t.capacity() + size_of::<Vec<u16>>())
            .sum::<usize>()
        + v(st.stack.capacity(), size_of::<goa2::engine::Frame>())
        + v(
            st.active_effects.capacity(),
            size_of::<goa2::state::ActiveEffect>(),
        )
}

/// Custo de copiar o estado, de listar as opções e de aplicar uma decisão, em cada ponto de
/// decisão de cada partida.
fn diagnose(games: &[Prepared]) -> Result<(), String> {
    let (mut copy, mut list, mut apply_t) = (Vec::new(), Vec::new(), Vec::new());
    let (mut heap_max, mut mismatched) = (0, 0);
    for p in games {
        let mut st = p.start.clone();
        for a in &p.answers {
            advance(&p.game, &mut st)?;
            heap_max = heap_max.max(heap_bytes(&st));
            let t0 = Instant::now();
            drop(black_box(st.clone()));
            copy.push(t0.elapsed());
            if let (Some(req), Answer::Input(_)) = (&st.request, a) {
                // O passo do topo gera o pedido de novo, numa cópia (como o Python, que roda o
                // passo do começo a cada resposta).
                let mut trial = st.clone();
                let mut frame = trial.stack.pop().ok_or("pedido sem passo na pilha")?;
                let t0 = Instant::now();
                let r = frame.step.resolve(&mut frame.base, &p.game, &mut trial);
                list.push(t0.elapsed());
                mismatched += usize::from(
                    r.request
                        .is_none_or(|r| r.options.len() != req.options.len()),
                );
            }
            let t0 = Instant::now();
            apply(&p.game, &mut st, a);
            advance(&p.game, &mut st)?;
            apply_t.push(t0.elapsed());
        }
    }
    println!(
        "State: {} bytes no lugar, até {heap_max} bytes no heap (aproximado)",
        size_of::<State>()
    );
    summary("copiar o estado (clonar e soltar)", &copy);
    summary("listar as opções (gerar o pedido de novo)", &list);
    summary(
        "aplicar uma decisão (até a próxima decisão, listagem dela incluída)",
        &apply_t,
    );
    if mismatched > 0 {
        println!("aviso: {mismatched} pedidos gerados de novo com outro número de opções");
    }
    Ok(())
}

fn read_records(path: &Path) -> Result<Vec<Value>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let reader: Box<dyn BufRead> = if path.extension().is_some_and(|e| e == "gz") {
        Box::new(BufReader::new(flate2::read::GzDecoder::new(file)))
    } else {
        Box::new(BufReader::new(file))
    };
    reader
        .lines()
        .enumerate()
        .map(|(i, line)| {
            let line = line.map_err(|e| format!("{}: linha {}: {e}", path.display(), i + 1))?;
            serde_json::from_str(&line)
                .map_err(|e| format!("{}: linha {}: {e}", path.display(), i + 1))
        })
        .collect()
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
    while let Some(a) = args.next() {
        match a.as_str() {
            "--diag" => diag = true,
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
    let heroes = load_heroes(Path::new("data/heroes.json"))?;
    let mut games = Vec::new();
    for rec in read_records(Path::new(&file))? {
        games.push(prepare(&heroes, &rec)?);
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
    if diag {
        diagnose(&games)
    } else {
        measure(&games, secs)
    }
}

fn main() {
    if let Err(e) = main_inner() {
        eprintln!("régua: {e}");
        std::process::exit(1);
    }
}
