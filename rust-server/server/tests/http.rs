//! O servidor de verdade, numa porta qualquer, falado por um cliente mínimo (só a biblioteca
//! padrão): rotas REST, os fechamentos de link inválido (4001, 4003), jogar por WebSocket e a
//! substituição de socket (4002). A sonda de sessão (`tools/servidor/`) confere o resto contra o
//! Python.

use goa2_server::app;
use goa2_server::config::Config;
use goa2_server::registry::Registry;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

async fn start(config: Config) -> SocketAddr {
    let registry = Registry::new(config).expect("registro");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("porta");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app(registry)).await;
    });
    addr
}

/// `(status, corpo)` de um pedido com `Connection: close`.
fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    auth: Option<&str>,
) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let body = body.unwrap_or("");
    let auth = auth
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(request.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, body.to_string())
}

fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("não é JSON ({e}): {text}"))
}

const NEW_GAME: &str = r#"{"map_name":"forgotten_island","red_heroes":["Arien"],"blue_heroes":["Brogan"],"game_type":"LONG"}"#;

fn create(addr: SocketAddr) -> Value {
    let (status, body) = http(addr, "POST", "/games", Some(NEW_GAME), None);
    assert_eq!(status, 201, "{body}");
    json_of(&body)
}

/// Um cliente de WebSocket mínimo: quadros de texto mascarados, quadros do servidor sem máscara.
struct Ws(TcpStream);

impl Ws {
    fn connect(addr: SocketAddr, path: &str) -> Ws {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        s.write_all(request.as_bytes()).unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 101"));
        Ws(s)
    }

    fn send(&mut self, value: &Value) {
        let payload = serde_json::to_vec(value).unwrap();
        assert!(payload.len() < 126);
        let mask = [1u8, 2, 3, 4];
        let mut frame = vec![0x81, 0x80 | payload.len() as u8];
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        self.0.write_all(&frame).unwrap();
    }

    /// O próximo quadro: `Ok(JSON)` de texto ou `Err((código, motivo))` de fechamento.
    fn recv(&mut self) -> Result<Value, (u16, String)> {
        loop {
            let mut head = [0u8; 2];
            self.0.read_exact(&mut head).unwrap();
            let mut len = u64::from(head[1] & 0x7f);
            if len == 126 {
                let mut b = [0u8; 2];
                self.0.read_exact(&mut b).unwrap();
                len = u64::from(u16::from_be_bytes(b));
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.0.read_exact(&mut b).unwrap();
                len = u64::from_be_bytes(b);
            }
            let mut payload = vec![0u8; len as usize];
            self.0.read_exact(&mut payload).unwrap();
            match head[0] & 0x0f {
                1 => return Ok(json_of(std::str::from_utf8(&payload).unwrap())),
                8 => {
                    let code = u16::from_be_bytes([payload[0], payload[1]]);
                    return Err((code, String::from_utf8_lossy(&payload[2..]).into_owned()));
                }
                _ => continue, // ping do protocolo
            }
        }
    }
}

fn ws_path(game: &str, token: &str) -> String {
    format!("/games/{game}/ws?token={token}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rest_routes() {
    let addr = start(Config::default()).await;

    let (status, body) = http(addr, "GET", "/heroes", None, None);
    assert_eq!(status, 200);
    let names: Vec<String> = serde_json::from_value(json_of(&body)).unwrap();
    assert!(names.contains(&"Arien".to_string()) && !names.contains(&"Cordelia".to_string()));
    // `include_playtest` devolve a mesma lista: o herói beta está fora do plano.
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
        http(addr, "GET", &path, None, Some("nada")),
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
        Ws::connect(addr, &ws_path(game, "nada")).recv(),
        Err((4001, "Invalid token".into()))
    );
    assert_eq!(
        Ws::connect(addr, &format!("/games/{game}/ws")).recv(),
        Err((4001, "Invalid token".into()))
    );
    assert_eq!(
        Ws::connect(addr, &ws_path("outra", spectator)).recv(),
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

    // Espectador só olha.
    s.send(&json!({"type": "PASS_TURN"}));
    assert_eq!(
        s.recv().unwrap(),
        json!({"type": "ERROR", "detail": "Spectators can only GET_VIEW"})
    );
    // Tipo desconhecido e JSON ruim.
    a.send(&json!({"type": "NAO_EXISTE", "client_action_id": "x1"}));
    assert_eq!(
        a.recv().unwrap(),
        json!({"type": "ERROR", "detail": "Unknown message type: NAO_EXISTE", "client_action_id": "x1"})
    );
    // Jogar uma carta: ACTION_RESULT, depois a STATE_UPDATE do autor; o espectador recebe a dele.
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
    // A mesma carta de novo: o motor recusa.
    a.send(&json!({"type": "COMMIT_CARD", "card_id": card}));
    assert_eq!(a.recv().unwrap()["type"], "ERROR");

    // Um socket novo no mesmo token derruba o antigo com 4002 e recebe o estado inteiro.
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

    // Entra como Arien e pede ouro: devolve o socket, a marca da visão e a primeira resposta.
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
    // A recusa é devolvida, não levantada: a `STATE_UPDATE` ainda chega.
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
        http(addr, "GET", &path, None, Some("nada")),
        (401, r#"{"detail":"Invalid token"}"#.into())
    );
    // Sem log (a configuração da biblioteca deixa o disco desligado): lista vazia, para todos.
    for token in [player, spectator] {
        let (status, body) = http(addr, "GET", &path, None, Some(token));
        assert_eq!(status, 200);
        assert_eq!(json_of(&body), json!({"total": 0, "decisions": []}));
    }
    // Um token de outra partida não lê esta (o Python deixa; é uma diferença de propósito).
    let other = create(addr);
    let stranger = other["spectator_token"].as_str().unwrap();
    assert_eq!(http(addr, "GET", &path, None, Some(stranger)).0, 403);
}
