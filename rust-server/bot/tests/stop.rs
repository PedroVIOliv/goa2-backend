//! M2: the stop before a step (`engine::process_stack_until`) in recorded games.
//!
//! At each decision of each game the test copies the state, applies the move twice on the copy and
//! compares both with the state that the conductor (with the usual `process_stack`) hands to the
//! next decision:
//!   1. **step by step**: stops before every step and goes on one at a time to the next request;
//!   2. **at a chosen step**: stops before each `ResolveCombat` and each
//!      `ConfirmResolution`, checks that the step is on top and that there is no open request, and goes on.
//!
//! The games are B0's 16 rule-of-thumb ones (following the recorded moves) and the 9 of the random
//! bot (3 of them here, so the test does not weigh too much); the whole state is compared by `Debug`.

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

/// The state after the move, run by the variant under test, waiting for the next decision.
struct Checker {
    single: Option<State>,
    chosen: Option<State>,
    counts: Counts,
}

/// Applies the move on a copy, like the conductor, but leaves the stack for `run`.
fn apply_then(game: &Game, st: &mut State, mv: &Move, run: impl FnOnce(&Game, &mut State)) {
    match *mv {
        Move::Plan { hero, plan } => {
            match plan {
                Plan::Commit(card) => commit_card(game, st, hero, card),
                Plan::Finish => finish_planning(game, st, hero),
                Plan::Pass => pass_turn(game, st, hero),
            }
            .expect("recorded move");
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
            submit_input(st, sel).expect("recorded answer");
            run(game, st);
        }
    }
}

/// Stops before every step, except the first of each call, until there is a request or the stack empties.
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

/// Stops before each chosen step, checks the top and goes on only with that step; the rest runs loose.
fn at_chosen_steps(game: &Game, st: &mut State, counts: &mut Counts) {
    loop {
        let halt = process_stack_until(game, st, |_, top| is_chosen(&top.step));
        if halt != Halt::Stopped {
            return;
        }
        assert!(st.request.is_none(), "stopped with an open request");
        assert!(
            st.stack.last().is_some_and(|f| is_chosen(&f.step)),
            "stopped, but the step on top is not the chosen one"
        );
        counts.stops += 1;
        // Lets the chosen step run on its own (the condition lets it pass once).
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
            "{what}: the state differs before decision {at}, at byte {i}:\n  normal : ...{}\n  stopped: ...{}",
            &a[lo..(i + 120).min(a.len())],
            &b[lo..(i + 120).min(b.len())]
        );
    }
}

impl Observer for Checker {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let at = self.counts.decisions;
        if let Some(prev) = self.single.take() {
            same(st, &prev, "step by step", at);
        }
        if let Some(prev) = self.chosen.take() {
            same(st, &prev, "stop at the chosen steps", at);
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

/// Plays the whole game through the conductor and also checks the final state.
fn check<A: Agent>(game: &Game, st: &mut State, agent: &mut A, limits: Limits) -> Counts {
    let mut checker = Checker {
        single: None,
        chosen: None,
        counts: Counts::default(),
    };
    play(game, st, agent, limits, &mut checker).expect("the game ends");
    let at = checker.counts.decisions;
    same(
        st,
        &checker.single.take().expect("move"),
        "step by step, at the end",
        at,
    );
    same(
        st,
        &checker.chosen.take().expect("move"),
        "stop at the chosen steps, at the end",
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

    // B0's rule-of-thumb games, by the recorded moves.
    for rec in &lines("regra-de-bolso.jsonl.gz")[1..] {
        let (game, mut st, _) = start(&heroes, rec);
        let decisions = rec["decisions"].as_array().expect("decisions");
        let mut tape = Tape::new(decisions.iter().map(recorded).collect());
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        add(check(&game, &mut st, &mut tape, limits));
        assert!(tape.mismatches.is_empty(), "{:?}", tape.mismatches);
    }

    // Three random-bot games, of each table size.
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
        "{} decisions, {} steps one by one, {} stops at the chosen steps",
        total.decisions, total.single_steps, total.stops
    );
    assert!(total.single_steps > 10_000, "step by step barely moved");
    assert!(total.stops > 100, "almost no stop at the chosen steps");
}
