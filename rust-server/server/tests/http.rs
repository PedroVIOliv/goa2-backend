//! The real server, on any port, spoken to by a minimal client (just the standard
//! library): REST routes, invalid link closes (4001, 4003), playing over WebSocket and
//! socket replacement (4002). The session probe (`tools/servidor/`) checks the rest against
//! Python.

use goa2_server::config::Config;
#[path = "support/net.rs"]
mod net;
use net::{NEW_GAME, Ws, create, http, http_full, json_of, start, ws_path};
use serde_json::{Value, json};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_routes() {
    let addr = start(Config::default()).await;

    let (status, body) = http(addr, "GET", "/heroes", None, None);
    assert_eq!(status, 200);
    let names: Vec<String> = serde_json::from_value(json_of(&body)).unwrap();
    assert!(names.contains(&"Arien".to_string()) && !names.contains(&"Cordelia".to_string()));
    // `include_playtest` returns the same list: the beta hero is out of the plan.
    assert_eq!(
        http(addr, "GET", "/heroes?include_playtest=true", None, None).1,
        body
    );

    let meta = json_of(&http(addr, "GET", "/heroes/metadata", None, None).1);
    assert_eq!(meta.as_array().unwrap().len(), names.len());
    assert_eq!(meta[0], json!({"id": "Arien", "difficulty_stars": 1}));

    let maps = json_of(&http(addr, "GET", "/drafts/maps", None, None).1);
    assert!(
        maps.as_array()
            .unwrap()
            .contains(&json!("forgotten_island"))
    );

    // The overrides catalog: Python's body, 19 operations sorted by (family, name).
    let (status, body) = http(addr, "GET", "/overrides/schema", None, None);
    assert_eq!(status, 200);
    let schema = json_of(&body);
    let ops = schema["ops"].as_array().unwrap();
    assert_eq!(ops.len(), 19);
    let keys: Vec<(&str, &str)> = ops
        .iter()
        .map(|o| (o["family"].as_str().unwrap(), o["name"].as_str().unwrap()))
        .collect();
    assert!(keys.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
    assert_eq!(ops[0]["name"], "add_effect");
    assert_eq!(ops[0]["args_schema"]["required"], json!(["effect"]));
    assert_eq!(
        http(addr, "POST", "/overrides/schema", None, None).0,
        405,
        "only GET"
    );

    assert_eq!(
        http(addr, "GET", "/nao-existe", None, None),
        (404, r#"{"detail":"Not Found"}"#.into())
    );
    assert_eq!(
        http(addr, "PUT", "/games", None, None),
        (405, r#"{"detail":"Method Not Allowed"}"#.into())
    );
    let (status, body) = http(addr, "POST", "/games", Some(r#"{"map_name":3}"#), None);
    assert_eq!(status, 422);
    assert_eq!(
        json_of(&body)["detail"][0]["loc"],
        json!(["body", "map_name"])
    );
    assert_eq!(json_of(&body)["detail"].as_array().unwrap().len(), 3);
    let unknown = r#"{"map_name":"nao_existe","red_heroes":["Arien"],"blue_heroes":["Brogan"]}"#;
    assert_eq!(
        http(addr, "POST", "/games", Some(unknown), None),
        (404, r#"{"detail":"Map 'nao_existe' not found"}"#.into())
    );
    let no_hero = r#"{"red_heroes":["Fulano"],"blue_heroes":["Brogan"]}"#;
    assert_eq!(
        http(addr, "POST", "/games", Some(no_hero), None),
        (
            400,
            r#"{"detail":"Hero 'Fulano' not found in registry."}"#.into()
        )
    );
    let bad_type = r#"{"red_heroes":["Arien"],"blue_heroes":["Brogan"],"game_type":"X"}"#;
    assert_eq!(
        http(addr, "POST", "/games", Some(bad_type), None),
        (
            400,
            r#"{"detail":"Invalid game_type 'X'. Must be QUICK or LONG."}"#.into()
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_game_and_spectator_token() {
    let addr = start(Config::default()).await;
    let created = create(addr);
    let game = created["game_id"].as_str().unwrap();
    assert_eq!(game.len(), 12);
    let tokens = created["player_tokens"].as_array().unwrap();
    assert_eq!(tokens[0]["hero_id"], "hero_arien");
    assert_eq!(tokens[1]["hero_id"], "hero_brogan");
    let player = tokens[0]["token"].as_str().unwrap();
    let spectator = created["spectator_token"].as_str().unwrap();

    let path = format!("/games/{game}/spectator-token");
    assert_eq!(http(addr, "GET", &path, None, None).0, 401);
    assert_eq!(
        http(addr, "GET", &path, None, Some("nothing")),
        (401, r#"{"detail":"Invalid token"}"#.into())
    );
    let (status, body) = http(addr, "GET", &path, None, Some(player));
    assert_eq!(status, 200);
    assert_eq!(
        json_of(&body),
        json!({"game_id": game, "spectator_token": spectator})
    );
    let other = format!("/games/{}/spectator-token", "000000000000");
    assert_eq!(http(addr, "GET", &other, None, Some(player)).0, 403);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_links_are_accepted_then_closed_with_the_right_code() {
    let addr = start(Config::default()).await;
    let created = create(addr);
    let game = created["game_id"].as_str().unwrap();
    let spectator = created["spectator_token"].as_str().unwrap();

    assert_eq!(
        Ws::connect(addr, &ws_path(game, "nothing")).recv(),
        Err((4001, "Invalid token".into()))
    );
    assert_eq!(
        Ws::connect(addr, &format!("/games/{game}/ws")).recv(),
        Err((4001, "Invalid token".into()))
    );
    assert_eq!(
        Ws::connect(addr, &ws_path("other", spectator)).recv(),
        Err((4003, "Token does not match game".into()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn play_over_websocket_and_replace_the_socket() {
    let addr = start(Config::default()).await;
    let created = create(addr);
    let game = created["game_id"].as_str().unwrap();
    let tokens = created["player_tokens"].as_array().unwrap();
    let arien = tokens[0]["token"].as_str().unwrap();
    let spectator = created["spectator_token"].as_str().unwrap();

    let mut a = Ws::connect(addr, &ws_path(game, arien));
    let first = a.recv().unwrap();
    assert_eq!(first["type"], "STATE_UPDATE");
    assert_eq!(first["awaiting_input"], json!([]));
    let mut s = Ws::connect(addr, &ws_path(game, spectator));
    assert_eq!(s.recv().unwrap()["type"], "STATE_UPDATE");

    // Spectator only watches.
    s.send(&json!({"type": "PASS_TURN"}));
    assert_eq!(
        s.recv().unwrap(),
        json!({"type": "ERROR", "detail": "Spectators can only GET_VIEW"})
    );
    // Unknown type and bad JSON.
    a.send(&json!({"type": "NAO_EXISTE", "client_action_id": "x1"}));
    assert_eq!(
        a.recv().unwrap(),
        json!({"type": "ERROR", "detail": "Unknown message type: NAO_EXISTE", "client_action_id": "x1"})
    );
    // Playing a card: ACTION_RESULT, then the author's STATE_UPDATE; the spectator receives theirs.
    let card = first["view"]["teams"]["RED"]["heroes"][0]["hand"][0]["id"]
        .as_str()
        .unwrap();
    a.send(&json!({"type": "COMMIT_CARD", "card_id": card, "client_action_id": "c1"}));
    let result = a.recv().unwrap();
    assert_eq!(result["type"], "ACTION_RESULT");
    assert_eq!(result["client_action_id"], "c1");
    let update = a.recv().unwrap();
    assert_eq!(update["type"], "STATE_UPDATE");
    assert_eq!(update["client_action_id"], "c1");
    assert_eq!(s.recv().unwrap()["type"], "STATE_UPDATE");
    // The same card again: the engine refuses.
    a.send(&json!({"type": "COMMIT_CARD", "card_id": card}));
    assert_eq!(a.recv().unwrap()["type"], "ERROR");

    // A new socket on the same token drops the old one with 4002 and receives the whole state.
    let mut b = Ws::connect(addr, &ws_path(game, arien));
    assert_eq!(b.recv().unwrap()["type"], "STATE_UPDATE");
    assert_eq!(
        a.recv(),
        Err((4002, "Connection superseded by a newer session".into()))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cheats_enabled_turns_cheats_gold_on_for_that_game_only() {
    let addr = start(Config::default()).await;
    let cheating = NEW_GAME.replace(r#""game_type""#, r#""cheats_enabled":true,"game_type""#);
    let (status, body) = http(addr, "POST", "/games", Some(&cheating), None);
    assert_eq!(status, 201, "{body}");
    let on = json_of(&body);
    let off = create(addr);

    // Joins as Arien and asks for gold: returns the socket, the view mark and the first answer.
    let gold = |game: &Value| {
        let mine = game["player_tokens"][0]["token"].as_str().unwrap();
        let id = game["game_id"].as_str().unwrap();
        let mut ws = Ws::connect(addr, &ws_path(id, mine));
        let first = ws.recv().unwrap();
        ws.send(
            &json!({"type": "CHEATS_GOLD", "hero_id": "hero_arien", "amount": 2,
                        "client_action_id": "g1"}),
        );
        let reply = ws.recv().unwrap();
        (ws, first["view"]["cheats_enabled"].clone(), reply)
    };
    let (mut ws, flag, reply) = gold(&on);
    assert_eq!(flag, true);
    assert_eq!(reply["type"], "ACTION_RESULT");
    assert_eq!(reply["events"][0]["event_type"], "GOLD_GAINED");
    assert!(reply.get("awaiting_input").is_none());
    assert_eq!(ws.recv().unwrap()["type"], "STATE_UPDATE");

    let (mut ws, flag, reply) = gold(&off);
    assert_eq!(flag, false);
    assert_eq!(
        reply,
        json!({"type": "ERROR", "detail": "Cheats are not enabled for this game",
               "client_action_id": "g1"})
    );
    // The refusal is returned, not raised: the `STATE_UPDATE` still arrives.
    assert_eq!(ws.recv().unwrap()["type"], "STATE_UPDATE");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overrides_history_needs_a_token_of_this_game() {
    let addr = start(Config::default()).await;
    let created = create(addr);
    let game = created["game_id"].as_str().unwrap();
    let player = created["player_tokens"][0]["token"].as_str().unwrap();
    let spectator = created["spectator_token"].as_str().unwrap();
    let path = format!("/games/{game}/overrides/history");

    assert_eq!(http(addr, "GET", &path, None, None).0, 401);
    assert_eq!(
        http(addr, "GET", &path, None, Some("nothing")),
        (401, r#"{"detail":"Invalid token"}"#.into())
    );
    // No log (the library's configuration leaves the disk off): empty list, for everyone.
    for token in [player, spectator] {
        let (status, body) = http(addr, "GET", &path, None, Some(token));
        assert_eq!(status, 200);
        assert_eq!(json_of(&body), json!({"total": 0, "decisions": []}));
    }
    // A token from another game does not read this one (Python allows it; it is an intentional difference).
    let other = create(addr);
    let stranger = other["spectator_token"].as_str().unwrap();
    assert_eq!(http(addr, "GET", &path, None, Some(stranger)).0, 403);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn time_control_is_validated_and_shows_up_in_the_view() {
    let addr = start(Config::default()).await;
    let timed = |config: &str| {
        NEW_GAME.replace(
            r#""game_type""#,
            &format!(r#""time_control":{config},"game_type""#),
        )
    };

    // Missing required field, negative and max bank smaller than the initial: 422 in Pydantic's format.
    let (status, body) = http(addr, "POST", "/games", Some(&timed("{}")), None);
    assert_eq!(status, 422);
    let detail = json_of(&body)["detail"].clone();
    assert_eq!(
        detail[0]["loc"],
        json!(["body", "time_control", "planning_allowance_seconds"])
    );
    assert_eq!(detail[0]["type"], "missing");
    let base = |planning: i64, initial: i64, max: i64| {
        format!(
            r#"{{"planning_allowance_seconds":{planning},"resolution_allowance_seconds":1,"response_grant_seconds":1,"initial_time_bank_seconds":{initial},"time_bank_increment_seconds":0,"max_time_bank_seconds":{max},"upgrade_allowance_seconds":1}}"#
        )
    };
    let (status, body) = http(addr, "POST", "/games", Some(&timed(&base(-1, 0, 0))), None);
    assert_eq!(status, 422);
    assert_eq!(json_of(&body)["detail"][0]["type"], "greater_than_equal");
    let (status, body) = http(addr, "POST", "/games", Some(&timed(&base(5, 9, 1))), None);
    assert_eq!(status, 422, "{body}");
    assert_eq!(json_of(&body)["detail"][0]["type"], "value_error");

    // A value that is not an object: the type of a request body (checked against Python).
    let (status, body) = http(addr, "POST", "/games", Some(&timed("7")), None);
    assert_eq!(status, 422);
    assert_eq!(json_of(&body)["detail"][0]["type"], "model_attributes_type");

    // Valid: 201, and the view carries the `time_control` and the clock waiting for the players.
    let (status, body) = http(addr, "POST", "/games", Some(&timed(&base(30, 0, 0))), None);
    assert_eq!(status, 201, "{body}");
    let created = json_of(&body);
    let game = created["game_id"].as_str().unwrap();
    let arien = created["player_tokens"][0]["token"].as_str().unwrap();
    let first = Ws::connect(addr, &ws_path(game, arien)).recv().unwrap();
    assert_eq!(
        first["view"]["time_control"]["planning_allowance_seconds"],
        30
    );
    assert_eq!(first["view"]["time_control"]["automatic_turn_limit"], 2);
    assert_eq!(first["view"]["clock"]["status"], "WAITING_FOR_PLAYERS");

    // Without `time_control`: both fields stay `null` and `SET_READY` is refused.
    let plain = create(addr);
    let game = plain["game_id"].as_str().unwrap();
    let token = plain["player_tokens"][0]["token"].as_str().unwrap();
    let mut ws = Ws::connect(addr, &ws_path(game, token));
    let first = ws.recv().unwrap();
    assert!(first["view"]["time_control"].is_null() && first["view"]["clock"].is_null());
    ws.send(&json!({"type": "SET_READY", "ready": true}));
    assert_eq!(
        ws.recv().unwrap(),
        json!({"type": "ERROR", "detail": "This match does not use time controls"})
    );
}

/// The optional CORS (`GOA2_CORS_ORIGINS`, `GOA2_CORS_ORIGIN_REGEX`) answers like Starlette's
/// `CORSMiddleware`; the probe `tools/servidor/sonda_cors.py` checks the whole script
/// against Python (270 equal lines). Off, no CORS header appears.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cors_is_off_by_default_and_follows_the_starlette_middleware_when_on() {
    use goa2_server::cors::Cors;
    let header = |head: &str, name: &str| {
        head.lines()
            .find_map(|l| {
                l.split_once(": ")
                    .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            })
            .map(|(_, v)| v.to_string())
    };
    let preflight = [
        ("Origin", "http://app.test"),
        ("Access-Control-Request-Method", "POST"),
        ("Access-Control-Request-Headers", "content-type, x-other"),
    ];

    let off = start(Config::default()).await;
    let origin = [("Origin", "http://app.test")];
    let (status, head, _) = http_full(off, "GET", "/heroes", None, None, &origin);
    assert_eq!(status, 200);
    assert_eq!(header(&head, "access-control-allow-origin"), None);
    assert_eq!(
        http_full(off, "OPTIONS", "/games", None, None, &preflight).0,
        405
    );

    let config = Config {
        cors: Cors::from_vars("http://app.test", r"https://.*\.dev\.test")
            .unwrap()
            .map(std::sync::Arc::new),
        ..Config::default()
    };
    let on = start(config).await;
    // Preflight: 200 `OK`, the origin and the requested headers returned, all the methods.
    let (status, head, body) = http_full(on, "OPTIONS", "/games", None, None, &preflight);
    assert_eq!((status, body.as_str()), (200, "OK"));
    let get = |name: &str| header(&head, name);
    assert_eq!(
        get("access-control-allow-origin").as_deref(),
        Some("http://app.test")
    );
    assert_eq!(
        get("access-control-allow-credentials").as_deref(),
        Some("true")
    );
    assert_eq!(
        get("access-control-allow-headers").as_deref(),
        Some("content-type, x-other")
    );
    assert_eq!(get("access-control-max-age").as_deref(), Some("600"));
    assert_eq!(get("vary").as_deref(), Some("Origin"));
    assert_eq!(
        get("access-control-allow-methods").as_deref(),
        Some("DELETE, GET, HEAD, OPTIONS, PATCH, POST, PUT")
    );
    // Origin outside the list and a method the server does not have: 400 with what was refused.
    let bad = [
        ("Origin", "http://evil.test"),
        ("Access-Control-Request-Method", "FOO"),
    ];
    let (status, head, body) = http_full(on, "OPTIONS", "/games", None, None, &bad);
    assert_eq!(
        (status, body.as_str()),
        (400, "Disallowed CORS origin, method")
    );
    assert_eq!(header(&head, "access-control-allow-origin"), None);
    // Ordinary response: the credentials whenever there is an `Origin`, the origin only if allowed (regex
    // included), and the 404 carries it too.
    for (origin, allowed) in [
        ("http://app.test", true),
        ("https://x.dev.test", true),
        ("http://evil.test", false),
    ] {
        let extra = [("Origin", origin)];
        let (_, head, _) = http_full(on, "GET", "/nao-existe", None, None, &extra);
        assert_eq!(
            header(&head, "access-control-allow-credentials").as_deref(),
            Some("true")
        );
        assert_eq!(
            header(&head, "access-control-allow-origin").is_some(),
            allowed,
            "{origin}"
        );
    }
    let (_, head, _) = http_full(on, "GET", "/heroes", None, None, &[]);
    assert_eq!(header(&head, "access-control-allow-credentials"), None);
}
