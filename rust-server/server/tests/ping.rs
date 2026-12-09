//! `PING` on Emmitt's second card (zone `EXTRA`), like Python's `_normalize_ping_target`: in
//! planning, it exists after the second card was confirmed.

use goa2::data::{CardState, heroes};
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, Live, Out, Seat};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

fn drain(rx: &mut mpsc::Receiver<Out>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(item) = rx.try_recv() {
        if let Out::Text(text) = item {
            out.push(serde_json::from_slice(&text).expect("JSON do servidor"));
        }
    }
    out
}

fn send(live: &mut Live, conn: u64, msg: Value) {
    live.handle(Cmd::Text {
        conn,
        text: msg.to_string(),
    });
}

#[test]
fn the_second_card_of_emmitt_can_be_pinged_once_committed() {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) =
        create_game(board, &heroes, &["Emmitt"], &["Brogan"], GameType::Quick, 7).expect("game");
    st.heroes[0].level = 8; // Emmitt's ultimate plays two cards
    let emmitt = game.heroes[0].id.clone();
    let hand: Vec<String> = st.heroes[0]
        .hand
        .iter()
        .take(2)
        .map(|&c| game.cards[c as usize].id.clone())
        .collect();
    let mut live = Live::new(
        "p".into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions::default(),
    );
    let (tx0, mut rx0) = mpsc::channel(32);
    let (tx1, mut rx1) = mpsc::channel(32);
    live.handle(Cmd::Join {
        seat: Seat::Hero(0),
        conn: 1,
        tx: tx0,
    });
    live.handle(Cmd::Join {
        seat: Seat::Hero(1),
        conn: 2,
        tx: tx1,
    });
    let ping =
        json!({"type": "PING", "target": {"kind": "CARD", "hero_id": emmitt, "zone": "EXTRA"}});

    send(
        &mut live,
        1,
        json!({"type": "COMMIT_CARD", "card_id": hand[0]}),
    );
    drain(&mut rx0);
    drain(&mut rx1);
    send(&mut live, 1, ping.clone());
    let before = drain(&mut rx0);
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(before[0]["type"], "ERROR");

    send(
        &mut live,
        1,
        json!({"type": "COMMIT_CARD", "card_id": hand[1]}),
    );
    assert!(live.st.heroes[0].pending_second.is_some());
    drain(&mut rx0);
    drain(&mut rx1);
    // Another connection, to avoid falling in the minimum interval between two `PING`s from the same one.
    send(&mut live, 2, ping);
    let after = drain(&mut rx0);
    assert!(after.iter().any(|m| m["type"] == "PING"), "{after:?}");
}

/// A cast Gydion spell (zone `CAST`) is pointed at by the position among those outside the
/// book (`len(hero.cast_spells)` in Python).
#[test]
fn a_cast_spell_can_be_pinged_by_its_position() {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) =
        create_game(board, &heroes, &["Gydion"], &["Brogan"], GameType::Quick, 7).expect("game");
    // All start outside the book; only the first two stay there, the others go back into it.
    for c in game.heroes[0].spells.clone().skip(2) {
        st.cards[c as usize].set_state(CardState::Spellbook);
        st.cards[c as usize].facedown = true;
    }
    let gydion = game.heroes[0].id.clone();
    let mut live = Live::new(
        "p".into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions::default(),
    );
    let (tx0, mut rx0) = mpsc::channel(32);
    let (tx1, mut rx1) = mpsc::channel(32);
    live.handle(Cmd::Join {
        seat: Seat::Hero(0),
        conn: 1,
        tx: tx0,
    });
    live.handle(Cmd::Join {
        seat: Seat::Hero(1),
        conn: 2,
        tx: tx1,
    });
    drain(&mut rx0);
    drain(&mut rx1);
    let ping = |index: u64| {
        json!({"type": "PING", "target": {
            "kind": "CARD", "hero_id": gydion, "zone": "CAST", "index": index}})
    };

    send(&mut live, 1, ping(1));
    let inside = drain(&mut rx0);
    assert!(inside.iter().any(|m| m["type"] == "PING"), "{inside:?}");
    drain(&mut rx1); // the other player also received the PING
    send(&mut live, 2, ping(2));
    let outside = drain(&mut rx1);
    assert_eq!(outside.len(), 1, "{outside:?}");
    assert_eq!(outside[0]["type"], "ERROR");
}

/// Opens a new connection (each `PING` needs its own: the same connection can only send one within the
/// minimum interval, even if the first gave an error).
fn join(live: &mut Live, conn: u64, seat: Seat) -> mpsc::Receiver<Out> {
    let (tx, mut rx) = mpsc::channel(32);
    live.handle(Cmd::Join { seat, conn, tx });
    drain(&mut rx);
    rx
}

/// Razzle (the multi-piece hero) at the table: card and tile `PING` count for her as for
/// any hero (the card's place is the hero's, not a piece's), and the error is Python's.
#[test]
fn razzle_can_be_pinged_like_any_hero() {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, st) =
        create_game(board, &heroes, &["Razzle"], &["Brogan"], GameType::Quick, 7).expect("game");
    let razzle = game.heroes[0].id.clone();
    let card = game.cards[st.heroes[0].hand[0] as usize].id.clone();
    let mut live = Live::new(
        "p".into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions::default(),
    );
    let mut owner = join(&mut live, 1, Seat::Hero(0));
    let mut rival = join(&mut live, 2, Seat::Hero(1));
    let card_ping = |zone: &str, index: Option<i64>| {
        let mut target = json!({"kind": "CARD", "hero_id": razzle, "zone": zone});
        if let Some(index) = index {
            target["index"] = json!(index);
        }
        json!({"type": "PING", "target": target})
    };
    let hex = |q: i64, r: i64, s: i64| json!({"type": "PING", "target": {"kind": "HEX", "hex": {"q": q, "r": r, "s": s}}});

    // Without a confirmed card, the `CURRENT` position is empty, and the error only goes to whoever sent it.
    send(&mut live, 2, card_ping("CURRENT", None));
    let none = drain(&mut rival);
    assert_eq!(none.len(), 1, "{none:?}");
    assert_eq!(none[0]["type"], "ERROR");
    assert_eq!(
        none[0]["detail"],
        "PING card target is not currently on the table"
    );
    assert!(drain(&mut owner).is_empty());

    // The malformed index is refused before looking at the table.
    let mut third = join(&mut live, 3, Seat::Hero(1));
    send(&mut live, 3, card_ping("PLAYED", Some(-1)));
    let bad = drain(&mut third);
    assert_eq!(
        bad[0]["detail"],
        "PING card target zone requires a non-negative index"
    );

    // Once the card is confirmed, it is on the table (face down, but the place is public): the opponent points at it and
    // both receive the `PING`.
    send(
        &mut live,
        1,
        json!({"type": "COMMIT_CARD", "card_id": card}),
    );
    drain(&mut owner);
    drain(&mut rival);
    let mut fourth = join(&mut live, 4, Seat::Hero(1));
    send(&mut live, 4, card_ping("CURRENT", None));
    let seen = drain(&mut fourth);
    let ping = seen
        .iter()
        .find(|m| m["type"] == "PING")
        .unwrap_or_else(|| panic!("{seen:?}"));
    assert_eq!(ping["hero_id"], "hero_brogan");
    assert_eq!(
        ping["target"],
        json!({"kind": "CARD", "hero_id": razzle, "zone": "CURRENT"})
    );
    assert!(drain(&mut owner).iter().any(|m| m["type"] == "PING"));

    // A tile on the map, and one that is not.
    let mut fifth = join(&mut live, 5, Seat::Hero(0));
    send(&mut live, 5, hex(0, 0, 0));
    assert!(drain(&mut fifth).iter().any(|m| m["type"] == "PING"));
    let mut sixth = join(&mut live, 6, Seat::Hero(1));
    send(&mut live, 6, hex(60, -30, -30));
    assert_eq!(
        drain(&mut sixth)[0]["detail"],
        "PING hex is not on the board"
    );
}
