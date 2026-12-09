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

/// Liga uma conexão nova (cada `PING` precisa da sua: a mesma conexão só pode mandar um dentro do
/// intervalo mínimo, mesmo que o primeiro tenha dado erro).
fn join(live: &mut Live, conn: u64, seat: Seat) -> mpsc::Receiver<Out> {
    let (tx, mut rx) = mpsc::channel(32);
    live.handle(Cmd::Join { seat, conn, tx });
    drain(&mut rx);
    rx
}

/// A Razzle (o herói de várias peças) na mesa: o `PING` de carta e de casa vale para ela como para
/// qualquer herói (o lugar da carta é o do herói, não o de uma peça), e o erro é o do Python.
#[test]
fn razzle_can_be_pinged_like_any_hero() {
    let heroes = heroes().expect("dados embutidos");
    let board = Board::builtin("forgotten_island").expect("mapa embutido");
    let (game, st) =
        create_game(board, &heroes, &["Razzle"], &["Brogan"], GameType::Quick, 7).expect("partida");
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

    // Sem carta confirmada, a posição `CURRENT` está vazia, e o erro só vai a quem mandou.
    send(&mut live, 2, card_ping("CURRENT", None));
    let none = drain(&mut rival);
    assert_eq!(none.len(), 1, "{none:?}");
    assert_eq!(none[0]["type"], "ERROR");
    assert_eq!(
        none[0]["detail"],
        "PING card target is not currently on the table"
    );
    assert!(drain(&mut owner).is_empty());

    // O índice torto é recusado antes de olhar a mesa.
    let mut third = join(&mut live, 3, Seat::Hero(1));
    send(&mut live, 3, card_ping("PLAYED", Some(-1)));
    let bad = drain(&mut third);
    assert_eq!(
        bad[0]["detail"],
        "PING card target zone requires a non-negative index"
    );

    // Confirmada a carta, ela está na mesa (virada, mas o lugar é público): o adversário a aponta e
    // os dois recebem o `PING`.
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

    // Uma casa do mapa, e uma que não é.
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
