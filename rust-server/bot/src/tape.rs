//! A game recorded by Python played as an agent: the "guided" mode of the check.
//!
//! The `Tape` answers each decision with the recorded one and, before that, checks what Rust offers against what
//! Python saw: the planning hand, the request's options **in raw order** (each one's
//! `selection_value`), whether it can skip and, in the upgrade, each hero's card pairs. A difference becomes text in
//! `mismatches` (the first error points at the decision where it is born); the game goes on with the recorded
//! answer, or stops (the conductor flags an illegal decision) if it does not even exist in what Rust offers.
//! Each fixture's format is read by whoever uses it (`bot/tests/`): here only what the check asks for.

use crate::agent::{Agent, Answer, Ask, Plan};
use goa2::domain::state::{Game, State};
use goa2::domain::wire::selection_json;
use goa2::engine::ReqKind;
use goa2::engine::end_phase::upgrade_options;
use serde_json::Value;

/// What Python saw in a decision.
#[derive(Clone, Debug)]
pub enum Seen {
    /// Planning: the ids of the hand's cards, in the hand's order.
    Hand(Vec<String>),
    /// An ordinary request: the type (`CHOOSE_ACTION`...), the options in raw order and whether it can skip.
    Options {
        kind: String,
        options: Vec<Value>,
        can_skip: bool,
    },
    /// `UPGRADE_PHASE`: per hero who still owes an upgrade, in the request's order, the card pairs.
    Upgrades(Vec<(String, Vec<[String; 2]>)>),
}

/// A recorded decision.
#[derive(Clone, Debug)]
pub struct Recorded {
    /// The hero who decided (`decision.hero_id`).
    pub who: String,
    pub seen: Seen,
    /// The answer: `["COMMIT", card]`, `["PASS", null]`..., or the request's `selection`.
    pub answer: Value,
}

/// The tape: the decisions in order and what did not match.
pub struct Tape {
    decisions: Vec<Recorded>,
    next: usize,
    /// What Rust offered that differs from the recorded, one sentence per difference (at most 20).
    pub mismatches: Vec<String>,
}

impl Tape {
    pub fn new(decisions: Vec<Recorded>) -> Tape {
        Tape {
            decisions,
            next: 0,
            mismatches: Vec::new(),
        }
    }

    /// How many decisions have already been played.
    pub fn played(&self) -> usize {
        self.next
    }

    /// How many the tape has.
    pub fn len(&self) -> usize {
        self.decisions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.decisions.is_empty()
    }

    fn mismatch(&mut self, what: String) {
        if self.mismatches.len() < 20 {
            self.mismatches
                .push(format!("decision {}: {what}", self.next));
        }
    }

    fn take(&mut self) -> Option<Recorded> {
        let rec = self.decisions.get(self.next).cloned();
        if rec.is_none() {
            self.mismatch("the tape ran out before the game".into());
        }
        rec
    }
}

fn card_ids(game: &Game, cards: &[goa2::domain::state::CardId]) -> Vec<String> {
    cards
        .iter()
        .map(|c| game.cards[*c as usize].id.clone())
        .collect()
}

impl Agent for Tape {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let Some(rec) = self.take() else {
            return Plan::Pass;
        };
        let id = &game.heroes[hero as usize].id;
        if rec.who != *id {
            self.mismatch(format!("decides {id}, recorded {}", rec.who));
        }
        match &rec.seen {
            Seen::Hand(hand) => {
                let mine = card_ids(game, &st.heroes[hero as usize].hand);
                if mine != *hand {
                    self.mismatch(format!("hand of {id}: Rust {mine:?}, recorded {hand:?}"));
                }
            }
            other => self.mismatch(format!("Python saw {other:?}, Rust asks for planning")),
        }
        self.next += 1;
        let answer = rec.answer.as_array().map(Vec::as_slice).unwrap_or_default();
        let card = answer.get(1).and_then(Value::as_str);
        match (answer.first().and_then(Value::as_str), card) {
            (Some("COMMIT"), Some(c)) => match game.card_by_id(c) {
                Some(c) => Plan::Commit(c),
                None => {
                    self.mismatch(format!("unknown card {c}"));
                    Plan::Pass
                }
            },
            (Some("FINISH"), _) => Plan::Finish,
            _ => Plan::Pass,
        }
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let rec = self.take()?;
        let id = &game.heroes[ask.owner as usize].id;
        if rec.who != *id {
            self.mismatch(format!("decides {id}, recorded {}", rec.who));
        }
        self.next += 1;
        let request = ask.request;
        match &rec.seen {
            Seen::Options {
                kind,
                options,
                can_skip,
            } => {
                if request.kind.name() != kind {
                    self.mismatch(format!("request {}, recorded {kind}", request.kind.name()));
                }
                let mine: Vec<Value> = request
                    .options
                    .iter()
                    .map(|o| selection_json(game, st, o))
                    .collect();
                if mine != *options {
                    self.mismatch(format!(
                        "options of {kind}: Rust {} recorded {}",
                        short(&mine),
                        short(options)
                    ));
                }
                if request.can_skip != *can_skip {
                    self.mismatch(format!(
                        "can skip at {kind}: Rust {}, recorded {can_skip}",
                        request.can_skip
                    ));
                }
                match mine.iter().position(|m| *m == rec.answer) {
                    Some(at) => Some(Answer::Sel(request.options[at])),
                    None if rec.answer == "SKIP" && request.can_skip => Some(Answer::Skip),
                    None => None,
                }
            }
            Seen::Upgrades(expected) => {
                if request.kind != ReqKind::UpgradePhase {
                    self.mismatch(format!(
                        "Python saw an upgrade, Rust asks for {}",
                        request.kind.name()
                    ));
                    return None;
                }
                let mine: Vec<(String, Vec<[String; 2]>)> = st
                    .pending_upgrades
                    .iter()
                    .filter(|(_, remaining)| *remaining > 0)
                    .map(|(h, _)| {
                        let pairs = upgrade_options(game, st, *h)
                            .into_iter()
                            .map(|[a, b]| {
                                [
                                    game.cards[a as usize].id.clone(),
                                    game.cards[b as usize].id.clone(),
                                ]
                            })
                            .collect();
                        (game.heroes[*h as usize].id.clone(), pairs)
                    })
                    .collect();
                if mine != *expected {
                    self.mismatch(format!(
                        "upgrade offers: Rust {mine:?}, recorded {expected:?}"
                    ));
                }
                let hero_id = rec.answer.get("hero_id")?.as_str()?;
                let card_id = rec.answer.get("card_id")?.as_str()?;
                let hero = game.heroes.iter().position(|h| h.id == hero_id)? as u8;
                Some(Answer::Upgrade {
                    hero,
                    card: game.card_by_id(card_id)?,
                })
            }
            Seen::Hand(_) => {
                self.mismatch("Python saw planning, Rust asks for a request".into());
                None
            }
        }
    }
}

/// The start of a list of values, so the message does not become a paragraph.
fn short(values: &[Value]) -> String {
    let head: Vec<String> = values.iter().take(8).map(Value::to_string).collect();
    let more = values.len().saturating_sub(8);
    format!(
        "[{}{}] ({} no total)",
        head.join(", "),
        if more > 0 { ", ..." } else { "" },
        values.len()
    )
}
