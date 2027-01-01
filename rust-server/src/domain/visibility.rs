//! What each recipient can see besides the view: the decision request, who is being waited for
//! and the events (`goa2/server/visibility.py`).
//!
//! `events_for` filters the event JSON like Python (`events_for_viewer`): it only touches
//! `metadata`, where it nulls every text that is the id of a card hidden from the recipient and, in
//! keys with "card" or "spell" in the path, the name of a hidden card; the leftover `None`s
//! leave the lists of those keys. `TOKEN_PLACED` of a face-down mine that the recipient did not place
//! announces only `token_type: "mine"`. `GUESSED_CARD_REVEALED` and `CARD_REVEALED` are public
//! reveals and pass whole.

use crate::data::CardState;
use crate::domain::state::{CardId, EntityKind, Game, State};
use crate::domain::view::Viewer;
use crate::engine::Player;
use serde_json::{Map, Value};
use std::cell::OnceCell;
use std::collections::HashSet;

/// `awaiting_input_hero_ids`: who the open request waits for. It is public: goes to everyone.
pub fn awaiting(game: &Game, st: &State) -> Vec<String> {
    let Some(request) = &st.request else {
        return Vec::new();
    };
    match request.player {
        Player::Hero(h) => vec![game.heroes[h as usize].id.clone()],
        Player::Team(t) => game
            .heroes
            .iter()
            .filter(|h| h.team == t)
            .map(|h| h.id.clone())
            .collect(),
        Player::Simultaneous => {
            let mut ids: Vec<String> = st
                .pending_upgrades
                .iter()
                .map(|(h, _)| game.heroes[*h as usize].id.clone())
                .collect();
            ids.sort();
            ids
        }
    }
}

/// `_can_answer_input`.
fn can_answer(game: &Game, player: Player, viewer: Viewer) -> bool {
    let Viewer::Hero(me) = viewer else {
        return false;
    };
    match player {
        Player::Simultaneous => true,
        Player::Hero(h) => h == me,
        Player::Team(t) => game.heroes[me as usize].team == t,
    }
}

/// `input_request_for_viewer`: the request (`request`, the whole `to_dict()` of
/// `Session::input_request`) only goes to whoever can answer. In the simultaneous request (upgrade) each one
/// receives only their own `players` entry, and whoever has no pending upgrade receives nothing.
pub fn request_for(game: &Game, st: &State, request: &Value, viewer: Viewer) -> Option<Value> {
    let player = st.request.as_ref()?.player;
    if !can_answer(game, player, viewer) {
        return None;
    }
    if player != Player::Simultaneous {
        return Some(request.clone());
    }
    let Viewer::Hero(me) = viewer else {
        return None;
    };
    let mut payload = request.clone();
    let Some(players) = payload.get_mut("players").and_then(Value::as_object_mut) else {
        return Some(payload);
    };
    let mine = players.remove(&game.heroes[me as usize].id)?;
    *players = Map::from_iter([(game.heroes[me as usize].id.clone(), mine)]);
    Some(payload)
}

/// `_card_visible_to`: `Some(true)` if the recipient (`me`, `None` for the spectator) sees the card,
/// `Some(false)` if it is a secret to them, `None` if the card is nowhere. The order
/// of the tests is that of `_card_location`: the hero's deck is the catalog and only counts last.
pub fn card_visible_to(game: &Game, st: &State, c: CardId, me: Option<u8>) -> Option<bool> {
    let owner = game.card_owner(c)?;
    let hs = &st.heroes[owner as usize];
    let hero = &game.heroes[owner as usize];
    let facedown = st.cards[c as usize].facedown;
    let own = me == Some(owner);
    if hs.hand.contains(&c) {
        return Some(own);
    }
    // The turn's card and the second card (Emmitt, Alternative Timelines) follow the same rule:
    // the owner sees them, the others only after they are turned face up.
    if hs.current == Some(c) || hs.extra == Some(c) {
        return Some(own || !facedown);
    }
    // Face down outside the hand is anonymous even to the owner.
    if hs.played.contains(&Some(c)) || hs.discard.contains(&c) {
        return Some(!facedown);
    }
    if hero.ultimate == Some(c) {
        return Some(own || !facedown);
    }
    if hero.spells.contains(&c) {
        return match st.cards[c as usize].state {
            CardState::Spellbook => Some(own),
            CardState::OutsideSpellbook => Some(!facedown),
            _ => None,
        };
    }
    hero.deck.contains(&c).then_some(own)
}

/// What the filter knows about the recipient: computes the list of hidden names only if someone asks.
struct Filter<'a> {
    game: &'a Game,
    st: &'a State,
    me: Option<u8>,
    hidden_names: OnceCell<HashSet<&'a str>>,
}

impl<'a> Filter<'a> {
    /// `_hidden_card_names`: the name of every card hidden from the recipient.
    fn hidden_names(&self) -> &HashSet<&'a str> {
        self.hidden_names.get_or_init(|| {
            (0..self.game.cards.len() as CardId)
                .filter(|&c| card_visible_to(self.game, self.st, c, self.me) == Some(false))
                .map(|c| self.game.cards[c as usize].name.as_str())
                .collect()
        })
    }

    /// `_sanitize_card_values`. `card_key`: some piece of the key's path has "card" or
    /// "spell" (in Python the test is on the whole path, and the two texts have no dot).
    fn sanitize(&self, value: &Value, card_key: bool) -> Value {
        match value {
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| {
                    let key = card_key || k.contains("card") || k.contains("spell");
                    (k.clone(), self.sanitize(v, key))
                })
                .collect::<Map<_, _>>()
                .into(),
            Value::Array(list) => {
                let items = list.iter().map(|v| self.sanitize(v, card_key));
                if card_key {
                    items.filter(|v| !v.is_null()).collect()
                } else {
                    items.collect()
                }
            }
            Value::String(text) => {
                let hidden = self.game.card_by_id(text).is_some_and(|c| {
                    card_visible_to(self.game, self.st, c, self.me) == Some(false)
                }) || (card_key && self.hidden_names().contains(text.as_str()));
                if hidden { Value::Null } else { value.clone() }
            }
            _ => value.clone(),
        }
    }

    /// `_token_identity_visible` for the token of id `id`: only the face-down mine hides who it is, and only from
    /// whoever did not place it. Text that is not a token's (or a token that is not a mine): visible.
    fn token_identity_visible(&self, id: &str) -> bool {
        let found = self.st.token_pool.iter().flatten().find(|&&e| {
            let ent = &self.st.entities[e as usize];
            matches!(ent.kind, EntityKind::Token(t) if t.is_mine())
                && self.game.entity_py_id(ent) == id
        });
        match found {
            Some(&e) => self.me.is_some() && self.st.entities[e as usize].owner == self.me,
            None => true,
        }
    }
}

/// `events_for_viewer`: the events without what the recipient cannot see. The administrator
/// viewer (`Viewer::All`) sees everything.
pub fn events_for(game: &Game, st: &State, events: &[Value], viewer: Viewer) -> Vec<Value> {
    let me = match viewer {
        Viewer::All => return events.to_vec(),
        Viewer::Hero(h) => Some(h),
        Viewer::Spectator => None,
    };
    let filter = Filter {
        game,
        st,
        me,
        hidden_names: OnceCell::new(),
    };
    events
        .iter()
        .map(|event| {
            let kind = event
                .get("event_type")
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(kind, "GUESSED_CARD_REVEALED" | "CARD_REVEALED") {
                return event.clone();
            }
            let mut event = event.clone();
            let metadata = filter.sanitize(event.get("metadata").unwrap_or(&Value::Null), false);
            let mut metadata = match metadata {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            if kind == "TOKEN_PLACED"
                && let Some(target) = event.get("target_id").and_then(Value::as_str)
                && !filter.token_identity_visible(target)
            {
                metadata.insert("token_type".into(), Value::String("mine".into()));
            }
            if let Some(slot) = event.as_object_mut() {
                slot.insert("metadata".into(), Value::Object(metadata));
            }
            event
        })
        .collect()
}
