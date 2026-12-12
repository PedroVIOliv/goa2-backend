//! Bot B3: the rule of thumb (planning and answers to requests) in guided mode.
//!
//! B0's recorded games are redone by the conductor with the tape (Python's answers
//! applied). At each decision Rust's `Thumb` also decides, on the same state, and is checked
//! against what Python recorded. In planning:
//!
//! - in the 16 rule-of-thumb games: the score of each hand card (the 64 bits of the f64), the
//!   card chosen, the words that the hero's generator spent (its position afterwards) and the
//!   `_text_open` answers that the decision asked for (`internos`, in the order in which Python gave them);
//! - in the search games with the material score: the scores become the search's prior
//!   (`HeuristicPrior`), recorded as the `softmax` distribution; Rust redoes the computation and compares the
//!   64 bits of each prior (the network does not leave the score: its prior is the network's).
//!
//! At each request decision (the 16 rule-of-thumb games): each option's score (the 64 bits
//! of the f64, `null` where Python computed no score), the answer, the hero generator's position before
//! and after the decision (a draw that decides nothing also counts), the text readings and
//! defense rehearsals that the decision asked for (`internos`) and, in the upgrade, the rehearsal scores. Nothing leads
//! the generator to the recorded position: a draw divergence shows up where it is born and the game goes on
//! with Python's answer.

mod support;

use goa2::domain::state::{Game, State};
use goa2::py::float_sum;
use goa2_bot::tape::Tape;
use goa2_bot::{Agent, Answer, Ask, Config, Coverage, Limits, MoveLog, Plan, Style, Thumb, play};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use support::{heroes, lines, recorded, start};

/// Production rules (09/12/2026): the dry run no longer counts the optional discard of Brogan's Throwing
/// Axe as "does something" (`probe::decision`), so the live agent's score of the Axe drops where no
/// enemy is in range 2: Python's recording (the fork's dry run) still counts it. The two
/// scores are in the recorded Arien x Brogan game, decisions 101 and 136; every other score is equal.
const AXE_FIX_SCORES: u32 = 2;

/// What the guided test counts and what diverges.
#[derive(Default)]
struct Report {
    decisions: u32,
    cards: u32,
    equal: u32,
    /// Decisions in which the card Rust chose is the recorded one.
    chosen: u32,
    /// Decisions in which the generator ended at the recorded position.
    words: u32,
    /// Decisions in which the `internos` (the `_text_open` answers) are the recorded ones.
    texts: u32,
    /// The live server agent's scores (`exact_cards=True`): cards checked and equal.
    exact_cards: u32,
    exact_equal: u32,
    /// Throwing Axe scored lower than Python's (see `AXE_FIX_SCORES`): not counted as a divergence.
    exact_axe_fix: u32,
    /// Cards scored with no recorded score to check (the search with the network).
    unchecked: u32,
    /// The recorded hero queries (`sondas`, probes: `_enraged`, `_rune_active`): how many, how many
    /// equal, and how many came out true (the check wants both sides).
    probes: u32,
    probes_equal: u32,
    probes_true: u32,
    diverged: Vec<String>,
    /// The same, in the request decisions.
    input_diverged: Vec<String>,
    coverage: Coverage,
    /// The benchmark: the time spent only inside `plan_scored`.
    spent: std::time::Duration,
    /// Request decisions checked, and how many per request type.
    inputs: u32,
    kinds: BTreeMap<String, u32>,
    /// The options scored and how many scores (or absences of a score) equal to the recorded ones.
    options: u32,
    options_equal: u32,
    /// Equal answers; equal generator position before and after; equal `internos`.
    answers: u32,
    words_before: u32,
    words_after: u32,
    internals: u32,
    /// Defense rehearsals done, and how many blocked; upgrade rehearsals checked.
    rehearsals: u32,
    rehearsals_blocking: u32,
    upgrade_trials: u32,
    /// The benchmark: the time spent only inside `answer_scored`.
    spent_inputs: std::time::Duration,
}

impl Report {
    fn diverge(&mut self, what: String) {
        if self.diverged.len() < 40 {
            self.diverged.push(what);
        }
    }

    fn diverge_input(&mut self, what: String) {
        if self.input_diverged.len() < 40 {
            self.input_diverged.push(what);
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

/// The computation is the same bit for bit on Linux (Python's libm is Rust's); on another system `exp`
/// may differ in the last bit, so there the tolerance holds.
fn same(mine: f64, theirs: f64) -> bool {
    if cfg!(target_os = "linux") {
        mine.to_bits() == theirs.to_bits()
    } else {
        (mine - theirs).abs() <= 1e-12 * theirs.abs().max(1e-300)
    }
}

/// `_normalize_weights`: the softmax of the scores, shifted by the largest, in the order of the keys.
fn softmax(scores: &[f64]) -> Vec<f64> {
    let hi = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = scores.iter().map(|w| (w - hi).exp()).collect();
    // Python's `sum` is compensated (3.12 onward), not the left-to-right sum.
    let total = float_sum(exps.iter().copied());
    exps.iter().map(|e| e / total).collect()
}

/// The tape with a `Thumb` beside it: in each planning Rust also decides and checks.
struct Guided<'a> {
    tape: Tape,
    thumb: Thumb,
    /// The live server's agent, only for the scores (does not draw).
    live: Thumb,
    decisions: &'a [Value],
    name: &'a str,
    /// The search with the material score has the rule of thumb's priors; the one with the network, the network's.
    material_priors: bool,
    report: Report,
}

impl Guided<'_> {
    fn rule_of_thumb(&mut self, game: &Game, st: &State, hero: u8, rec: &Value) {
        let at = self.tape.played();
        let words = |i: usize| rec["words"][i].as_u64().unwrap_or(u64::MAX);
        let before = self.thumb.words_drawn(hero);
        if before == words(0) {
            self.report.words_before += 1;
        } else {
            self.report.diverge(format!(
                "{} decision {at}: Rust generator at {before} words before planning, Python at {}",
                self.name,
                words(0)
            ));
        }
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
                        "{} decision {at} (round {} turn {}), {}: score of {} Rust {m} ({}), Python {} ({})",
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
        // The live server's agent, over the same state: asks the engine's menu.
        if let Some(recorded) = rec["scores_exatas"].as_array() {
            let mut exact = Vec::new();
            self.live.score_hand(game, st, hero, &mut exact);
            let r = &mut self.report;
            for (i, m) in exact.iter().enumerate() {
                r.exact_cards += 1;
                match recorded.get(i).and_then(bits) {
                    Some(t) if same(*m, t) => r.exact_equal += 1,
                    Some(t) if ids[i] == "throwing_axe" && *m < t => r.exact_axe_fix += 1,
                    other => r.diverge(format!(
                        "{} decision {at} (exact_cards), {}: score of {} Rust {m} ({}), Python {}",
                        self.name,
                        rec["who"],
                        ids[i],
                        hex(*m),
                        other.map_or("-".into(), hex),
                    )),
                }
            }
        }
        // The text's hero queries (Ursafar's `_enraged`, Snorri's `_rune_active`), in every
        // decision of theirs and not only where the text reading reaches them.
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
                    "{} decision {at}, {}: {what} Rust {mine}, Python {theirs}",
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
                "{} decision {at}: card Rust {chosen:?}, Python {}",
                self.name, rec["answer"]
            ));
        }
        let drawn = self.thumb.words_drawn(hero);
        if drawn == words(1) {
            r.words += 1;
        } else {
            r.diverge(format!(
                "{} decision {at}: Rust generator at {drawn} words, Python at {}",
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
                "{} decision {at}: text readings Rust {got:?}, Python {expected:?}",
                self.name
            ));
        }
    }

    /// A request decision: Rust decides over the same state and is checked against the recorded one.
    fn rule_of_thumb_input(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
        rec: &Value,
        at: usize,
        theirs: Option<Answer>,
    ) {
        let owner = ask.owner;
        let words = |i: usize| rec["words"][i].as_u64().unwrap_or(u64::MAX);
        let before = self.thumb.words_drawn(owner);
        let mut scores: Vec<Option<f64>> = Vec::new();
        let started = std::time::Instant::now();
        let mine = self.thumb.answer_scored(game, st, ask, Some(&mut scores));
        self.report.spent_inputs += started.elapsed();
        let texts = self.thumb.take_text_trace();
        let defenses = self.thumb.take_defense_trace();
        let kind = ask.request.kind.name();
        let r = &mut self.report;
        let place = format!(
            "{} decision {at} ({kind}, round {} turn {}), {}",
            self.name, rec["round"], rec["turn"], rec["who"]
        );
        r.inputs += 1;
        *r.kinds.entry(kind.to_string()).or_default() += 1;
        if before == words(0) {
            r.words_before += 1;
        } else {
            r.diverge_input(format!(
                "{place}: Rust generator at {before} words before the decision, Python at {}",
                words(0)
            ));
        }
        let recorded: Vec<Option<f64>> = rec["scores"]
            .as_array()
            .map(|a| a.iter().map(bits).collect())
            .unwrap_or_default();
        if recorded.len() != scores.len() {
            r.diverge_input(format!(
                "{place}: {} scores in Rust, {} in Python",
                scores.len(),
                recorded.len()
            ));
        }
        for (i, m) in scores.iter().enumerate() {
            r.options += 1;
            let t = recorded.get(i).copied().flatten();
            let equal = match (m, t) {
                (Some(m), Some(t)) => same(*m, t),
                (None, None) => true,
                _ => false,
            };
            if equal {
                r.options_equal += 1;
            } else {
                r.diverge_input(format!(
                    "{place}: score of option {i} ({}) Rust {} ({}), Python {} ({})",
                    rec["opts"][i],
                    m.map_or("-".into(), |m| m.to_string()),
                    m.map_or("-".into(), hex),
                    t.map_or("-".into(), |t| t.to_string()),
                    t.map_or("-".into(), hex),
                ));
            }
        }
        if mine == theirs {
            r.answers += 1;
        } else {
            r.diverge_input(format!(
                "{place}: answer Rust {mine:?}, Python {} ({theirs:?})",
                rec["answer"]
            ));
        }
        let drawn = self.thumb.words_drawn(owner);
        if drawn == words(1) {
            r.words_after += 1;
        } else {
            r.diverge_input(format!(
                "{place}: Rust generator at {drawn} words after, Python at {}",
                words(1)
            ));
        }
        // `internos`: the text readings and the defense rehearsals, in the order in which Python gave them.
        let recorded_internals = |what: &str| -> Vec<(String, Option<bool>)> {
            rec["internos"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|i| i[0] == what)
                        .map(|i| (i[1].as_str().unwrap_or("?").to_string(), i[2].as_bool()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let named =
            |l: Vec<(goa2::domain::state::CardId, Option<bool>)>| -> Vec<(String, Option<bool>)> {
                l.into_iter()
                    .map(|(c, v)| (game.cards[c as usize].id.clone(), v))
                    .collect()
            };
        let (texts, defenses) = (named(texts), named(defenses));
        r.rehearsals += defenses.len() as u32;
        r.rehearsals_blocking += defenses.iter().filter(|d| d.1 == Some(true)).count() as u32;
        if texts == recorded_internals("text_open")
            && defenses == recorded_internals("rehearse_defense")
        {
            r.internals += 1;
        } else {
            r.diverge_input(format!(
                "{place}: internos Rust text {texts:?} defense {defenses:?}, Python text {:?} defense {:?}",
                recorded_internals("text_open"),
                recorded_internals("rehearse_defense")
            ));
        }
        // The upgrade rehearsal: the lives ahead of each card offered.
        if ask.request.kind != goa2::engine::ReqKind::UpgradePhase {
            return;
        }
        match (
            rec["upgrade_scores"].as_object(),
            self.thumb.upgrade_scores(),
        ) {
            (None, None) => {}
            (Some(expected), Some((hero, mine))) => {
                r.upgrade_trials += 1;
                let hero_id = &game.heroes[*hero as usize].id;
                let cards = expected.get(hero_id).and_then(Value::as_object);
                let equal = cards.is_some_and(|cards| {
                    cards.len() == mine.len()
                        && mine.iter().all(|(c, m)| {
                            cards
                                .get(&game.cards[*c as usize].id)
                                .and_then(bits)
                                .is_some_and(|t| same(*m, t))
                        })
                });
                if !equal {
                    r.diverge_input(format!(
                        "{place}: upgrade scores Rust {mine:?}, Python {expected:?}"
                    ));
                }
            }
            (expected, trial) => r.diverge_input(format!(
                "{place}: upgrade rehearsal Rust {trial:?}, Python {expected:?}"
            )),
        }
    }

    fn search_card(&mut self, game: &Game, st: &State, hero: u8, rec: &Value) {
        let at = self.tape.played();
        let mut scores = Vec::new();
        self.thumb.score_hand(game, st, hero, &mut scores);
        if !self.material_priors {
            // The search's prior with the network is the network's: there is no rule-of-thumb score to check.
            // Rust scores the hand anyway (the path must not break nor give a score that is not a number).
            self.report.decisions += 1;
            self.report.unchecked += scores.len() as u32;
            if scores.iter().any(|s| !s.is_finite()) {
                self.report.diverge(format!(
                    "{} decision {at}: non-finite score {scores:?}",
                    self.name
                ));
            }
            return;
        }
        let r = &mut self.report;
        r.decisions += 1;
        let hand = &st.heroes[hero as usize].hand;
        // The search sorts by `legal`; here it is the hand, and the test checks that they are the same list.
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
                "{} decision {at}: legal {legal:?} is not the hand {ids:?}",
                self.name
            ));
            return;
        }
        // A single card in the hand: the search does not even compute the prior (`len(root_legal) == 1`).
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
                    "{} decision {at}: prior of {} Rust {} (score {}), Python {}",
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
        let decisions = self.decisions;
        let at = self.tape.played();
        let rec = decisions.get(at);
        let theirs = self.tape.answer(game, st, ask);
        if let Some(rec) = rec.filter(|r| r["tipo"] == "input") {
            self.rule_of_thumb_input(game, st, ask, rec, at, theirs);
        }
        theirs
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

fn follow(file: &str, expected_games: usize, checking: bool, style: Style) -> Report {
    let heroes = heroes();
    let games = lines(file);
    let mut total = Report::default();
    for rec in &games[1..] {
        let name = rec["name"].as_str().expect("name");
        let (game, mut st, seed) = start(&heroes, rec);
        let decisions = rec["decisions"].as_array().expect("decisions");
        let mut thumb = Thumb::new(&game, seed, Config::production()).with_style(style);
        // The benchmark measures without the check (the trace and the coverage cost time).
        thumb.trace_text(checking);
        thumb.track_coverage(checking);
        let mut guided = Guided {
            tape: Tape::new(decisions.iter().map(recorded).collect()),
            thumb,
            live: Thumb::new(&game, seed, Config::live()).with_style(style),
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
        let mut r = guided.report;
        // The coverage is the `Thumb`'s at the end of the game (the answers to requests after the last
        // planning count too).
        if let Some(c) = guided.thumb.coverage() {
            r.coverage = c.clone();
        }
        total.decisions += r.decisions;
        total.cards += r.cards;
        total.equal += r.equal;
        total.chosen += r.chosen;
        total.words += r.words;
        total.texts += r.texts;
        total.exact_cards += r.exact_cards;
        total.exact_equal += r.exact_equal;
        total.exact_axe_fix += r.exact_axe_fix;
        total.unchecked += r.unchecked;
        total.probes += r.probes;
        total.probes_equal += r.probes_equal;
        total.probes_true += r.probes_true;
        total.diverged.extend(r.diverged);
        total.input_diverged.extend(r.input_diverged);
        total.coverage.merge(&r.coverage);
        total.spent += r.spent;
        total.inputs += r.inputs;
        for (k, n) in r.kinds {
            *total.kinds.entry(k).or_default() += n;
        }
        total.options += r.options;
        total.options_equal += r.options_equal;
        total.answers += r.answers;
        total.words_before += r.words_before;
        total.words_after += r.words_after;
        total.internals += r.internals;
        total.rehearsals += r.rehearsals;
        total.rehearsals_blocking += r.rehearsals_blocking;
        total.upgrade_trials += r.upgrade_trials;
        total.spent_inputs += r.spent_inputs;
    }
    assert_eq!(games.len() - 1, expected_games, "{file}");
    total
}

/// The 16 rule-of-thumb games, once only for the two tests that check them.
fn rule_of_thumb_games() -> &'static Report {
    static RUN: OnceLock<Report> = OnceLock::new();
    RUN.get_or_init(|| follow("regra-de-bolso.jsonl.gz", 16, true, Style::legacy()))
}

#[test]
fn the_rule_of_thumb_planning_matches_the_recorded_scores() {
    let r = rule_of_thumb_games();
    eprintln!(
        "rule of thumb: {} planning decisions, {} cards ({} equal scores), {} equal cards chosen, \
         {} equal generator positions, {} equal text readings, {} divergences",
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
        "{} divergences; the first ones:\n{}",
        r.diverged.len(),
        r.diverged.join("\n")
    );
    assert_eq!(r.equal, r.cards);
    assert_eq!(r.chosen, r.decisions);
    assert_eq!(r.words, r.decisions);
    assert_eq!(r.texts, r.decisions);
    // The live server agent's scores: one per card, recorded by Python.
    eprintln!(
        "live server (exact_cards): {} cards, {} equal scores",
        r.exact_cards, r.exact_equal
    );
    assert_eq!(
        r.exact_cards, r.cards,
        "the fixture does not bring `scores_exatas`"
    );
    assert_eq!(r.exact_equal + r.exact_axe_fix, r.exact_cards);
    assert_eq!(
        r.exact_axe_fix, AXE_FIX_SCORES,
        "the Throwing Axe scores that the fix lowers"
    );
    eprintln!(
        "hero queries (`_enraged`, `_rune_active`): {} recorded, {} equal, {} true",
        r.probes, r.probes_equal, r.probes_true
    );
    assert!(r.probes > 0, "the fixture does not bring `sondas`");
    assert_eq!(r.probes_equal, r.probes);
}

#[test]
fn the_rule_of_thumb_answers_match_the_recorded_ones() {
    let r = rule_of_thumb_games();
    eprintln!(
        "rule of thumb: {} request decisions, {} scored options ({} equal scores), {} equal answers, \
         {} equal generator positions before and {} after, {} equal internos, {} divergences",
        r.inputs,
        r.options,
        r.options_equal,
        r.answers,
        r.words_before,
        r.words_after,
        r.internals,
        r.input_diverged.len()
    );
    eprintln!(
        "defense rehearsals: {} ({} blocked); upgrade rehearsals checked: {}",
        r.rehearsals, r.rehearsals_blocking, r.upgrade_trials
    );
    for (kind, n) in &r.kinds {
        eprintln!("request {kind}: {n} decisions");
    }
    assert!(
        r.input_diverged.is_empty(),
        "{} divergences; the first ones:\n{}",
        r.input_diverged.len(),
        r.input_diverged.join("\n")
    );
    // All the engine's request types appear in the recorded games (`CONFIRM_PASSIVE` only in the
    // games up to level 8, which opens the supreme card's optional passive).
    for kind in [
        "CHOOSE_ACTION",
        "CHOOSE_ACTOR",
        "SELECT_UNIT",
        "SELECT_HEX",
        "SELECT_CARD",
        "SELECT_CARD_OR_PASS",
        "SELECT_NUMBER",
        "SELECT_OPTION",
        "SELECT_UNIT_OR_TOKEN",
        "CONFIRM_PASSIVE",
        "CHOOSE_RESPAWN",
        "CHOOSE_RESPAWN_HEX",
        "UPGRADE_PHASE",
    ] {
        assert!(r.kinds.contains_key(kind), "no recorded game has {kind}");
    }
    // The `choose_input` paths that only some games bring (`h-1v1-mortimer-swift` and
    // `h-1v1-rowenna-nebkher` exist for them), plus the rehearsal of each kind and the defense's.
    for path in [
        "answer:unit:clear_targets",
        "answer:unit:token_closes_text",
        "answer:trials:piece_choice",
        "answer:trials:play_out:SELECT_NUMBER",
        "answer:trials:play_out:SELECT_CARD",
        "answer:trials:play_out:SELECT_UNIT",
        "answer:defense:rehearsed:true",
        "answer:defense:rehearsed:false",
        "answer:upgrade:trial",
        "answer:CONFIRM_PASSIVE",
    ] {
        assert!(
            r.coverage.0.contains_key(path),
            "no recorded decision goes through {path}"
        );
    }
    assert_eq!(r.options_equal, r.options);
    assert_eq!(r.answers, r.inputs);
    assert_eq!(r.words_after, r.inputs);
    assert_eq!(r.internals, r.inputs);
    // The plannings also start with the generator at the recorded position (nothing leads it there).
    assert_eq!(r.words_before, r.inputs + r.decisions);
}

#[test]
fn the_search_planning_with_the_network_leaf_scores_every_hand() {
    let r = follow("busca-rede.jsonl.gz", 5, true, Style::legacy());
    eprintln!(
        "search with the network: {} planning decisions, {} scored cards (the prior is the network's: nothing to check), {} problems",
        r.decisions,
        r.unchecked,
        r.diverged.len()
    );
    assert!(r.unchecked > 0);
    assert!(r.diverged.is_empty(), "{:?}", r.diverged);
}

#[test]
fn the_search_priors_with_the_material_leaf_match_the_recorded_ones() {
    let r = follow("busca-material.jsonl.gz", 5, true, Style::legacy());
    eprintln!(
        "search with the material score: {} planning decisions, {} priors ({} equal), {} divergences",
        r.decisions,
        r.cards,
        r.equal,
        r.diverged.len()
    );
    assert!(
        r.diverged.is_empty(),
        "{} divergences; the first ones:\n{}",
        r.diverged.len(),
        r.diverged.join("\n")
    );
    assert_eq!(r.equal, r.cards);
}

/// The benchmark: planning decisions per second in the 16 rule-of-thumb games, measuring only
/// `plan_scored` (the engine between decisions stays out). Run on one core:
/// `taskset -c 4 nice -n 19 cargo test --release -p goa2-bot --test guided planning_ruler -- --ignored --nocapture`.
/// Python's equivalent is `tools/conferencia/bot/regua.py --grupo planejamento`. Each pass plays the
/// games twice, with the old rule of thumb (`Style::legacy`, the card economy off) and with the
/// default style, so the cost of the card economy is the difference between the two rows.
#[test]
#[ignore = "speed benchmark, checks nothing"]
fn planning_ruler() {
    let passes = 7;
    for (name, style) in [("legacy", Style::legacy()), ("default", Style::default())] {
        let mut rates = Vec::new();
        let mut decisions = 0;
        for pass in 0..passes {
            let r = follow("regra-de-bolso.jsonl.gz", 16, false, style);
            decisions = r.decisions;
            let seconds = r.spent.as_secs_f64();
            rates.push(f64::from(r.decisions) / seconds);
            eprintln!(
                "{name} pass {pass}: {} decisions in {:.4} s: {:.0} decisions/s ({:.1} us per decision)",
                r.decisions,
                seconds,
                rates[pass],
                1e6 * seconds / f64::from(r.decisions)
            );
        }
        rates.sort_by(f64::total_cmp);
        eprintln!(
            "benchmark {name}: {decisions} planning decisions per pass; median {:.0} decisions/s, best {:.0}, worst {:.0}",
            rates[passes / 2],
            rates[passes - 1],
            rates[0]
        );
    }
}
