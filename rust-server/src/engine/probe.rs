//! The rehearsal: does a choice do anything before stopping?
//!
//! Reference: `goa2/engine/probe.py` of the fork. Production has no rehearsal: it offers every option
//! and asks every question. The rehearsal here is the **bot-only offer filter** (`Game::offer_filter`,
//! per seat, off by default): for a seat with the filter on, a choice is tried on a copy of the game
//! until the next decision, and it is only not offered if the action aborts (mandatory choice with no
//! candidate) before any decision and any event. A seat without the filter never reaches this code.
//! A human seat with only `Game::human_offer_filter` runs the same rehearsals, but keeps every option and
//! gets the would-be-hidden ones marked (`marks`, `Request::disabled`).
//!
//! A choice that opens with an optional card choice (a cost: "you may discard a card; if you do, target
//! a unit in range") is tried both ways: it is not offered when skipping the cost does nothing and paying
//! it ends in an action with nothing to target (Brogan's Throwing Axe with no enemy in range).

use crate::domain::state::{Game, State};
use crate::domain::wire::Events;
use crate::engine::{Choice, Disabled, Frame, Player, ReqKind, Request, Sel, StepResult};

const STEP_BUDGET: usize = 500;

/// Does the offer filter apply to a question that `hero` is asked now? Whoever asks a question calls this
/// before spending anything on a rehearsal: with the filter off the answer is a bit test and a
/// comparison. Inside a rehearsal (`probe_depth > 0`) it is always yes: a rehearsal only starts for a seat
/// with the filter on, and what it runs through is the same action.
#[inline]
pub fn narrows(game: &Game, st: &State, hero: u8) -> bool {
    st.probe_depth > 0 || game.offer_filtered(hero) || game.human_offer_filtered(hero)
}

/// Does the bot-only part of the filter apply: an answer only a bot gives (NebKher's laugh is YES) and a
/// question narrowed to one option being `forced`? For a bot's seat and inside a rehearsal, as `narrows`;
/// never for a seat with only the marking (`Game::human_offer_filter`).
#[inline]
pub fn bot_only(game: &Game, st: &State, hero: u8) -> bool {
    st.probe_depth > 0 || game.offer_filtered(hero)
}

/// Is `hero` a seat that sees the options the filter would hide marked disabled instead (a real question,
/// `Game::human_offer_filter` and not `offer_filter`)? Then the question keeps production's whole list, and
/// whoever narrows it records what it would have removed in `Request::disabled`, from rehearsals run inside
/// `marking`. A bot's seat and every rehearsal (`probe_depth > 0`) hide the options, as they always did.
/// Only meaningful where `narrows` is true.
#[inline]
pub fn marks(game: &Game, st: &State, hero: u8) -> bool {
    st.probe_depth == 0 && !game.offer_filtered(hero) && game.human_offer_filtered(hero)
}

/// Runs `rehearse`, the rehearsals that decide the marks of a human seat, with `State::marking` on: a
/// rehearsal that read what cards a hand holds (`State::hidden_read`) and ends dead counts as alive, so a
/// mark never tells the seat anything about the cards it cannot see. The rehearsals run on copies, which
/// carry the flags: `st` itself only has `marking` on while `rehearse` runs.
pub fn marking<T>(st: &mut State, rehearse: impl FnOnce(&State) -> T) -> T {
    st.marking = true;
    let out = rehearse(st);
    st.marking = false;
    out
}

/// A step is about to read what cards a hand holds, not how many: inside `marking`, note it on the copy.
#[inline]
pub fn reads_hidden_hand(st: &mut State) {
    if st.marking {
        st.hidden_read = true;
    }
}

/// What a human seat's question keeps, given which of its options the filter would hide (`dead`, with the
/// reasons): `dead` itself, marked, unless that is every option, in which case nothing is marked (the
/// seat must answer something, so a question with nothing left to choose keeps production's list as
/// it is, as a bot's filter does).
pub fn marks_of(options: usize, dead: Vec<Disabled>) -> Vec<Disabled> {
    if dead.len() < options {
        dead
    } else {
        Vec::new()
    }
}

/// What a step resolved on its own, on a copy, left behind: the state after it (the context, the
/// open request, if it asked for one) and the result.
pub struct Resolved {
    pub state: State,
    pub result: StepResult,
}

impl Resolved {
    /// The options the step offered, if it asked for a decision (Python's `input_request.options`);
    /// empty if it did not ask.
    pub fn offered(&self) -> &[Sel] {
        match (&self.state.request, self.result.asked) {
            (Some(request), true) => &request.options,
            _ => &[],
        }
    }
}

/// Resolves `frame` on its own, on the spot, on a copy of `st`: without the stack, without the steps it
/// would push, without events, and without counting as a rehearsal (`probe_depth` stays as it is: the step sees the
/// game as the player would see it, not "inside a try"). It is Python's `step.resolve(state, ctx)`
/// on a copy of the step and the game; the context the step reads and writes is `st`'s `ctx`.
/// Whoever wants to follow the context after it takes it from `resolved.state.ctx`.
pub fn resolve_alone(game: &Game, st: &State, frame: &Frame) -> Resolved {
    let mut state = st.clone();
    state.events = Events::default();
    state.request = None;
    let mut base = frame.base.clone();
    let mut step = frame.step.clone();
    let result = step.resolve(&mut base, game, &mut state);
    Resolved { state, result }
}

/// `choice_does_something` (without `worth_asking` and without `floor`).
pub fn choice_does_something(game: &Game, st: &State, frame: &Frame, selection: Sel) -> bool {
    choice_does_something_from(game, st, frame, selection, None)
}

/// `choice_does_something` with `floor`: `Some(0)` also runs the steps already waiting on the
/// stack (a "choose one" whose modes come after it).
pub fn choice_does_something_from(
    game: &Game,
    st: &State,
    frame: &Frame,
    selection: Sel,
    floor: Option<usize>,
) -> bool {
    choice_does_something_asking(game, st, frame, selection, floor, None)
}

/// How a rehearsal ended.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum End {
    /// The action stopped for want of a candidate, before anything that counts.
    Aborted,
    /// A decision to make (that counts).
    Asked,
    /// Something happened (an event).
    Event,
    /// The steps ran out, or the budget did, with no decision and no event: nothing stopped it.
    Ran,
}

/// What the rehearsal watches for: `worth` decides whether the next decision counts; `events` is whether
/// an event ends the rehearsal as "it does something"; `cost` is whether an optional card choice is tried
/// both ways (off inside the second try).
#[derive(Copy, Clone)]
struct Watch {
    worth: Option<fn(&Request) -> bool>,
    events: bool,
    cost: bool,
}

/// `choice_does_something` with `worth_asking`: decides whether the next decision counts; one that it
/// rejects counts as nothing to choose (Gydion does not cast a spell just to hold or clear).
pub fn choice_does_something_asking(
    game: &Game,
    st: &State,
    frame: &Frame,
    selection: Sel,
    floor: Option<usize>,
    worth_asking: Option<fn(&Request) -> bool>,
) -> bool {
    let mut trial_state = st.clone();
    trial_state.probe_depth += 1;
    trial_state.in_net = false;
    // On the copy nobody collects events: it is enough to know whether any came out.
    trial_state.events = Events::default();
    let mut trial = frame.clone();
    trial.base.pending = Some(selection);
    let base = floor.unwrap_or(trial_state.stack.len());
    let watch = Watch {
        worth: worth_asking,
        events: true,
        cost: true,
    };
    rehearse(game, trial_state, trial, base, watch) != End::Aborted
}

/// Resolves `frame` (a question narrowed to its only option is answered on the spot, see
/// `crate::engine::resolve_frame`) and follows the steps it leaves until the first decision.
fn rehearse(game: &Game, mut state: State, mut frame: Frame, base: usize, watch: Watch) -> End {
    let mut result = crate::engine::resolve_frame(&mut frame, game, &mut state);
    let mut asking = None;
    if result.asked {
        asking = Some(frame);
    } else if result.unfinished && !result.abort {
        state.stack.push(frame);
    }
    for _ in 0..STEP_BUDGET {
        if result.abort {
            // Dead after reading another hand's cards (only inside `marking`): not told, so alive.
            return if state.hidden_read {
                End::Ran
            } else {
                End::Aborted
            };
        }
        if result.asked {
            let Some(frame) = asking.take() else {
                return End::Asked;
            };
            return decision(game, &state, frame, base, watch);
        }
        let new_steps = std::mem::take(&mut result.new_steps);
        state.stack.extend(new_steps.into_iter().rev());
        if state.stack.len() <= base {
            return End::Ran;
        }
        let mut current = state.stack.pop().unwrap();
        if current.should_skip(&state.ctx) {
            result = StepResult::done();
            continue;
        }
        state.events.seen = false;
        result = crate::engine::resolve_frame(&mut current, game, &mut state);
        if watch.events && state.events.seen {
            return End::Event;
        }
        if result.asked {
            asking = Some(current);
        } else if result.unfinished {
            state.stack.push(current);
        }
    }
    End::Ran
}

/// The rehearsal reached a decision. It counts, unless the decision is not worth asking or it is an
/// optional card choice whose both ways lead nowhere.
fn decision(game: &Game, state: &State, frame: Frame, base: usize, watch: Watch) -> End {
    let Some(request) = state.request.as_ref() else {
        return End::Asked;
    };
    if watch.worth.is_some_and(|worth| !worth(request)) {
        return End::Aborted;
    }
    if !(watch.cost && request.can_skip && request.kind == ReqKind::SelectCard) {
        return End::Asked;
    }
    let (Some(&first), Some(&last)) = (request.options.first(), request.options.last()) else {
        return End::Asked;
    };
    let answer = |selection: Sel, events: bool| {
        let mut state = state.clone();
        state.request = None;
        let mut frame = frame.clone();
        frame.base.pending = Some(selection);
        let watch = Watch {
            events,
            cost: false,
            ..watch
        };
        rehearse(game, state, frame, base, watch)
    };
    // Skipping the cost already does something: the choice is worth offering.
    if matches!(
        answer(Sel::Choice(Choice::Skip), true),
        End::Asked | End::Event
    ) {
        return End::Asked;
    }
    // Paying it: the cost itself is an event, so only what comes after counts. Two cards are tried
    // (the first and the last), because what follows may depend on which one was chosen.
    let paid = |selection| answer(selection, false) != End::Aborted;
    if paid(first) || (last != first && paid(last)) {
        End::Asked
    } else {
        End::Aborted
    }
}

// --- Skills: does the action change the game? ---------------------------------------------------

/// What the net-effect rehearsal may spend on one skill, so that the offer filter stays cheap and
/// bounded in memory. Whatever it cannot settle inside these limits counts as "does something": a
/// skill is only hidden when every answer path was followed to its end and none changed the game.
const NET_STEPS: usize = 500;
/// Answers tried over all the paths together.
const NET_ANSWERS: usize = 24;
/// Answers tried to one question. A question with more options than this is settled only by a
/// change: if none of the first ones changes anything, the skill is offered.
const NET_OPTIONS: usize = 8;
/// Questions in a row on one path. Each level keeps one copy of the state alive.
const NET_DEPTH: u8 = 4;

/// Does skill `selection` of `frame`'s action do anything for `hero`, as far as the game can tell? True
/// when some path of the hero's own answers changes the game (a unit moves at least one hex, coins,
/// levels, items, lives, markers, effects or cards change, a card is discarded or drawn, a unit or
/// token appears or leaves), or when another player has to answer, or when the rehearsal ran out of
/// budget. False when every path ends with the game as it was (Get Over Here on a unit that is already
/// adjacent, a coin skill whose condition is false). It never tells hidden cards apart: the hands of
/// the other heroes only count by their size, so the answer is something the hero could see anyway.
/// It replaces `choice_does_something` for the skills of a real question (`probe_depth` 0); inside a
/// rehearsal the cheap one stays. `frame` is the step being resolved, which is not on `st`'s stack.
pub fn skill_does_something(
    game: &Game,
    st: &State,
    frame: &Frame,
    selection: Sel,
    hero: u8,
) -> bool {
    answer_does_something(game, st.clone(), frame, selection, hero, st, st.stack.len())
}

/// `skill_does_something` for an answer in the middle of the skill (what a bot that is measured, not
/// filtered, has chosen): `state` is a copy to run on, whose stack is cut to the height `base` that the
/// whole action runs down to, and the game is measured against `from`, the state when the skill began,
/// so a skill that already changed something is not idle however the rest goes.
pub fn answer_does_something(
    game: &Game,
    mut state: State,
    frame: &Frame,
    selection: Sel,
    hero: u8,
    from: &State,
    base: usize,
) -> bool {
    state.probe_depth += 1;
    state.in_net = true;
    // On the copy nobody collects events: the game itself is what is compared.
    state.events = Events::default();
    let mut net = Net {
        game,
        hero,
        base,
        steps: NET_STEPS,
        answers: NET_ANSWERS,
    };
    net.answer(state, frame, selection, false, from, 0) != Verdict::Idle
}

/// How a path of answers ended.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Verdict {
    /// The game ended up as it was.
    Idle,
    /// Something changed, or someone else has to decide.
    Changed,
    /// Out of budget, or a question the rehearsal does not follow: it counts as a change.
    Unknown,
}

struct Net<'a> {
    game: &'a Game,
    hero: u8,
    /// The stack height the rehearsal runs the action down to.
    base: usize,
    steps: usize,
    answers: usize,
}

impl Net<'_> {
    /// Gives `frame` the answer `sel` and follows the steps it leaves, to the end of the action or
    /// to the next question. `from` is what a change is measured against: the state before the
    /// action, or, with `paid`, the state right after the answer (a cost: paying it is not a change).
    fn answer(
        &mut self,
        mut state: State,
        frame: &Frame,
        sel: Sel,
        paid: bool,
        from: &State,
        depth: u8,
    ) -> Verdict {
        if self.answers == 0 {
            return Verdict::Unknown;
        }
        self.answers -= 1;
        state.request = None;
        let mut frame = frame.clone();
        frame.base.pending = Some(sel);
        let mut result = crate::engine::resolve_frame(&mut frame, self.game, &mut state);
        let after_payment;
        let from = if paid {
            after_payment = state.clone();
            state.events.seen = false;
            &after_payment
        } else {
            from
        };
        if self.moved(from, &mut state) {
            return Verdict::Changed;
        }
        let mut asking = None;
        if result.asked {
            asking = Some(frame);
        } else if result.unfinished && !result.abort {
            state.stack.push(frame);
        }
        loop {
            if result.abort {
                // The action stopped for want of a candidate: what changed before it still counts.
                return self.compare(from, &state);
            }
            if result.asked {
                let Some(frame) = asking.take() else {
                    return Verdict::Unknown;
                };
                return self.asked(state, &frame, from, depth);
            }
            let new_steps = std::mem::take(&mut result.new_steps);
            state.stack.extend(new_steps.into_iter().rev());
            if state.stack.len() <= self.base {
                return self.compare(from, &state);
            }
            if self.steps == 0 {
                return Verdict::Unknown;
            }
            self.steps -= 1;
            let Some(mut current) = state.stack.pop() else {
                return Verdict::Unknown;
            };
            if current.should_skip(&state.ctx) {
                result = StepResult::done();
                continue;
            }
            result = crate::engine::resolve_frame(&mut current, self.game, &mut state);
            if self.moved(from, &mut state) {
                return Verdict::Changed;
            }
            if result.asked {
                asking = Some(current);
            } else if result.unfinished {
                state.stack.push(current);
            }
        }
    }

    /// The action asked `frame`'s question. Answers it every way it can, within budget, and stops at
    /// the first path that changed the game.
    fn asked(&mut self, state: State, frame: &Frame, from: &State, depth: u8) -> Verdict {
        let Some(request) = state.request.as_ref() else {
            return Verdict::Unknown;
        };
        // Someone else decides (a victim, a defender): not something to rehearse for them.
        if request.player != Player::Hero(self.hero) {
            return Verdict::Changed;
        }
        if depth >= NET_DEPTH {
            return Verdict::Unknown;
        }
        let mut answers: Vec<Sel> = request.options.iter().copied().take(NET_OPTIONS).collect();
        if request.can_skip {
            answers.push(Sel::Choice(Choice::Skip));
        }
        // An optional card choice is a cost ("you may discard a card; if you do..."): paying it is
        // not a change by itself, only what comes after.
        let cost = request.can_skip && request.kind == ReqKind::SelectCard;
        let beyond = request.options.len() > NET_OPTIONS;
        let Some((&last, rest)) = answers.split_last() else {
            return Verdict::Unknown;
        };
        let paid = |sel: Sel| cost && matches!(sel, Sel::Card(_));
        for &sel in rest {
            let found = self.answer(state.clone(), frame, sel, paid(sel), from, depth + 1);
            if found != Verdict::Idle {
                return found;
            }
        }
        match self.answer(state, frame, last, paid(last), from, depth + 1) {
            // Options that were not tried might have changed something.
            Verdict::Idle if beyond => Verdict::Unknown,
            found => found,
        }
    }

    /// An event came out since the last look and the game already differs from `from`: this path does
    /// something, and the rest of it need not run. (An event is a cheap sign to look at: a step that
    /// changes the game says so.)
    fn moved(&self, from: &State, state: &mut State) -> bool {
        if !state.events.seen {
            return false;
        }
        state.events.seen = false;
        changed(from, state, self.hero)
    }

    fn compare(&self, from: &State, to: &State) -> Verdict {
        if changed(from, to, self.hero) {
            Verdict::Changed
        } else if to.hidden_read {
            // Idle after reading another hand's cards (only inside `marking`): not told.
            Verdict::Unknown
        } else {
            Verdict::Idle
        }
    }
}

/// Did the game change between `from` and `to`, in anything the players see? Positions, lives, the
/// wave, markers, effects, and per hero the coins, level, items, discard, cards on the table and hand
/// (the contents for `hero`, who knows them; only the size for the others). The context, the stack
/// and the cards' bookkeeping do not count.
fn changed(from: &State, to: &State, hero: u8) -> bool {
    use std::sync::Arc;
    if from.lives != to.lives
        || from.tie_breaker != to.tie_breaker
        || from.markers != to.markers
        || from.winner != to.winner
        || from.individual_winner != to.individual_winner
        || from.next_entity_id != to.next_entity_id
        || from.active_effects.len() != to.active_effects.len()
        || from.card_guess.as_ref().map(|g| g.attempts.len())
            != to.card_guess.as_ref().map(|g| g.attempts.len())
    {
        return true;
    }
    if !Arc::ptr_eq(&from.pos, &to.pos) && from.pos[..] != to.pos[..] {
        return true;
    }
    if !Arc::ptr_eq(&from.waves, &to.waves) && from.waves[..] != to.waves[..] {
        return true;
    }
    if !Arc::ptr_eq(&from.battle_zones, &to.battle_zones)
        && from.battle_zones[..] != to.battle_zones[..]
    {
        return true;
    }
    let heroes = from.heroes.iter().zip(to.heroes.iter()).enumerate();
    for (h, (a, b)) in heroes {
        let same_hand = if h == hero as usize {
            a.hand == b.hand
        } else {
            a.hand.len() == b.hand.len()
        };
        if !same_hand
            || a.gold != b.gold
            || a.level != b.level
            || a.items != b.items
            || a.discard != b.discard
            || a.played != b.played
            || a.rune_slots != b.rune_slots
            || a.wish_cast_count != b.wish_cast_count
        {
            return true;
        }
    }
    from.cards.iter().zip(&to.cards).any(|(a, b)| {
        a.state != b.state
            || a.facedown != b.facedown
            || a.initiative_override != b.initiative_override
    })
}
