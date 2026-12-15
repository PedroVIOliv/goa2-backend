//! Reports, sharing and administration (F12), with the real server on a port and a
//! game played to the end by its task: the replay link (`POST /games/{id}/share`,
//! `/shared/{token}`), the omniscient view (`/replays/{id}/state`), bug reports and the gate
//! of the administration routes. The parity check against Python is the probe
//! `tools/servidor/comparar_replays.py`.

use goa2::domain::state::GameType;
use goa2_server::app;
use goa2_server::config::{Admin, Config};
use goa2_server::live::{Cmd, Out, Seat};
use goa2_server::registry::{NewGame, Registry};
#[path = "support/patch.rs"]
mod patch;
use goa2_server::store::Store;
use patch::apply_patch;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// A folder only for this test, deleted at the end by exact name.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f12-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Dir(dir)
    }

    fn config(&self, admin: Admin) -> Config {
        Config {
            store: Some(Store {
                replays: self.0.join("replays"),
                games: self.0.join("games"),
            }),
            share_dir: Some(self.0.join("shares")),
            bug_report_dir: Some(self.0.join("bug_reports")),
            admin,
            test_seed: Some(7),
            ..Config::default()
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn serve(registry: &Arc<Registry>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let addr = listener.local_addr().unwrap();
    let router = app(Arc::clone(registry));
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

struct Reply {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&self.body)))
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn detail(&self) -> String {
        self.json()["detail"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

/// A request with `Connection: close`; the body comes back as bytes (brotli is not text).
fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    headers: &[(&str, &str)],
) -> Reply {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let body = body.unwrap_or("");
    let extra: String = headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}\r\n"))
        .collect();
    let text = format!(
        "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(text.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(": "))
        .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
        .collect();
    Reply {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

fn get(addr: SocketAddr, path: &str, extra: &[(&str, &str)]) -> Reply {
    request(addr, "GET", path, None, extra)
}

fn with_auth(addr: SocketAddr, method: &str, path: &str, body: Option<&str>, token: &str) -> Reply {
    let header = format!("Bearer {token}");
    request(addr, method, path, body, &[("Authorization", &header)])
}

/// A connection bound to the game task.
struct Player {
    tx: mpsc::Sender<Cmd>,
    rx: mpsc::Receiver<Out>,
    conn: u64,
    seat: Seat,
    hero: &'static str,
}

impl Player {
    async fn join(reg: &Arc<Registry>, game: &str, seat: Seat, hero: &'static str) -> Player {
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
        let mut p = Player {
            tx,
            rx,
            conn,
            seat,
            hero,
        };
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

    /// Waits for the task to finish everything already in its queue.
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
        while let Ok(item) = self.rx.try_recv() {
            if let Out::Text(t) = item {
                out.push(serde_json::from_slice(&t).unwrap());
            }
        }
        out
    }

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

/// xorshift64*: picks options with no dependency.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// A request's option (the same table as the probe `gravar_sessao.py`, `pick`).
fn pick(request: &Value, hero: &str, rng: &mut Rng) -> Value {
    let list = |key: &str| {
        request[key]
            .as_array()
            .unwrap_or_else(|| panic!("no {key}: {request}"))
    };
    let one = |items: &Vec<Value>, rng: &mut Rng| items[rng.below(items.len())].clone();
    match request["type"].as_str().unwrap() {
        "SELECT_UNIT" | "SELECT_UNIT_OR_TOKEN" | "SELECT_NUMBER" | "SELECT_CARD" | "SELECT_HEX" => {
            one(list("valid_options"), rng)
        }
        "CHOOSE_ACTION" | "SELECT_OPTION" | "SELECT_CARD_OR_PASS" => {
            one(list("options"), rng)["id"].clone()
        }
        "CONFIRM_PASSIVE" => one(list("options"), rng),
        "CHOOSE_ACTOR" => one(list("player_ids"), rng),
        "CHOOSE_RESPAWN" => {
            let key = if request["options"].is_array() {
                "options"
            } else {
                "valid_hexes"
            };
            one(list(key), rng)
        }
        "CHOOSE_RESPAWN_HEX" => one(list("valid_hexes"), rng),
        "UPGRADE_PHASE" => {
            let options = request["players"][hero]["options"].as_array().unwrap();
            let option = &options[rng.below(options.len())];
            json!({"hero_id": hero, "card_id": option["pair"][0]})
        }
        other => panic!("request with no rule: {other}"),
    }
}

/// A quick game of Arien against Brogan with both players connected.
struct Table {
    id: String,
    tokens: [String; 2],
    spectator: String,
    arien: Player,
    brogan: Player,
}

impl Table {
    async fn create(reg: &Arc<Registry>) -> Table {
        let created = reg
            .create(NewGame {
                map_name: "forgotten_island".into(),
                red: vec!["Arien".into()],
                blue: vec!["Brogan".into()],
                game_type: GameType::Quick,
                cheats_enabled: false,
                player_names: vec![],
                time_control: None,
                bots: Vec::new(),
            })
            .await
            .expect("create");
        Table {
            arien: Player::join(reg, &created.game_id, Seat::Hero(0), "hero_arien").await,
            brogan: Player::join(reg, &created.game_id, Seat::Hero(1), "hero_brogan").await,
            tokens: [
                created.player_tokens[0].1.clone(),
                created.player_tokens[1].1.clone(),
            ],
            spectator: created.spectator_token,
            id: created.game_id,
        }
    }

    /// One step from each player: whoever has a request answers (a drawn option), and in planning whoever
    /// has not played yet plays a card from the hand (or passes). Returns `true` if the game ended.
    async fn step(&mut self, rng: &mut Rng) -> (bool, usize) {
        let mut moved = 0;
        for player in [&mut self.arien, &mut self.brogan] {
            let update = player.view().await;
            if update["view"]["phase"] == "GAME_OVER" {
                return (true, moved);
            }
            let request = update["input_request"].clone();
            let message = if !request.is_null() {
                let selection = pick(&request, player.hero, rng);
                json!({"type": "SUBMIT_INPUT", "request_id": request["request_id"], "selection": selection})
            } else if update["view"]["phase"] == "PLANNING" {
                let me = update["view"]["teams"]
                    .as_object()
                    .unwrap()
                    .values()
                    .flat_map(|t| t["heroes"].as_array().unwrap())
                    .find(|h| h["id"] == player.hero)
                    .unwrap()
                    .clone();
                if !me["current_turn_card"].is_null() {
                    continue;
                }
                match me["hand"].as_array().unwrap() {
                    hand if hand.is_empty() => json!({"type": "PASS_TURN"}),
                    hand => {
                        json!({"type": "COMMIT_CARD", "card_id": hand[rng.below(hand.len())]["id"]})
                    }
                }
            } else {
                continue;
            };
            player.say(&message).await;
            player.sync().await;
            let replies = player.drain();
            if replies.iter().all(|m| m["type"] != "ERROR") {
                moved += 1;
            }
        }
        (false, moved)
    }

    /// Plays until it ends (or `limit` steps): how many decisions and whether it ended.
    async fn play(&mut self, seed: u64, limit: usize) -> bool {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut idle = 0;
        for _ in 0..limit {
            let (over, moved) = self.step(&mut rng).await;
            if over {
                return true;
            }
            idle = if moved == 0 { idle + 1 } else { 0 };
            assert!(idle < 5, "the game got stuck");
        }
        false
    }
}

fn decompress_brotli(bytes: &[u8]) -> Value {
    let mut out = Vec::new();
    brotli::BrotliDecompress(&mut &bytes[..], &mut out).expect("brotli");
    serde_json::from_slice(&out).unwrap()
}

fn decompress_gzip(bytes: &[u8]) -> Value {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("gzip");
    serde_json::from_slice(&out).unwrap()
}

/// Position `index` of a share: the group that has it, with the patches applied up to it
/// (what the frontend's `sharedReplaySource` does).
fn shared_position(addr: SocketAddr, token: &str, index: usize) -> Value {
    let reply = get(
        addr,
        &format!("/shared/{token}/state?decision={index}"),
        &[("Accept-Encoding", "gzip, deflate, br")],
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.headers["content-encoding"], "br");
    assert_eq!(reply.headers["vary"], "Accept-Encoding");
    assert_eq!(
        reply.headers["cache-control"],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(reply.headers["x-replay-position"], index.to_string());
    let group = decompress_brotli(&reply.body);
    let start = group["start"].as_u64().unwrap() as usize;
    assert_eq!(reply.headers["x-replay-group-start"], start.to_string());
    assert!(start <= index);
    let patches = group["patches"].as_array().unwrap();
    assert!(
        index - start <= patches.len(),
        "the group does not have position {index}"
    );
    let mut doc = group["keyframe"].clone();
    for patch in &patches[..index - start] {
        apply_patch(&mut doc, patch.as_array().unwrap());
    }
    doc
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finished_game_is_shared_and_every_position_matches_the_omniscient_replay() {
    let dir = Dir::new("share");
    let registry = Registry::new(dir.config(Admin::Open)).unwrap();
    let addr = serve(&registry).await;
    let mut table = Table::create(&registry).await;
    let game = table.id.clone();

    // Before it ends: 409 with Python's text, and nothing was baked.
    let early = with_auth(
        addr,
        "POST",
        &format!("/games/{game}/share"),
        None,
        &table.tokens[0],
    );
    assert_eq!(
        (early.status, early.detail()),
        (
            409,
            "Only finished games can be shared; this game has no winner yet".into()
        )
    );
    // Only the index (`.by-game`) exists: no link and no transit directory.
    let left: Vec<_> = fs::read_dir(dir.0.join("shares"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != ".by-game")
        .collect();
    assert!(left.is_empty(), "left on disk: {left:?}");

    assert!(table.play(3, 6000).await, "the quick game must end");

    // `GOA2_VERIFY_REPLAYS`: at the end of the game the server redoes the log by itself, once, and checks.
    let mut waited = 0;
    while registry.verified.load(Ordering::Relaxed) == 0 && waited < 100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        waited += 1;
    }
    assert_eq!(registry.verified.load(Ordering::Relaxed), 1);
    assert_eq!(registry.unverified.load(Ordering::Relaxed), 0);
    // And a log that cannot be redone is caught: the same file with a hero that is not at the table.
    let log = dir.0.join("replays").join(format!("{game}.jsonl"));
    let text = fs::read_to_string(&log).unwrap();
    let broken = dir.0.join("broken.jsonl");
    fs::write(
        &broken,
        text.replacen(r#""hero":"hero_arien""#, r#""hero":"hero_zzz""#, 1),
    )
    .unwrap();
    let heroes = goa2::data::heroes().unwrap();
    let verdict = goa2_server::verify::verify_log(&broken, |name| registry.board(name), &heroes);
    assert!(!verdict.ok && verdict.error.is_some(), "{verdict:?}");
    assert!(verdict.line(&game).1.contains("does NOT reconstruct"));
    let intact = goa2_server::verify::verify_log(&log, |name| registry.board(name), &heroes);
    assert!(intact.ok, "{intact:?}");
    assert!(intact.total > 20, "{}", intact.total);

    // Who can ask for the link: a player yes; a spectator, a token from another game and no token, no.
    let path = format!("/games/{game}/share");
    let spectator = with_auth(addr, "POST", &path, None, &table.spectator);
    assert_eq!(
        (spectator.status, spectator.detail()),
        (403, "Spectators cannot create replay shares".into())
    );
    assert_eq!(request(addr, "POST", &path, None, &[]).status, 401);
    let other = with_auth(
        addr,
        "POST",
        "/games/ffffffffffff/share",
        None,
        &table.tokens[0],
    );
    assert_eq!(
        (other.status, other.detail()),
        (403, "Token does not match this game".into())
    );

    let made = with_auth(addr, "POST", &path, None, &table.tokens[0]);
    assert_eq!(made.status, 201, "{}", made.text());
    let token = made.json()["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 43);
    assert_eq!(made.json()["url"], format!("/shared/{token}"));
    // Idempotent: both players pressing give the same link.
    let again = with_auth(addr, "POST", &path, None, &table.tokens[1]);
    assert_eq!(
        (again.status, again.json()["token"].as_str()),
        (201, Some(token.as_str()))
    );

    // `/shared/{token}`: the header (with the seed intact) and the decisions.
    let meta = get(addr, &format!("/shared/{token}"), &[]);
    assert_eq!(meta.status, 200);
    assert!(meta.text().contains(r#""seed":7"#));
    let meta = meta.json();
    let total = meta["decisions"].as_array().unwrap().len();
    assert!(total > 20, "{total}");
    assert_eq!(meta["setup"]["game_id"], game);
    assert_eq!(meta["setup"]["type"], "setup");
    assert_eq!(meta["decisions"][0]["index"], 0);
    assert!(meta["decisions"][0].get("sel").is_some());

    // The administrator's replay, on the same log: the omniscient view of each position.
    let replay = get(addr, &format!("/replays/{game}"), &[]).json();
    assert_eq!(replay["decisions"].as_array().unwrap().len(), total);
    let end = get(addr, &format!("/replays/{game}/state"), &[]).json();
    assert_eq!(end["position"]["decision_index"], total);
    assert_eq!(end["position"]["total_decisions"], total);
    assert!(end["winner"].is_string(), "{}", end["winner"]);
    // `reveal_all`: each hero's whole hand, and the deck as a list.
    let heroes: Vec<&Value> = end["view"]["teams"]
        .as_object()
        .unwrap()
        .values()
        .flat_map(|t| t["heroes"].as_array().unwrap())
        .collect();
    assert!(
        heroes
            .iter()
            .all(|h| h["hand"].is_array() && h["deck"].is_array())
    );

    let mut checked = 0;
    for index in (0..=total).step_by(7).chain([total - 1, total]) {
        let direct = get(
            addr,
            &format!("/replays/{game}/state?decision={index}"),
            &[],
        );
        assert_eq!(direct.status, 200, "{index}: {}", direct.text());
        let shared = shared_position(addr, &token, index);
        assert_eq!(shared, direct.json(), "position {index}");
        checked += 1;
    }
    assert!(checked > 10);

    // Without brotli, the gzip made on the spot has the same group.
    let plain = get(
        addr,
        &format!("/shared/{token}/state?decision=3"),
        &[("Accept-Encoding", "gzip")],
    );
    assert_eq!(plain.headers["content-encoding"], "gzip");
    let packed = get(
        addr,
        &format!("/shared/{token}/state?decision=3"),
        &[("Accept-Encoding", "br")],
    );
    assert_eq!(
        decompress_gzip(&plain.body),
        decompress_brotli(&packed.body)
    );
    // By round and turn; with no position, the end; and a position out of range is clamped to the limits.
    let by_round = get(
        addr,
        &format!("/shared/{token}/state?round=2&turn=1"),
        &[("Accept-Encoding", "br")],
    );
    let wanted: usize = by_round.headers["x-replay-position"].parse().unwrap();
    let first_of_round = meta["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .position(|d| d["r"].as_i64().unwrap() >= 2)
        .unwrap();
    assert_eq!(wanted, first_of_round);
    let last = get(
        addr,
        &format!("/shared/{token}/state"),
        &[("Accept-Encoding", "br")],
    );
    assert_eq!(last.headers["x-replay-position"], total.to_string());
    let over = get(
        addr,
        &format!("/shared/{token}/state?decision=999999"),
        &[("Accept-Encoding", "br")],
    );
    assert_eq!(over.headers["x-replay-position"], total.to_string());
    let bad = get(addr, &format!("/shared/{token}/state?decision=abc"), &[]);
    assert_eq!(bad.status, 422);
    assert_eq!(bad.json()["detail"][0]["loc"], json!(["query", "decision"]));

    // What the administrator sees of the links, and revoking.
    let shares = get(addr, "/shares", &[]).json();
    assert_eq!(shares.as_array().unwrap().len(), 1);
    assert_eq!(shares[0]["token"], token);
    assert_eq!(shares[0]["game_id"], game);
    assert_eq!(shares[0]["total_decisions"], total);
    assert!(shares[0]["size_bytes"].as_u64().unwrap() > 1000);
    let listed = get(addr, "/replays", &[]).json();
    assert_eq!(listed[0]["game_id"], game);
    assert_eq!(listed[0]["num_decisions"], total);
    assert_eq!(listed[0]["seed"], 7);
    let gone = request(addr, "DELETE", &format!("/shares/{token}"), None, &[]);
    assert_eq!(gone.status, 204);
    assert!(gone.body.is_empty());
    for path in [format!("/shared/{token}"), format!("/shared/{token}/state")] {
        let r = get(addr, &path, &[]);
        assert_eq!((r.status, r.detail()), (404, "Share not found".into()));
    }
    assert_eq!(
        request(addr, "DELETE", &format!("/shares/{token}"), None, &[]).status,
        404
    );
    // With no link, the next request bakes again (another token).
    let rebaked = with_auth(addr, "POST", &path, None, &table.tokens[0]);
    assert_eq!(rebaked.status, 201);
    assert_ne!(rebaked.json()["token"], token.as_str());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_admin_routes_exist_only_when_asked_and_check_the_token() {
    let dir = Dir::new("admin");
    // Without the variables, the omniscient view does not even exist.
    let off = Registry::new(dir.config(Admin::Off)).unwrap();
    let addr = serve(&off).await;
    for (method, path) in [
        ("GET", "/replays"),
        ("GET", "/replays/x"),
        ("GET", "/replays/x/state"),
        ("POST", "/replays/x/share"),
        ("GET", "/shares"),
        ("DELETE", "/shares/x"),
        ("GET", "/bug-reports"),
        ("PATCH", "/bug-reports/x"),
        ("DELETE", "/bug-reports/x"),
    ] {
        let r = request(addr, method, path, Some("{}"), &[]);
        assert_eq!(
            (r.status, r.text()),
            (404, r#"{"detail":"Not Found"}"#.into()),
            "{method} {path}"
        );
    }
    // The public link always exists.
    assert_eq!(get(addr, "/shared/nothing", &[]).status, 404);

    // With the token, every request carries `Bearer`.
    let guarded = Registry::new(dir.config(Admin::Token("secret".into()))).unwrap();
    let addr = serve(&guarded).await;
    for path in [
        "/replays",
        "/shares",
        "/bug-reports",
        "/replays/x",
        "/replays/x/state?decision=1",
    ] {
        let none = get(addr, path, &[]);
        assert_eq!(
            (none.status, none.detail()),
            (401, "Invalid admin token".into()),
            "{path}"
        );
        let wrong = get(addr, path, &[("Authorization", "Bearer other")]);
        assert_eq!(wrong.status, 401, "{path}");
        let scheme = get(addr, path, &[("Authorization", "secret")]);
        assert_eq!(scheme.status, 401, "{path}");
    }
    let good = [("Authorization", "Bearer secret")];
    assert_eq!(get(addr, "/replays", &good).json(), json!([]));
    assert_eq!(get(addr, "/shares", &good).json(), json!([]));
    assert_eq!(get(addr, "/bug-reports", &good).json(), json!([]));
    let missing = get(addr, "/replays/nao-existe", &good);
    assert_eq!(
        (missing.status, missing.detail()),
        (404, "Replay 'nao-existe' not found".into())
    );
    // An id that would leave the folder.
    for path in [
        "/replays/.hidden",
        "/replays/..%2Fx",
        "/replays/a%5Cb/state",
    ] {
        assert_eq!(get(addr, path, &good).status, 404, "{path}");
    }
    let share = request(addr, "POST", "/replays/nao-existe/share", None, &good);
    assert_eq!(
        (share.status, share.detail()),
        (404, "Replay not found".into())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bug_reports_are_validated_stored_capped_and_triaged() {
    let dir = Dir::new("bugs");
    let mut config = dir.config(Admin::Open);
    config.max_bug_reports = Some(12);
    let registry = Registry::new(config).unwrap();
    let addr = serve(&registry).await;
    let mut table = Table::create(&registry).await;
    let game = table.id.clone();
    // A few moves, so the report has a moment of the replay.
    let mut rng = Rng(5);
    for _ in 0..4 {
        table.step(&mut rng).await;
    }
    let decisions = {
        let log =
            goa2_server::store::read_log(&dir.0.join("replays").join(format!("{game}.jsonl")))
                .unwrap();
        log.decisions.len()
    };
    assert!(decisions > 2);

    let path = format!("/games/{game}/bug-reports");
    let send = |token: &str, body: &str| with_auth(addr, "POST", &path, Some(body), token);
    let player = table.tokens[0].clone();

    assert_eq!(request(addr, "POST", &path, Some("{}"), &[]).status, 401);
    assert_eq!(send("nothing", r#"{"title":"x"}"#).status, 401);
    let elsewhere = with_auth(
        addr,
        "POST",
        "/games/ffffffffffff/bug-reports",
        Some(r#"{"title":"x"}"#),
        &player,
    );
    assert_eq!(
        (elsewhere.status, elsewhere.detail()),
        (403, "Token does not match this game".into())
    );
    // Bad JSON is 422 before authentication, as in FastAPI.
    assert_eq!(request(addr, "POST", &path, Some("{nao"), &[]).status, 422);
    let empty = send(&player, r#"{"title":"   "}"#);
    assert_eq!(empty.status, 422);
    assert_eq!(
        empty.json()["detail"][0]["msg"],
        "Value error, title must not be empty"
    );
    assert_eq!(
        send(&player, r#"{"description":"x"}"#).json()["detail"][0]["type"],
        "missing"
    );
    let long = json!({"title": "t".repeat(121)}).to_string();
    assert_eq!(send(&player, &long).status, 422);
    let huge = json!({"title": "t", "description": "d".repeat(70_000)}).to_string();
    let too_big = send(&player, &huge);
    assert_eq!(
        (too_big.status, too_big.detail()),
        (413, "Request body too large".into())
    );
    assert!(fs::read_dir(dir.0.join("bug_reports")).map_or(true, |d| d.count() == 0));

    let made = send(
        &player,
        r#"{"title":"  The card vanished  ","description":" in round 1 "}"#,
    );
    assert_eq!(made.status, 201, "{}", made.text());
    let report = made.json();
    let keys: Vec<&str> = report
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "id",
            "game_id",
            "title",
            "description",
            "reporter_hero",
            "decision_index",
            "round",
            "turn",
            "status",
            "created_at",
            "resolved_at"
        ]
    );
    assert_eq!(report["title"], "The card vanished");
    assert_eq!(report["description"], "in round 1");
    assert_eq!(report["reporter_hero"], "hero_arien");
    assert_eq!(report["decision_index"], decisions);
    assert_eq!(report["status"], "open");
    assert_eq!(report["resolved_at"], Value::Null);
    assert_eq!(report["game_id"], game);
    // The spectator reports too, without a hero.
    let by_spectator = send(&table.spectator, r#"{"title":"seen from outside"}"#).json();
    assert_eq!(by_spectator["reporter_hero"], Value::Null);
    assert_eq!(by_spectator["description"], "");

    // The triage.
    let id = report["id"].as_str().unwrap();
    let listed = get(addr, "/bug-reports", &[]).json();
    assert_eq!(listed.as_array().unwrap().len(), 2);
    assert_eq!(listed[0]["id"], by_spectator["id"], "the newest first");
    let patch = |id: &str, body: &str| {
        request(
            addr,
            "PATCH",
            &format!("/bug-reports/{id}"),
            Some(body),
            &[],
        )
    };
    let resolved = patch(id, r#"{"status":"resolved"}"#);
    assert_eq!(resolved.status, 200);
    assert_eq!(resolved.json()["status"], "resolved");
    assert!(resolved.json()["resolved_at"].is_f64());
    assert_eq!(
        patch(id, r#"{"status":"open"}"#).json()["resolved_at"],
        Value::Null
    );
    let bad = patch(id, r#"{"status":"closed"}"#);
    assert_eq!(
        (bad.status, bad.detail()),
        (422, "status must be 'open' or 'resolved'".into())
    );
    assert_eq!(patch(id, "[1]").json()["detail"][0]["type"], "dict_type");
    let nope = patch("br_nao", r#"{"status":"open"}"#);
    assert_eq!(
        (nope.status, nope.detail()),
        (404, "Bug report 'br_nao' not found".into())
    );

    // 10 per game, and a server cap.
    for n in 2..10 {
        assert_eq!(
            send(&player, &json!({"title": format!("r{n}")}).to_string()).status,
            201,
            "{n}"
        );
    }
    let full = send(&player, r#"{"title":"one more"}"#);
    assert_eq!(
        (full.status, full.detail()),
        (429, "Report limit reached for this game (10)".into())
    );
    assert_eq!(
        request(addr, "DELETE", &format!("/bug-reports/{id}"), None, &[]).status,
        204
    );
    let gone = request(addr, "DELETE", &format!("/bug-reports/{id}"), None, &[]);
    assert_eq!(
        (gone.status, gone.detail()),
        (404, format!("Bug report '{id}' not found"))
    );
}
