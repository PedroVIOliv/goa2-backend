//! The blunder detectors: the clear mistakes of `docs/pesquisa/blunder-notebook.md`, counted.
//!
//! Playing the bot against the bot hides what a human punishes, so each mistake the notebook confirms
//! gets a counter that runs on any game (the league, a recorded game), and its count per game is
//! measured before and after a fix. Two are detected here:
//!
//! - **P**, an attack card (gold or red) committed with nothing to hit and then spent on a plain move,
//!   while the hand held a card that moved more hexes or had a skill that does something;
//! - **S**, a skill that resolved with no effect: the choice of the action `Skill` where no answer path
//!   changes the game (`probe::skill_does_something`, the same notion the offer filter uses).
//!
//! The detectors read the state the bot decides on and rehearse on copies of it; they never change a
//! game. `behaviour::Tracker` calls them as an observer.

use crate::text::as_played;
use goa2::data::{Action, Color, Stat};
use goa2::domain::state::{CardId, Game, State};
use goa2::effects::compute_card_stats;
use goa2::engine::probe::{answer_does_something, resolve_alone, skill_does_something};
use goa2::engine::steps::Step;
use goa2::engine::{Frame, Sel, rules};

/// Why a card in the hand beats the aimless attack card.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Better {
    /// It moves this many hexes, more than the attack card does.
    Moves(i32),
    /// It has a skill that does something here.
    Skill,
}

/// Is `card` an attack card (gold or red)? Its primary action is an attack.
pub fn is_attack_card(game: &Game, card: CardId) -> bool {
    let def = &game.cards[card as usize];
    def.primary_action == Some(Action::Attack)
        && matches!(def.color, Some(Color::Gold | Color::Red))
}

/// The actions the engine's turn menu would offer if `hero` played `card` here, for a seat with the
/// offer filter on (an attack needs a target, a skill has to do something), and the trial state they
/// were read from. `None` when the hero is off the board.
fn menu(game: &Game, st: &State, hero: u8, card: CardId) -> Option<(State, Vec<Action>)> {
    if !st.has_board_presence(game, hero) {
        return None;
    }
    let mut trial = st.clone();
    trial.heroes[hero as usize].current = Some(card);
    as_played(&mut trial, card);
    trial.current_actor = Some(st.hero_entity(hero));
    trial.request = None;
    let frame = Frame::from(Step::ResolveCard { hero });
    let offered = resolve_alone(game, &trial, &frame)
        .offered()
        .iter()
        .filter_map(|o| match o {
            Sel::Action(a) => Some(*a),
            _ => None,
        })
        .collect();
    Some((trial, offered))
}

/// How many hexes `card` moves `hero` (0 if it has no movement).
fn movement_value(game: &Game, st: &State, hero: u8, card: CardId) -> i32 {
    let me = st.hero_entity(hero);
    let def = &game.cards[card as usize];
    let mut best = 0;
    if def.primary_action == Some(Action::Movement) {
        best = compute_card_stats(game, st, me, card).primary_value;
    }
    for &(action, base) in &def.secondary_actions {
        if action == Action::Movement {
            let value = rules::computed_stat_card(
                game,
                st,
                me,
                Stat::Movement,
                i32::from(base),
                Some(card),
            );
            best = best.max(value);
        }
    }
    best
}

/// `card`, just committed by `hero`, is an attack card with nothing to hit at planning: `Some` with
/// the cards of the hand that would be better to play (empty if none), `None` if it is not an
/// attack card or it has a target. The hand is read as it is now: the cards the hero can still play.
pub fn aimless_attack(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
) -> Option<Vec<(CardId, Better)>> {
    if !is_attack_card(game, card) {
        return None;
    }
    let (_, offered) = menu(game, st, hero, card)?;
    if offered.contains(&Action::Attack) {
        return None;
    }
    let moves = movement_value(game, st, hero, card);
    let mut better = Vec::new();
    for &other in &st.heroes[hero as usize].hand {
        if other == card {
            continue;
        }
        let Some((trial, offered)) = menu(game, st, hero, other) else {
            continue;
        };
        let value = if offered.contains(&Action::Movement) {
            movement_value(game, st, hero, other)
        } else {
            0
        };
        if value > moves {
            better.push((other, Better::Moves(value)));
        } else if offered.contains(&Action::Skill) {
            // The menu already holds the skill only if it does something where the filter is on;
            // asked again, the answer does not depend on the filter.
            let frame = Frame::from(Step::ResolveCard { hero });
            if skill_does_something(game, &trial, &frame, Sel::Action(Action::Skill), hero) {
                better.push((other, Better::Skill));
            }
        }
    }
    Some(better)
}

/// The open request is the choice of an action and the choice about to be made is the skill: does it
/// do nothing? `st` is the state the decision is made on (the asking step is on top of the stack).
pub fn skill_idle(game: &Game, st: &State, hero: u8) -> bool {
    let mut trial = st.clone();
    trial.request = None;
    let Some(frame) = trial.stack.pop() else {
        return false;
    };
    let base = trial.stack.len();
    !answer_does_something(
        game,
        trial,
        &frame,
        Sel::Action(Action::Skill),
        hero,
        st,
        base,
    )
}

/// `hero`, in the middle of a skill that began in `from` with the stack `base` high, is about to answer
/// the open request with `sel`: does that answer leave the game as it was?
pub fn answer_idle(game: &Game, st: &State, hero: u8, sel: Sel, from: &State, base: usize) -> bool {
    let mut trial = st.clone();
    trial.request = None;
    let Some(frame) = trial.stack.pop() else {
        return false;
    };
    !answer_does_something(game, trial, &frame, sel, hero, from, base)
}
