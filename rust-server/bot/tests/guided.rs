//! B3a do bot: a regra de bolso (planejamento) em modo guiado.
//!
//! As partidas gravadas do B0 são refeitas pelo condutor com a fita (as respostas do Python
//! aplicadas). Em cada decisão de planejamento o `Thumb` do Rust decide também, sobre o mesmo
//! estado, e se confere com o que o Python gravou:
//!
//! - nas 12 partidas da regra de bolso: a nota de cada carta da mão (os 64 bits do f64), a
//!   carta escolhida, as palavras que o gerador do herói gastou (a posição dele depois) e as
//!   respostas de `_text_open` que a decisão pediu (`internos`, na ordem em que o Python as deu);
//! - nas partidas da busca com a nota de material: as notas viram o prior da busca
//!   (`HeuristicPrior`), gravado como a distribuição `softmax`; o Rust refaz a conta e compara os
//!   64 bits de cada prior (a rede não deixa a nota: o prior dela é o da rede).
//!
//! Onde as decisões de pedido (parte 2) gastariam sorteios do gerador, o teste leva o gerador à
//! posição gravada antes da decisão (`Thumb::advance_to`).

mod support;

use goa2::domain::state::{Game, State};
use goa2::py::float_sum;
use goa2_bot::tape::Tape;
use goa2_bot::{Agent, Answer, Ask, Config, Coverage, Limits, MoveLog, Plan, Thumb, play};
use serde_json::Value;
use support::{heroes, lines, recorded, start};

/// O que o teste guiado conta e o que diverge.
#[derive(Default)]
struct Report {
    decisions: u32,
    cards: u32,
    equal: u32,
    /// Decisões em que a carta escolhida pelo Rust é a gravada.
    chosen: u32,
    /// Decisões em que o gerador terminou na posição gravada.
    words: u32,
    /// Decisões em que os `internos` (respostas do `_text_open`) são os gravados.
    texts: u32,
    /// As notas do agente do servidor ao vivo (`exact_cards=True`): cartas conferidas e iguais.
    exact_cards: u32,
    exact_equal: u32,
    /// Cartas pontuadas sem nota gravada para conferir (a busca com a rede).
    unchecked: u32,
    /// As consultas de herói gravadas (`sondas`: `_enraged`, `_rune_active`): quantas, quantas
    /// iguais, e quantas deram verdadeiro (a conferência quer os dois lados).
    probes: u32,
    probes_equal: u32,
    probes_true: u32,
    diverged: Vec<String>,
    coverage: Coverage,
    /// A régua: o tempo gasto só dentro de `plan_scored`.
    spent: std::time::Duration,
}

impl Report {
    fn diverge(&mut self, what: String) {
        if self.diverged.len() < 40 {
            self.diverged.push(what);
        }
    }
}

fn bits(hex: &Value) -> Option<f64> {
    hex.as_str()
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .map(f64::from_bits)
}

fn hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

/// A conta é a mesma bit a bit no Linux (a libm do Python é a do Rust); em outro sistema o `exp`
/// pode diferir no último bit, então aí vale a tolerância.
fn same(mine: f64, theirs: f64) -> bool {
    if cfg!(target_os = "linux") {
        mine.to_bits() == theirs.to_bits()
    } else {
        (mine - theirs).abs() <= 1e-12 * theirs.abs().max(1e-300)
    }
}

/// `_normalize_weights`: o softmax das notas, deslocado pelo maior, na ordem das chaves.
fn softmax(scores: &[f64]) -> Vec<f64> {
    let hi = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = scores.iter().map(|w| (w - hi).exp()).collect();
    // O `sum` do Python é compensado (3.12 em diante), não a soma da esquerda para a direita.
    let total = float_sum(exps.iter().copied());
    exps.iter().map(|e| e / total).collect()
}

/// A fita com um `Thumb` ao lado: em cada planejamento o Rust decide também e confere.
struct Guided<'a> {
    tape: Tape,
    thumb: Thumb,
    /// O agente do servidor ao vivo, só para as notas (não sorteia).
    live: Thumb,
    decisions: &'a [Value],
    name: &'a str,
    /// A busca com a nota de material tem os priors da regra de bolso; a com a rede, os da rede.
    material_priors: bool,
    report: Report,
}

impl Guided<'_> {
    fn rule_of_thumb(&mut self, game: &Game, st: &State, hero: u8, rec: &Value) {
        let at = self.tape.played();
        let words = |i: usize| rec["words"][i].as_u64().unwrap_or(u64::MAX);
        self.thumb.advance_to(hero, words(0));
        let mut mine = Vec::new();
        let started = std::time::Instant::now();
        let plan = self.thumb.plan_scored(game, st, hero, Some(&mut mine));
        self.report.spent += started.elapsed();
        let trace = self.thumb.take_text_trace();
        let r = &mut self.report;
        r.decisions += 1;
        let hand = &st.heroes[hero as usize].hand;
        let ids: Vec<&str> = hand
            .iter()
            .map(|c| game.cards[*c as usize].id.as_str())
            .collect();
        let theirs: Vec<Option<f64>> = rec["scores"]
            .as_array()
            .map(|a| a.iter().map(bits).collect())
            .unwrap_or_default();
        for (i, m) in mine.iter().enumerate() {
            r.cards += 1;
            match theirs.get(i).copied().flatten() {
                Some(t) if same(*m, t) => r.equal += 1,
                other => {
                    r.diverge(format!(
                        "{} decisão {at} (rodada {} turno {}), {}: nota de {} Rust {m} ({}), Python {} ({})",
                        self.name,
                        rec["round"],
                        rec["turn"],
                        rec["who"],
                        ids[i],
                        hex(*m),
                        other.map_or("-".into(), |t| t.to_string()),
                        other.map_or("-".into(), hex),
                    ));
                }
            }
        }
        // O agente do servidor ao vivo, sobre o mesmo estado: pergunta ao menu do motor.
        if let Some(recorded) = rec["scores_exatas"].as_array() {
            let mut exact = Vec::new();
            self.live.score_hand(game, st, hero, &mut exact);
            let r = &mut self.report;
            for (i, m) in exact.iter().enumerate() {
                r.exact_cards += 1;
                match recorded.get(i).and_then(bits) {
                    Some(t) if same(*m, t) => r.exact_equal += 1,
                    other => r.diverge(format!(
                        "{} decisão {at} (exact_cards), {}: nota de {} Rust {m} ({}), Python {}",
                        self.name,
                        rec["who"],
                        ids[i],
                        hex(*m),
                        other.map_or("-".into(), hex),
                    )),
                }
            }
        }
        // As consultas de herói do texto (`_enraged` da Ursafar, `_rune_active` do Snorri), em toda
        // decisão deles e não só onde a leitura do texto chega a elas.
        let mut probes: Vec<(String, bool, bool)> = Vec::new();
        if let Some(enraged) = rec["sondas"]["enraged"].as_bool() {
            probes.push((
                "enraged".into(),
                enraged,
                goa2::effects::is_enraged(game, st, hero),
            ));
        }
        for (id, theirs) in rec["sondas"]["runes"].as_object().into_iter().flatten() {
            let mine = game
                .card_by_id(id)
                .is_some_and(|c| goa2::effects::turn_rune_active(game, st, c));
            probes.push((
                format!("rune_active {id}"),
                theirs.as_bool().unwrap_or(false),
                mine,
            ));
        }
        let r = &mut self.report;
        for (what, theirs, mine) in probes {
            r.probes += 1;
            r.probes_true += u32::from(theirs);
            if theirs == mine {
                r.probes_equal += 1;
            } else {
                r.diverge(format!(
                    "{} decisão {at}, {}: {what} Rust {mine}, Python {theirs}",
                    self.name, rec["who"]
                ));
            }
        }
        let chosen = match plan {
            Plan::Commit(c) => Some(game.cards[c as usize].id.as_str()),
            _ => None,
        };
        if chosen == rec["answer"][1].as_str() {
            r.chosen += 1;
        } else {
            r.diverge(format!(
                "{} decisão {at}: carta Rust {chosen:?}, Python {}",
                self.name, rec["answer"]
            ));
        }
        let drawn = self.thumb.words_drawn(hero);
        if drawn == words(1) {
            r.words += 1;
        } else {
            r.diverge(format!(
                "{} decisão {at}: gerador Rust em {drawn} palavras, Python em {}",
                self.name,
                words(1)
            ));
        }
        let expected: Vec<(String, Option<bool>)> = rec["internos"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|i| i[0] == "text_open")
                    .map(|i| (i[1].as_str().unwrap_or("?").to_string(), i[2].as_bool()))
                    .collect()
            })
            .unwrap_or_default();
        let got: Vec<(String, Option<bool>)> = trace
            .into_iter()
            .map(|(c, v)| (game.cards[c as usize].id.clone(), v))
            .collect();
        if got == expected {
            r.texts += 1;
        } else {
            r.diverge(format!(
                "{} decisão {at}: leituras de texto Rust {got:?}, Python {expected:?}",
                self.name
            ));
        }
        if let Some(c) = self.thumb.coverage() {
            r.coverage = c.clone();
        }
    }

    fn search_card(&mut self, game: &Game, st: &State, hero: u8, rec: &Value) {
        let at = self.tape.played();
        let mut scores = Vec::new();
        self.thumb.score_hand(game, st, hero, &mut scores);
        if !self.material_priors {
            // O prior da busca com a rede é o da rede: não há nota da regra de bolso para conferir.
            // O Rust pontua a mão mesmo assim (o caminho não pode quebrar nem dar nota que não é número).
            self.report.decisions += 1;
            self.report.unchecked += scores.len() as u32;
            if scores.iter().any(|s| !s.is_finite()) {
                self.report.diverge(format!(
                    "{} decisão {at}: nota não finita {scores:?}",
                    self.name
                ));
            }
            return;
        }
        let r = &mut self.report;
        r.decisions += 1;
        let hand = &st.heroes[hero as usize].hand;
        // A busca ordena por `legal`; aqui é a mão, e o teste confere que são a mesma lista.
        let legal: Vec<&str> = rec["legal"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let ids: Vec<&str> = hand
            .iter()
            .map(|c| game.cards[*c as usize].id.as_str())
            .collect();
        if legal != ids {
            r.diverge(format!(
                "{} decisão {at}: legal {legal:?} não é a mão {ids:?}",
                self.name
            ));
            return;
        }
        // Uma só carta na mão: a busca nem calcula o prior (`len(root_legal) == 1`).
        if legal.len() == 1 {
            return;
        }
        let priors = softmax(&scores);
        let theirs: Vec<Option<f64>> = rec["priors"]
            .as_array()
            .map(|a| a.iter().map(bits).collect())
            .unwrap_or_default();
        for (i, m) in priors.iter().enumerate() {
            r.cards += 1;
            match theirs.get(i).copied().flatten() {
                Some(t) if same(*m, t) => r.equal += 1,
                other => r.diverge(format!(
                    "{} decisão {at}: prior de {} Rust {} (nota {}), Python {}",
                    self.name,
                    ids[i],
                    hex(*m),
                    scores[i],
                    other.map_or("-".into(), hex)
                )),
            }
        }
    }
}

impl Agent for Guided<'_> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let decisions = self.decisions;
        let rec = &decisions[self.tape.played()];
        match (rec["tipo"].as_str(), rec["kind"].as_str()) {
            (Some("planning"), _) => self.rule_of_thumb(game, st, hero, rec),
            (Some("search"), Some("CARD")) => self.search_card(game, st, hero, rec),
            _ => {}
        }
        self.tape.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.tape.answer(game, st, ask)
    }
}

fn follow(file: &str, expected_games: usize, checking: bool) -> Report {
    let heroes = heroes();
    let games = lines(file);
    let mut total = Report::default();
    for rec in &games[1..] {
        let name = rec["name"].as_str().expect("nome");
        let (game, mut st, seed) = start(&heroes, rec);
        let decisions = rec["decisions"].as_array().expect("decisões");
        let mut thumb = Thumb::new(&game, seed, Config::production());
        // A régua mede sem a conferência (o rastro e a cobertura custam tempo).
        thumb.trace_text(checking);
        thumb.track_coverage(checking);
        let mut guided = Guided {
            tape: Tape::new(decisions.iter().map(recorded).collect()),
            thumb,
            live: Thumb::new(&game, seed, Config::live()),
            decisions,
            name,
            material_priors: rec["leaf"] == "material",
            report: Report::default(),
        };
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        let mut log = MoveLog::default();
        let outcome = play(&game, &mut st, &mut guided, limits, &mut log);
        assert!(
            guided.tape.mismatches.is_empty(),
            "{file} {name}: {}",
            guided.tape.mismatches.join("\n")
        );
        outcome.unwrap_or_else(|e| panic!("{file} {name}: {e}"));
        let r = guided.report;
        total.decisions += r.decisions;
        total.cards += r.cards;
        total.equal += r.equal;
        total.chosen += r.chosen;
        total.words += r.words;
        total.texts += r.texts;
        total.exact_cards += r.exact_cards;
        total.exact_equal += r.exact_equal;
        total.unchecked += r.unchecked;
        total.probes += r.probes;
        total.probes_equal += r.probes_equal;
        total.probes_true += r.probes_true;
        total.diverged.extend(r.diverged);
        total.coverage.merge(&r.coverage);
        total.spent += r.spent;
    }
    assert_eq!(games.len() - 1, expected_games, "{file}");
    total
}

#[test]
fn the_rule_of_thumb_planning_matches_the_recorded_scores() {
    let r = follow("regra-de-bolso.jsonl.gz", 12, true);
    eprintln!(
        "regra de bolso: {} decisões de planejamento, {} cartas ({} notas iguais), {} cartas escolhidas iguais, \
         {} posições do gerador iguais, {} leituras de texto iguais, {} divergências",
        r.decisions,
        r.cards,
        r.equal,
        r.chosen,
        r.words,
        r.texts,
        r.diverged.len()
    );
    for (path, n) in &r.coverage.0 {
        if !path.starts_with("numbered_modes") && !path.starts_with("target_rules") {
            eprintln!("cobertura {path}: {n}");
        }
    }
    assert!(
        r.diverged.is_empty(),
        "{} divergências; as primeiras:\n{}",
        r.diverged.len(),
        r.diverged.join("\n")
    );
    assert_eq!(r.equal, r.cards);
    assert_eq!(r.chosen, r.decisions);
    assert_eq!(r.words, r.decisions);
    assert_eq!(r.texts, r.decisions);
    // As notas do agente do servidor ao vivo: uma por carta, gravadas pelo Python.
    eprintln!(
        "servidor ao vivo (exact_cards): {} cartas, {} notas iguais",
        r.exact_cards, r.exact_equal
    );
    assert_eq!(r.exact_cards, r.cards, "o fixture não traz `scores_exatas`");
    assert_eq!(r.exact_equal, r.exact_cards);
    eprintln!(
        "consultas de herói (`_enraged`, `_rune_active`): {} gravadas, {} iguais, {} verdadeiras",
        r.probes, r.probes_equal, r.probes_true
    );
    assert!(r.probes > 0, "o fixture não traz `sondas`");
    assert_eq!(r.probes_equal, r.probes);
}

#[test]
fn the_search_planning_with_the_network_leaf_scores_every_hand() {
    let r = follow("busca-rede.jsonl.gz", 5, true);
    eprintln!(
        "busca com a rede: {} decisões de planejamento, {} cartas pontuadas (o prior é o da rede: nada a conferir), {} problemas",
        r.decisions,
        r.unchecked,
        r.diverged.len()
    );
    assert!(r.unchecked > 0);
    assert!(r.diverged.is_empty(), "{:?}", r.diverged);
}

#[test]
fn the_search_priors_with_the_material_leaf_match_the_recorded_ones() {
    let r = follow("busca-material.jsonl.gz", 5, true);
    eprintln!(
        "busca com a nota de material: {} decisões de planejamento, {} priors ({} iguais), {} divergências",
        r.decisions,
        r.cards,
        r.equal,
        r.diverged.len()
    );
    assert!(
        r.diverged.is_empty(),
        "{} divergências; as primeiras:\n{}",
        r.diverged.len(),
        r.diverged.join("\n")
    );
    assert_eq!(r.equal, r.cards);
}

/// A régua: decisões de planejamento por segundo nas 12 partidas da regra de bolso, medindo só o
/// `plan_scored` (o motor entre as decisões fica de fora). Rode num núcleo:
/// `taskset -c 4 nice -n 19 cargo test --release -p goa2-bot --test guided planning_ruler -- --ignored --nocapture`.
/// O equivalente do Python é `tools/conferencia/bot/regua.py --grupo planejamento`.
#[test]
#[ignore = "régua de velocidade, não confere nada"]
fn planning_ruler() {
    let passes = 7;
    let mut rates = Vec::new();
    let mut decisions = 0;
    for pass in 0..passes {
        let r = follow("regra-de-bolso.jsonl.gz", 12, false);
        decisions = r.decisions;
        let seconds = r.spent.as_secs_f64();
        rates.push(f64::from(r.decisions) / seconds);
        eprintln!(
            "passada {pass}: {} decisões em {:.4} s: {:.0} decisões/s ({:.1} us por decisão)",
            r.decisions,
            seconds,
            rates[pass],
            1e6 * seconds / f64::from(r.decisions)
        );
    }
    rates.sort_by(f64::total_cmp);
    eprintln!(
        "régua: {decisions} decisões de planejamento por passada; mediana {:.0} decisões/s, melhor {:.0}, pior {:.0}",
        rates[passes / 2],
        rates[passes - 1],
        rates[0]
    );
}
