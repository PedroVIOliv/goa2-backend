//! The guards against a simulation loop: the numeric fingerprint of the state and the caps.
//!
//! Reference: `ismcts/engine.py` (`_Fingerprint`, `_state_fingerprint`, `_SEEN_CHEAP`,
//! `_Simulator.advance`, `_check_advance_budget`, `_record_transition`).
//!
//! **What Python does in a loop.** No guard has a way out: the simulation raises
//! `SearchProgressionError` (or `SearchAdvanceLimitExceeded`), the error goes up through the search and the
//! agent and **brings down the game** of the generator (there is no fallback to the rule of thumb). The guards are:
//! (1) the same environment planning (state, hero, window) twice in the same advance;
//! (2) the same environment request (state) twice in the same advance; (3) a session advance that
//! returns to the same state; (4) the same forced decision twice on the path (and in the more than 256);
//! (5) more than 1024 transitions in one advance; (6) more than 10,000 loop turns in one simulation.
//!
//! **The fingerprint.** Python serializes the whole state only when the cheap fingerprint has already been seen before
//! in the simulation (the serialization was a fifth of each simulation, and the guards almost never
//! meet a state again): the `_Fingerprint(cheap, full)` is only equal to another if both have
//! the `full`, that is, a real loop is caught one cycle later than it would be with the
//! eager serialization. Here it is the same: `cheap` is a 64-bit hash of the cheap fields; `full` is a 64-bit
//! hash of the whole state's `Debug` (written straight into the hasher, without allocating), computed only the
//! second time the `cheap` appears. Two fingerprints are only equal with both hashes equal.
//!
//! The Rust engine runs the stack up to the next request in a single call (Python's `session.advance`
//! returns at each completed action or phase change), so the transition counts are smaller
//! than Python's in the same game; the caps only decide what to do in a loop, and a sensible
//! engine does not loop.

use super::SearchError;
use goa2::domain::state::State;
use std::collections::HashSet;
use std::fmt::{self, Write as _};
use std::hash::{DefaultHasher, Hash, Hasher};

/// A state's fingerprint: `cheap` always, `full` only when the `cheap` had already been seen.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Fingerprint {
    cheap: u64,
    full: Option<u64>,
}

impl PartialEq for Fingerprint {
    /// Equal only with both `full`s present and equal (and the `cheap` too).
    fn eq(&self, other: &Fingerprint) -> bool {
        self.cheap == other.cheap && self.full.is_some() && self.full == other.full
    }
}

/// Writes the state's `Debug` straight into a hasher.
struct HashWriter(DefaultHasher);

impl fmt::Write for HashWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.write(s.as_bytes());
        Ok(())
    }
}

/// `_cheap_state_key`: the cheap fields (phase, round, turn, the top of the stack, where each
/// entity is, each hero's hand and gold...), hashed.
fn cheap_key(st: &State) -> u64 {
    let mut h = DefaultHasher::new();
    (st.phase as u8).hash(&mut h);
    st.round.hash(&mut h);
    st.turn.hash(&mut h);
    st.next_entity_id.hash(&mut h);
    st.stack.len().hash(&mut h);
    st.stack
        .last()
        .map(|f| std::mem::discriminant(&f.step))
        .hash(&mut h);
    st.active_effects.len().hash(&mut h);
    st.current_actor.hash(&mut h);
    st.resolution_owner.hash(&mut h);
    st.lives.hash(&mut h);
    st.pos.hash(&mut h);
    st.pending_inputs.len().hash(&mut h);
    for hero in st.heroes.iter() {
        hero.hand.len().hash(&mut h);
        hero.discard.len().hash(&mut h);
        hero.played.len().hash(&mut h);
        hero.gold.hash(&mut h);
        hero.level.hash(&mut h);
        hero.current.hash(&mut h);
    }
    match &st.request {
        Some(r) => (r.kind as u8, r.options.len(), r.can_skip).hash(&mut h),
        None => 0u8.hash(&mut h),
    }
    h.finish()
}

/// The whole state, hashed (Python's `model_dump_json` without the board).
fn full_key(st: &State) -> u64 {
    let mut w = HashWriter(DefaultHasher::new());
    // `write!` into a `fmt::Write` only fails if the writer fails, and this one does not.
    let _ = write!(w, "{st:?}");
    w.0.finish()
}

/// The state of a simulation's caps and guards. The vectors are reused.
#[derive(Debug, Default)]
pub(crate) struct Guard {
    seen_cheap: HashSet<u64>,
    /// Loop turns of `advance` in this simulation (`advance_steps`).
    steps: u32,
    /// Transitions of the advance in progress (`_current_advance_transitions`).
    transitions: u32,
    /// What this advance has already seen (zeroed at each `advance`).
    planning: Vec<(Fingerprint, u8, bool)>,
    inputs: Vec<Fingerprint>,
    /// The forced decisions of the descent path and those of the continuation (each with its own set).
    forced_path: Vec<Fingerprint>,
    forced_rollout: Vec<Fingerprint>,
    pub(crate) max_steps: u32,
    pub(crate) max_transitions: u32,
    pub(crate) max_forced: u32,
}

impl Guard {
    /// The bytes the guard's workspaces hold (the reserved capacity). The set of fingerprints
    /// seen grows at most up to `max_steps` entries per simulation.
    pub(crate) fn bytes(&self) -> usize {
        use std::mem::size_of;
        // One `HashSet` entry weighs the `u64` plus the table's control byte.
        self.seen_cheap.capacity() * (size_of::<u64>() + 1)
            + self.planning.capacity() * size_of::<(Fingerprint, u8, bool)>()
            + (self.inputs.capacity()
                + self.forced_path.capacity()
                + self.forced_rollout.capacity())
                * size_of::<Fingerprint>()
    }

    /// A new simulation (`_Simulator.__init__`): the cheap fingerprints seen and the loop turns reset.
    pub(crate) fn begin_sim(&mut self) {
        self.seen_cheap.clear();
        self.steps = 0;
        self.transitions = 0;
        self.forced_path.clear();
    }

    /// A new advance (`advance`): the transitions and what it has seen reset.
    pub(crate) fn begin_advance(&mut self) {
        self.transitions = 0;
        self.planning.clear();
        self.inputs.clear();
    }

    /// A new continuation (`_rollout`): its forced decisions reset.
    pub(crate) fn begin_rollout(&mut self) {
        self.forced_rollout.clear();
    }

    /// `_check_advance_budget`: one loop turn.
    pub(crate) fn step(&mut self) -> Result<(), SearchError> {
        if self.steps >= self.max_steps {
            return Err(SearchError::AdvanceLimit {
                steps: self.max_steps,
            });
        }
        self.steps += 1;
        Ok(())
    }

    /// `_record_transition`: one transition of the advance (environment planning, answer, stack).
    pub(crate) fn transition(&mut self, st: &State) -> Result<(), SearchError> {
        self.transitions += 1;
        if self.transitions > self.max_transitions {
            return Err(progress("advance transition limit exceeded", st));
        }
        Ok(())
    }

    /// `_state_fingerprint`.
    pub(crate) fn fingerprint(&mut self, st: &State) -> Fingerprint {
        let cheap = cheap_key(st);
        let full = if self.seen_cheap.insert(cheap) {
            None
        } else {
            Some(full_key(st))
        };
        Fingerprint { cheap, full }
    }

    /// Has `hero`'s environment planning already been seen in this advance?
    pub(crate) fn repeated_planning(&mut self, fp: Fingerprint, hero: u8, window: bool) -> bool {
        let seen = self
            .planning
            .iter()
            .any(|(f, h, w)| *f == fp && *h == hero && *w == window);
        if !seen {
            self.planning.push((fp, hero, window));
        }
        seen
    }

    /// Has the environment request already been seen in this advance?
    pub(crate) fn repeated_input(&mut self, fp: Fingerprint) -> bool {
        let seen = self.inputs.contains(&fp);
        if !seen {
            self.inputs.push(fp);
        }
        seen
    }

    /// A forced decision (no branch: the empty hand, the request without an option): the same one twice on the
    /// path, or more than the cap, is a loop. `rollout` picks the continuation's set instead of the
    /// descent path's (each has its own, as in Python).
    pub(crate) fn forced(
        &mut self,
        fp: Fingerprint,
        rollout: bool,
        st: &State,
    ) -> Result<(), SearchError> {
        let set = if rollout {
            &mut self.forced_rollout
        } else {
            &mut self.forced_path
        };
        if set.contains(&fp) {
            return Err(progress("repeated forced decision", st));
        }
        if set.len() >= self.max_forced as usize {
            return Err(progress("forced decision limit exceeded", st));
        }
        set.push(fp);
        Ok(())
    }
}

/// `SearchProgressionError`: where the simulation was when the guard fired.
pub(crate) fn progress(reason: &'static str, st: &State) -> SearchError {
    SearchError::Progression {
        reason,
        phase: st.phase.name(),
        round: st.round,
        turn: st.turn,
        stack_depth: st.stack.len(),
        top_step: st
            .stack
            .last()
            .map(|f| format!("{:?}", f.step).chars().take(80).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(cheap: u64, full: Option<u64>) -> Fingerprint {
        Fingerprint { cheap, full }
    }

    fn tiny_state() -> State {
        let heroes = goa2::data::heroes().expect("heroes");
        let (_, st) = crate::create(
            &heroes,
            "forgotten_island",
            &["Arien"],
            &["Brogan"],
            goa2::domain::state::GameType::Long,
            1,
        )
        .expect("game");
        st
    }

    #[test]
    fn the_same_state_is_caught_on_the_third_look_and_a_changed_one_is_not() {
        let mut g = Guard::default();
        let mut st = tiny_state();
        let (a, b, c) = (g.fingerprint(&st), g.fingerprint(&st), g.fingerprint(&st));
        assert_ne!(a, b, "the first time only has the cheap summary");
        assert_eq!(b, c);
        st.heroes[0].gold += 1;
        let d = g.fingerprint(&st);
        assert_ne!(d, c, "the gold changed");
        // The state equal in the cheap hash but different inside (the `Debug` catches what the cheap one
        // does not look at): the gold cycle is equal, but a field outside the cheap fingerprint changed.
        let mut other = tiny_state();
        other.heroes[0].wish_cast_count += 1;
        let e1 = g.fingerprint(&other);
        let e2 = g.fingerprint(&other);
        let base = g.fingerprint(&tiny_state());
        assert_ne!(e2, base);
        let _ = e1;
    }

    #[test]
    fn a_fingerprint_equals_another_only_with_both_full_hashes() {
        assert_ne!(
            fp(1, None),
            fp(1, None),
            "the cheap summary alone proves nothing"
        );
        assert_ne!(fp(1, Some(7)), fp(1, None));
        assert_ne!(fp(1, Some(7)), fp(1, Some(8)));
        assert_ne!(fp(1, Some(7)), fp(2, Some(7)));
        assert_eq!(fp(1, Some(7)), fp(1, Some(7)));
    }

    #[test]
    fn a_repeated_input_is_caught_on_the_third_sight() {
        let mut g = Guard::default();
        // Third time of the same state: the first fingerprint is cheap (`full` empty), the second
        // already brings the `full` and enters the set, the third is equal to it.
        let (a, b, c) = (fp(5, None), fp(5, Some(9)), fp(5, Some(9)));
        assert!(!g.repeated_input(a));
        assert!(!g.repeated_input(b));
        assert!(g.repeated_input(c));
        g.begin_advance();
        assert!(!g.repeated_input(c), "the next advance starts over");
    }

    #[test]
    fn the_planning_guard_keys_on_hero_and_window() {
        let mut g = Guard::default();
        let f = fp(3, Some(1));
        assert!(!g.repeated_planning(f, 0, false));
        assert!(!g.repeated_planning(f, 1, false));
        assert!(!g.repeated_planning(f, 0, true));
        assert!(g.repeated_planning(f, 0, false));
    }

    #[test]
    fn the_step_and_forced_ceilings_count() {
        let mut g = Guard {
            max_steps: 2,
            ..Guard::default()
        };
        g.begin_sim();
        assert!(g.step().is_ok());
        assert!(g.step().is_ok());
        assert!(matches!(
            g.step(),
            Err(SearchError::AdvanceLimit { steps: 2 })
        ));
        g.begin_sim();
        assert!(g.step().is_ok(), "a new simulation resets the turns");
    }

    #[test]
    fn forced_decisions_repeat_or_run_out_per_set() {
        let st = tiny_state();
        let mut g = Guard {
            max_forced: 2,
            ..Guard::default()
        };
        assert!(g.forced(fp(1, Some(1)), false, &st).is_ok());
        assert!(matches!(
            g.forced(fp(1, Some(1)), false, &st),
            Err(SearchError::Progression {
                reason: "repeated forced decision",
                ..
            })
        ));
        // The continuation has its own set.
        assert!(g.forced(fp(1, Some(1)), true, &st).is_ok());
        assert!(g.forced(fp(2, Some(2)), false, &st).is_ok());
        assert!(matches!(
            g.forced(fp(3, Some(3)), false, &st),
            Err(SearchError::Progression {
                reason: "forced decision limit exceeded",
                ..
            })
        ));
        g.begin_sim();
        assert!(
            g.forced(fp(3, Some(3)), false, &st).is_ok(),
            "the path resets at each simulation"
        );
    }
}
