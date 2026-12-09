//! O planejamento e o pré-jogo (F11) conferidos contra o Python: `UNCOMMIT_CARD`, `FINISH_PLANNING`,
//! `STARTING_POSITION` e `CHEATS_GOLD`, mensagem por mensagem.
//!
//! As partidas de `tests/fixtures/prejogo/*.jsonl.gz` foram gravadas pelo motor de referência
//! (`tools/servidor/gravar_prejogo.py`, que passa cada mensagem pelos tratadores de verdade do
//! `ws.py`). Aqui cada uma é refeita pela tarefa da partida (`Live::handle`), com um socket por
//! herói e um de espectador, e em cada mensagem se compara:
//! - a resposta ao autor (ou o `ERROR`), campo a campo;
//! - a `STATE_UPDATE` de cada destinatário pelo CRC-32 dos bytes (o cru, na ordem das chaves, e o
//!   canônico), e que o erro **levantado** não manda nada a ninguém além do autor;
//! - o resumo do estado (`digest`);
//! - os registros que a mensagem pôs no log de decisões (com o formato do Python).
//!
//! Os ids sorteados do Python (`request_id`, `id` do pedido de troca) são trocados por `"ID"`
//! dos dois lados; o que o cliente manda leva o id do Rust (`CURRENT` e `REQ:k`).

use flate2::Crc;
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game, digest};
use goa2::domain::wire::Events;
use goa2::engine::replay::{RULES_VERSION, Setup};
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, GameLog, Live, Out, Seat};
use goa2_server::store::{Meta, Store};
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Uma pasta só deste teste, apagada no fim pelo nome exato.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f11-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Dir(dir)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/../tests/fixtures/prejogo/{name}.jsonl.gz",
        env!("CARGO_MANIFEST_DIR")
    );
    let file = fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    BufReader::new(flate2::read::GzDecoder::new(file))
        .lines()
        .map(|l| serde_json::from_str(&l.unwrap()).unwrap())
        .collect()
}

/// O JSON com as chaves ordenadas em todos os níveis (os bytes canônicos do gravador).
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k.clone(), sorted(v)))
                    .collect(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        other => other.clone(),
    }
}

fn crc(bytes: &[u8]) -> u32 {
    let mut c = Crc::new();
    c.update(bytes);
    c.sum()
}

/// `[CRC cru, CRC canônico]` da mensagem.
fn crc_pair(message: &Value) -> Value {
    let raw = serde_json::to_vec(message).unwrap();
    let canonical = serde_json::to_vec(&sorted(message)).unwrap();
    json!([crc(&raw), crc(&canonical)])
}

/// Os ids sorteados do Python viram `"ID"` (`without_request_id` do gravador).
fn blank_ids(message: &Value) -> Value {
    let mut message = message.clone();
    if let Some(request) = message
        .get_mut("input_request")
        .and_then(Value::as_object_mut)
    {
        request.insert("request_id".into(), json!("ID"));
    }
    let requests = message
        .get_mut("view")
        .and_then(|v| v.get_mut("starting_position"))
        .and_then(|p| p.get_mut("requests"))
        .and_then(Value::as_array_mut);
    for request in requests.into_iter().flatten() {
        if let Some(id) = request.get_mut("id") {
            *id = json!("ID");
        }
    }
    message
}

struct Rig {
    live: Live,
    heroes: Vec<String>,
    /// Um socket por herói (na ordem da mesa) e, por último, o do espectador.
    rx: Vec<mpsc::Receiver<Out>>,
    /// A última `STATE_UPDATE` de cada destinatário.
    latest: Vec<Value>,
    log: PathBuf,
    seen: usize,
    _dir: Dir,
}

impl Rig {
    fn new(name: &str, head: &Value) -> Rig {
        let setup = &head["setup"];
        let names = |k: &str| -> Vec<String> {
            setup[k]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().into())
                .collect()
        };
        let (red, blue) = (names("red"), names("blue"));
        let all = heroes().expect("dados embutidos");
        let board = Board::builtin(setup["map"].as_str().unwrap()).expect("mapa embutido");
        let game_type = if setup["game_type"] == "QUICK" {
            GameType::Quick
        } else {
            GameType::Long
        };
        let seed = setup["seed"].as_u64().unwrap() as u128;
        let (mut game, mut st) = create_game(
            board,
            &all,
            &red.iter().map(String::as_str).collect::<Vec<_>>(),
            &blue.iter().map(String::as_str).collect::<Vec<_>>(),
            game_type,
            seed,
        )
        .expect("partida");
        game.cheats_enabled = setup["cheats"].as_bool().unwrap();
        st.events = Events::on();
        let hero_ids: Vec<String> = head["heroes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into())
            .collect();
        let table: Vec<String> = game.heroes.iter().map(|h| h.id.to_string()).collect();
        assert_eq!(table, hero_ids, "a ordem da mesa é a do gravador");

        let dir = Dir::new(name);
        let store = Store {
            replays: dir.0.join("replays"),
            games: dir.0.join("games"),
        };
        fs::create_dir_all(&store.replays).expect("pasta do log");
        let id = format!("prejogo-{name}");
        // O log só é acrescentado (o cabeçalho é de quem cria a partida): o arquivo já existe.
        fs::write(store.log_path(&id), "").expect("arquivo do log");
        let meta = Meta {
            version: 1,
            game_id: id.clone(),
            heroes: hero_ids.clone(),
            player_tokens: Map::new(),
            spectator_token: String::new(),
            hero_names: Map::new(),
            created_at: 0.0,
            joined: false,
            undo: true,
            swaps: None,
            clock: None,
            bot_specs: serde_json::Map::new(),
        };
        let log_setup = Setup {
            map: setup["map"].as_str().unwrap().into(),
            red,
            blue,
            game_type,
            cheats: game.cheats_enabled,
            seed,
            tie_breaker: None,
            rules_version: RULES_VERSION,
            time_control: None,
        };
        let gamelog = GameLog::new(&store, meta, log_setup, Arc::new(all), 0, None);
        let live = Live::new(
            id.clone(),
            game,
            st,
            Map::new(),
            None,
            GameOptions { undo: true },
        )
        .with_log(gamelog);

        let mut rig = Rig {
            live,
            heroes: hero_ids,
            rx: Vec::new(),
            latest: Vec::new(),
            log: store.log_path(&id),
            seen: 0,
            _dir: dir,
        };
        for i in 0..=rig.heroes.len() {
            let (tx, rx) = mpsc::channel(4096);
            let seat = match rig.heroes.get(i) {
                Some(_) => Seat::Hero(i as u8),
                None => Seat::Spectator,
            };
            rig.live.handle(Cmd::Join {
                seat,
                conn: i as u64 + 1,
                tx,
            });
            rig.rx.push(rx);
            rig.latest.push(Value::Null);
        }
        rig.drain();
        rig
    }

    /// Tudo o que cada destinatário recebeu desde a última vez; guarda a última `STATE_UPDATE`.
    fn drain(&mut self) -> Vec<Vec<Value>> {
        let mut all = Vec::new();
        for (i, rx) in self.rx.iter_mut().enumerate() {
            let mut got = Vec::new();
            while let Ok(item) = rx.try_recv() {
                let Out::Text(text) = item else {
                    panic!("conexão fechada: {item:?}");
                };
                let message: Value = serde_json::from_slice(&text).unwrap();
                if message["type"] == "STATE_UPDATE" {
                    self.latest[i] = message.clone();
                }
                got.push(message);
            }
            all.push(got);
        }
        all
    }

    /// Os registros que o log ganhou desde a última chamada, sem o `ts`.
    fn new_log_records(&mut self) -> Vec<Value> {
        let text = fs::read_to_string(&self.log).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let records = lines[self.seen..]
            .iter()
            .map(|l| {
                let mut r: Value = serde_json::from_str(l).unwrap();
                r.as_object_mut().unwrap().remove("ts");
                r
            })
            .collect();
        self.seen = lines.len();
        records
    }

    /// A mensagem do fixture com os ids do Rust no lugar de `CURRENT` e `REQ:k`.
    fn translate(&self, seat: usize, msg: &Value) -> Value {
        let mut msg = msg.clone();
        let Some(id) = msg["request_id"].as_str().map(str::to_owned) else {
            return msg;
        };
        let mine = &self.latest[seat];
        let found = if id == "CURRENT" {
            // Quem responde vê o pedido; um líder de time ou outro vê o pedido pelo autor.
            std::iter::once(mine)
                .chain(self.latest.iter())
                .find_map(|u| u["input_request"]["request_id"].as_str())
        } else if let Some(k) = id.strip_prefix("REQ:") {
            let k: usize = k.parse().unwrap();
            mine["view"]["starting_position"]["requests"][k]["id"].as_str()
        } else {
            None
        };
        if let Some(found) = found {
            msg["request_id"] = json!(found);
        }
        msg
    }
}

/// O que cada `ERROR` do Python cujo texto vem do `pydantic` tem de diferente (o Rust diz o motivo
/// em outras palavras): só o tipo é conferido.
fn pydantic_text(detail: &str) -> bool {
    detail.contains("validation error for")
}

fn replay_fixture(name: &str) {
    let lines = fixture(name);
    let mut rig = Rig::new(name, &lines[0]);
    let mut applied = 0;
    for step in &lines[1..] {
        let n = step["n"].as_u64().unwrap();
        let hero = step["hero"].as_str().unwrap();
        let seat = rig.heroes.iter().position(|h| h == hero).unwrap();
        let at = |what: &str| {
            format!(
                "{name} mensagem {n} ({} de {hero}): {what}",
                step["msg"]["type"]
            )
        };
        let msg = rig.translate(seat, &step["msg"]);
        rig.live.handle(Cmd::Text {
            conn: seat as u64 + 1,
            text: msg.to_string(),
        });
        let got = rig.drain();
        let mut reply = got[seat][0].clone();
        let expected = &step["reply"];

        // A resposta ao autor.
        if step["raised"] == true {
            assert_eq!(reply["type"], "ERROR", "{}", at("resposta"));
            let want = expected["detail"].as_str().unwrap();
            if !pydantic_text(want) {
                assert_eq!(&reply, expected, "{}", at("resposta"));
            }
            for (i, other) in got.iter().enumerate() {
                let count = if i == seat { 1 } else { 0 };
                assert_eq!(
                    other.len(),
                    count,
                    "{}",
                    at("o erro levantado só vai ao autor")
                );
            }
        } else {
            reply = blank_ids(&reply);
            assert_eq!(&reply, expected, "{}", at("resposta"));
            // Depois dela, a `STATE_UPDATE` de cada destinatário, no mesmo estado.
            let updates = step["updates"].as_object().unwrap();
            for (i, who) in rig
                .heroes
                .iter()
                .cloned()
                .chain(["spectator".into()])
                .enumerate()
            {
                let messages = &got[i];
                let update = messages
                    .last()
                    .unwrap_or_else(|| panic!("{}", at("sem update")));
                assert_eq!(update["type"], "STATE_UPDATE", "{}", at(&who));
                assert_eq!(
                    messages.len(),
                    if i == seat { 2 } else { 1 },
                    "{}",
                    at(&format!("mensagens de {who}"))
                );
                let seen = blank_ids(update);
                if let Some(want) = step.get("full").and_then(|f| f.get(&who)) {
                    assert_eq!(&seen, want, "{}", at(&format!("STATE_UPDATE de {who}")));
                }
                assert_eq!(
                    crc_pair(&seen),
                    updates[&who],
                    "{}",
                    at(&format!(
                        "CRC da STATE_UPDATE de {who} (grave com --full maior para ver o campo)"
                    ))
                );
            }
        }

        // O estado e o log.
        assert_eq!(
            digest(&rig.live.game, &rig.live.st),
            step["digest"],
            "{}",
            at("resumo do estado")
        );
        let logged = rig.new_log_records();
        assert_eq!(
            Value::Array(logged),
            step["log"],
            "{}",
            at("registros do log")
        );
        applied += step["log"].as_array().unwrap().len();
    }
    assert!(applied > 0, "{name}: nenhum registro conferido");
}

#[test]
fn two_against_two_with_cheats_matches_python() {
    replay_fixture("dois-contra-dois");
}

#[test]
fn without_cheats_matches_python() {
    replay_fixture("sem-trapaca");
}

#[test]
fn three_against_three_starting_walk_matches_python() {
    replay_fixture("tres-contra-tres");
}

/// A Razzle (o herói de várias peças) na mesa, com a Arien contra o Brogan e a Misa: a posição
/// inicial por peça, a carta confirmada, o primeiro turno e o segundo planejamento.
#[test]
fn razzle_on_the_table_matches_python() {
    replay_fixture("razzle-na-mesa");
}
