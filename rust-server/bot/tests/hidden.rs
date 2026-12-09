//! O sorteio do oculto (`goa2_bot::determinize`) confere com o do Python, chamada a chamada.
//!
//! `tools/conferencia/bot/gravar_oculto.py` joga de novo as partidas do B0 e, em cada chamada de
//! `automata.runtime.determinize.determinize`, grava o herói da perspectiva, a semente do gerador, a
//! posição dele antes e depois (palavras de 32 bits) e o que o sorteio deixou em cada outro herói
//! (mão, descarte, vagas jogadas, carta da vez, segunda carta, estado de cada carta do baralho e as
//! listas de confirmação). Aqui o Rust refaz a partida pelos lances gravados e, no estado de cada
//! decisão, repete cada chamada com o mesmo gerador na mesma posição: tem de sortear **o mesmo** e
//! deixar o gerador **na mesma posição**.
//!
//! Dois arquivos: `oculto-jogos.jsonl.gz` (as 16 partidas da regra de bolso e as 9 do bot aleatório
//! até o fim, com os níveis altos; as chamadas e as sementes são escolhidas pelo gravador) e
//! `oculto-busca.jsonl.gz` (as 5 partidas da busca com a nota de material, com cada chamada que a
//! busca de verdade faz, na semente de 256 bits e na posição em que a busca estava).
//!
//! O gravador também faz duas famílias de chamadas que o jogo quase não produz: `force` (1 ou 2)
//! finge que as primeiras tentativas de achar hipóteses falharam, para o `determinize` cair nos
//! caminhos de reserva (itens com sobra de efeito; só as cartas reveladas), e `prep` (um herói de
//! duas cartas que já confirmou a primeira e avisou "terminei" enquanto outro ainda planeja: o
//! gravador aplica `finish_planning` numa cópia e o Rust faz o mesmo antes de sortear).
//!
//! Além da igualdade com o Python, cada chamada confere o que a regra de visibilidade promete: o
//! estado verdadeiro não muda, nada muda fora do que o sorteio refaz, o herói da perspectiva fica
//! como estava e, se o sorteio deixou a mesa como estava (vagas jogadas e descarte), a visão que o
//! frontend monta para a perspectiva (`view::build`) é a mesma no estado sorteado.

mod support;

use goa2::data::HeroDef;
use goa2::domain::state::{Game, Phase, State};
use goa2::domain::view::{Viewer, build};
use goa2::engine::phases::finish_planning;
use goa2::py::PyRandom;
use goa2_bot::agent::Move;
use goa2_bot::determinize::determinize_after_failed_attempts;
use goa2_bot::tape::Tape;
use goa2_bot::{Limits, Observer, RandomBot, determinize, play};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use support::{heroes, lines, recorded, start};

/// O que o Python grava de cada herói e do planejamento (`estado_do_oculto`), lido do Rust.
fn dump(game: &Game, st: &State) -> Value {
    let id = |c: u16| Value::from(game.cards[c as usize].id.clone());
    let opt = |c: Option<u16>| c.map_or(Value::Null, id);
    let mut heroes = Map::new();
    for (i, hero) in game.heroes.iter().enumerate() {
        let hs = &st.heroes[i];
        heroes.insert(
            hero.id.clone(),
            json!({
                "hand": hs.hand.iter().map(|&c| id(c)).collect::<Vec<_>>(),
                "discard": hs.discard.iter().map(|&c| id(c)).collect::<Vec<_>>(),
                "played": hs.played.iter().map(|&c| opt(c)).collect::<Vec<_>>(),
                "current": opt(hs.current),
                "extra": opt(hs.extra),
                "cards": hero.deck.clone().map(|c| {
                    let ci = &st.cards[c as usize];
                    json!([ci.state.name(), ci.facedown, ci.played_this_round])
                }).collect::<Vec<_>>(),
            }),
        );
    }
    let name = |h: u8| game.heroes[h as usize].id.clone();
    let second: BTreeMap<String, Value> = (0..game.heroes.len() as u8)
        .filter_map(|h| {
            st.heroes[h as usize]
                .pending_second
                .map(|c| (name(h), id(c)))
        })
        .collect();
    let mut done: Vec<String> = (0..game.heroes.len() as u8)
        .filter(|&h| st.heroes[h as usize].planning_done)
        .map(name)
        .collect();
    done.sort();
    json!({
        "pending": st.pending_inputs.iter().map(|&(h, c)| json!([name(h), opt(c)])).collect::<Vec<_>>(),
        "second": second,
        "done": done,
        "heroes": heroes,
    })
}

/// Os bytes (do mais significativo ao menos) de um inteiro escrito em hexadecimal.
fn seed_bytes(hex: &str) -> Vec<u8> {
    let padded = if hex.len() % 2 == 1 {
        format!("0{hex}")
    } else {
        hex.to_string()
    };
    (0..padded.len() / 2)
        .map(|i| u8::from_str_radix(&padded[2 * i..2 * i + 2], 16).expect("hexadecimal"))
        .collect()
}

/// O que o teste contou.
#[derive(Default, Debug)]
struct Stats {
    calls: usize,
    planning: usize,
    pending_perspective: usize,
    with_two_cards: usize,
    /// Chamadas em que o baralho sorteado contradiz uma carta virada para cima na mesa.
    contradicted: usize,
    /// Quantas vezes o Python achou as hipóteses por cada caminho (`E` itens exatos, `A` itens com
    /// sobra de efeito, `F` só as reveladas, `N` herói fora do padrão), e quantas não acharam
    /// nenhuma (`empty`) ou o herói nem segue o upgrade comum (`no_structure`).
    paths: BTreeMap<char, usize>,
    empty: usize,
    no_structure: usize,
    /// Chamadas com algum herói que já fechou o planejamento ou passou.
    with_done: usize,
    with_pass: usize,
    /// Chamadas com `force` (caminhos de reserva) e com `prep` (herói de duas cartas que terminou).
    forced: usize,
    prepared: usize,
    games: usize,
}

/// Confere as chamadas gravadas de uma partida, cada uma no estado da decisão em que foi feita.
struct Check<'a> {
    name: &'a str,
    calls: BTreeMap<u64, Vec<&'a Value>>,
    n: u64,
    stats: Stats,
}

impl Check<'_> {
    fn one(&mut self, game: &Game, truth: &State, call: &Value) {
        let at = format!("{} decisão {} perspectiva {}", self.name, self.n, call["p"]);
        // `prep`: o herói de duas cartas avisou "terminei" antes da chamada.
        let prepared;
        let st = match call["prep"].as_str() {
            Some(done) => {
                let mut copy = truth.clone();
                let who = game.heroes.iter().position(|h| h.id == done).expect("prep") as u8;
                finish_planning(game, &mut copy, who)
                    .unwrap_or_else(|e| panic!("{at}: finish_planning: {e}"));
                assert_eq!(
                    copy.phase,
                    Phase::Planning,
                    "{at}: o `terminei` fechou o planejamento"
                );
                self.stats.prepared += 1;
                prepared = copy;
                &prepared
            }
            None => truth,
        };
        let hero = call["p"].as_str().expect("herói");
        let perspective = game
            .heroes
            .iter()
            .position(|h| h.id == hero)
            .unwrap_or_else(|| panic!("{at}: herói desconhecido")) as u8;
        let mut rng =
            PyRandom::from_magnitude_be(&seed_bytes(call["seed"].as_str().expect("semente")));
        let skip = call["skip"].as_u64().expect("skip");
        for _ in 0..skip {
            rng.getrandbits(32);
        }
        assert_eq!(rng.words_drawn(), skip, "{at}: posição inicial");

        let before = format!("{st:?}");
        let world = match call["force"].as_u64() {
            Some(skipped) => {
                self.stats.forced += 1;
                determinize_after_failed_attempts(game, st, perspective, &mut rng, skipped as usize)
            }
            None => determinize(game, st, perspective, &mut rng),
        }
        .unwrap_or_else(|e| panic!("{at}: o sorteio falhou: {e}"));
        assert_eq!(format!("{st:?}"), before, "{at}: o estado verdadeiro mudou");
        assert_eq!(
            rng.words_drawn(),
            call["after"].as_u64().expect("after"),
            "{at}: o gerador parou em outra posição (palavras de 32 bits)"
        );

        if call["phase"] != "PLANNING" {
            // Fora do planejamento é só uma cópia.
            assert_eq!(
                format!("{world:?}"),
                before,
                "{at}: a cópia não é igual ao estado"
            );
        } else {
            let mine = dump(game, &world);
            let mut mine_others = mine.clone();
            mine_others["heroes"]
                .as_object_mut()
                .expect("heróis")
                .remove(hero);
            if mine_others != call["res"] {
                panic!(
                    "{at}: o sorteio diverge do Python\n{}",
                    describe(&mine_others, &call["res"])
                );
            }
            // O herói da perspectiva fica como estava.
            let seen = dump(game, st);
            assert_eq!(
                mine["heroes"][hero], seen["heroes"][hero],
                "{at}: a perspectiva mudou"
            );
            // Nada fora do que o Python grava mudou: devolvidos os campos sorteados ao que eram,
            // a cópia é o estado verdadeiro, byte a byte do `Debug`.
            let mut rest = world.clone();
            for h in 0..game.heroes.len() {
                let (mine, theirs) = (&mut rest.heroes[h], &st.heroes[h]);
                mine.hand.clone_from(&theirs.hand);
                mine.discard.clone_from(&theirs.discard);
                mine.played.clone_from(&theirs.played);
                (mine.current, mine.extra) = (theirs.current, theirs.extra);
                (mine.pending_second, mine.planning_done) =
                    (theirs.pending_second, theirs.planning_done);
                for c in game.heroes[h].deck.clone() {
                    rest.cards[c as usize] = st.cards[c as usize];
                }
            }
            rest.pending_inputs.clone_from(&st.pending_inputs);
            assert_eq!(
                format!("{rest:?}"),
                before,
                "{at}: o sorteio mexeu no que não devia"
            );
            // A regra de visibilidade: se o sorteio deixou a mesa como está (as vagas jogadas e o
            // descarte, que todos veem), a visão que o frontend monta para a perspectiva é a mesma.
            // O Python não garante isso: a hipótese só vê as cartas de nível II e III reveladas, então
            // pode sortear um baralho que contradiz uma carta de nível I virada para cima na mesa, e
            // `_apply_loadout_hypothesis` a tira de lá (o Rust faz o mesmo; é paridade).
            let table = |s: &State| -> Vec<_> {
                s.heroes
                    .iter()
                    .map(|h| (h.played.clone(), h.discard.clone()))
                    .collect()
            };
            let viewer = Viewer::Hero(perspective);
            let (true_view, drawn_view) = (build(game, st, viewer), build(game, &world, viewer));
            if table(st) == table(&world) {
                assert!(
                    true_view == drawn_view,
                    "{at}: a visão da perspectiva mudou com o sorteio\n{}",
                    describe(&drawn_view, &true_view)
                );
            } else {
                self.stats.contradicted += 1;
            }
            self.stats.planning += 1;
            if call["was_pending"] == true {
                self.stats.pending_perspective += 1;
            }
            if call["res"]["second"]
                .as_object()
                .is_some_and(|m| !m.is_empty())
            {
                self.stats.with_two_cards += 1;
            }
            if call["res"]["done"]
                .as_array()
                .is_some_and(|l| !l.is_empty())
            {
                self.stats.with_done += 1;
            }
            if call["res"]["pending"]
                .as_array()
                .is_some_and(|l| l.iter().any(|e| e[1].is_null()))
            {
                self.stats.with_pass += 1;
            }
            for step in call["hyp"].as_array().into_iter().flatten() {
                let kind = step[1]
                    .as_str()
                    .and_then(|k| k.chars().next())
                    .expect("caminho");
                *self.stats.paths.entry(kind).or_default() += 1;
                match step[2].as_u64() {
                    None => self.stats.no_structure += 1,
                    Some(0) => self.stats.empty += 1,
                    Some(_) => {}
                }
            }
        }
        self.stats.calls += 1;
    }
}

/// A primeira diferença entre dois JSON, com o caminho.
fn describe(mine: &Value, theirs: &Value) -> String {
    fn walk(path: &str, a: &Value, b: &Value) -> Option<String> {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for (k, v) in x {
                    match y.get(k) {
                        Some(w) => {
                            if let Some(d) = walk(&format!("{path}/{k}"), v, w) {
                                return Some(d);
                            }
                        }
                        None => return Some(format!("{path}/{k}: só no Rust")),
                    }
                }
                y.keys()
                    .find(|k| !x.contains_key(*k))
                    .map(|k| format!("{path}/{k}: só no Python"))
            }
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
                .iter()
                .zip(y)
                .enumerate()
                .find_map(|(i, (v, w))| walk(&format!("{path}[{i}]"), v, w)),
            _ if a == b => None,
            _ => Some(format!("{path}: Rust {a}, Python {b}")),
        }
    }
    walk("", mine, theirs).unwrap_or_else(|| "(igual)".into())
}

impl Observer for Check<'_> {
    fn decision(&mut self, game: &Game, st: &State, _mv: &Move) {
        if let Some(calls) = self.calls.remove(&self.n) {
            for call in calls {
                self.one(game, st, call);
            }
        }
        self.n += 1;
    }
}

/// Refaz a partida `source` (do B0) e confere as chamadas gravadas dela.
fn replay(heroes: &[HeroDef], source: &Value, kind: &str, calls: &Value, stats: &mut Stats) {
    let name = source["name"].as_str().expect("nome");
    let (game, mut st, seed) = start(heroes, source);
    let mut by_decision: BTreeMap<u64, Vec<&Value>> = BTreeMap::new();
    for call in calls["calls"].as_array().expect("chamadas") {
        by_decision
            .entry(call["n"].as_u64().expect("n"))
            .or_default()
            .push(call);
    }
    let total: usize = by_decision.values().map(Vec::len).sum();
    let mut check = Check {
        name,
        calls: by_decision,
        n: 0,
        stats: Stats::default(),
    };
    let limits = Limits {
        max_rounds: source["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    if kind == "aleatorio.jsonl.gz" {
        let mut bot = RandomBot::for_game(&game, seed);
        play(&game, &mut st, &mut bot, limits, &mut check)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    } else {
        let mut tape = Tape::new(
            source["decisions"]
                .as_array()
                .expect("decisões")
                .iter()
                .map(recorded)
                .collect(),
        );
        play(&game, &mut st, &mut tape, limits, &mut check)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(tape.mismatches.is_empty(), "{name}: {:?}", tape.mismatches);
    }
    assert!(
        check.calls.is_empty(),
        "{name}: chamadas de decisões que a partida não teve"
    );
    assert_eq!(check.stats.calls, total, "{name}");
    stats.calls += check.stats.calls;
    stats.planning += check.stats.planning;
    stats.pending_perspective += check.stats.pending_perspective;
    stats.with_two_cards += check.stats.with_two_cards;
    stats.contradicted += check.stats.contradicted;
    stats.empty += check.stats.empty;
    stats.no_structure += check.stats.no_structure;
    stats.with_done += check.stats.with_done;
    stats.with_pass += check.stats.with_pass;
    stats.forced += check.stats.forced;
    stats.prepared += check.stats.prepared;
    for (kind, n) in &check.stats.paths {
        *stats.paths.entry(*kind).or_default() += n;
    }
    stats.games += 1;
}

/// Confere um arquivo de chamadas: cada partida dele contra a fixture de onde veio.
fn check_file(file: &str) -> Stats {
    let heroes = heroes();
    let recorded_calls = lines(file);
    assert_eq!(recorded_calls[0]["type"], "header", "{file}");
    let mut sources: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut stats = Stats::default();
    for rec in &recorded_calls[1..] {
        let source = rec["source"].as_str().expect("fonte").to_string();
        let games = sources
            .entry(source.clone())
            .or_insert_with(|| lines(&source));
        let game = games
            .iter()
            .find(|g| g["name"] == rec["name"])
            .unwrap_or_else(|| panic!("{file}: {} não está em {source}", rec["name"]));
        replay(&heroes, game, &source, rec, &mut stats);
    }
    stats
}

#[test]
fn the_draws_equal_the_python_ones_in_the_games() {
    let stats = check_file("oculto-jogos.jsonl.gz");
    eprintln!("jogos: {stats:?}");
    assert_eq!(stats.games, 25);
    assert_eq!(stats.planning, 4879, "as chamadas gravadas");
    assert!(stats.pending_perspective > 100, "perspectiva já confirmada");
    assert!(
        stats.with_two_cards > 0,
        "nenhuma chamada com a segunda carta (Emmitt)"
    );
    assert!(stats.with_pass > 0, "nenhuma chamada com herói que passou");
    assert!(stats.prepared > 0, "nenhuma chamada com o `terminei`");
    for path in ['E', 'A', 'F', 'N'] {
        assert!(
            stats.paths.get(&path).is_some_and(|&n| n > 100),
            "o caminho {path} das hipóteses quase não aparece"
        );
    }
    assert!(stats.forced > 1000, "os caminhos de reserva forçados");
}

#[test]
fn the_draws_equal_the_python_ones_in_the_search() {
    let stats = check_file("oculto-busca.jsonl.gz");
    eprintln!("busca: {stats:?}");
    assert_eq!(stats.games, 5);
    assert_eq!(stats.calls, 1828, "as chamadas gravadas");
    assert_eq!(stats.planning, 672);
}

/// Os dois erros do Python (`ValueError` e fora do planejamento nada a sortear) sem gastar palavra.
#[test]
fn an_unknown_perspective_fails_in_planning_and_outside_it_is_only_a_copy() {
    let (game, mut st, _) = start(
        &heroes(),
        &json!({
            "name": "borda", "world_seed": 970001, "map": "forgotten_island", "game_type": "LONG",
            "red": ["Arien"], "blue": ["Brogan"],
        }),
    );
    assert_eq!(st.phase, Phase::Planning);
    let mut rng = PyRandom::from_int(5);
    assert_eq!(
        determinize(&game, &st, 9, &mut rng).err(),
        Some(goa2_bot::determinize::Error::UnknownHero(9))
    );
    // Fora do planejamento a perspectiva nem é olhada: é a cópia, sem sorteio.
    st.phase = Phase::Resolution;
    let world = determinize(&game, &st, 9, &mut rng).expect("cópia");
    assert_eq!(format!("{world:?}"), format!("{st:?}"));
    assert_eq!(rng.words_drawn(), 0);
}

// ---- A régua ----------------------------------------------------------------------------------

/// Um campo de `/proc/self/status` em kB (`VmHWM`, `VmRSS`); 0 fora do Linux.
fn vm_kb(field: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix(field)?
                    .trim_start_matches(':')
                    .trim()
                    .strip_suffix(" kB")?
                    .trim()
                    .parse()
                    .ok()
            })
        })
        .unwrap_or(0)
}

/// A mesa de uma partida da régua: o nome da mesa (`1v1`), a partida e os estados de planejamento.
type Table = (String, Game, Vec<(State, u8)>);

/// Guarda o estado de cada decisão de planejamento, com o herói que decide.
struct Collect(Vec<(State, u8)>);

impl Observer for Collect {
    fn decision(&mut self, _game: &Game, st: &State, mv: &Move) {
        if let Move::Plan { hero, .. } = mv {
            self.0.push((st.clone(), *hero));
        }
    }
}

/// Chamadas do `determinize` por segundo nos estados de planejamento das 16 partidas da regra de
/// bolso (o que o Python mede em `tools/conferencia/bot/regua_oculto.py`), com o gerador vivendo a
/// passada inteira. Só cronometra o sorteio; o estado de cada decisão é guardado antes, fora do
/// tempo. Rode num núcleo só:
/// `taskset -c 5 nice -n 19 cargo test --release -p goa2-bot --test hidden hidden_ruler -- --ignored --nocapture`.
#[test]
#[ignore = "régua: mede, não confere"]
fn hidden_ruler() {
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    let mut tables: Vec<Table> = Vec::new();
    for rec in &source[1..] {
        let (game, mut st, _) = start(&heroes, rec);
        let mut tape = Tape::new(
            rec["decisions"]
                .as_array()
                .expect("decisões")
                .iter()
                .map(recorded)
                .collect(),
        );
        let mut collect = Collect(Vec::new());
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        play(&game, &mut st, &mut tape, limits, &mut collect).expect("joga");
        let size = |side: &str| rec[side].as_array().expect("time").len();
        tables.push((format!("{}v{}", size("red"), size("blue")), game, collect.0));
    }
    let calls: usize = tables.iter().map(|t| t.2.len()).sum();
    let rss_before = vm_kb("VmRSS");
    let mut rng = PyRandom::from_int(1);
    let mut best: (f64, Vec<(String, usize, f64)>) = (f64::MAX, Vec::new());
    let mut speeds = Vec::new();
    for pass in 0..7 {
        let mut by_table: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
        let start_pass = std::time::Instant::now();
        for (table, game, states) in &tables {
            let t0 = std::time::Instant::now();
            for (st, p) in states {
                std::hint::black_box(determinize(game, st, *p, &mut rng).expect("sorteio"));
            }
            let e = by_table.entry(table.as_str()).or_default();
            e.0 += states.len();
            e.1 += t0.elapsed().as_secs_f64();
        }
        let secs = start_pass.elapsed().as_secs_f64();
        speeds.push(calls as f64 / secs);
        eprintln!(
            "passada {pass}: {:.0} chamadas/s ({:.1} µs por chamada)",
            calls as f64 / secs,
            1e6 * secs / calls as f64
        );
        if secs < best.0 {
            best = (
                secs,
                by_table
                    .iter()
                    .map(|(t, (n, s))| (t.to_string(), *n, 1e6 * s / *n as f64))
                    .collect(),
            );
        }
        if pass == 0 {
            eprintln!(
                "VmRSS depois da primeira passada: {} kB (antes {rss_before} kB)",
                vm_kb("VmRSS")
            );
        }
    }
    speeds.sort_by(f64::total_cmp);
    eprintln!(
        "{calls} chamadas por passada; mediana {:.0}/s, pior {:.0}/s, melhor {:.0}/s",
        speeds[speeds.len() / 2],
        speeds[0],
        speeds[speeds.len() - 1]
    );
    for (table, n, us) in &best.1 {
        eprintln!("  {table}: {n} chamadas, {us:.1} µs por chamada (melhor passada)");
    }
    eprintln!(
        "VmRSS no fim {} kB, VmHWM {} kB",
        vm_kb("VmRSS"),
        vm_kb("VmHWM")
    );
}
