//! The value head's stable boundaries (`automata/runtime/value_boundary.py` and
//! `automata/harness/value_boundaries.py`): the two instants at which the position is evaluated, the
//! start of a hero's turn and the settled planning, and the tracker that finds them in the
//! played trajectory, without pausing it.

use goa2::domain::state::{EntityKind, Game, Phase, State};
use goa2::engine::Frame;
use goa2::engine::steps::Step;

/// The two settled states in which a position can be evaluated.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BoundaryKind {
    /// Right before the drawn hero starts to resolve (the respawn or card-resolution step
    /// still intact on top of the stack).
    ActorReady,
    /// Settled planning: empty stack and no confirmed card (only empty-hand passes).
    PlanningReady,
}

/// A boundary: the kind, the round and the turn, and the hero who is about to act (only in `ActorReady`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub kind: BoundaryKind,
    pub round: u16,
    pub turn: u8,
    pub actor: Option<u8>,
}

/// `detect_stable_value_boundary`, with the step on top of the stack in view.
pub fn detect(st: &State) -> Option<Boundary> {
    if st.phase == Phase::Resolution && !st.stack.is_empty() {
        let top: &Frame = st.stack.last()?;
        let (Step::RespawnHero { hero } | Step::ResolveCard { hero }) = top.step else {
            return None;
        };
        // The step that has already asked or already received the answer is inside the hero's resolution.
        if top.base.pending.is_some() || st.request.is_some() {
            return None;
        }
        let is_hero = |e: Option<u16>| {
            e.is_some_and(
                |e| matches!(st.entities[e as usize].kind, EntityKind::Hero(h) if h == hero),
            )
        };
        if !is_hero(st.current_actor) || st.resolution_owner != Some(hero) {
            return None;
        }
        return Some(Boundary {
            kind: BoundaryKind::ActorReady,
            round: st.round,
            turn: st.turn,
            actor: Some(hero),
        });
    }
    if st.phase != Phase::Planning || !st.stack.is_empty() {
        return None;
    }
    if st
        .heroes
        .iter()
        .any(|h| h.pending_second.is_some() || h.planning_done)
    {
        return None;
    }
    for &(hero, card) in &st.pending_inputs {
        if card.is_some() || !st.heroes[hero as usize].hand.is_empty() {
            return None;
        }
    }
    Some(Boundary {
        kind: BoundaryKind::PlanningReady,
        round: st.round,
        turn: st.turn,
        actor: None,
    })
}

/// A transition's origin (`StableTransitionAnchor`).
#[derive(Copy, Clone, Debug)]
pub struct Anchor {
    phase: Phase,
    round: u16,
    turn: u8,
    owner: Option<u8>,
}

impl Anchor {
    pub fn capture(st: &State) -> Anchor {
        Anchor {
            phase: st.phase,
            round: st.round,
            turn: st.turn,
            owner: st.resolution_owner,
        }
    }

    /// `transition_reached`: the boundary beyond this origin, if `st` is on one.
    pub fn reached(&self, st: &State) -> Option<Boundary> {
        let boundary = detect(st)?;
        let later = (boundary.round, boundary.turn) > (self.round, self.turn);
        if self.phase == Phase::Planning {
            return (boundary.kind == BoundaryKind::ActorReady || later).then_some(boundary);
        }
        if self.owner.is_some() {
            return match boundary.kind {
                BoundaryKind::ActorReady => {
                    (boundary.actor != self.owner || later).then_some(boundary)
                }
                BoundaryKind::PlanningReady => later.then_some(boundary),
            };
        }
        if boundary.kind == BoundaryKind::ActorReady {
            return Some(boundary);
        }
        (later || st.phase != self.phase).then_some(boundary)
    }
}

/// `StableBoundaryTracker`: who decided since the previous boundary and the origin of the next. The
/// `viewers` have a cap: the number of heroes at the table (each enters once).
#[derive(Debug)]
pub struct Tracker {
    anchor: Anchor,
    viewers: Vec<u8>,
}

impl Tracker {
    pub fn new(st: &State) -> Tracker {
        Tracker {
            anchor: Anchor::capture(st),
            viewers: Vec::with_capacity(st.heroes.len()),
        }
    }

    /// `record_viewer`.
    pub fn viewer(&mut self, hero: u8) {
        if !self.viewers.contains(&hero) {
            self.viewers.push(hero);
        }
    }

    /// `observe`: if `st` reached a boundary, calls `record` with it and with whoever decided since
    /// the previous one, in id order (Python's `sorted`, by text), and restarts. With nobody who
    /// decided the origin moves, but nothing is recorded.
    pub fn observe<E>(
        &mut self,
        game: &Game,
        st: &State,
        record: impl FnOnce(Boundary, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        let Some(boundary) = self.anchor.reached(st) else {
            return Ok(());
        };
        self.anchor = Anchor::capture(st);
        if self.viewers.is_empty() {
            return Ok(());
        }
        self.viewers
            .sort_unstable_by(|&a, &b| game.heroes[a as usize].id.cmp(&game.heroes[b as usize].id));
        let result = record(boundary, &self.viewers);
        self.viewers.clear();
        result
    }
}
