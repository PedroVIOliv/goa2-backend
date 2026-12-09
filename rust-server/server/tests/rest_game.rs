//! As rotas REST das jogadas (`routes_games.py`): a ordem das conferências do FastAPI (corpo, token,
//! campos, espectador, regra), os status e textos de cada recusa, o formato das respostas e o que o
//! Python **não** faz por esta porta (transmitir a jogada aos outros). A sonda
//! `tools/servidor/gravar_rest.py` confere o resto contra o Python.

use goa2_server::config::Config;
#[path = "support/net.rs"]
mod net;
use net::{Ws, http, json_of, start, ws_path};
use serde_json::{Value, json};
use std::net::SocketAddr;

const GAME: &str = r#"{"map_name":"forgotten_island","red_heroes":["Arien"],"blue_heroes":["Brogan"],"game_type":"LONG","cheats_enabled":true}"#;

struct Table {
    addr: SocketAddr,
    id: String,
    arien: String,
    brogan: String,
    spectator: String,
}

impl Table {
    async fn new() -> Table {
        let addr = start(Config::default()).await;
        let (status, body) = http(addr, "POST", "/games", Some(GAME), None);
        assert_eq!(status, 201, "{body}");
        let created = json_of(&body);
        let token = |hero: &str| {
            created["player_tokens"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["hero_id"] == hero)
                .map(|p| p["token"].as_str().unwrap().to_string())
                .unwrap()
        };
        Table {
            addr,
            id: created["game_id"].as_str().unwrap().to_string(),
            arien: token("hero_arien"),
            brogan: token("hero_brogan"),
            spectator: created["spectator_token"].as_str().unwrap().to_string(),
        }
    }

    fn call(
        &self,
        method: &str,
        route: &str,
        body: Option<&str>,
        token: Option<&str>,
    ) -> (u16, Value) {
        let path = format!("/games/{}{route}", self.id);
        let (status, text) = http(self.addr, method, &path, body, token);
        (status, json_of(&text))
    }

    /// A mão de um herói, vista por ele.
    fn hand(&self, token: &str, hero: &str) -> Vec<String> {
        let (status, view) = self.call("GET", "", None, Some(token));
        assert_eq!(status, 200);
        view["view"]["teams"]
            .as_object()
            .unwrap()
            .values()
            .flat_map(|t| t["heroes"].as_array().unwrap())
            .find(|h| h["id"] == hero)
            .unwrap()["hand"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap().to_string())
            .collect()
    }
}

fn detail(reply: &(u16, Value)) -> (u16, &str) {
    (
        reply.0,
        reply.1["detail"].as_str().unwrap_or("<sem detail>"),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rest_routes_check_in_the_order_of_fastapi() {
    let t = Table::new().await;
    let a = Some(t.arien.as_str());
    let spectator = Some(t.spectator.as_str());

    // Sem token, token que não existe e token de outra partida: 401, 401 e 403.
    for route in [
        "",
        "/ready",
        "/cards",
        "/uncommit",
        "/pass",
        "/planning-done",
        "/input",
        "/advance",
        "/rollback",
        "/cheats/gold",
    ] {
        let method = if route.is_empty() { "GET" } else { "POST" };
        let body = (!route.is_empty()).then_some("{}");
        assert_eq!(
            detail(&t.call(method, route, body, None)),
            (401, "Missing or invalid Authorization header"),
            "{route}"
        );
        assert_eq!(
            detail(&t.call(method, route, body, Some("nada"))),
            (401, "Invalid token")
        );
    }
    let other = json_of(&http(t.addr, "POST", "/games", Some(GAME), None).1);
    let foreign = other["player_tokens"][0]["token"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        detail(&t.call("GET", "", None, Some(&foreign))),
        (403, "Token does not match this game")
    );

    // O JSON torto é 422 antes de qualquer autenticação; campos errados, depois dela.
    let torto = t.call("POST", "/cards", Some("{nao e json"), None);
    assert_eq!(torto.0, 422);
    assert_eq!(torto.1["detail"][0]["type"], "json_invalid");
    assert_eq!(
        t.call("POST", "/cards", Some(r#"{"card_id": 7}"#), None).0,
        401
    );
    let tipo = t.call("POST", "/cards", Some(r#"{"card_id": 7}"#), a);
    assert_eq!(tipo.0, 422);
    assert_eq!(
        tipo.1["detail"][0],
        json!({"type": "string_type", "loc": ["body", "card_id"], "msg": "Input should be a valid string", "input": 7})
    );
    let vazio = t.call(
        "POST",
        "/input",
        Some(r#"{"request_id": "", "selection": 1}"#),
        a,
    );
    assert_eq!(vazio.1["detail"][0]["type"], "string_too_short");
    assert_eq!(vazio.1["detail"][0]["ctx"], json!({"min_length": 1}));
    assert_eq!(
        t.call(
            "POST",
            "/cheats/gold",
            Some(r#"{"hero_id": "hero_arien"}"#),
            a
        )
        .1["detail"][0]["type"],
        "missing"
    );

    // O espectador só lê; cada rota tem o texto dela.
    for (route, text) in [
        ("/ready", "Spectators cannot change ready state"),
        ("/cards", "Spectators cannot commit cards"),
        ("/uncommit", "Spectators cannot uncommit cards"),
        ("/pass", "Spectators cannot pass"),
        ("/planning-done", "Spectators cannot finish planning"),
        ("/input", "Spectators cannot submit input"),
        ("/advance", "Spectators cannot advance"),
        ("/rollback", "Spectators cannot rollback"),
        ("/cheats/gold", "Spectators cannot use cheats"),
    ] {
        let body = r#"{"card_id":"x","request_id":"x","hero_id":"x","amount":1}"#;
        assert_eq!(
            detail(&t.call("POST", route, Some(body), spectator)),
            (403, text)
        );
    }
    assert_eq!(t.call("GET", "", None, spectator).0, 200);
    assert_eq!(t.call("PUT", "", None, a).0, 405);
    assert_eq!(t.call("GET", "/cards", None, a).0, 405);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_of_planning_over_rest_and_the_rules_that_refuse() {
    let t = Table::new().await;
    let (a, b) = (Some(t.arien.as_str()), Some(t.brogan.as_str()));

    // `GameViewResponse`: as cinco chaves, nesta ordem.
    let (status, view) = t.call("GET", "", None, a);
    assert_eq!(status, 200);
    let keys: Vec<&str> = view
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "view",
            "input_request",
            "awaiting_input",
            "winner",
            "hero_names"
        ]
    );
    assert_eq!(view["view"]["phase"], "PLANNING");
    assert_eq!(view["winner"], Value::Null);

    // Recusas de regra no planejamento, cada uma com o status do Python.
    assert_eq!(
        detail(&t.call("POST", "/ready", Some("{}"), a)),
        (400, "This match does not use time controls")
    );
    assert_eq!(
        detail(&t.call("POST", "/cards", Some(r#"{"card_id":"nao_existe"}"#), a)),
        (404, "Card 'nao_existe' not in hero_arien's hand")
    );
    assert_eq!(t.call("POST", "/uncommit", None, a).0, 400);
    assert_eq!(t.call("POST", "/planning-done", None, a).0, 400);
    assert_eq!(
        detail(&t.call("POST", "/advance", None, a)),
        (
            400,
            "Cannot advance() during PLANNING. Use commit_card() or pass_turn()."
        )
    );
    assert_eq!(
        detail(&t.call("POST", "/rollback", None, a)),
        (400, "No active resolution to rollback")
    );
    assert_eq!(t.call("POST", "/pass", None, a).0, 400);
    // Ouro de trapaça: herói que não existe (404), quantia ruim (400) e certo (200, sem `awaiting_input`).
    assert_eq!(
        detail(&t.call(
            "POST",
            "/cheats/gold",
            Some(r#"{"hero_id":"ninguem","amount":5}"#),
            a
        )),
        (404, "Hero 'ninguem' not found")
    );
    assert_eq!(
        detail(&t.call(
            "POST",
            "/cheats/gold",
            Some(r#"{"hero_id":"hero_arien","amount":0}"#),
            a
        )),
        (400, "Amount must be a positive integer")
    );
    let gold = t.call(
        "POST",
        "/cheats/gold",
        Some(r#"{"hero_id":"hero_brogan","amount":"3"}"#),
        a,
    );
    assert_eq!(gold.0, 200, "{}", gold.1);
    let keys: Vec<&str> = gold
        .1
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "result_type",
            "current_phase",
            "events",
            "input_request",
            "awaiting_input",
            "winner"
        ]
    );
    assert_eq!(
        gold.1["events"][0]["metadata"],
        json!({"amount": 3, "reason": "cheat"})
    );
    assert_eq!(gold.1["awaiting_input"], json!([]));

    // Jogar, repetir (409), desfazer, desfazer de novo (400) e jogar outra.
    let hand = t.hand(&t.arien, "hero_arien");
    let commit = |card: &str| {
        t.call(
            "POST",
            "/cards",
            Some(&json!({"card_id": card}).to_string()),
            a,
        )
    };
    let first = commit(&hand[0]);
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["result_type"], "ACTION_COMPLETE");
    assert_eq!(first.1["current_phase"], "PLANNING");
    assert_eq!(
        detail(&commit(&hand[1])),
        (409, "hero_arien has already committed a card this turn")
    );
    assert_eq!(t.call("POST", "/uncommit", None, a).0, 200);
    assert_eq!(t.call("POST", "/uncommit", None, a).0, 400);
    assert_eq!(commit(&hand[1]).0, 200);
    // O outro herói confirma: a fase muda e o pedido de quem decide vem na resposta.
    let other_hand = t.hand(&t.brogan, "hero_brogan");
    let last = t.call(
        "POST",
        "/cards",
        Some(&json!({"card_id": other_hand[0]}).to_string()),
        b,
    );
    assert_eq!(last.0, 200, "{}", last.1);
    assert_ne!(last.1["current_phase"], "PLANNING");
    // Fora do planejamento: 409 com o texto do motor.
    assert_eq!(
        detail(&t.call("POST", "/cards", Some(r#"{"card_id":"x"}"#), a)),
        (
            409,
            &*format!(
                "Expected phase PLANNING, but game is in {}",
                last.1["current_phase"].as_str().unwrap()
            )
        )
    );
    assert_eq!(
        t.call(
            "POST",
            "/cheats/gold",
            Some(r#"{"hero_id":"hero_arien","amount":1}"#),
            a
        )
        .0,
        409
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn input_and_rollback_over_rest_refuse_like_the_python() {
    let t = Table::new().await;
    let (a, b) = (Some(t.arien.as_str()), Some(t.brogan.as_str()));
    for (token, hero) in [(&t.arien, "hero_arien"), (&t.brogan, "hero_brogan")] {
        let card = &t.hand(token, hero)[0];
        let sent = t.call(
            "POST",
            "/cards",
            Some(&json!({"card_id": card}).to_string()),
            Some(token),
        );
        assert_eq!(sent.0, 200, "{}", sent.1);
    }
    // Quem decide agora: a visão de cada um diz quem é esperado.
    let (_, view) = t.call("GET", "", None, a);
    let waiting = view["awaiting_input"][0].as_str().unwrap().to_string();
    let (who, other) = if waiting == "hero_arien" {
        (a, b)
    } else {
        (b, a)
    };
    let request = t.call("GET", "", None, who).1["input_request"].clone();
    let request_id = request["request_id"].as_str().unwrap().to_string();

    // O outro herói não responde nem desfaz: 403, e o do `rollback` tem o texto próprio.
    let wrong = json!({"request_id": request_id, "selection": 1}).to_string();
    let refused = t.call("POST", "/input", Some(&wrong), other);
    assert_eq!(refused.0, 403, "{}", refused.1);
    assert!(
        refused.1["detail"]
            .as_str()
            .unwrap()
            .starts_with("Input expected from '")
    );
    assert_eq!(
        detail(&t.call("POST", "/rollback", None, other)),
        (403, "Only the current actor can rollback")
    );
    // `request_id` velho: 400 (o `ValueError` do motor).
    let stale = json!({"request_id": "0".repeat(32), "selection": 1}).to_string();
    let reply = t.call("POST", "/input", Some(&stale), who);
    assert_eq!(reply.0, 400, "{}", reply.1);
    // Certo: 200, com os seis campos.
    let option = match request["type"].as_str().unwrap() {
        "CHOOSE_ACTION" | "SELECT_OPTION" => request["options"][0]["id"].clone(),
        "CHOOSE_ACTOR" => request["player_ids"][0].clone(),
        _ => request["valid_options"][0].clone(),
    };
    let body = json!({"request_id": request_id, "selection": option}).to_string();
    let answered = t.call("POST", "/input", Some(&body), who);
    assert_eq!(answered.0, 200, "{}", answered.1);
    let keys: Vec<&str> = answered
        .1
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "result_type",
            "current_phase",
            "events",
            "input_request",
            "awaiting_input",
            "winner"
        ]
    );
    // A mesma resposta de novo: o pedido já não é aquele.
    assert_eq!(t.call("POST", "/input", Some(&body), who).0, 400);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rest_move_is_not_broadcast_to_the_sockets() {
    let t = Table::new().await;
    let mut brogan = Ws::connect(t.addr, &ws_path(&t.id, &t.brogan));
    assert_eq!(brogan.recv().unwrap()["type"], "STATE_UPDATE");
    let card = &t.hand(&t.arien, "hero_arien")[0];
    let sent = t.call(
        "POST",
        "/cards",
        Some(&json!({"card_id": card}).to_string()),
        Some(&t.arien),
    );
    assert_eq!(sent.0, 200, "{}", sent.1);
    // O Python não manda a jogada feita pelo REST a quem está no WebSocket: o que ele vê só muda
    // na próxima `GET_VIEW` (ou jogada).
    assert!(brogan.try_next().is_none(), "o REST não transmite a jogada");
    brogan.send(&json!({"type": "GET_VIEW"}));
    let view = brogan.recv().unwrap();
    assert_eq!(view["type"], "STATE_UPDATE");
    assert!(view["view"]["teams"].to_string().contains("hero_arien"));
}

/// O replay de uma partida com relógio mostra as regras dele (`view.time_control`) e nenhum relógio
/// (`view.clock` nulo): `build_session_from_setup` do Python. Sem isso a visão do replay perdia o
/// `time_control` que a conferência de `/replays/{id}/state` achou no Python.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replay_of_a_timed_game_shows_its_time_control_and_no_clock() {
    use goa2_server::config::Admin;
    use goa2_server::store::Store;
    let dir = std::env::temp_dir().join(format!("goa2-replay-clock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let config = Config {
        store: Some(Store {
            replays: dir.join("replays"),
            games: dir.join("games"),
        }),
        admin: Admin::Open,
        ..Config::default()
    };
    let addr = start(config).await;
    let control = json!({
        "planning_allowance_seconds": 30, "resolution_allowance_seconds": 3,
        "initiative_bonus_seconds": 0, "response_grant_seconds": 3,
        "initial_time_bank_seconds": 0, "time_bank_increment_seconds": 0,
        "max_time_bank_seconds": 0, "upgrade_allowance_seconds": 3,
        "automatic_turn_limit": 0, "enforce_timeouts": true,
    });
    let body = json!({
        "map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
        "game_type": "LONG", "time_control": control,
    })
    .to_string();
    let (status, created) = http(addr, "POST", "/games", Some(&body), None);
    assert_eq!(status, 201, "{created}");
    let id = json_of(&created)["game_id"].as_str().unwrap().to_string();
    let (status, text) = http(addr, "GET", &format!("/replays/{id}/state"), None, None);
    assert_eq!(status, 200, "{text}");
    let view = &json_of(&text)["view"];
    assert_eq!(view["time_control"], control);
    assert!(view["clock"].is_null());
    let _ = std::fs::remove_dir_all(&dir);
}
