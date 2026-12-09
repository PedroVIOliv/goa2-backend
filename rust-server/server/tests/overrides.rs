//! Os overrides (F7) conferidos contra o Python: `patch`, `unstick` e `reveal_player`, mensagem por
//! mensagem, com as 19 operações.
//!
//! As partidas de `tests/fixtures/overrides/*.jsonl.gz` foram gravadas pelo motor de referência
//! (`tools/servidor/gravar_overrides.py`, que passa cada mensagem pelo tratador de verdade do
//! `ws.py`). Aqui cada uma é refeita pela tarefa da partida (`Live::handle`), com um socket por
//! herói e um de espectador, e em cada passo se compara:
//! - o que **cada destinatário** recebeu, em ordem: as mensagens do protocolo (`OVERRIDE_PROPOSED`,
//!   `_UPDATED`, `_RESOLVED`, `PLAYER_LINK_REVEALED`, `ERROR`) campo a campo, e cada `STATE_UPDATE`
//!   pelo CRC-32 dos bytes (o cru, na ordem das chaves, e o canônico);
//! - o resumo do estado (`digest`);
//! - os registros que o passo pôs no log de decisões (com o formato do Python).
//!
//! Os ids sorteados do Python (`request_id`, `proposal_id`) e o prazo da proposta (`expires_at`)
//! são trocados por marcas fixas dos dois lados.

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
        let dir = std::env::temp_dir().join(format!("goa2-f7-{name}-{}", std::process::id()));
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
    // `GOA2_OVERRIDES_FIXTURES` aponta outra pasta (uma gravação com `--full`, para depurar).
    let dir = std::env::var("GOA2_OVERRIDES_FIXTURES")
        .unwrap_or_else(|_| format!("{}/../tests/fixtures/overrides", env!("CARGO_MANIFEST_DIR")));
    let path = format!("{dir}/{name}.jsonl.gz");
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

/// O `request_id` do pedido vira `"ID"` (`without_request_id` do gravador).
fn blank_ids(message: &Value) -> Value {
    let mut message = message.clone();
    if let Some(request) = message
        .get_mut("input_request")
        .and_then(Value::as_object_mut)
    {
        request.insert("request_id".into(), json!("ID"));
    }
    message
}

/// O que o gravador guarda de uma mensagem recebida: o CRC de uma `STATE_UPDATE` (e ela inteira,
/// para mostrar o campo que difere) ou a mensagem do protocolo com os ids e o prazo fixos.
fn shape(message: &Value, with_full: bool) -> Value {
    if message["type"] == "STATE_UPDATE" {
        let blank = blank_ids(message);
        let mut item = json!({"crc": crc_pair(&blank)});
        if with_full {
            item["full"] = blank;
        }
        return item;
    }
    let mut out = message.clone();
    if let Some(m) = out.as_object_mut() {
        if m.contains_key("proposal_id") {
            m.insert("proposal_id".into(), json!("ID"));
        }
        if m.contains_key("expires_at") {
            m.insert("expires_at".into(), json!("T"));
        }
    }
    json!({"msg": out})
}

/// Os primeiros caminhos em que dois JSON diferem, com os dois valores (cortados).
fn json_diff(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    if out.len() >= 12 || a == b {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    Some(w) => json_diff(&format!("{path}.{k}"), v, w, out),
                    None => out.push(format!("{path}.{k}: só no Rust")),
                }
            }
            for k in y.keys().filter(|k| !x.contains_key(*k)) {
                out.push(format!("{path}.{k}: só no Python"));
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                json_diff(&format!("{path}[{i}]"), v, w, out);
            }
        }
        _ => {
            let cut = |v: &Value| v.to_string().chars().take(160).collect::<String>();
            out.push(format!("{path}: Rust {} | Python {}", cut(a), cut(b)));
        }
    }
}

struct Rig {
    live: Live,
    heroes: Vec<String>,
    /// Um socket por herói (na ordem da mesa) e, por último, o do espectador.
    rx: Vec<mpsc::Receiver<Out>>,
    /// A última `STATE_UPDATE` de cada destinatário.
    latest: Vec<Value>,
    /// O id da proposta em aberto (o `OVERRIDE_PROPOSED` mais recente sem `RESOLVED`).
    open: Option<String>,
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
        let id = format!("overrides-{name}");
        // O log só é acrescentado (o cabeçalho é de quem cria a partida): o arquivo já existe.
        fs::write(store.log_path(&id), "").expect("arquivo do log");
        let hero_names = head["hero_names"].as_object().cloned().unwrap_or_default();
        let meta = Meta {
            version: 1,
            game_id: id.clone(),
            heroes: hero_ids.clone(),
            player_tokens: Map::new(),
            spectator_token: String::new(),
            hero_names: hero_names.clone(),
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
        let tokens = hero_ids
            .iter()
            .map(|h| (h.clone(), format!("token_{h}")))
            .collect();
        let live = Live::new(
            id.clone(),
            game,
            st,
            hero_names,
            None,
            GameOptions { undo: true },
        )
        .with_log(gamelog)
        .with_player_tokens(tokens);

        let mut rig = Rig {
            live,
            heroes: hero_ids,
            rx: Vec::new(),
            latest: Vec::new(),
            open: None,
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

    /// Tudo o que cada destinatário recebeu desde a última vez; guarda a última `STATE_UPDATE` e a
    /// proposta em aberto.
    fn drain(&mut self) -> Vec<Vec<Value>> {
        let mut all = Vec::new();
        for (i, rx) in self.rx.iter_mut().enumerate() {
            let mut got = Vec::new();
            while let Ok(item) = rx.try_recv() {
                let Out::Text(text) = item else {
                    panic!("conexão fechada: {item:?}");
                };
                let message: Value = serde_json::from_slice(&text).unwrap();
                match message["type"].as_str() {
                    Some("STATE_UPDATE") => self.latest[i] = message.clone(),
                    Some("OVERRIDE_PROPOSED") => {
                        self.open = message["proposal_id"].as_str().map(str::to_owned)
                    }
                    Some("OVERRIDE_RESOLVED") => self.open = None,
                    _ => {}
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

    /// A mensagem do fixture com os ids do Rust no lugar de `CURRENT` e `OPEN`.
    fn translate(&self, seat: usize, msg: &Value) -> Value {
        let mut msg = msg.clone();
        if msg["proposal_id"] == "OPEN" {
            msg["proposal_id"] = json!(self.open.as_deref().unwrap_or("sem-proposta"));
        }
        if msg["request_id"] == "CURRENT" {
            // Quem responde vê o pedido; um líder de time ou outro vê o pedido pelo autor.
            let mine = &self.latest[seat];
            let found = std::iter::once(mine)
                .chain(self.latest.iter())
                .find_map(|u| u["input_request"]["request_id"].as_str());
            if let Some(found) = found {
                msg["request_id"] = json!(found);
            }
        }
        msg
    }
}

/// `[tipo, texto]` do pedido que uma mensagem (`ACTION_RESULT` ou `STATE_UPDATE`) traz.
fn asked(message: &Value) -> Value {
    let request = &message["input_request"];
    json!([request["type"], request["prompt"]])
}

/// Uma resposta torta a um pedido de seleção (`kind: "torta"`, gravada por `OvTable.torta`).
///
/// O Python aceita qualquer `selection` e pergunta de novo (`INPUT_NEEDED`, mesmo pedido); o Rust a
/// recusa com `ERROR "Invalid selection"` e o estado fica (diferença de propósito, seção 7 de
/// `docs/pesquisa/servidor-rust.md`). Vale: (1) o mesmo erro, ou a mesma saída, nos dois; (2) o Rust
/// recusa o que o Python re-pergunta, sem mexer no estado nem no log; (3) a resposta que o `int()` ou o
/// `Hex` do Python entende como uma escolha andaria o passo só no Python: no `SELECT_NUMBER` o Rust a lê
/// como o `int()` (`true`, `1.5`, `"1"`) e anda igual; nos outros tipos o Rust a recusa, e a escolha certa
/// (`resync`) leva as duas partidas ao mesmo lugar, com o log do Python trocando a seleção torta pela certa.
fn replay_torta(rig: &mut Rig, step: &Value, seat: usize, name: &str) {
    let (n, label) = (step["n"].as_u64().unwrap(), step["label"].as_str().unwrap());
    let at = |what: &str| format!("{name} passo {n} (resposta torta `{label}`): {what}");
    let msg = rig.translate(seat, &step["msg"]);
    rig.live.handle(Cmd::Text {
        conn: seat as u64 + 1,
        text: msg.to_string(),
    });
    let got = rig.drain();
    let sender = &got[seat];
    let refused = sender
        .iter()
        .find(|m| m["type"] == "ERROR")
        .map(|m| m["detail"].as_str().unwrap_or_default().to_string());
    let result = sender.iter().find(|m| m["type"] == "ACTION_RESULT");
    let want = &step["outcome"];
    let mut logged = rig.new_log_records();
    let mut expected_log = step["log"].clone();
    match (want["type"].as_str().unwrap(), refused, result) {
        ("ERROR", Some(detail), _) => {
            assert_eq!(
                detail,
                want["detail"].as_str().unwrap(),
                "{}",
                at("texto do erro")
            );
            assert_eq!(Value::Array(logged), step["log"], "{}", at("log"));
        }
        ("ACTION_RESULT", None, Some(result)) => {
            assert_eq!(
                result["result_type"],
                want["result_type"],
                "{}",
                at("result_type")
            );
            assert_eq!(asked(result), want["next"], "{}", at("pedido seguinte"));
            assert_eq!(Value::Array(logged), step["log"], "{}", at("log"));
        }
        ("ACTION_RESULT", Some(detail), _) => {
            // O número a Rust lê como o `int()` do Python (`true`, `1.5`, `"1"`): não recusa.
            assert!(
                step["asked"][0] != "SELECT_NUMBER" || step.get("resync").is_none(),
                "{}",
                at(&format!("o Rust recusou ({detail}) o que o `int()` aceita"))
            );
            assert_eq!(
                detail,
                "Invalid selection",
                "{}",
                at("o Rust devia recusar")
            );
            assert!(
                logged.is_empty(),
                "{}",
                at("o Rust recusou e não devia logar")
            );
            if step.get("resync").is_some() {
                let again = rig.translate(
                    seat,
                    &json!({"type": "SUBMIT_INPUT", "request_id": "CURRENT", "selection": step["resync"]}),
                );
                rig.live.handle(Cmd::Text {
                    conn: seat as u64 + 1,
                    text: again.to_string(),
                });
                let got = rig.drain();
                let result = got[seat]
                    .iter()
                    .find(|m| m["type"] == "ACTION_RESULT")
                    .unwrap_or_else(|| panic!("{}", at("a escolha certa devia andar o passo")));
                assert_eq!(
                    result["result_type"],
                    want["result_type"],
                    "{}",
                    at("result_type")
                );
                assert_eq!(asked(result), want["next"], "{}", at("pedido seguinte"));
                logged = rig.new_log_records();
                expected_log[0]["sel"] = step["resync"].clone();
                assert_eq!(Value::Array(logged), expected_log, "{}", at("log"));
            } else {
                // Re-perguntou o mesmo pedido: o Python guardou a resposta torta no log, o Rust não.
                assert_eq!(
                    want["next"],
                    step["asked"],
                    "{}",
                    at("o Python andou sem `resync`")
                );
            }
        }
        (kind, refused, _) => panic!("{}", at(&format!("Python {kind}, Rust {refused:?}"))),
    }
    assert_eq!(
        digest(&rig.live.game, &rig.live.st),
        step["digest"],
        "{}",
        at("resumo do estado")
    );
}

fn replay_fixture(name: &str) {
    let lines = fixture(name);
    let mut rig = Rig::new(name, &lines[0]);
    let mut logged_total = 0;
    for step in &lines[1..] {
        let n = step["n"].as_u64().unwrap();
        let hero = step["hero"].as_str().unwrap();
        let seat = rig.heroes.iter().position(|h| h == hero).unwrap();
        let at = |what: &str| {
            format!(
                "{name} passo {n} ({} de {hero}): {what}",
                step["msg"]["type"]
            )
        };
        if step["kind"] == "torta" {
            replay_torta(&mut rig, step, seat, name);
            logged_total += 1;
            continue;
        }
        let msg = rig.translate(seat, &step["msg"]);
        rig.live.handle(Cmd::Text {
            conn: seat as u64 + 1,
            text: msg.to_string(),
        });
        let got = rig.drain();

        if step["kind"] == "ov" {
            let recv = step["recv"].as_object().unwrap();
            let who = |i: usize| -> String {
                rig.heroes
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| "spectator".into())
            };
            for (i, messages) in got.iter().enumerate() {
                let name_i = who(i);
                let want = recv
                    .get(&name_i)
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let seen: Vec<Value> = messages
                    .iter()
                    .zip(0..)
                    .map(|(m, k)| {
                        let with_full = want.get(k).is_some_and(|w| w.get("full").is_some());
                        shape(m, with_full)
                    })
                    .collect();
                // Com o `full` gravado, a diferença aparece campo a campo antes do CRC.
                for (k, w) in want.iter().enumerate() {
                    if let (Some(full), Some(have)) =
                        (w.get("full"), seen.get(k).and_then(|h| h.get("full")))
                        && have != full
                    {
                        let mut diffs = Vec::new();
                        json_diff("", have, full, &mut diffs);
                        panic!(
                            "{}\n{}",
                            at(&format!("STATE_UPDATE de {name_i}")),
                            diffs.join("\n")
                        );
                    }
                }
                let strip = |items: &[Value]| -> Vec<Value> {
                    items
                        .iter()
                        .map(|v| {
                            let mut v = v.clone();
                            if let Some(o) = v.as_object_mut() {
                                o.remove("full");
                            }
                            v
                        })
                        .collect()
                };
                assert_eq!(
                    strip(&seen),
                    strip(&want),
                    "{}",
                    at(&format!(
                        "mensagens de {name_i} (grave com --full maior para ver o campo)"
                    ))
                );
            }
        }

        // O pedido que ficou em aberto (`next`, quando o roteiro o grava): tipo, texto e ids.
        if let Some(want) = step.get("next") {
            let seen = got
                .iter()
                .flatten()
                .map(|m| &m["input_request"])
                .find(|r| !r.is_null())
                .map_or(Value::Null, |r| {
                    let ids: Vec<&Value> = r["options"].as_array().map_or_else(Vec::new, |o| {
                        o.iter().map(|o| o.get("id").unwrap_or(o)).collect()
                    });
                    json!([r["type"], r["prompt"], ids])
                });
            assert_eq!(&seen, want, "{}", at("o pedido que ficou em aberto"));
        }

        // O estado e o log.
        assert_eq!(
            digest(&rig.live.game, &rig.live.st),
            step["digest"],
            "{}",
            at("resumo do estado")
        );
        let logged = rig.new_log_records();
        logged_total += logged.len();
        assert_eq!(
            Value::Array(logged),
            step["log"],
            "{}",
            at("registros do log")
        );
    }
    assert!(logged_total > 0, "{name}: nenhum registro conferido");
}

#[test]
fn values_and_board_overrides_match_python() {
    replay_fixture("valores-e-tabuleiro");
}

#[test]
fn flow_and_card_overrides_match_python() {
    replay_fixture("fluxo-e-cartas");
}

#[test]
fn item_overrides_match_python() {
    replay_fixture("itens");
}

#[test]
fn multi_piece_hero_overrides_match_python() {
    replay_fixture("pecas-razzle");
}

#[test]
fn voting_with_four_players_matches_python() {
    replay_fixture("votacao-2x2");
}

#[test]
fn full_effect_overrides_match_python() {
    replay_fixture("efeitos-completos");
}

#[test]
fn upgrade_without_options_matches_python() {
    replay_fixture("melhoria-sem-opcoes");
}

#[test]
fn abort_with_the_combat_already_on_the_stack_matches_python() {
    replay_fixture("aborto-combate");
}

#[test]
fn repeat_by_a_multi_piece_hero_with_every_piece_barred_matches_python() {
    replay_fixture("repeticao-razzle-negada");
}

#[test]
fn repeat_by_a_multi_piece_hero_with_a_free_piece_matches_python() {
    replay_fixture("repeticao-razzle-livre");
}

#[test]
fn repeat_by_a_multi_piece_hero_without_pieces_matches_python() {
    replay_fixture("repeticao-razzle-sem-pecas");
}

#[test]
fn lane_bound_respawn_redone_by_overrides_matches_python() {
    replay_fixture("necromancia-refeita");
}

#[test]
fn crooked_answers_to_a_number_and_a_unit_request_match_python() {
    replay_fixture("torta-machado-corpo-a-corpo");
}

#[test]
fn crooked_answers_to_a_card_request_match_python() {
    replay_fixture("torta-machado-a-distancia");
}

#[test]
fn crooked_answers_to_a_hex_request_match_python() {
    replay_fixture("torta-movimento");
}

#[test]
fn a_stat_effect_with_a_floor_matches_python() {
    replay_fixture("efeitos-piso");
}

#[test]
fn every_affects_filter_of_stat_and_target_effects_matches_python() {
    replay_fixture("efeitos-filtros");
}

#[test]
fn numbers_answered_as_decimals_and_padded_text_match_python() {
    for fixture in [
        "torta-numero-decimal",
        "torta-numero-decimal-inteiro",
        "torta-numero-texto-com-espacos",
    ] {
        replay_fixture(fixture);
    }
}
