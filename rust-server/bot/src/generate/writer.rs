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
//! - **Full searches only** (`Writer::full_only`, `--full-share`): the generation mixes full and quick
//!   searches and only the full ones become move rows, with the normalized visits of the root as the
//!   target (KataGo's policy target) instead of the move played. The upgrade's rows do not come from a
//!   search and stay; the value rows and the list of moves are untouched.
//! - **Value row**: one per hero who decided since the previous stable boundary, at each
//!   boundary (`Tracker`), with `red` at the end.
//! - **`moves`** of `meta.json`: each decision applied, and the rehearsal's score in the upgrade.
//!
//! The memory is the recorder's: at most `2 × CHUNK_ROWS` rows waiting; the moves are a
//! small entry per decision and the game has a loop-turn cap.

use crate::agent::{Answer, Move, Plan};
use crate::driver::{Observer, Outcome, Winner};
use crate::generate::GenerateError;
use crate::generate::agent::{Note, Notes, Roots};
use crate::generate::seed::Identity;
use crate::moves::move_json;
use crate::npz::{Array, Data};
use crate::record::{Finish, GameRecorder, Head as Rows};
use crate::search::{FullRoot, Key};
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

/// What the move's search was, when the generation mixes full and quick searches.
enum Depth {
    /// Not mixing (today's): every root is a row, and the target is the move played.
    Uniform,
    /// A quick search (or none): no move row.
    Quick,
    /// A full search: a move row whose target is the visits of this root.
    Full(FullRoot),
}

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
    /// Of them, the rows of a full search (`full_only`).
    full_rows: usize,
    value_rows: usize,
    /// Where the agent leaves the full decisions' roots; `None`: the generation does not mix.
    roots: Option<Roots>,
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
            full_rows: 0,
            value_rows: 0,
            roots: None,
            error: None,
        })
    }

    /// The generation mixes full and quick searches: from now on a move row is only made for a decision
    /// whose root the agent left in `roots`, and its target is that root's visits.
    pub fn full_only(mut self, roots: Roots) -> Writer {
        self.roots = Some(roots);
        self
    }

    /// The move rows that came from a full search (`full_only`); the rest are the upgrade's.
    pub fn full_rows(&self) -> usize {
        self.full_rows
    }

    /// One more `meta.json` key (before `format`), written when the game is published.
    pub fn add_meta(&mut self, key: &str, value: Value) {
        self.recorder.add_meta(key, value);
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
        depth: Depth,
    ) -> Result<Option<Vec<f64>>, GenerateError> {
        let upgrade = matches!(
            mv,
            Move::Input {
                kind: ReqKind::UpgradePhase,
                ..
            }
        );
        if matches!(depth, Depth::Quick) && !upgrade {
            return Ok(None);
        }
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
                let expected = hand.len() + usize::from(window);
                let target = match &depth {
                    Depth::Full(root) => {
                        Target::Soft(visit_target(root, expected, |key| match key {
                            Key::Card(card) => hand.iter().position(|&c| c == card),
                            Key::Finish => window.then_some(hand.len()),
                            _ => None,
                        })?)
                    }
                    _ => Target::Pick(pick),
                };
                (Decision::Planning { hero }, target, expected, None)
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
                let target = match &depth {
                    Depth::Full(root) => Target::Soft(visit_target(root, count, |key| {
                        let sel = key.selection()?;
                        input_pick(request, Answer::Sel(sel)).ok().map(|(at, _)| at)
                    })?),
                    _ => Target::Pick(pick),
                };
                (
                    Decision::Input {
                        owner: hero,
                        request,
                    },
                    target,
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
        self.full_rows += usize::from(matches!(depth, Depth::Full(_)));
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

/// The target of a full search's row: the visits of the root over the candidates, summing to one. `index_of`
/// gives the candidate of each move (the same translation that finds the move played). The trainer insists
/// on a sum within 1e-6 of one in `float32`, which a long row of rounded fractions can miss by a few ulps:
/// the largest entry takes what is left.
fn visit_target(
    root: &[(Key, u32)],
    rows: usize,
    index_of: impl Fn(Key) -> Option<usize>,
) -> Result<Vec<f32>, GenerateError> {
    let mut visits = vec![0u64; rows];
    for &(key, n) in root.iter().filter(|(_, n)| *n > 0) {
        let at = index_of(key).filter(|&at| at < rows).ok_or_else(|| {
            GenerateError::Record(
                "a move the full search visited is not among the candidates".into(),
            )
        })?;
        visits[at] += u64::from(n);
    }
    let total: u64 = visits.iter().sum();
    if total == 0 {
        return Err(GenerateError::Record("a full search without visits".into()));
    }
    let mut p: Vec<f32> = visits
        .iter()
        .map(|&v| (v as f64 / total as f64) as f32)
        .collect();
    let left = 1.0 - p.iter().map(|&x| f64::from(x)).sum::<f64>();
    if let Some(top) = (0..rows).max_by_key(|&i| visits[i]) {
        p[top] = (f64::from(p[top]) + left) as f32;
    }
    Ok(p)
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
        let depth = match &self.roots {
            None => Depth::Uniform,
            Some(roots) => roots.borrow_mut().take().map_or(Depth::Quick, Depth::Full),
        };
        if self.error.is_some() {
            return;
        }
        let (Move::Plan { hero, .. } | Move::Input { hero, .. }) = *mv;
        self.tracker.viewer(hero);
        match self.policy(game, st, mv, note, depth) {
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

    fn card_at(key: Key) -> Option<usize> {
        match key {
            Key::Card(c) => Some(c as usize),
            Key::Finish => Some(3),
            _ => None,
        }
    }

    #[test]
    fn a_visit_target_is_the_normalized_visits() {
        let root = [
            (Key::Card(0), 1),
            (Key::Card(1), 2),
            (Key::Card(2), 0),
            (Key::Finish, 1),
        ];
        assert_eq!(
            visit_target(&root, 4, card_at).ok(),
            Some(vec![0.25, 0.5, 0.0, 0.25])
        );
    }

    /// The trainer asks for a sum within 1e-6 of one in `float32`, however many visits are spread over
    /// however many candidates.
    #[test]
    fn a_visit_target_sums_to_one_in_float32() {
        for (rows, total) in [(3usize, 7u32), (17, 32), (41, 32), (64, 4096), (9, 1000)] {
            let mut left = total;
            let root: Vec<(Key, u32)> = (0..rows)
                .map(|i| {
                    let n = if i + 1 == rows {
                        left
                    } else {
                        (i as u32 * 7 + 1) % (left / 2 + 1)
                    };
                    left -= n;
                    (Key::Card(i as _), n)
                })
                .collect();
            let p = visit_target(&root, rows, card_at).expect("a target");
            let sum: f32 = p.iter().sum();
            assert!((sum - 1.0).abs() < 5e-7, "{rows} rows: {sum}");
            assert!(p.iter().all(|x| (0.0..=1.0).contains(x)));
        }
    }

    #[test]
    fn a_visit_target_adds_moves_that_share_a_candidate_and_refuses_what_it_cannot_place() {
        let root = [(Key::Card(0), 3), (Key::Skip, 1)];
        // Both moves are the same candidate: the visits add up.
        assert_eq!(
            visit_target(&root, 2, |_| Some(1)).ok(),
            Some(vec![0.0, 1.0])
        );
        assert!(visit_target(&root, 2, |_| None).is_err());
        assert!(visit_target(&root, 1, |_| Some(1)).is_err());
        assert!(visit_target(&[(Key::Skip, 0)], 1, |_| Some(0)).is_err());
        // A move without a visit is not asked about.
        let only_card = |k| (k == Key::Card(0)).then_some(0);
        assert!(visit_target(&[(Key::Card(0), 2), (Key::Skip, 0)], 1, only_card).is_ok());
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
