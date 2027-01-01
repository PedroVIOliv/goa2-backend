//! What an agent decides and what it receives to decide.
//!
//! Reference: `automata/agents/contracts.py` (`Agent`, `PlanningDecision`) and `automata/runtime/driver.py`
//! (`BotDecision`). Python's agent is one object per hero or per team, with the draw generator
//! inside; here one `Agent` answers for all the heroes of the game (the `hero` comes in the request), and
//! whoever wants one generator per hero keeps one per hero (`RandomBot`).

use goa2::domain::state::{CardId, Game, State};
use goa2::engine::{Request, Sel};

/// `PlanningDecision`: what the hero does in planning.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Confirm a card from the hand (the first, or the second of the two-card hero).
    Commit(CardId),
    /// The "I'm done" of the two-card hero (Emmitt) who plays only one.
    Finish,
    /// Pass the turn: only with an empty hand.
    Pass,
}

/// The answer to a request: the `selection` the client would send.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Answer {
    /// One of the request's options (its `selection_value`).
    Sel(Sel),
    /// "SKIP", where the request allows skipping.
    Skip,
    /// `UPGRADE_PHASE`: the card the hero takes into the hand (the other of the pair becomes an item). The request
    /// has no options in Python; the offers are the pairs from `end_phase::upgrade_options`.
    Upgrade { hero: u8, card: CardId },
}

/// A decision applied, in the order the game saw it: the generator's `meta.json` `moves`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Move {
    Plan {
        hero: u8,
        plan: Plan,
    },
    /// `hero` is who decided (Python's `decision.hero_id`): in a team request or in the upgrade, the
    /// first hero who can answer.
    Input {
        hero: u8,
        kind: goa2::engine::ReqKind,
        answer: Answer,
    },
}

/// What the conductor hands over with the request: whose decision it is and who else would answer for it.
#[derive(Copy, Clone, Debug)]
pub struct Ask<'a> {
    /// `State::request`, the open request.
    pub request: &'a Request,
    /// `owned_hero_ids`: the heroes who can answer (in a hero request, only that hero; in a team one,
    /// the team; in the upgrade, whoever still owes one), in table order.
    pub owned: &'a [u8],
    /// `decision_owner_hero_id`: the first of `owned`.
    pub owner: u8,
}

/// Whoever decides for the game's heroes (Python's `Agent`, with the hero -> agent map inside).
///
/// The conductor never looks inside the agent: it only asks. The state always comes by borrow, and whoever
/// needs to rehearse moves copies (`State: Clone`).
pub trait Agent {
    /// `choose_planning`: `hero`'s decision in planning (the conductor already knows they owe one).
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan;

    /// `choose_input`: the answer to the open request. `None` is "I don't know how to answer": in the upgrade
    /// the conductor tries again after advancing the stack; in the other requests it is an error.
    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer>;

    /// The agent scores options by the request's numbers (`Request::option_info` and `context`: the value
    /// of each action, the defense each card gives), which the engine only fills in with `State::numbers`
    /// on. The conductor turns it on at the start of the game for whoever asks. The default is not to ask: random
    /// training does not pay for them.
    fn wants_numbers(&self) -> bool {
        false
    }
}
