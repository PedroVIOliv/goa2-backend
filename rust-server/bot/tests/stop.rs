//! M2: a parada antes de um passo (`engine::process_stack_until`) em partidas gravadas.
//!
//! Em cada decisão de cada partida o teste copia o estado, aplica o lance duas vezes na cópia e
//! compara as duas com o estado que o condutor (com o `process_stack` de sempre) entrega à
//! decisão seguinte:
//!   1. **passo a passo**: para antes de todo passo e segue de um em um até o próximo pedido;
//!   2. **num passo escolhido**: para antes de cada `ResolveCombat` e de cada
//!      `ConfirmResolution`, confere que o passo está no topo e que não há pedido em aberto, e segue.
//!
//! As partidas são as 16 da regra de bolso do B0 (seguindo os lances gravados) e as 9 do bot
//! aleatório (3 delas aqui, para o teste não pesar); o estado inteiro é comparado pelo `Debug`.

mod support;

use goa2::domain::state::{Game, Phase, State};
use goa2::engine::phases::{commit_card, finish_planning, pass_turn};
use goa2::engine::steps::Step;
use goa2::engine::{Choice, Halt, Sel, process_stack_until, submit_input};
use goa2_bot::tape::Tape;
use goa2_bot::{Agent, Answer, Limits, Move, Observer, Plan, RandomBot, play};
use support::{heroes, lines, recorded, start};

#[derive(Default)]
struct Counts {
    decisions: usize,
    single_steps: usize,
    stops: usize,
}

/// O estado de depois do lance, rodado pela variante em teste, à espera da decisão seguinte.
struct Checker {
    single: Option<State>,
    chosen: Option<State>,
    counts: Counts,
}

/// Aplica o lance numa cópia, como o condutor, mas deixa a pilha para `run`.
fn apply_then(game: &Game, st: &mut State, mv: &Move, run: impl FnOnce(&Game, &mut State)) {
    match *mv {
        Move::Plan { hero, plan } => {
            match plan {
                Plan::Commit(card) => commit_card(game, st, hero, card),
                Plan::Finish => finish_planning(game, st, hero),
                Plan::Pass => pass_turn(game, st, hero),
            }
            .expect("lance gravado");
            if st.phase != Phase::Planning {
                run(game, st);
            }
        }
        Move::Input { answer, .. } => {
            let sel = match answer {
                Answer::Sel(sel) => sel,
                Answer::Skip => Sel::Choice(Choice::Skip),
                Answer::Upgrade { card, .. } => Sel::Card(card),
            };
            submit_input(st, sel).expect("resposta gravada");
            run(game, st);
        }
    }
}

/// Para antes de todo passo, menos o primeiro de cada chamada, até haver pedido ou a pilha esvaziar.
fn step_by_step(game: &Game, st: &mut State, counts: &mut Counts) {
    loop {
        let mut first = true;
        let halt = process_stack_until(game, st, |_, _| !std::mem::take(&mut first));
        if halt != Halt::Stopped {
            return;
        }
        counts.single_steps += 1;
    }
}

fn is_chosen(step: &Step) -> bool {
    matches!(
        step,
        Step::ResolveCombat { .. } | Step::ConfirmResolution { .. }
    )
}

/// Para antes de cada passo escolhido, confere o topo e segue só esse passo; o resto roda solto.
fn at_chosen_steps(game: &Game, st: &mut State, counts: &mut Counts) {
    loop {
        let halt = process_stack_until(game, st, |_, top| is_chosen(&top.step));
        if halt != Halt::Stopped {
            return;
        }
        assert!(st.request.is_none(), "parou com um pedido em aberto");
        assert!(
            st.stack.last().is_some_and(|f| is_chosen(&f.step)),
            "parou, mas o passo do topo não é o escolhido"
        );
        counts.stops += 1;
        // Deixa o passo escolhido rodar sozinho (a condição o deixa passar uma vez).
        let mut first = true;
        if process_stack_until(game, st, |_, _| !std::mem::take(&mut first)) == Halt::Asked {
            return;
        }
    }
}

fn same(a: &State, b: &State, what: &str, at: usize) {
    let (a, b) = (format!("{a:?}"), format!("{b:?}"));
    if a != b {
        let i = a
            .bytes()
            .zip(b.bytes())
            .position(|(x, y)| x != y)
            .unwrap_or(0);
        let lo = i.saturating_sub(120);
        panic!(
            "{what}: o estado difere antes da decisão {at}, no byte {i}:\n  normal : ...{}\n  parada : ...{}",
            &a[lo..(i + 120).min(a.len())],
            &b[lo..(i + 120).min(b.len())]
        );
    }
}

impl Observer for Checker {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let at = self.counts.decisions;
        if let Some(prev) = self.single.take() {
            same(st, &prev, "passo a passo", at);
        }
        if let Some(prev) = self.chosen.take() {
            same(st, &prev, "parada nos passos escolhidos", at);
        }
        self.counts.decisions += 1;
        let mut copy = st.clone();
        apply_then(game, &mut copy, mv, |g, s| {
            step_by_step(g, s, &mut self.counts)
        });
        self.single = Some(copy);
        let mut copy = st.clone();
        apply_then(game, &mut copy, mv, |g, s| {
            at_chosen_steps(g, s, &mut self.counts)
        });
        self.chosen = Some(copy);
    }
}

/// Joga a partida inteira pelo condutor e confere também o estado final.
fn check<A: Agent>(game: &Game, st: &mut State, agent: &mut A, limits: Limits) -> Counts {
    let mut checker = Checker {
        single: None,
        chosen: None,
        counts: Counts::default(),
    };
    play(game, st, agent, limits, &mut checker).expect("a partida acaba");
    let at = checker.counts.decisions;
    same(
        st,
        &checker.single.take().expect("lance"),
        "passo a passo, no fim",
        at,
    );
    same(
        st,
        &checker.chosen.take().expect("lance"),
        "parada nos passos escolhidos, no fim",
        at,
    );
    checker.counts
}

#[test]
fn stopping_before_a_step_and_resuming_leaves_the_game_unchanged() {
    let heroes = heroes();
    let mut total = Counts::default();
    let mut add = |c: Counts| {
        total.decisions += c.decisions;
        total.single_steps += c.single_steps;
        total.stops += c.stops;
    };

    // As partidas da regra de bolso do B0, pelos lances gravados.
    for rec in &lines("regra-de-bolso.jsonl.gz")[1..] {
        let (game, mut st, _) = start(&heroes, rec);
        let decisions = rec["decisions"].as_array().expect("decisões");
        let mut tape = Tape::new(decisions.iter().map(recorded).collect());
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        add(check(&game, &mut st, &mut tape, limits));
        assert!(tape.mismatches.is_empty(), "{:?}", tape.mismatches);
    }

    // Três partidas do bot aleatório, de cada tamanho de mesa.
    let random = lines("aleatorio.jsonl.gz");
    for rec in [&random[1], &random[4], &random[7]] {
        let (game, mut st, seed) = start(&heroes, rec);
        let mut bot = RandomBot::for_game(&game, seed);
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        add(check(&game, &mut st, &mut bot, limits));
    }

    eprintln!(
        "{} decisões, {} passos um a um, {} paradas nos passos escolhidos",
        total.decisions, total.single_steps, total.stops
    );
    assert!(
        total.single_steps > 10_000,
        "o passo a passo quase não andou"
    );
    assert!(
        total.stops > 100,
        "quase nenhuma parada nos passos escolhidos"
    );
}
