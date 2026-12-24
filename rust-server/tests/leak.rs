//! Leak: in the random games, no message to a recipient contains, in text
//! of any kind, the id or name of a card hidden from them.
//!
//! It does not use Python: what is "hidden from X" comes from the game state, by a rule written here
//! again (it is not `visibility::card_visible_to`'s, which the test checks). A card of ANOTHER
//! hero is hidden from X, unless it is face up in a public place (played, discard,
//! the turn's card, the ultimate or an already cast spell). A face-down card is hidden from
//! everyone, except the owner, who sees it in their deck list (Python's view shows the whole
//! `deck` to the owner).
//!
//! At each decision it checks each hero's and the spectator's message (`view`, the request they can
//! see, `awaiting_input` and the events since the previous decision, already filtered): the values' texts
//! are joined and searched for each hidden card's id and name, and the keys compared in
//! full (`time_control` is not the card `control`). An id or name that only appears as part of the
//! text of another card (`melee` in "Defeat an enemy melee minion", `threaten` in
//! `threatening_slash`) does not count. The board, equal for everyone, is checked separately against ALL
//! the cards, only when it changes. Events are measured against the state at send time, as on the server:
//! a card that was face down when the event was born, and already revealed when sent, is public.
//!
//! `LEAK_GAMES=200` changes the number of games (the default is 12) and `HEROES=Arien,Brogan` limits the
//! heroes.

use goa2::data::{CardState, HeroDef};
use goa2::domain::board::Board;
use goa2::domain::state::{CardId, Game, GameType, Phase, State, create_game};
use goa2::domain::view::{self, Viewer};
use goa2::domain::visibility;
use goa2::domain::wire::{Events, event_json, request_json};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Player, Sel, process_stack, submit_input};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

/// xorshift64*: enough to pick options; no dependency.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// A random decision (the same as `tests/random_games.rs`).
fn decide(game: &Game, st: &mut State, rng: &mut Rng) {
    if st.phase == Phase::Planning {
        // Who still has to confirm the card, or who plays two (Emmitt) and can still play the second.
        let hero = (0..st.heroes.len() as u8)
            .find(|h| {
                !st.pending_inputs.iter().any(|(p, _)| p == h)
                    || planning_open_for_second_card(game, st, *h)
            })
            .expect("planning with no hero left to play");
        let hand = st.heroes[hero as usize].hand.clone();
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        if second && rng.below(3) == 0 {
            finish_planning(game, st, hero).unwrap();
        } else if hand.is_empty() {
            pass_turn(game, st, hero).unwrap();
        } else {
            commit_card(game, st, hero, hand[rng.below(hand.len())]).unwrap();
        }
        if st.phase == Phase::Planning {
            return;
        }
    } else {
        let req = st.request.as_ref().expect("no request");
        let n = req.options.len() + req.can_skip as usize;
        assert!(n > 0, "request with no option: {req:?}");
        let answer = match req.options.get(rng.below(n)) {
            Some(option) => *option,
            None => Sel::Choice(Choice::Skip),
        };
        submit_input(st, answer).unwrap();
    }
    process_stack(game, st);
}

/// The cards of heroes OTHER than `me` (`None`: the spectator) that cannot be seen. The rule, again:
/// a card of another hero only shows up face up in a public place.
fn hidden_from(game: &Game, st: &State, me: Option<u8>) -> Vec<CardId> {
    let mut hidden = Vec::new();
    // Bain's guess turns a card from the victim's hand face up, on purpose, for the whole table
    // (`GUESSED_CARD_REVEALED` and `card_guess` in the view): in Python it is a by-name exception, and
    // it stays public while the guess is on the table.
    let guessed: Vec<CardId> = st.card_guess.as_ref().map_or_else(Vec::new, |g| {
        g.attempts
            .iter()
            .filter(|a| a.correct.is_some())
            .map(|a| a.card)
            .collect()
    });
    for (o, hero) in game.heroes.iter().enumerate() {
        if me == Some(o as u8) {
            continue;
        }
        let hs = &st.heroes[o];
        let cards = hero
            .deck
            .clone()
            .chain(hero.ultimate)
            .chain(hero.spells.clone());
        for c in cards {
            let inst = &st.cards[c as usize];
            let public_place = hs.played.contains(&Some(c))
                || hs.discard.contains(&c)
                || hs.current == Some(c)
                || hs.extra == Some(c)
                || hero.ultimate == Some(c)
                || (hero.spells.contains(&c) && inst.state == CardState::OutsideSpellbook);
            // In hand, deck and spellbook never; face down, never.
            let in_hand = hs.hand.contains(&c);
            if guessed.contains(&c) {
                continue;
            }
            if in_hand || !public_place || inst.facedown {
                hidden.push(c);
            }
        }
    }
    hidden
}

/// All the text of `v`: the values, joined by NUL in `out`, and the keys, in `keys`.
fn texts<'a>(v: &'a Value, out: &mut String, keys: &mut HashSet<&'a str>) {
    match v {
        Value::String(s) => {
            out.push_str(s);
            out.push('\0');
        }
        Value::Array(a) => a.iter().for_each(|x| texts(x, out, keys)),
        Value::Object(m) => {
            for (k, x) in m {
                keys.insert(k);
                texts(x, out, keys);
            }
        }
        _ => {}
    }
}

/// A text that identifies a card (the id or the name). Some are part of others, of cards that
/// may appear (`threaten` in `threatening_slash`, the name `Shield` in `Shield Bash`): finding the
/// smaller inside the larger is not a leak, so each carries the list of larger texts that
/// contain it and its position inside each.
struct Needle {
    text: String,
    card: String,
    inside: Vec<(String, usize)>,
}

/// Public texts that carry a card's id as an ordinary word: "melee" in Gydion's requests
/// (Disintegrate) and Xargatha's (Control, Constrict and Final Embrace), and "control" in the effect type
/// `control_next_action` and in Hanu's `effect` `action_control`, and "Trample" in the label of Wuk's
/// straight-line movement ("Straight-line Trample"; production asks it of everybody who plays Angry
/// Stampede, while the card `Trample` may be in the hand). The text is public; it does not show the card
/// `melee`, `control` nor `Trample`.
const PUBLIC_TEXTS_WITH_CARD_WORDS: &[&str] = &[
    "Remove an adjacent token or enemy melee/ranged minion",
    "Select an enemy ranged or melee minion in radius (or skip to select after movement instead)",
    "Select an enemy ranged or melee minion in radius",
    "Select enemy melee minion to defeat (Constrict)",
    "Select enemy melee or ranged minion to defeat (Final Embrace)",
    "control_next_action",
    "action_control",
    "Straight-line Trample",
];

/// The two `Needle`s (id and name) of each card in the game, in `game.cards` order.
fn needle_table(game: &Game) -> Vec<[Needle; 2]> {
    // The texts of cards that may carry an id or name as a piece: ids, names and the printed
    // text (`melee` in "Defeat an enemy melee minion").
    let strings: Vec<&str> = game
        .cards
        .iter()
        .flat_map(|c| {
            let text = goa2::data::card_print(&c.id).and_then(|p| p.effect_text.as_deref());
            [Some(c.id.as_str()), Some(c.name.as_str()), text]
        })
        .flatten()
        .chain(PUBLIC_TEXTS_WITH_CARD_WORDS.iter().copied())
        .collect();
    let make = |text: &str, card: &str| Needle {
        text: text.to_string(),
        card: card.to_string(),
        inside: strings
            .iter()
            .filter(|k| k.len() > text.len())
            .flat_map(|k| k.match_indices(text).map(|(at, _)| (k.to_string(), at)))
            .collect(),
    };
    game.cards
        .iter()
        .map(|c| [make(&c.id, &c.id), make(&c.name, &c.id)])
        .collect()
}

/// The first of the `needles` that appears in the `text` values outside a larger text that contains it,
/// with the surrounding snippet, or in the `keys` in full.
fn find_leak(text: &str, keys: &HashSet<&str>, needles: &[&Needle]) -> Option<String> {
    for n in needles {
        // Key: only the whole text counts (`time_control` is not the card `control`).
        if keys.contains(n.text.as_str()) {
            return Some(format!("has the key {:?} (card {})", n.text, n.card));
        }
        for (at, _) in text.match_indices(n.text.as_str()) {
            let within = n.inside.iter().any(|(big, off)| {
                at >= *off && text.as_bytes()[at - off..].starts_with(big.as_bytes())
            });
            if within {
                continue;
            }
            let around: String = text[at.saturating_sub(60)..]
                .chars()
                .take(160)
                .collect::<String>()
                .replace('\0', " | ");
            return Some(format!(
                "contains {:?} (card {}): ...{around}...",
                n.text, n.card
            ));
        }
    }
    None
}

/// The `Needle`s of the cards `cards`.
///
/// A token's type (`smoke_bomb`) can also be a card's id (Min's Smoke Bomb) and
/// is on the board and in the token events: that text is the token, so the card's id stays out
/// of the search (its name, "Smoke Bomb", stays in it).
fn needles(table: &[[Needle; 2]], cards: impl IntoIterator<Item = CardId>) -> Vec<&Needle> {
    cards
        .into_iter()
        .flat_map(|c| table[c as usize].iter())
        .filter(|n| {
            !goa2::domain::state::TOKEN_SUPPLY
                .iter()
                .any(|(_, _, name)| *name == n.text)
        })
        .collect()
}

/// What the view's board has different from one decision to the next (see `tests/trace.rs`).
type BoardKey = (
    Vec<Option<goa2::domain::state::EntityId>>,
    Vec<goa2::domain::state::EntityId>,
);

/// The parts of the view with the board left out: it is equal for everyone and almost never changes, so it
/// is checked separately (`check_board`).
struct NoBoard;

impl view::Pieces for NoBoard {
    fn board(&mut self, _: &Game, _: &State) -> Value {
        Value::Null
    }

    fn hero(&mut self, game: &Game, st: &State, h: u8, own: bool) -> Value {
        view::hero_view(game, st, h, own)
    }
}

/// Checks the board against ALL the cards (it cannot have any card), only when it changed.
fn check_board(
    game: &Game,
    st: &State,
    table: &[[Needle; 2]],
    last: &mut Option<BoardKey>,
) -> Result<(), String> {
    let key = (st.occupant.to_vec(), st.board_order());
    if last.as_ref() == Some(&key) {
        return Ok(());
    }
    let board = view::board(game, st);
    let (mut text, mut keys) = (String::new(), HashSet::new());
    texts(&board, &mut text, &mut keys);
    let all = needles(table, 0..game.cards.len() as CardId);
    if let Some(why) = find_leak(&text, &keys, &all) {
        return Err(format!("the board {why}"));
    }
    *last = Some(key);
    Ok(())
}

/// Checks every recipient's messages in this state; `events` are the events since the previous
/// decision (the JSON from before the filter).
fn check(
    game: &Game,
    st: &State,
    events: &[Value],
    table: &[[Needle; 2]],
    last_board: &mut Option<BoardKey>,
) -> Result<(), String> {
    check_board(game, st, table, last_board)?;
    let request = st.request.as_ref().map(|r| request_json(game, st, r));
    let viewers = (0..game.heroes.len() as u8)
        .map(Viewer::Hero)
        .chain([Viewer::Spectator]);
    for viewer in viewers {
        let me = match viewer {
            Viewer::Hero(h) => Some(h),
            _ => None,
        };
        let mut msg = Map::new();
        msg.insert(
            "view".into(),
            view::build_with(game, st, viewer, &mut NoBoard),
        );
        if let Some(mine) = request
            .as_ref()
            .and_then(|r| visibility::request_for(game, st, r, viewer))
        {
            msg.insert("input_request".into(), mine);
        }
        msg.insert(
            "awaiting_input".into(),
            json!(visibility::awaiting(game, st)),
        );
        if !events.is_empty() {
            msg.insert(
                "events".into(),
                Value::Array(visibility::events_for(game, st, events, viewer)),
            );
        }
        let msg = Value::Object(msg);
        let (mut text, mut keys) = (String::new(), HashSet::new());
        texts(&msg, &mut text, &mut keys);
        let hidden_cards = hidden_from(game, st, me);
        // The spellbook spells the request to the recipient offers: whoever chooses the spell to
        // cast or to take away sees them, even if they belong to another hero (NebKher copying a card of
        // Gydion; `_revealed_spell_options`). Only in that request and only for whoever answers.
        let offered: Vec<CardId> = match (&st.request, viewer) {
            (Some(r), Viewer::Hero(h)) if r.player == Player::Hero(h) => r
                .options
                .iter()
                .filter_map(|o| match o {
                    Sel::Card(c) if game.heroes.iter().any(|g| g.spells.contains(c)) => Some(*c),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let hidden_cards: Vec<CardId> = hidden_cards
            .into_iter()
            .filter(|c| !offered.contains(c))
            .collect();
        // Two cards of different heroes can have the same name (Bain's "High Ground" and Brynn's)
        // or the text of an id and an `effect_id` (Gydion's spell `shield` and
        // `brogan_shield`): a hidden card's id or name does not count if the recipient sees another
        // card with that text as a name or `effect_id`.
        let visible_names: HashSet<&str> = (0..game.cards.len() as CardId)
            .filter(|c| !hidden_cards.contains(c))
            .flat_map(|c| {
                let card = &game.cards[c as usize];
                [card.name.as_str(), card.effect_id.as_str()]
            })
            .collect();
        let hidden: Vec<&Needle> = needles(table, hidden_cards.iter().copied())
            .into_iter()
            .filter(|n| !visible_names.contains(n.text.as_str()))
            .collect();
        if let Some(why) = find_leak(&text, &keys, &hidden) {
            return Err(format!("the message for {viewer:?} {why}"));
        }
    }
    Ok(())
}

/// Plays a random game checking every decision.
fn play(
    heroes: &[HeroDef],
    red: &[&str],
    blue: &[&str],
    seed: u64,
) -> Result<(u32, usize), String> {
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, heroes, red, blue, GameType::Quick, seed as u128)
        .map_err(|e| format!("creation: {e}"))?;
    st.events = Events::on();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut decisions, mut messages) = (0, 0);
    let mut failure = None;
    let mut last_board = None;
    let table = needle_table(&game);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        while st.phase != Phase::GameOver && failure.is_none() {
            assert!(decisions < 50_000, "game with no end");
            decide(&game, &mut st, &mut rng);
            decisions += 1;
            let events: Vec<Value> = st
                .take_events()
                .iter()
                .map(|e| event_json(&game, &st, e))
                .collect();
            if let Err(why) = check(&game, &st, &events, &table, &mut last_board) {
                failure = Some(format!("decision {decisions}: {why}"));
            }
            messages += game.heroes.len() + 1;
        }
    }));
    if let Some(why) = failure {
        return Err(why);
    }
    outcome
        .map(|()| (decisions, messages))
        .map_err(|_| format!("panic at decision {decisions}"))
}

#[test]
fn no_message_carries_a_card_hidden_from_its_recipient() {
    let all = goa2::data::heroes().unwrap();
    let pool: Vec<&str> = match std::env::var("HEROES") {
        Ok(names) => names.split(',').map(|n| &*Box::leak(n.into())).collect(),
        Err(_) => all
            .iter()
            .filter(|h| goa2::effects::hero_is_ready(h).unwrap())
            .map(|h| h.name.as_str())
            .collect(),
    };
    assert!(pool.len() >= 3, "too many missing heroes: {pool:?}");
    let games: usize = std::env::var("LEAK_GAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    // The tables: half 1 versus 1, half 2 versus 2 (so the ally does not see the hand either),
    // rotating through the heroes so all of them show up.
    let tables: Vec<(Vec<&str>, Vec<&str>)> = (0..games)
        .map(|i| {
            let pick = |k: usize| pool[(i * 3 + k * 7 + i / pool.len()) % pool.len()];
            let (a, b) = (pick(0), pick(1));
            let (c, d) = (pick(2), pick(3));
            let distinct = |xs: &[&str]| {
                xs.iter()
                    .all(|x| xs.iter().filter(|y| *y == x).count() == 1)
            };
            if i % 2 == 1 && distinct(&[a, b, c, d]) {
                (vec![a, c], vec![b, d])
            } else if distinct(&[a, b]) {
                (vec![a], vec![b])
            } else {
                (vec![a], vec![pool[(i + 1) % pool.len()]])
            }
        })
        .collect();
    std::panic::set_hook(Box::new(|_| {}));
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let next = Mutex::new(0usize);
    let done = Mutex::new((0u64, 0usize, Vec::<String>::new()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = {
                        let mut n = next.lock().unwrap();
                        *n += 1;
                        *n - 1
                    };
                    let Some((red, blue)) = tables.get(i) else {
                        break;
                    };
                    let result = play(&all, red, blue, i as u64 + 1);
                    let mut done = done.lock().unwrap();
                    match result {
                        Ok((decisions, messages)) => {
                            done.0 += decisions as u64;
                            done.1 += messages;
                        }
                        Err(why) => done
                            .2
                            .push(format!("{red:?} versus {blue:?}, seed {}: {why}", i + 1)),
                    }
                }
            });
        }
    });
    let _ = std::panic::take_hook();
    let (decisions, messages, failures) = done.into_inner().unwrap();
    println!("{games} games, {decisions} decisions, {messages} messages with no hidden card");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
