//! `PING` na segunda carta do Emmitt (zona `EXTRA`), como o `_normalize_ping_target` do Python: no
//! planejamento, ela existe depois que a segunda carta foi confirmada.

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
    let heroes = heroes().expect("dados embutidos");
    let board = Board::builtin("forgotten_island").expect("mapa embutido");
    let (game, mut st) =
        create_game(board, &heroes, &["Emmitt"], &["Brogan"], GameType::Quick, 7).expect("partida");
    st.heroes[0].level = 8; // a ultimate do Emmitt joga duas cartas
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
    // Outra conexão, para não cair no intervalo mínimo entre dois `PING` da mesma.
    send(&mut live, 2, ping);
    let after = drain(&mut rx0);
    assert!(after.iter().any(|m| m["type"] == "PING"), "{after:?}");
}

/// Uma magia lançada do Gydion (zona `CAST`) é apontada pela posição entre as que estão fora do
/// livro (`len(hero.cast_spells)` no Python).
#[test]
fn a_cast_spell_can_be_pinged_by_its_position() {
    let heroes = heroes().expect("dados embutidos");
    let board = Board::builtin("forgotten_island").expect("mapa embutido");
    let (game, mut st) =
        create_game(board, &heroes, &["Gydion"], &["Brogan"], GameType::Quick, 7).expect("partida");
    // Todas começam fora do livro; só as duas primeiras ficam lá, as outras voltam para ele.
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
    drain(&mut rx1); // o outro jogador também recebeu o PING
    send(&mut live, 2, ping(2));
    let outside = drain(&mut rx1);
    assert_eq!(outside.len(), 1, "{outside:?}");
    assert_eq!(outside[0]["type"], "ERROR");
}
