//! The leaf: the score the search gives to the position where the 2-round continuation stopped.
//!
//! This is the **only point** where the score enters the search: the search calls `Leaf::value` once per
//! simulation that did not end the game, and the rest (the descent, the expansion, the backpropagation) does not know
//! where it comes from. Three cases:
//!
//! - `Material`: the reference bot's leaf, `tanh(public_material / 5)` (Python's `HeuristicLeafEvaluator`):
//!   lives, gold and minions on the board, no network;
//! - `Recorded`: the scores that Python recorded, returned in the order in which the search asks for them. It is
//!   the design's proof 2 (the search with the network's leaf, without the network): if the search and the rule of thumb
//!   are right, the search asks for the same leaves in the same order and reaches the same statistics;
//! - the **hybrid** (the rule of thumb plays to the stable boundary and the network gives the score,
//!   `HybridLeaf`) is B9: it enters by implementing `Leaf` and nothing else in the search changes.
//!
//! The score is the searcher's (`at.perspective`), in [-1, 1]; the search turns it into a reward in [0, 1]
//! (`0.5 * (v + 1)`).

use super::engine::Decision;
use super::key::Key;
use super::{Root, SearchError};
use crate::style::Style;
use goa2::domain::board::{MinionType, Team};
use goa2::domain::state::{EntityKind, Game, State};

/// Where the search stopped and for whom it evaluates.
#[derive(Copy, Clone, Debug)]
pub struct LeafAt<'a> {
    pub game: &'a Game,
    /// The leaf's position (never terminal: the end of the game is worth 0 or 1 without a leaf).
    pub st: &'a State,
    /// The searching team: the value is theirs.
    pub perspective: Team,
    /// The hero who owns the root (`root_viewer_id`): whose view the score may use.
    pub root_viewer: u8,
    /// The hero who owns the decision where the continuation stopped (`current_owner_id`).
    pub owner: u8,
    /// The decision where the continuation stopped: never `Over` (the end of the game is worth 0 or 1 without a leaf).
    pub decision: Decision,
    /// The style every hero plays in this simulation, by index into `Game::heroes`, when the
    /// search imagines its enemies (`Thumb::imagining`): a leaf that plays on follows it. `None`
    /// otherwise, and the leaf plays the styles it has.
    pub styles: Option<&'a [Style]>,
}

/// Whoever gives the leaf's score.
pub trait Leaf {
    /// The position's score, in [-1, 1], from `at.perspective`'s point of view.
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError>;

    /// The leaf of a worker of the parallel search restarts at each decision: in Python it travels
    /// by `pickle` with the decision and is born again in the process (`ArtifactHybridLeaf.__setstate__`),
    /// with its rule of thumb on the seed. A leaf that keeps nothing between decisions does
    /// nothing.
    fn restart(&mut self) {}

    /// The network's policy head over the root's moves (`SearchConfig::net_prior`), as a distribution
    /// aligned with `legal` that sums to one: `st` is the root's position, `root` says who decides.
    /// `Ok(false)` (the default): this leaf has no policy head, and the search refuses a `net_prior` over it.
    fn policy(
        &mut self,
        _game: &Game,
        _st: &State,
        _root: Root<'_>,
        _legal: &[Key],
        _out: &mut Vec<f64>,
    ) -> Result<bool, SearchError> {
        Ok(false)
    }
}

/// `public_material` (`public_consequence.py`): the difference in lives, plus 0.1 per gold and 0.25 per
/// minion value on the board (heavy is worth 4, the others 2), from `perspective`'s point of view.
pub fn public_material(game: &Game, st: &State, perspective: Team) -> f64 {
    let (us, them) = (perspective.index(), perspective.other().index());
    // The sums are of integers (Python's `sum`), then the floating-point computation in its order.
    let mut score = f64::from(i32::from(st.lives[us]) - i32::from(st.lives[them]));
    let mut gold = [0i32; 2];
    for (g, h) in game.heroes.iter().zip(st.heroes.iter()) {
        gold[g.team.index()] += i32::from(h.gold);
    }
    score += 0.1 * f64::from(gold[us] - gold[them]);
    let mut minions = [0i32; 2];
    for (team, list) in st.minions.iter().enumerate() {
        for &m in list {
            if st.pos[m as usize].is_none() {
                continue;
            }
            if let EntityKind::Minion { kind, .. } = st.entities[m as usize].kind {
                minions[team] += if kind == MinionType::Heavy { 4 } else { 2 };
            }
        }
    }
    score += 0.25 * f64::from(minions[us] - minions[them]);
    score
}

/// The material score: `HeuristicLeafEvaluator.evaluate`.
#[derive(Copy, Clone, Debug, Default)]
pub struct Material;

impl Leaf for Material {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        if let Some(winner) = at.st.winner {
            return Ok(if winner == at.perspective { 1.0 } else { -1.0 });
        }
        Ok((public_material(at.game, at.st, at.perspective) / 5.0).tanh())
    }
}

/// The recorded scores, in the order in which the search asks for them.
#[derive(Clone, Debug, Default)]
pub struct Recorded {
    notes: Vec<f64>,
    next: usize,
}

impl Recorded {
    /// Swaps the scores (those of one simulation, or those of a whole decision).
    pub fn load(&mut self, notes: impl IntoIterator<Item = f64>) {
        self.notes.clear();
        self.notes.extend(notes);
        self.next = 0;
    }

    /// How many scores have not been asked for yet.
    pub fn left(&self) -> usize {
        self.notes.len() - self.next
    }
}

impl Leaf for Recorded {
    fn value(&mut self, _at: &LeafAt<'_>) -> Result<f64, SearchError> {
        let note = self
            .notes
            .get(self.next)
            .copied()
            .ok_or(SearchError::Leaf("the recorded leaf notes ran out"))?;
        self.next += 1;
        Ok(note)
    }
}
