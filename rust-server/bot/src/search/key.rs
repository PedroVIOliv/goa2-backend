//! The action key: what the tree uses to recognize "the same move" in different simulations.
//!
//! Reference: `search/node.py` (`action_key`) and `ismcts/engine.py` (`legal_keys`,
//! `_input_raw_map`). In Python the key is the selection's raw value (the card id, the unit id,
//! a tile dictionary turned into a tuple, `"SKIP"`); here it is a small `Copy` type.

use goa2::domain::state::CardId;
use goa2::engine::{Choice, Request, Sel};

/// A tree move. In planning: a card from the hand or the two-card hero's "I'm done".
/// In a request: one of the options or the "SKIP" the request allows.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Key {
    /// A card: confirm in planning, or choose in the request (`SELECT_CARD`). In Python the two
    /// are the same card id; the tree recognizes them as the same move (a node reached by
    /// different paths may be planning in one simulation and a request in another).
    Card(CardId),
    /// Planning: the "I'm done" (Python's `None` key).
    Finish,
    /// Request: skip (Python's `"SKIP"`, which is also the `Choice::Skip` option, if the request lists it).
    Skip,
    /// Request: this option.
    Sel(Sel),
}

impl Key {
    /// The key of a request option. The `Skip` option and the `can_skip` "SKIP" are the same key
    /// (in Python the two are the string `"SKIP"`), and a card is the same key as in planning.
    pub fn of(option: Sel) -> Key {
        match option {
            Sel::Choice(Choice::Skip) => Key::Skip,
            Sel::Card(card) => Key::Card(card),
            other => Key::Sel(other),
        }
    }

    /// The selection the engine receives for this request key (`raw_map.get(key, key)`); `None`
    /// for planning's "I'm done".
    pub fn selection(self) -> Option<Sel> {
        match self {
            Key::Sel(sel) => Some(sel),
            Key::Skip => Some(Sel::Choice(Choice::Skip)),
            Key::Card(card) => Some(Sel::Card(card)),
            Key::Finish => None,
        }
    }

    /// It is the "PASS" (the key that the lock treats separately in a defense).
    pub fn is_pass(self) -> bool {
        self == Key::Sel(Sel::Choice(Choice::Pass))
    }
}

/// `_input_raw_map(request).keys()`: the request's keys in the options' order, without repeating, with the
/// "SKIP" at the end when the request allows skipping. `out` is cleared first.
pub fn request_keys(request: &Request, out: &mut Vec<Key>) {
    out.clear();
    for &option in &request.options {
        let key = Key::of(option);
        if !out.contains(&key) {
            out.push(key);
        }
    }
    if request.can_skip && !out.contains(&Key::Skip) {
        out.push(Key::Skip);
    }
}

/// `legal_keys` of a planning decision: the cards of the hand in the hand's order and, in the second card's
/// window, the "I'm done". Empty hand and no window: none (the pass is forced, no branch).
pub fn hand_keys(hand: &[CardId], window: bool, out: &mut Vec<Key>) {
    out.clear();
    out.extend(hand.iter().map(|&c| Key::Card(c)));
    if window {
        out.push(Key::Finish);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::engine::{Player, ReqKind};

    fn request(options: Vec<Sel>, can_skip: bool) -> Request {
        let mut r = Request::new(ReqKind::SelectNumber, Player::Hero(0), "x", options);
        r.can_skip = can_skip;
        r
    }

    #[test]
    fn skip_option_and_can_skip_are_one_key() {
        let mut keys = Vec::new();
        let r = request(vec![Sel::Int(1), Sel::Choice(Choice::Skip)], true);
        request_keys(&r, &mut keys);
        assert_eq!(keys, [Key::Sel(Sel::Int(1)), Key::Skip]);
    }

    #[test]
    fn repeated_options_collapse_like_the_python_dict() {
        let mut keys = Vec::new();
        let r = request(vec![Sel::Int(2), Sel::Int(1), Sel::Int(2)], false);
        request_keys(&r, &mut keys);
        assert_eq!(keys, [Key::Sel(Sel::Int(2)), Key::Sel(Sel::Int(1))]);
    }

    #[test]
    fn a_card_is_the_same_key_in_planning_and_in_a_request() {
        let mut keys = Vec::new();
        let r = request(vec![Sel::Card(7), Sel::Choice(Choice::Pass)], false);
        request_keys(&r, &mut keys);
        assert_eq!(keys, [Key::Card(7), Key::Sel(Sel::Choice(Choice::Pass))]);
        assert_eq!(Key::Card(7).selection(), Some(Sel::Card(7)));
    }

    #[test]
    fn hand_keys_end_with_finish_in_the_window() {
        let mut keys = Vec::new();
        hand_keys(&[3, 1], true, &mut keys);
        assert_eq!(keys, [Key::Card(3), Key::Card(1), Key::Finish]);
        hand_keys(&[], false, &mut keys);
        assert!(keys.is_empty());
    }
}
