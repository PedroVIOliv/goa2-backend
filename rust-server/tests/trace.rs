//! Conferência de regras pelas partidas gravadas do Python (`tools/conferencia/trace_games.py`).
//!
//! Cada partida é refeita decisão a decisão, com as mesmas escolhas. Diferença no resumo do
//! estado ou nas opções oferecidas é falha. Trecho ainda não portado encerra aquela partida
//! sem falhar e entra no relatório: é a fronteira da construção.

use goa2::board::Board;
use goa2::data::{HeroDef, load_heroes};
use goa2::engine::{Player, Sel, process_stack, submit_input};
use goa2::state::{Game, GameType, Phase, State, create_game, digest};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

fn traces() -> Vec<(String, Value)> {
    let mut paths: Vec<_> = std::fs::read_dir("tests/fixtures/traces").unwrap().map(|e| e.unwrap().path()).collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let file = std::fs::File::open(&path).unwrap();
        for line in BufReader::new(flate2::read::GzDecoder::new(file)).lines() {
            out.push((path.file_name().unwrap().to_string_lossy().into_owned(), serde_json::from_str(&line.unwrap()).unwrap()));
        }
    }
    out
}

fn new_game(heroes: &[HeroDef], head: &Value) -> (Game, State) {
    let names = |k: &str| -> Vec<String> { head[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().into()).collect() };
    let (red, blue) = (names("red"), names("blue"));
    let board = Board::load(&Path::new("data/maps").join(format!("{}.json", head["map"].as_str().unwrap()))).unwrap();
    let game_type = if head["game_type"] == "QUICK" { GameType::Quick } else { GameType::Long };
    create_game(
        board,
        heroes,
        &red.iter().map(String::as_str).collect::<Vec<_>>(),
        &blue.iter().map(String::as_str).collect::<Vec<_>>(),
        game_type,
        head["seed"].as_u64().unwrap() as u128,
    )
    .unwrap()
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

fn canon(v: &Value) -> String {
    // Igual ao json.dumps(sort_keys=True, separators=(",", ":")) do gravador.
    match v {
        Value::Object(m) => {
            let mut keys: Vec<_> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys.iter().map(|k| format!("{}:{}", Value::String((*k).clone()), canon(&m[*k]))).collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(canon).collect::<Vec<_>>().join(",")),
        _ => v.to_string(),
    }
}

/// Refaz uma partida; devolve quantas decisões concordaram e onde parou.
fn replay(game: &Game, st: &mut State, decisions: &[Value]) -> Result<(usize, String), String> {
    for (i, d) in decisions.iter().enumerate() {
        let step = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
            while st.phase != Phase::Planning && st.request.is_none() && st.phase != Phase::GameOver {
                if st.stack.is_empty() {
                    return Err("pilha vazia sem decisão".into());
                }
                process_stack(game, st);
            }
            let got = digest(game, st);
            if got != d["state"] {
                return Err(format!("resumo diferente\n  rust:   {got}\n  python: {}", d["state"]));
            }
            if d["kind"] == "planning" {
                if st.phase != Phase::Planning {
                    return Err(format!("python planeja, rust está em {:?}", st.phase));
                }
                let hid = d["hero"].as_str().unwrap();
                let h = game.heroes.iter().position(|g| g.id == hid).unwrap() as u8;
                let mut hand: Vec<String> = st.heroes[h as usize].hand.iter().map(|c| game.cards[*c as usize].id.clone()).collect();
                hand.sort();
                if json!(hand) != d["options"] {
                    return Err(format!("mão diferente: {hand:?} × {}", d["options"]));
                }
                let before = st.phase;
                match d["answer"].as_str() {
                    None => goa2::phases::pass_turn(game, st, h),
                    Some(cid) => {
                        let c = st.heroes[h as usize].hand.iter().copied().find(|c| game.cards[*c as usize].id == cid).unwrap();
                        goa2::phases::commit_card(game, st, h, c);
                    }
                }
                if st.phase != before {
                    process_stack(game, st);
                }
                return Ok(());
            }
            let Some(req) = st.request.clone() else {
                return Err(format!("python pede {} e o rust não tem pedido", d["type"]));
            };
            let player = match req.player {
                Player::Hero(h) => game.heroes[h as usize].id.clone(),
                Player::Team(t) => format!("team:{}", t.name()),
            };
            let mut options: Vec<(String, Sel)> = req.options.iter().map(|o| (canon(&sel_json(game, st, o)), o.clone())).collect();
            options.sort_by(|a, b| a.0.cmp(&b.0));
            let want: Vec<String> = d["options"].as_array().unwrap().iter().map(canon).collect();
            let got_req = (req.kind.name(), player.as_str(), req.can_skip, options.iter().map(|o| o.0.clone()).collect::<Vec<_>>());
            let want_req = (d["type"].as_str().unwrap(), d["player"].as_str().unwrap(), d["can_skip"].as_bool().unwrap(), want);
            if got_req != want_req {
                return Err(format!("pedido diferente\n  rust:   {got_req:?}\n  python: {want_req:?}"));
            }
            let answer = canon(&d["answer"]);
            let sel = match options.iter().find(|o| o.0 == answer) {
                Some(o) => o.1.clone(),
                None if d["answer"] == "SKIP" => goa2::not_ported!("resposta SKIP"),
                None => return Err(format!("resposta {answer} fora das opções")),
            };
            submit_input(st, sel);
            process_stack(game, st);
            Ok(())
        }));
        match step {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(format!("decisão {i}: {e}")),
            Err(panic) => {
                let msg = panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                if msg.starts_with("não portado") {
                    return Ok((i, msg));
                }
                return Err(format!("decisão {i}: pânico: {msg}"));
            }
        }
    }
    Ok((decisions.len(), "fim da partida".into()))
}

#[test]
fn initial_state_matches_the_reference() {
    let heroes = load_heroes(Path::new("data/heroes.json")).unwrap();
    let all = traces();
    assert!(!all.is_empty());
    for (file, g) in &all {
        let (game, st) = new_game(&heroes, &g["game"]);
        assert_eq!(digest(&game, &st), g["game"]["initial"], "{file} semente {}", g["game"]["seed"]);
    }
}

#[test]
fn games_follow_the_reference() {
    let heroes = load_heroes(Path::new("data/heroes.json")).unwrap();
    let mut report = Vec::new();
    let mut failures = Vec::new();
    for (file, g) in traces() {
        let decisions = g["decisions"].as_array().unwrap();
        if decisions.is_empty() {
            continue;
        }
        let (game, mut st) = new_game(&heroes, &g["game"]);
        let seed = &g["game"]["seed"];
        match replay(&game, &mut st, decisions) {
            Ok((n, stop)) => report.push(format!("{file} semente {seed}: {n} de {} decisões; {stop}", decisions.len())),
            Err(e) => failures.push(format!("{file} semente {seed}: {e}")),
        }
    }
    println!("{}", report.join("\n"));
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
