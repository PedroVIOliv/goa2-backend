//! A tarefa de uma partida: dona de `Game`, `State` e `Session`, atende **um comando por vez**.
//!
//! Isso dá de graça a ordem de mensagens do Python (`outbound_lock` e `lock`): "`ACTION_RESULT`
//! ao autor, depois `STATE_UPDATE` ao autor, depois aos outros, tudo do mesmo estado". Ninguém
//! mais toca no estado, então não há trava. Aqui não há regra de jogo: o servidor entrega o
//! comando à sessão do motor e monta as mensagens.
//!
//! **Cada comando é uma transação** (`Live::mutate`): cópia do `State` e da sessão antes, e a
//! aplicação dentro de `catch_unwind`. Em pânico (ou erro) a cópia volta, só o autor recebe
//! `ERROR`, e a partida segue. O envio vem depois da aplicação, então nada saiu ainda.

use goa2::domain::state::{Game, Phase, State};
use goa2::domain::view::{self, Viewer};
use goa2::domain::visibility;
use goa2::engine::session::{CommandError, Session, SessionResult, py_str};
use serde_json::{Map, Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Onde a conexão senta: um herói (índice em `Game::heroes`) ou a arquibancada.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Seat {
    Hero(u8),
    Spectator,
}

/// O que a tarefa da partida manda para a tarefa de uma conexão.
#[derive(Debug)]
pub enum Out {
    /// Uma mensagem já em JSON (a mesma `Arc` vai a todos os espectadores).
    Text(Arc<str>),
    /// Fechar com este código e motivo.
    Close(u16, &'static str),
}

/// O que as conexões e o registro mandam para a tarefa da partida.
#[derive(Debug)]
pub enum Cmd {
    /// Uma conexão nova, já autenticada. A partida manda a ela a `STATE_UPDATE` inteira.
    Join {
        seat: Seat,
        conn: u64,
        tx: mpsc::Sender<Out>,
    },
    /// A conexão acabou.
    Leave { conn: u64 },
    /// Uma mensagem de texto do cliente, como chegou.
    Text { conn: u64, text: String },
}

struct Conn {
    id: u64,
    seat: Seat,
    tx: mpsc::Sender<Out>,
    last_ping: Option<Instant>,
    last_pointer: Option<Instant>,
}

/// O que o Python faz com `PING` e `POINTER` demais: descarta calado.
const PING_MIN_INTERVAL: Duration = Duration::from_millis(450);
const POINTER_MIN_INTERVAL: Duration = Duration::from_millis(60);
const POINTER_ZONES: [&str; 10] = [
    "COMMIT",
    "PLAYED",
    "ULTIMATE",
    "DECK",
    "DISCARD",
    "SPELLBOOK",
    "STATUS",
    "WISH",
    "HAND",
    "SHEET",
];
const PING_CARD_ZONES: [&str; 6] = ["CURRENT", "EXTRA", "PLAYED", "DISCARD", "ULTIMATE", "CAST"];

/// As jogadas que mudam a partida e que o servidor já atende (as outras ainda não existem aqui).
enum Mutation {
    Commit(String),
    Pass,
    Submit {
        request_id: String,
        selection: Value,
    },
}

/// A partida ao vivo. Pública para os testes a conduzirem sem rede (`handle`).
pub struct Live {
    pub id: String,
    pub game: Game,
    pub st: State,
    pub session: Session,
    /// `{hero_id: nome do jogador}`, na ordem enviada; vazio se ninguém deu nome.
    pub hero_names: Map<String, Value>,
    conns: Vec<Conn>,
    max_spectators: Option<usize>,
}

pub fn log(message: &str) {
    eprintln!("goa2-server: {message}");
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "pânico sem mensagem".into())
}

fn encode(value: &Value) -> Arc<str> {
    // `Value` não falha ao virar texto (chaves são sempre texto).
    Arc::from(serde_json::to_string(value).unwrap_or_default())
}

fn error_message(detail: &str) -> Value {
    json!({"type": "ERROR", "detail": detail})
}

/// `CLIENT_ACTION_ID_RE`: `[A-Za-z0-9._:-]{1,64}`.
fn client_action_id(data: &Map<String, Value>) -> Option<String> {
    let id = data.get("client_action_id")?.as_str()?;
    let valid = (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
    valid.then(|| id.to_string())
}

impl Live {
    pub fn new(
        id: String,
        game: Game,
        st: State,
        hero_names: Map<String, Value>,
        max_spectators: Option<usize>,
    ) -> Live {
        let session = Session::new(&game, &st);
        Live {
            id,
            game,
            st,
            session,
            hero_names,
            conns: Vec::new(),
            max_spectators,
        }
    }

    fn viewer(seat: Seat) -> Viewer {
        match seat {
            Seat::Hero(h) => Viewer::Hero(h),
            Seat::Spectator => Viewer::Spectator,
        }
    }

    /// Quantas conexões a partida tem agora (para o teto e para os testes).
    pub fn connections(&self) -> usize {
        self.conns.len()
    }

    /// Atende um comando. Não espera nada: o envio é `try_send` na fila de cada conexão.
    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Join { seat, conn, tx } => self.join(seat, conn, tx),
            Cmd::Leave { conn } => self.conns.retain(|c| c.id != conn),
            Cmd::Text { conn, text } => self.on_text(conn, &text),
        }
    }

    // ---- Envio ---------------------------------------------------------------------------------

    /// Manda à conexão `i`. `false` se a fila dela estava cheia ou fechada (ela sai da partida).
    fn push(&self, i: usize, msg: &Arc<str>) -> bool {
        self.conns[i]
            .tx
            .try_send(Out::Text(Arc::clone(msg)))
            .is_ok()
    }

    /// Tira da partida as conexões que não aceitaram a mensagem. A fila cheia é um cliente
    /// atrasado: soltar o `Sender` fecha o canal e a conexão fecha (1013); o frontend reconecta e
    /// recebe o estado inteiro.
    fn drop_conns(&mut self, dead: &[u64]) {
        if dead.is_empty() {
            return;
        }
        for c in self.conns.iter().filter(|c| dead.contains(&c.id)) {
            log(&format!(
                "partida {}: conexão {} fechada (fila cheia ou fechada)",
                self.id, c.id
            ));
        }
        self.conns.retain(|c| !dead.contains(&c.id));
    }

    fn reply(&mut self, conn: usize, value: &Value) {
        let msg = encode(value);
        if !self.push(conn, &msg) {
            let id = self.conns[conn].id;
            self.drop_conns(&[id]);
        }
    }

    fn error(&mut self, conn: usize, detail: &str) {
        self.reply(conn, &error_message(detail));
    }

    // ---- Mensagens montadas ----------------------------------------------------------------------

    /// O que é igual para todos os destinatários de um envio.
    fn shared(&self) -> Shared {
        let request = self.session.input_request(&self.game, &self.st);
        Shared {
            request,
            awaiting: visibility::awaiting(&self.game, &self.st),
            winner: self.session.winner(&self.st),
        }
    }

    /// `_build_state_update`, mais os eventos e o eco do `client_action_id`.
    fn state_update(
        &self,
        shared: &Shared,
        viewer: Viewer,
        events: &[Value],
        action_id: Option<&str>,
    ) -> Value {
        let mut m = Map::new();
        m.insert("type".into(), json!("STATE_UPDATE"));
        m.insert("view".into(), view::build(&self.game, &self.st, viewer));
        if let Some(request) = &shared.request
            && let Some(mine) = visibility::request_for(&self.game, &self.st, request, viewer)
        {
            m.insert("input_request".into(), mine);
        }
        m.insert("awaiting_input".into(), json!(shared.awaiting));
        if let Some(winner) = shared.winner {
            m.insert("winner".into(), json!(winner));
        }
        if !self.hero_names.is_empty() {
            m.insert("hero_names".into(), Value::Object(self.hero_names.clone()));
        }
        // `if events:` é sobre a lista inteira, antes do filtro.
        if !events.is_empty() {
            let mine = visibility::events_for(&self.game, &self.st, events, viewer);
            m.insert("events".into(), Value::Array(mine));
        }
        if let Some(id) = action_id {
            m.insert("client_action_id".into(), json!(id));
        }
        Value::Object(m)
    }

    /// `_action_result_message`, só para o autor.
    fn action_result(
        &self,
        result: &SessionResult,
        shared: &Shared,
        viewer: Viewer,
        action_id: Option<&str>,
    ) -> Value {
        let events = visibility::events_for(&self.game, &self.st, &result.events, viewer);
        let request = shared
            .request
            .as_ref()
            .and_then(|r| visibility::request_for(&self.game, &self.st, r, viewer));
        let mut m = Map::new();
        m.insert("type".into(), json!("ACTION_RESULT"));
        m.insert("result_type".into(), json!(result.result_type.name()));
        m.insert("current_phase".into(), json!(result.phase.name()));
        m.insert("events".into(), Value::Array(events));
        m.insert("input_request".into(), request.unwrap_or(Value::Null));
        m.insert("awaiting_input".into(), json!(shared.awaiting));
        m.insert("winner".into(), json!(result.winner));
        if let Some(id) = action_id {
            m.insert("client_action_id".into(), json!(id));
        }
        Value::Object(m)
    }

    /// Depois de uma jogada aceita: `ACTION_RESULT` ao autor, a `STATE_UPDATE` dele, e a dos outros
    /// (jogadores, depois a arquibancada, que recebe uma mensagem só). Tudo do mesmo estado.
    fn fan_out(&mut self, author: usize, result: &SessionResult, action_id: Option<&str>) {
        let shared = self.shared();
        let author_conn = self.conns[author].id;
        let mut dead = Vec::new();

        let viewer = Self::viewer(self.conns[author].seat);
        let reply = self.action_result(result, &shared, viewer, action_id);
        if !self.push(author, &encode(&reply)) {
            dead.push(author_conn);
        }
        let update = self.state_update(&shared, viewer, &result.events, action_id);
        if !self.push(author, &encode(&update)) {
            dead.push(author_conn);
        }

        let mut spectators: Option<Arc<str>> = None;
        for i in 0..self.conns.len() {
            if i == author {
                continue;
            }
            let seat = self.conns[i].seat;
            let msg = match seat {
                Seat::Hero(_) => {
                    encode(&self.state_update(&shared, Self::viewer(seat), &result.events, None))
                }
                Seat::Spectator => Arc::clone(spectators.get_or_insert_with(|| {
                    encode(&self.state_update(&shared, Viewer::Spectator, &result.events, None))
                })),
            };
            if !self.push(i, &msg) {
                dead.push(self.conns[i].id);
            }
        }
        self.drop_conns(&dead);
    }

    // ---- Conexões --------------------------------------------------------------------------------

    fn join(&mut self, seat: Seat, id: u64, tx: mpsc::Sender<Out>) {
        let spectators = self
            .conns
            .iter()
            .filter(|c| c.seat == Seat::Spectator)
            .count();
        if seat == Seat::Spectator && self.max_spectators.is_some_and(|max| spectators >= max) {
            let _ = tx.try_send(Out::Close(1013, "Too many spectators"));
            return;
        }
        let conn = Conn {
            id,
            seat,
            tx,
            last_ping: None,
            last_pointer: None,
        };
        // Um socket por token de jogador: o novo derruba o antigo (4002), que fica no lugar dele
        // na ordem, como a chave de um dicionário.
        let previous = match seat {
            Seat::Hero(_) => self.conns.iter().position(|c| c.seat == seat),
            Seat::Spectator => None,
        };
        let at = match previous {
            Some(p) => {
                let old = std::mem::replace(&mut self.conns[p], conn);
                // Fila cheia: soltar o `Sender` basta, a conexão velha fecha de qualquer jeito.
                let _ = old
                    .tx
                    .try_send(Out::Close(4002, "Connection superseded by a newer session"));
                p
            }
            None => {
                self.conns.push(conn);
                self.conns.len() - 1
            }
        };
        let shared = self.shared();
        let update = self.state_update(&shared, Self::viewer(seat), &[], None);
        self.reply(at, &update);
    }

    // ---- Mensagens do cliente --------------------------------------------------------------------

    fn on_text(&mut self, conn_id: u64, text: &str) {
        let Some(ci) = self.conns.iter().position(|c| c.id == conn_id) else {
            return;
        };
        let seat = self.conns[ci].seat;
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return self.error(ci, "Invalid JSON");
        };
        let Value::Object(data) = value else {
            // O Python deixa a conexão cair; aqui é `ERROR` (diferença de propósito).
            return self.error(ci, "Message must be a JSON object");
        };
        let msg_type = data.get("type").map(py_str).unwrap_or_default();

        if seat == Seat::Spectator && msg_type != "GET_VIEW" {
            return self.error(ci, "Spectators can only GET_VIEW");
        }
        let action_id = client_action_id(&data);
        match msg_type.as_str() {
            "PING" => self.ping(ci, &data),
            "POINTER" => self.pointer(ci, &data),
            "GET_VIEW" => {
                let shared = self.shared();
                let update =
                    self.state_update(&shared, Self::viewer(seat), &[], action_id.as_deref());
                self.reply(ci, &update);
            }
            "COMMIT_CARD" => {
                let card = data.get("card_id").map(py_str).unwrap_or_default();
                self.mutate(ci, Mutation::Commit(card), action_id);
            }
            "PASS_TURN" => self.mutate(ci, Mutation::Pass, action_id),
            "SUBMIT_INPUT" => {
                let request_id = match data.get("request_id") {
                    None => String::new(),
                    Some(Value::String(s)) => s.clone(),
                    Some(_) => return self.error(ci, "request_id must be a string"),
                };
                let selection = data.get("selection").cloned().unwrap_or(Value::Null);
                self.mutate(
                    ci,
                    Mutation::Submit {
                        request_id,
                        selection,
                    },
                    action_id,
                );
            }
            "ROLLBACK" => self.rollback(ci),
            // Existem no Python; entram nas fatias F4 a F11 do desenho.
            "UNCOMMIT_CARD" | "FINISH_PLANNING" | "STARTING_POSITION" | "SET_READY"
            | "CHEATS_GOLD" | "PROPOSE_OVERRIDE" | "VOTE_OVERRIDE" | "CANCEL_OVERRIDE" => {
                self.error(ci, &format!("Message type not supported yet: {msg_type}"));
            }
            _ => {
                // Erro devolvido pelo tratador (não levantado): leva o eco do `client_action_id`.
                let mut reply = error_message(&format!("Unknown message type: {msg_type}"));
                if let (Some(id), Some(m)) = (&action_id, reply.as_object_mut()) {
                    m.insert("client_action_id".into(), json!(id));
                }
                self.reply(ci, &reply);
            }
        }
    }

    /// `ROLLBACK` sem desfazer (F4): só as conferências do Python e o erro de "sem foto".
    fn rollback(&mut self, ci: usize) {
        let Seat::Hero(h) = self.conns[ci].seat else {
            return;
        };
        let me = self.game.heroes[h as usize].id.clone();
        let detail = if self.st.current_actor.is_none() {
            CommandError::NotYourTurn {
                actual: me,
                expected: "(no active actor)".into(),
            }
            .to_string()
        } else {
            let responder = match &self.st.request {
                Some(r) => Some(goa2::domain::wire::player_id(&self.game, r.player)),
                None => self
                    .st
                    .current_actor
                    .map(|e| self.game.entity_py_id(&self.st.entities[e as usize])),
            };
            match responder {
                Some(r) if r != me => CommandError::NotYourTurn {
                    actual: me,
                    expected: r,
                }
                .to_string(),
                _ => "No rollback snapshot available".to_string(),
            }
        };
        self.error(ci, &detail);
    }

    /// `COMMIT_CARD`, `PASS_TURN` e `SUBMIT_INPUT`: a transação do comando.
    fn mutate(&mut self, ci: usize, mutation: Mutation, action_id: Option<String>) {
        let Seat::Hero(hero) = self.conns[ci].seat else {
            return;
        };
        let before = (self.st.clone(), self.session.clone());
        let Live {
            game, st, session, ..
        } = self;
        let applied = catch_unwind(AssertUnwindSafe(|| match &mutation {
            Mutation::Commit(card_id) => session.commit_card(game, st, hero, card_id),
            Mutation::Pass => session.pass_turn(game, st, hero),
            Mutation::Submit {
                request_id,
                selection,
            } => session.submit(game, st, hero, request_id, selection),
        }));
        match applied {
            Ok(Ok(result)) => self.fan_out(ci, &result, action_id.as_deref()),
            Ok(Err(e)) => {
                (self.st, self.session) = before;
                self.error(ci, &e.to_string());
            }
            Err(payload) => {
                (self.st, self.session) = before;
                log(&format!(
                    "partida {}: pânico num comando, estado restaurado: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                self.error(
                    ci,
                    "Internal error while processing the command; the game state was not changed",
                );
            }
        }
    }

    // ---- PING e POINTER (repasse, sem tocar no jogo) -------------------------------------------

    fn ping(&mut self, ci: usize, data: &Map<String, Value>) {
        let now = Instant::now();
        if self.conns[ci]
            .last_ping
            .is_some_and(|last| now.duration_since(last) < PING_MIN_INTERVAL)
        {
            return;
        }
        self.conns[ci].last_ping = Some(now);
        if matches!(self.st.phase, Phase::Resolution | Phase::LevelUp) {
            return;
        }
        let Seat::Hero(h) = self.conns[ci].seat else {
            return;
        };
        match self.ping_target(data) {
            Ok(target) => {
                let msg = json!({
                    "type": "PING",
                    "ping_id": crate::ids::ping_id(),
                    "hero_id": self.game.heroes[h as usize].id,
                    "target": target,
                });
                self.relay(&msg, None);
            }
            Err(detail) => self.error(ci, detail),
        }
    }

    /// `_normalize_ping_target`: o alvo do `PING`, validado. Carta é por lugar na mesa, e não por id,
    /// para apontar uma carta virada sem revelar qual é.
    fn ping_target(&self, data: &Map<String, Value>) -> Result<Value, &'static str> {
        let target = data
            .get("target")
            .and_then(Value::as_object)
            .ok_or("PING target must be an object")?;
        match target.get("kind").and_then(Value::as_str) {
            Some("HEX") => {
                let raw = target
                    .get("hex")
                    .and_then(Value::as_object)
                    .ok_or("PING hex target must include hex coordinates")?;
                let coord = |k: &str| raw.get(k).and_then(Value::as_i64);
                let (Some(q), Some(r), Some(s)) = (coord("q"), coord("r"), coord("s")) else {
                    return Err("PING hex coordinates must be integers");
                };
                let hex = (|| {
                    let h =
                        goa2::domain::board::Hex::new(i8::try_from(q).ok()?, i8::try_from(r).ok()?);
                    (i64::from(h.s()) == s).then_some(h)
                })();
                if hex.is_none_or(|h| self.game.board.tile_at(h).is_none()) {
                    return Err("PING hex is not on the board");
                }
                Ok(json!({"kind": "HEX", "hex": {"q": q, "r": r, "s": s}}))
            }
            Some("CARD") => {
                let hero_id = target.get("hero_id").and_then(Value::as_str);
                let hero_id = hero_id
                    .filter(|h| !h.is_empty() && h.chars().count() <= 100)
                    .ok_or("PING card target must include a valid hero_id")?;
                let zone = target
                    .get("zone")
                    .and_then(Value::as_str)
                    .filter(|z| PING_CARD_ZONES.contains(z))
                    .ok_or("PING card target has an invalid zone")?;
                let h = self
                    .game
                    .heroes
                    .iter()
                    .position(|g| g.id == hero_id)
                    .ok_or("PING card target hero was not found")?;
                let hero = &self.st.heroes[h];
                let mut normalized = json!({"kind": "CARD", "hero_id": hero_id, "zone": zone});
                let exists = match zone {
                    "CURRENT" => hero.current.is_some(),
                    // A segunda carta do turno (Emmitt) ainda não existe no motor.
                    "EXTRA" => false,
                    "ULTIMATE" => self.game.heroes[h].ultimate.is_some() && hero.level >= 8,
                    _ => {
                        let index = target
                            .get("index")
                            .and_then(Value::as_u64)
                            .and_then(|i| usize::try_from(i).ok())
                            .ok_or("PING card target zone requires a non-negative index")?;
                        normalized["index"] = json!(index);
                        match zone {
                            "PLAYED" => hero.played.get(index).is_some_and(Option::is_some),
                            "DISCARD" => index < hero.discard.len(),
                            // Magias lançadas (`CAST`): sem herói de magias no motor ainda.
                            _ => false,
                        }
                    }
                };
                if exists {
                    Ok(normalized)
                } else {
                    Err("PING card target is not currently on the table")
                }
            }
            _ => Err("PING target kind must be HEX or CARD"),
        }
    }

    fn pointer(&mut self, ci: usize, data: &Map<String, Value>) {
        let now = Instant::now();
        if self.conns[ci]
            .last_pointer
            .is_some_and(|last| now.duration_since(last) < POINTER_MIN_INTERVAL)
        {
            return;
        }
        self.conns[ci].last_pointer = Some(now);
        let Seat::Hero(h) = self.conns[ci].seat else {
            return;
        };
        let mut message = Map::new();
        message.insert("type".into(), json!("POINTER"));
        message.insert("hero_id".into(), json!(self.game.heroes[h as usize].id));
        if data.get("hidden") == Some(&Value::Bool(true)) {
            message.insert("hidden".into(), json!(true));
        } else {
            let (x, z) = (data.get("x"), data.get("z"));
            if x.is_some_and(|v| !v.is_null()) || z.is_some_and(|v| !v.is_null()) {
                let in_range =
                    |v: &Value| v.as_f64().is_some_and(|f| (-100.0..=100.0).contains(&f));
                let (Some(x), Some(z)) = (x.filter(|v| v.is_number()), z.filter(|v| v.is_number()))
                else {
                    return;
                };
                if !(in_range(x) && in_range(z)) {
                    return;
                }
                message.insert("x".into(), x.clone());
                message.insert("z".into(), z.clone());
            } else {
                let target = data
                    .get("target_hero_id")
                    .and_then(Value::as_str)
                    .filter(|t| t.chars().count() <= 64 && t.starts_with("hero_"));
                let zone = data
                    .get("zone")
                    .and_then(Value::as_str)
                    .filter(|z| POINTER_ZONES.contains(z));
                let (Some(target), Some(zone)) = (target, zone) else {
                    return;
                };
                message.insert("target_hero_id".into(), json!(target));
                message.insert("zone".into(), json!(zone));
            }
        }
        self.relay(&Value::Object(message), Some(ci));
    }

    /// Manda a mesma mensagem a todos (menos `except`).
    fn relay(&mut self, message: &Value, except: Option<usize>) {
        let msg = encode(message);
        let mut dead = Vec::new();
        for i in 0..self.conns.len() {
            if Some(i) != except && !self.push(i, &msg) {
                dead.push(self.conns[i].id);
            }
        }
        self.drop_conns(&dead);
    }
}

/// O que é igual para todos os destinatários de um envio.
struct Shared {
    request: Option<Value>,
    awaiting: Vec<String>,
    winner: Option<&'static str>,
}

/// A tarefa da partida: um comando por vez, até todos os remetentes sumirem. O que muda a partida
/// já está numa transação (`Live::mutate`); esta rede de segurança cobre o resto (montar uma
/// mensagem, entrar uma conexão): um pânico ali perde aquele comando e a partida segue.
pub async fn run(mut live: Live, mut commands: mpsc::Receiver<Cmd>) {
    while let Some(cmd) = commands.recv().await {
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| live.handle(cmd))) {
            log(&format!(
                "partida {}: pânico fora da transação, comando perdido: {}",
                live.id,
                panic_message(payload.as_ref())
            ));
        }
    }
}
