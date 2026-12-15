//! Bot B8: the search checked against Python.
//!
//! **Proof 1** (the 5 search games with the material score, recorded in B0 with 9, 16 and 32
//! simulations): the conductor redoes each game with the tape (Python's answers applied) and, at
//! each search decision, Rust also searches, on the same state, with the team's rule of thumb
//! seeded like Python's and the search generator born from the same 256-bit seed. The following is checked,
//! decision by decision:
//!
//! - the prior of each root option (the 64 bits of the f64);
//! - in each simulation: the words the search generator spent (before and after), those the team's rule
//!   of thumb spent, the root option that took the visit, the depth, the score of each
//!   leaf asked for and the value returned to the root (the 64 bits);
//! - per root option: visits, sum and sum of squares of the values, and the same for the root;
//! - the most robust child, the move after the lock and whether the search did not even simulate (a single move, or the
//!   favorite alone with fewer than 16 simulations).
//!
//! The failure message names the game, the decision, the simulation and the option. Nothing leads a generator to the
//! recorded position: a divergence shows up where it is born and the game goes on with Python's answer.
//! Linux checks the bits; on another system the computation may differ in the last bit (`exp`, `tanh`,
//! `ln` come from each one's libm) and the test only reports.

mod support;

use goa2::domain::state::{Game, State};
use goa2_bot::net::Net;
use goa2_bot::search::{
    Control, HybridLeaf, Key, Leaf, LeafAt, Material, NetValue, Query, Reach, Root, RootKind,
    Search, SearchConfig, SearchError, SimTrace, Skipped, StableValue, Thumbs, Watch, hand_keys,
    request_keys,
};
use goa2_bot::tape::Tape;
use goa2_bot::tensor::boundary::Boundary;
use goa2_bot::tensor::decision::Translator;
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::{Agent, Answer, Ask, Config, Limits, Memos, MoveLog, Plan, Style, Thumb, play};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use support::{fixtures, heroes, lines, recorded, start};

/// The decimal integer of a seed (up to 256 bits) in bytes, most significant first.
fn decimal_to_be(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = vec![0];
    for digit in text.bytes() {
        assert!(digit.is_ascii_digit(), "seed {text:?}");
        let mut carry = u32::from(digit - b'0');
        for b in bytes.iter_mut().rev() {
            let v = u32::from(*b) * 10 + carry;
            *b = (v & 0xff) as u8;
            carry = v >> 8;
        }
        while carry > 0 {
            bytes.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    bytes
}

fn bits(hex: &Value) -> Option<f64> {
    hex.as_str()
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .map(f64::from_bits)
}

fn hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

/// On Linux the computation is the same bit for bit (Python's libm is Rust's); on another system the last
/// bit may differ.
fn same(mine: f64, theirs: f64) -> bool {
    if cfg!(target_os = "linux") {
        mine.to_bits() == theirs.to_bits()
    } else {
        (mine - theirs).abs() <= 1e-9 * theirs.abs().max(1e-300)
    }
}

/// Where the hybrid leaf takes the network's score from: the one recorded by Python (proof 2, the network out of the
/// computation) or the real network (proof 3).
enum Source {
    Feed(Option<f64>),
    Net(Box<NetValue>),
}

impl StableValue for Source {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        match self {
            Source::Feed(next) => next
                .take()
                .ok_or(SearchError::Leaf("no recorded note for this leaf")),
            Source::Net(net) => net.value(game, st, boundary, viewer),
        }
    }
}

/// What a team's leaf saw in a search leaf.
struct LeafSeen {
    /// The score Python recorded and the one the leaf gave.
    note: f64,
    mine: f64,
    /// The words of the leaf's rule of thumb, before and after, in Rust and in Python.
    words: (u64, u64),
    theirs: (u64, u64),
    reach: Reach,
}

/// A team's hybrid leaf with the decision's recorded scores beside it: gives the score and keeps what
/// the check needs (the leaf's rule-of-thumb generator, leaf by leaf).
struct Judge {
    leaf: HybridLeaf<Source>,
    notes: VecDeque<(f64, u64, u64)>,
    seen: Vec<LeafSeen>,
}

impl Judge {
    fn new(thumb: Thumb, source: Source) -> Judge {
        Judge {
            leaf: HybridLeaf::new(thumb, source),
            notes: VecDeque::new(),
            seen: Vec::new(),
        }
    }

    /// The decision's recorded leaves, in the order in which the simulations ask for them.
    fn load(&mut self, rec: &Value) {
        self.notes.clear();
        self.seen.clear();
        for sim in rec["sims"].as_array().into_iter().flatten() {
            for l in sim["leaves"].as_array().into_iter().flatten() {
                self.notes.push_back((
                    bits(&l[0]).unwrap_or(f64::NAN),
                    l[1].as_u64().unwrap_or(u64::MAX),
                    l[2].as_u64().unwrap_or(u64::MAX),
                ));
            }
        }
    }
}

impl Leaf for Judge {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        let (note, w0, w1) = self
            .notes
            .pop_front()
            .ok_or(SearchError::Leaf("a leaf the Python never asked for"))?;
        if let Source::Feed(next) = self.leaf.value_source_mut() {
            *next = Some(note);
        }
        let before = self.leaf.words_drawn();
        let out = self.leaf.value(at);
        if let Source::Feed(next) = self.leaf.value_source_mut() {
            *next = None;
        }
        let mine = out?;
        self.seen.push(LeafSeen {
            note,
            mine,
            words: (before, self.leaf.words_drawn()),
            theirs: (w0, w1),
            reach: self.leaf.last().map_or(Reach::Already, |(r, _)| r),
        });
        Ok(mine)
    }
}

/// The error the check tolerates in the network's score (`|a - b| / max(1, |b|)`, that of `rede.json`).
const NET_TOLERANCE: f64 = 1e-5;

fn close(mine: f64, theirs: f64) -> bool {
    (mine - theirs).abs() / theirs.abs().max(1.0) <= NET_TOLERANCE
}

/// What each simulation left, in order.
#[derive(Default)]
struct Collector {
    sims: Vec<Sim>,
}

struct Sim {
    words: (u64, u64),
    agent: (u64, u64),
    child: Option<usize>,
    value: f64,
    depth: usize,
    leaves: Vec<f64>,
}

impl Watch for Collector {
    fn simulated(&mut self, t: &SimTrace<'_>) {
        self.sims.push(Sim {
            words: t.words,
            agent: t.agent_words,
            child: t.child,
            value: t.value,
            depth: t.depth,
            leaves: t.leaves.to_vec(),
        });
    }
}

/// What the test counts and what diverges.
#[derive(Default)]
struct Report {
    decisions: u32,
    simulated: u32,
    skipped_singleton: u32,
    skipped_settled: u32,
    sims: u32,
    sim_fields: u32,
    sim_fields_equal: u32,
    options: u32,
    options_equal: u32,
    priors: u32,
    priors_equal: u32,
    chosen: u32,
    chosen_equal: u32,
    /// The roots where the lock swapped the most robust child's move.
    lock_changed: u32,
    spent: std::time::Duration,
    diverged: Vec<String>,
    /// With the real network (proof 3) the score's bits differ from Python's by nature: what
    /// diverges goes to `soft`, to be read, and only the leaves and the moves are judged.
    soft_mode: bool,
    soft: Vec<String>,
    /// The leaves asked for and what the hybrid leaf did with each.
    leaves: u32,
    leaves_words_equal: u32,
    leaves_already: u32,
    leaves_played: u32,
    leaves_over: u32,
    /// Proof 3: the leaves whose network score stayed within the recorded one's tolerance and the largest difference.
    leaves_close: u32,
    leaves_compared: u32,
    leaf_worst: f64,
    /// Proof 3: decisions in which all the simulations followed Python's path, and the others.
    decisions_same_path: u32,
    decisions_other_path: u32,
    /// Proof 3: one line per decision in which the move came out different from Python's.
    moved: Vec<String>,
    /// Of those, the ones that the tie explains (the difference of the means fits in the network's tolerance).
    moved_by_tie: u32,
}

impl Report {
    fn diverge(&mut self, what: String) {
        let list = if self.soft_mode {
            &mut self.soft
        } else {
            &mut self.diverged
        };
        if list.len() < 400 {
            list.push(what);
        }
    }

    fn merge(&mut self, other: Report) {
        self.decisions += other.decisions;
        self.simulated += other.simulated;
        self.skipped_singleton += other.skipped_singleton;
        self.skipped_settled += other.skipped_settled;
        self.sims += other.sims;
        self.sim_fields += other.sim_fields;
        self.sim_fields_equal += other.sim_fields_equal;
        self.options += other.options;
        self.options_equal += other.options_equal;
        self.priors += other.priors;
        self.priors_equal += other.priors_equal;
        self.chosen += other.chosen;
        self.chosen_equal += other.chosen_equal;
        self.lock_changed += other.lock_changed;
        self.spent += other.spent;
        self.diverged.extend(other.diverged);
        self.soft.extend(other.soft);
        self.leaves += other.leaves;
        self.leaves_words_equal += other.leaves_words_equal;
        self.leaves_already += other.leaves_already;
        self.leaves_played += other.leaves_played;
        self.leaves_over += other.leaves_over;
        self.leaves_close += other.leaves_close;
        self.leaves_compared += other.leaves_compared;
        self.leaf_worst = self.leaf_worst.max(other.leaf_worst);
        self.decisions_same_path += other.decisions_same_path;
        self.decisions_other_path += other.decisions_other_path;
        self.moved.extend(other.moved);
        self.moved_by_tie += other.moved_by_tie;
    }
}

/// Python's recording of these games ran on the fork's engine at rules version 11 (production's rules); the
/// Rust has three deliberate differences from it that reach a search: the hidden draw keeps on the table the
/// tier I card the perspective sees face up (B12; Python's took it off), the dry run does not count the optional
/// discard of Brogan's Throwing Axe as "does something" (production-rules, 10/12/2026) and the turn's
/// "discarded this turn" log is cleared after the closing steps, not before them (`turn-card-fixes`, 10/12/2026:
/// one simulation of decision 52 of the six-hero game, Emmitt's, reaches a leaf that differs from Python's). In these games, from this
/// decision on, the Rust's search is no longer Python's: until it, every decision is compared bit by bit;
/// from it on, the tape only plays the recorded moves. Checked when the fixtures were recorded: with the
/// draw's filter and the Axe fix switched off, the whole of both Arien and Brogan games equals Python's, and with
/// the log cleared first the whole of the six-hero game does.
const THE_RUST_SEARCH_LEAVES_PYTHONS_AT: [(&str, u64); 3] = [
    ("m-1v1-arien-brogan-n9", 51),
    ("b-1v1-arien-brogan-n9", 51),
    ("m-3v3-razzle-min-gydion-nebkher-tali-emmitt-n9", 52),
];

struct Replay<'a> {
    tape: Tape,
    decisions: &'a [Value],
    name: &'a str,
    /// The decision from which the search is not compared (`THE_RUST_SEARCH_LEAVES_PYTHONS_AT`).
    until: Option<u64>,
    /// Per team (`Team` index): the search seed and the rule of thumb.
    seeds: [Vec<u8>; 2],
    thumbs: [Thumb; 2],
    search: Search,
    cfg: SearchConfig,
    /// Proofs 2 and 3: the leaf is the hybrid (each team's leaf rule of thumb and the network's score,
    /// the recorded one or the real one), not the material one.
    judges: Option<[Judge; 2]>,
    /// Keeps the search's errors instead of counting them as a divergence (the loop test).
    errors: Option<Vec<SearchError>>,
    report: Report,
}

impl Replay<'_> {
    /// Whether the search of the recorded decision `rec` is compared.
    fn compared(&self, rec: &Value) -> bool {
        match self.until {
            Some(until) => rec["n"].as_u64().unwrap_or(0) < until,
            None => true,
        }
    }

    fn search_decision(
        &mut self,
        game: &Game,
        st: &State,
        rec: &Value,
        root: Root<'_>,
        legal: &[Key],
    ) {
        let n = rec["n"].as_u64().unwrap_or(0);
        let name = self.name.to_string();
        let team = game.heroes[root.owner as usize].team.index();
        // Python's team rule-of-thumb agent: index 0 (red) or 3 (blue).
        let agent_index = (team * 3) as u64;
        let mut collector = Collector::default();
        let before = self.thumbs[team].words_drawn(root.owner);
        let started = std::time::Instant::now();
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg: &self.cfg,
            seed: &self.seeds[team],
        };
        let outcome = match self.judges.as_mut() {
            Some(judges) => {
                let judge = &mut judges[team];
                judge.load(rec);
                let out = self
                    .search
                    .run(&query, &mut self.thumbs[team], judge, &mut collector);
                if out.is_ok() && !judge.notes.is_empty() {
                    self.report.diverge(format!(
                        "{name} decision {n}: {} recorded leaf scores left over",
                        judge.notes.len()
                    ));
                }
                out
            }
            None => self.search.run(
                &query,
                &mut self.thumbs[team],
                &mut Material,
                &mut collector,
            ),
        };
        self.report.spent += started.elapsed();
        let after = self.thumbs[team].words_drawn(root.owner);
        let r = &mut self.report;
        r.decisions += 1;
        let outcome = match outcome {
            Ok(o) => o,
            Err(e) => {
                match self.errors.as_mut() {
                    Some(errors) => errors.push(e),
                    None => r.diverge(format!("{name} decision {n}: the search failed: {e}")),
                }
                return;
            }
        };
        let theirs_legal = rec["legal"].as_array().map_or(0, Vec::len);
        if theirs_legal != legal.len() {
            r.diverge(format!(
                "{name} decision {n}: {} options in Rust, {theirs_legal} in Python",
                legal.len()
            ));
            return;
        }
        let option_name = |j: usize| format!("{} ({})", j, rec["legal"][j]);

        // Whether the search did not even simulate.
        let skipped = match outcome.skipped {
            Some(Skipped::Singleton) => Some("singleton"),
            Some(Skipped::Settled) => Some("settled"),
            None => None,
        };
        if skipped != rec["skipped"].as_str() {
            r.diverge(format!(
                "{name} decision {n}: skipped? Rust {skipped:?}, Python {}",
                rec["skipped"]
            ));
            return;
        }
        match skipped {
            Some("singleton") => r.skipped_singleton += 1,
            Some(_) => r.skipped_settled += 1,
            None => r.simulated += 1,
        }

        // The priors of each option.
        let priors = self.search.priors();
        for (j, theirs) in rec["priors"].as_array().expect("priors").iter().enumerate() {
            let mine = priors.get(j).copied();
            r.priors += 1;
            match (mine, bits(theirs)) {
                (Some(m), Some(t)) if same(m, t) => r.priors_equal += 1,
                (None, None) => r.priors_equal += 1,
                (m, t) => r.diverge(format!(
                    "{name} decision {n} option {}: prior Rust {}, Python {}",
                    option_name(j),
                    m.map_or("-".into(), hex),
                    t.map_or("-".into(), hex)
                )),
            }
        }

        // Each simulation. With the real network's score the bits differ: it is compared within its tolerance.
        let soft = r.soft_mode;
        let eq = move |mine: f64, theirs: f64| {
            if soft {
                close(mine, theirs)
            } else {
                same(mine, theirs)
            }
        };
        let sims = rec["sims"].as_array().expect("sims");
        // All the simulations followed Python's path (words drawn, option, depth).
        let mut path_ok = collector.sims.len() == sims.len();
        if collector.sims.len() != sims.len() {
            r.diverge(format!(
                "{name} decision {n}: {} simulations in Rust, {} in Python",
                collector.sims.len(),
                sims.len()
            ));
        }
        for (i, (mine, theirs)) in collector.sims.iter().zip(sims).enumerate() {
            r.sims += 1;
            let mut check = |what: &str, ok: bool, mine: String, theirs: String| {
                r.sim_fields += 1;
                if ok {
                    r.sim_fields_equal += 1;
                } else {
                    r.diverge(format!(
                        "{name} decision {n} simulation {i}: {what} Rust {mine}, Python {theirs}"
                    ));
                }
            };
            let w = theirs["w"].as_array().expect("w");
            let (w0, w1) = (
                w[0].as_u64().unwrap_or(u64::MAX),
                w[1].as_u64().unwrap_or(u64::MAX),
            );
            check(
                "search words",
                mine.words == (w0, w1),
                format!("{:?}", mine.words),
                format!("({w0}, {w1})"),
            );
            // The team's rule-of-thumb words: its own in the `ag` list, or none spent.
            let theirs_agent = theirs["ag"]
                .as_array()
                .and_then(|l| l.iter().find(|a| a[0].as_u64() == Some(agent_index)))
                .map(|a| {
                    (
                        a[1].as_u64().unwrap_or(u64::MAX),
                        a[2].as_u64().unwrap_or(u64::MAX),
                    )
                });
            let agent_ok = theirs_agent.map_or(mine.agent.0 == mine.agent.1, |t| t == mine.agent);
            check(
                "rule-of-thumb words",
                agent_ok,
                format!("{:?}", mine.agent),
                format!("{theirs_agent:?}"),
            );
            path_ok &= agent_ok
                && mine.words == (w0, w1)
                && mine.child == theirs["child"].as_u64().map(|c| c as usize)
                && Some(mine.depth as u64) == theirs["depth"].as_u64();
            check(
                "root option",
                mine.child == theirs["child"].as_u64().map(|c| c as usize),
                format!("{:?}", mine.child),
                theirs["child"].to_string(),
            );
            check(
                "depth",
                Some(mine.depth as u64) == theirs["depth"].as_u64(),
                mine.depth.to_string(),
                theirs["depth"].to_string(),
            );
            // With the network, each leaf is `[score, leaf words before, after]`.
            let leaves: Vec<Option<f64>> = theirs["leaves"]
                .as_array()
                .expect("leaves")
                .iter()
                .map(|l| if l.is_array() { bits(&l[0]) } else { bits(l) })
                .collect();
            check(
                "leaves",
                leaves.len() == mine.leaves.len()
                    && leaves
                        .iter()
                        .zip(&mine.leaves)
                        .all(|(t, m)| t.is_some_and(|t| eq(*m, t))),
                format!(
                    "{:?}",
                    mine.leaves.iter().map(|v| hex(*v)).collect::<Vec<_>>()
                ),
                theirs["leaves"].to_string(),
            );
            check(
                "valor",
                bits(&theirs["v"]).is_some_and(|t| eq(mine.value, t)),
                hex(mine.value),
                theirs["v"].to_string(),
            );
        }

        // The hybrid leaf, leaf by leaf: the leaf's rule-of-thumb words and how it reached the score.
        if let Some(judges) = self.judges.as_ref() {
            let seen = &judges[team].seen;
            for (k, l) in seen.iter().enumerate() {
                r.leaves += 1;
                match l.reach {
                    Reach::Already => r.leaves_already += 1,
                    Reach::Played => r.leaves_played += 1,
                    Reach::Over => r.leaves_over += 1,
                }
                if l.words == l.theirs {
                    r.leaves_words_equal += 1;
                } else if !soft || path_ok {
                    r.diverge(format!(
                        "{name} decision {n} leaf {k}: leaf words Rust {:?}, Python {:?}",
                        l.words, l.theirs
                    ));
                }
                // The end of the game is worth exactly -1 or 1, and the network never gives that.
                let python_over = l.note.abs() == 1.0;
                if (l.reach == Reach::Over) != python_over && (!soft || path_ok) {
                    r.diverge(format!(
                        "{name} decision {n} leaf {k}: game over? Rust {:?}, Python score {}",
                        l.reach,
                        hex(l.note)
                    ));
                }
                if soft && path_ok {
                    r.leaves_compared += 1;
                    let diff = (l.mine - l.note).abs() / l.note.abs().max(1.0);
                    r.leaf_worst = r.leaf_worst.max(diff);
                    if diff <= NET_TOLERANCE {
                        r.leaves_close += 1;
                    } else {
                        r.diverge(format!(
                            "{name} decision {n} leaf {k}: network score Rust {} Python {} (difference {diff:.2e})",
                            l.mine, l.note
                        ));
                    }
                }
            }
        }
        if soft {
            if path_ok {
                r.decisions_same_path += 1;
            } else {
                r.decisions_other_path += 1;
            }
        }

        // The statistics of each option and of the root.
        let stats = self.search.root_stats();
        for (j, theirs) in rec["stats"].as_array().expect("stats").iter().enumerate() {
            r.options += 1;
            let mine = stats.get(j).copied().flatten();
            let theirs_stat = theirs.as_array().map(|s| {
                (
                    s[0].as_u64().unwrap_or(u64::MAX),
                    bits(&s[1]).unwrap_or(f64::NAN),
                    bits(&s[2]).unwrap_or(f64::NAN),
                )
            });
            let equal = match (mine, theirs_stat) {
                (None, None) => true,
                (Some(m), Some((v, t, sq))) => {
                    u64::from(m.visits) == v && eq(m.total, t) && eq(m.total_sq, sq)
                }
                _ => false,
            };
            if equal {
                r.options_equal += 1;
            } else {
                r.diverge(format!(
                    "{name} decision {n} option {}: visits/sum/squares Rust {:?}, Python {theirs}",
                    option_name(j),
                    mine.map(|m| (m.visits, hex(m.total), hex(m.total_sq)))
                ));
            }
        }
        let root_total = self.search.root_total();
        let theirs_root = &rec["root"];
        let root_equal = theirs_root[0].as_u64() == Some(u64::from(root_total.visits))
            && bits(&theirs_root[1]).is_some_and(|t| eq(root_total.total, t))
            && bits(&theirs_root[2]).is_some_and(|t| eq(root_total.total_sq, t));
        r.options += 1;
        if root_equal {
            r.options_equal += 1;
        } else {
            r.diverge(format!(
                "{name} decision {n} root: Rust ({}, {}, {}), Python {theirs_root}",
                root_total.visits,
                hex(root_total.total),
                hex(root_total.total_sq)
            ));
        }

        // The most robust child and the move after the lock.
        for (what, mine, theirs) in [
            ("most robust child", outcome.best, &rec["best"]),
            ("move after the lock", outcome.selected, &rec["selected"]),
        ] {
            r.chosen += 1;
            if theirs.as_u64() == Some(mine as u64) {
                r.chosen_equal += 1;
            } else {
                r.diverge(format!(
                    "{name} decision {n}: {what} Rust {} Python {theirs}",
                    option_name(mine.min(legal.len() - 1))
                ));
                if soft && what == "move after the lock" {
                    // The two options, as seen by Python and by Rust: visits and mean reward.
                    let python = |j: usize| {
                        rec["stats"][j].as_array().map(|s| {
                            let visits = s[0].as_u64().unwrap_or(0);
                            (
                                visits,
                                bits(&s[1]).unwrap_or(f64::NAN) / visits.max(1) as f64,
                            )
                        })
                    };
                    let rust =
                        |j: usize| {
                            stats.get(j).copied().flatten().map(|m| {
                                (u64::from(m.visits), m.total / f64::from(m.visits.max(1)))
                            })
                        };
                    let theirs_pick = theirs.as_u64().unwrap_or(0) as usize;
                    let gap = match (python(theirs_pick), python(mine)) {
                        (Some(a), Some(b)) => (a.1 - b.1).abs(),
                        _ => f64::INFINITY,
                    };
                    if gap <= NET_TOLERANCE {
                        r.moved_by_tie += 1;
                    }
                    r.moved.push(format!(
                        "{name} decision {n}: Python {} (visits, mean {:?}), Rust {} ({:?}); in Python the difference of the means is {gap:.2e}; in Rust {:?} and {:?}",
                        option_name(theirs_pick.min(legal.len() - 1)),
                        python(theirs_pick),
                        option_name(mine.min(legal.len() - 1)),
                        python(mine),
                        rust(theirs_pick),
                        rust(mine)
                    ));
                }
            }
        }
        if outcome.best != outcome.selected {
            r.lock_changed += 1;
        }

        // The words the team's rule of thumb spent in the whole decision.
        let theirs_agent = rec["ag"]
            .as_array()
            .and_then(|l| l.iter().find(|a| a[0].as_u64() == Some(agent_index)))
            .map(|a| {
                (
                    a[1].as_u64().unwrap_or(u64::MAX),
                    a[2].as_u64().unwrap_or(u64::MAX),
                )
            });
        let ok = theirs_agent.map_or(before == after, |t| t == (before, after));
        if !ok {
            r.diverge(format!(
                "{name} decision {n}: rule-of-thumb words in the decision Rust ({before}, {after}), Python {theirs_agent:?}"
            ));
        }
    }
}

impl Agent for Replay<'_> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let decisions = self.decisions;
        let rec = &decisions[self.tape.played()];
        if rec["tipo"] == "search" && rec["kind"] == "CARD" && self.compared(rec) {
            let mut legal = Vec::new();
            hand_keys(
                &st.heroes[hero as usize].hand,
                goa2::engine::phases::planning_open_for_second_card(game, st, hero),
                &mut legal,
            );
            let owned = [hero];
            let root = Root {
                kind: RootKind::Card { hero },
                owned: &owned,
                owner: hero,
            };
            self.search_decision(game, st, rec, root, &legal);
        }
        self.tape.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let decisions = self.decisions;
        let rec = &decisions[self.tape.played()];
        if rec["tipo"] == "search" && rec["kind"] == "INPUT" && self.compared(rec) {
            let mut legal = Vec::new();
            request_keys(ask.request, &mut legal);
            let root = Root {
                kind: RootKind::Input {
                    kind: ask.request.kind,
                    player: ask.request.player,
                },
                owned: ask.owned,
                owner: ask.owner,
            };
            self.search_decision(game, st, rec, root, &legal);
        }
        self.tape.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// A team's rule of thumb, like Python's: `HeuristicAgent(environment_seed,
/// live_hints=True)`, without `try_upgrades` (the upgrade has a separate agent). `memos`: the game's text
/// notebooks (process globals in Python, from which all the agents drink).
fn team_thumb(game: &Game, seed: &str, memos: &Memos) -> Thumb {
    let config = Config {
        try_upgrades: false,
        ..Config::production()
    };
    Thumb::for_team_sharing(game, &decimal_to_be(seed), config, memos.clone())
        .with_style(Style::legacy())
}

/// The score the search leaf gives.
#[derive(Copy, Clone, PartialEq)]
enum Leaves {
    /// The material one (proof 1).
    Material,
    /// The hybrid leaf with the **recorded** network score (proof 2): the leaf's rule of thumb, the
    /// stable boundary and the leaf's generator are Rust's; only the network's computation is Python's.
    Notes,
    /// The hybrid leaf with Rust's network (proof 3).
    Net,
}

fn follow(file: &str, expected_games: usize, leaves: Leaves) -> Report {
    follow_with(file, expected_games, leaves, |_| (), None).0
}

/// The network's production weights (h3-b), loaded once.
fn weights() -> Arc<Net> {
    static NET: std::sync::OnceLock<Arc<Net>> = std::sync::OnceLock::new();
    Arc::clone(NET.get_or_init(|| {
        Arc::new(Net::load(&fixtures().join("../rede/h3-b.goa2net")).expect("network"))
    }))
}

/// A team's hybrid leaf, with the score that `leaves` asks for.
fn hybrid_judge(game: &Game, env: &str, leaves: Leaves, memos: &Memos) -> Judge {
    let source = if leaves == Leaves::Net {
        let schemas = Schemas::load(&fixtures().join("../rede")).expect("schemas");
        let translator = Translator::new(&schemas).expect("translator");
        Source::Net(Box::new(
            NetValue::new(weights(), translator).expect("the network's schemas"),
        ))
    } else {
        Source::Feed(None)
    };
    Judge::new(team_thumb(game, env, memos), source)
}

/// `follow` with the configuration tweaked; with `errors`, the search's errors come back instead of diverging.
fn follow_with(
    file: &str,
    expected_games: usize,
    leaves: Leaves,
    tweak: impl Fn(&mut SearchConfig),
    errors: Option<()>,
) -> (Report, Vec<SearchError>) {
    let heroes = heroes();
    let games = lines(file);
    let mut total = Report::default();
    let mut failed = Vec::new();
    for rec in &games[1..] {
        let name = rec["name"].as_str().expect("name");
        let (game, mut st, _) = start(&heroes, rec);
        let memos = Memos::new(&game);
        let decisions = rec["decisions"].as_array().expect("decisions");
        let seeds = &rec["seeds"];
        let text = |k: &str| seeds[k].as_str().expect("seed").to_string();
        let iterations = rec["iterations"].as_u64().expect("simulations") as u32;
        let mut cfg = SearchConfig::production(iterations);
        tweak(&mut cfg);
        let mut replay = Replay {
            tape: Tape::new(decisions.iter().map(recorded).collect()),
            decisions,
            name,
            until: THE_RUST_SEARCH_LEAVES_PYTHONS_AT
                .iter()
                .find(|(game, _)| *game == name)
                .map(|&(_, n)| n),
            seeds: [
                decimal_to_be(&text("RED_SEARCH")),
                decimal_to_be(&text("BLUE_SEARCH")),
            ],
            thumbs: [
                team_thumb(&game, &text("RED_ENVIRONMENT"), &memos),
                team_thumb(&game, &text("BLUE_ENVIRONMENT"), &memos),
            ],
            search: Search::new(),
            cfg,
            judges: (leaves != Leaves::Material).then(|| {
                [
                    hybrid_judge(&game, &text("RED_ENVIRONMENT"), leaves, &memos),
                    hybrid_judge(&game, &text("BLUE_ENVIRONMENT"), leaves, &memos),
                ]
            }),
            errors: errors.map(|()| Vec::new()),
            report: Report {
                soft_mode: leaves == Leaves::Net,
                ..Report::default()
            },
        };
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        let mut log = MoveLog::default();
        let outcome = play(&game, &mut st, &mut replay, limits, &mut log);
        assert!(
            replay.tape.mismatches.is_empty(),
            "{file} {name}: {}",
            replay.tape.mismatches.join("\n")
        );
        outcome.unwrap_or_else(|e| panic!("{file} {name}: {e}"));
        total.merge(replay.report);
        failed.extend(replay.errors.unwrap_or_default());
    }
    assert_eq!(games.len() - 1, expected_games, "{file}");
    (total, failed)
}

#[test]
fn the_config_is_the_recorded_one() {
    for rec in &lines("busca-material.jsonl.gz")[1..] {
        let cfg = SearchConfig::production(rec["iterations"].as_u64().unwrap() as u32);
        let c = &rec["config"];
        let f = |k: &str| bits(&c[k]).unwrap_or_else(|| panic!("{k}: {}", c[k]));
        assert_eq!(c["iterations"].as_u64(), Some(u64::from(cfg.iterations)));
        assert_eq!(f("uct_c"), cfg.uct_c);
        assert_eq!(f("puct_c"), cfg.puct_c);
        assert_eq!(Some(f("root_puct_c")), cfg.root_puct_c);
        assert_eq!(f("widening_c"), cfg.widening_c);
        assert_eq!(f("widening_alpha"), cfg.widening_alpha);
        assert_eq!(Some(f("root_widening_c")), cfg.root_widening_c);
        assert_eq!(Some(f("root_widening_alpha")), cfg.root_widening_alpha);
        assert_eq!(
            c["cutoff_limit"].as_u64(),
            Some(u64::from(cfg.cutoff_rounds))
        );
        assert_eq!(c["cutoff_unit"], "ROUNDS");
        assert_eq!(c["leaf_mode"], "BOUNDED_CONTINUATION");
        assert_eq!(
            c["max_advance_steps"].as_u64(),
            Some(u64::from(cfg.max_advance_steps))
        );
        assert_eq!(
            c["max_advance_transitions"].as_u64(),
            Some(u64::from(cfg.max_advance_transitions))
        );
        assert_eq!(
            c["max_forced_decisions"].as_u64(),
            Some(u64::from(cfg.max_forced_decisions))
        );
        assert_eq!(c["use_prior"], cfg.use_prior);
    }
}

#[test]
fn decimal_seeds_become_the_python_integers() {
    assert_eq!(decimal_to_be("0"), [0]);
    assert_eq!(decimal_to_be("255"), [255]);
    assert_eq!(decimal_to_be("256"), [1, 0]);
    assert_eq!(
        decimal_to_be("340282366920938463463374607431768211455"),
        [0xff; 16]
    );
}

fn show(label: &str, r: &Report) {
    eprintln!(
        "{label}: {} search decisions ({} simulated, {} with a single move, {} with the favorite alone), \
         {} simulations ({} of {} equal fields), {} of {} equal priors, {} of {} equal options and roots \
         equal, {} of {} equal moves ({} in which the lock swapped the most robust child), {} divergences; \
         {:.2} s of search",
        r.decisions,
        r.simulated,
        r.skipped_singleton,
        r.skipped_settled,
        r.sims,
        r.sim_fields_equal,
        r.sim_fields,
        r.priors_equal,
        r.priors,
        r.options_equal,
        r.options,
        r.chosen_equal,
        r.chosen,
        r.lock_changed,
        r.diverged.len(),
        r.spent.as_secs_f64()
    );
}

/// On Linux the computation is the same bit for bit: any divergence fails; on another system it is only shown.
fn judge(r: &Report, decisions: u32) {
    if cfg!(target_os = "linux") {
        assert!(r.diverged.is_empty(), "{}", r.diverged.join("\n"));
        assert_eq!(r.decisions, decisions);
        assert_eq!(r.sim_fields, r.sim_fields_equal);
    } else {
        for d in &r.diverged {
            eprintln!("{d}");
        }
    }
}

/// Proof 1: the search with the material score, on the 5 recorded games.
#[test]
fn proof_1_the_material_search_matches_python_decision_by_decision() {
    let r = follow("busca-material.jsonl.gz", 5, Leaves::Material);
    show("proof 1", &r);
    judge(&r, 236);
}

/// Proof 2: the search with the production hybrid leaf, with the **recorded** network score (the network's
/// computation stays out; that is proof 3), on the 5 network games. The stable boundary, the leaf's rule of thumb
/// (with the generator seeded like Python's and alive the whole game), the tree, the draw,
/// the lock and the rule of thumb playing for everyone have to give the same as Python with the network: the
/// words that the leaf's generator spends at each leaf, the end of the game (an exact score of -1 or 1) and the
/// bits of everything proof 1 checks.
#[test]
fn proof_2_the_hybrid_leaf_with_the_recorded_net_notes_matches_python() {
    let r = follow("busca-rede.jsonl.gz", 5, Leaves::Notes);
    show("proof 2", &r);
    eprintln!(
        "proof 2: {} leaves ({} already at the boundary, {} played to the boundary, {} game over); \
         {} with equal leaf rule-of-thumb words",
        r.leaves, r.leaves_already, r.leaves_played, r.leaves_over, r.leaves_words_equal
    );
    judge(&r, 347);
    if cfg!(target_os = "linux") {
        assert_eq!(r.leaves, r.leaves_words_equal);
        assert!(r.leaves_played > 0 && r.leaves_already > 0);
    }
}

/// Proof 3: the same search with **Rust's** network in place of the recorded score. The network's score differs
/// from PyTorch's within its tolerance (`rede.json`), so the tree's bits do not match; what is
/// checked is each leaf within the tolerance and the move chosen. Each decision in which the move comes out
/// different is listed, with the visits and the mean of each option; only a tie in which the means
/// differ by less than the network's tolerance is accepted.
#[test]
fn proof_3_the_hybrid_leaf_with_the_rust_net_picks_the_same_moves() {
    let r = follow("busca-rede.jsonl.gz", 5, Leaves::Net);
    show("proof 3", &r);
    eprintln!(
        "proof 3: {} leaves ({} already at the boundary, {} played to the boundary, {} game over), \
         {} with equal leaf rule-of-thumb words; {} decisions followed Python's \
         path, {} left it; {} leaves compared, {} within the tolerance, worst difference {:.2e}",
        r.leaves,
        r.leaves_already,
        r.leaves_played,
        r.leaves_over,
        r.leaves_words_equal,
        r.decisions_same_path,
        r.decisions_other_path,
        r.leaves_compared,
        r.leaves_close,
        r.leaf_worst
    );
    for m in &r.moved {
        eprintln!("proof 3, different move: {m}");
    }
    for d in r.soft.iter().take(40) {
        eprintln!("proof 3, divergence: {d}");
    }
    eprintln!(
        "proof 3: {} different moves, {} explained by the tie",
        r.moved.len(),
        r.moved_by_tie
    );
    assert_eq!(r.decisions, 347);
    assert_eq!(r.leaves_compared, r.leaves_close);
    assert_eq!(r.moved.len() as u32, r.moved_by_tie);
}

/// What Python does in a loop: the guard fires, the error goes up through the search and brings down the decision (and,
/// in the generator, the game), with no fallback move. Here the cap of loop turns of a
/// simulation goes to 1, which every simulation blows: each simulated decision comes back with
/// `AdvanceLimit`, never with a move.
#[test]
fn a_runaway_simulation_aborts_the_decision_with_an_error() {
    let (r, errors) = follow_with(
        "busca-material.jsonl.gz",
        5,
        Leaves::Material,
        |cfg| cfg.max_advance_steps = 1,
        Some(()),
    );
    assert!(r.diverged.is_empty() || r.diverged.iter().all(|d| !d.contains("the search failed")));
    assert!(!errors.is_empty(), "no search blew the cap");
    assert!(
        errors
            .iter()
            .all(|e| matches!(e, SearchError::AdvanceLimit { .. })),
        "{errors:?}"
    );
}

/// The `Tape` that turns on the request's numbers (the team's rule of thumb reads them in the stored positions).
struct Numbered(Tape);

impl Agent for Numbered {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.0.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.0.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// Stores the state of each planning decision, with the hero who decides.
struct Positions(Vec<(State, u8)>);

impl goa2_bot::Observer for Positions {
    fn decision(&mut self, _game: &Game, st: &State, mv: &goa2_bot::agent::Move) {
        if let goa2_bot::agent::Move::Plan { hero, .. } = mv {
            self.0.push((st.clone(), *hero));
        }
    }
}

/// Stores the state of every decision (planning and request), with the search decision it is.
struct Everything(Vec<(State, goa2_bot::search::Decision, u8)>);

impl goa2_bot::Observer for Everything {
    fn decision(&mut self, game: &Game, st: &State, mv: &goa2_bot::agent::Move) {
        use goa2_bot::agent::Move;
        use goa2_bot::search::Decision;
        match *mv {
            Move::Plan { hero, .. } => {
                let window = goa2::engine::phases::planning_open_for_second_card(game, st, hero);
                self.0
                    .push((st.clone(), Decision::Card { hero, window }, hero));
            }
            // The search only branches where the choice is in the options (the upgrade and requests without an option
            // are not its decision).
            Move::Input { hero, kind, .. } => {
                if kind != goa2::engine::ReqKind::UpgradePhase
                    && st.request.as_ref().is_some_and(|r| !r.options.is_empty())
                {
                    self.0.push((st.clone(), Decision::Input, hero));
                }
            }
        }
    }
}

/// The end of the game on the leaf's path: in a complete recorded game (Python played it to the end),
/// the hybrid leaf, starting from the last decisions, reaches the end of the game before the next stable
/// boundary and gives exactly -1 or 1 without asking for the network; the others reach a boundary and ask.
#[test]
fn the_hybrid_leaf_scores_a_finished_game_without_the_net() {
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    let rec = source[1..]
        .iter()
        .find(|g| g["name"] == "h-1v1-arien-brogan-completa")
        .expect("the complete game");
    let (game, mut st, _) = start(&heroes, rec);
    let mut tape = Numbered(Tape::new(
        rec["decisions"]
            .as_array()
            .expect("decisions")
            .iter()
            .map(recorded)
            .collect(),
    ));
    let mut all = Everything(Vec::new());
    let limits = Limits {
        max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    play(&game, &mut st, &mut tape, limits, &mut all).expect("plays");
    assert_eq!(st.phase, goa2::domain::state::Phase::GameOver);
    let (mut over, mut asked) = (0, 0);
    for (state, decision, owner) in all.0.iter().rev().take(60) {
        let team = game.heroes[*owner as usize].team;
        let mut leaf = HybridLeaf::new(
            team_thumb(&game, "12345", &Memos::new(&game)),
            Source::Feed(Some(0.25)),
        );
        let at = LeafAt {
            game: &game,
            st: state,
            perspective: team,
            root_viewer: *owner,
            owner: *owner,
            decision: *decision,
            styles: None,
        };
        let value = leaf.value(&at).expect("the leaf");
        match leaf.last() {
            Some((Reach::Over, None)) => {
                over += 1;
                assert!(value == 1.0 || value == -1.0, "{value}");
            }
            Some((_, Some(_))) => {
                asked += 1;
                assert_eq!(value, 0.25);
            }
            other => panic!("{other:?}"),
        }
    }
    eprintln!(
        "game over: of the last 60 decisions, {over} give ±1 without the network and {asked} ask for the network"
    );
    assert!(
        over > 0 && asked > 0,
        "{over} game over, {asked} on the network"
    );
}

/// The search benchmark: simulations of 2 rounds per second and milliseconds per decision, on one core,
/// on the planning positions that Python measures in `tools/conferencia/bot/regua_busca.py` (the
/// same three rule-of-thumb games, the same sampling constants). The search is the
/// production one with the material score; the team's rule of thumb lives the whole pass, like Python's
/// agent. Run on a single core:
/// `taskset -c 5 nice -n 19 cargo test --release -p goa2-bot --test search search_ruler -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: measures, does not check"]
fn search_ruler() {
    const GAMES: [&str; 3] = [
        "h-1v1-arien-brogan",
        "h-2v2-min-emmitt-dodger-mortimer",
        "h-3v3-razzle-min-gydion-nebkher-tali-emmitt",
    ];
    const STEP: usize = 2;
    const CAP: usize = 12;
    const PASSES: usize = 5;
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    type Table = (String, Game, Vec<(State, u8)>);
    let mut tables: Vec<Table> = Vec::new();
    for name in GAMES {
        let rec = source[1..]
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("the game {name}"));
        let (game, mut st, _) = start(&heroes, rec);
        let mut tape = Numbered(Tape::new(
            rec["decisions"]
                .as_array()
                .expect("decisions")
                .iter()
                .map(recorded)
                .collect(),
        ));
        let mut all = Positions(Vec::new());
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        play(&game, &mut st, &mut tape, limits, &mut all).expect("plays");
        let sample: Vec<_> = all.0.into_iter().step_by(STEP).take(CAP).collect();
        let size = rec["red"].as_array().expect("team").len();
        tables.push((format!("{size}v{size}"), game, sample));
    }
    let config = Config {
        try_upgrades: false,
        ..Config::production()
    };
    // Each pass measures the same search twice, one after the other: with no deadline nor stop
    // request (the empty `Control`, the path from before B11a) and with both on (a one-hour
    // deadline and the signal off), which is the cost of the check every 8 simulator steps.
    let stop = std::sync::atomic::AtomicBool::new(false);
    for iterations in [9u32, 16, 32] {
        let cfg = SearchConfig::production(iterations);
        let mut per_table: Vec<Vec<(f64, u32, u32, u32)>> = vec![Vec::new(); tables.len() * 2];
        for _ in 0..PASSES {
            for (t, (_, game, positions)) in tables.iter().enumerate() {
                for checked in [false, true] {
                    let mut search = Search::new();
                    let mut thumb = Thumb::for_team(game, &[9; 32], config);
                    let (mut secs, mut sims, mut searched) = (0.0, 0u32, 0u32);
                    for (st, hero) in positions {
                        let mut legal = Vec::new();
                        hand_keys(
                            &st.heroes[*hero as usize].hand,
                            goa2::engine::phases::planning_open_for_second_card(game, st, *hero),
                            &mut legal,
                        );
                        let owned = [*hero];
                        let query = Query {
                            game,
                            st,
                            root: Root {
                                kind: RootKind::Card { hero: *hero },
                                owned: &owned,
                                owner: *hero,
                            },
                            legal: &legal,
                            cfg: &cfg,
                            seed: &[5; 32],
                        };
                        let control = if checked {
                            Control {
                                deadline: Some(
                                    std::time::Instant::now() + Duration::from_secs(3600),
                                ),
                                cancel: Some(&stop),
                            }
                        } else {
                            Control::default()
                        };
                        let thumbs = Thumbs {
                            policy: &mut thumb,
                            root: None,
                        };
                        let t0 = std::time::Instant::now();
                        let out = search
                            .run_with(&query, thumbs, &mut Material, &mut (), control)
                            .expect("search");
                        let dt = t0.elapsed().as_secs_f64();
                        secs += dt;
                        if out.simulations > 0 {
                            sims += out.simulations;
                            searched += 1;
                        }
                    }
                    per_table[t * 2 + usize::from(checked)].push((
                        secs,
                        sims,
                        searched,
                        positions.len() as u32,
                    ));
                }
            }
        }
        for (i, runs) in per_table.iter_mut().enumerate() {
            runs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (secs, sims, searched, positions) = runs[0];
            let median = runs[runs.len() / 2].0;
            eprintln!(
                "{} {iterations:>2} simulations{}: {positions} positions, {searched} searched, {sims} simulations; \
                 best pass {:.3} s ({:.1} simulations/s, {:.2} ms per position), median {:.3} s",
                tables[i / 2].0,
                if i % 2 == 1 { " with deadline" } else { "" },
                secs,
                f64::from(sims) / secs,
                1e3 * secs / f64::from(positions),
                median
            );
        }
    }
}
