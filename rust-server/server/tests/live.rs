//! A tarefa da partida sem rede: conexões, tetos e erros de entrada, conduzidos por `Live::handle`.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2_server::live::{Cmd, Live, Out, Seat};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

fn game(max_spectators: Option<usize>) -> Live {
    let heroes = heroes().expect("dados embutidos");
    let board = Board::builtin("forgotten_island").expect("mapa embutido");
    let (game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Long, 3).expect("partida");
    st.events = Events::on();
    Live::new("g".into(), game, st, Map::new(), max_spectators)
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
            Out::Text(t) => Ok(serde_json::from_str(&t).unwrap()),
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
    // Falar pelo socket velho não faz nada.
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
        "sem teto configurado, ninguém é recusado"
    );

    let mut capped = game(Some(2));
    let _a = join(&mut capped, Seat::Spectator, 1, 8);
    let _b = join(&mut capped, Seat::Spectator, 2, 8);
    let mut c = join(&mut capped, Seat::Spectator, 3, 8);
    assert_eq!(drain(&mut c), [Err((1013, "Too many spectators"))]);
    assert_eq!(capped.connections(), 2);
}

#[test]
fn slow_client_is_dropped_and_the_others_keep_receiving() {
    let mut live = game(None);
    let mut fast = join(&mut live, Seat::Hero(0), 1, 64);
    // Fila de 1: a `STATE_UPDATE` da entrada a enche e a próxima mensagem não cabe.
    let mut slow = join(&mut live, Seat::Hero(1), 2, 1);
    say(&mut live, 1, r#"{"type":"POINTER","hidden":true}"#);
    say(&mut live, 2, r#"{"type":"GET_VIEW"}"#);
    assert_eq!(live.connections(), 1, "o cliente lento saiu da partida");
    drain(&mut fast);
    say(&mut live, 1, r#"{"type":"GET_VIEW"}"#);
    assert_eq!(drain(&mut fast).len(), 1);
    // O que ficou na fila dele ainda chega; depois o canal fecha (o socket fecha com 1013).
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
        ("isto não é json", "Invalid JSON"),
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
            r#"{"type":"SUBMIT_INPUT","request_id":"velho","selection":"X"}"#,
            "Cannot advance() during PLANNING",
        ),
        (
            r#"{"type":"UNCOMMIT_CARD"}"#,
            "Message type not supported yet: UNCOMMIT_CARD",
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
