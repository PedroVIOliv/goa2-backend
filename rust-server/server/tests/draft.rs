//! The draft (F10) over the network: the real server on a port, spoken to by the minimal client of
//! `support/net.rs`. One draft of each mode up to the game, the `claim` that creates the game (the last of
//! several at the same time), the creation limit the draft shares with the games, and the caps of
//! section 2.4 of the design, each blown on purpose: the number of drafts, their validity and the
//! WebSocket spectators. The draft rules have their own tests in `src/draft.rs`; the
//! check of each answer against Python is the probe `tools/servidor/gravar_draft.py`.

use goa2_server::config::Config;
#[path = "support/net.rs"]
mod net;
use net::{Ws, http, json_of, start};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;

fn post(addr: SocketAddr, path: &str, body: Option<Value>, token: Option<&str>) -> (u16, Value) {
    let text = body.map(|b| b.to_string());
    let (status, text) = http(addr, "POST", path, text.as_deref(), token);
    (status, json_of(&text))
}

fn get(addr: SocketAddr, path: &str, token: Option<&str>) -> (u16, Value) {
    let (status, text) = http(addr, "GET", path, None, token);
    (status, json_of(&text))
}

fn config() -> Config {
    Config {
        test_draft_seed: Some(2024),
        test_seed: Some(9),
        ..Config::default()
    }
}

/// A draft: the host is `p1`; `tokens[i]` is `p{i+1}`'s.
struct Lobby {
    addr: SocketAddr,
    id: String,
    tokens: Vec<String>,
    spectator: String,
}

impl Lobby {
    fn open(addr: SocketAddr, mode: &str, players: usize) -> Lobby {
        Lobby::open_on(addr, "forgotten_island", mode, players)
    }

    fn open_on(addr: SocketAddr, map: &str, mode: &str, players: usize) -> Lobby {
        let body =
            json!({"host_name": "Ana", "draft_mode": mode, "game_type": "QUICK", "map_name": map});
        let (status, created) = post(addr, "/drafts", Some(body), None);
        assert_eq!(status, 201, "{created}");
        let id = created["draft_id"].as_str().unwrap().to_string();
        let mut tokens = vec![created["player_token"].as_str().unwrap().to_string()];
        for i in 1..players {
            let (status, joined) = post(
                addr,
                &format!("/drafts/{id}/join"),
                Some(json!({"display_name": format!("J{i}")})),
                None,
            );
            assert_eq!(status, 200, "{joined}");
            assert_eq!(joined["player_id"], format!("p{}", i + 1));
            tokens.push(joined["player_token"].as_str().unwrap().to_string());
        }
        Lobby {
            addr,
            id,
            tokens,
            spectator: created["spectator_token"].as_str().unwrap().to_string(),
        }
    }

    fn call(&self, who: usize, sub: &str, body: Option<Value>) -> (u16, Value) {
        post(
            self.addr,
            &format!("/drafts/{}{sub}", self.id),
            body,
            Some(&self.tokens[who]),
        )
    }

    fn view(&self, who: usize) -> Value {
        let (status, view) = get(
            self.addr,
            &format!("/drafts/{}", self.id),
            Some(&self.tokens[who]),
        );
        assert_eq!(status, 200, "{view}");
        view
    }

    /// `red` players on red, the rest on blue.
    fn seat(&self, red: usize) {
        for who in 0..self.tokens.len() {
            let team = if who < red { "RED" } else { "BLUE" };
            let (status, body) = self.call(who, "/team", Some(json!({"team": team})));
            assert_eq!(status, 200, "{body}");
        }
    }

    /// The teams and the `start`.
    fn start(&self, red: usize) -> Value {
        self.seat(red);
        let (status, view) = self.call(0, "/start", None);
        assert_eq!(status, 200, "{view}");
        view
    }

    /// Bans and picks up to the `claim`s: always the first free hero of the cast.
    fn run_sequence(&self, mut view: Value) -> Value {
        while view["draft"]["status"] == "DRAFTING" {
            let draft = &view["draft"];
            let step = &draft["sequence"][draft["current_index"].as_u64().unwrap() as usize];
            let captain = draft["players"]
                .as_array()
                .unwrap()
                .iter()
                .position(|p| p["team"] == step["team"] && p["is_captain"] == true)
                .unwrap();
            let used: Vec<&Value> = ["bans", "picks"]
                .iter()
                .flat_map(|k| ["RED", "BLUE"].map(|t| draft[k][t].as_array().unwrap()))
                .flatten()
                .collect();
            let hero = draft["hero_pool"]
                .as_array()
                .unwrap()
                .iter()
                .find(|h| !used.contains(h))
                .unwrap()
                .clone();
            let (status, next) = self.call(captain, "/action", Some(json!({"hero": hero})));
            assert_eq!(status, 200, "{next}");
            view = next;
        }
        view
    }

    /// What each player takes: the k-th of the team, the team's k-th pick.
    fn claims(&self, view: &Value) -> Vec<(usize, String)> {
        let draft = &view["draft"];
        let mut out = Vec::new();
        for team in ["RED", "BLUE"] {
            let mine = draft["picks"][team].as_array().unwrap();
            let members = draft["players"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .filter(|(_, p)| p["team"] == team)
                .map(|(i, _)| i);
            for (who, hero) in members.zip(mine) {
                out.push((who, hero.as_str().unwrap().to_string()));
            }
        }
        out
    }
}

fn first_message(addr: SocketAddr, path: &str) -> Value {
    Ws::connect(addr, path).recv().expect("first message")
}

// ---- One draft of each mode, up to the game -----------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_mode_runs_from_the_lobby_to_a_game_the_players_can_enter() {
    let addr = start(config()).await;
    for (mode, players, red) in [
        ("sequential_ban_pick", 4, 2),
        ("simple_draft", 5, 3),
        ("chaos", 4, 2),
    ] {
        let lobby = Lobby::open(addr, mode, players);
        let view = lobby.run_sequence(lobby.start(red));
        assert_eq!(view["draft"]["status"], "CLAIMING", "{mode}");
        let claims = lobby.claims(&view);
        assert_eq!(claims.len(), players, "{mode}");
        let (last, early) = claims.split_last().unwrap();
        for (who, hero) in early {
            let (status, view) = lobby.call(*who, "/claim", Some(json!({"hero": hero})));
            assert_eq!(status, 200, "{view}");
            assert_eq!(view["draft"]["status"], "CLAIMING");
            assert_eq!(view["game_id"], Value::Null);
        }
        let (status, done) = lobby.call(last.0, "/claim", Some(json!({"hero": last.1})));
        assert_eq!(status, 200, "{mode}: {done}");
        assert_eq!(done["draft"]["status"], "COMPLETE", "{mode}");
        let game_id = done["game_id"].as_str().unwrap().to_string();
        assert_eq!(done["draft"]["game_id"], game_id.as_str());
        assert_eq!(game_id.len(), 12);
        // Each player sees their game's token; the spectator, the whole game's.
        for (who, _) in &claims {
            let token = lobby.view(*who)["game_token"].as_str().unwrap().to_string();
            let first = first_message(addr, &format!("/games/{game_id}/ws?token={token}"));
            assert_eq!(first["type"], "STATE_UPDATE", "{mode}");
        }
        let (status, seen) = get(
            addr,
            &format!("/drafts/{}", lobby.id),
            Some(&lobby.spectator),
        );
        assert_eq!(status, 200);
        let token = seen["game_token"].as_str().unwrap();
        let first = first_message(addr, &format!("/games/{game_id}/ws?token={token}"));
        assert_eq!(first["type"], "STATE_UPDATE");
        // Complete: nothing else changes.
        let (status, late) = post(
            addr,
            &format!("/drafts/{}/join", lobby.id),
            Some(json!({"display_name": "Late"})),
            None,
        );
        assert_eq!(status, 409, "{late}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_last_claims_arriving_together_create_the_game_once() {
    let addr = start(config()).await;
    let lobby = Lobby::open(addr, "simple_draft", 6);
    let view = lobby.run_sequence(lobby.start(3));
    let claims = lobby.claims(&view);
    let answers: Vec<(u16, Value)> = std::thread::scope(|scope| {
        let lobby = &lobby;
        let threads: Vec<_> = claims
            .iter()
            .map(|(who, hero)| {
                scope.spawn(move || lobby.call(*who, "/claim", Some(json!({"hero": hero}))))
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert!(
        answers.iter().all(|(status, _)| *status == 200),
        "{answers:?}"
    );
    let done = lobby.view(0);
    assert_eq!(done["draft"]["status"], "COMPLETE");
    let game_id = done["game_id"].as_str().unwrap();
    // Everybody joins the same game, each with their own token.
    let mut tokens = Vec::new();
    for who in 0..6 {
        let view = lobby.view(who);
        assert_eq!(view["game_id"], game_id);
        let token = view["game_token"].as_str().unwrap().to_string();
        assert!(!tokens.contains(&token));
        let first = first_message(addr, &format!("/games/{game_id}/ws?token={token}"));
        assert_eq!(first["type"], "STATE_UPDATE");
        tokens.push(token);
    }
}

// ---- 4v4 and 5v5, and the modes that deal the heroes ------------------------------------------------

/// The first view of the game each of `players` (and the spectator) got from the draft, and the
/// number of heroes of each team in it.
fn enter_the_game(lobby: &Lobby, players: usize) -> (usize, usize) {
    let (status, seen) = get(
        lobby.addr,
        &format!("/drafts/{}", lobby.id),
        Some(&lobby.spectator),
    );
    assert_eq!(status, 200);
    let game_id = seen["game_id"].as_str().unwrap().to_string();
    let mut tokens = vec![seen["game_token"].as_str().unwrap().to_string()];
    tokens.extend(
        (0..players).map(|who| lobby.view(who)["game_token"].as_str().unwrap().to_string()),
    );
    let mut sizes = (0, 0);
    for token in &tokens {
        let first = first_message(lobby.addr, &format!("/games/{game_id}/ws?token={token}"));
        assert_eq!(first["type"], "STATE_UPDATE");
        let heroes = |team: &str| {
            first["view"]["teams"][team]["heroes"]
                .as_array()
                .unwrap()
                .len()
        };
        sizes = (heroes("RED"), heroes("BLUE"));
    }
    tokens.sort_unstable();
    tokens.dedup();
    assert_eq!(tokens.len(), players + 1);
    sizes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn four_and_five_a_side_drafts_create_a_game_on_every_map() {
    let addr = start(Config {
        create_limit_per_hour: 10_000,
        ..config()
    })
    .await;
    let (status, maps) = get(addr, "/drafts/maps", None);
    assert_eq!(status, 200);
    for map in maps.as_array().unwrap() {
        for per_team in [4, 5] {
            let lobby = Lobby::open_on(
                addr,
                map.as_str().unwrap(),
                "sequential_ban_pick",
                2 * per_team,
            );
            let view = lobby.run_sequence(lobby.start(per_team));
            for (who, hero) in lobby.claims(&view) {
                let (status, body) = lobby.call(who, "/claim", Some(json!({"hero": hero})));
                assert_eq!(status, 200, "{map}: {body}");
            }
            assert_eq!(lobby.view(0)["draft"]["status"], "COMPLETE", "{map}");
            assert_eq!(enter_the_game(&lobby, 2 * per_team), (per_team, per_team));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_random_start_creates_the_game() {
    let addr = start(config()).await;
    for (players, red) in [(2, 1), (5, 2), (10, 5)] {
        let lobby = Lobby::open(addr, "all_random", players);
        let done = lobby.start(red);
        assert_eq!(done["draft"]["status"], "COMPLETE", "{done}");
        assert_eq!(done["draft"]["first_team"], Value::Null);
        assert_eq!(done["draft"]["offers"], json!({}));
        let mut heroes: Vec<&str> = done["draft"]["players"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["claimed_hero"].as_str().unwrap())
            .collect();
        heroes.sort_unstable();
        heroes.dedup();
        assert_eq!(heroes.len(), players);
        assert_eq!(enter_the_game(&lobby, players), (red, players - red));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn single_draft_keeps_hands_and_picks_secret_until_the_game_starts() {
    let addr = start(config()).await;
    let lobby = Lobby::open(addr, "single_draft", 4);
    let path = |token: &str| format!("/drafts/{}/ws?token={token}", lobby.id);
    lobby.seat(2);
    let mut sockets: Vec<Ws> = [&lobby.tokens[1], &lobby.spectator]
        .iter()
        .map(|token| Ws::connect(addr, &path(token)))
        .collect();
    for socket in &mut sockets {
        socket.recv().unwrap();
    }
    let (status, started) = lobby.call(0, "/start", None);
    assert_eq!(status, 200, "{started}");
    assert_eq!(started["draft"]["status"], "DRAFTING");

    // Only your own hand; the spectator, none.
    let hands: Vec<Vec<String>> = (0..4)
        .map(|who| {
            let offers = lobby.view(who)["draft"]["offers"].clone();
            let mine = offers.as_object().unwrap();
            assert_eq!(mine.keys().collect::<Vec<_>>(), [&format!("p{}", who + 1)]);
            serde_json::from_value(mine.values().next().unwrap().clone()).unwrap()
        })
        .collect();
    assert!(hands.iter().all(|hand| hand.len() == 3));
    let spectator = |lobby: &Lobby| {
        get(
            addr,
            &format!("/drafts/{}", lobby.id),
            Some(&lobby.spectator),
        )
        .1
    };
    assert_eq!(spectator(&lobby)["draft"]["offers"], json!({}));

    let pick = |who: usize, hero: &str| lobby.call(who, "/action", Some(json!({"hero": hero})));
    let (status, refused) = pick(0, &hands[1][0]);
    assert_eq!(
        (status, refused),
        (
            409,
            json!({"detail": format!("Hero '{}' was not dealt to you", hands[1][0])})
        )
    );
    assert_eq!(pick(0, &hands[0][0]).0, 200);
    let (status, changed) = pick(0, &hands[0][1]);
    assert_eq!(status, 200);
    assert_eq!(changed["you"]["claimed_hero"], hands[0][1].as_str());

    // Another player and the spectator see no pick, over REST and over their sockets.
    let nobody_elses_pick = |view: &Value| {
        view["draft"]["players"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["claimed_hero"].is_null())
    };
    assert!(nobody_elses_pick(&lobby.view(1)) && nobody_elses_pick(&spectator(&lobby)));
    for (socket, own) in sockets.iter_mut().zip([Some(&hands[1]), None]) {
        // The start and p1's two picks.
        for _ in 0..3 {
            let seen = socket.recv().unwrap();
            assert!(nobody_elses_pick(&seen), "{seen}");
            let text = seen["draft"].to_string();
            for (who, hand) in hands.iter().enumerate() {
                if own != Some(hand) {
                    assert!(
                        hand.iter().all(|h| !text.contains(&format!("\"{h}\""))),
                        "hand of p{} in {text}",
                        who + 1
                    );
                }
            }
        }
    }

    for (who, hand) in hands.iter().enumerate().skip(1) {
        assert_eq!(pick(who, &hand[0]).0, 200);
    }
    let done = lobby.view(0);
    assert_eq!(done["draft"]["status"], "COMPLETE", "{done}");
    let claimed: Vec<&str> = done["draft"]["players"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["claimed_hero"].as_str().unwrap())
        .collect();
    assert_eq!(
        claimed,
        [&hands[0][1], &hands[1][0], &hands[2][0], &hands[3][0]]
    );
    assert_eq!(done["draft"]["offers"].as_object().unwrap().len(), 4);
    assert_eq!(enter_the_game(&lobby, 4), (2, 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dealt_draft_whose_game_does_not_fit_can_be_tried_again() {
    let addr = start(Config {
        max_games: Some(1),
        ..config()
    })
    .await;
    // The only game has someone connected: nothing can leave to make room.
    let (status, game) = post(
        addr,
        "/games",
        Some(serde_json::from_str(net::NEW_GAME).unwrap()),
        None,
    );
    assert_eq!(status, 201);
    let mut held = Ws::connect(
        addr,
        &format!(
            "/games/{}/ws?token={}",
            game["game_id"].as_str().unwrap(),
            game["spectator_token"].as_str().unwrap()
        ),
    );
    held.recv().unwrap();
    let full = (503, json!({"detail": "Server is full"}));

    let random = Lobby::open(addr, "all_random", 2);
    random.seat(1);
    assert_eq!(random.call(0, "/start", None), full);
    assert_eq!(random.view(0)["draft"]["status"], "LOBBY");
    assert_eq!(
        random.view(0)["draft"]["players"][0]["claimed_hero"],
        Value::Null
    );
    assert_eq!(random.call(0, "/start", None), full);

    let single = Lobby::open(addr, "single_draft", 2);
    let started = single.start(1);
    let hand = |player: &str| started["draft"]["offers"][player][0].clone();
    assert_eq!(
        single
            .call(0, "/action", Some(json!({"hero": hand("p1")})))
            .0,
        200
    );
    let other = single.view(1)["draft"]["offers"]["p2"][0].clone();
    assert_eq!(
        single.call(1, "/action", Some(json!({"hero": other}))),
        full
    );
    let view = single.view(1);
    assert_eq!(view["draft"]["status"], "DRAFTING");
    assert_eq!(view["you"]["claimed_hero"], Value::Null);
}

// ---- The creation limit is just one --------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drafts_and_games_spend_the_same_creation_budget_and_only_when_created() {
    let addr = start(Config {
        create_limit_per_hour: 2,
        ..config()
    })
    .await;
    let draft = |body: Value| post(addr, "/drafts", Some(body), None);
    // Refused before creating: 422, 400 and 404 do not spend.
    assert_eq!(draft(json!({"host_name": " "})).0, 422);
    assert_eq!(draft(json!({"host_name": "Ana", "draft_mode": "x"})).0, 400);
    assert_eq!(
        draft(json!({"host_name": "Ana", "map_name": "nope"})).0,
        404
    );
    assert_eq!(draft(json!({"host_name": "Ana"})).0, 201);
    let (status, _) = post(
        addr,
        "/games",
        Some(serde_json::from_str(net::NEW_GAME).unwrap()),
        None,
    );
    assert_eq!(status, 201);
    let (status, refused) = draft(json!({"host_name": "Ana"}));
    assert_eq!(status, 429, "{refused}");
    assert_eq!(
        refused,
        json!({"detail": "Too many games created from your network; try again in 60 minutes"})
    );
    // The 429 comes after the body (422) and before the rest (400, 404), as in Python.
    assert_eq!(draft(json!({"host_name": " "})).0, 422);
    assert_eq!(draft(json!({"host_name": "Ana", "draft_mode": "x"})).0, 429);
}

// ---- The caps -------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_default_no_draft_leaves_as_in_python() {
    // Decision 5: the product caps are born off; the Pi turns its own on.
    let cfg = Config::default();
    assert_eq!(cfg.max_drafts, None);
    assert_eq!(cfg.draft_ttl, None);
    let addr = start(Config {
        create_limit_per_hour: 10_000,
        ..cfg
    })
    .await;
    let mut first = None;
    for i in 0..70 {
        let (status, created) = post(addr, "/drafts", Some(json!({"host_name": "Ana"})), None);
        assert_eq!(status, 201, "{created}");
        if i == 0 {
            first = Some((
                created["draft_id"].as_str().unwrap().to_string(),
                created["player_token"].as_str().unwrap().to_string(),
            ));
        }
    }
    let (id, token) = first.unwrap();
    // After 70, the first is still there.
    let (status, _) = get(addr, &format!("/drafts/{id}"), Some(&token));
    assert_eq!(status, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn at_the_ceiling_the_oldest_draft_leaves_and_its_sockets_close_with_4004() {
    let addr = start(Config {
        max_drafts: Some(2),
        ..config()
    })
    .await;
    let make = || {
        let (status, created) = post(addr, "/drafts", Some(json!({"host_name": "Ana"})), None);
        assert_eq!(status, 201);
        (
            created["draft_id"].as_str().unwrap().to_string(),
            created["player_token"].as_str().unwrap().to_string(),
        )
    };
    let (old_id, old_token) = make();
    let (second_id, second_token) = make();
    let mut socket = Ws::connect(addr, &format!("/drafts/{old_id}/ws?token={old_token}"));
    assert_eq!(socket.recv().unwrap()["type"], "STATE_UPDATE");
    let (third_id, third_token) = make();
    assert_eq!(
        socket.recv().unwrap_err(),
        (4004, "Draft not found".to_string())
    );
    let path = |id: &str| format!("/drafts/{id}");
    assert_eq!(get(addr, &path(&old_id), Some(&old_token)).0, 401);
    assert_eq!(get(addr, &path(&third_id), Some(&third_token)).0, 200);
    // The second is still there: only the oldest left.
    assert_eq!(get(addr, &path(&second_id), Some(&second_token)).0, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_draft_stops_existing_after_its_validity() {
    let addr = start(Config {
        draft_ttl: Some(Duration::from_millis(700)),
        ..config()
    })
    .await;
    let (_, created) = post(addr, "/drafts", Some(json!({"host_name": "Ana"})), None);
    let id = created["draft_id"].as_str().unwrap();
    let token = created["player_token"].as_str().unwrap();
    let mut socket = Ws::connect(addr, &format!("/drafts/{id}/ws?token={token}"));
    assert_eq!(socket.recv().unwrap()["type"], "STATE_UPDATE");
    let (status, _) = get(addr, &format!("/drafts/{id}"), Some(token));
    assert_eq!(status, 200);
    tokio::time::sleep(Duration::from_millis(900)).await;
    // Expired: it is as if it had never existed (access removes it on the spot).
    let (status, body) = get(addr, &format!("/drafts/{id}"), Some(token));
    assert_eq!((status, body), (401, json!({"detail": "Invalid token"})));
    assert_eq!(
        socket.recv().unwrap_err(),
        (4004, "Draft not found".to_string())
    );
    let first = Ws::connect(addr, &format!("/drafts/{id}/ws?token={token}"))
        .recv()
        .unwrap_err();
    assert_eq!(first, (4001, "Invalid token".to_string()));
    let (status, body) = post(
        addr,
        &format!("/drafts/{id}/join"),
        Some(json!({"display_name": "Bia"})),
        None,
    );
    assert_eq!(
        (status, body),
        (404, json!({"detail": format!("Draft '{id}' not found")}))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_both_ceilings_off_nothing_is_dropped() {
    let addr = start(Config {
        max_drafts: None,
        draft_ttl: None,
        create_limit_per_hour: 10_000,
        ..config()
    })
    .await;
    let mut first = None;
    for i in 0..80 {
        let (status, created) = post(addr, "/drafts", Some(json!({"host_name": "Ana"})), None);
        assert_eq!(status, 201);
        if i == 0 {
            first = Some((
                created["draft_id"].as_str().unwrap().to_string(),
                created["player_token"].as_str().unwrap().to_string(),
            ));
        }
    }
    let (id, token) = first.unwrap();
    assert_eq!(get(addr, &format!("/drafts/{id}"), Some(&token)).0, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spectators_of_a_draft_have_a_ceiling_and_a_player_token_holds_one_socket() {
    let addr = start(Config {
        max_spectators: Some(1),
        ..config()
    })
    .await;
    let lobby = Lobby::open(addr, "simple_draft", 2);
    let path = |token: &str| format!("/drafts/{}/ws?token={token}", lobby.id);
    let mut watching = Ws::connect(addr, &path(&lobby.spectator));
    assert_eq!(watching.recv().unwrap()["type"], "STATE_UPDATE");
    let mut turned_away = Ws::connect(addr, &path(&lobby.spectator));
    assert_eq!(
        turned_away.recv().unwrap_err(),
        (1013, "Try again later".to_string())
    );
    // The same player token: the new socket drops the old one.
    let mut old = Ws::connect(addr, &path(&lobby.tokens[1]));
    assert_eq!(old.recv().unwrap()["type"], "STATE_UPDATE");
    let mut new = Ws::connect(addr, &path(&lobby.tokens[1]));
    assert_eq!(new.recv().unwrap()["type"], "STATE_UPDATE");
    assert_eq!(
        old.recv().unwrap_err(),
        (4002, "Connection superseded by a newer session".to_string())
    );
    // A change reaches the sockets that remained, each from its own point of view.
    let (status, _) = lobby.call(0, "/team", Some(json!({"team": "RED"})));
    assert_eq!(status, 200);
    let seen = watching.recv().unwrap();
    assert_eq!(seen["type"], "STATE_UPDATE");
    assert_eq!(seen["you"], Value::Null);
    assert_eq!(seen["draft"]["players"][0]["team"], "RED");
    let mine = new.recv().unwrap();
    assert_eq!(mine["you"]["id"], "p2");
}

// ---- The draft WebSocket --------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_draft_socket_closes_invalid_links_and_answers_only_get_view() {
    let addr = start(config()).await;
    let lobby = Lobby::open(addr, "simple_draft", 2);
    let other = Lobby::open(addr, "simple_draft", 1);
    let close = |path: String| Ws::connect(addr, &path).recv().unwrap_err();
    assert_eq!(
        close(format!("/drafts/{}/ws", lobby.id)),
        (4001, "Invalid token".to_string())
    );
    assert_eq!(
        close(format!("/drafts/{}/ws?token=zzz", lobby.id)),
        (4001, "Invalid token".to_string())
    );
    assert_eq!(
        close(format!("/drafts/{}/ws?token={}", lobby.id, other.tokens[0])),
        (4003, "Token does not match draft".to_string())
    );
    let mut socket = Ws::connect(
        addr,
        &format!("/drafts/{}/ws?token={}", lobby.id, lobby.tokens[0]),
    );
    let first = socket.recv().unwrap();
    assert_eq!(first["type"], "STATE_UPDATE");
    assert_eq!(first["you"]["is_host"], true);
    socket.send_text(r#"{"type": "GET_VIEW"}"#);
    assert_eq!(socket.recv().unwrap(), first);
    socket.send_text("nope");
    assert_eq!(
        socket.recv().unwrap(),
        json!({"type": "ERROR", "detail": "Invalid JSON"})
    );
    for text in [r#"{"type": "CLAIM"}"#, "[]", "null", r#""GET_VIEW""#] {
        socket.send_text(text);
        assert_eq!(
            socket.recv().unwrap(),
            json!({"type": "ERROR", "detail": "Draft WS is read-only; mutate via REST. Send {\"type\": \"GET_VIEW\"} to refresh."}),
            "{text}"
        );
    }
}
