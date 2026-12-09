//! O disco e o rewind (F5), sem rede: o registro de verdade, a tarefa de cada partida e uma pasta
//! de log em `TMPDIR`. "Reiniciar" é abrir um registro novo sobre a mesma pasta: o que o processo
//! antigo tinha na memória não conta, só o que ficou nos arquivos. A morte de verdade (SIGKILL no
//! meio da partida) é a sonda `tools/servidor/matar_e_continuar.py`.

use goa2_server::config::Config;
use goa2_server::live::{Cmd, Out, Seat};
use goa2_server::registry::{CreateError, GameError, HistoryError, NewGame, Registry};
use goa2_server::store::{self, Store};
use serde_json::{Value, json};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// Uma pasta só deste teste, apagada no fim pelo nome exato.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f5-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Dir(dir)
    }

    fn store(&self) -> Store {
        Store {
            replays: self.0.join("replays"),
            games: self.0.join("games"),
        }
    }

    fn config(&self) -> Config {
        Config {
            store: Some(self.store()),
            test_seed: Some(11),
            ..Config::default()
        }
    }

    fn log(&self, id: &str) -> PathBuf {
        self.store().log_path(id)
    }

    /// As linhas do log, como JSON.
    fn lines(&self, id: &str) -> Vec<Value> {
        fs::read_to_string(self.log(id))
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn new_game() -> NewGame {
    NewGame {
        map_name: "forgotten_island".into(),
        red: vec!["Arien".into()],
        blue: vec!["Brogan".into()],
        game_type: goa2::domain::state::GameType::Long,
        cheats_enabled: false,
        player_names: vec![],
        time_control: None,
        bots: Vec::new(),
    }
}

/// Uma conexão ligada à tarefa da partida.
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
        let (out, rx) = mpsc::channel(512);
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

    /// Espera a tarefa terminar tudo o que já está na fila dela (a fila é uma só e em ordem).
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

    async fn leave(mut self) {
        self.tx.send(Cmd::Leave { conn: self.conn }).await.unwrap();
        self.sync().await;
    }

    fn drain(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            match item {
                Out::Text(t) => out.push(serde_json::from_slice(&t).unwrap()),
                Out::Close(code, reason) => out.push(json!({"closed": code, "reason": reason})),
            }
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

/// Os dois jogadores já na mesa.
struct Table {
    id: String,
    arien: Player,
    brogan: Player,
}

impl Table {
    async fn open(reg: &Arc<Registry>, id: &str) -> Table {
        Table {
            id: id.to_string(),
            arien: Player::join(reg, id, Seat::Hero(0)).await,
            brogan: Player::join(reg, id, Seat::Hero(1)).await,
        }
    }

    async fn create(reg: &Arc<Registry>) -> Table {
        let created = reg.create(new_game()).await.expect("cria");
        Table::open(reg, &created.game_id).await
    }

    /// Cada herói joga a primeira carta da mão.
    async fn plan(&mut self) {
        for (player, hero) in [
            (&mut self.arien, "hero_arien"),
            (&mut self.brogan, "hero_brogan"),
        ] {
            let card = first_card(&player.view().await, hero);
            player
                .say(&json!({"type": "COMMIT_CARD", "card_id": card}))
                .await;
            player.sync().await;
            player.drain();
        }
    }

    /// Quem tem um pedido aberto responde com a primeira opção. `false` se ninguém pede nada.
    async fn answer(&mut self) -> bool {
        for player in [&mut self.arien, &mut self.brogan] {
            let view = player.view().await;
            let request = &view["input_request"];
            if request.is_null() {
                continue;
            }
            let pick = request["options"][0]["id"].clone();
            player
                .say(&json!({"type": "SUBMIT_INPUT", "request_id": request["request_id"], "selection": pick}))
                .await;
            player.sync().await;
            let replies = player.drain();
            assert!(
                replies.iter().all(|m| m["type"] != "ERROR"),
                "a resposta foi recusada: {replies:?}"
            );
            return true;
        }
        false
    }

    /// Joga o planejamento e `n` respostas (ou até a vez acabar).
    async fn play(&mut self, n: usize) -> usize {
        self.plan().await;
        let mut done = 0;
        while done < n && self.answer().await {
            done += 1;
        }
        done
    }

    /// As duas visões (e a do espectador) como a mesa as vê agora.
    async fn views(&mut self) -> [Value; 2] {
        [self.arien.view().await, self.brogan.view().await]
    }
}

/// Os caminhos em que dois JSON diferem (para o erro dizer onde, e não despejar a visão inteira).
fn differences(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for key in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                match (x.get(key), y.get(key)) {
                    (Some(p), Some(q)) => differences(p, q, &format!("{path}/{key}"), out),
                    _ => out.push(format!("{path}/{key}: só de um lado")),
                }
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                differences(p, q, &format!("{path}[{i}]"), out);
            }
        }
        _ if a != b => out.push(format!("{path}: {a} != {b}")),
        _ => {}
    }
}

#[track_caller]
fn assert_same(a: &Value, b: &Value, what: &str) {
    let mut out = Vec::new();
    differences(a, b, "", &mut out);
    assert!(out.is_empty(), "{what}: {}", out.join("; "));
}

/// O que um reinício não pode mudar: o tabuleiro, a mão e o pedido aberto (com o `request_id`).
fn essence(update: &Value) -> Value {
    json!({
        "view": update["view"],
        "input_request": update["input_request"],
        "awaiting_input": update["awaiting_input"],
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_gives_back_the_game_the_tokens_and_the_open_request() {
    let dir = Dir::new("restart");
    let reg = Registry::new(dir.config()).unwrap();
    let created = reg.create(new_game()).await.unwrap();
    let (id, tokens) = (created.game_id.clone(), created.player_tokens.clone());
    let mut table = Table::open(&reg, &id).await;
    let played = table.play(2).await;
    assert!(played >= 2, "o primeiro turno tem pedidos para responder");
    let before = table.views().await;
    assert!(
        !before[0]["input_request"].is_null() || !before[1]["input_request"].is_null(),
        "a partida parou com um pedido aberto"
    );
    let lines = dir.lines(&id);
    assert_eq!(lines[0]["type"], "setup");
    assert_eq!(
        lines.len(),
        1 + 2 + played,
        "uma linha por jogada, nada mais"
    );
    drop(table);

    // Reinício: outro registro, mesma pasta. Os tokens valem sem a partida estar na memória.
    let reg2 = Registry::new(dir.config()).unwrap();
    for (i, (hero, token)) in tokens.iter().enumerate() {
        assert_eq!(
            reg2.resolve_token(token),
            Some((id.clone(), Seat::Hero(i as u8))),
            "{hero}"
        );
    }
    assert_eq!(
        reg2.resolve_token(&created.spectator_token),
        Some((id.clone(), Seat::Spectator))
    );
    assert_eq!(reg2.spectator_token(&id), Some(created.spectator_token));
    let mut table = Table::open(&reg2, &id).await;
    let after = table.views().await;
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(essence(a), essence(b));
    }

    // E a partida continua de onde parou, gravando no mesmo log.
    assert!(table.answer().await);
    assert_eq!(dir.lines(&id).len(), lines.len() + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_half_written_last_line_is_dropped_when_the_game_comes_back() {
    let dir = Dir::new("tail");
    let reg = Registry::new(dir.config()).unwrap();
    let mut table = Table::create(&reg).await;
    table.play(2).await;
    let id = table.id.clone();
    let before = table.views().await;
    drop(table);
    // O processo morreu no meio da escrita de uma linha.
    let mut text = fs::read_to_string(dir.log(&id)).unwrap();
    let whole = text.lines().count();
    text.push_str(r#"{"type":"input","r":1,"t":1,"hero":"hero_ar"#);
    fs::write(dir.log(&id), text).unwrap();

    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let after = table.views().await;
    assert_eq!(essence(&before[0]), essence(&after[0]));
    assert_eq!(
        dir.lines(&id).len(),
        whole,
        "a linha pela metade saiu do arquivo"
    );
    assert!(table.answer().await, "e a partida continua");
    assert_eq!(dir.lines(&id).len(), whole + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_that_cannot_be_replayed_marks_only_that_game() {
    let dir = Dir::new("broken");
    let reg = Registry::new(dir.config()).unwrap();
    let broken = reg.create(new_game()).await.unwrap().game_id;
    let fine = reg.create(new_game()).await.unwrap().game_id;
    assert_ne!(broken, fine);
    drop(reg);
    // Regras de outra versão: o log não se refaz igual (ticket 09).
    let text = fs::read_to_string(dir.log(&broken)).unwrap();
    fs::write(
        dir.log(&broken),
        text.replace("\"rules_version\":12", "\"rules_version\":11"),
    )
    .unwrap();

    let reg2 = Registry::new(dir.config()).unwrap();
    match reg2.game(&broken).await {
        Err(GameError::Unrecoverable(why)) => assert!(why.contains("version 11"), "{why}"),
        other => panic!("{other:?}"),
    }
    // Continua marcada, sem refazer de novo, e a outra partida segue.
    assert!(matches!(
        reg2.game(&broken).await,
        Err(GameError::Unrecoverable(_))
    ));
    let mut table = Table::open(&reg2, &fine).await;
    assert!(table.play(1).await >= 1);
    assert!(reg2.create(new_game()).await.is_ok());
    assert!(matches!(
        reg2.history(&broken, Seat::Spectator).await,
        Err(HistoryError::Game(GameError::Unrecoverable(_)))
    ));
    assert_eq!(
        reg2.game("naoexiste").await.err(),
        Some(GameError::NotFound)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn at_the_ceiling_the_longest_idle_game_leaves_memory_and_comes_back() {
    let dir = Dir::new("cap");
    let reg = Registry::new(Config {
        max_games: Some(2),
        test_seed: None,
        ..dir.config()
    })
    .unwrap();
    let mut a = Table::create(&reg).await;
    a.play(2).await;
    let a_id = a.id.clone();
    let a_before = a.views().await;
    let Table { arien, brogan, .. } = a;
    arien.leave().await;
    brogan.leave().await;
    tokio::time::sleep(Duration::from_millis(20)).await;

    let mut b = Table::create(&reg).await;
    b.play(1).await;
    let b_id = b.id.clone();
    // Cheio (a e b) e b tem conexão: só a pode sair, e sai.
    let mut c = Table::create(&reg).await;
    // A voltou do nada? Não: foi para o disco para dar lugar a c.
    let b_views = b.views().await;
    let c_views = c.views().await;
    assert!(!c_views[0]["view"].is_null() && !b_views[0]["view"].is_null());

    // Todas as partidas na memória têm conexão: ninguém sai, a criação recebe 503 e a volta de a
    // também.
    assert_eq!(reg.create(new_game()).await.err(), Some(CreateError::Full));
    assert_eq!(reg.game(&a_id).await.err(), Some(GameError::Busy));

    // b larga a mesa: a volta de a tira b da memória, e a vem do log igual ao que era.
    let Table { arien, brogan, .. } = b;
    arien.leave().await;
    brogan.leave().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let mut a = Table::open(&reg, &a_id).await;
    let a_after = a.views().await;
    assert_eq!(essence(&a_before[0]), essence(&a_after[0]));
    assert_eq!(essence(&a_before[1]), essence(&a_after[1]));
    // b também volta quando for chamada (c e a têm conexão: agora é a vez de ninguém sair).
    assert_eq!(reg.game(&b_id).await.err(), Some(GameError::Busy));
}

/// `OVERRIDE_*` entre as mensagens recebidas.
fn overrides(msgs: &[Value]) -> Vec<&Value> {
    msgs.iter()
        .filter(|m| {
            m["type"]
                .as_str()
                .is_some_and(|t| t.starts_with("OVERRIDE_"))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewind_vote_goes_back_to_the_log_position_and_the_log_is_never_cut() {
    let dir = Dir::new("rewind");
    let reg = Registry::new(dir.config()).unwrap();
    let mut table = Table::create(&reg).await;
    let id = table.id.clone();
    table.plan().await;
    // A visão depois de cada decisão (0 = nenhuma decisão ainda não existe: a visão com as duas
    // jogadas é a de `to` = 2).
    let mut snapshots = vec![(2usize, essence(&table.arien.view().await)["view"].clone())];
    for _ in 0..3 {
        assert!(table.answer().await);
        let n = snapshots.last().unwrap().0 + 1;
        snapshots.push((n, essence(&table.arien.view().await)["view"].clone()));
    }
    let (to, expected) = snapshots[1].clone();
    assert_eq!(to, 3);
    table.arien.drain();
    table.brogan.drain();
    let raw_before = dir.lines(&id).len();

    // Proposta de Arien: Brogan vê a proposta e vota. `to` fora da faixa é recusado antes.
    table
        .arien
        .say(&json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 99}))
        .await;
    table.arien.sync().await;
    let refused = table.arien.drain();
    assert_eq!(refused[0]["type"], "ERROR");
    assert!(
        refused[0]["detail"]
            .as_str()
            .unwrap()
            .contains("out of range")
    );
    table
        .arien
        .say(&json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": to}))
        .await;
    table.arien.sync().await;
    let proposed = table.brogan.drain();
    let proposal = overrides(&proposed)[0].clone();
    assert_eq!(proposal["type"], "OVERRIDE_PROPOSED");
    assert_eq!(proposal["threshold"], 2);
    assert_eq!(proposal["tally"], json!({"yes": ["hero_arien"], "no": []}));
    let pid = proposal["proposal_id"].as_str().unwrap().to_string();
    table.arien.drain();
    // Outra proposta enquanto esta está aberta.
    table
        .brogan
        .say(&json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 1}))
        .await;
    table.brogan.sync().await;
    assert!(
        table.brogan.drain()[0]["detail"]
            .as_str()
            .unwrap()
            .contains("already open")
    );
    // Quem não propôs não cancela.
    table
        .brogan
        .say(&json!({"type": "CANCEL_OVERRIDE", "proposal_id": pid}))
        .await;
    table.brogan.sync().await;
    assert!(
        table.brogan.drain()[0]["detail"]
            .as_str()
            .unwrap()
            .contains("Only the proposer")
    );
    // O voto que faltava aprova.
    table
        .brogan
        .say(&json!({"type": "VOTE_OVERRIDE", "proposal_id": pid, "approve": true}))
        .await;
    table.brogan.sync().await;
    let mine = table.brogan.drain();
    let theirs = table.arien.drain();
    for (msgs, own) in [(&mine, false), (&theirs, true)] {
        let ov = overrides(msgs);
        assert_eq!(ov.len(), 1, "{msgs:?}");
        assert_eq!(ov[0]["type"], "OVERRIDE_RESOLVED");
        assert_eq!(ov[0]["outcome"], "applied");
        assert_eq!(
            ov[0]["tally"],
            json!({"yes": ["hero_arien", "hero_brogan"], "no": []})
        );
        // Depois do resultado, o estado novo, sem eventos.
        let update = msgs.iter().rfind(|m| m["type"] == "STATE_UPDATE").unwrap();
        assert!(
            update["events"].as_array().is_none_or(Vec::is_empty),
            "{update}"
        );
        if own {
            assert_same(&update["view"], &expected, "a visão voltou ao ponto do log");
        }
    }
    // O log só cresceu: a linha do rewind está no fim e mais nada foi cortado.
    let lines = dir.lines(&id);
    assert_eq!(lines.len(), raw_before + 1);
    let last = lines.last().unwrap();
    assert_eq!(last["type"], "ov_rewind");
    assert_eq!(last["to"], to);
    assert_eq!(last["hero"], "hero_arien");
    assert_eq!(last["voters"], json!(["hero_arien", "hero_brogan"]));

    // O histórico lê do log: as decisões depois do alvo estão mortas, o rewind não.
    let history = reg.history(&id, Seat::Hero(0)).await.unwrap();
    assert_eq!(history["total"], raw_before - 1 + 1);
    let entries = history["decisions"].as_array().unwrap();
    assert_eq!(entries.last().unwrap()["type"], "ov_rewind");
    assert_eq!(entries.last().unwrap()["superseded"], false);
    assert_eq!(entries[3]["superseded"], true, "{history}");
    assert_eq!(entries[2]["superseded"], false);
    assert!(entries[0]["label"].as_str().unwrap().contains("committed"));

    // O pedido aberto é novo (o id não repete o de antes do rewind) e a partida continua.
    let after = table.arien.view().await;
    let open = table.brogan.view().await;
    let request = if after["input_request"].is_null() {
        open["input_request"].clone()
    } else {
        after["input_request"].clone()
    };
    assert!(!request.is_null());
    assert!(table.answer().await);

    // E um reinício depois do rewind refaz a mesma partida.
    let (a, b) = (table.arien.view().await, table.brogan.view().await);
    drop(table);
    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let [a2, b2] = table.views().await;
    assert_eq!(essence(&a), essence(&a2));
    assert_eq!(essence(&b), essence(&b2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewind_can_be_rejected_cancelled_or_expire() {
    let dir = Dir::new("votes");
    let reg = Registry::new(Config {
        override_timeout: Duration::from_millis(300),
        ..dir.config()
    })
    .unwrap();
    let mut table = Table::create(&reg).await;
    let id = table.id.clone();
    table.play(2).await;
    let raw = dir.lines(&id).len();
    table.arien.drain();
    table.brogan.drain();

    let propose = |to: usize| json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": to});
    // Voto contra com dois eleitores: recusada na hora, o jogo não muda.
    let before = essence(&table.arien.view().await);
    table.arien.say(&propose(2)).await;
    table.arien.sync().await;
    let proposed = table.brogan.drain();
    let pid = overrides(&proposed)[0]["proposal_id"]
        .as_str()
        .unwrap()
        .to_string();
    table
        .brogan
        .say(&json!({"type": "VOTE_OVERRIDE", "proposal_id": pid, "approve": false}))
        .await;
    table.brogan.sync().await;
    let resolved = table.arien.drain();
    let ov = overrides(&resolved);
    assert_eq!(ov.last().unwrap()["outcome"], "rejected");
    assert!(ov.last().unwrap().get("reason").is_none());
    assert_eq!(essence(&table.arien.view().await), before);

    // Quem propôs cancela.
    table.brogan.drain();
    table.arien.say(&propose(2)).await;
    table.arien.sync().await;
    let proposed = table.brogan.drain();
    let pid = overrides(&proposed)[0]["proposal_id"]
        .as_str()
        .unwrap()
        .to_string();
    table
        .arien
        .say(&json!({"type": "CANCEL_OVERRIDE", "proposal_id": pid}))
        .await;
    table.arien.sync().await;
    let msgs = table.brogan.drain();
    assert_eq!(overrides(&msgs).last().unwrap()["outcome"], "cancelled");
    // Proposta que já fechou não recebe voto.
    table
        .brogan
        .say(&json!({"type": "VOTE_OVERRIDE", "proposal_id": pid, "approve": true}))
        .await;
    table.brogan.sync().await;
    assert!(
        table.brogan.drain()[0]["detail"]
            .as_str()
            .unwrap()
            .contains("No matching open proposal")
    );

    // Sem votos até o prazo: expira.
    table.arien.drain();
    table.arien.say(&propose(2)).await;
    table.arien.sync().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    table.brogan.sync().await;
    let msgs = table.brogan.drain();
    let ov = overrides(&msgs);
    assert_eq!(ov.last().unwrap()["outcome"], "expired", "{msgs:?}");
    // Nada disso mexeu no log; e uma operação que não existe é recusada com o texto do Python.
    assert_eq!(dir.lines(&id).len(), raw);
    table
        .arien
        .say(&json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "x", "args": {}}))
        .await;
    table.arien.sync().await;
    let refused = table.arien.drain();
    let error = refused.iter().find(|m| m["type"] == "ERROR").unwrap();
    assert_eq!(error["detail"], "Unknown override op 'x'");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_log_the_rewind_is_rejected_with_no_replay_and_nothing_is_written() {
    let dir = Dir::new("nolog");
    let reg = Registry::new(Config {
        store: None,
        test_seed: Some(11),
        ..Config::default()
    })
    .unwrap();
    let mut table = Table::create(&reg).await;
    table.play(2).await;
    let before = essence(&table.arien.view().await);
    table.arien.drain();
    table.brogan.drain();
    table
        .arien
        .say(&json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 1}))
        .await;
    table.arien.sync().await;
    let proposed = table.brogan.drain();
    let pid = overrides(&proposed)[0]["proposal_id"]
        .as_str()
        .unwrap()
        .to_string();
    table
        .brogan
        .say(&json!({"type": "VOTE_OVERRIDE", "proposal_id": pid, "approve": true}))
        .await;
    table.brogan.sync().await;
    let msgs = table.arien.drain();
    let last = overrides(&msgs).last().cloned().unwrap().clone();
    assert_eq!(last["outcome"], "rejected");
    assert_eq!(last["reason"]["code"], "no_replay");
    assert_eq!(essence(&table.arien.view().await), before);
    // O histórico, sem log, é uma lista vazia, e não há arquivo nenhum.
    let history = reg.history(&table.id, Seat::Spectator).await.unwrap();
    assert_eq!(history, json!({"total": 0, "decisions": []}));
    assert!(!dir.0.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_history_label_hides_a_card_that_is_still_secret_to_the_viewer() {
    let dir = Dir::new("labels");
    let reg = Registry::new(dir.config()).unwrap();
    let mut table = Table::create(&reg).await;
    let id = table.id.clone();
    // Só Arien jogou a carta: Brogan ainda não deve ler o nome dela.
    let card = first_card(&table.arien.view().await, "hero_arien");
    table
        .arien
        .say(&json!({"type": "COMMIT_CARD", "card_id": card}))
        .await;
    table.arien.sync().await;
    let mine = reg.history(&id, Seat::Hero(0)).await.unwrap();
    let theirs = reg.history(&id, Seat::Hero(1)).await.unwrap();
    let watching = reg.history(&id, Seat::Spectator).await.unwrap();
    assert!(
        !mine["decisions"][0]["label"]
            .as_str()
            .unwrap()
            .contains("a card")
    );
    for seen in [&theirs, &watching] {
        assert_eq!(seen["decisions"][0]["label"], "hero_arien committed a card");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_log_stops_taking_moves_but_the_game_still_comes_back() {
    let dir = Dir::new("cap-log");
    let config = Config {
        max_log_records: Some(4),
        ..dir.config()
    };
    let reg = Registry::new(config.clone()).unwrap();
    let mut table = Table::create(&reg).await;
    let id = table.id.clone();
    table.plan().await;
    assert!(table.answer().await);
    assert!(table.answer().await, "4 registros: o teto ainda não passou");
    // O quinto lance é recusado, com o motivo, e nada é gravado.
    let view = table.arien.view().await;
    let owner = if view["input_request"].is_null() {
        &mut table.brogan
    } else {
        &mut table.arien
    };
    let view = owner.view().await;
    let request = &view["input_request"];
    let pick = request["options"][0]["id"].clone();
    owner
        .say(&json!({"type": "SUBMIT_INPUT", "request_id": request["request_id"], "selection": pick}))
        .await;
    owner.sync().await;
    let replies = owner.drain();
    assert_eq!(replies[0]["type"], "ERROR");
    assert!(
        replies[0]["detail"]
            .as_str()
            .unwrap()
            .contains("log is full")
    );
    assert_eq!(dir.lines(&id).len(), 1 + 4);
    let before = essence(&owner.view().await);
    drop(table);
    // Cheio não é quebrado: volta do log como estava.
    let reg2 = Registry::new(config).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let after = table.views().await;
    assert!(after.iter().any(|v| essence(v) == before));
}

/// Tira (ou devolve) a permissão de escrita, como um disco cheio ou uma pasta de outro dono.
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// O Python cria a partida mesmo com o disco sem escrita (o save falha em silêncio e a criação
/// responde 201); o Rust respondia 500. Agora a partida nasce só na memória e, quando o disco
/// volta, a primeira gravação escreve o cabeçalho e as jogadas que esperavam, na ordem.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_game_created_on_an_unwritable_disk_plays_and_catches_up_when_the_disk_returns() {
    let dir = Dir::new("disk-fault-create");
    let reg = Registry::new(dir.config()).unwrap();
    let store = dir.store();
    for sub in [&store.games, &store.replays] {
        fs::create_dir_all(sub).unwrap();
        set_mode(sub, 0o555);
    }
    let mut table = Table::create(&reg).await;
    let id = table.id.clone();
    table.plan().await;
    assert!(table.answer().await);
    assert!(!dir.log(&id).exists(), "nada chegou ao disco");
    assert!(
        reg.resolve_token(&reg.spectator_token(&id).unwrap())
            .is_some(),
        "a partida vale na memória"
    );
    for sub in [&store.games, &store.replays] {
        set_mode(sub, 0o755);
    }
    assert!(table.answer().await);
    let lines = dir.lines(&id);
    assert_eq!(lines[0]["type"], "setup");
    assert_eq!(
        lines.len(),
        1 + 2 + 2,
        "cabeçalho, 2 escolhas e 2 respostas"
    );
    let before = table.views().await;
    drop(table);

    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let after = table.views().await;
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(essence(a), essence(b));
    }
}

/// O mesmo com a partida já gravada: a linha que o disco recusou espera e sai antes da seguinte.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_the_disk_refused_is_written_before_the_next_one_when_it_returns() {
    let dir = Dir::new("disk-fault-append");
    let reg = Registry::new(dir.config()).unwrap();
    let mut table = Table::create(&reg).await;
    let id = table.id.clone();
    table.plan().await;
    let written = dir.lines(&id).len();
    set_mode(&dir.log(&id), 0o444);
    assert!(table.answer().await);
    assert_eq!(dir.lines(&id).len(), written, "o disco recusou a jogada");
    set_mode(&dir.log(&id), 0o644);
    assert!(table.answer().await);
    assert_eq!(dir.lines(&id).len(), written + 2);
    let before = table.views().await;
    drop(table);

    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let after = table.views().await;
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(essence(a), essence(b));
    }
}

/// Dois contra dois, com trapaças: o pré-jogo precisa de companheiro de time e de `cheats_enabled`.
fn new_game_2v2() -> NewGame {
    NewGame {
        map_name: "forgotten_island".into(),
        red: vec!["Arien".into(), "Rowenna".into()],
        blue: vec!["Brogan".into(), "Misa".into()],
        game_type: goa2::domain::state::GameType::Long,
        cheats_enabled: true,
        player_names: vec![],
        time_control: None,
        bots: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pregame_moves_are_logged_and_a_restart_and_a_rewind_redo_them() {
    let dir = Dir::new("pregame");
    let reg = Registry::new(dir.config()).unwrap();
    let id = reg.create(new_game_2v2()).await.unwrap().game_id;
    let mut arien = Player::join(&reg, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg, &id, Seat::Hero(1)).await;
    assert_eq!(arien.view().await["view"]["cheats_enabled"], true);

    // Decisão 1: Arien muda de casa.
    let first = arien.view().await;
    let destination = first["view"]["starting_position"]["destinations"][0].clone();
    arien
        .say(&json!({"type": "STARTING_POSITION", "op": "move", "destination": destination}))
        .await;
    arien.sync().await;
    assert_eq!(arien.drain()[0]["type"], "STARTING_POSITION_UPDATED");
    let after_move = arien.view().await;
    assert_ne!(first["view"], after_move["view"]);

    // Pedir a troca não é decisão: o pedido aparece para os dois e não entra no log.
    arien
        .say(&json!({"type": "STARTING_POSITION", "op": "request_swap", "target": "hero_rowenna"}))
        .await;
    arien.sync().await;
    let asked = rowenna.view().await;
    let requests = asked["view"]["starting_position"]["requests"]
        .as_array()
        .unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["from"], "hero_arien");
    assert_eq!(requests[0]["to"], "hero_rowenna");
    assert_eq!(dir.lines(&id).len(), 2, "o setup e o movimento, nada mais");

    // Decisão 2: Rowenna aceita, e a troca vai para o log com o formato do Python.
    let request_id = requests[0]["id"].clone();
    rowenna
        .say(&json!({"type": "STARTING_POSITION", "op": "respond_swap",
                     "request_id": request_id, "accept": true}))
        .await;
    rowenna.sync().await;
    assert_eq!(rowenna.drain()[0]["type"], "STARTING_POSITION_UPDATED");
    let after_swap = arien.view().await;
    assert!(
        after_swap["view"]["starting_position"]["requests"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Decisão 3: a trapaça; 4 a 7: confirmar, desconfirmar, confirmar de novo e terminar.
    arien.drain();
    arien
        .say(&json!({"type": "CHEATS_GOLD", "hero_id": "hero_brogan", "amount": 3}))
        .await;
    arien.sync().await;
    let cheated = arien.drain();
    assert_eq!(cheated[0]["type"], "ACTION_RESULT");
    assert!(cheated[0].get("awaiting_input").is_none());
    let card = first_card(&arien.view().await, "hero_arien");
    for message in [
        json!({"type": "COMMIT_CARD", "card_id": card}),
        json!({"type": "UNCOMMIT_CARD"}),
        json!({"type": "COMMIT_CARD", "card_id": card}),
        json!({"type": "FINISH_PLANNING"}),
    ] {
        arien.say(&message).await;
        arien.sync().await;
        let replies = arien.drain();
        assert_eq!(
            replies[0]["type"], "ACTION_RESULT",
            "{message}: {replies:?}"
        );
    }
    let lines = dir.lines(&id);
    let types: Vec<&str> = lines.iter().map(|l| l["type"].as_str().unwrap()).collect();
    assert_eq!(
        types,
        [
            "setup",
            "starting_position",
            "starting_position",
            "cheat_gold",
            "commit",
            "uncommit",
            "commit",
            "finish_planning"
        ]
    );
    assert_eq!(lines[1]["sel"], json!({"destination": destination}));
    assert_eq!(lines[2]["sel"], json!({"swap_with": "hero_rowenna"}));
    assert_eq!(lines[2]["hero"], "hero_arien", "quem pediu a troca");
    assert_eq!(lines[3]["hero"], "hero_brogan");
    assert_eq!(lines[3]["amount"], 3);
    let last = arien.view().await;
    drop((arien, rowenna));

    // Reinício: o log refaz a partida igual (posições, ouro, carta jogada).
    let reg2 = Registry::new(dir.config()).unwrap();
    let mut arien = Player::join(&reg2, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg2, &id, Seat::Hero(1)).await;
    assert_same(&essence(&last), &essence(&arien.view().await), "reinício");

    // Rewind para depois da troca (decisão 2): a visão volta ao que era, sem a trapaça nem a carta.
    arien.drain();
    rowenna.drain();
    arien
        .say(&json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 2}))
        .await;
    arien.sync().await;
    let proposal = rowenna
        .drain()
        .iter()
        .find(|m| m["type"] == "OVERRIDE_PROPOSED")
        .cloned()
        .unwrap();
    rowenna
        .say(
            &json!({"type": "VOTE_OVERRIDE", "proposal_id": proposal["proposal_id"],
                     "approve": true}),
        )
        .await;
    rowenna.sync().await;
    let rewound = arien.view().await;
    assert_same(
        &rewound["view"],
        &after_swap["view"],
        "a visão voltou ao ponto do log",
    );

    // E o pré-jogo volta a valer: Arien não confirmou, então ainda pode mudar de casa.
    let again = rewound["view"]["starting_position"]["destinations"][0].clone();
    arien.drain();
    arien
        .say(&json!({"type": "STARTING_POSITION", "op": "move", "destination": again}))
        .await;
    arien.sync().await;
    assert_eq!(arien.drain()[0]["type"], "STARTING_POSITION_UPDATED");
    let lines = dir.lines(&id);
    assert_eq!(lines.last().unwrap()["type"], "starting_position");
    assert_eq!(lines[lines.len() - 2]["type"], "ov_rewind");

    // Mais um reinício, agora com o rewind no log: a mesma partida.
    let (a, b) = (arien.view().await, rowenna.view().await);
    drop((arien, rowenna));
    let reg3 = Registry::new(dir.config()).unwrap();
    let mut arien = Player::join(&reg3, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg3, &id, Seat::Hero(1)).await;
    assert_same(
        &essence(&a),
        &essence(&arien.view().await),
        "segundo reinício",
    );
    assert_same(
        &essence(&b),
        &essence(&rowenna.view().await),
        "segundo reinício",
    );
}

/// Os pedidos de troca pendentes de quem a visão mostra.
fn swap_requests(update: &Value) -> Vec<Value> {
    update["view"]["starting_position"]["requests"]
        .as_array()
        .expect("requests")
        .clone()
}

impl Player {
    /// Manda um `STARTING_POSITION` e espera a resposta (que tem de ser a de sucesso).
    async fn position(&mut self, message: Value) {
        self.drain();
        self.say(&message).await;
        self.sync().await;
        let replies = self.drain();
        assert_eq!(
            replies[0]["type"], "STARTING_POSITION_UPDATED",
            "{message}: {replies:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_swap_requests_survive_a_restart_and_ids_never_repeat() {
    let dir = Dir::new("swaps");
    let reg = Registry::new(dir.config()).unwrap();
    let id = reg.create(new_game_2v2()).await.unwrap().game_id;
    let meta_path = dir.store().meta_path(&id);
    let mut arien = Player::join(&reg, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg, &id, Seat::Hero(1)).await;
    // Sem troca nenhuma o `meta.json` é o de sempre: sem custo para quem não usa.
    assert!(
        !fs::read_to_string(&meta_path).unwrap().contains("swaps"),
        "a chave só aparece quando alguém pede uma troca"
    );

    // Arien pede a troca com Rowenna: o pedido vai para o disco.
    arien
        .position(
            json!({"type": "STARTING_POSITION", "op": "request_swap", "target": "hero_rowenna"}),
        )
        .await;
    let first = swap_requests(&rowenna.view().await);
    assert_eq!(first.len(), 1);
    let saved = store::Meta::read(&meta_path)
        .unwrap()
        .swaps
        .expect("gravado");
    assert_eq!(saved.issued, 1);
    assert_eq!(saved.requests.len(), 1);
    assert_eq!(first[0]["id"], saved.requests[0].id);
    assert_eq!(dir.lines(&id).len(), 1, "pedir não vai para o log");
    drop((arien, rowenna));

    // Reinício (um registro novo na mesma pasta): o pedido volta, com o mesmo id, nas duas visões.
    let reg = Registry::new(dir.config()).unwrap();
    let mut arien = Player::join(&reg, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg, &id, Seat::Hero(1)).await;
    assert_eq!(swap_requests(&rowenna.view().await), first);
    assert_eq!(swap_requests(&arien.view().await), first);
    // Rowenna aceita com o id de antes do reinício: a troca acontece e entra no log.
    rowenna
        .position(json!({"type": "STARTING_POSITION", "op": "respond_swap",
                         "request_id": first[0]["id"], "accept": true}))
        .await;
    assert_eq!(dir.lines(&id).last().unwrap()["type"], "starting_position");
    assert!(swap_requests(&arien.view().await).is_empty());
    // O contador fica: sem pedido pendente, `issued` continua em 1.
    let saved = store::Meta::read(&meta_path)
        .unwrap()
        .swaps
        .expect("gravado");
    assert_eq!((saved.issued, saved.requests.len()), (1, 0));
    // O pedido seguinte (depois do reinício) tem outro id: um id velho nunca casa com um novo.
    arien
        .position(
            json!({"type": "STARTING_POSITION", "op": "request_swap", "target": "hero_rowenna"}),
        )
        .await;
    let second = swap_requests(&rowenna.view().await);
    assert_eq!(second.len(), 1);
    assert_ne!(second[0]["id"], first[0]["id"]);
    // Cancelado, o pedido some do disco.
    arien
        .position(json!({"type": "STARTING_POSITION", "op": "cancel"}))
        .await;
    let saved = store::Meta::read(&meta_path).unwrap().swaps.unwrap();
    assert!(saved.requests.is_empty());
    // Mais um pedido, e Rowenna confirma a carta: o pedido some (como no Python) e o disco acompanha.
    arien
        .position(
            json!({"type": "STARTING_POSITION", "op": "request_swap", "target": "hero_rowenna"}),
        )
        .await;
    let third = swap_requests(&rowenna.view().await);
    assert_eq!(third.len(), 1);
    assert_ne!(third[0]["id"], second[0]["id"]);
    let pending = store::Meta::read(&meta_path).unwrap();
    let card = first_card(&rowenna.view().await, "hero_rowenna");
    rowenna
        .say(&json!({"type": "COMMIT_CARD", "card_id": card}))
        .await;
    rowenna.sync().await;
    assert!(swap_requests(&arien.view().await).is_empty());
    let saved = store::Meta::read(&meta_path).unwrap().swaps.unwrap();
    assert!(saved.requests.is_empty());
    drop((arien, rowenna));

    // A queda entre a jogada e a gravação do `meta.json`: o disco ainda tem o pedido de quem já
    // confirmou a carta. Ao voltar, o pedido não vale (os dois têm de estar sem carta).
    pending.write(&meta_path).unwrap();
    let reg = Registry::new(dir.config()).unwrap();
    let mut arien = Player::join(&reg, &id, Seat::Hero(0)).await;
    assert!(swap_requests(&arien.view().await).is_empty());
}

fn gold(update: &Value, hero: &str) -> i64 {
    update["view"]["teams"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|t| t["heroes"].as_array().unwrap())
        .find(|h| h["id"] == hero)
        .unwrap()["gold"]
        .as_i64()
        .unwrap()
}

/// A proposta de Arien que Brogan aprova; devolve o que Arien recebeu depois do voto.
async fn approved(table: &mut Table, proposal: &Value) -> Vec<Value> {
    table.arien.say(proposal).await;
    table.arien.sync().await;
    let proposed = table.brogan.drain();
    let pid = overrides(&proposed)[0]["proposal_id"]
        .as_str()
        .unwrap_or_else(|| panic!("sem proposta: {proposed:?}"))
        .to_string();
    table.arien.drain();
    table
        .brogan
        .say(&json!({"type": "VOTE_OVERRIDE", "proposal_id": pid, "approve": true}))
        .await;
    table.brogan.sync().await;
    table.brogan.drain();
    table.arien.drain()
}

/// F7: um `patch` aprovado vai para o log como `ov_patch` (com a operação e os argumentos de como
/// vieram), e um reinício e dois rewinds o refazem: o que o rewind deixa antes dele o mantém, o
/// que o corta o desfaz, e a linha continua no log (só marcada como substituída no histórico).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_patch_is_logged_and_a_restart_and_a_rewind_redo_it() {
    let dir = Dir::new("patch");
    let reg = Registry::new(dir.config()).unwrap();
    let mut table = Table::create(&reg).await;
    let id = table.id.clone();
    table.plan().await;
    let initial = gold(&table.arien.view().await, "hero_brogan");
    let seen = approved(
        &mut table,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold",
                "args": {"hero_id": "hero_brogan", "value": "13"}}),
    )
    .await;
    assert_eq!(overrides(&seen)[0]["outcome"], "applied", "{seen:?}");
    let patched = table.arien.view().await;
    assert_eq!(gold(&patched, "hero_brogan"), 13);
    assert_ne!(initial, 13);
    let line = dir.lines(&id).pop().unwrap();
    assert_eq!(line["type"], "ov_patch");
    assert_eq!(line["op"], "set_gold");
    assert_eq!(
        line["args"],
        json!({"hero_id": "hero_brogan", "value": "13"})
    );
    assert_eq!(line["hero"], "hero_arien");
    assert_eq!(line["voters"], json!(["hero_arien", "hero_brogan"]));
    let history = reg.history(&id, Seat::Hero(0)).await.unwrap();
    let last = history["decisions"].as_array().unwrap().last().unwrap();
    assert_eq!(last["type"], "ov_patch");
    assert_eq!(last["label"], "Override: Set hero_brogan gold to 13");

    // Uma jogada depois, e um reinício: a mesma partida.
    assert!(table.answer().await);
    let (a, b) = (table.arien.view().await, table.brogan.view().await);
    drop(table);
    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let [a2, b2] = table.views().await;
    assert_eq!(essence(&a), essence(&a2));
    assert_eq!(essence(&b), essence(&b2));
    assert_eq!(gold(&a2, "hero_brogan"), 13);

    // Rewind para depois do patch (3 decisões: duas cartas e o patch): o ouro fica.
    approved(
        &mut table,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 3}),
    )
    .await;
    assert_eq!(gold(&table.arien.view().await, "hero_brogan"), 13);
    // Rewind para antes dele: o ouro volta, e o `ov_patch` segue no log.
    approved(
        &mut table,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 2}),
    )
    .await;
    let rewound = table.arien.view().await;
    assert_eq!(gold(&rewound, "hero_brogan"), initial);
    assert!(
        dir.lines(&id).iter().any(|l| l["type"] == "ov_patch"),
        "o log nunca é cortado"
    );
    let history = reg2.history(&id, Seat::Hero(0)).await.unwrap();
    let entries = history["decisions"].as_array().unwrap();
    assert_eq!(entries[2]["type"], "ov_patch");
    assert_eq!(entries[2]["superseded"], true, "{history}");

    // E um reinício depois dos rewinds refaz a partida igual.
    drop(table);
    let reg3 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg3, &id).await;
    assert_eq!(
        essence(&table.arien.view().await),
        essence(&rewound),
        "o reinício refaz os rewinds depois do patch"
    );
}
