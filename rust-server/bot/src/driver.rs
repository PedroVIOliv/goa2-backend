//! The game loop and the conductor: who decides, applies the answer, goes to the end.
//!
//! Reference: `automata/harness/game_runner.py` (`continue_game`) and `automata/runtime/driver.py`
//! (`inspect_next_decision`, `apply_decision`). It is the production generation's path, without the live
//! game's session (no undo snapshot, clock or log) and without the ids that Python rewrites at
//! every move (`_stabilize_runtime_ids`): the Rust engine does not draw ids.
//!
//! The game is bots only: every hero has an agent. The conductor asks the `Agent` for the decision of the
//! next hero who owes one, checks that the engine would accept it (Python's
//! `IllegalBotDecisionError`), applies it and goes on. When nobody owes a decision and the phase is not
//! planning, it advances the stack (the `session.advance()` without an answer).

use crate::agent::{Agent, Answer, Ask, Move, Plan};
use goa2::domain::board::Team;
use goa2::domain::state::{Game, Phase, State};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{
    Choice, Player, ReqKind, Request, Sel, process_stack, process_stack_until, submit_input,
};
use goa2::error::InputError;
use std::fmt;

/// The caps of a game (`max_steps` and `max_rounds` of `run_game`).
#[derive(Copy, Clone, Debug)]
pub struct Limits {
    /// Loop turns (decisions plus advances without a decision). Python's default is 20,000.
    pub max_steps: u32,
    /// Rounds to play from the round the game is in; `None` plays to the end.
    pub max_rounds: Option<u16>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_steps: 20_000,
            max_rounds: None,
        }
    }
}

/// Who won (`RunResult.winner`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Winner {
    Team(Team),
    /// `individual_winner_id`: the hero (index in `Game::heroes`) who won alone.
    Hero(u8),
}

/// Why the game stopped (`RunResult.reason`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    GameOver,
    MaxRounds,
    MaxSteps,
}

/// `RunResult`: the end of the game. `winner` only exists with `GameOver`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub reason: Reason,
    pub winner: Option<Winner>,
    pub rounds: u16,
    pub turns: u8,
    pub steps: u32,
}

/// What the conductor returns instead of breaking.
#[derive(Clone, Debug, PartialEq)]
pub enum DriveError {
    /// The agent decided something the engine would refuse (Python's `IllegalBotDecisionError`).
    Illegal { hero: u8, why: &'static str },
    /// The engine refused the input.
    Engine(InputError),
    /// In planning nobody owes a decision, but the game does not move (Python's `RuntimeError`).
    Stuck,
}

impl fmt::Display for DriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DriveError::Illegal { hero, why } => {
                write!(f, "illegal decision by hero {hero}: {why}")
            }
            DriveError::Engine(e) => write!(f, "the engine refused the input: {e}"),
            DriveError::Stuck => f.write_str("planning without a bot decision"),
        }
    }
}

impl std::error::Error for DriveError {}

impl From<InputError> for DriveError {
    fn from(e: InputError) -> DriveError {
        DriveError::Engine(e)
    }
}

/// Whoever wants to see each decision before it is applied (`DecisionObserver.record_decision`): the
/// state is still the decision's. Off, the observer is `()` and vanishes at compile time.
///
/// Whoever also wants to see the trajectory from inside (B4's value-boundary tracker,
/// `StableBoundaryTracker`) turns on `WATCH`: then the conductor runs the stack with the stop before each
/// step, only to announce `step` (it never really stops), and announces `settled` after each advance and each
/// decision applied. With `WATCH` off (the default) the conductor is the usual one and pays nothing.
pub trait Observer {
    const WATCH: bool = false;

    fn decision(&mut self, _game: &Game, _st: &State, _mv: &Move) {}

    /// Before each step of the stack (Python's `stop_before_step`, which here does not stop).
    fn step(&mut self, _game: &Game, _st: &State) {}

    /// After each advance of the stack and each decision applied.
    fn settled(&mut self, _game: &Game, _st: &State) {}
}

impl Observer for () {}

/// Stores the decisions in order: the `meta.json` `moves`. Grows one entry per loop turn, and
/// the loop has a cap (`Limits::max_steps`).
#[derive(Default, Debug)]
pub struct MoveLog(pub Vec<Move>);

impl Observer for MoveLog {
    fn decision(&mut self, _game: &Game, _st: &State, mv: &Move) {
        self.0.push(*mv);
    }
}

/// The winner of a finished game (`GameSession._determine_winner`): the hero who won
/// alone, the team the engine marked, or the team that was left with lives.
pub fn winner_of(st: &State) -> Option<Winner> {
    if st.phase != Phase::GameOver {
        return None;
    }
    if let Some(hero) = st.individual_winner {
        return Some(Winner::Hero(hero));
    }
    if let Some(team) = st.winner {
        return Some(Winner::Team(team));
    }
    match st.lives {
        [0, _] => Some(Winner::Team(Team::Blue)),
        [_, 0] => Some(Winner::Team(Team::Red)),
        _ => None,
    }
}

/// The heroes who can answer the open request, in table order
/// (`_eligible_hero_ids_for_request`), in `out`. In the upgrade, only whoever still owes one.
fn eligible(game: &Game, st: &State, request: &Request, out: &mut Vec<u8>) {
    out.clear();
    match request.player {
        Player::Hero(h) => out.push(h),
        Player::Team(team) => out.extend(
            game.heroes
                .iter()
                .enumerate()
                .filter(|(_, g)| g.team == team)
                .map(|(i, _)| i as u8)
                // In an initiative tie only the tied heroes decide who acts first.
                .filter(|h| {
                    request.kind != ReqKind::ChooseActor
                        || request
                            .options
                            .iter()
                            .any(|o| matches!(o, Sel::Entity(e) if st.hero_of(*e) == Some(*h)))
                }),
        ),
        Player::Simultaneous => out.extend(
            st.pending_upgrades
                .iter()
                .filter(|(_, remaining)| *remaining > 0)
                .map(|(h, _)| *h),
        ),
    }
}

/// `_inspect_planning`: the first hero, in table order, who owes a card (or the second, or the
/// "I'm done"), with the agent's decision checked.
fn planning_decision<A: Agent + ?Sized>(
    game: &Game,
    st: &State,
    agent: &mut A,
) -> Result<Option<Move>, DriveError> {
    for hero in 0..st.heroes.len() as u8 {
        let hand = &st.heroes[hero as usize].hand;
        let illegal = |why| DriveError::Illegal { hero, why };
        if planning_open_for_second_card(game, st, hero) {
            let plan = agent.plan(game, st, hero);
            match plan {
                Plan::Pass => return Err(illegal("cannot pass during second-card planning")),
                Plan::Commit(card) if !hand.contains(&card) => {
                    return Err(illegal("card not in hand"));
                }
                _ => return Ok(Some(Move::Plan { hero, plan })),
            }
        }
        if st.pending_inputs.iter().any(|(h, _)| *h == hero) {
            continue;
        }
        let plan = agent.plan(game, st, hero);
        match plan {
            Plan::Finish => return Err(illegal("cannot finish before first card")),
            Plan::Pass if !hand.is_empty() => {
                return Err(illegal("cannot pass with cards in hand"));
            }
            Plan::Commit(card) if !hand.contains(&card) => {
                return Err(illegal("card not in hand"));
            }
            _ => return Ok(Some(Move::Plan { hero, plan })),
        }
    }
    Ok(None)
}

/// `_inspect_input_request`: who answers the open request and what they answer, checked.
/// `None` when nobody can answer or the agent abstains in the upgrade.
fn input_decision<A: Agent + ?Sized>(
    game: &Game,
    st: &State,
    agent: &mut A,
    request: &Request,
    owned: &mut Vec<u8>,
) -> Result<Option<Move>, DriveError> {
    eligible(game, st, request, owned);
    let Some(&owner) = owned.first() else {
        return Ok(None);
    };
    let ask = Ask {
        request,
        owned,
        owner,
    };
    let kind = request.kind;
    let illegal = |why| DriveError::Illegal { hero: owner, why };
    let answer = match agent.answer(game, st, &ask) {
        // The upgrade abstains with `None` (nothing to offer right now); the rest is an error.
        None if kind == ReqKind::UpgradePhase => return Ok(None),
        None => return Err(illegal("no answer")),
        Some(answer) => answer,
    };
    match answer {
        // `_validate_input_selection` exempts the upgrade (the engine checks the offer when applying).
        Answer::Upgrade { .. } if kind != ReqKind::UpgradePhase => {
            return Err(illegal("an upgrade answers only an upgrade request"));
        }
        Answer::Upgrade { .. } => {}
        Answer::Sel(sel) if !request.options.contains(&sel) => {
            return Err(illegal("answer not among the options"));
        }
        Answer::Skip if !request.can_skip => return Err(illegal("cannot skip this request")),
        Answer::Sel(_) | Answer::Skip => {}
    }
    Ok(Some(Move::Input {
        hero: owner,
        kind,
        answer,
    }))
}

/// `process_stack`, with the `step` notice before each step if the observer wants it.
fn advance<O: Observer>(game: &Game, st: &mut State, observer: &mut O) {
    if O::WATCH {
        process_stack_until(game, st, |st, _| {
            observer.step(game, st);
            false
        });
    } else {
        process_stack(game, st);
    }
}

/// `apply_decision`: hands the decision to the engine and advances the stack to the next request.
fn apply<O: Observer>(
    game: &Game,
    st: &mut State,
    mv: &Move,
    observer: &mut O,
) -> Result<(), DriveError> {
    match *mv {
        Move::Plan { hero, plan } => {
            match plan {
                Plan::Commit(card) => commit_card(game, st, hero, card)?,
                Plan::Finish => finish_planning(game, st, hero)?,
                Plan::Pass => pass_turn(game, st, hero)?,
            }
            // `_check_after_planning`: only runs the stack when the phase changed (the last one to decide).
            if st.phase != Phase::Planning {
                advance(game, st, observer);
            }
        }
        Move::Input { answer, .. } => {
            let sel = match answer {
                Answer::Sel(sel) => sel,
                Answer::Skip => Sel::Choice(Choice::Skip),
                Answer::Upgrade { card, .. } => Sel::Card(card),
            };
            submit_input(st, sel)?;
            advance(game, st, observer);
        }
    }
    Ok(())
}

/// `continue_game`: plays `st` in place to the end of the game or to one of the caps.
///
/// Each loop turn sees whether the game ended, whether the round cap arrived, asks `agent` for the
/// next decision, shows it to `observer`, applies it. With no decision outside planning, it only advances the
/// stack. The conductor does not allocate per turn (the list of heroes who answer is reused; what
/// allocates is the engine and whatever the agent and the observer want to keep).
pub fn play<A: Agent + ?Sized, O: Observer>(
    game: &Game,
    st: &mut State,
    agent: &mut A,
    limits: Limits,
    observer: &mut O,
) -> Result<Outcome, DriveError> {
    let round_limit = limits.max_rounds.map(|m| st.round.saturating_add(m));
    if agent.wants_numbers() {
        st.events.numbers = true;
    }
    let mut owned: Vec<u8> = Vec::with_capacity(game.heroes.len());
    let mut steps = 0u32;
    let finish = |st: &State, reason: Reason, steps: u32| Outcome {
        reason,
        winner: if reason == Reason::GameOver {
            winner_of(st)
        } else {
            None
        },
        rounds: st.round,
        turns: st.turn,
        steps,
    };
    while steps < limits.max_steps {
        steps += 1;
        if st.phase == Phase::GameOver {
            return Ok(finish(st, Reason::GameOver, steps));
        }
        if round_limit.is_some_and(|limit| st.round >= limit) {
            return Ok(finish(st, Reason::MaxRounds, steps));
        }
        // With an open request only it counts; with no request, only planning has something to decide.
        let decision = if let Some(request) = st.request.as_ref() {
            input_decision(game, st, agent, request, &mut owned)?
        } else if st.phase == Phase::Planning {
            planning_decision(game, st, agent)?
        } else {
            None
        };
        match decision {
            Some(mv) => {
                observer.decision(game, st, &mv);
                apply(game, st, &mv, observer)?;
                if O::WATCH {
                    observer.settled(game, st);
                }
            }
            None if st.phase == Phase::Planning => return Err(DriveError::Stuck),
            // Nobody owes anything: pushes the stack (`session.advance()` without an answer).
            None => {
                advance(game, st, observer);
                if O::WATCH {
                    observer.settled(game, st);
                }
            }
        }
        if st.phase == Phase::GameOver {
            return Ok(finish(st, Reason::GameOver, steps));
        }
    }
    Ok(finish(st, Reason::MaxSteps, steps))
}
