//! O draft (F10) pela rede: o servidor de verdade numa porta, falado pelo cliente mínimo de
//! `support/net.rs`. Um draft de cada modo até a partida, o `claim` que cria a partida (o último de
//! vários ao mesmo tempo), o limite de criação que o draft divide com as partidas, e os tetos da
//! seção 2.4 do desenho, cada um estourado de propósito: o número de rascunhos, a validade deles e os
//! espectadores do WebSocket. As regras do draft têm testes próprios em `src/draft.rs`; a
//! conferência de cada resposta contra o Python é a sonda `tools/servidor/gravar_draft.py`.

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

/// Um rascunho: o anfitrião é o `p1`; `tokens[i]` é o de `p{i+1}`.
struct Lobby {
    addr: SocketAddr,
    id: String,
    tokens: Vec<String>,
    spectator: String,
}

impl Lobby {
    fn open(addr: SocketAddr, mode: &str, players: usize) -> Lobby {
        let body = json!({"host_name": "Ana", "draft_mode": mode, "game_type": "QUICK"});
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

    /// Os times (`red` jogadores no vermelho, o resto no azul) e o `start`.
    fn start(&self, red: usize) -> Value {
        for who in 0..self.tokens.len() {
            let team = if who < red { "RED" } else { "BLUE" };
            let (status, body) = self.call(who, "/team", Some(json!({"team": team})));
            assert_eq!(status, 200, "{body}");
        }
        let (status, view) = self.call(0, "/start", None);
        assert_eq!(status, 200, "{view}");
        view
    }

    /// Bans e escolhas até os `claim`: sempre o primeiro herói livre do elenco.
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

    /// O que cada jogador pega: o k-ésimo do time, a k-ésima escolha do time.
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
    Ws::connect(addr, path).recv().expect("primeira mensagem")
}

// ---- Um draft de cada modo, até a partida ----------------------------------------------------------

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
        // Cada jogador vê o token da partida dele; o espectador, o da partida inteira.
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
        // Completo: nada mais muda.
        let (status, late) = post(
            addr,
            &format!("/drafts/{}/join", lobby.id),
            Some(json!({"display_name": "Tarde"})),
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
    // Todos entram na mesma partida, cada um com o token dele.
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

// ---- O limite de criação é um só ------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn drafts_and_games_spend_the_same_creation_budget_and_only_when_created() {
    let addr = start(Config {
        create_limit_per_hour: 2,
        ..config()
    })
    .await;
    let draft = |body: Value| post(addr, "/drafts", Some(body), None);
    // Recusados antes de criar: 422, 400 e 404 não gastam.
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
    // O 429 vem depois do corpo (422) e antes do resto (400, 404), como no Python.
    assert_eq!(draft(json!({"host_name": " "})).0, 422);
    assert_eq!(draft(json!({"host_name": "Ana", "draft_mode": "x"})).0, 429);
}

// ---- Os tetos --------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_default_ceiling_keeps_64_drafts_and_drops_the_oldest() {
    let cfg = Config::default();
    assert_eq!(cfg.max_drafts, Some(64));
    assert_eq!(cfg.draft_ttl, Some(Duration::from_secs(24 * 3600)));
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
    // O primeiro saiu (e os tokens dele com ele); o último está lá.
    let (status, gone) = get(addr, &format!("/drafts/{id}"), Some(&token));
    assert_eq!((status, gone), (401, json!({"detail": "Invalid token"})));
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
    // O segundo ainda está lá: só saiu o mais velho.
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
    // Vencido: é como se nunca tivesse existido (o acesso o tira na hora).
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
    // O mesmo token de jogador: o socket novo derruba o antigo.
    let mut old = Ws::connect(addr, &path(&lobby.tokens[1]));
    assert_eq!(old.recv().unwrap()["type"], "STATE_UPDATE");
    let mut new = Ws::connect(addr, &path(&lobby.tokens[1]));
    assert_eq!(new.recv().unwrap()["type"], "STATE_UPDATE");
    assert_eq!(
        old.recv().unwrap_err(),
        (4002, "Connection superseded by a newer session".to_string())
    );
    // Uma mudança chega aos sockets que ficaram, cada um do seu ponto de vista.
    let (status, _) = lobby.call(0, "/team", Some(json!({"team": "RED"})));
    assert_eq!(status, 200);
    let seen = watching.recv().unwrap();
    assert_eq!(seen["type"], "STATE_UPDATE");
    assert_eq!(seen["you"], Value::Null);
    assert_eq!(seen["draft"]["players"][0]["team"], "RED");
    let mine = new.recv().unwrap();
    assert_eq!(mine["you"]["id"], "p2");
}

// ---- O WebSocket do draft ---------------------------------------------------------------------------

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
