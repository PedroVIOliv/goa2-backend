//! O relógio com **tempo de verdade** (F6): o prazo único no `select!` da tarefa da partida
//! acorda sem nenhum comando, a decisão automática vai para o log e um reinício a refaz, e o
//! tempo em que o servidor ficou parado não é cobrado de ninguém. Os valores do relógio contra o
//! Python (com hora injetada) estão em `clock.rs`.

use goa2::engine::clock::TimeControl;
use goa2_server::config::Config;
use goa2_server::live::{Cmd, Out, Seat};
use goa2_server::registry::{NewGame, Registry};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// Uma pasta só deste teste, apagada no fim pelo nome exato.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f6live-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Dir(dir)
    }

    fn config(&self) -> Config {
        Config {
            store: Some(goa2_server::store::Store {
                replays: self.0.join("replays"),
                games: self.0.join("games"),
            }),
            test_seed: Some(11),
            ..Config::default()
        }
    }

    fn log(&self, id: &str) -> Vec<Value> {
        let text = fs::read_to_string(self.0.join("replays").join(format!("{id}.jsonl")))
            .expect("log da partida");
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn meta(&self, id: &str) -> Value {
        let text = fs::read_to_string(self.0.join("games").join(format!("{id}.meta.json")))
            .expect("meta da partida");
        serde_json::from_str(&text).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(seconds: i64, bank: i64, limit: i64) -> TimeControl {
    TimeControl::validate(&json!({
        "planning_allowance_seconds": seconds, "resolution_allowance_seconds": seconds,
        "initiative_bonus_seconds": 0, "response_grant_seconds": seconds,
        "initial_time_bank_seconds": bank, "time_bank_increment_seconds": 0,
        "max_time_bank_seconds": bank, "upgrade_allowance_seconds": seconds,
        "automatic_turn_limit": limit, "enforce_timeouts": true,
    }))
    .expect("time_control válido")
}

fn new_game(time_control: TimeControl) -> NewGame {
    NewGame {
        map_name: "forgotten_island".into(),
        red: vec!["Arien".into()],
        blue: vec!["Brogan".into()],
        game_type: goa2::domain::state::GameType::Quick,
        cheats_enabled: false,
        player_names: vec![],
        time_control: Some(time_control),
        bots: Vec::new(),
    }
}

struct Player {
    tx: mpsc::Sender<Cmd>,
    rx: mpsc::Receiver<Out>,
    conn: u64,
    seat: Seat,
}

impl Player {
    async fn join(reg: &Arc<Registry>, game: &str, seat: Seat) -> Player {
        let tx = reg.game(game).await.expect("a partida sobe");
        let conn = reg.next_conn_id();
        let (out, rx) = mpsc::channel(4096);
        tx.send(Cmd::Join {
            seat,
            conn,
            tx: out,
        })
        .await
        .unwrap();
        let mut p = Player { tx, rx, conn, seat };
        p.sync().await;
        p
    }

    async fn say(&self, msg: &Value) {
        self.tx
            .send(Cmd::Text {
                conn: self.conn,
                text: msg.to_string(),
            })
            .await
            .unwrap();
    }

    async fn sync(&mut self) {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Cmd::History {
                seat: self.seat,
                reply,
            })
            .await
            .unwrap();
        answer.await.unwrap().unwrap();
    }

    fn drain(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(Out::Text(t)) = self.rx.try_recv() {
            out.push(serde_json::from_slice(&t).unwrap());
        }
        out
    }

    /// A visão atual (`STATE_UPDATE` de um `GET_VIEW`).
    async fn view(&mut self) -> Value {
        self.drain();
        self.say(&json!({"type": "GET_VIEW"})).await;
        self.sync().await;
        self.drain()
            .into_iter()
            .rfind(|m| m["type"] == "STATE_UPDATE")
            .expect("STATE_UPDATE")
    }
}

/// Os dois jogadores na mesa, os dois marcando "pronto".
async fn ready_table(reg: &Arc<Registry>, id: &str) -> [Player; 2] {
    let mut table = [
        Player::join(reg, id, Seat::Hero(0)).await,
        Player::join(reg, id, Seat::Hero(1)).await,
    ];
    for player in &mut table {
        player
            .say(&json!({"type": "SET_READY", "ready": true}))
            .await;
        player.sync().await;
    }
    table
}

fn planning_ms(view: &Value, hero: &str) -> i64 {
    view["view"]["clock"]["players"][hero]["planning_allowance_ms"]
        .as_i64()
        .unwrap_or_else(|| panic!("sem relógio de planejamento: {}", view["view"]["clock"]))
}

/// O tempo em que o servidor ficou parado (processo fora, partida fora da memória) não é cobrado:
/// o relógio volta de onde parou, o `meta.json` guarda o relógio e o log tem o início dele.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn time_a_restart_took_is_not_charged() {
    let dir = Dir::new("parado");
    let reg = Registry::new(dir.config()).unwrap();
    let created = reg.create(new_game(config(600, 60, 0))).await.unwrap();
    let id = created.game_id.clone();
    let mut table = ready_table(&reg, &id).await;
    let before = table[0].view().await;
    assert_eq!(before["view"]["clock"]["status"], "RUNNING");
    assert_eq!(before["view"]["clock"]["active"]["kind"], "PLANNING");
    let spent = 600_000 - planning_ms(&before, "hero_arien");
    assert!(
        (0..2_000).contains(&spent),
        "gastou {spent} ms antes de parar"
    );
    assert_eq!(dir.meta(&id)["clock"]["status"], "RUNNING");
    assert!(
        dir.log(&id)
            .iter()
            .any(|r| r["type"] == "clock" && r["event"] == "STARTED"),
        "o início do relógio vai para o log"
    );
    for player in table.iter_mut() {
        let conn = player.conn;
        player.tx.send(Cmd::Leave { conn }).await.unwrap();
        player.sync().await;
    }
    drop(table);

    // O servidor "cai" por 1,5 s e volta: a mesma pasta, outro registro.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = [
        Player::join(&reg2, &id, Seat::Hero(0)).await,
        Player::join(&reg2, &id, Seat::Hero(1)).await,
    ];
    let after = table[0].view().await;
    assert_eq!(after["view"]["clock"]["status"], "RUNNING");
    assert_eq!(after["view"]["clock"]["active"]["kind"], "PLANNING");
    let spent_after = 600_000 - planning_ms(&after, "hero_arien");
    assert!(
        (0..800).contains(&spent_after),
        "o tempo parado foi cobrado: {spent} ms antes, {spent_after} ms depois"
    );
}

/// O prazo vence **sem nenhum comando**: as escolhas automáticas entram no log (`timer_timeout`),
/// o limite de turnos automáticos suspende a partida, e um reinício refaz exatamente isso.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expired_deadline_decides_alone_and_a_restart_redoes_it() {
    let dir = Dir::new("prazo");
    let reg = Registry::new(dir.config()).unwrap();
    let created = reg.create(new_game(config(1, 0, 1))).await.unwrap();
    let id = created.game_id.clone();
    let mut table = ready_table(&reg, &id).await;

    let start = Instant::now();
    let suspended = loop {
        let view = table[0].view().await;
        if view["view"]["clock"]["status"] == "SUSPENDED_FOR_INACTIVITY" {
            break view;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "a partida não suspendeu: {}",
            view["view"]["clock"]
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let records = dir.log(&id);
    let timeouts = records
        .iter()
        .filter(|r| r["type"] == "timer_timeout")
        .count();
    assert!(
        timeouts >= 2,
        "as decisões automáticas estão no log: {timeouts}"
    );
    assert!(
        records
            .iter()
            .any(|r| r["type"] == "clock" && r["event"] == "SUSPENDED"),
        "a suspensão está no log"
    );
    let theirs = table[1].view().await;
    for player in table.iter_mut() {
        let conn = player.conn;
        player.tx.send(Cmd::Leave { conn }).await.unwrap();
        player.sync().await;
    }
    drop(table);

    // Reinício: a mesma partida, o mesmo relógio (suspenso), sem decisão nova.
    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = [
        Player::join(&reg2, &id, Seat::Hero(0)).await,
        Player::join(&reg2, &id, Seat::Hero(1)).await,
    ];
    let again = table[0].view().await;
    let again_theirs = table[1].view().await;
    for (a, b) in [(&suspended, &again), (&theirs, &again_theirs)] {
        let (mut a, mut b) = (a.clone(), b.clone());
        for v in [&mut a, &mut b] {
            v["view"]["clock"]["server_now_ms"] = Value::Null;
        }
        assert_eq!(a["view"], b["view"], "o reinício mudou a visão");
        assert_eq!(a["input_request"], b["input_request"]);
    }
    assert_eq!(
        dir.log(&id).len(),
        records.len(),
        "o reinício não gravou nada"
    );
}
