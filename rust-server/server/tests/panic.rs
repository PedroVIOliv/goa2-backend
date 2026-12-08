//! Um comando que entra em pânico não derruba a partida, nem as outras.
//!
//! O pânico de teste é real e vem do motor: com um herói ainda não portado (a Cordelia, beta, que só
//! sai no lançamento oficial), fechar o planejamento cai num `not_ported!` ao montar as ações da
//! carta do primeiro a agir; por isso ela joga a carta de maior iniciativa e o adversário a de menor.
//! A partida é montada direto com o motor, sem passar pelo `POST /games` (que não aceita esse
//! herói). Quando a Cordelia for portada, este caminho deixa de entrar em pânico e o teste precisa
//! de outro (hoje o que resta é o `CheckLanePushStep` de várias faixas).

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2::engine::session::GameOptions;
use goa2_server::live::{self, Cmd, Live, Out, Seat};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

/// Uma partida com duas conexões já dentro: Arien x Brogan, ou (`broken`) Cordelia x Gydion, que
/// entra em pânico ao fechar o planejamento (quem joga a carta mais forte age primeiro).
fn table(id: &str, broken: bool) -> (Live, mpsc::Receiver<Out>, mpsc::Receiver<Out>, [String; 2]) {
    let heroes = heroes().expect("dados embutidos");
    let board = Board::builtin("forgotten_island").expect("mapa embutido");
    let (red, blue) = if broken {
        ("Cordelia", "Gydion")
    } else {
        ("Arien", "Brogan")
    };
    let (game, mut st) =
        create_game(board, &heroes, &[red], &[blue], GameType::Quick, 7).expect("partida");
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
            out.push(serde_json::from_str(&text).expect("JSON do servidor"));
        }
    }
    out
}

fn text(value: Value) -> String {
    serde_json::to_string(&value).unwrap()
}

/// O id da carta da mão do herói de maior (`strongest`) ou menor iniciativa, lido da
/// `STATE_UPDATE` que a conexão recebeu.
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
    panic!("herói {hero_id} fora da visão");
}

fn commit(card: &str) -> String {
    text(json!({"type": "COMMIT_CARD", "card_id": card, "client_action_id": "c1"}))
}

#[test]
fn release_profile_keeps_unwinding() {
    // `panic = "abort"` no perfil release tornaria o `catch_unwind` inútil.
    let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.toml"))
        .expect("Cargo.toml da raiz");
    let abort = manifest
        .lines()
        .map(str::trim)
        .any(|l| !l.starts_with('#') && l.replace(' ', "").starts_with("panic=\"abort\""));
    assert!(!abort, "o perfil release não pode usar panic = \"abort\"");
}

#[test]
fn panicking_command_restores_the_game_and_only_the_author_hears_it() {
    let (mut live, mut rx0, mut rx1, ids) = table("a", true);
    let first0 = drain(&mut rx0);
    let first1 = drain(&mut rx1);
    let card0 = pick_card(&first0, &ids[0], true);
    let card1 = pick_card(&first1, &ids[1], false);

    // O primeiro comando é comum e passa.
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
        "o outro jogador recebe só a STATE_UPDATE"
    );

    // O segundo fecha o planejamento: pânico dentro do motor.
    let (phase, pending, hand, current) = (
        live.st.phase,
        live.st.pending_inputs.len(),
        live.st.heroes[1].hand.len(),
        live.st.heroes[1].current,
    );
    live.handle(Cmd::Text {
        conn: 2,
        text: commit(&card1),
    });
    let author = drain(&mut rx1);
    assert_eq!(author.len(), 1, "o autor recebe só o ERROR: {author:?}");
    assert_eq!(author[0]["type"], "ERROR");
    assert!(
        author[0]["detail"]
            .as_str()
            .unwrap()
            .starts_with("Internal error")
    );
    assert!(
        drain(&mut rx0).is_empty(),
        "o outro jogador não fica sabendo"
    );
    assert_eq!(
        (
            live.st.phase,
            live.st.pending_inputs.len(),
            live.st.heroes[1].hand.len(),
            live.st.heroes[1].current
        ),
        (phase, pending, hand, current),
        "o estado voltou ao de antes do comando"
    );

    // A partida segue: o mesmo estado responde e o jogador pode tentar de novo.
    live.handle(Cmd::Text {
        conn: 2,
        text: text(json!({"type": "GET_VIEW"})),
    });
    let view = drain(&mut rx1);
    assert_eq!(view[0]["type"], "STATE_UPDATE");
    live.handle(Cmd::Text {
        conn: 2,
        text: commit(&card1),
    });
    assert_eq!(drain(&mut rx1)[0]["type"], "ERROR");
    assert_eq!(live.connections(), 2);
}

#[test]
fn other_games_do_not_notice() {
    let (mut broken, mut b0, mut b1, bids) = table("quebrada", true);
    let (mut healthy, mut h0, mut h1, hids) = table("sadia", false);
    let broken_cards = [
        pick_card(&drain(&mut b0), &bids[0], true),
        pick_card(&drain(&mut b1), &bids[1], false),
    ];
    let healthy_cards = [
        pick_card(&drain(&mut h0), &hids[0], true),
        pick_card(&drain(&mut h1), &hids[1], false),
    ];

    // Na partida quebrada o segundo comando fecha o planejamento e entra em pânico.
    broken.handle(Cmd::Text {
        conn: 1,
        text: commit(&broken_cards[0]),
    });
    broken.handle(Cmd::Text {
        conn: 2,
        text: commit(&broken_cards[1]),
    });
    assert_eq!(drain(&mut b1).last().unwrap()["type"], "ERROR");

    // A partida saudável (sem o gatilho) fecha o planejamento sem problema.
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
        "a outra partida viu o erro: {seen:?}"
    );
    assert!(seen.iter().any(|m| m["type"] == "ACTION_RESULT"));
}

#[tokio::test]
async fn game_task_survives_a_panicking_command() {
    let (live, mut rx0, mut rx1, ids) = table("tarefa", true);
    let card0 = pick_card(&drain(&mut rx0), &ids[0], true);
    let card1 = pick_card(&drain(&mut rx1), &ids[1], false);
    let (cmd_tx, cmd_rx) = mpsc::channel(8);
    let task = tokio::spawn(live::run(live, cmd_rx));

    cmd_tx
        .send(Cmd::Text {
            conn: 1,
            text: commit(&card0),
        })
        .await
        .unwrap();
    cmd_tx
        .send(Cmd::Text {
            conn: 2,
            text: commit(&card1),
        })
        .await
        .unwrap();
    // Depois do pânico a tarefa ainda atende.
    cmd_tx
        .send(Cmd::Text {
            conn: 2,
            text: text(json!({"type": "GET_VIEW"})),
        })
        .await
        .unwrap();
    let mut got = Vec::new();
    while got.len() < 3 {
        match rx1.recv().await {
            Some(Out::Text(t)) => got.push(serde_json::from_str::<Value>(&t).unwrap()),
            other => panic!("fila fechada antes da hora: {other:?}"),
        }
    }
    assert_eq!(got[0]["type"], "STATE_UPDATE");
    assert_eq!(got[1]["type"], "ERROR");
    assert_eq!(got[2]["type"], "STATE_UPDATE");
    assert!(!task.is_finished(), "a tarefa da partida caiu");
    drop(cmd_tx);
    task.await
        .expect("a tarefa termina limpa quando todos saem");
}
