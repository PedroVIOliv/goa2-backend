//! A command that panics does not take the game down, nor the others.
//!
//! The test panic is real and comes from the engine: with a hero not yet ported (Cordelia, beta, who only
//! comes out at the official release), the first to act answering her action menu falls into a `not_ported!`
//! when the card's steps are built; that is why she plays the highest-initiative card and the opponent the lowest.
//! (Production's menu does not build the steps, so closing planning no longer panics.)
//! The game is assembled directly with the engine, without going through `POST /games` (which does not accept this
//! hero). When Cordelia is ported, this path stops panicking and the test needs
//! another.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2::engine::session::GameOptions;
use goa2::engine::steps::Step;
use goa2::engine::{Frame, MAX_STEPS_PER_RUN, Player};
use goa2_server::live::{self, Cmd, Live, Out, Seat};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

/// A game with two connections already in: Arien x Brogan, or (`broken`) Cordelia x Gydion, which
/// panics when the first to act (whoever plays the strongest card) answers the action menu.
fn table(id: &str, broken: bool) -> (Live, mpsc::Receiver<Out>, mpsc::Receiver<Out>, [String; 2]) {
    let heroes = heroes().expect("embedded data");
    let board = Board::builtin("forgotten_island").expect("embedded map");
    let (red, blue) = if broken {
        ("Cordelia", "Gydion")
    } else {
        ("Arien", "Brogan")
    };
    let (game, mut st) =
        create_game(board, &heroes, &[red], &[blue], GameType::Quick, 7).expect("game");
    st.events = Events::on();
    let ids = [game.heroes[0].id.clone(), game.heroes[1].id.clone()];
    let mut live = Live::new(
        id.into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions::default(),
    );
    let (tx0, rx0) = mpsc::channel(32);
    let (tx1, rx1) = mpsc::channel(32);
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
    (live, rx0, rx1, ids)
}

fn drain(rx: &mut mpsc::Receiver<Out>) -> Vec<Value> {
    let mut out = Vec::new();
    while let Ok(item) = rx.try_recv() {
        if let Out::Text(text) = item {
            out.push(serde_json::from_slice(&text).expect("JSON do servidor"));
        }
    }
    out
}

fn text(value: Value) -> String {
    serde_json::to_string(&value).unwrap()
}

/// The id of the hero's card in hand with the highest (`strongest`) or lowest initiative, read from the
/// `STATE_UPDATE` the connection received.
fn pick_card(updates: &[Value], hero_id: &str, strongest: bool) -> String {
    let view = &updates[0]["view"];
    for team in view["teams"].as_object().unwrap().values() {
        for hero in team["heroes"].as_array().unwrap() {
            if hero["id"] == hero_id {
                let hand = hero["hand"].as_array().unwrap();
                let initiative = |c: &Value| c["initiative"].as_i64().unwrap();
                let card = if strongest {
                    hand.iter().max_by_key(|c| initiative(c))
                } else {
                    hand.iter().min_by_key(|c| initiative(c))
                };
                return card.unwrap()["id"].as_str().unwrap().to_string();
            }
        }
    }
    panic!("hero {hero_id} outside the view");
}

fn commit(card: &str) -> String {
    text(json!({"type": "COMMIT_CARD", "card_id": card, "client_action_id": "c1"}))
}

/// The first to act answers the first action on offer: for the broken table, the command that panics.
fn first_action(live: &Live) -> String {
    let request = live.st.request.as_ref().expect("an open request");
    let selection = goa2::domain::wire::selection_json(&live.game, &live.st, &request.options[0]);
    text(json!({
        "type": "SUBMIT_INPUT",
        "request_id": live.session.request_id().expect("an open request"),
        "selection": selection,
        "client_action_id": "s1",
    }))
}

#[test]
fn release_profile_keeps_unwinding() {
    // `panic = "abort"` in the release profile would make `catch_unwind` useless.
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.toml"))
        .expect("root Cargo.toml");
    let abort = manifest
        .lines()
        .map(str::trim)
        .any(|l| !l.starts_with('#') && l.replace(' ', "").starts_with("panic=\"abort\""));
    assert!(!abort, "the release profile cannot use panic = \"abort\"");
}

#[test]
fn panicking_command_restores_the_game_and_only_the_author_hears_it() {
    let (mut live, mut rx0, mut rx1, ids) = table("a", true);
    let first0 = drain(&mut rx0);
    let first1 = drain(&mut rx1);
    let card0 = pick_card(&first0, &ids[0], true);
    let card1 = pick_card(&first1, &ids[1], false);

    // The first command is ordinary and passes.
    live.handle(Cmd::Text {
        conn: 1,
        text: commit(&card0),
    });
    let kinds: Vec<String> = drain(&mut rx0)
        .iter()
        .map(|m| m["type"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(kinds, ["ACTION_RESULT", "STATE_UPDATE"]);
    assert_eq!(
        drain(&mut rx1).len(),
        1,
        "the other player receives only the STATE_UPDATE"
    );

    // The second closes planning: nothing panics, and Cordelia is asked for an action.
    live.handle(Cmd::Text {
        conn: 2,
        text: commit(&card1),
    });
    drain(&mut rx0);
    drain(&mut rx1);
    // Her answer builds the card's steps: panic inside the engine.
    let (phase, pending, hand, current) = (
        live.st.phase,
        live.st.pending_inputs.len(),
        live.st.heroes[0].hand.len(),
        live.st.heroes[0].current,
    );
    let answer = first_action(&live);
    live.handle(Cmd::Text {
        conn: 1,
        text: answer.clone(),
    });
    let author = drain(&mut rx0);
    assert_eq!(
        author.len(),
        1,
        "the author receives only the ERROR: {author:?}"
    );
    assert_eq!(author[0]["type"], "ERROR");
    assert!(
        author[0]["detail"]
            .as_str()
            .unwrap()
            .starts_with("Internal error")
    );
    assert!(
        drain(&mut rx1).is_empty(),
        "the other player does not find out"
    );
    assert_eq!(
        (
            live.st.phase,
            live.st.pending_inputs.len(),
            live.st.heroes[0].hand.len(),
            live.st.heroes[0].current
        ),
        (phase, pending, hand, current),
        "the state went back to what it was before the command"
    );
    assert!(live.st.request.is_some(), "she is still asked");

    // The game goes on: the same state answers and the player can try again.
    live.handle(Cmd::Text {
        conn: 1,
        text: text(json!({"type": "GET_VIEW"})),
    });
    let view = drain(&mut rx0);
    assert_eq!(view[0]["type"], "STATE_UPDATE");
    live.handle(Cmd::Text {
        conn: 1,
        text: answer,
    });
    assert_eq!(drain(&mut rx0)[0]["type"], "ERROR");
    assert_eq!(live.connections(), 2);
}

#[test]
fn other_games_do_not_notice() {
    let (mut broken, mut b0, mut b1, bids) = table("broken", true);
    let (mut healthy, mut h0, mut h1, hids) = table("sadia", false);
    let broken_cards = [
        pick_card(&drain(&mut b0), &bids[0], true),
        pick_card(&drain(&mut b1), &bids[1], false),
    ];
    let healthy_cards = [
        pick_card(&drain(&mut h0), &hids[0], true),
        pick_card(&drain(&mut h1), &hids[1], false),
    ];

    // In the broken game the first to act answers her menu and panics.
    broken.handle(Cmd::Text {
        conn: 1,
        text: commit(&broken_cards[0]),
    });
    broken.handle(Cmd::Text {
        conn: 2,
        text: commit(&broken_cards[1]),
    });
    drain(&mut b0);
    drain(&mut b1);
    let answer = first_action(&broken);
    broken.handle(Cmd::Text {
        conn: 1,
        text: answer,
    });
    assert_eq!(drain(&mut b0).last().unwrap()["type"], "ERROR");

    // The healthy game (without the trigger) closes planning with no problem.
    healthy.handle(Cmd::Text {
        conn: 1,
        text: commit(&healthy_cards[0]),
    });
    healthy.handle(Cmd::Text {
        conn: 2,
        text: commit(&healthy_cards[1]),
    });
    let seen = drain(&mut h1);
    assert!(
        seen.iter().all(|m| m["type"] != "ERROR"),
        "the other game saw the error: {seen:?}"
    );
    assert!(seen.iter().any(|m| m["type"] == "ACTION_RESULT"));
}

#[tokio::test]
async fn game_task_survives_a_panicking_command() {
    let (mut live, mut rx0, mut rx1, ids) = table("task", true);
    let card0 = pick_card(&drain(&mut rx0), &ids[0], true);
    let card1 = pick_card(&drain(&mut rx1), &ids[1], false);
    // Planning closes (no panic), and the first to act is asked; the answer is the command that panics.
    live.handle(Cmd::Text {
        conn: 1,
        text: commit(&card0),
    });
    live.handle(Cmd::Text {
        conn: 2,
        text: commit(&card1),
    });
    drain(&mut rx0);
    drain(&mut rx1);
    let answer = first_action(&live);
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let task = tokio::spawn(live::run(live, cmd_rx));

    cmd_tx
        .send(Cmd::Text {
            conn: 1,
            text: answer,
        })
        .await
        .unwrap();
    // After the panic the task still serves.
    cmd_tx
        .send(Cmd::Text {
            conn: 1,
            text: text(json!({"type": "GET_VIEW"})),
        })
        .await
        .unwrap();
    let mut got = Vec::new();
    while got.len() < 2 {
        match rx0.recv().await {
            Some(Out::Text(t)) => got.push(serde_json::from_slice::<Value>(&t).unwrap()),
            other => panic!("queue closed ahead of time: {other:?}"),
        }
    }
    assert_eq!(got[0]["type"], "ERROR");
    assert_eq!(got[1]["type"], "STATE_UPDATE");
    assert!(!task.is_finished(), "the game's task died");
    drop(cmd_tx);
    task.await
        .expect("the task ends cleanly when everyone leaves");
}

/// The step loop's own defect (`EngineError`) is handled like a panic: everything the command touched
/// comes back, only the author hears it, and the game goes on. The junk steps under the waiting one
/// run as soon as the answer is taken, and there are more of them than one run may execute.
#[test]
fn engine_error_restores_the_game_and_only_the_author_hears_it() {
    let (mut live, mut rx0, mut rx1, ids) = table("loop", false);
    let card0 = pick_card(&drain(&mut rx0), &ids[0], true);
    let card1 = pick_card(&drain(&mut rx1), &ids[1], false);
    live.handle(Cmd::Text {
        conn: 1,
        text: commit(&card0),
    });
    live.handle(Cmd::Text {
        conn: 2,
        text: commit(&card1),
    });
    drain(&mut rx0);
    drain(&mut rx1);
    // Resolution: somebody is asked for an action.
    let Some(Player::Hero(actor)) = live.st.request.as_ref().map(|r| r.player) else {
        panic!("a hero is asked first");
    };
    let (conn, mut author, mut other) = if actor == 0 {
        (1, rx0, rx1)
    } else {
        (2, rx1, rx0)
    };
    let request_id = live.session.request_id().expect("an open request");
    let answer = text(json!({
        "type": "SUBMIT_INPUT", "request_id": request_id, "selection": "HOLD", "client_action_id": "s1",
    }));
    let top = live.st.stack.len() - 1;
    live.st.stack.splice(
        top..top,
        (0..=MAX_STEPS_PER_RUN).map(|_| Frame::from(Step::LogMessage)),
    );
    let before = format!("{:?}", live.st);

    live.handle(Cmd::Text {
        conn,
        text: answer.clone(),
    });
    let heard = drain(&mut author);
    assert_eq!(
        heard.len(),
        1,
        "the author receives only the ERROR: {heard:?}"
    );
    assert_eq!(heard[0]["type"], "ERROR");
    assert!(
        heard[0]["detail"]
            .as_str()
            .unwrap()
            .starts_with("Internal error")
    );
    assert!(
        drain(&mut other).is_empty(),
        "the other player does not find out"
    );
    assert_eq!(
        format!("{:?}", live.st),
        before,
        "the state went back to what it was before the command"
    );
    assert_eq!(
        live.session.request_id().as_deref(),
        Some(request_id.as_str())
    );

    // Without the junk the same answer goes through: the game was not harmed.
    live.st.stack.drain(top..=top + MAX_STEPS_PER_RUN);
    live.handle(Cmd::Text { conn, text: answer });
    let heard = drain(&mut author);
    assert_eq!(heard[0]["type"], "ACTION_RESULT", "{heard:?}");
}
