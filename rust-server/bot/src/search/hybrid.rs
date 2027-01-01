//! The hybrid leaf (B9): Python's `HybridLeaf` (`search/learned.py`).
//!
//! Where the 2-round continuation stops, the same rule of thumb plays to the **next stable
//! boundary** (the start of a hero's turn or the settled planning, `tensor::boundary`) and the
//! network's value head gives the score of that position, from the point of view of whoever searches. The network was only
//! trained on stable boundaries, so the leaf never shows it a position in the middle of a
//! step. If the continuation already stopped at a boundary, the network evaluates it directly, without playing anything. If
//! someone wins on the way, the score is +1 or -1, without the network.
//!
//! **The leaf's rule of thumb is a separate one** (`HeuristicAgent(environment_seed, live_hints=True)`
//! in the generation's `_hybrid_agent`): another object than the team's `policy`, with the same seed and its
//! own generator, which lives the whole game and spends words only here. It is the leaf's own `Thumb::for_team`.
//! In Python the leaf creates a `_Simulator` with **no** hero "ours": the first move
//! (that of the decision where the continuation stopped) comes out of the continuation and everything after, out of the environment; the two
//! are the same rule of thumb, with the same generator.
//!
//! Reference: `HybridLeaf.evaluate` and `_Simulator.apply_stable_transition_root`
//! (`ismcts/engine.py`). All the memory the leaf uses is its own, per search thread: the translation's
//! scratch, the network's and the rule of thumb; no allocation per call after the first of
//! each size.

use super::engine::{Decision, continuation_key, legal_keys, next_uncommitted, terminal_reward};
use super::guard::{Guard, progress};
use super::key::{Key, hand_keys, request_keys};
use super::leaf::{Leaf, LeafAt};
use super::prior;
use super::{Root, RootKind, SearchConfig, SearchError};
use crate::agent::{Answer, Plan};
use crate::net::{MAX_EDGES, MAX_RECORDS, Net, Scratch};
use crate::tensor::boundary::{Anchor, Boundary, detect};
use crate::tensor::decision::{Decision as Asked, Head, Translator};
use crate::tensor::translate::Translated;
use crate::thumb::Thumb;
use goa2::domain::state::{Game, Phase, State};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Player, ReqKind, Sel, process_stack_until, submit_input};
use std::sync::Arc;

/// The score of a position at a stable boundary: the value head (`evaluate_stable_value`).
/// `viewer` is the hero who owns the root (`root_viewer_id`): whose view of the position it is.
pub trait StableValue {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError>;

    /// The policy head over the root's moves (`Leaf::policy`). The default has none.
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

/// The real network: the value translation (`Translator::value`) and the value head (`Net::value`).
/// The weights are read only and shared among the threads (`Arc`); the translator (with its caches)
/// and the scratches belong to whoever has it.
pub struct NetValue {
    net: Arc<Net>,
    translator: Translator,
    out: Translated,
    scratch: Scratch,
    /// This leaf's input cap: records and edges a position may have. Above it the
    /// leaf returns an error, instead of letting the network's scratch grow up to the network's own cap.
    ceiling: (usize, usize),
    /// What the policy head needs, made at the first `policy` call: a search without `net_prior` never
    /// holds any of it.
    policy: Option<Box<PolicyScratch>>,
}

/// The policy head's workspaces, per search thread: the decision's translation, the candidates' keys
/// (`prior::request_candidates`) and the network's scores.
struct PolicyScratch {
    out: Translated,
    candidates: Vec<Key>,
    logits: Vec<f32>,
}

impl NetValue {
    /// The translator's schemas have to be those the network was trained with (`schema_digests`).
    pub fn new(net: Arc<Net>, translator: Translator) -> Result<NetValue, SearchError> {
        if net.schema_digests() != translator.schema_digests() {
            return Err(SearchError::Leaf(
                "the translator schemas are not the ones the net was trained with",
            ));
        }
        let out = translator.blank(crate::tensor::decision::Head::Value);
        Ok(NetValue {
            net,
            translator,
            out,
            scratch: Scratch::new(),
            ceiling: (MAX_RECORDS, MAX_EDGES),
            policy: None,
        })
    }

    /// Lowers the leaf's input cap (the default is the network's own: `MAX_RECORDS` records and
    /// `MAX_EDGES` edges). The network's scratch grows with the position, so the cap is what limits
    /// each search thread's memory (section 4.4 of the design).
    pub fn with_ceiling(mut self, records: usize, edges: usize) -> NetValue {
        self.ceiling = (records.min(MAX_RECORDS), edges.min(MAX_EDGES));
        self
    }

    /// The bytes the network's scratch has reserved now (the capacity, which only rises up to the largest
    /// position seen). The other scratches (the translation and the tables) are measured by the allocator in the
    /// test `bot/tests/hybrid.rs`.
    pub fn scratch_bytes(&self) -> usize {
        self.scratch.bytes()
    }

    /// The input cap, for the value's position and the policy's alike.
    fn within_ceiling(&self, position: &crate::net::Position) -> Result<(), SearchError> {
        let records: usize = position.tokens.iter().map(|t| t.rows).sum();
        let edges: usize = position.edges.iter().map(|e| e.table.rows).sum();
        if records > self.ceiling.0 || edges > self.ceiling.1 {
            return Err(SearchError::Value(format!(
                "a position of {records} records and {edges} edges is over the leaf ceiling \
                 ({} and {})",
                self.ceiling.0, self.ceiling.1
            )));
        }
        Ok(())
    }

    /// For the proofs: the translated position of the last evaluation.
    pub fn last_position(&self) -> &Translated {
        &self.out
    }
}

impl StableValue for NetValue {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        self.translator
            .value(game, st, boundary, viewer, &mut self.out)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        self.within_ceiling(&self.out.position)?;
        let value = self
            .net
            .value(&self.out.position, &mut self.scratch)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        Ok(f64::from(value))
    }

    /// The policy head over the root's moves: the decision's translation (what the generator records as a
    /// policy row, seen by whoever decides: `root.owner`, or the hero of the planning), the network's score
    /// of each candidate and `prior::distribution` over `legal`.
    fn policy(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
        out: &mut Vec<f64>,
    ) -> Result<bool, SearchError> {
        let mut scratch = match self.policy.take() {
            Some(scratch) => scratch,
            None => Box::new(PolicyScratch {
                out: self.translator.blank(Head::Policy),
                candidates: Vec::new(),
                logits: Vec::new(),
            }),
        };
        let done = self.score_candidates(game, st, root, &mut scratch);
        let result = done.and_then(|()| {
            if !scratch.logits.iter().all(|l| l.is_finite()) {
                return Err(SearchError::Value(
                    "the policy head gave a score that is not finite".into(),
                ));
            }
            if prior::distribution(&scratch.candidates, &scratch.logits, legal, out) {
                Ok(true)
            } else {
                Err(SearchError::Value(
                    "no candidate of the policy head is one of the root's legal moves".into(),
                ))
            }
        });
        self.policy = Some(scratch);
        result
    }
}

impl NetValue {
    /// Translates the root decision and scores its candidates: `scratch.candidates` has their keys and
    /// `scratch.logits` the network's score of each, in the same order.
    fn score_candidates(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        scratch: &mut PolicyScratch,
    ) -> Result<(), SearchError> {
        let decision = match root.kind {
            RootKind::Card { hero } => {
                let window = planning_open_for_second_card(game, st, hero);
                hand_keys(
                    &st.heroes[hero as usize].hand,
                    window,
                    &mut scratch.candidates,
                );
                Asked::Planning { hero }
            }
            RootKind::Input { .. } => {
                let request = st
                    .request
                    .as_ref()
                    .ok_or(SearchError::Internal("an input root without a request"))?;
                prior::request_candidates(request, &mut scratch.candidates);
                Asked::Input {
                    owner: root.owner,
                    request,
                }
            }
        };
        self.translator
            .policy(game, st, decision, &mut scratch.out)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        let rows = scratch.out.position.candidates.table.rows;
        if rows != scratch.candidates.len() {
            return Err(SearchError::Value(format!(
                "the translator gave {rows} candidates, the root has {}",
                scratch.candidates.len()
            )));
        }
        self.within_ceiling(&scratch.out.position)?;
        self.net
            .policy(
                &scratch.out.position,
                &mut self.scratch,
                &mut scratch.logits,
            )
            .map_err(|e| SearchError::Value(e.to_string()))
    }
}

/// How the leaf reached the position it will evaluate.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// The continuation already stopped at a stable boundary: nothing was played.
    Already,
    /// The rule of thumb played to the boundary.
    Played,
    /// Someone won on the way: the score is +1 or -1, without the network.
    Over,
}

/// The hybrid leaf.
pub struct HybridLeaf<V: StableValue> {
    thumb: Thumb,
    /// The seed of the leaf's rule of thumb, when the leaf restarts at each decision of the worker
    /// (`Leaf::restart`).
    seed: Option<Vec<u8>>,
    value: V,
    guard: Guard,
    legal: Vec<Key>,
    /// How the last evaluation reached the position, and which boundary (for the proofs).
    last: Option<(Reach, Option<Boundary>)>,
}

impl<V: StableValue> HybridLeaf<V> {
    /// `thumb`: the leaf's rule of thumb (`Thumb::for_team` with the team's environment seed and
    /// `try_upgrades` off: the `_hybrid_agent`'s `HeuristicAgent(seed, live_hints=True)`).
    pub fn new(thumb: Thumb, value: V) -> HybridLeaf<V> {
        let cfg = SearchConfig::production(1);
        let mut guard = Guard::default();
        guard.max_steps = cfg.max_advance_steps;
        guard.max_transitions = cfg.max_advance_transitions;
        guard.max_forced = cfg.max_forced_decisions;
        HybridLeaf {
            thumb,
            seed: None,
            value,
            guard,
            legal: Vec::new(),
            last: None,
        }
    }

    /// The leaf of a worker of the parallel search: the rule of thumb goes back to `seed` at the start of
    /// each of its decisions (`Leaf::restart`), like the `ArtifactHybridLeaf` that `root_parallel.py`
    /// sends to each worker by `pickle`. That of whoever searches alone lives the whole game.
    pub fn restarting_from(mut self, seed: &[u8]) -> HybridLeaf<V> {
        self.seed = Some(seed.to_vec());
        self
    }

    /// 32-bit words that the leaf's rule-of-thumb generator has already spent (what the check
    /// compares with the Python generator's position after each leaf).
    pub fn words_drawn(&self) -> u64 {
        self.thumb.words_drawn(0)
    }

    /// How the last evaluation reached the position and at which boundary.
    pub fn last(&self) -> Option<(Reach, Option<Boundary>)> {
        self.last
    }

    /// The value evaluator (its scratch, to measure).
    pub fn value_source(&self) -> &V {
        &self.value
    }

    /// The value evaluator, for whoever feeds it from outside (the proofs with the recorded score).
    pub fn value_source_mut(&mut self) -> &mut V {
        &mut self.value
    }

    /// The bytes the leaf holds between calls, apart from the evaluator: the guard's workspaces and the
    /// list of moves.
    pub fn bytes(&self) -> usize {
        self.guard.bytes() + self.legal.capacity() * std::mem::size_of::<Key>()
    }

    /// `apply_stable_transition_root`: applies the rule of thumb's move in `decision` and plays to the
    /// next stable boundary (or the end of the game). `st` is the leaf's copy.
    fn play_to_boundary(
        &mut self,
        game: &Game,
        st: &mut State,
        decision: Decision,
    ) -> Result<Option<Boundary>, SearchError> {
        // A new `_Simulator`: the cheap fingerprints seen, the turns and the repeated decisions reset.
        self.guard.begin_sim();
        self.guard.begin_advance();
        let anchor = Anchor::capture(st);
        let stop = |st: &State, _: &goa2::engine::Frame| anchor.reached(st).is_some();

        legal_keys(st, decision, &mut self.legal);
        let key = if self.legal.is_empty() {
            None
        } else {
            Some(continuation_key(
                &mut self.thumb,
                game,
                st,
                decision,
                &self.legal,
            )?)
        };
        let mut resp: Option<Sel> = None;
        match decision {
            Decision::Card { hero, .. } => {
                self.guard.step()?;
                let before = self.guard.fingerprint(st);
                self.guard.transition(st)?;
                let plan = match key {
                    Some(Key::Card(card)) if st.heroes[hero as usize].hand.contains(&card) => {
                        Plan::Commit(card)
                    }
                    Some(Key::Finish) | None if planning_open_for_second_card(game, st, hero) => {
                        Plan::Finish
                    }
                    Some(Key::Finish) | None if st.heroes[hero as usize].hand.is_empty() => {
                        Plan::Pass
                    }
                    _ => {
                        return Err(SearchError::Internal(
                            "a planning key outside canonical legality",
                        ));
                    }
                };
                apply_plan(game, st, hero, plan, stop)?;
                if st.phase != Phase::GameOver && st.request.is_none() {
                    let after = self.guard.fingerprint(st);
                    if before == after {
                        return Err(progress(
                            "unchanged stable-transition planning ACTION_COMPLETE",
                            st,
                        ));
                    }
                }
            }
            Decision::Input => {
                resp = Some(
                    key.and_then(Key::selection)
                        .ok_or(SearchError::Internal("a stable-transition input key"))?,
                );
            }
            Decision::Over => return Err(SearchError::Internal("a leaf at the end of the game")),
        }

        loop {
            if let Some(boundary) = anchor.reached(st) {
                return Ok(Some(boundary));
            }
            if st.phase == Phase::GameOver {
                return Ok(None);
            }
            if resp.is_none() {
                if let Some(req) = st.request.as_ref() {
                    // Someone's request (here nobody is "ours"): the rule of thumb answers.
                    let fp = self.guard.fingerprint(st);
                    self.guard.forced(fp, false, st)?;
                    self.guard.transition(st)?;
                    let kind = req.kind;
                    if kind != ReqKind::UpgradePhase {
                        if req.player == Player::Simultaneous {
                            return Err(progress(
                                "unsupported simultaneous stable-transition request",
                                st,
                            ));
                        }
                        request_keys(req, &mut self.legal);
                        if self.legal.is_empty() {
                            return Err(progress(
                                "unencodable stable-transition input request",
                                st,
                            ));
                        }
                    }
                    match self.thumb.respond(game, st, req) {
                        Some(Answer::Sel(sel)) => resp = Some(sel),
                        Some(Answer::Skip) => resp = Some(Sel::Choice(Choice::Skip)),
                        Some(Answer::Upgrade { card, .. }) => resp = Some(Sel::Card(card)),
                        // The upgrade abstains when there is nothing to offer: the stack walks and the
                        // request comes back (the guard above catches the loop).
                        None if kind == ReqKind::UpgradePhase => {}
                        None => return Err(SearchError::NoAnswer("a stable-transition request")),
                    }
                    if kind != ReqKind::UpgradePhase
                        && let Some(sel) = resp
                        && !self.legal.contains(&Key::of(sel))
                    {
                        return Err(SearchError::IllegalContinuation);
                    }
                } else if st.phase == Phase::Planning {
                    let Some((hero, window)) = next_uncommitted(game, st) else {
                        return Err(progress(
                            "planning state has no pending hero and is not a stable boundary",
                            st,
                        ));
                    };
                    let fp = self.guard.fingerprint(st);
                    self.guard.forced(fp, false, st)?;
                    let _ = window;
                    self.guard.step()?;
                    self.guard.transition(st)?;
                    let before = fp;
                    let plan = self.thumb.choose_planning(game, st, hero);
                    apply_plan(game, st, hero, plan, stop)?;
                    if st.phase != Phase::GameOver && st.request.is_none() {
                        let after = self.guard.fingerprint(st);
                        if before == after {
                            return Err(progress(
                                "unchanged stable-transition planning ACTION_COMPLETE",
                                st,
                            ));
                        }
                    }
                    continue;
                }
            }
            // `session.advance(response, stop_before_step=...)`.
            self.guard.step()?;
            let before = self.guard.fingerprint(st);
            self.guard.transition(st)?;
            if let Some(sel) = resp.take() {
                submit_input(st, sel).map_err(SearchError::Engine)?;
            }
            process_stack_until(game, st, stop);
            if st.phase != Phase::GameOver
                && st.request.is_none()
                && anchor.reached(st).is_none()
                && before == self.guard.fingerprint(st)
            {
                return Err(progress("unchanged stable-transition ACTION_COMPLETE", st));
            }
        }
    }
}

/// Applies `hero`'s planning and, if it closed the phase, runs the stack stopping at the boundary
/// (`_check_after_planning(stop_before_step=...)`).
fn apply_plan(
    game: &Game,
    st: &mut State,
    hero: u8,
    plan: Plan,
    stop: impl FnMut(&State, &goa2::engine::Frame) -> bool,
) -> Result<(), SearchError> {
    match plan {
        Plan::Commit(card) => commit_card(game, st, hero, card),
        Plan::Finish => finish_planning(game, st, hero),
        Plan::Pass => pass_turn(game, st, hero),
    }
    .map_err(SearchError::Engine)?;
    if st.phase != Phase::Planning {
        process_stack_until(game, st, stop);
    }
    Ok(())
}

impl<V: StableValue> Leaf for HybridLeaf<V> {
    fn restart(&mut self) {
        if let Some(seed) = &self.seed {
            self.thumb.reseed_team(seed);
        }
    }

    fn policy(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
        out: &mut Vec<f64>,
    ) -> Result<bool, SearchError> {
        self.value.policy(game, st, root, legal, out)
    }

    /// `HybridLeaf.evaluate`.
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        if let Some(boundary) = detect(at.st) {
            self.last = Some((Reach::Already, Some(boundary)));
            return self.value.value(at.game, at.st, &boundary, at.root_viewer);
        }
        // With the enemies imagined, the leaf plays the styles this simulation drew.
        if let Some(styles) = at.styles {
            self.thumb.follow_styles(styles);
        }
        // The leaf's position stays as the search left it: the rule of thumb plays on a copy.
        let mut st = at.st.clone();
        match self.play_to_boundary(at.game, &mut st, at.decision)? {
            Some(boundary) => {
                self.last = Some((Reach::Played, Some(boundary)));
                self.value.value(at.game, &st, &boundary, at.root_viewer)
            }
            None => {
                self.last = Some((Reach::Over, None));
                Ok(2.0 * terminal_reward(at.game, &st, at.perspective)? - 1.0)
            }
        }
    }
}
