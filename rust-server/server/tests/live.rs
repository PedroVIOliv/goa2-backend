//! The game task without a network: connections, caps and input errors, driven by `Live::handle`.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, Live, Out, Seat};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

fn game(max_spectators: Option<usize>) -> Live {
    game_with(max_spectators, GameOptions::default())
}

fn game_with(max_spectators: Option<usize>, options: GameOptions) -> Live {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Long, 3).expect("game");
    st.events = Events::on();
    Live::new("g".into(), game, st, Map::new(), max_spectators, options)
}

fn join(live: &mut Live, seat: Seat, conn: u64, queue: usize) -> mpsc::Receiver<Out> {
    let (tx, rx) = mpsc::channel(queue);
    live.handle(Cmd::Join { seat, conn, tx });
    rx
}

fn say(live: &mut Live, conn: u64, text: &str) {
    live.handle(Cmd::Text {
        conn,
        text: text.into(),
    });
}

fn drain(rx: &mut mpsc::Receiver<Out>) -> Vec<Result<Value, (u16, &'static str)>> {
    let mut out = Vec::new();
    while let Ok(item) = rx.try_recv() {
        out.push(match item {
            Out::Text(t) => Ok(serde_json::from_slice(&t).unwrap()),
            Out::Close(code, reason) => Err((code, reason)),
        });
    }
    out
}

#[test]
fn new_socket_for_the_same_hero_closes_the_old_one_with_4002() {
    let mut live = game(None);
    let mut old = join(&mut live, Seat::Hero(0), 1, 8);
    assert_eq!(drain(&mut old).len(), 1);
    let mut new = join(&mut live, Seat::Hero(0), 2, 8);
    assert_eq!(
        drain(&mut old),
        [Err((4002, "Connection superseded by a newer session"))]
    );
    assert_eq!(drain(&mut new)[0].as_ref().unwrap()["type"], "STATE_UPDATE");
    assert_eq!(live.connections(), 1);
    // Speaking through the old socket does nothing.
    say(&mut live, 1, r#"{"type":"GET_VIEW"}"#);
    assert!(drain(&mut new).is_empty());
}

#[test]
fn spectator_ceiling_is_a_setting_that_starts_off() {
    let mut open = game(None);
    for conn in 1..=40 {
        join(&mut open, Seat::Spectator, conn, 8);
    }
    assert_eq!(
        open.connections(),
        40,
        "with no cap configured, nobody is refused"
    );

    let mut capped = game(Some(2));
    let _a = join(&mut capped, Seat::Spectator, 1, 8);
    let _b = join(&mut capped, Seat::Spectator, 2, 8);
    let mut c = join(&mut capped, Seat::Spectator, 3, 8);
    assert_eq!(drain(&mut c), [Err((1013, "Too many spectators"))]);
    assert_eq!(capped.connections(), 2);
}

#[test]
fn spectators_share_one_message_and_a_seat_frees_when_one_leaves() {
    let mut live = game(Some(2));
    let mut player = join(&mut live, Seat::Hero(0), 1, 32);
    let mut a = join(&mut live, Seat::Spectator, 2, 32);
    let mut b = join(&mut live, Seat::Spectator, 3, 32);
    drain(&mut a);
    drain(&mut b);
    let first = drain(&mut player);
    let card = first_card(first[0].as_ref().unwrap(), "hero_arien");
    say(
        &mut live,
        1,
        &json!({"type": "COMMIT_CARD", "card_id": card}).to_string(),
    );
    // The stands' `STATE_UPDATE` is built once: the same allocation goes to everyone.
    let (Ok(Out::Text(for_a)), Ok(Out::Text(for_b))) = (a.try_recv(), b.try_recv()) else {
        panic!("each spectator receives the move's `STATE_UPDATE`");
    };
    assert_eq!(for_a.as_ptr(), for_b.as_ptr());
    assert!(String::from_utf8_lossy(&for_a).contains(r#""type":"STATE_UPDATE""#));
    // Whoever leaves frees the slot: the next one enters, and whoever stayed keeps receiving.
    live.handle(Cmd::Leave { conn: 3 });
    assert_eq!(live.connections(), 2);
    let mut c = join(&mut live, Seat::Spectator, 4, 8);
    assert_eq!(drain(&mut c)[0].as_ref().unwrap()["type"], "STATE_UPDATE");
    assert_eq!(live.connections(), 3);
    let mut d = join(&mut live, Seat::Spectator, 5, 8);
    assert_eq!(drain(&mut d), [Err((1013, "Too many spectators"))]);
    say(&mut live, 2, r#"{"type":"GET_VIEW"}"#);
    assert_eq!(drain(&mut a)[0].as_ref().unwrap()["type"], "STATE_UPDATE");
}

#[test]
fn slow_client_is_dropped_and_the_others_keep_receiving() {
    let mut live = game(None);
    let mut fast = join(&mut live, Seat::Hero(0), 1, 64);
    // Queue of 1: the entry's `STATE_UPDATE` fills it and the next message does not fit.
    let mut slow = join(&mut live, Seat::Hero(1), 2, 1);
    say(&mut live, 1, r#"{"type":"POINTER","hidden":true}"#);
    say(&mut live, 2, r#"{"type":"GET_VIEW"}"#);
    assert_eq!(live.connections(), 1, "the slow client left the game");
    drain(&mut fast);
    say(&mut live, 1, r#"{"type":"GET_VIEW"}"#);
    assert_eq!(drain(&mut fast).len(), 1);
    // What stayed in its queue still arrives; then the channel closes (the socket closes with 1013).
    assert_eq!(drain(&mut slow).len(), 1);
    assert!(matches!(
        slow.try_recv(),
        Err(mpsc::error::TryRecvError::Disconnected)
    ));
}

#[test]
fn bad_input_gets_an_error_and_the_game_goes_on() {
    let mut live = game(None);
    let mut rx = join(&mut live, Seat::Hero(0), 1, 32);
    drain(&mut rx);
    let cases = [
        ("this is not json", "Invalid JSON"),
        ("[1,2]", "Message must be a JSON object"),
        (
            r#"{"type":"NAO_EXISTE"}"#,
            "Unknown message type: NAO_EXISTE",
        ),
        (
            r#"{"type":"COMMIT_CARD","card_id":"carta_que_nao_existe"}"#,
            "Card 'carta_que_nao_existe' not in hero_arien's hand",
        ),
        (
            r#"{"type":"SUBMIT_INPUT","request_id":"old","selection":"X"}"#,
            "Cannot advance() during PLANNING",
        ),
        (
            r#"{"type":"UNCOMMIT_CARD"}"#,
            "hero_arien has no committed card to take back",
        ),
        (
            r#"{"type":"FINISH_PLANNING"}"#,
            "hero_arien must commit a card before finishing planning",
        ),
        (
            r#"{"type":"SET_READY","ready":true}"#,
            "This match does not use time controls",
        ),
    ];
    for (text, expected) in cases {
        say(&mut live, 1, text);
        let got = drain(&mut rx);
        assert_eq!(got.len(), 1, "{text}: {got:?}");
        let got = got[0].as_ref().unwrap();
        assert_eq!(got["type"], "ERROR", "{text}");
        let detail = got["detail"].as_str().unwrap();
        assert!(detail.starts_with(expected), "{text}: {detail}");
    }
    say(&mut live, 1, &json!({"type": "GET_VIEW"}).to_string());
    assert_eq!(drain(&mut rx)[0].as_ref().unwrap()["type"], "STATE_UPDATE");
}

#[test]
fn spectators_may_only_get_the_view() {
    let mut live = game(None);
    let mut rx = join(&mut live, Seat::Spectator, 1, 8);
    drain(&mut rx);
    say(&mut live, 1, r#"{"type":"COMMIT_CARD","card_id":"x"}"#);
    assert_eq!(
        drain(&mut rx)[0].as_ref().unwrap(),
        &json!({"type": "ERROR", "detail": "Spectators can only GET_VIEW"})
    );
}

/// The last (non-null) `input_request` of a list of messages.
fn last_request(msgs: &[Result<Value, (u16, &'static str)>]) -> Option<Value> {
    msgs.iter()
        .filter_map(|m| m.as_ref().ok())
        .filter_map(|m| m.get("input_request").filter(|r| !r.is_null()))
        .next_back()
        .cloned()
}

/// The `id` of the first card in the hero's hand, in a `STATE_UPDATE`'s view.
fn first_card(update: &Value, hero: &str) -> String {
    update["view"]["teams"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|t| t["heroes"].as_array().unwrap())
        .find(|h| h["id"] == hero)
        .unwrap()["hand"][0]["id"]
        .as_str()
        .unwrap()
        .to_string()
}

/// Plays planning (each hero the first card) and returns who answers first, their request
/// and the other's connection.
fn plan_both(
    live: &mut Live,
    a: &mut mpsc::Receiver<Out>,
    b: &mut mpsc::Receiver<Out>,
) -> (u64, Value, u64) {
    let first = drain(a);
    let second = drain(b);
    for (conn, hero, msgs) in [(1, "hero_arien", &first), (2, "hero_brogan", &second)] {
        let card = first_card(msgs[0].as_ref().unwrap(), hero);
        say(
            live,
            conn,
            &json!({"type": "COMMIT_CARD", "card_id": card}).to_string(),
        );
    }
    let (ma, mb) = (drain(a), drain(b));
    match (last_request(&ma), last_request(&mb)) {
        (Some(r), None) => (1, r, 2),
        (None, Some(r)) => (2, r, 1),
        other => panic!("a hero answers first: {other:?}"),
    }
}

/// Which of the two channels is the connection's.
fn slot(conn: u64) -> usize {
    usize::from(conn == 2)
}

fn submit(live: &mut Live, conn: u64, request: &Value, selection: &Value) {
    let msg = json!({"type": "SUBMIT_INPUT", "request_id": request["request_id"], "selection": selection});
    say(live, conn, &msg.to_string());
}

#[test]
fn rollback_over_the_wire_returns_to_the_anchor() {
    let mut live = game_with(None, GameOptions { undo: true });
    let a = join(&mut live, Seat::Hero(0), 1, 64);
    let b = join(&mut live, Seat::Hero(1), 2, 64);
    let mut spectator = join(&mut live, Seat::Spectator, 3, 64);
    let mut chans = [a, b];
    let (first, rest) = chans.split_at_mut(1);
    let (owner, anchor, other) = plan_both(&mut live, &mut first[0], &mut rest[0]);
    assert_eq!(anchor["can_rollback"], true);
    assert_eq!(
        anchor
            .as_object()
            .unwrap()
            .keys()
            .take(5)
            .collect::<Vec<_>>(),
        ["request_id", "type", "prompt", "player_id", "can_rollback"],
        "`can_rollback` comes right after `player_id`, as in Python"
    );
    drain(&mut spectator);

    // Plays the first option: the state advances and the owner's next request still offers undo.
    let pick = anchor["options"][0]["id"].clone();
    submit(&mut live, owner, &anchor, &pick);
    let moved = drain(&mut chans[slot(owner)]);
    let next = last_request(&moved).expect("the owner has another request");
    assert_ne!(next["request_id"], anchor["request_id"]);
    assert_eq!(next["can_rollback"], true);
    drain(&mut chans[slot(other)]);
    drain(&mut spectator);

    // Whoever does not answer does not undo; the spectator only watches.
    say(&mut live, other, r#"{"type":"ROLLBACK"}"#);
    let refused = drain(&mut chans[slot(other)]);
    let detail = refused[0].as_ref().unwrap()["detail"].as_str().unwrap();
    assert!(detail.starts_with("Input expected from"), "{detail}");
    assert!(drain(&mut chans[slot(owner)]).is_empty());
    say(&mut live, 3, r#"{"type":"ROLLBACK"}"#);
    assert_eq!(
        drain(&mut spectator)[0].as_ref().unwrap()["detail"],
        "Spectators can only GET_VIEW"
    );

    // The owner undoes: `ACTION_RESULT` and `STATE_UPDATE` to them, `STATE_UPDATE` to the other and to the
    // stands, and the request comes back with the anchor's id.
    say(
        &mut live,
        owner,
        r#"{"type":"ROLLBACK","client_action_id":"u1"}"#,
    );
    let mine = drain(&mut chans[slot(owner)]);
    assert_eq!(mine.len(), 2, "{mine:?}");
    let result = mine[0].as_ref().unwrap();
    assert_eq!(result["type"], "ACTION_RESULT");
    assert_eq!(result["result_type"], "INPUT_NEEDED");
    assert_eq!(result["client_action_id"], "u1");
    assert_eq!(result["input_request"], anchor);
    assert_eq!(mine[1].as_ref().unwrap()["type"], "STATE_UPDATE");
    let others = drain(&mut chans[slot(other)]);
    assert_eq!(others[0].as_ref().unwrap()["type"], "STATE_UPDATE");
    let watchers = drain(&mut spectator);
    assert_eq!(watchers[0].as_ref().unwrap()["type"], "STATE_UPDATE");

    // The snapshot stays: the same thing can be played and undone again.
    submit(&mut live, owner, &anchor, &pick);
    drain(&mut chans[slot(owner)]);
    say(&mut live, owner, r#"{"type":"ROLLBACK"}"#);
    let again = drain(&mut chans[slot(owner)]);
    assert_eq!(again[0].as_ref().unwrap()["input_request"], anchor);
}

#[test]
fn without_the_option_nothing_is_offered_and_rollback_says_no_snapshot() {
    let mut live = game_with(None, GameOptions::default());
    let a = join(&mut live, Seat::Hero(0), 1, 64);
    let b = join(&mut live, Seat::Hero(1), 2, 64);
    let mut chans = [a, b];
    let (first, rest) = chans.split_at_mut(1);
    let (owner, anchor, other) = plan_both(&mut live, &mut first[0], &mut rest[0]);
    assert!(anchor.get("can_rollback").is_none());
    say(&mut live, owner, r#"{"type":"ROLLBACK"}"#);
    assert_eq!(
        drain(&mut chans[slot(owner)]),
        [Ok(
            json!({"type": "ERROR", "detail": "No rollback snapshot available"})
        )]
    );
    assert!(drain(&mut chans[slot(other)]).is_empty());
}
