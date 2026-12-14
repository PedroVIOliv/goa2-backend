//! The search loop: the simulator, the descent, the continuation, the backpropagation and the lock.
//!
//! Reference: `ismcts/engine.py` (`_Simulator.advance`, `apply_ours`, `_rollout`, `_simulate`,
//! `search`) and `strategy.py` (`ISMCTSStrategy.select`). Python's names are in the comments
//! where the computation is the same.

use super::guard::progress;
use super::key::{Key, hand_keys, request_keys};
use super::leaf::{Leaf, LeafAt};
use super::lock::{self, Stat};
use super::prior;
use super::tree::{NodeId, ROOT, Rule, Tree};
use super::{
    Control, Lines, Outcome, Root, RootKind, Scratch, SearchConfig, SearchError, SimTrace, Skipped,
    Watch, team_of,
};
use crate::agent::{Answer, Plan};
use crate::determinize::determinize;
use crate::driver::{Winner, winner_of};
use crate::thumb::Thumb;
use goa2::domain::board::Team;
use goa2::domain::state::{Game, Phase, State};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Player, ReqKind, Request, Sel, process_stack, submit_input};
use goa2::py::PyRandom;

/// `DecisionDescriptor`: what the simulator hands to the search.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Decision {
    /// The planning of one of our heroes; `window` is the second card's window (the "I'm done").
    Card { hero: u8, window: bool },
    /// The open request (`State::request`), addressed to one of our heroes.
    Input,
    /// The game ended.
    Over,
}

/// `terminal_reward`: 1 if `team` won, 0 if it lost; fails closed with no winner.
pub(crate) fn terminal_reward(game: &Game, st: &State, team: Team) -> Result<f64, SearchError> {
    let side = match winner_of(st) {
        Some(Winner::Team(t)) => t,
        Some(Winner::Hero(h)) => {
            team_of(game, h).ok_or(SearchError::Internal("an unknown winning hero"))?
        }
        None => return Err(SearchError::NoWinner),
    };
    Ok(if side == team { 1.0 } else { 0.0 })
}

/// `AgentContinuationPolicy.choose`: the move that `thumb` chooses in a decision; it has to be one of the
/// `legal` (the order and the key are the tree's). The hybrid leaf uses the same computation with its own rule of
/// thumb.
pub(crate) fn continuation_key(
    thumb: &mut Thumb,
    game: &Game,
    st: &State,
    decision: Decision,
    legal: &[Key],
) -> Result<Key, SearchError> {
    let key = match decision {
        Decision::Card { hero, .. } => match thumb.choose_planning(game, st, hero) {
            Plan::Commit(card) => Key::Card(card),
            Plan::Finish | Plan::Pass => Key::Finish,
        },
        Decision::Input => {
            let req = st
                .request
                .as_ref()
                .ok_or(SearchError::Internal("an input decision without a request"))?;
            match thumb.respond(game, st, req) {
                Some(Answer::Sel(sel)) => Key::of(sel),
                Some(Answer::Skip) => Key::Skip,
                _ => return Err(SearchError::NoAnswer("the continuation")),
            }
        }
        Decision::Over => return Err(SearchError::Internal("a continuation after the end")),
    };
    if legal.contains(&key) {
        Ok(key)
    } else {
        Err(SearchError::IllegalContinuation)
    }
}

/// `legal_keys(decision)`: the decision's moves, in the engine's order (`out` is cleared first).
pub(crate) fn legal_keys(st: &State, decision: Decision, out: &mut Vec<Key>) {
    match decision {
        Decision::Card { hero, window } => hand_keys(&st.heroes[hero as usize].hand, window, out),
        Decision::Input => match st.request.as_ref() {
            Some(req) => request_keys(req, out),
            None => out.clear(),
        },
        Decision::Over => out.clear(),
    }
}

/// Who a root request is for and when: the round, the turn and the hero. A decision that is the next step
/// of the same action is a request for the same hero, in the same round and turn (`Engine::follows`).
#[derive(Copy, Clone, Debug, PartialEq)]
struct Seat {
    round: u16,
    turn: u8,
    hero: u8,
}

/// The seat of the request that `decision` is, if it is a request for a hero.
fn seat_of(st: &State, decision: Decision) -> Option<Seat> {
    match (decision, st.request.as_ref()?.player) {
        (Decision::Input, Player::Hero(hero)) => Some(Seat {
            round: st.round,
            turn: st.turn,
            hero,
        }),
        _ => None,
    }
}

/// What a simulation returns for whoever counts.
struct SimOut {
    child: Option<usize>,
    value: f64,
    depth: usize,
}

/// `_branchable`: the search only branches where the choice is in the options. Python's upgrade
/// request has no options (the engine's lists the cards of all the pairs): it is never a node.
fn branchable(req: &Request) -> bool {
    !req.options.is_empty() && req.kind != ReqKind::UpgradePhase
}

/// `_next_uncommitted` (the order of `_inspect_planning`): the first hero, in table order, who
/// owes a card, a second card or the "I'm done".
pub(crate) fn next_uncommitted(game: &Game, st: &State) -> Option<(u8, bool)> {
    for hero in 0..st.heroes.len() as u8 {
        if planning_open_for_second_card(game, st, hero) {
            return Some((hero, true));
        }
        if st.pending_inputs.iter().any(|(h, _)| *h == hero) {
            continue;
        }
        return Some((hero, false));
    }
    None
}

/// The simulator and the search of one decision. It lives the time of one `Search::run` call.
pub(crate) struct Engine<'a> {
    pub(crate) game: &'a Game,
    pub(crate) thumb: &'a mut Thumb,
    /// The rule of thumb only for the root's prior (Python's `root_prior`), if the agent has one.
    pub(crate) root_thumb: Option<&'a mut Thumb>,
    pub(crate) leaf: &'a mut dyn Leaf,
    /// The deadline and the stop request (from the live server).
    pub(crate) control: Control<'a>,
    /// How many deadline checks have already gone by: the clock is only read every 8.
    pub(crate) ticks: u32,
    pub(crate) cfg: &'a SearchConfig,
    pub(crate) tree: &'a mut Tree,
    pub(crate) s: &'a mut Scratch,
    pub(crate) rng: PyRandom,
    pub(crate) owned: &'a [u8],
    pub(crate) owner: u8,
    /// `our_team`.
    pub(crate) team: Team,
    /// `context.current_owner_id`: the owner of the last decision seen.
    pub(crate) cur_owner: u8,
    /// How many times the simulator answered for someone else (an environment request, another hero's
    /// planning) since the search began; `follows` reads the difference around one move.
    pub(crate) others: u32,
}

impl Engine<'_> {
    // --- the deadline ------------------------------------------------------------------------------

    /// `_check_deadline` and the stop request, at each simulator step. With no deadline nor request
    /// (the generation) it is a single branch; with one, the clock is read every 8 steps (a step costs
    /// microseconds, and the read about 20 ns).
    #[inline]
    fn check(&mut self) -> Result<(), SearchError> {
        if !self.control.active() {
            return Ok(());
        }
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks & 7 != 0 {
            return Ok(());
        }
        self.check_now()
    }

    /// The real check: the stop request and then the deadline.
    fn check_now(&self) -> Result<(), SearchError> {
        use std::sync::atomic::Ordering;
        if self
            .control
            .cancel
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            return Err(SearchError::Cancelled);
        }
        if self
            .control
            .deadline
            .is_some_and(|d| std::time::Instant::now() >= d)
        {
            return Err(SearchError::Deadline);
        }
        Ok(())
    }

    // --- the simulator ---------------------------------------------------------------------

    /// `_is_owned_request`: the request is from a hero that the searching team controls (in a team request,
    /// it is enough that one of them is in it). The simultaneous request (upgrade) is never ours.
    fn owned_request(&self, req: &Request) -> bool {
        match req.player {
            Player::Hero(h) => self.owned.contains(&h),
            Player::Team(t) => self.owned.iter().any(|&h| team_of(self.game, h) == Some(t)),
            Player::Simultaneous => false,
        }
    }

    /// `_Simulator.advance`: walks to a decision of ours or the end of the game. What is not ours
    /// (the others' planning, the requests that are not ours or do not branch) the team's rule of
    /// thumb answers. `resp` is the answer that the advance applies first.
    fn advance(&mut self, st: &mut State, mut resp: Option<Sel>) -> Result<Decision, SearchError> {
        self.s.guard.begin_advance();
        loop {
            self.s.guard.step()?;
            // `_check_deadline` inside the simulator loop (`engine.py:603`).
            self.check()?;
            if let Some(sel) = resp.take() {
                self.s.guard.transition(st)?;
                submit_input(st, sel).map_err(SearchError::Engine)?;
                process_stack(self.game, st);
            }
            if st.phase == Phase::GameOver {
                return Ok(Decision::Over);
            }
            if let Some(req) = st.request.as_ref() {
                if self.owned_request(req) && branchable(req) {
                    return Ok(Decision::Input);
                }
                // Someone else's request (or one with no branch, like the upgrade): the rule of thumb answers. The
                // answer is only applied on the next turn (Python's `known_fingerprint`).
                let fp = self.s.guard.fingerprint(st);
                self.s.guard.transition(st)?;
                if self.s.guard.repeated_input(fp) {
                    return Err(progress("repeated environment input decision", st));
                }
                let kind = req.kind;
                self.others = self.others.wrapping_add(1);
                match self.thumb.respond(self.game, st, req) {
                    Some(Answer::Sel(sel)) => resp = Some(sel),
                    Some(Answer::Skip) => resp = Some(Sel::Choice(Choice::Skip)),
                    Some(Answer::Upgrade { card, .. }) => resp = Some(Sel::Card(card)),
                    // The upgrade abstains when there is nothing to offer right now: the conductor advances the
                    // stack and asks again (the guard above catches the loop).
                    None if kind == ReqKind::UpgradePhase => process_stack(self.game, st),
                    None => return Err(SearchError::NoAnswer("an environment request")),
                }
                continue;
            }
            if st.phase == Phase::Planning
                && let Some((hero, window)) = next_uncommitted(self.game, st)
            {
                if self.owned.contains(&hero) {
                    return Ok(Decision::Card { hero, window });
                }
                // The commitment of someone who is not ours (a teammate or an enemy): the team's rule of thumb.
                let fp = self.s.guard.fingerprint(st);
                self.s.guard.transition(st)?;
                if self.s.guard.repeated_planning(fp, hero, window) {
                    return Err(progress("repeated environment planning decision", st));
                }
                self.others = self.others.wrapping_add(1);
                let plan = self.thumb.choose_planning(self.game, st, hero);
                self.apply_plan(st, hero, plan)?;
                continue;
            }
            // Nobody owes anything: pushes the stack (`session.advance()` without an answer).
            self.s.guard.transition(st)?;
            let before = self.s.guard.fingerprint(st);
            process_stack(self.game, st);
            if st.phase != Phase::GameOver && st.request.is_none() {
                let after = self.s.guard.fingerprint(st);
                if before == after {
                    return Err(progress("unchanged ACTION_COMPLETE", st));
                }
            }
        }
    }

    /// Applies `hero`'s planning (the rule of thumb's or ours) and, if it closed the phase, runs the
    /// stack: what the conductor does in `apply`.
    fn apply_plan(&mut self, st: &mut State, hero: u8, plan: Plan) -> Result<(), SearchError> {
        match plan {
            Plan::Commit(card) => commit_card(self.game, st, hero, card),
            Plan::Finish => finish_planning(self.game, st, hero),
            Plan::Pass => pass_turn(self.game, st, hero),
        }
        .map_err(SearchError::Engine)?;
        if st.phase != Phase::Planning {
            process_stack(self.game, st);
        }
        Ok(())
    }

    /// `_Simulator.apply_ours`: applies the decision's move `key` (`None`: the forced decision, the
    /// empty-hand pass) and walks to the next.
    fn apply_ours(
        &mut self,
        st: &mut State,
        decision: Decision,
        key: Option<Key>,
    ) -> Result<Decision, SearchError> {
        match decision {
            Decision::Card { hero, .. } => {
                let hand = &st.heroes[hero as usize].hand;
                let card = match key {
                    Some(Key::Card(c)) if hand.contains(&c) => Some(c),
                    _ => None,
                };
                let plan = if card.is_none() && planning_open_for_second_card(self.game, st, hero) {
                    Plan::Finish
                } else {
                    match card {
                        Some(c) if !hand.is_empty() => Plan::Commit(c),
                        _ => Plan::Pass,
                    }
                };
                self.apply_plan(st, hero, plan)?;
                self.advance(st, None)
            }
            Decision::Input => {
                let req = st
                    .request
                    .as_ref()
                    .ok_or(SearchError::Internal("an input decision without a request"))?;
                let sel = match key {
                    Some(k) => k
                        .selection()
                        .ok_or(SearchError::Internal("a planning key at a request"))?,
                    None if req.can_skip => Sel::Choice(Choice::Skip),
                    None => return Err(SearchError::Internal("a forced request that cannot skip")),
                };
                self.advance(st, Some(sel))
            }
            Decision::Over => Err(SearchError::Internal("a move after the game is over")),
        }
    }

    /// `legal_keys(decision)`.
    fn legal_of(&self, st: &State, decision: Decision, out: &mut Vec<Key>) {
        legal_keys(st, decision, out);
    }

    /// `_decision_owner_id`: the decision's owner. In a team request, whoever was already the owner, if they are on the
    /// team, otherwise the root's owner.
    fn track_owner(&mut self, st: &State, decision: Decision) {
        match decision {
            Decision::Card { hero, .. } => self.cur_owner = hero,
            Decision::Input => {
                if let Some(req) = st.request.as_ref() {
                    match req.player {
                        Player::Hero(h) => self.cur_owner = h,
                        Player::Team(t) => {
                            if team_of(self.game, self.cur_owner) != Some(t)
                                && team_of(self.game, self.owner) == Some(t)
                            {
                                self.cur_owner = self.owner;
                            }
                        }
                        Player::Simultaneous => {}
                    }
                }
            }
            Decision::Over => {}
        }
    }

    /// `terminal_reward`: 1 if the searching team won, 0 if it lost; fails closed with no winner.
    fn terminal_reward(&self, st: &State) -> Result<f64, SearchError> {
        terminal_reward(self.game, st, self.team)
    }

    // --- the continuation ----------------------------------------------------------------------

    /// `AgentContinuationPolicy.choose`: the rule of thumb's move in a decision of ours; it has to be
    /// one of the legal ones.
    fn continuation(
        &mut self,
        st: &State,
        decision: Decision,
        legal: &[Key],
    ) -> Result<Key, SearchError> {
        continuation_key(self.thumb, self.game, st, decision, legal)
    }

    /// `_rollout` (`BOUNDED_CONTINUATION`): the rule of thumb plays for us until `cutoff_rounds`
    /// rounds go by; then the leaf gives the score. Returns the reward in [0, 1].
    fn rollout(&mut self, st: &mut State, decision: Decision) -> Result<f64, SearchError> {
        self.s.guard.begin_rollout();
        let mut legal = std::mem::take(&mut self.s.legal_roll);
        let out = self.rollout_with(st, decision, &mut legal);
        self.s.legal_roll = legal;
        out
    }

    fn rollout_with(
        &mut self,
        st: &mut State,
        mut decision: Decision,
        legal: &mut Vec<Key>,
    ) -> Result<f64, SearchError> {
        let start_round = st.round;
        while decision != Decision::Over
            && st.round.saturating_sub(start_round) < self.cfg.cutoff_rounds
        {
            self.track_owner(st, decision);
            self.legal_of(st, decision, legal);
            if legal.is_empty() {
                let fp = self.s.guard.fingerprint(st);
                self.s.guard.forced(fp, true, st)?;
                decision = self.apply_ours(st, decision, None)?;
                continue;
            }
            let key = self.continuation(st, decision, legal)?;
            decision = self.apply_ours(st, decision, Some(key))?;
        }
        // The forced pass of the empty hand is an engine transition, not a decision: it passes through it even with
        // the continuation ended, so that the leaf never evaluates a position before it.
        while decision != Decision::Over {
            self.track_owner(st, decision);
            self.legal_of(st, decision, legal);
            if !legal.is_empty() {
                break;
            }
            let fp = self.s.guard.fingerprint(st);
            self.s.guard.forced(fp, true, st)?;
            decision = self.apply_ours(st, decision, None)?;
        }
        if decision == Decision::Over {
            return self.terminal_reward(st);
        }
        let at = LeafAt {
            game: self.game,
            st,
            perspective: self.team,
            root_viewer: self.owner,
            owner: self.cur_owner,
            decision,
            styles: self.thumb.imagined_styles(),
        };
        let value = self.leaf.value(&at)?;
        if !(value.is_finite() && (-1.0..=1.0).contains(&value)) {
            return Err(SearchError::LeafRange(value));
        }
        self.s.leaves.push(value);
        // `_value_to_reward`.
        Ok(0.5 * (value + 1.0))
    }

    // --- o prior -----------------------------------------------------------------------------

    /// `HeuristicPrior.score`: the rule of thumb's static score for each move in `legal`
    /// (0 where the move has no score: the "I'm done", the `can_skip` "SKIP"). `out` is cleared first.
    ///
    /// `root`: the score is that of the root's prior, which may have its own rule of thumb (`root_prior`).
    fn scores_for(
        &mut self,
        st: &State,
        decision: Decision,
        legal: &[Key],
        out: &mut Vec<f64>,
        root: bool,
    ) {
        out.clear();
        let thumb: &mut Thumb = match self.root_thumb.as_deref_mut() {
            Some(t) if root => t,
            _ => &mut *self.thumb,
        };
        match decision {
            Decision::Card { hero, .. } => {
                thumb.score_hand(self.game, st, hero, &mut self.s.option_scores);
                let hand = &st.heroes[hero as usize].hand;
                for key in legal {
                    let score = match key {
                        Key::Card(c) => hand
                            .iter()
                            .position(|h| h == c)
                            .map_or(0.0, |i| self.s.option_scores[i]),
                        _ => 0.0,
                    };
                    out.push(score);
                }
            }
            Decision::Input => {
                let Some(req) = st.request.as_ref() else {
                    out.resize(legal.len(), 0.0);
                    return;
                };
                thumb.score_options(self.game, st, req, &mut self.s.option_scores);
                for key in legal {
                    // The first option with the key (`key not in scores`).
                    let score = req
                        .options
                        .iter()
                        .position(|&o| Key::of(o) == *key)
                        .map_or(0.0, |i| self.s.option_scores[i]);
                    out.push(score);
                }
            }
            Decision::Over => out.resize(legal.len(), 0.0),
        }
    }

    /// `net_prior`: the root's prior becomes `(1 - w) * rule of thumb + w * network` (`prior::mix`). The
    /// rule's own prior is kept for `Search::thumb_priors`, and the widening's order follows the mix, as
    /// it follows the rule's scores without the option. `st` is the root's position.
    fn mix_net_prior(
        &mut self,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
    ) -> Result<(), SearchError> {
        let mut net = std::mem::take(&mut self.s.net_probs);
        let had = self.leaf.policy(self.game, st, root, legal, &mut net);
        let result = match had {
            Ok(true) => {
                self.s.thumb_priors.clone_from(&self.s.priors);
                prior::mix(&mut self.s.priors, &net, self.cfg.net_prior);
                self.s.root_weights.clone_from(&self.s.priors);
                self.s.mixed = true;
                Ok(())
            }
            Ok(false) => Err(SearchError::Config(
                "net_prior needs a leaf with a policy head",
            )),
            Err(e) => Err(e),
        };
        self.s.net_probs = net;
        result
    }

    /// `sorted(legal, key=weights, reverse=True)`: the indices of `legal` from the largest to the smallest weight,
    /// ties in the order of `legal` (the sort is stable).
    fn order_by(weights: &[f64], order: &mut Vec<u32>) {
        order.clear();
        order.extend(0..weights.len() as u32);
        order.sort_by(|&a, &b| weights[b as usize].total_cmp(&weights[a as usize]));
    }

    // --- the line below a root option ---------------------------------------------------------------

    /// What `follows` needs from before the root's move: the root's seat, if the lock may read lines
    /// below its options (`Lines::NextStep`), and the count of answers for others. A root that is a
    /// planning, or a request for a team, never has a line: what follows it is not the same action.
    fn before_step(&self, st: &State, decision: Decision) -> Option<(Seat, u32)> {
        if self.cfg.best_line != Lines::NextStep {
            return None;
        }
        seat_of(st, decision).map(|seat| (seat, self.others))
    }

    /// Notes on the root's child `child` whether the decision `reached` after the move is the next step
    /// of the same action: the same hero's request, in the same round and turn, and the simulator
    /// answered for no one in between (no enemy reaction, no other hero's turn). A fast travel's
    /// destination is; the planning of the next turn, or a teammate's request, is not. One simulation
    /// that is not marks the node for good: the line is read only if it holds in every world.
    fn follows(
        &mut self,
        child: NodeId,
        before: Option<(Seat, u32)>,
        st: &State,
        reached: Decision,
    ) {
        let Some((seat, others)) = before else {
            if self.cfg.best_line == Lines::NextStep {
                self.tree.mark_detour(child);
            }
            return;
        };
        if self.others != others || seat_of(st, reached) != Some(seat) {
            self.tree.mark_detour(child);
        }
    }

    // --- a simulation -----------------------------------------------------------------------

    fn matches_root(&self, st: &State, decision: Decision, kind: RootKind) -> bool {
        match (kind, decision) {
            (RootKind::Card { hero }, Decision::Card { hero: h, .. }) => hero == h,
            (RootKind::Input { kind, player }, Decision::Input) => st
                .request
                .as_ref()
                .is_some_and(|r| r.kind == kind && r.player == player),
            _ => false,
        }
    }

    /// `_simulate`: one ISMCTS iteration on a drawn copy of the state.
    fn simulate(
        &mut self,
        st: &State,
        kind: RootKind,
        root_legal: &[Key],
        root_has_prior: bool,
    ) -> Result<SimOut, SearchError> {
        let mut legal = std::mem::take(&mut self.s.legal);
        let out = self.simulate_with(st, kind, root_legal, root_has_prior, &mut legal);
        self.s.legal = legal;
        out
    }

    fn simulate_with(
        &mut self,
        st: &State,
        kind: RootKind,
        root_legal: &[Key],
        root_has_prior: bool,
        legal: &mut Vec<Key>,
    ) -> Result<SimOut, SearchError> {
        // With the enemies imagined, each simulation draws the style of every enemy hero; off, this is
        // one branch.
        self.thumb
            .imagine_enemies(self.game, self.team, &mut self.rng);
        let mut world = determinize(self.game, st, self.owner, &mut self.rng)?;
        world.in_simulation = true;
        self.s.guard.begin_sim();
        let mut decision = self.advance(&mut world, None)?;
        if !self.matches_root(&world, decision, kind) {
            return Err(SearchError::RootMismatch(
                "the simulation surfaced another decision than the root target",
            ));
        }
        self.cur_owner = self.owner;
        self.s.leaves.clear();
        self.s.path.clear();
        self.s.path.push(ROOT);
        let mut node: NodeId = ROOT;
        let mut value: Option<f64> = None;
        let mut child_of_root: Option<usize> = None;

        while decision != Decision::Over {
            let is_root = node == ROOT;
            self.track_owner(&world, decision);
            if is_root {
                legal.clear();
                legal.extend_from_slice(root_legal);
            } else {
                self.legal_of(&world, decision, legal);
            }
            if legal.is_empty() {
                // Forced decision (the empty hand): no branch, it only advances.
                let fp = self.s.guard.fingerprint(&world);
                self.s.guard.forced(fp, false, &world)?;
                decision = self.apply_ours(&mut world, decision, None)?;
                continue;
            }

            let (widen_c, widen_alpha) = if is_root {
                (
                    self.cfg.root_widening_c.unwrap_or(self.cfg.widening_c),
                    self.cfg
                        .root_widening_alpha
                        .unwrap_or(self.cfg.widening_alpha),
                )
            } else {
                (self.cfg.widening_c, self.cfg.widening_alpha)
            };

            if self.tree.should_expand(node, legal, widen_c, widen_alpha) {
                // The opening shows first the move that the prior scores highest.
                let ordered = if self.cfg.use_prior {
                    if is_root {
                        Self::order_by(&self.s.root_weights, &mut self.s.order);
                    } else {
                        let mut weights = std::mem::take(&mut self.s.weights);
                        self.scores_for(&world, decision, legal, &mut weights, false);
                        Self::order_by(&weights, &mut self.s.order);
                        self.s.weights = weights;
                    }
                    true
                } else {
                    false
                };
                let order = ordered.then_some(self.s.order.as_slice());
                let (at, child) = self.tree.expand(node, legal, &mut self.rng, order)?;
                self.s.path.push(child);
                if is_root {
                    child_of_root = Some(at);
                }
                // `_evaluate_selected_edge`: the move and the continuation.
                let before = if is_root {
                    self.before_step(&world, decision)
                } else {
                    None
                };
                let reached = self.apply_ours(&mut world, decision, Some(legal[at]))?;
                if is_root {
                    self.follows(child, before, &world, reached);
                }
                value = Some(self.rollout(&mut world, reached)?);
                break;
            }

            // `node.select`: the root uses the prior (PUCT); outside it, UCB1 (or PUCT, with
            // positive `puct_c`, over the softmax of the node's scores).
            let (puct_c, use_priors) = if is_root {
                (
                    self.cfg.root_puct_c.unwrap_or(self.cfg.puct_c),
                    root_has_prior,
                )
            } else {
                (self.cfg.puct_c, self.cfg.use_prior && self.cfg.puct_c > 0.0)
            };
            let mut node_priors = std::mem::take(&mut self.s.node_priors);
            let priors: Option<&[f64]> = if use_priors {
                if is_root {
                    Some(&self.s.priors)
                } else {
                    let mut weights = std::mem::take(&mut self.s.weights);
                    self.scores_for(&world, decision, legal, &mut weights, false);
                    let ok = lock::softmax(&weights, &mut node_priors);
                    self.s.weights = weights;
                    ok.then_some(node_priors.as_slice())
                }
            } else {
                None
            };
            let rule = Rule {
                uct_c: self.cfg.uct_c,
                puct_c,
                priors,
            };
            let picked = self
                .tree
                .select(node, legal, rule, &mut self.rng, &mut self.s.top);
            self.s.node_priors = node_priors;
            let at = picked?;
            let child = self
                .tree
                .child(node, legal[at])
                .ok_or(SearchError::Internal(
                    "a selected child that does not exist",
                ))?;
            self.s.path.push(child);
            if is_root {
                child_of_root = Some(at);
            }
            let before = if is_root {
                self.before_step(&world, decision)
            } else {
                None
            };
            node = child;
            decision = self.apply_ours(&mut world, decision, Some(legal[at]))?;
            if is_root {
                self.follows(child, before, &world, decision);
            }
        }

        let value = match value {
            Some(v) => v,
            None => self.terminal_reward(&world)?,
        };
        for &n in &self.s.path {
            self.tree.update(n, value);
        }
        Ok(SimOut {
            child: child_of_root,
            value,
            depth: self.s.path.len() - 1,
        })
    }

    // --- the search -----------------------------------------------------------------------------

    /// `search` and `ISMCTSStrategy.select`: validates the root, scores the prior, runs the simulations and
    /// applies the lock.
    pub(crate) fn search<W: Watch>(
        &mut self,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
        watch: &mut W,
        has_priors: &mut bool,
    ) -> Result<Outcome, SearchError> {
        if legal.is_empty() {
            return Err(SearchError::NoLegal);
        }
        self.tree.reset(self.cfg.iterations as usize + 1);
        self.s.root_stats.clear();
        self.s.root_stats.resize(legal.len(), None);

        // The root is validated on a single copy: the simulator has to reach the stated decision, and the caller's
        // moves have to be the engine's (the same set, in any order).
        let mut validation = st.clone();
        self.s.guard.begin_sim();
        let surfaced = self.advance(&mut validation, None)?;
        if !self.matches_root(&validation, surfaced, root.kind) {
            return Err(SearchError::RootMismatch(
                "the simulator surfaced another decision than the root target",
            ));
        }
        let mut canonical = std::mem::take(&mut self.s.legal);
        self.legal_of(&validation, surfaced, &mut canonical);
        let same = canonical.len() == legal.len()
            && canonical.iter().all(|k| {
                canonical.iter().filter(|c| *c == k).count()
                    == legal.iter().filter(|c| *c == k).count()
            });
        self.s.legal = canonical;
        if !same {
            return Err(SearchError::RootMismatch(
                "the caller's legal moves disagree with the engine's",
            ));
        }
        if legal.len() == 1 {
            return Ok(Outcome {
                best: 0,
                selected: 0,
                skipped: Some(Skipped::Singleton),
                simulations: 0,
            });
        }

        // The root's prior, once, on the real position.
        if self.cfg.use_prior {
            let mut weights = std::mem::take(&mut self.s.root_weights);
            self.scores_for(&validation, surfaced, legal, &mut weights, true);
            let mut priors = std::mem::take(&mut self.s.priors);
            let ok = lock::softmax(&weights, &mut priors);
            self.s.root_weights = weights;
            self.s.priors = priors;
            *has_priors = ok;
            if ok && self.cfg.net_prior > 0.0 {
                self.mix_net_prior(&validation, root, legal)?;
            }
        }
        if self.cfg.skip_settled_roots && *has_priors {
            let favourites = lock::favourites(&self.s.priors);
            if favourites.len() == 1 {
                return Ok(Outcome {
                    best: favourites[0],
                    selected: favourites[0],
                    skipped: Some(Skipped::Settled),
                    simulations: 0,
                });
            }
        }

        let root_has_prior = *has_priors;
        let mut simulations = 0;
        for _ in 0..self.cfg.iterations {
            // Each simulation starts by checking the deadline (`search`'s loop `_check_deadline`).
            let sim = if self.control.active() {
                self.check_now().and_then(|()| {
                    self.simulate_watched(st, root.kind, legal, root_has_prior, watch)
                })
            } else {
                self.simulate_watched(st, root.kind, legal, root_has_prior, watch)
            };
            match sim {
                Ok(()) => simulations += 1,
                // The deadline passed in the middle of the search: what was already summed stays (the backpropagation only
                // happens after a whole simulation), unless nothing finished.
                Err(SearchError::Deadline) if self.tree.node(ROOT).visits > 0 => break,
                Err(e) => return Err(e),
            }
        }

        // `choose_root_action(root, legal, None, None)`: the most robust child.
        for (i, key) in legal.iter().enumerate() {
            self.s.root_stats[i] = self.tree.child(ROOT, *key).map(|c| {
                let n = self.tree.node(c);
                Stat {
                    visits: n.visits,
                    total: n.total,
                    total_sq: n.total_sq,
                }
            });
        }
        self.s.root_lines.clear();
        if self.cfg.best_line != Lines::Off {
            for key in legal {
                let line = self
                    .tree
                    .child(ROOT, *key)
                    .filter(|&c| !self.tree.node(c).detour)
                    .and_then(|c| {
                        lock::line(self.tree.children(c).map(|(_, g)| {
                            let n = self.tree.node(g);
                            Stat {
                                visits: n.visits,
                                total: n.total,
                                total_sq: n.total_sq,
                            }
                        }))
                    });
                self.s.root_lines.push(line);
            }
        }
        let best = lock::robust(&self.s.root_stats).unwrap_or(0);
        let mut selected = best;
        if let Some(z) = self.cfg.evidence_z
            && legal.len() > 1
            && self.tree.node(ROOT).visits > 0
            && root_has_prior
        {
            let defense = matches!(
                root.kind,
                RootKind::Input {
                    kind: ReqKind::SelectCardOrPass,
                    ..
                }
            );
            selected = lock::choose(
                &self.s.root_stats,
                &self.s.root_lines,
                &self.s.priors,
                z,
                defense,
                legal.iter().position(|k| k.is_pass()),
            );
        }
        Ok(Outcome {
            best,
            selected,
            skipped: None,
            simulations,
        })
    }

    /// A simulation and the notice to whoever observes it.
    fn simulate_watched<W: Watch>(
        &mut self,
        st: &State,
        kind: RootKind,
        legal: &[Key],
        root_has_prior: bool,
        watch: &mut W,
    ) -> Result<(), SearchError> {
        {
            let words = self.rng.words_drawn();
            let agent = self.thumb.words_drawn(self.owner);
            let sim = self.simulate(st, kind, legal, root_has_prior)?;
            watch.simulated(&SimTrace {
                words: (words, self.rng.words_drawn()),
                agent_words: (agent, self.thumb.words_drawn(self.owner)),
                child: sim.child,
                value: sim.value,
                depth: sim.depth,
                leaves: &self.s.leaves,
            });
        }
        Ok(())
    }
}
