//! The room (F8): spectators, invalid input and the memory and disk caps of section 2.4 of the
//! design, each blown on purpose to check what happens. The server is the real one, on a port, spoken to by the
//! minimal client of `support/net.rs`; what needs no network
//! (the disk cleanup) uses the registry directly. The parity check against Python is the probe
//! `tools/servidor/gravar_sessao.py --sala`.

use goa2::domain::state::GameType;
use goa2_server::config::Config;
use goa2_server::registry::{NewGame, Registry, Swept};
use goa2_server::store::{self, Store};
#[path = "support/net.rs"]
mod net;
use net::{NEW_GAME, Ws, create, http_full, json_of, start, ws_path};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A folder only for this test, deleted at the end by exact name.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f8-{name}-{}", std::process::id()));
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
            share_dir: Some(self.0.join("shares")),
            bug_report_dir: Some(self.0.join("bug_reports")),
            test_seed: Some(5),
            ..Config::default()
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tokens(created: &Value) -> (String, String, String) {
    (
        created["game_id"].as_str().unwrap().to_string(),
        created["player_tokens"][0]["token"]
            .as_str()
            .unwrap()
            .to_string(),
        created["spectator_token"].as_str().unwrap().to_string(),
    )
}

// ---- Creation limit per IP (429) -----------------------------------------------------------------

const BAD_MAP: &str =
    r#"{"map_name":"nao_existe","red_heroes":["Arien"],"blue_heroes":["Brogan"]}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn creation_is_limited_per_ip_and_only_a_created_game_is_spent() {
    let config = Config {
        create_limit_per_hour: 2,
        ..Config::default()
    };
    let addr = start(config).await;
    let post = |body: &str, xff: &str| {
        http_full(
            addr,
            "POST",
            "/games",
            Some(body),
            None,
            &[("X-Forwarded-For", xff)],
        )
    };
    // Refused because the map does not exist (404): it does not spend.
    assert_eq!(post(BAD_MAP, "203.0.113.1").0, 404);
    assert_eq!(post(BAD_MAP, "203.0.113.1").0, 404);
    // Two created spend the two slots.
    assert_eq!(post(NEW_GAME, "203.0.113.1").0, 201);
    assert_eq!(post(NEW_GAME, "203.0.113.1").0, 201);
    // The third: 429 with `Retry-After` (the whole hour) and Python's text.
    let (status, head, body) = post(NEW_GAME, "203.0.113.1");
    assert_eq!(status, 429, "{body}");
    assert_eq!(
        json_of(&body),
        json!({"detail": "Too many games created from your network; try again in 60 minutes"})
    );
    let retry: u64 = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("retry-after: ")
                .map(str::to_string)
        })
        .expect("Retry-After header")
        .trim()
        .parse()
        .unwrap();
    assert!((3590..=3600).contains(&retry), "Retry-After: {retry}");
    // The check comes before Python's other validations (404 for a map), but after the body
    // (422).
    assert_eq!(post(BAD_MAP, "203.0.113.1").0, 429);
    assert_eq!(post(r#"{"map_name":3}"#, "203.0.113.1").0, 422);
    // Another IP (the local proxy is trusted, as in uvicorn) has its own slots.
    assert_eq!(post(NEW_GAME, "203.0.113.2").0, 201);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forwarded_for_is_ignored_unless_the_peer_is_a_trusted_proxy() {
    let config = Config {
        create_limit_per_hour: 1,
        // The test talks to 127.0.0.1, which is not trusted here.
        forwarded_allow_ips: vec!["10.9.9.9".into()],
        ..Config::default()
    };
    let addr = start(config).await;
    let post = |xff: &str| {
        http_full(
            addr,
            "POST",
            "/games",
            Some(NEW_GAME),
            None,
            &[("X-Forwarded-For", xff)],
        )
        .0
    };
    assert_eq!(post("203.0.113.1"), 201);
    // The header does not change whose request it is: the same IP, the same slot.
    assert_eq!(post("203.0.113.2"), 429);
}

// ---- Spectators ----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spectators_join_watch_leave_and_the_extra_one_is_closed_with_1013() {
    let addr = start(Config {
        max_spectators: Some(2),
        ..Config::default()
    })
    .await;
    let created = create(addr);
    let (game, arien, spectator) = tokens(&created);

    let mut player = Ws::connect(addr, &ws_path(&game, &arien));
    let first = player.recv().unwrap();
    let mut a = Ws::connect(addr, &ws_path(&game, &spectator));
    let mut b = Ws::connect(addr, &ws_path(&game, &spectator));
    // They join and receive the spectator view: nobody's hand (`hand: []` and `hand_size`).
    let (va, vb) = (a.recv().unwrap(), b.recv().unwrap());
    assert_eq!(va["type"], "STATE_UPDATE");
    assert_eq!(va, vb, "the same view for all the spectators");
    let arien = &va["view"]["teams"]["RED"]["heroes"][0];
    assert_eq!(arien["hand"], json!([]));
    assert!(arien["hand_size"].as_u64().unwrap() > 0);
    assert!(arien["deck"]["count"].is_number());

    // The third is accepted in the handshake and closed with 1013; the other two do not even notice.
    let mut c = Ws::connect(addr, &ws_path(&game, &spectator));
    assert_eq!(c.recv(), Err((1013, "Too many spectators".into())));

    // A move reaches everybody, and the two spectators' is the same message.
    let card = first["view"]["teams"]["RED"]["heroes"][0]["hand"][0]["id"]
        .as_str()
        .unwrap();
    player.send(&json!({"type": "COMMIT_CARD", "card_id": card}));
    assert_eq!(player.recv().unwrap()["type"], "ACTION_RESULT");
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
    let (ua, ub) = (a.recv().unwrap(), b.recv().unwrap());
    assert_eq!(ua["type"], "STATE_UPDATE");
    assert_eq!(ua, ub);

    // A spectator only asks for the view; anything else is `ERROR` and the connection goes on.
    a.send(&json!({"type": "PASS_TURN"}));
    assert_eq!(
        a.recv().unwrap(),
        json!({"type": "ERROR", "detail": "Spectators can only GET_VIEW"})
    );
    a.send(&json!({"type": "GET_VIEW", "client_action_id": "s1"}));
    let again = a.recv().unwrap();
    assert_eq!(again["type"], "STATE_UPDATE");
    assert_eq!(again["client_action_id"], "s1");

    // Whoever leaves frees the slot (the server notices the socket closing).
    drop(b);
    let mut admitted = None;
    for _ in 0..50 {
        let mut d = Ws::connect(addr, &ws_path(&game, &spectator));
        match d.recv() {
            Ok(update) => {
                admitted = Some(update);
                break;
            }
            Err((1013, _)) => std::thread::sleep(Duration::from_millis(100)),
            Err(other) => panic!("unexpected close: {other:?}"),
        }
    }
    assert_eq!(
        admitted.expect("the slot opened")["type"],
        "STATE_UPDATE",
        "the spectator who left freed the place"
    );
}

// ---- Invalid input -------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn garbage_input_gets_an_error_never_a_panic_and_the_socket_stays_up() {
    let addr = start(Config::default()).await;
    let created = create(addr);
    let (game, arien, spectator) = tokens(&created);
    let mut player = Ws::connect(addr, &ws_path(&game, &arien));
    player.recv().unwrap();
    let mut watcher = Ws::connect(addr, &ws_path(&game, &spectator));
    watcher.recv().unwrap();

    // A JSON nested too deep (the library refuses before blowing the stack) fits in the frame
    // cap and becomes `Invalid JSON`, like any text that is not JSON.
    let deep = "[".repeat(60_000);
    let cases: Vec<(String, &str)> = vec![
        ("this is not json".into(), "Invalid JSON"),
        (String::new(), "Invalid JSON"),
        (r#"{"type":"GET_VIEW"} lixo"#.into(), "Invalid JSON"),
        (deep, "Invalid JSON"),
        (
            format!(
                r#"{{"type":"GET_VIEW","x":{}{}}}"#,
                "[".repeat(200),
                "]".repeat(200)
            ),
            "Invalid JSON",
        ),
        ("[1,2]".into(), "Message must be a JSON object"),
        ("null".into(), "Message must be a JSON object"),
        ("5".into(), "Message must be a JSON object"),
        ("{}".into(), "Unknown message type: "),
        (r#"{"type":5}"#.into(), "Unknown message type: 5"),
        (r#"{"type":null}"#.into(), "Unknown message type: None"),
        (r#"{"type":true}"#.into(), "Unknown message type: True"),
        (r#"{"type":["a"]}"#.into(), "Unknown message type: ['a']"),
        (
            r#"{"type":"get_view"}"#.into(),
            "Unknown message type: get_view",
        ),
        (
            r#"{"type":"COMMIT_CARD"}"#.into(),
            "Card '' not in hero_arien's hand",
        ),
        (
            r#"{"type":"COMMIT_CARD","card_id":null}"#.into(),
            "Card 'None' not in hero_arien's hand",
        ),
        (
            r#"{"type":"COMMIT_CARD","card_id":["x"]}"#.into(),
            "Card '['x']' not in hero_arien's hand",
        ),
        (
            r#"{"type":"SUBMIT_INPUT","request_id":5}"#.into(),
            "request_id must be a string",
        ),
        (r#"{"type":"PING"}"#.into(), "PING target must be an object"),
        (
            r#"{"type":"PING","target":{"kind":"X"}}"#.into(),
            "PING target kind must be HEX or CARD",
        ),
    ];
    for (text, expected) in &cases {
        // `PING` followed by `PING` falls in the minimum interval and is dropped: a pause between them.
        std::thread::sleep(Duration::from_millis(480));
        player.send_text(text);
        let got = player.recv().unwrap();
        assert_eq!(got["type"], "ERROR", "{:.40}", text);
        assert!(
            got["detail"].as_str().unwrap().starts_with(expected),
            "{:.40} -> {got}",
            text
        );
    }
    // A binary frame with valid JSON is read as text (Python drops the connection).
    player.send_frame(0x82, br#"{"type":"GET_VIEW"}"#);
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
    // The connection and the game stay up; the spectator, who was not even touched, too.
    player.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
    for text in ["this is not json", "[1,2]", r#"{"type":5}"#] {
        watcher.send_text(text);
        let got = watcher.recv().unwrap();
        assert_eq!(got["type"], "ERROR", "{text}");
    }
    watcher.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(watcher.recv().unwrap()["type"], "STATE_UPDATE");
}

// ---- Message size (1009) ---------------------------------------------------------------------------

/// `{"type":"GET_VIEW","pad":"xxx..."}` with exactly `size` bytes.
fn get_view_of_size(size: usize) -> String {
    let base = r#"{"type":"GET_VIEW","pad":""}"#.len();
    format!(
        r#"{{"type":"GET_VIEW","pad":"{}"}}"#,
        "x".repeat(size - base)
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_over_the_ceiling_closes_with_1009_and_one_at_the_ceiling_passes() {
    let addr = start(Config {
        max_message_bytes: 2048,
        ..Config::default()
    })
    .await;
    let created = create(addr);
    let (game, arien, spectator) = tokens(&created);
    let mut other = Ws::connect(addr, &ws_path(&game, &spectator));
    other.recv().unwrap();

    // At the exact cap, it passes.
    let mut ok = Ws::connect(addr, &ws_path(&game, &arien));
    ok.recv().unwrap();
    ok.send_text(&get_view_of_size(2048));
    assert_eq!(ok.recv().unwrap()["type"], "STATE_UPDATE");

    // One byte above: 1009, and only that connection drops.
    let mut big = Ws::connect(addr, &ws_path(&game, &arien));
    big.recv().unwrap();
    big.send_text(&get_view_of_size(2049));
    assert_eq!(big.recv(), Err((1009, "Frame too large".into())));
    // Arien's new socket dropped the old one (4002); the spectator stays alive and well served.
    other.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(other.recv().unwrap()["type"], "STATE_UPDATE");

    // A huge frame (far above the cap, all at once) also closes with 1009.
    let mut huge = Ws::connect(addr, &ws_path(&game, &spectator));
    huge.recv().unwrap();
    // The server stops reading at the first frame that is too big: the write may fail halfway, and it is the
    // close that matters.
    let _ = std::io::Write::write_all(&mut huge.0, &net::frame(&vec![b'y'; 1 << 20]));
    assert_eq!(huge.recv(), Err((1009, "Frame too large".into())));
}

// ---- Messages per second (1008) -------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_many_messages_per_second_get_an_error_and_then_a_1008_close() {
    let addr = start(Config {
        max_msgs_per_sec: 5,
        ..Config::default()
    })
    .await;
    let created = create(addr);
    let (game, arien, spectator) = tokens(&created);
    let mut watcher = Ws::connect(addr, &ws_path(&game, &spectator));
    watcher.recv().unwrap();
    let mut player = Ws::connect(addr, &ws_path(&game, &arien));
    player.recv().unwrap();

    // Five per window pass; the sixth gets `ERROR` once; the rest of the window is dropped.
    // Never more than 5 + 1 responses, whatever the cut between windows (1 s of clock).
    for _ in 0..15 {
        player.send(&json!({"type": "GET_VIEW"}));
    }
    let mut answers = Vec::new();
    for _ in 0..9 {
        match player.recv() {
            Ok(m) => answers.push(m["type"].as_str().unwrap().to_string()),
            Err(closed) => panic!("closed early: {closed:?}"),
        }
        if answers.iter().filter(|t| *t == "ERROR").count() == 1 {
            break;
        }
    }
    assert!(
        answers.iter().filter(|t| *t == "STATE_UPDATE").count() <= 5,
        "{answers:?}"
    );
    assert!(answers.last().is_some_and(|t| t == "ERROR"), "{answers:?}");

    // Seconds in a row above: closes with 1008. The burst goes on for two seconds.
    let mut closed = None;
    'burst: for _ in 0..30 {
        for _ in 0..8 {
            player.send(&json!({"type": "GET_VIEW"}));
        }
        std::thread::sleep(Duration::from_millis(100));
        loop {
            match player.try_next() {
                Some(Err(code)) => {
                    closed = Some(code);
                    break 'burst;
                }
                Some(Ok(_)) => continue,
                None => break,
            }
        }
    }
    assert_eq!(closed, Some((1008, "Rate limit exceeded".into())));
    // The spectator, on another connection, was not affected.
    watcher.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(watcher.recv().unwrap()["type"], "STATE_UPDATE");
}

// ---- Command queue (ERROR) and output queue (1013) ------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_command_queue_answers_error_to_the_author_and_the_game_goes_on() {
    let addr = start(Config {
        command_queue: 1,
        out_queue: 4096,
        max_msgs_per_sec: 0,
        ..Config::default()
    })
    .await;
    let created = create(addr);
    let (game, arien, _) = tokens(&created);
    let mut player = Ws::connect(addr, &ws_path(&game, &arien));
    player.recv().unwrap();

    // A burst in a single `write`: the game task builds one view per message and one seat's
    // queue fills up while the connection's reader is still draining what arrived.
    let sent = 200;
    let burst: Vec<u8> = (0..sent)
        .flat_map(|_| net::frame(br#"{"type":"GET_VIEW"}"#))
        .collect();
    player.send_raw(&burst);
    let (mut views, mut busy) = (0, 0);
    while views + busy < sent {
        match player.recv() {
            Ok(m) if m["type"] == "STATE_UPDATE" => views += 1,
            Ok(m) => {
                assert_eq!(
                    m,
                    json!({"type": "ERROR", "detail": "Server busy, try again"})
                );
                busy += 1;
            }
            Err(closed) => panic!("the connection should not close: {closed:?}"),
        }
    }
    assert!(
        busy > 0,
        "the 1-command queue fills in a burst of {sent}: {views} views"
    );
    assert!(views > 0);
    // After the burst, the game serves normally.
    player.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_table_acting_at_the_same_moment_fits_the_default_output_queue() {
    let addr = start(Config::default()).await;
    let five_a_side = r#"{"map_name":"across_the_river","red_heroes":["Arien","Wasp","Brogan","Xargatha","Sabina"],"blue_heroes":["Dodger","Bain","Misa","Tali","Swift"]}"#;
    let (status, _, body) = http_full(addr, "POST", "/games", Some(five_a_side), None, &[]);
    assert_eq!(status, 201, "{body}");
    let (game, arien, _) = tokens(&json_of(&body));
    let mut player = Ws::connect(addr, &ws_path(&game, &arien));
    player.recv().unwrap();

    // Ten seats acting at once are ten views and the sender's own result on every connection.
    // Here one connection asks for them, so they arrive as fast as the game can build them.
    for _ in 0..20 {
        let burst: Vec<u8> = (0..11)
            .flat_map(|_| net::frame(br#"{"type":"GET_VIEW"}"#))
            .collect();
        player.send_raw(&burst);
        for _ in 0..11 {
            assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
        }
        // Stays under the messages-per-second cap.
        std::thread::sleep(Duration::from_millis(120));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_cannot_keep_up_is_closed_with_1013_and_the_table_keeps_playing() {
    let addr = start(Config {
        out_queue: 1,
        command_queue: 4096,
        max_msgs_per_sec: 0,
        ..Config::default()
    })
    .await;
    let created = create(addr);
    let (game, arien, spectator) = tokens(&created);
    let mut slow = Ws::connect(addr, &ws_path(&game, &arien));
    slow.recv().unwrap();
    let mut other = Ws::connect(addr, &ws_path(&game, &spectator));
    other.recv().unwrap();

    // 300 views of ~90 KB = ~27 MB: no socket buffer swallows it, the send blocks, a message's
    // queue fills up and the game drops the connection. Only after reading what was already on its way does the
    // client see the close.
    let burst: Vec<u8> = (0..300)
        .flat_map(|_| net::frame(br#"{"type":"GET_VIEW"}"#))
        .collect();
    slow.send_raw(&burst);
    std::thread::sleep(Duration::from_millis(1500));
    let mut views = 0;
    let closed = loop {
        match slow.recv() {
            Ok(_) => views += 1,
            Err(closed) => break closed,
        }
    };
    assert_eq!(closed, (1013, "Try again later".into()));
    assert!(
        views < 300,
        "the slow connection lost messages: received {views}"
    );
    // The other connection of the same game was not affected.
    other.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(other.recv().unwrap()["type"], "STATE_UPDATE");
    // And the slow player's reconnection receives the whole state.
    let mut back = Ws::connect(addr, &ws_path(&game, &arien));
    assert_eq!(back.recv().unwrap()["type"], "STATE_UPDATE");
}

// ---- Games on disk: TTL --------------------------------------------------------------------------

fn game() -> NewGame {
    NewGame {
        map_name: "forgotten_island".into(),
        red: vec!["Arien".into()],
        blue: vec!["Brogan".into()],
        game_type: GameType::Long,
        cheats_enabled: false,
        player_names: vec![],
        time_control: None,
        bots: Vec::new(),
    }
}

/// Sets a file's write time `age` seconds in the past.
fn age(path: &Path, seconds: u64) {
    let when = SystemTime::now() - Duration::from_secs(seconds);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

const DAY: u64 = 86_400;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stale_game_leaves_the_server_but_its_replay_outlives_it_until_the_replay_ttl() {
    let dir = Dir::new("stale");
    let reg = Registry::new(dir.config()).expect("registry");
    let store = dir.store();
    let old = reg.create(game()).await.expect("create");
    let fresh = reg.create(game()).await.expect("create");
    // The old game was opened (otherwise it would fall under the unopened rule) and sat idle for 6 days.
    let token = old.player_tokens[0].1.clone();
    assert!(reg.resolve_token(&token).is_some());
    for path in [store.meta_path(&old.game_id), store.log_path(&old.game_id)] {
        age(&path, 6 * DAY);
    }
    // Joining and watching do not count: the time comes from the last write, not from access.
    let _ = reg.game(&old.game_id).await.expect("starts");

    let swept = reg.sweep().await;
    assert_eq!(swept.stale, 1, "{swept:?}");
    // The tokens stop working, the meta.json goes away and the log stays as a replay.
    assert!(reg.resolve_token(&token).is_none());
    assert!(reg.resolve_token(&old.spectator_token).is_none());
    assert!(!store.meta_path(&old.game_id).exists());
    assert!(store.log_path(&old.game_id).exists());
    assert!(reg.game(&old.game_id).await.is_err());
    // The other one stays intact.
    assert!(reg.resolve_token(&fresh.player_tokens[0].1).is_some());
    assert!(store.meta_path(&fresh.game_id).exists());

    // 30 more days with no write: the replay expires. Held by an open bug report, it does not.
    age(&store.log_path(&old.game_id), 31 * DAY);
    let reports = dir.0.join("bug_reports");
    fs::create_dir_all(&reports).unwrap();
    let report = json!({
        "id": "br_aaaaaaaa", "game_id": old.game_id, "title": "t", "description": "d",
        "reporter_hero": null, "decision_index": 0, "round": 1, "turn": 1,
        "status": "open", "created_at": 1.0, "resolved_at": null
    });
    fs::write(reports.join("br_aaaaaaaa.json"), report.to_string()).unwrap();
    assert_eq!(
        reg.sweep().await.replays,
        0,
        "the open report holds the replay"
    );
    assert!(store.log_path(&old.game_id).exists());
    // Resolved, the replay is released and deleted.
    let mut resolved = report;
    resolved["status"] = json!("resolved");
    fs::write(reports.join("br_aaaaaaaa.json"), resolved.to_string()).unwrap();
    assert_eq!(reg.sweep().await.replays, 1);
    assert!(!store.log_path(&old.game_id).exists());
    // The log of a game that still exists is never deleted by the replay rule, however old it is.
    age(&store.log_path(&fresh.game_id), 400 * DAY);
    age(&store.meta_path(&fresh.game_id), 400 * DAY);
    let config = Config {
        game_ttl: None,
        ..dir.config()
    };
    let reg = Registry::new(config).expect("registry");
    assert_eq!(reg.sweep().await, Swept::default());
    assert!(store.log_path(&fresh.game_id).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_game_no_player_opened_in_a_day_is_deleted_with_its_log() {
    let dir = Dir::new("unjoined");
    let text = goa2_server::textlog::TextLogConfig {
        dir: dir.0.join("text"),
        max_bytes: Some(1 << 20),
    };
    let reg = Registry::new(Config {
        text_log: Some(text.clone()),
        ..dir.config()
    })
    .expect("registry");
    let store = dir.store();
    let unopened = reg.create(game()).await.expect("create");
    let opened = reg.create(game()).await.expect("create");
    assert!(text.path(&unopened.game_id).exists() && text.path(&opened.game_id).exists());
    // No player joined the first; in the second one did (`joined`).
    let _player = {
        let tx = reg.game(&opened.game_id).await.unwrap();
        let (out, rx) = tokio::sync::mpsc::channel(8);
        tx.send(goa2_server::live::Cmd::Join {
            seat: goa2_server::live::Seat::Hero(0),
            conn: 1,
            tx: out,
        })
        .await
        .unwrap();
        (tx, rx)
    };
    // Gives the task time to write the `joined`.
    for _ in 0..50 {
        let meta = store::Meta::read(&store.meta_path(&opened.game_id)).unwrap();
        if meta.joined {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Before 24 h nothing happens.
    assert_eq!(reg.sweep().await, Swept::default());
    // 25 h later, only the one nobody opened goes away (the files are not as old as the 5-day
    // TTL, so it is the unopened rule that acts).
    let later = store::now_secs() + 25.0 * 3600.0;
    let swept = reg.sweep_at(later).await;
    assert_eq!(swept.unjoined, 1, "{swept:?}");
    assert_eq!(swept.stale, 0);
    assert!(reg.resolve_token(&unopened.player_tokens[0].1).is_none());
    assert!(!store.meta_path(&unopened.game_id).exists());
    assert!(!store.log_path(&unopened.game_id).exists());
    assert!(
        !text.path(&unopened.game_id).exists(),
        "the text log goes along"
    );
    // The opened one, with a connection, stays.
    assert!(reg.resolve_token(&opened.player_tokens[0].1).is_some());
    assert!(store.log_path(&opened.game_id).exists());
    assert!(text.path(&opened.game_id).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_link_pins_the_replay_of_a_game_that_nobody_opened() {
    let dir = Dir::new("pinned");
    let reg = Registry::new(dir.config()).expect("registry");
    let store = dir.store();
    let unopened = reg.create(game()).await.expect("create");
    let shares = dir.0.join("shares").join("tok123");
    fs::create_dir_all(&shares).unwrap();
    fs::write(
        shares.join("meta.json"),
        json!({"token": "tok123", "game_id": unopened.game_id, "total_decisions": 0}).to_string(),
    )
    .unwrap();
    let swept = reg.sweep_at(store::now_secs() + 25.0 * 3600.0).await;
    assert_eq!(swept.unjoined, 1);
    assert!(
        store.log_path(&unopened.game_id).exists(),
        "the shared link holds the log"
    );
    assert!(!store.meta_path(&unopened.game_id).exists());
}
