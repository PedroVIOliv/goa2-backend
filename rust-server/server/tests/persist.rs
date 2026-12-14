//! The disk and the rewind (F5), without a network: the real registry, each game's task and a log folder
//! in `TMPDIR`. "Restarting" is opening a new registry over the same folder: what the old
//! process had in memory does not count, only what stayed in the files. A real death (SIGKILL in the
//! middle of the game) is the probe `tools/servidor/matar_e_continuar.py`.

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

/// A folder only for this test, deleted at the end by exact name.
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

    /// The log lines, as JSON.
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

/// A connection bound to the game task.
struct Player {
    tx: mpsc::Sender<Cmd>,
    rx: mpsc::Receiver<Out>,
    conn: u64,
    seat: Seat,
}

impl Player {
    async fn join(reg: &Arc<Registry>, game: &str, seat: Seat) -> Player {
        let tx = reg.game(game).await.expect("the game starts");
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

    /// Waits for the task to finish everything that is already in its queue (the queue is single and in order).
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

    /// The current view (`STATE_UPDATE` of a `GET_VIEW`).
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

/// Both players already at the table.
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
        let created = reg.create(new_game()).await.expect("create");
        Table::open(reg, &created.game_id).await
    }

    /// Each hero plays the first card in the hand.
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

    /// Whoever has an open request answers with the first option. `false` if nobody asks for anything.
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
                "the answer was refused: {replies:?}"
            );
            return true;
        }
        false
    }

    /// Plays planning and `n` answers (or until the turn ends).
    async fn play(&mut self, n: usize) -> usize {
        self.plan().await;
        let mut done = 0;
        while done < n && self.answer().await {
            done += 1;
        }
        done
    }

    /// The two views (and the spectator's) as the table sees them now.
    async fn views(&mut self) -> [Value; 2] {
        [self.arien.view().await, self.brogan.view().await]
    }
}

/// The paths where two JSONs differ (so the error says where, and does not dump the whole view).
fn differences(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for key in x.keys().chain(y.keys().filter(|k| !x.contains_key(*k))) {
                match (x.get(key), y.get(key)) {
                    (Some(p), Some(q)) => differences(p, q, &format!("{path}/{key}"), out),
                    _ => out.push(format!("{path}/{key}: on one side only")),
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

/// What a restart cannot change: the board, the hand and the open request (with the `request_id`).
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
    assert!(played >= 2, "the first turn has requests to answer");
    let before = table.views().await;
    assert!(
        !before[0]["input_request"].is_null() || !before[1]["input_request"].is_null(),
        "the game stopped with an open request"
    );
    let lines = dir.lines(&id);
    assert_eq!(lines[0]["type"], "setup");
    assert_eq!(
        lines.len(),
        1 + 2 + played,
        "one line per move, nothing else"
    );
    drop(table);

    // Restart: another registry, same folder. The tokens are valid without the game being in memory.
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

    // And the game continues from where it stopped, writing to the same log.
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
    // The process died in the middle of writing a line.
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
        "the half-written line left the file"
    );
    assert!(table.answer().await, "and the game goes on");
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
    // A rules version newer than the server plays: the log is refused, not redone with a guess.
    let text = fs::read_to_string(dir.log(&broken)).unwrap();
    fs::write(
        dir.log(&broken),
        text.replace("\"rules_version\":11", "\"rules_version\":12"),
    )
    .unwrap();

    let reg2 = Registry::new(dir.config()).unwrap();
    match reg2.game(&broken).await {
        Err(GameError::Unrecoverable(why)) => assert!(why.contains("version 12"), "{why}"),
        other => panic!("{other:?}"),
    }
    // Stays marked, without redoing again, and the other game goes on.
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
    // Full (a and b) and b has a connection: only a can leave, and it does.
    let mut c = Table::create(&reg).await;
    // Did a come back from nowhere? No: it went to disk to make room for c.
    let b_views = b.views().await;
    let c_views = c.views().await;
    assert!(!c_views[0]["view"].is_null() && !b_views[0]["view"].is_null());

    // All games in memory have a connection: nobody leaves, creation gets 503 and a's return
    // too.
    assert_eq!(reg.create(new_game()).await.err(), Some(CreateError::Full));
    assert_eq!(reg.game(&a_id).await.err(), Some(GameError::Busy));

    // b leaves the table: a's return removes b from memory, and a comes from the log equal to what it was.
    let Table { arien, brogan, .. } = b;
    arien.leave().await;
    brogan.leave().await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let mut a = Table::open(&reg, &a_id).await;
    let a_after = a.views().await;
    assert_eq!(essence(&a_before[0]), essence(&a_after[0]));
    assert_eq!(essence(&a_before[1]), essence(&a_after[1]));
    // b also comes back when called (c and a have a connection: now it is nobody's turn to leave).
    assert_eq!(reg.game(&b_id).await.err(), Some(GameError::Busy));
}

/// `OVERRIDE_*` among the received messages.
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
    // The view after each decision (0 = no decision yet does not exist: the view with the two
    // moves is that of `to` = 2).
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

    // Arien's proposal: Brogan sees the proposal and votes. `to` out of range is refused beforehand.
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
    // Another proposal while this one is open.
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
    // Whoever did not propose does not cancel.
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
    // The missing vote approves.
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
        // After the result, the new state, with no events.
        let update = msgs.iter().rfind(|m| m["type"] == "STATE_UPDATE").unwrap();
        assert!(
            update["events"].as_array().is_none_or(Vec::is_empty),
            "{update}"
        );
        if own {
            assert_same(
                &update["view"],
                &expected,
                "the view went back to the log's point",
            );
        }
    }
    // The log only grew: the rewind line is at the end and nothing else was cut.
    let lines = dir.lines(&id);
    assert_eq!(lines.len(), raw_before + 1);
    let last = lines.last().unwrap();
    assert_eq!(last["type"], "ov_rewind");
    assert_eq!(last["to"], to);
    assert_eq!(last["hero"], "hero_arien");
    assert_eq!(last["voters"], json!(["hero_arien", "hero_brogan"]));

    // The history reads from the log: the decisions after the target are dead, the rewind is not.
    let history = reg.history(&id, Seat::Hero(0)).await.unwrap();
    assert_eq!(history["total"], raw_before - 1 + 1);
    let entries = history["decisions"].as_array().unwrap();
    assert_eq!(entries.last().unwrap()["type"], "ov_rewind");
    assert_eq!(entries.last().unwrap()["superseded"], false);
    assert_eq!(entries[3]["superseded"], true, "{history}");
    assert_eq!(entries[2]["superseded"], false);
    assert!(entries[0]["label"].as_str().unwrap().contains("committed"));

    // The open request is new (the id does not repeat the one from before the rewind) and the game goes on.
    let after = table.arien.view().await;
    let open = table.brogan.view().await;
    let request = if after["input_request"].is_null() {
        open["input_request"].clone()
    } else {
        after["input_request"].clone()
    };
    assert!(!request.is_null());
    assert!(table.answer().await);

    // And a restart after the rewind redoes the same game.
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
    // A vote against with two voters: refused at once, the game does not change.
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

    // Whoever proposed cancels.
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
    // A proposal that already closed receives no vote.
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

    // No votes until the deadline: it expires.
    table.arien.drain();
    table.arien.say(&propose(2)).await;
    table.arien.sync().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    table.brogan.sync().await;
    let msgs = table.brogan.drain();
    let ov = overrides(&msgs);
    assert_eq!(ov.last().unwrap()["outcome"], "expired", "{msgs:?}");
    // None of that touched the log; and an operation that does not exist is refused with Python's text.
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
    // The history, without a log, is an empty list, and there is no file at all.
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
    // Only Arien played the card: Brogan must not yet read its name.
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
    assert!(
        table.answer().await,
        "4 records: the cap has not been passed yet"
    );
    // The fifth move is refused, with the reason, and nothing is written.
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
    // Full is not broken: it comes back from the log as it was.
    let reg2 = Registry::new(config).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let after = table.views().await;
    assert!(after.iter().any(|v| essence(v) == before));
}

/// Removes (or gives back) write permission, like a full disk or a folder from another owner.
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Python creates the game even with a non-writable disk (the save fails silently and creation
/// answers 201); Rust answered 500. Now the game is born only in memory and, when the disk
/// comes back, the first write writes the header and the moves that were waiting, in order.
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
    assert!(!dir.log(&id).exists(), "nothing reached the disk");
    assert!(
        reg.resolve_token(&reg.spectator_token(&id).unwrap())
            .is_some(),
        "the game holds in memory"
    );
    for sub in [&store.games, &store.replays] {
        set_mode(sub, 0o755);
    }
    assert!(table.answer().await);
    let lines = dir.lines(&id);
    assert_eq!(lines[0]["type"], "setup");
    assert_eq!(lines.len(), 1 + 2 + 2, "header, 2 choices and 2 answers");
    let before = table.views().await;
    drop(table);

    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let after = table.views().await;
    for (a, b) in before.iter().zip(&after) {
        assert_eq!(essence(a), essence(b));
    }
}

/// The same with the game already written: the line the disk refused waits and goes out before the next.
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
    assert_eq!(dir.lines(&id).len(), written, "the disk refused the move");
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

/// Two against two, with cheats: the pre-game needs a teammate and `cheats_enabled`.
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

    // Decision 1: Arien changes tile.
    let first = arien.view().await;
    let destination = first["view"]["starting_position"]["destinations"][0].clone();
    arien
        .say(&json!({"type": "STARTING_POSITION", "op": "move", "destination": destination}))
        .await;
    arien.sync().await;
    assert_eq!(arien.drain()[0]["type"], "STARTING_POSITION_UPDATED");
    let after_move = arien.view().await;
    assert_ne!(first["view"], after_move["view"]);

    // Asking for the swap is not a decision: the request shows up for both and does not enter the log.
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
    assert_eq!(
        dir.lines(&id).len(),
        2,
        "the setup and the movement, nothing else"
    );

    // Decision 2: Rowenna accepts, and the swap goes to the log in Python's format.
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

    // Decision 3: the cheat; 4 to 7: confirm, unconfirm, confirm again and finish.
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
    assert_eq!(lines[2]["hero"], "hero_arien", "whoever asked for the swap");
    assert_eq!(lines[3]["hero"], "hero_brogan");
    assert_eq!(lines[3]["amount"], 3);
    let last = arien.view().await;
    drop((arien, rowenna));

    // Restart: the log redoes the game the same (positions, gold, played card).
    let reg2 = Registry::new(dir.config()).unwrap();
    let mut arien = Player::join(&reg2, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg2, &id, Seat::Hero(1)).await;
    assert_same(&essence(&last), &essence(&arien.view().await), "restart");

    // Rewind to after the swap (decision 2): the view goes back to what it was, without the cheat or the card.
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
        "the view went back to the log's point",
    );

    // And the pre-game is valid again: Arien did not confirm, so can still change tile.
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

    // One more restart, now with the rewind in the log: the same game.
    let (a, b) = (arien.view().await, rowenna.view().await);
    drop((arien, rowenna));
    let reg3 = Registry::new(dir.config()).unwrap();
    let mut arien = Player::join(&reg3, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg3, &id, Seat::Hero(1)).await;
    assert_same(
        &essence(&a),
        &essence(&arien.view().await),
        "second restart",
    );
    assert_same(
        &essence(&b),
        &essence(&rowenna.view().await),
        "second restart",
    );
}

/// The pending swap requests of whoever the view shows.
fn swap_requests(update: &Value) -> Vec<Value> {
    update["view"]["starting_position"]["requests"]
        .as_array()
        .expect("requests")
        .clone()
}

impl Player {
    /// Sends a `STARTING_POSITION` and waits for the answer (which must be the success one).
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
    // Without any swap the `meta.json` is the usual one: no cost for whoever does not use it.
    assert!(
        !fs::read_to_string(&meta_path).unwrap().contains("swaps"),
        "the key only shows up when someone asks for a swap"
    );

    // Arien asks for the swap with Rowenna: the request goes to disk.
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
        .expect("recorded");
    assert_eq!(saved.issued, 1);
    assert_eq!(saved.requests.len(), 1);
    assert_eq!(first[0]["id"], saved.requests[0].id);
    assert_eq!(dir.lines(&id).len(), 1, "asking does not go to the log");
    drop((arien, rowenna));

    // Restart (a new registry in the same folder): the request comes back, with the same id, in both views.
    let reg = Registry::new(dir.config()).unwrap();
    let mut arien = Player::join(&reg, &id, Seat::Hero(0)).await;
    let mut rowenna = Player::join(&reg, &id, Seat::Hero(1)).await;
    assert_eq!(swap_requests(&rowenna.view().await), first);
    assert_eq!(swap_requests(&arien.view().await), first);
    // Rowenna accepts with the id from before the restart: the swap happens and enters the log.
    rowenna
        .position(json!({"type": "STARTING_POSITION", "op": "respond_swap",
                         "request_id": first[0]["id"], "accept": true}))
        .await;
    assert_eq!(dir.lines(&id).last().unwrap()["type"], "starting_position");
    assert!(swap_requests(&arien.view().await).is_empty());
    // The counter stays: with no pending request, `issued` stays at 1.
    let saved = store::Meta::read(&meta_path)
        .unwrap()
        .swaps
        .expect("recorded");
    assert_eq!((saved.issued, saved.requests.len()), (1, 0));
    // The next request (after the restart) has another id: an old id never matches a new one.
    arien
        .position(
            json!({"type": "STARTING_POSITION", "op": "request_swap", "target": "hero_rowenna"}),
        )
        .await;
    let second = swap_requests(&rowenna.view().await);
    assert_eq!(second.len(), 1);
    assert_ne!(second[0]["id"], first[0]["id"]);
    // Cancelled, the request disappears from disk.
    arien
        .position(json!({"type": "STARTING_POSITION", "op": "cancel"}))
        .await;
    let saved = store::Meta::read(&meta_path).unwrap().swaps.unwrap();
    assert!(saved.requests.is_empty());
    // Another request, and Rowenna confirms the card: the request disappears (as in Python) and the disk follows.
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

    // The crash between the move and the writing of `meta.json`: the disk still has the request of whoever already
    // confirmed the card. On coming back, the request is not valid (both must be without a card).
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

/// Arien's proposal that Brogan approves; returns what Arien received after the vote.
async fn approved(table: &mut Table, proposal: &Value) -> Vec<Value> {
    table.arien.say(proposal).await;
    table.arien.sync().await;
    let proposed = table.brogan.drain();
    let pid = overrides(&proposed)[0]["proposal_id"]
        .as_str()
        .unwrap_or_else(|| panic!("no proposal: {proposed:?}"))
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

/// F7: an approved `patch` goes to the log as `ov_patch` (with the operation and the arguments as
/// they came), and a restart and two rewinds redo it: the rewind that leaves it before itself keeps it, the
/// one that cuts it undoes it, and the line stays in the log (only marked as superseded in the history).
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

    // One move later, and a restart: the same game.
    assert!(table.answer().await);
    let (a, b) = (table.arien.view().await, table.brogan.view().await);
    drop(table);
    let reg2 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg2, &id).await;
    let [a2, b2] = table.views().await;
    assert_eq!(essence(&a), essence(&a2));
    assert_eq!(essence(&b), essence(&b2));
    assert_eq!(gold(&a2, "hero_brogan"), 13);

    // Rewind to after the patch (3 decisions: two cards and the patch): the gold stays.
    approved(
        &mut table,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 3}),
    )
    .await;
    assert_eq!(gold(&table.arien.view().await, "hero_brogan"), 13);
    // Rewind to before it: the gold comes back, and the `ov_patch` stays in the log.
    approved(
        &mut table,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 2}),
    )
    .await;
    let rewound = table.arien.view().await;
    assert_eq!(gold(&rewound, "hero_brogan"), initial);
    assert!(
        dir.lines(&id).iter().any(|l| l["type"] == "ov_patch"),
        "the log is never cut"
    );
    let history = reg2.history(&id, Seat::Hero(0)).await.unwrap();
    let entries = history["decisions"].as_array().unwrap();
    assert_eq!(entries[2]["type"], "ov_patch");
    assert_eq!(entries[2]["superseded"], true, "{history}");

    // And a restart after the rewinds redoes the game the same.
    drop(table);
    let reg3 = Registry::new(dir.config()).unwrap();
    let mut table = Table::open(&reg3, &id).await;
    assert_eq!(
        essence(&table.arien.view().await),
        essence(&rewound),
        "the restart redoes the rewinds after the patch"
    );
}
