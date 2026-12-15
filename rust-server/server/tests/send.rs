//! The sending of the view in chunks (F3), end to end in the game task: each `STATE_UPDATE` that
//! a connection receives is the message Python builds, in the same bytes as before.
//!
//! Random games to the end through `Live::handle`, with players and spectators, player
//! names and `client_action_id`. In each message:
//!
//! - the view is `view::build_live`'s serialized (the earlier `Value` path), byte for byte;
//! - the whole message has the canonical form (read and written again gives the same text), the keys
//!   in Python's order, and `input_request`, `awaiting_input`, `winner` and `hero_names` are what
//!   `visibility` and the session give;
//! - the `events` the author receives in the `STATE_UPDATE` are those of their `ACTION_RESULT`;
//! - the spectators receive the same `Arc`.
//!
//! The parity check against Python (the probe) is in `docs/pesquisa/servidor-rust.md`, section 7.

#[path = "support/drive.rs"]
mod drive;

use drive::{Rng, next_move};
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, Phase, create_game};
use goa2::domain::view::{self, Viewer};
use goa2::domain::visibility;
use goa2::domain::wire::Events;
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, Live, Out, Seat};
use serde::de::IgnoredAny;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

struct Conn {
    id: u64,
    seat: Seat,
    rx: mpsc::Receiver<Out>,
}

const VIEW_PREFIX: &str = r#"{"type":"STATE_UPDATE","view":"#;

/// The view of the message `text`, the message read back and the text after the view.
fn split(text: &str) -> (&str, Value, &str) {
    let rest = text
        .strip_prefix(VIEW_PREFIX)
        .unwrap_or_else(|| panic!("the message does not start as a STATE_UPDATE: {text:.80}"));
    let mut view = serde_json::Deserializer::from_str(rest).into_iter::<IgnoredAny>();
    view.next().expect("view").expect("valid view");
    let end = view.byte_offset();
    let parsed: Value = serde_json::from_str(text).expect("the message is JSON");
    (&rest[..end], parsed, &rest[end..])
}

fn check_state_update(live: &Live, conn: &Conn, text: &str, names: &Map<String, Value>) {
    let viewer = match conn.seat {
        Seat::Hero(h) => Viewer::Hero(h),
        Seat::Spectator => Viewer::Spectator,
    };
    let (view_text, parsed, after) = split(text);
    // The view, byte for byte, against the `Value` path.
    let reference =
        serde_json::to_string(&view::build_live(&live.game, &live.st, viewer, &[])).unwrap();
    assert_eq!(view_text, reference, "view of {viewer:?}");
    // The canonical form: reading and writing again gives the same text.
    assert_eq!(
        serde_json::to_string(&parsed).unwrap(),
        text,
        "canonical form"
    );
    // The keys, in Python's order.
    let keys: Vec<&str> = parsed
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let order = [
        "type",
        "view",
        "input_request",
        "awaiting_input",
        "winner",
        "hero_names",
        "events",
        "client_action_id",
    ];
    let mut last = 0;
    for key in &keys {
        let at = order.iter().position(|k| k == key).expect("known key");
        assert!(at >= last, "key order: {keys:?}");
        last = at;
    }
    assert!(keys.starts_with(&["type", "view"]) && keys.contains(&"awaiting_input"));
    // What comes after the view.
    assert_eq!(
        parsed["awaiting_input"],
        json!(visibility::awaiting(&live.game, &live.st))
    );
    let request = live.session.input_request(&live.game, &live.st);
    let mine = request
        .as_ref()
        .and_then(|r| visibility::request_for(&live.game, &live.st, r, viewer));
    assert_eq!(parsed.get("input_request"), mine.as_ref(), "{after:.200}");
    assert_eq!(
        parsed.get("winner"),
        live.session.winner(&live.st).map(|w| json!(w)).as_ref()
    );
    assert_eq!(
        parsed.get("hero_names"),
        (!names.is_empty())
            .then(|| Value::Object(names.clone()))
            .as_ref()
    );
}

/// Empties the queues and checks what arrived; returns how many `STATE_UPDATE`s it checked.
fn drain_and_check(
    live: &Live,
    conns: &mut [Conn],
    author: Option<usize>,
    names: &Map<String, Value>,
) -> usize {
    let mut checked = 0;
    let mut spectator_text: Option<bytes::Bytes> = None;
    for (i, conn) in conns.iter_mut().enumerate() {
        let mut result_events = None;
        while let Ok(out) = conn.rx.try_recv() {
            let Out::Text(text) = out else {
                panic!("connection {} closed", conn.id);
            };
            let value: Value = serde_json::from_slice(&text).expect("JSON");
            match value["type"].as_str() {
                Some("ACTION_RESULT") => result_events = Some(value["events"].clone()),
                Some("STATE_UPDATE") => {
                    check_state_update(live, conn, std::str::from_utf8(&text).unwrap(), names);
                    checked += 1;
                    if Some(i) == author
                        && let Some(events) = &result_events
                        && !events.as_array().unwrap().is_empty()
                    {
                        assert_eq!(&value["events"], events, "author's events");
                    }
                    if conn.seat == Seat::Spectator {
                        match &spectator_text {
                            Some(first) => assert_eq!(*first, text, "equal spectators"),
                            None => spectator_text = Some(text.clone()),
                        }
                    }
                }
                other => panic!("unexpected message: {other:?}"),
            }
        }
    }
    checked
}

fn play(map: &str, red: &[&str], blue: &[&str], spectators: usize, seed: u64, max: usize) -> usize {
    let all = heroes().expect("embedded data");
    let (game, mut st) = create_game(
        Board::builtin(map).expect("map"),
        &all,
        red,
        blue,
        GameType::Quick,
        u128::from(seed),
    )
    .expect("game");
    st.events = Events::on();
    let names: Map<String, Value> = game
        .heroes
        .iter()
        .map(|h| (h.id.clone(), json!(format!("Player {}", h.name))))
        .collect();
    let mut live = Live::new(
        format!("send{seed}"),
        game,
        st,
        names.clone(),
        None,
        GameOptions { undo: true },
    );
    let seats: Vec<Seat> = (0..live.game.heroes.len() as u8)
        .map(Seat::Hero)
        .chain((0..spectators).map(|_| Seat::Spectator))
        .collect();
    let mut conns: Vec<Conn> = Vec::new();
    for (i, seat) in seats.into_iter().enumerate() {
        let (tx, rx) = mpsc::channel(8192);
        let id = i as u64 + 1;
        live.handle(Cmd::Join { seat, conn: id, tx });
        conns.push(Conn { id, seat, rx });
    }
    let mut checked = drain_and_check(&live, &mut conns, None, &names);
    let mut rng = Rng::from_seed(seed);
    let mut decisions = 0;
    while live.st.phase != Phase::GameOver && decisions < max {
        let (hero, mut text) = next_move(&live, &mut rng).expect("somebody plays");
        // A third of the commands carry `client_action_id` (the author's `STATE_UPDATE` echoes it).
        if decisions.is_multiple_of(3) {
            let mut message: Map<String, Value> = serde_json::from_str(&text).unwrap();
            message.insert("client_action_id".into(), json!(format!("a{decisions}")));
            text = serde_json::to_string(&message).unwrap();
        }
        live.handle(Cmd::Text {
            conn: u64::from(hero) + 1,
            text,
        });
        decisions += 1;
        checked += drain_and_check(&live, &mut conns, Some(hero as usize), &names);
        // A connection leaves and another joins in the middle of the game: the join carries the whole view.
        if decisions == 40 && spectators > 0 {
            live.handle(Cmd::Leave {
                conn: conns.len() as u64,
            });
            conns.pop();
            let (tx, rx) = mpsc::channel(8192);
            let id = conns.len() as u64 + 100;
            live.handle(Cmd::Join {
                seat: Seat::Spectator,
                conn: id,
                tx,
            });
            conns.push(Conn {
                id,
                seat: Seat::Spectator,
                rx,
            });
            checked += drain_and_check(&live, &mut conns, None, &names);
        }
    }
    checked
}

#[test]
fn every_state_update_carries_the_view_and_the_rest_the_way_python_builds_it() {
    let tables: [(&str, &[&str], &[&str], usize); 5] = [
        ("forgotten_island", &["Razzle"], &["Arien"], 2),
        ("across_the_river", &["Emmitt"], &["NebKher"], 1),
        (
            "magma_and_ice",
            &["Gydion", "Arien"],
            &["Brogan", "Razzle"],
            2,
        ),
        (
            "vexing_cliffs",
            &["NebKher", "Emmitt"],
            &["Gydion", "Brogan"],
            0,
        ),
        ("narrow_passages", &["Arien"], &["Brogan"], 3),
    ];
    let mut total = 0;
    for (i, (map, red, blue, spectators)) in tables.iter().enumerate() {
        let checked = play(map, red, blue, *spectators, 40 + i as u64, 250);
        assert!(checked > 200, "{map}: only {checked} messages checked");
        total += checked;
    }
    println!("{total} STATE_UPDATEs checked");
}
