//! A sala (F8): espectadores, entrada inválida e os tetos de memória e de disco da seção 2.4 do
//! desenho, cada um estourado de propósito para conferir o que acontece. O servidor é o de
//! verdade, numa porta, falado pelo cliente mínimo de `support/net.rs`; o que não precisa de rede
//! (a limpeza do disco) usa o registro direto. A conferência contra o Python é a sonda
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

/// Uma pasta só deste teste, apagada no fim pelo nome exato.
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

// ---- Limite de criação por IP (429) ---------------------------------------------------------------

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
    // Recusada por mapa que não existe (404): não gasta.
    assert_eq!(post(BAD_MAP, "203.0.113.1").0, 404);
    assert_eq!(post(BAD_MAP, "203.0.113.1").0, 404);
    // Duas criadas gastam as duas vagas.
    assert_eq!(post(NEW_GAME, "203.0.113.1").0, 201);
    assert_eq!(post(NEW_GAME, "203.0.113.1").0, 201);
    // A terceira: 429 com `Retry-After` (a hora toda) e o texto do Python.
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
        .expect("cabeçalho Retry-After")
        .trim()
        .parse()
        .unwrap();
    assert!((3590..=3600).contains(&retry), "Retry-After: {retry}");
    // A conferência vem antes das outras validações do Python (404 de mapa), mas depois do corpo
    // (422).
    assert_eq!(post(BAD_MAP, "203.0.113.1").0, 429);
    assert_eq!(post(r#"{"map_name":3}"#, "203.0.113.1").0, 422);
    // Outro IP (o proxy local é de confiança, como no uvicorn) tem as suas vagas.
    assert_eq!(post(NEW_GAME, "203.0.113.2").0, 201);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forwarded_for_is_ignored_unless_the_peer_is_a_trusted_proxy() {
    let config = Config {
        create_limit_per_hour: 1,
        // O teste fala de 127.0.0.1, que aqui não é de confiança.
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
    // O cabeçalho não muda de quem é o pedido: o mesmo IP, a mesma vaga.
    assert_eq!(post("203.0.113.2"), 429);
}

// ---- Espectadores ---------------------------------------------------------------------------------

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
    // Entram e recebem a visão de espectador: sem a mão de ninguém (`hand: []` e `hand_size`).
    let (va, vb) = (a.recv().unwrap(), b.recv().unwrap());
    assert_eq!(va["type"], "STATE_UPDATE");
    assert_eq!(va, vb, "a mesma visão para todos os espectadores");
    let arien = &va["view"]["teams"]["RED"]["heroes"][0];
    assert_eq!(arien["hand"], json!([]));
    assert!(arien["hand_size"].as_u64().unwrap() > 0);
    assert!(arien["deck"]["count"].is_number());

    // O terceiro é aceito no handshake e fechado com 1013; os outros dois nem notam.
    let mut c = Ws::connect(addr, &ws_path(&game, &spectator));
    assert_eq!(c.recv(), Err((1013, "Too many spectators".into())));

    // Uma jogada chega a todos, e a dos dois espectadores é a mesma mensagem.
    let card = first["view"]["teams"]["RED"]["heroes"][0]["hand"][0]["id"]
        .as_str()
        .unwrap();
    player.send(&json!({"type": "COMMIT_CARD", "card_id": card}));
    assert_eq!(player.recv().unwrap()["type"], "ACTION_RESULT");
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
    let (ua, ub) = (a.recv().unwrap(), b.recv().unwrap());
    assert_eq!(ua["type"], "STATE_UPDATE");
    assert_eq!(ua, ub);

    // Espectador só pede a visão; o resto é `ERROR` e a conexão segue.
    a.send(&json!({"type": "PASS_TURN"}));
    assert_eq!(
        a.recv().unwrap(),
        json!({"type": "ERROR", "detail": "Spectators can only GET_VIEW"})
    );
    a.send(&json!({"type": "GET_VIEW", "client_action_id": "s1"}));
    let again = a.recv().unwrap();
    assert_eq!(again["type"], "STATE_UPDATE");
    assert_eq!(again["client_action_id"], "s1");

    // Quem sai libera a vaga (o servidor percebe o fechamento do socket).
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
            Err(other) => panic!("fechamento inesperado: {other:?}"),
        }
    }
    assert_eq!(
        admitted.expect("a vaga abriu")["type"],
        "STATE_UPDATE",
        "o espectador que saiu liberou o lugar"
    );
}

// ---- Entrada inválida -----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn garbage_input_gets_an_error_never_a_panic_and_the_socket_stays_up() {
    let addr = start(Config::default()).await;
    let created = create(addr);
    let (game, arien, spectator) = tokens(&created);
    let mut player = Ws::connect(addr, &ws_path(&game, &arien));
    player.recv().unwrap();
    let mut watcher = Ws::connect(addr, &ws_path(&game, &spectator));
    watcher.recv().unwrap();

    // Um JSON aninhado fundo demais (a biblioteca recusa antes de estourar a pilha) cabe no teto
    // do quadro e vira `Invalid JSON`, como qualquer texto que não é JSON.
    let deep = "[".repeat(60_000);
    let cases: Vec<(String, &str)> = vec![
        ("isto não é json".into(), "Invalid JSON"),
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
        // O `PING` seguido do `PING` cai no intervalo mínimo e é descartado: uma pausa entre eles.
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
    // Quadro binário com JSON válido é lido como texto (o Python derruba a conexão).
    player.send_frame(0x82, br#"{"type":"GET_VIEW"}"#);
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
    // A conexão e a partida seguem de pé; o espectador, que nem foi tocado, também.
    player.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
    for text in ["isto não é json", "[1,2]", r#"{"type":5}"#] {
        watcher.send_text(text);
        let got = watcher.recv().unwrap();
        assert_eq!(got["type"], "ERROR", "{text}");
    }
    watcher.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(watcher.recv().unwrap()["type"], "STATE_UPDATE");
}

// ---- Tamanho da mensagem (1009) -------------------------------------------------------------------

/// `{"type":"GET_VIEW","pad":"xxx..."}` com exatamente `size` bytes.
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

    // No teto exato, passa.
    let mut ok = Ws::connect(addr, &ws_path(&game, &arien));
    ok.recv().unwrap();
    ok.send_text(&get_view_of_size(2048));
    assert_eq!(ok.recv().unwrap()["type"], "STATE_UPDATE");

    // Um byte acima: 1009, e só essa conexão cai.
    let mut big = Ws::connect(addr, &ws_path(&game, &arien));
    big.recv().unwrap();
    big.send_text(&get_view_of_size(2049));
    assert_eq!(big.recv(), Err((1009, "Frame too large".into())));
    // O socket novo de Arien derrubou o antigo (4002); o espectador segue vivo e bem servido.
    other.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(other.recv().unwrap()["type"], "STATE_UPDATE");

    // Um quadro enorme (muito acima do teto, de uma vez só) também fecha com 1009.
    let mut huge = Ws::connect(addr, &ws_path(&game, &spectator));
    huge.recv().unwrap();
    // O servidor para de ler no primeiro quadro grande demais: a escrita pode falhar no meio, e é o
    // fechamento que importa.
    let _ = std::io::Write::write_all(&mut huge.0, &net::frame(&vec![b'y'; 1 << 20]));
    assert_eq!(huge.recv(), Err((1009, "Frame too large".into())));
}

// ---- Mensagens por segundo (1008) -----------------------------------------------------------------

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

    // Cinco por janela passam; a sexta recebe `ERROR` uma vez; o resto da janela é descartado.
    // Nunca mais que 5 + 1 respostas, qualquer que seja o corte entre as janelas (1 s de relógio).
    for _ in 0..15 {
        player.send(&json!({"type": "GET_VIEW"}));
    }
    let mut answers = Vec::new();
    for _ in 0..9 {
        match player.recv() {
            Ok(m) => answers.push(m["type"].as_str().unwrap().to_string()),
            Err(closed) => panic!("fechou cedo: {closed:?}"),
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

    // Segundos seguidos acima: fecha com 1008. A rajada continua por dois segundos.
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
    // O espectador, em outra conexão, não foi afetado.
    watcher.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(watcher.recv().unwrap()["type"], "STATE_UPDATE");
}

// ---- Fila de comandos (ERROR) e fila de saída (1013) ----------------------------------------------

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

    // Uma rajada num só `write`: a tarefa da partida monta uma visão por mensagem e a fila de um
    // lugar enche enquanto o leitor da conexão ainda despeja o que chegou.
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
            Err(closed) => panic!("a conexão não devia fechar: {closed:?}"),
        }
    }
    assert!(
        busy > 0,
        "a fila de 1 comando enche numa rajada de {sent}: {views} visões"
    );
    assert!(views > 0);
    // Passada a rajada, a partida atende normalmente.
    player.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(player.recv().unwrap()["type"], "STATE_UPDATE");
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

    // 300 visões de ~90 KB = ~27 MB: nenhum buffer de socket engole, o envio trava, a fila de uma
    // mensagem enche e a partida solta a conexão. Só depois de ler o que já estava a caminho o
    // cliente vê o fechamento.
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
        "a conexão lenta perdeu mensagens: recebeu {views}"
    );
    // A outra conexão da mesma partida não foi afetada.
    other.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(other.recv().unwrap()["type"], "STATE_UPDATE");
    // E a reconexão do jogador lento recebe o estado inteiro.
    let mut back = Ws::connect(addr, &ws_path(&game, &arien));
    assert_eq!(back.recv().unwrap()["type"], "STATE_UPDATE");
}

// ---- Partidas em disco: TTL ----------------------------------------------------------------------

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

/// Põe a hora de escrita de um arquivo `age` segundos no passado.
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
    let reg = Registry::new(dir.config()).expect("registro");
    let store = dir.store();
    let old = reg.create(game()).await.expect("cria");
    let fresh = reg.create(game()).await.expect("cria");
    // A partida velha foi aberta (senão cairia na regra das não abertas) e ficou 6 dias parada.
    let token = old.player_tokens[0].1.clone();
    assert!(reg.resolve_token(&token).is_some());
    for path in [store.meta_path(&old.game_id), store.log_path(&old.game_id)] {
        age(&path, 6 * DAY);
    }
    // Entrar e assistir não contam: a hora vem da última escrita, não do acesso.
    let _ = reg.game(&old.game_id).await.expect("sobe");

    let swept = reg.sweep().await;
    assert_eq!(swept.stale, 1, "{swept:?}");
    // Os tokens deixam de valer, o meta.json some e o log fica como replay.
    assert!(reg.resolve_token(&token).is_none());
    assert!(reg.resolve_token(&old.spectator_token).is_none());
    assert!(!store.meta_path(&old.game_id).exists());
    assert!(store.log_path(&old.game_id).exists());
    assert!(reg.game(&old.game_id).await.is_err());
    // A outra segue intacta.
    assert!(reg.resolve_token(&fresh.player_tokens[0].1).is_some());
    assert!(store.meta_path(&fresh.game_id).exists());

    // Mais 30 dias sem escrita: o replay vence. Preso por relatório de bug aberto, não.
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
        "o relatório aberto prende o replay"
    );
    assert!(store.log_path(&old.game_id).exists());
    // Resolvido, o replay solta e é apagado.
    let mut resolved = report;
    resolved["status"] = json!("resolved");
    fs::write(reports.join("br_aaaaaaaa.json"), resolved.to_string()).unwrap();
    assert_eq!(reg.sweep().await.replays, 1);
    assert!(!store.log_path(&old.game_id).exists());
    // O log da partida que ainda existe nunca é apagado pela regra dos replays, por velho que seja.
    age(&store.log_path(&fresh.game_id), 400 * DAY);
    age(&store.meta_path(&fresh.game_id), 400 * DAY);
    let config = Config {
        game_ttl: None,
        ..dir.config()
    };
    let reg = Registry::new(config).expect("registro");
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
    .expect("registro");
    let store = dir.store();
    let unopened = reg.create(game()).await.expect("cria");
    let opened = reg.create(game()).await.expect("cria");
    assert!(text.path(&unopened.game_id).exists() && text.path(&opened.game_id).exists());
    // Nenhum jogador entrou na primeira; na segunda entrou (`joined`).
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
    // Dá tempo da tarefa gravar o `joined`.
    for _ in 0..50 {
        let meta = store::Meta::read(&store.meta_path(&opened.game_id)).unwrap();
        if meta.joined {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Antes de 24 h nada acontece.
    assert_eq!(reg.sweep().await, Swept::default());
    // 25 h depois, só a que ninguém abriu some (os arquivos não são tão velhos quanto o TTL de 5
    // dias, então é a regra das não abertas que age).
    let later = store::now_secs() + 25.0 * 3600.0;
    let swept = reg.sweep_at(later).await;
    assert_eq!(swept.unjoined, 1, "{swept:?}");
    assert_eq!(swept.stale, 0);
    assert!(reg.resolve_token(&unopened.player_tokens[0].1).is_none());
    assert!(!store.meta_path(&unopened.game_id).exists());
    assert!(!store.log_path(&unopened.game_id).exists());
    assert!(
        !text.path(&unopened.game_id).exists(),
        "o log de texto sai junto"
    );
    // A aberta, com conexão, fica.
    assert!(reg.resolve_token(&opened.player_tokens[0].1).is_some());
    assert!(store.log_path(&opened.game_id).exists());
    assert!(text.path(&opened.game_id).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_link_pins_the_replay_of_a_game_that_nobody_opened() {
    let dir = Dir::new("pinned");
    let reg = Registry::new(dir.config()).expect("registro");
    let store = dir.store();
    let unopened = reg.create(game()).await.expect("cria");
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
        "o link compartilhado prende o log"
    );
    assert!(!store.meta_path(&unopened.game_id).exists());
}
