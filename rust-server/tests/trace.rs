//! Conferência de regras e do contrato pelas partidas gravadas do Python
//! (`tools/conferencia/trace_games.py`).
//!
//! Cada partida é refeita decisão a decisão, com as mesmas escolhas. Em cada decisão compara:
//! - as regras: o resumo do estado e o que foi oferecido (tipo, quem responde, pode pular e o
//!   conjunto das opções). Diferença é falha;
//! - o contrato: os eventos emitidos desde a decisão anterior (completos e na ordem) e o pedido
//!   inteiro como o frontend o recebe (texto, campos e as opções na ordem do Python). Diferença
//!   é falha quando todos os heróis da partida estão prontos (`effects::hero_is_ready`); senão
//!   entra no relatório.
//!
//! Trecho ainda não portado encerra aquela partida sem falhar e entra no relatório: é a
//! fronteira da construção.
//!
//! Além do replay desde o começo, cada ponto de retomada gravado (começo de turno, fim do
//! turno 4) é carregado (`goa2::snapshot`) e refeito até o ponto seguinte: assim um efeito
//! não portado na rodada 1 não esconde o resto da partida.
//!
//! As partidas são lidas uma por vez: só uma fica na memória.

use goa2::board::Board;
use goa2::data::HeroDef;
use goa2::engine::{Choice, Player, ReqKind, Sel, process_stack, submit_input};
use goa2::state::{Game, GameType, Phase, State, create_game, digest};
use goa2::wire::{Events, event_json, request_json, selection_json};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Once;

/// As partidas gravadas, uma por vez: (arquivo, partida). Com `TRACE=rowenna` no ambiente, só
/// os arquivos com esse texto no nome: é o ciclo de quem porta um herói. `TRACE_DIR=pasta` lê
/// outra pasta (as candidatas de `gravar_cobertura.py --salvar-todas`), para caçar divergência.
fn traces() -> impl Iterator<Item = (String, Value)> {
    let only = std::env::var("TRACE").unwrap_or_default();
    let dir = std::env::var("TRACE_DIR").unwrap_or_else(|_| "tests/fixtures/traces".into());
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().contains(&only))
        .collect();
    paths.sort();
    paths.into_iter().flat_map(|path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let file = std::fs::File::open(&path).unwrap();
        BufReader::new(flate2::read::GzDecoder::new(file))
            .lines()
            .map(move |line| (name.clone(), serde_json::from_str(&line.unwrap()).unwrap()))
    })
}

fn new_game(heroes: &[HeroDef], head: &Value) -> (Game, State) {
    let names = |k: &str| -> Vec<String> {
        head[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into())
            .collect()
    };
    let (red, blue) = (names("red"), names("blue"));
    let board = Board::builtin(head["map"].as_str().unwrap()).unwrap();
    let game_type = if head["game_type"] == "QUICK" {
        GameType::Quick
    } else {
        GameType::Long
    };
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

fn canon(v: &Value) -> String {
    // Igual ao json.dumps(sort_keys=True, separators=(",", ":")) do gravador.
    match v {
        Value::Object(m) => {
            let mut keys: Vec<_> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .iter()
                .map(|k| format!("{}:{}", Value::String((*k).clone()), canon(&m[*k])))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(canon).collect::<Vec<_>>().join(",")),
        _ => v.to_string(),
    }
}

/// Roda a pilha até a próxima decisão (pedido em aberto ou planejamento).
fn advance(game: &Game, st: &mut State) -> Result<(), String> {
    while st.phase != Phase::Planning && st.request.is_none() && st.phase != Phase::GameOver {
        if st.stack.is_empty() {
            return Err("pilha vazia sem decisão".into());
        }
        process_stack(game, st);
    }
    Ok(())
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// O pânico de "não portado" é o fim esperado de um trecho: não suja a saída.
fn quiet_not_ported() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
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
    });
}

/// A conferência do contrato (eventos e pedidos) de uma partida.
struct Contract {
    /// Todos os heróis da partida estão prontos: diferença é falha.
    strict: bool,
    /// Comparações que bateram e que não bateram.
    same: usize,
    different: usize,
    /// A primeira diferença, para o relatório.
    first: Option<String>,
}

impl Contract {
    fn differs(&mut self, what: String) -> Result<(), String> {
        if self.strict {
            return Err(what);
        }
        self.different += 1;
        self.first.get_or_insert(what);
        Ok(())
    }

    /// Os eventos emitidos desde a comparação anterior contra os gravados. `whole` falso: o
    /// replay começou num ponto de retomada, e os eventos de antes dele ficaram de fora; o que
    /// o Rust emitiu tem de ser o fim da lista gravada.
    fn events(
        &mut self,
        game: &Game,
        st: &mut State,
        want: &Value,
        whole: bool,
    ) -> Result<(), String> {
        let got: Vec<Value> = st
            .take_events()
            .iter()
            .map(|e| event_json(game, st, e))
            .collect();
        // Partida gravada antes de os eventos entrarem no gravador.
        let Some(want) = want.as_array() else {
            return Ok(());
        };
        if got == *want || (!whole && want.ends_with(&got)) {
            self.same += 1;
            return Ok(());
        }
        self.differs(format!(
            "eventos diferentes\n  rust:   {}\n  python: {}",
            json!(got),
            json!(want)
        ))
    }

    /// O pedido como o frontend o recebe contra o `to_dict()` gravado.
    fn request(&mut self, game: &Game, st: &State, want: &Value) -> Result<(), String> {
        if want.is_null() {
            return Ok(());
        }
        let got = request_json(game, st, st.request.as_ref().unwrap());
        if got == *want {
            self.same += 1;
            return Ok(());
        }
        self.differs(format!(
            "pedido (JSON) diferente\n  rust:   {got}\n  python: {want}"
        ))
    }

    fn summary(&self) -> String {
        match &self.first {
            None => format!("contrato igual em {} comparações", self.same),
            Some(first) => format!(
                "contrato: {} iguais, {} diferentes; a primeira: {}",
                self.same,
                self.different,
                first
                    .replace('\n', " ")
                    .chars()
                    .take(400)
                    .collect::<String>()
            ),
        }
    }
}

/// Refaz decisões gravadas; devolve quantas concordaram e onde parou. `first` é o número
/// da primeira delas na partida (para as mensagens). `whole`: o replay vem desde o começo da
/// partida (os eventos da primeira decisão estão inteiros).
fn replay(
    game: &Game,
    st: &mut State,
    decisions: &[Value],
    first: usize,
    contract: &mut Contract,
    mut whole: bool,
) -> Result<(usize, String), String> {
    for (i, d) in decisions.iter().enumerate() {
        // A decisão concordou (resumo e ofertas) e foi respondida; um "não portado" depois
        // disso ainda a conta.
        let mut agreed = false;
        let step = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
            advance(game, st)?;
            let got = digest(game, st);
            if got != d["state"] {
                return Err(format!(
                    "resumo diferente\n  rust:   {got}\n  python: {}",
                    d["state"]
                ));
            }
            contract.events(game, st, &d["events"], whole)?;
            whole = true;
            if d["kind"] == "planning" {
                if st.phase != Phase::Planning {
                    return Err(format!("python planeja, rust está em {:?}", st.phase));
                }
                let hid = d["hero"].as_str().unwrap();
                let h = game.heroes.iter().position(|g| g.id == hid).unwrap() as u8;
                let mut hand: Vec<String> = st.heroes[h as usize]
                    .hand
                    .iter()
                    .map(|c| game.cards[*c as usize].id.clone())
                    .collect();
                hand.sort();
                if json!(hand) != d["options"] {
                    return Err(format!("mão diferente: {hand:?} × {}", d["options"]));
                }
                agreed = true;
                let before = st.phase;
                match d["answer"].as_str() {
                    None => goa2::phases::pass_turn(game, st, h).map_err(|e| e.to_string())?,
                    Some(cid) => {
                        let c = st.heroes[h as usize]
                            .hand
                            .iter()
                            .copied()
                            .find(|c| game.cards[*c as usize].id == cid)
                            .unwrap();
                        goa2::phases::commit_card(game, st, h, c).map_err(|e| e.to_string())?;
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
                Player::Simultaneous => "simultaneous".into(),
            };
            if req.kind == ReqKind::UpgradePhase {
                // O gravador escreve [[herói, pares ordenados]]; o Rust oferece as cartas dos
                // pares em sequência, par a par.
                let mut by_hero: std::collections::BTreeMap<String, Vec<Vec<String>>> =
                    Default::default();
                for pair in req.options.chunks(2) {
                    let ids = |s: &Sel| match s {
                        Sel::Card(c) => (*c, game.cards[*c as usize].id.clone()),
                        _ => panic!("opção de upgrade sem carta"),
                    };
                    let (c0, id0) = ids(&pair[0]);
                    let mut ids = vec![id0, ids(&pair[1]).1];
                    ids.sort();
                    let h = game.card_owner(c0).unwrap();
                    by_hero
                        .entry(game.heroes[h as usize].id.clone())
                        .or_default()
                        .push(ids);
                }
                let got: Value = by_hero
                    .into_iter()
                    .map(|(h, mut pairs)| {
                        pairs.sort();
                        json!([h, pairs])
                    })
                    .collect();
                if (req.kind.name(), player.as_str(), &got)
                    != (
                        d["type"].as_str().unwrap(),
                        d["player"].as_str().unwrap(),
                        &d["options"],
                    )
                {
                    return Err(format!(
                        "pedido de upgrade diferente\n  rust:   {player} {got}\n  python: {} {}",
                        d["player"], d["options"]
                    ));
                }
                contract.request(game, st, &d["request"])?;
                let cid = d["answer"]["card_id"]
                    .as_str()
                    .ok_or("upgrade sem resposta")?;
                let sel = *req
                    .options
                    .iter()
                    .find(|o| matches!(o, Sel::Card(c) if game.cards[*c as usize].id == cid))
                    .unwrap();
                agreed = true;
                submit_input(st, sel).map_err(|e| e.to_string())?;
                process_stack(game, st);
                return Ok(());
            }
            // As regras: o conjunto das opções (em ordem canônica, como o gravador as escreve).
            let mut options: Vec<(String, Sel)> = req
                .options
                .iter()
                .map(|o| (canon(&selection_json(game, st, o)), *o))
                .collect();
            options.sort_by(|a, b| a.0.cmp(&b.0));
            let want: Vec<String> = d["options"].as_array().unwrap().iter().map(canon).collect();
            let got_req = (
                req.kind.name(),
                player.as_str(),
                req.can_skip,
                options.iter().map(|o| o.0.clone()).collect::<Vec<_>>(),
            );
            let want_req = (
                d["type"].as_str().unwrap(),
                d["player"].as_str().unwrap(),
                d["can_skip"].as_bool().unwrap(),
                want,
            );
            if got_req != want_req {
                return Err(format!(
                    "pedido diferente\n  rust:   {got_req:?}\n  python: {want_req:?}"
                ));
            }
            // O contrato: o pedido inteiro, com o texto e as opções na ordem do Python.
            contract.request(game, st, &d["request"])?;
            let answer = canon(&d["answer"]);
            let sel = match options.iter().find(|o| o.0 == answer) {
                Some(o) => o.1,
                None if d["answer"] == "SKIP" && req.can_skip => Sel::Choice(Choice::Skip),
                None if d["answer"] == "DONE" && req.can_skip => Sel::Choice(Choice::Done),
                None => return Err(format!("resposta {answer} fora das opções")),
            };
            agreed = true;
            submit_input(st, sel).map_err(|e| e.to_string())?;
            process_stack(game, st);
            Ok(())
        }));
        match step {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(format!("decisão {}: {e}", first + i)),
            Err(panic) => {
                let msg = panic_message(panic);
                if msg.starts_with("não portado") {
                    return Ok((i + agreed as usize, msg));
                }
                return Err(format!("decisão {}: pânico: {msg}", first + i));
            }
        }
    }
    Ok((decisions.len(), "fim da partida".into()))
}

/// Compara dois estados por inteiro (o `Debug`), apontando a primeira linha diferente.
fn same_state(got: &State, want: &State) -> Result<(), String> {
    let (a, b) = (format!("{got:#?}"), format!("{want:#?}"));
    if a == b {
        return Ok(());
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let i = a
        .iter()
        .zip(&b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let context = |v: &[&str]| v[i.saturating_sub(8)..(i + 3).min(v.len())].join("\n");
    Err(format!(
        "estado diferente na linha {i}\n--- rust:\n{}\n--- foto:\n{}",
        context(&a),
        context(&b)
    ))
}

fn point_name(p: &Value) -> String {
    match p["point"].as_str().unwrap() {
        "end_phase" => format!("rodada {} (fim do turno 4)", p["round"]),
        _ => format!("rodada {} turno {}", p["round"], p["turn"]),
    }
}

/// Roda até o fim da partida (ou até o ponto seguinte), tratando o "não portado".
fn finish(game: &Game, st: &mut State) -> Result<Option<String>, String> {
    match catch_unwind(AssertUnwindSafe(|| {
        if st.phase == Phase::GameOver {
            Ok(())
        } else {
            advance(game, st)
        }
    })) {
        Ok(r) => r.map(|()| None),
        Err(panic) => {
            let msg = panic_message(panic);
            if msg.starts_with("não portado") {
                Ok(Some(msg))
            } else {
                Err(format!("pânico: {msg}"))
            }
        }
    }
}

/// Refaz um trecho: do ponto `p` até o próximo ponto (ou até o fim da partida). Ao chegar a
/// um começo de turno, onde o Rust para sozinho, confere o estado inteiro contra a foto; ao
/// chegar ao fim da partida, o vencedor, o resumo final e os eventos do fim.
fn segment(
    game: &Game,
    p: &Value,
    next: Option<&Value>,
    decisions: &[Value],
    end_of_game: &Value,
    contract: &mut Contract,
) -> Result<String, String> {
    let mut st = match goa2::snapshot::load(game, p) {
        Ok(st) => st,
        Err(why) => return Ok(format!("pulado: {why}")),
    };
    if digest(game, &st) != p["digest"] {
        return Err(format!(
            "foto carregada com resumo diferente\n  rust:   {}\n  python: {}",
            digest(game, &st),
            p["digest"]
        ));
    }
    st.events = Events::on();
    let start = p["decision"].as_u64().unwrap() as usize;
    let end = next.map_or(decisions.len(), |n| {
        n["decision"].as_u64().unwrap() as usize
    });
    if p["point"] == "end_phase"
        && let Err(panic) = catch_unwind(AssertUnwindSafe(|| {
            goa2::phases::start_end_phase(game, &mut st)
        }))
    {
        let msg = panic_message(panic);
        if msg.starts_with("não portado") {
            return Ok(format!("0 de {} decisões; {msg}", end - start));
        }
        return Err(format!("start_end_phase: pânico: {msg}"));
    }
    let (n, stop) = replay(
        game,
        &mut st,
        &decisions[start..end],
        start,
        contract,
        false,
    )?;
    // Um "não portado" ao processar a resposta da última decisão do trecho também encerra o
    // trecho: o passo que entrou em pânico já saiu da pilha e o estado não vale mais.
    if n < end - start || stop.starts_with("não portado") {
        return Ok(format!("{n} de {} decisões; {stop}", end - start));
    }
    if next.is_some_and(|x| x["point"] == "end_phase") {
        return Ok(format!("{n} de {n} decisões; chegou ao ponto seguinte"));
    }
    if let Some(msg) =
        finish(game, &mut st).map_err(|e| format!("a caminho do ponto seguinte: {e}"))?
    {
        return Ok(format!(
            "{n} de {n} decisões; {msg} (antes do ponto seguinte)"
        ));
    }
    let Some(next) = next else {
        let winner = st.winner.map(|t| t.name());
        if st.phase != Phase::GameOver
            || json!(winner) != end_of_game["winner"]
            || digest(game, &st) != end_of_game["final"]
        {
            return Err(format!(
                "fim da partida diferente\n  rust:   {:?} {winner:?} {}\n  python: {} {}",
                st.phase,
                digest(game, &st),
                end_of_game["winner"],
                end_of_game["final"]
            ));
        }
        contract
            .events(game, &mut st, &end_of_game["events"], n > 0)
            .map_err(|e| format!("no fim da partida: {e}"))?;
        return Ok(format!(
            "{n} de {n} decisões; fim da partida igual (vencedor {})",
            end_of_game["winner"]
        ));
    };
    // Os eventos ficam fora da comparação: a foto não os tem.
    st.events = Events::default();
    match goa2::snapshot::load(game, next) {
        Ok(want) => same_state(&st, &want).map_err(|e| format!("no ponto seguinte: {e}"))?,
        Err(_) if digest(game, &st) != next["digest"] => {
            return Err("no ponto seguinte: resumo diferente".into());
        }
        Err(_) => {}
    }
    Ok(format!(
        "{n} de {n} decisões; chegou ao ponto seguinte, estado igual"
    ))
}

#[test]
fn games_follow_the_reference() {
    quiet_not_ported();
    let heroes = goa2::data::heroes().unwrap();
    let ready = |name: &Value| {
        let def = heroes.iter().find(|h| h.name == name.as_str().unwrap());
        def.is_some_and(|h| goa2::effects::hero_is_ready(h).unwrap())
    };
    let mut report = Vec::new();
    let mut failures = Vec::new();
    let (mut games, mut compared) = (0, 0);
    for (file, g) in traces() {
        games += 1;
        let head = &g["game"];
        let seed = &head["seed"];
        let (game, mut st) = new_game(&heroes, head);
        // A criação: o resumo, e a foto do começo carrega no mesmo estado que `create_game`.
        if digest(&game, &st) != head["initial"] {
            failures.push(format!(
                "{file} semente {seed}: criação com resumo diferente"
            ));
            continue;
        }
        let loaded = goa2::snapshot::load(&game, &g["points"][0]).unwrap();
        if let Err(e) = same_state(&loaded, &st) {
            failures.push(format!("{file} semente {seed}: foto inicial: {e}"));
            continue;
        }
        let decisions = g["decisions"].as_array().unwrap();
        if decisions.is_empty() {
            continue;
        }
        let players = head["red"].as_array().unwrap().iter();
        let mut contract = Contract {
            strict: players.chain(head["blue"].as_array().unwrap()).all(ready),
            same: 0,
            different: 0,
            first: None,
        };
        st.events = Events::on();
        match replay(&game, &mut st, decisions, 0, &mut contract, true) {
            Ok((n, stop)) => {
                // Herói pronto não chega a um `not_ported!`: parar antes do fim é falha.
                if contract.strict && stop != "fim da partida" {
                    failures.push(format!(
                        "{file} semente {seed}: partida de heróis prontos parou em {n} de {} decisões: {stop}",
                        decisions.len()
                    ));
                }
                let mut line = format!(
                    "{file} semente {seed}: {n} de {} decisões; {stop}",
                    decisions.len()
                );
                // A partida inteira: os eventos de depois da última decisão.
                if stop == "fim da partida" {
                    let end = finish(&game, &mut st).and_then(|stopped| match stopped {
                        Some(msg) => Ok(format!("; {msg}")),
                        None => contract
                            .events(&game, &mut st, &g["end"]["events"], true)
                            .map(|()| String::new()),
                    });
                    match end {
                        Ok(more) => line += &more,
                        Err(e) => failures.push(format!("{file} semente {seed}: no fim: {e}")),
                    }
                }
                report.push(format!("{line}; {}", contract.summary()));
            }
            Err(e) => failures.push(format!("{file} semente {seed}: {e}")),
        }
        compared += contract.same;
        // Trecho a trecho, a partir de cada ponto de retomada.
        let points = g["points"].as_array().unwrap();
        let (mut reached, mut skipped) = (0, 0);
        for (i, p) in points.iter().enumerate() {
            let name = format!("{file} semente {seed} trecho {i}, {}", point_name(p));
            match segment(
                &game,
                p,
                points.get(i + 1),
                decisions,
                &g["end"],
                &mut contract,
            ) {
                Ok(line) => {
                    if contract.strict && line.contains("não portado") {
                        failures.push(format!(
                            "{name}: heróis prontos chegaram a um não portado: {line}"
                        ));
                    }
                    reached += (line.contains("chegou ao ponto seguinte")
                        || line.contains("fim da partida igual"))
                        as usize;
                    skipped += line.starts_with("pulado") as usize;
                    report.push(format!("  {name}: {line}"));
                }
                Err(e) => failures.push(format!("{name}: {e}")),
            }
        }
        report.push(format!("{file} semente {seed}: {} trechos, {reached} chegaram ao ponto seguinte (ou ao fim igual), {skipped} pulados", points.len()));
    }
    report.push(format!(
        "{games} partidas; contrato (eventos e pedidos) igual em {compared} comparações do replay desde o começo"
    ));
    println!("{}", report.join("\n"));
    assert!(games > 0);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
