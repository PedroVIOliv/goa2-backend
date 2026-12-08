//! O relógio de partida (F6) conferido contra o Python, passo a passo, **sem esperar tempo de
//! verdade**.
//!
//! As partidas de `tests/fixtures/relogio/*.jsonl.gz` foram gravadas pelo motor de referência
//! (`tools/servidor/gravar_relogio.py`): a hora do Python é uma variável, as mensagens passam pelos
//! tratadores de verdade do `ws.py` e pelo coordenador do relógio (`time_control.py`), e as escolhas
//! aleatórias saem de um sorteio roteirizado e gravado. Aqui cada uma é refeita pela tarefa da
//! partida (`Live`), com a **mesma hora** injetada (`Live::with_time_source`) e o mesmo sorteio
//! (`Live::with_chooser`); em cada passo se compara:
//! - a resposta ao autor (ou o `ERROR`), campo a campo;
//! - a `STATE_UPDATE` de cada destinatário pelo CRC-32 dos bytes, **com `time_control` e `clock`
//!   na visão** (a hora é a mesma, então o relógio sai igual byte a byte);
//! - o resumo do estado (`digest`) e as linhas que o passo pôs no log de decisões (`timer_timeout`,
//!   `clock`, `clock_turn`);
//! - o instante em que o prazo único vence, e o estado e o relógio ativo depois do passo.
//!
//! Depois vêm os testes que o Python não tem como gravar: o relógio **sobrevive ao rewind** (o
//! defeito 2 do Python) e ao reinício, a pausa por consenso, e a recusa do desfazer depois de uma
//! decisão automática.

use flate2::Crc;
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game, digest};
use goa2::domain::wire::Events;
use goa2::engine::clock::TimeControl;
use goa2::engine::replay::{RULES_VERSION, Setup};
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, GameLog, Live, Out, Seat};
use goa2_server::store::{Meta, Store};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// Uma pasta só deste teste, apagada no fim pelo nome exato.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("goa2-f6-{name}-{}", std::process::id()));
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
        "{}/../tests/fixtures/relogio/{name}.jsonl.gz",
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

fn crc_pair(message: &Value) -> Value {
    let raw = serde_json::to_vec(message).unwrap();
    let canonical = serde_json::to_vec(&sorted(message)).unwrap();
    json!([crc(&raw), crc(&canonical)])
}

/// O `request_id` de um evento `TIMER_EXPIRED`.
fn blank_event(event: &mut Value) {
    if let Some(id) = event
        .get_mut("metadata")
        .and_then(|m| m.get_mut("request_id"))
        .filter(|id| !id.is_null())
    {
        *id = json!("ID");
    }
}

/// Os ids sorteados do Python viram `"ID"` (`blank` do gravador): o pedido, os pedidos de troca,
/// o `request_id` dos avisos do relógio e o pedido ativo do relógio na visão.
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
    if let Some(events) = message.get_mut("events").and_then(Value::as_array_mut) {
        events.iter_mut().for_each(blank_event);
    }
    if let Some(active) = message
        .get_mut("view")
        .and_then(|v| v.get_mut("clock"))
        .and_then(|c| c.get_mut("active"))
        .and_then(|a| a.get_mut("request_id"))
        .filter(|id| !id.is_null())
    {
        *active = json!("ID");
    }
    message
}

/// Troca por `"ID"` os ids sorteados de 32 dígitos hexadecimais dentro de um texto (o `ERROR` de um
/// `request_id` que não é o do pedido em aberto diz qual é).
fn blank_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < bytes.len() {
        let run = bytes[i..]
            .iter()
            .take_while(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            .count();
        if run >= 32 && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            out.push_str("ID");
            i += run;
        } else {
            out.push(bytes[i] as char);
            i += 1;
        }
    }
    out
}

/// Os registros do log com o `request_id` trocado por `"ID"`.
fn blank_records(records: Vec<Value>) -> Vec<Value> {
    records
        .into_iter()
        .map(|mut r| {
            if let Some(id) = r.get_mut("request_id").filter(|id| !id.is_null()) {
                *id = json!("ID");
            }
            r
        })
        .collect()
}

/// O sorteio roteirizado: cada chamada tira da fila `[índice, tamanho]` do passo e confere o tamanho.
type Script = Arc<Mutex<VecDeque<(usize, usize)>>>;

struct Rig {
    live: Live,
    heroes: Vec<String>,
    time: Arc<AtomicI64>,
    script: Script,
    /// Um socket por herói (na ordem da mesa) e, por último, o do espectador.
    rx: Vec<mpsc::Receiver<Out>>,
    latest: Vec<Value>,
    log: PathBuf,
    seen: usize,
    _dir: Dir,
}

fn names(setup: &Value, key: &str) -> Vec<String> {
    setup[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().into())
        .collect()
}

impl Rig {
    fn new(name: &str, head: &Value) -> Rig {
        let setup = &head["setup"];
        let (red, blue) = (names(setup, "red"), names(setup, "blue"));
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
        let hero_ids = names(head, "heroes");
        let table: Vec<String> = game.heroes.iter().map(|h| h.id.to_string()).collect();
        assert_eq!(table, hero_ids, "a ordem da mesa é a do gravador");
        // O nível de saída (o Emmitt no 8 joga duas cartas): o gravador o põe do mesmo jeito.
        if let Some(levels) = setup.get("levels").and_then(Value::as_object) {
            for (hero, level) in levels {
                let at = table.iter().position(|h| h == hero).expect("herói da mesa");
                st.heroes[at].level = level.as_u64().expect("nível") as u8;
            }
        }
        let config = TimeControl::validate(&setup["time_control"]).expect("time_control válido");

        let dir = Dir::new(name);
        let store = Store {
            replays: dir.0.join("replays"),
            games: dir.0.join("games"),
        };
        fs::create_dir_all(&store.replays).expect("pasta do log");
        let id = format!("relogio-{name}");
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
            bot_specs: Map::new(),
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
            time_control: Some(config.clone()),
        };
        // O cabeçalho do log (o rewind refaz a partida a partir dele).
        let header = goa2_server::store::setup_line(&id, &log_setup, &Map::new(), 0.0)
            .expect("cabeçalho do log");
        goa2_server::store::create_log(&store.log_path(&id), &header).expect("arquivo do log");
        let gamelog = GameLog::new(&store, meta, log_setup, Arc::new(all), 0, None);

        let time = Arc::new(AtomicI64::new(0));
        let script: Script = Arc::new(Mutex::new(VecDeque::new()));
        let clock_time = Arc::clone(&time);
        let pick_script = Arc::clone(&script);
        let live = Live::new(
            id.clone(),
            game,
            st,
            Map::new(),
            None,
            GameOptions { undo: true },
        )
        .with_log(gamelog)
        .with_player_tokens(
            hero_ids
                .iter()
                .map(|h| (h.clone(), format!("token_{h}")))
                .collect(),
        )
        .with_time_source(Arc::new(move || clock_time.load(Ordering::SeqCst)))
        .with_clock(config, None)
        .with_chooser(Box::new(move |n| {
            let (i, size) = pick_script
                .lock()
                .unwrap()
                .pop_front()
                .expect("o Rust sorteou mais vezes do que o Python");
            assert_eq!(n, size, "o tamanho da lista sorteada");
            i
        }));

        let mut rig = Rig {
            live,
            heroes: hero_ids,
            time,
            script,
            rx: Vec::new(),
            latest: Vec::new(),
            log: store.log_path(&id),
            seen: 1,
            _dir: dir,
        };
        for i in 0..=rig.heroes.len() {
            let (tx, rx) = mpsc::channel(8192);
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

    /// A mensagem do fixture com o `request_id` do Rust no lugar de `CURRENT`.
    fn translate(&self, seat: usize, msg: &Value) -> Value {
        let mut msg = msg.clone();
        if msg["request_id"].as_str() == Some("CURRENT") {
            let found = std::iter::once(&self.latest[seat])
                .chain(self.latest.iter())
                .find_map(|u| u["input_request"]["request_id"].as_str());
            if let Some(found) = found {
                msg["request_id"] = json!(found);
            }
        }
        msg
    }

    fn at(&self, ms: i64) {
        self.time.store(ms, Ordering::SeqCst);
    }

    fn say(&mut self, seat: usize, msg: &Value) {
        self.live.handle(Cmd::Text {
            conn: seat as u64 + 1,
            text: msg.to_string(),
        });
    }
}

/// Refaz os `steps` do fixture na partida do Rust e confere cada um. Devolve quantas decisões
/// automáticas (`timer_timeout`) o log ganhou.
fn run_steps(rig: &mut Rig, name: &str, steps: &[Value]) -> usize {
    let mut automatic = 0;
    for step in steps {
        let n = step["n"].as_u64().unwrap();
        let kind = step["kind"].as_str().unwrap();
        let at = |what: &str| format!("{name} passo {n} ({kind}): {what}");
        rig.at(step["at"].as_i64().unwrap());
        *rig.script.lock().unwrap() = step["choices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c[0].as_u64().unwrap() as usize,
                    c[1].as_u64().unwrap() as usize,
                )
            })
            .collect();

        let got;
        let mut author = None;
        if kind == "deadline" {
            rig.live.on_deadline();
            got = rig.drain();
        } else {
            let hero = step["hero"].as_str().unwrap();
            let seat = rig.heroes.iter().position(|h| h == hero).unwrap();
            let msg = rig.translate(seat, &step["msg"]);
            rig.say(seat, &msg);
            got = rig.drain();
            author = Some(seat);
        }
        assert!(
            rig.script.lock().unwrap().is_empty(),
            "{}",
            at("o Python sorteou mais vezes do que o Rust")
        );

        let who: Vec<String> = rig
            .heroes
            .iter()
            .cloned()
            .chain(["spectator".into()])
            .collect();
        match author {
            Some(seat) if step["raised"] == true => {
                let mut reply = got[seat][0].clone();
                let mut want = step["reply"].clone();
                for message in [&mut reply, &mut want] {
                    if let Some(detail) = message["detail"].as_str().map(blank_text) {
                        message["detail"] = json!(detail);
                    }
                }
                assert_eq!(reply, want, "{}", at("resposta"));
                if let Some(updates) = step.get("updates") {
                    // Erro levantado depois de avisos do relógio: todos veem os avisos.
                    for (i, w) in who.iter().enumerate() {
                        let count = if i == seat { 2 } else { 1 };
                        assert_eq!(got[i].len(), count, "{}", at(&format!("mensagens de {w}")));
                        let seen = blank_ids(got[i].last().unwrap());
                        assert_eq!(
                            crc_pair(&seen),
                            updates[w],
                            "{}",
                            at(&format!("CRC de {w}"))
                        );
                    }
                } else {
                    for (i, other) in got.iter().enumerate() {
                        let count = usize::from(i == seat);
                        assert_eq!(other.len(), count, "{}", at("o erro só vai ao autor"));
                    }
                }
            }
            _ => {
                if let Some(seat) = author {
                    let reply = blank_ids(&got[seat][0]);
                    assert_eq!(&reply, &step["reply"], "{}", at("resposta"));
                }
                let updates = step["updates"].as_object().unwrap();
                for (i, w) in who.iter().enumerate() {
                    let messages = &got[i];
                    let want = if Some(i) == author { 2 } else { 1 };
                    assert_eq!(messages.len(), want, "{}", at(&format!("mensagens de {w}")));
                    let update = messages.last().unwrap();
                    assert_eq!(update["type"], "STATE_UPDATE", "{}", at(w));
                    let seen = blank_ids(update);
                    if let Some(full) = step.get("full").and_then(|f| f.get(w)) {
                        assert_eq!(&seen, full, "{}", at(&format!("STATE_UPDATE de {w}")));
                    }
                    assert_eq!(
                        crc_pair(&seen),
                        updates[w],
                        "{}",
                        at(&format!("CRC da STATE_UPDATE de {w} (grave com --full)"))
                    );
                }
            }
        }

        assert_eq!(
            digest(&rig.live.game, &rig.live.st),
            step["digest"],
            "{}",
            at("resumo do estado")
        );
        let logged = blank_records(rig.new_log_records());
        assert_eq!(
            Value::Array(logged.clone()),
            step["log"],
            "{}",
            at("registros do log")
        );
        automatic += logged
            .iter()
            .filter(|r| r["type"] == "timer_timeout")
            .count();
        assert_eq!(
            rig.live.clock_due_at(),
            step["due"].as_i64(),
            "{}",
            at("o prazo armado")
        );
        let clock = rig.live.clock().expect("relógio");
        assert_eq!(
            clock.status.name(),
            step["clock"]["status"],
            "{}",
            at("status")
        );
        assert_eq!(
            clock.active_kind.map(|k| k.name()),
            step["clock"]["kind"].as_str(),
            "{}",
            at("relógio ativo")
        );
    }
    automatic
}

fn replay_fixture(name: &str) {
    let lines = fixture(name);
    let mut rig = Rig::new(name, &lines[0]);
    let automatic = run_steps(&mut rig, name, &lines[1..]);
    assert!(
        automatic > 0 || name == "so-aviso",
        "{name}: nenhuma decisão automática"
    );
}

#[test]
fn one_against_one_matches_python() {
    replay_fixture("um-contra-um");
}

#[test]
fn two_against_two_with_suspension_matches_python() {
    replay_fixture("dois-contra-dois");
}

#[test]
fn an_advisory_clock_decides_nothing_and_matches_python() {
    replay_fixture("so-aviso");
}

#[test]
fn a_zero_time_match_matches_python() {
    replay_fixture("tempo-zero");
}

/// O Emmitt no nível 8 (duas cartas por turno) contra o Brogan: prazo vencido na primeira e na
/// segunda carta, `FINISH_PLANNING` e `UNCOMMIT_CARD`, passo a passo contra o Python.
#[test]
fn emmitt_with_two_cards_matches_python() {
    replay_fixture("emmitt-contra-brogan");
}

// ---- O que o Python não tem como gravar ---------------------------------------------------------

/// A criação de uma partida 1 contra 1 com este `time_control`, como o gravador a montaria.
fn head_1v1(config: Value) -> Value {
    json!({
        "setup": {
            "map": "forgotten_island", "red": ["Arien"], "blue": ["Brogan"],
            "game_type": "QUICK", "cheats": false, "seed": 7, "time_control": config,
        },
        "heroes": ["hero_arien", "hero_brogan"],
    })
}

fn long_clock() -> Value {
    json!({
        "planning_allowance_seconds": 100, "resolution_allowance_seconds": 100,
        "initiative_bonus_seconds": 0, "response_grant_seconds": 10,
        "initial_time_bank_seconds": 30, "time_bank_increment_seconds": 5,
        "max_time_bank_seconds": 60, "upgrade_allowance_seconds": 30,
        "automatic_turn_limit": 0, "enforce_timeouts": true,
    })
}

impl Rig {
    /// A primeira carta da mão do herói, na última visão dele.
    fn first_card(&self, seat: usize) -> String {
        self.latest[seat]["view"]["teams"]
            .as_object()
            .unwrap()
            .values()
            .flat_map(|t| t["heroes"].as_array().unwrap())
            .find(|h| h["id"] == self.heroes[seat])
            .unwrap()["hand"][0]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// Todos marcam pronto, um por vez, `gap` ms de distância.
    fn ready_all(&mut self, start: i64, gap: i64) {
        for seat in 0..self.heroes.len() {
            self.at(start + gap * seat as i64);
            self.say(seat, &json!({"type": "SET_READY", "ready": true}));
            self.drain();
        }
    }

    fn commit(&mut self, seat: usize, at: i64) -> Vec<Vec<Value>> {
        self.at(at);
        let card = self.first_card(seat);
        self.say(seat, &json!({"type": "COMMIT_CARD", "card_id": card}));
        self.drain()
    }

    fn player(&self, hero: &str) -> goa2::engine::clock::PlayerClock {
        self.live
            .clock()
            .expect("relógio")
            .player(hero)
            .expect("jogador do relógio")
            .clone()
    }

    /// `proposer` abre uma proposta em `at`; devolve o id dela e o que o proponente recebeu.
    fn propose(&mut self, proposer: usize, proposal: &Value, at: i64) -> (String, Vec<Value>) {
        self.at(at);
        self.say(proposer, proposal);
        let got = self.drain();
        let id = got[proposer]
            .iter()
            .find(|m| m["type"] == "OVERRIDE_PROPOSED")
            .unwrap_or_else(|| panic!("sem proposta: {:?}", got[proposer]))["proposal_id"]
            .as_str()
            .unwrap()
            .to_string();
        (id, got[proposer].clone())
    }

    /// `seat` vota sim em `at`; devolve o que `watcher` recebeu.
    fn vote(&mut self, seat: usize, id: &str, at: i64, watcher: usize) -> Vec<Value> {
        self.at(at);
        self.say(
            seat,
            &json!({"type": "VOTE_OVERRIDE", "proposal_id": id, "approve": true}),
        );
        self.drain()[watcher].clone()
    }
}

/// O defeito 2 do Python, ao contrário: o relógio **continua o mesmo** depois do rewind, e a
/// negociação da proposta não é cobrada de ninguém.
#[test]
fn the_clock_survives_a_rewind_and_an_open_proposal_stops_it() {
    let mut rig = Rig::new("rewind", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 100_000);

    // Arien confirma aos 11 s (gastou 10 s de planejamento) e Brogan aos 31 s (gastou 30 s).
    rig.commit(0, 11_000);
    rig.commit(1, 31_000);
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 70_000);
    let revision = rig.live.clock().unwrap().revision;

    // Voltar para depois da carta do Arien (a decisão 0). A proposta fica aberta 60 s: nenhum
    // relógio anda nesse tempo.
    let (id, seen) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 1}),
        40_000,
    );
    assert!(
        seen.iter().all(|m| m["type"] != "OVERRIDE_RESOLVED"),
        "{seen:?}"
    );
    assert_eq!(
        rig.live.clock().unwrap().active_kind,
        None,
        "proposta aberta"
    );
    let seen = rig.vote(1, &id, 100_000, 0);
    let resolved = seen
        .iter()
        .find(|m| m["type"] == "OVERRIDE_RESOLVED")
        .unwrap_or_else(|| panic!("a proposta não foi resolvida: {seen:?}"));
    assert_eq!(resolved["outcome"], "applied", "{resolved}");

    // A partida voltou ao planejamento, com o Brogan sem carta; o relógio é o mesmo (não foi
    // recriado: o Python o recria e volta a esperar os jogadores) e os 60 s não foram cobrados.
    assert_eq!(rig.live.st.phase, goa2::domain::state::Phase::Planning);
    let clock = rig.live.clock().unwrap();
    assert_eq!(clock.status.name(), "RUNNING");
    assert!(clock.revision > revision);
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 70_000);
    assert_eq!(
        rig.live.clock().unwrap().active_hero_ids,
        ["hero_brogan"],
        "só o Brogan voltou a pensar"
    );
    // E o relógio dele volta a andar do instante da resolução.
    rig.commit(1, 105_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 65_000);
}

#[test]
fn a_rewind_to_an_earlier_turn_keeps_the_bank_and_refills_only_the_turn_pools() {
    let lines = fixture("um-contra-um");
    let mut rig = Rig::new("rewind-turno", &lines[0]);
    // 25 passos do Python: algumas viradas de turno, bancos já mexidos pelo tempo gasto e pelo
    // incremento de cada turno.
    run_steps(&mut rig, "rewind-turno", &lines[1..=25]);
    let before_turn = {
        let c = rig.live.clock().unwrap();
        (c.turn_round, c.turn_number)
    };
    assert_ne!(before_turn, (1, 1), "o roteiro virou de turno");
    let banks_before: Vec<i64> = ["hero_arien", "hero_brogan"]
        .iter()
        .map(|h| rig.player(h).time_bank_ms)
        .collect();
    let revision = rig.live.clock().unwrap().revision;
    let at = lines[25]["at"].as_i64().unwrap() + 5_000;

    // Os dois votam voltar ao começo da partida (a decisão 0 é a primeira carta confirmada).
    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 0}),
        at,
    );
    let seen = rig.vote(1, &id, at + 1_000, 0);
    let resolved = seen
        .iter()
        .find(|m| m["type"] == "OVERRIDE_RESOLVED")
        .unwrap_or_else(|| panic!("a proposta não foi resolvida: {seen:?}"));
    assert_eq!(resolved["outcome"], "applied", "{resolved}");
    assert_eq!((rig.live.st.round, rig.live.st.turn), (1, 1));

    let clock = rig.live.clock().unwrap();
    assert_eq!(clock.status.name(), "RUNNING", "o relógio não foi recriado");
    assert_eq!((clock.turn_round, clock.turn_number), (1, 1));
    assert!(clock.revision > revision);
    assert_eq!(clock.consecutive_automatic_turns, 0);
    for (i, hero) in ["hero_arien", "hero_brogan"].iter().enumerate() {
        let p = rig.player(hero);
        // O tempo do turno volta cheio (a mesa vai jogá-lo de novo) e o banco continua o mesmo:
        // nem volta ao inicial nem ganha um incremento de turno.
        assert_eq!(p.planning_allowance_ms, 6_000, "{hero}");
        assert_eq!(p.resolution_allowance_ms, 8_000, "{hero}");
        assert_eq!(p.time_bank_ms, banks_before[i], "{hero}");
    }
}

/// A família `pause`: depois do voto o relógio congela (ninguém é cobrado) e só volta quando todos
/// marcam pronto; enquanto isso nenhuma outra proposta abre.
#[test]
fn a_pause_vote_freezes_the_clock_until_everyone_is_ready() {
    let mut rig = Rig::new("pausa", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);

    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "pause"}),
        11_000,
    );
    // Proposta aberta: o tempo não anda.
    assert_eq!(rig.live.clock().unwrap().active_kind, None);
    let seen = rig.vote(1, &id, 12_000, 0);
    assert!(
        seen.iter()
            .any(|m| m["type"] == "OVERRIDE_RESOLVED" && m["outcome"] == "applied"),
        "{seen:?}"
    );
    assert_eq!(rig.live.clock().unwrap().status.name(), "PAUSED");
    assert_eq!(
        rig.live.clock_due_at(),
        None,
        "nenhum prazo armado em pausa"
    );
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);

    // Pausada, uma proposta nova é recusada.
    rig.at(30_000);
    rig.say(1, &json!({"type": "PROPOSE_OVERRIDE", "family": "pause"}));
    let got = rig.drain();
    assert_eq!(
        got[1][0]["detail"],
        "The match is paused; every player must ready up to resume"
    );

    // Dois minutos depois todos marcam pronto: o relógio volta de onde parou.
    rig.ready_all(150_000, 1_000);
    assert_eq!(rig.live.clock().unwrap().status.name(), "RUNNING");
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    rig.commit(0, 159_000);
    assert_eq!(
        rig.player("hero_arien").planning_allowance_ms,
        90_000 - 8_000
    );
}

/// Um override de `patch` aprovado com o relógio andando: a votação não cobra ninguém (o relógio
/// para na abertura), a operação vale e o relógio volta a andar; o `ov_patch` fica no log.
#[test]
fn a_patch_vote_charges_nobody_and_the_clock_runs_again() {
    let mut rig = Rig::new("patch", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    rig.commit(0, 11_000);
    assert_eq!(rig.player("hero_arien").planning_allowance_ms, 90_000);
    assert_eq!(rig.player("hero_brogan").planning_allowance_ms, 90_000);
    rig.new_log_records();

    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold",
                "args": {"hero_id": "hero_brogan", "value": 11}}),
        20_000,
    );
    assert_eq!(
        rig.live.clock().unwrap().active_kind,
        None,
        "proposta aberta"
    );
    // A mesa leva 60 s votando: o Brogan não paga por isso.
    let seen = rig.vote(1, &id, 80_000, 0);
    let resolved = seen
        .iter()
        .find(|m| m["type"] == "OVERRIDE_RESOLVED")
        .unwrap_or_else(|| panic!("a proposta não foi resolvida: {seen:?}"));
    assert_eq!(resolved["outcome"], "applied", "{resolved}");
    assert_eq!(rig.live.st.heroes[1].gold, 11);
    assert_eq!(
        rig.player("hero_brogan").planning_allowance_ms,
        100_000 - 19_000
    );
    assert!(
        rig.live.clock().unwrap().active_kind.is_some(),
        "o relógio volta a andar"
    );
    let logged = rig.new_log_records();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0]["type"], "ov_patch");
    assert_eq!(logged[0]["op"], "set_gold");
    assert_eq!(logged[0]["hero"], "hero_arien");
    assert_eq!(logged[0]["voters"], json!(["hero_arien", "hero_brogan"]));
}

/// Com a partida pausada só o `reveal_player` pode ser proposto (a mesa recupera um lugar sem
/// ninguém marcar pronto); o link vai aos jogadores e a partida segue pausada.
#[test]
fn a_player_link_can_be_revealed_while_the_match_is_paused() {
    let mut rig = Rig::new("revelar", &head_1v1(long_clock()));
    rig.ready_all(1_000, 0);
    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "pause"}),
        11_000,
    );
    rig.vote(1, &id, 12_000, 0);
    assert_eq!(rig.live.clock().unwrap().status.name(), "PAUSED");

    // Uma operação de `patch` é recusada na entrada; revelar o link, não.
    rig.at(20_000);
    rig.say(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold",
                "args": {"hero_id": "hero_arien", "value": 1}}),
    );
    let got = rig.drain();
    assert_eq!(
        got[0][0]["detail"],
        "The match is paused; every player must ready up to resume"
    );
    let (id, _) = rig.propose(
        0,
        &json!({"type": "PROPOSE_OVERRIDE", "family": "reveal_player",
                "args": {"hero_id": "hero_brogan"}}),
        21_000,
    );
    rig.at(22_000);
    rig.say(
        1,
        &json!({"type": "VOTE_OVERRIDE", "proposal_id": id, "approve": true}),
    );
    let got = rig.drain();
    for (seat, received) in got.iter().take(2).enumerate() {
        let links: Vec<&Value> = received
            .iter()
            .filter(|m| m["type"] == "PLAYER_LINK_REVEALED")
            .collect();
        assert_eq!(links.len(), 1, "jogador {seat}: {received:?}");
        assert_eq!(links[0]["hero_id"], "hero_brogan");
        assert_eq!(links[0]["token"], "token_hero_brogan");
    }
    assert!(
        got[2].iter().all(|m| m["type"] != "PLAYER_LINK_REVEALED"),
        "o espectador não recebe o token: {:?}",
        got[2]
    );
    assert_eq!(rig.live.clock().unwrap().status.name(), "PAUSED");
}

/// A ultimate do Emmitt joga duas cartas: confirmar a primeira não fecha o planejamento, então o
/// prazo dele continua correndo. Vencido sem nada confirmado, o Python confirma uma carta
/// sorteada e fecha o planejamento na sequência (`_apply_planning_timeout`); vencido com a
/// primeira confirmada, só fecha.
#[test]
fn emmitt_with_the_second_card_open_keeps_the_planning_clock_running() {
    for commits_first in [false, true] {
        let head = json!({
            "setup": {
                "map": "forgotten_island", "red": ["Emmitt"], "blue": ["Brogan"],
                "game_type": "QUICK", "cheats": false, "seed": 7, "time_control": long_clock(),
            },
            "heroes": ["hero_emmitt", "hero_brogan"],
        });
        let mut rig = Rig::new("emmitt", &head);
        rig.live.st.heroes[0].level = 8;
        rig.ready_all(1_000, 0);
        if commits_first {
            rig.commit(0, 2_000);
            assert!(
                !rig.player("hero_emmitt").planning_complete,
                "a segunda carta está em aberto"
            );
        }
        rig.commit(1, 3_000);
        rig.new_log_records();
        if !commits_first {
            let hand = rig.live.st.heroes[0].hand.len();
            rig.script.lock().unwrap().push_back((0, hand));
        }
        rig.at(1_000_000);
        rig.live.on_deadline();
        rig.drain();
        let actions: Vec<String> = rig
            .new_log_records()
            .iter()
            .filter(|r| r["type"] == "timer_timeout")
            .map(|r| r["action"].as_str().unwrap().to_string())
            .collect();
        let expected: &[&str] = if commits_first {
            &["finish_planning"]
        } else {
            &["commit", "finish_planning"]
        };
        assert_eq!(actions, expected, "commits_first = {commits_first}");
        assert_ne!(rig.live.st.phase, goa2::domain::state::Phase::Planning);
    }
}
