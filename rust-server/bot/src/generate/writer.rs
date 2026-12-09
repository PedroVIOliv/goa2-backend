//! What the generator records of a game: the conductor's observer that becomes `.npz` rows.
//!
//! Reference: `_PlayedRootRecorder`, `_HeuristicChoiceRecorder` (`native_generation.py`) and
//! `NpzGameRecorder` (`native_npz.py`).
//!
//! - **Move row**: one per search root (single-candidate ones too), the position seen by
//!   whoever decides, the single-tile target (the move the agent played: the hybrid's `played_move`,
//!   `float32`) in the order of the translator's candidates (the hand and the "I'm done"; the options without the listed
//!   "SKIP" and then the `can_skip` "SKIP"; the upgrade pairs flattened). The
//!   planning pass and the request without an option are not roots.
//! - **Upgrade row**: only when the rule of thumb rehearsed the upgrade (the 5-element score
//!   goes in the move); the target is `softmax(5 * (q - max q))` (`_UPGRADE_TARGET_BETA`), the
//!   compensated sum of CPython's `sum`. A drawn upgrade has no row: a draw is not a preference.
//! - **Value row**: one per hero who decided since the previous stable boundary, at each
//!   boundary (`Tracker`), with `red` at the end.
//! - **`moves`** of `meta.json`: each decision applied, and the rehearsal's score in the upgrade.
//!
//! The memory is the recorder's: at most `2 × CHUNK_ROWS` rows waiting; the moves are a
//! small entry per decision and the game has a loop-turn cap.

use crate::agent::{Answer, Move, Plan};
use crate::driver::{Observer, Outcome, Winner};
use crate::generate::GenerateError;
use crate::generate::agent::{Note, Notes};
use crate::generate::seed::Identity;
use crate::moves::move_json;
use crate::npz::{Array, Data};
use crate::record::{Finish, GameRecorder, Head as Rows};
use crate::tensor::boundary::Tracker;
use crate::tensor::decision::{Decision, Head, Translator};
use crate::tensor::schema::Schemas;
use crate::tensor::translate::Translated;
use goa2::domain::state::{CardId, Game, State};
use goa2::engine::end_phase::upgrade_options;
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::{Choice, ReqKind, Request, Sel};
use goa2::py::float_sum;
use serde_json::{Value, json};
use std::path::Path;

/// `_UPGRADE_TARGET_BETA`: with 5 the target is the rehearsal's choice, with a trace of the rest.
const UPGRADE_BETA: f64 = 5.0;

/// The target of a move row.
enum Target {
    /// A single candidate with 1.0.
    Pick(usize),
    /// A distribution over the candidates.
    Soft(Vec<f32>),
}

/// What is left of a recorded game.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Published {
    pub policy_rows: usize,
    pub value_rows: usize,
}

/// The observer that records the game.
pub struct Writer {
    translator: Translator,
    out: Translated,
    tracker: Tracker,
    recorder: GameRecorder,
    notes: Notes,
    moves: Vec<(Move, Option<Vec<f64>>)>,
    policy_rows: usize,
    value_rows: usize,
    error: Option<GenerateError>,
}

impl Writer {
    /// `meta` are the keys that come before `format` (`red`, `blue`, `split`, `world_seed`).
    pub fn new(
        st: &State,
        schemas: &Schemas,
        directory: &Path,
        meta: Vec<(String, Value)>,
        notes: Notes,
    ) -> Result<Writer, GenerateError> {
        let translator = Translator::new(schemas)?;
        let (decision, value) = translator.schema_digests();
        let digests = (decision.to_string(), value.to_string());
        let recorder = GameRecorder::new(directory, meta, digests)?;
        Ok(Writer {
            out: translator.blank(Head::Policy),
            translator,
            tracker: Tracker::new(st),
            recorder,
            notes,
            moves: Vec::new(),
            policy_rows: 0,
            value_rows: 0,
            error: None,
        })
    }

    /// The first recording error, if there was one (after it the observer records nothing more).
    pub fn take_error(&mut self) -> Option<GenerateError> {
        self.error.take()
    }

    /// How many rows are waiting to become a chunk (for the memory-cap test).
    pub fn pending_rows(&self) -> usize {
        self.recorder.pending_rows()
    }

    /// Closes the game: the list of moves, the winner and the published folder. `None` when the
    /// game is not published (did not finish, or no row): the hidden folder goes away.
    pub fn finish(
        mut self,
        game: &Game,
        st: &State,
        outcome: &Outcome,
        identity: &Identity,
    ) -> Result<Option<Published>, GenerateError> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        let winner = match outcome.winner {
            Some(Winner::Team(team)) => team.name(),
            Some(Winner::Hero(hero)) => game.heroes[hero as usize].team.name(),
            None => return Ok(None),
        };
        if self.policy_rows + self.value_rows == 0 {
            return Ok(None);
        }
        let moves = self
            .moves
            .iter()
            .map(|(mv, q)| {
                let mut json = move_json(game, st, mv);
                if let (Some(q), Value::Array(list)) = (q, &mut json) {
                    list.push(json!(q));
                }
                json
            })
            .collect();
        self.recorder.add_meta("moves", Value::Array(moves));
        let published = Published {
            policy_rows: self.policy_rows,
            value_rows: self.value_rows,
        };
        self.recorder.finish(Finish {
            winner: Some(winner),
            rounds: u32::from(outcome.rounds),
            game: identity.json(),
            trailing: Vec::new(),
        })?;
        Ok(Some(published))
    }

    /// This move's move row, if it is a root. Returns the upgrade's score (the `q` list) to
    /// put in the move.
    fn policy(
        &mut self,
        game: &Game,
        st: &State,
        mv: &Move,
        note: Option<Note>,
    ) -> Result<Option<Vec<f64>>, GenerateError> {
        let (decision, target, expected, q) = match *mv {
            Move::Plan {
                plan: Plan::Pass, ..
            } => return Ok(None),
            Move::Plan { hero, plan } => {
                let hand = &st.heroes[hero as usize].hand;
                let window = planning_open_for_second_card(game, st, hero);
                let pick = match plan {
                    Plan::Commit(card) => hand.iter().position(|&c| c == card),
                    Plan::Finish => window.then_some(hand.len()),
                    Plan::Pass => None,
                };
                let Some(pick) = pick else {
                    return Err(GenerateError::Record(
                        "the planning move is not among the candidates".into(),
                    ));
                };
                (
                    Decision::Planning { hero },
                    Target::Pick(pick),
                    hand.len() + usize::from(window),
                    None,
                )
            }
            Move::Input {
                kind: ReqKind::UpgradePhase,
                answer: Answer::Upgrade { hero, card },
                ..
            } => {
                let Some((cards, q, soft)) = upgrade_target(game, st, hero, card, note)? else {
                    return Ok(None);
                };
                (
                    Decision::Upgrade { hero },
                    Target::Soft(soft),
                    cards,
                    Some(q),
                )
            }
            Move::Input { hero, answer, .. } => {
                let Some(request) = st.request.as_ref().filter(|r| !r.options.is_empty()) else {
                    return Ok(None);
                };
                let (pick, count) = input_pick(request, answer)?;
                (
                    Decision::Input {
                        owner: hero,
                        request,
                    },
                    Target::Pick(pick),
                    count,
                    None,
                )
            }
        };
        self.translator.policy(game, st, decision, &mut self.out)?;
        let rows = self.out.position.candidates.table.rows;
        if rows != expected {
            return Err(GenerateError::Record(format!(
                "the translator gave {rows} candidates, the search's list of moves has {expected}"
            )));
        }
        let probabilities = match target {
            Target::Pick(i) => {
                let mut p = vec![0.0f32; rows];
                p[i] = 1.0;
                p
            }
            Target::Soft(p) => p,
        };
        let mut row = self.translator.to_row(Head::Policy, &self.out)?;
        row.push((
            "policy_targets".into(),
            Array::new(vec![1, rows], Data::F32(probabilities))?,
        ));
        self.recorder.push(Rows::Policy, row)?;
        self.policy_rows += 1;
        Ok(q)
    }

    /// `StableBoundaryTracker.observe`: if the stack reached a stable boundary, one value row
    /// per hero who decided since the previous one.
    fn values(&mut self, game: &Game, st: &State) {
        if self.error.is_some() {
            return;
        }
        let Writer {
            tracker,
            translator,
            out,
            recorder,
            value_rows,
            ..
        } = self;
        let result = tracker.observe(game, st, |boundary, viewers| {
            for &viewer in viewers {
                translator.value(game, st, &boundary, viewer, out)?;
                let mut row = translator.to_row(Head::Value, out)?;
                let red = game.heroes[viewer as usize].team.name() == "RED";
                row.push(("red".into(), Array::new(vec![1], Data::Bool(vec![red]))?));
                recorder.push(Rows::Value, row)?;
                *value_rows += 1;
            }
            recorder.boundary();
            Ok::<(), GenerateError>(())
        });
        if let Err(e) = result {
            self.error = Some(e);
        }
    }
}

/// The chosen candidate and how many candidates the translator builds for the request: the options without the listed
/// "SKIP" when the request allows skipping, and the "SKIP" at the end.
fn input_pick(request: &Request, answer: Answer) -> Result<(usize, usize), GenerateError> {
    let listed_skip = |s: &Sel| request.can_skip && matches!(s, Sel::Choice(Choice::Skip));
    let count =
        request.options.iter().filter(|s| !listed_skip(s)).count() + usize::from(request.can_skip);
    let wanted = match answer {
        Answer::Sel(sel) => sel,
        Answer::Skip => Sel::Choice(Choice::Skip),
        Answer::Upgrade { .. } => {
            return Err(GenerateError::Record(
                "an upgrade answering an options request".into(),
            ));
        }
    };
    let pick = if request.can_skip && matches!(wanted, Sel::Choice(Choice::Skip)) {
        Some(count - 1)
    } else {
        request
            .options
            .iter()
            .filter(|s| !listed_skip(s))
            .position(|s| *s == wanted)
    };
    match pick {
        Some(pick) => Ok((pick, count)),
        None => Err(GenerateError::Record(
            "the answer is not among the request's candidates".into(),
        )),
    }
}

/// `(candidates, q, target)` of an upgrade's row.
type UpgradeTarget = (usize, Vec<f64>, Vec<f32>);

/// The target of an upgrade's row, or `None` if the upgrade does not become a row (it was
/// drawn, or the score is from another hero, or there are fewer than 2 candidates).
fn upgrade_target(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    note: Option<Note>,
) -> Result<Option<UpgradeTarget>, GenerateError> {
    let Some((scored, scores)) = note else {
        return Ok(None);
    };
    if scored != hero {
        return Ok(None);
    }
    let cards: Vec<CardId> = upgrade_options(game, st, hero)
        .into_iter()
        .flatten()
        .collect();
    if cards.len() < 2 {
        return Ok(None);
    }
    let q: Option<Vec<f64>> = cards
        .iter()
        .map(|c| scores.iter().find(|(x, _)| x == c).map(|s| s.1))
        .collect();
    let q = q
        .filter(|q| q.len() == scores.len() && scores.iter().any(|(x, _)| *x == card))
        .ok_or_else(|| {
            GenerateError::Record(format!(
                "the upgrade rehearsal scored {scores:?}, the engine offers {cards:?}"
            ))
        })?;
    let soft = soft_target(&q);
    Ok(Some((cards.len(), q, soft)))
}

/// `move_value_target(q, 5.0)`: `softmax(beta * q)` with the maximum taken out first, the compensated sum
/// of CPython's `sum` and the target's `float32`.
fn soft_target(q: &[f64]) -> Vec<f32> {
    let top = q.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let weights: Vec<f64> = q.iter().map(|v| (UPGRADE_BETA * (v - top)).exp()).collect();
    let total = float_sum(weights.iter().copied());
    weights.iter().map(|w| (w / total) as f32).collect()
}

impl Observer for Writer {
    const WATCH: bool = true;

    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let note = self.notes.borrow_mut().take();
        if self.error.is_some() {
            return;
        }
        let (Move::Plan { hero, .. } | Move::Input { hero, .. }) = *mv;
        self.tracker.viewer(hero);
        match self.policy(game, st, mv, note) {
            Ok(q) => self.moves.push((*mv, q)),
            Err(e) => self.error = Some(e),
        }
    }

    fn step(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }

    fn settled(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::engine::Player;

    fn bits(p: &[f32]) -> Vec<u32> {
        p.iter().map(|x| x.to_bits()).collect()
    }

    /// The bits come from Python's `move_value_target` passed to `np.asarray(..., dtype=np.float32)`.
    #[test]
    fn the_upgrade_target_is_the_pythons_softmax_bit_for_bit() {
        assert_eq!(
            bits(&soft_target(&[0.0, 0.0, -2.0, -2.0, 0.0, 0.0])),
            [
                0x3e7f_fe83,
                0x3e7f_fe83,
                0x373e_6ab2,
                0x373e_6ab2,
                0x3e7f_fe83,
                0x3e7f_fe83
            ]
        );
        assert_eq!(
            bits(&soft_target(&[1.0, -1.0, 0.0, 0.0])),
            [0x3f7c_95b1, 0x383b_e177, 0x3bd9_d7f1, 0x3bd9_d7f1]
        );
        assert_eq!(
            bits(&soft_target(&[0.0, 1.0, 0.0])),
            [0x3bd9_da71, 0x3f7c_9896, 0x3bd9_da71]
        );
    }

    fn request(options: Vec<Sel>, can_skip: bool) -> Request {
        let mut r = Request::new(ReqKind::SelectNumber, Player::Hero(0), "x", options);
        r.can_skip = can_skip;
        r
    }

    #[test]
    fn the_pick_skips_the_listed_skip_and_ends_with_the_can_skip_candidate() {
        let r = request(
            vec![Sel::Int(4), Sel::Choice(Choice::Skip), Sel::Int(7)],
            true,
        );
        // The candidates: 4, 7, SKIP.
        assert_eq!(input_pick(&r, Answer::Sel(Sel::Int(7))).ok(), Some((1, 3)));
        assert_eq!(input_pick(&r, Answer::Skip).ok(), Some((2, 3)));
        assert_eq!(
            input_pick(&r, Answer::Sel(Sel::Choice(Choice::Skip))).ok(),
            Some((2, 3))
        );
        assert!(input_pick(&r, Answer::Sel(Sel::Int(9))).is_err());
        // Without `can_skip` the listed "SKIP" option is a candidate like the others.
        let r = request(vec![Sel::Int(4), Sel::Choice(Choice::Skip)], false);
        assert_eq!(
            input_pick(&r, Answer::Sel(Sel::Choice(Choice::Skip))).ok(),
            Some((1, 2))
        );
    }
}
