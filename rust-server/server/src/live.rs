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
//!
//! **O log** (`GameLog`, opcional): cada jogada aceita vira uma linha do log de decisões, no
//! formato do Python, **antes** do envio. O log é o save: o rewind e a volta depois de um reinício
//! refazem a partida dele (`goa2::engine::replay`). Sem log (`log: None`) nada disso existe, e a
//! partida não custa nada a mais. O relógio (F6) vai morar aqui, ao lado do `State`, e não dentro
//! dele: o rewind troca `game`, `st` e `session` e deixa o resto como está, então não há como
//! perder o relógio (o defeito 2 do Python, `docs/defeitos-do-python.md`).

use crate::history;
use crate::overrides::{self, FAMILIES, Proposal};
use crate::store::{self, Meta, Store, SwapMeta};
use goa2::data::HeroDef;
use goa2::domain::state::{Game, Phase, State};
use goa2::domain::view::{self, Viewer};
use goa2::domain::visibility;
use goa2::engine::replay::{self, Setup, is_decision};
use goa2::engine::session::{CommandError, GameOptions, Session, SessionResult, py_str};
use goa2::engine::starting_positions::SwapRequest;
use serde_json::{Map, Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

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
    /// `GET /games/{id}/overrides/history`: o log lido, com os rótulos do ponto de vista de `seat`.
    History {
        seat: Seat,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// `POST /games/{id}/bug-reports`: onde a partida está agora (rodada, turno, quantas decisões
    /// o log tem) e quem pergunta, para o relatório se ligar ao momento do replay.
    Position {
        seat: Seat,
        reply: oneshot::Sender<GamePosition>,
    },
    /// O registro quer tirar a partida da memória (o teto de partidas): `true` se ela aceitou
    /// (parada, sem conexão, sem votação aberta); aceitando, a tarefa fecha a fila e termina.
    Evict(oneshot::Sender<bool>),
}

/// Onde a partida está, para o relatório de bug (`routes_bug_reports.py`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamePosition {
    pub round: u16,
    pub turn: u8,
    /// Decisões do log (a posição do cursor do replay, `count_replay_decisions`); `None` com o log
    /// desligado.
    pub decisions: Option<usize>,
    /// O id do herói de quem perguntou; `None` para o espectador.
    pub hero: Option<String>,
}

/// O que o registro enxerga de uma partida sem pedir nada a ela: serve a escolher quem sai da
/// memória (a parada há mais tempo e sem conexão).
#[derive(Debug)]
pub struct Stats {
    base: Instant,
    connections: AtomicUsize,
    last_active_ms: AtomicU64,
    finished: AtomicBool,
}

impl Stats {
    pub fn new() -> Stats {
        Stats {
            base: Instant::now(),
            connections: AtomicUsize::new(0),
            last_active_ms: AtomicU64::new(0),
            finished: AtomicBool::new(false),
        }
    }

    /// Conexões abertas agora.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }

    /// Há quanto tempo ninguém mexe na partida.
    pub fn idle(&self) -> Duration {
        let last = Duration::from_millis(self.last_active_ms.load(Ordering::Relaxed));
        self.base.elapsed().saturating_sub(last)
    }

    /// A partida acabou (`GAME_OVER`).
    pub fn finished(&self) -> bool {
        self.finished.load(Ordering::Relaxed)
    }

    pub(crate) fn touch(&self, connections: usize, finished: bool) {
        self.connections.store(connections, Ordering::Relaxed);
        self.finished.store(finished, Ordering::Relaxed);
        let now = u64::try_from(self.base.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_active_ms.store(now, Ordering::Relaxed);
    }
}

impl Default for Stats {
    fn default() -> Stats {
        Stats::new()
    }
}

/// O log de decisões de uma partida em disco (`replays/<id>.jsonl`) e o que é preciso para
/// refazê-la. Só existe com o log ligado; sem ele `Live::log` é `None`.
///
/// Na memória fica só o que cabe em poucos bytes: quantas decisões o arquivo tem (o `to` do rewind
/// mede nesse espaço). O conteúdo é lido do arquivo quando alguém pede (rewind, histórico).
pub struct GameLog {
    path: PathBuf,
    meta_path: PathBuf,
    meta: Meta,
    setup: Setup,
    options: GameOptions,
    heroes: Arc<Vec<HeroDef>>,
    decisions: usize,
    max_records: Option<usize>,
    /// Uma escrita falhou: nada mais é escrito (o arquivo continua um prefixo que se refaz) e o
    /// rewind é recusado, porque refazer do arquivo daria outra partida.
    failed: bool,
}

impl GameLog {
    pub fn new(
        store: &Store,
        meta: Meta,
        setup: Setup,
        heroes: Arc<Vec<HeroDef>>,
        decisions: usize,
        max_records: Option<usize>,
    ) -> GameLog {
        GameLog {
            path: store.log_path(&meta.game_id),
            meta_path: store.meta_path(&meta.game_id),
            options: meta.options(),
            meta,
            setup,
            heroes,
            decisions,
            max_records,
            failed: false,
        }
    }

    /// O teto de registros (`GOA2_MAX_LOG_RECORDS`) foi atingido.
    pub fn is_full(&self) -> bool {
        self.max_records.is_some_and(|max| self.decisions >= max)
    }

    /// Acrescenta um registro (com o `ts`, como o Python). Em erro de disco o log para de vez.
    fn append(&mut self, mut record: Map<String, Value>) -> Result<(), String> {
        if self.failed {
            return Err("the replay log stopped after a write error".into());
        }
        let decision = is_decision(&Value::Object(record.clone()));
        record.insert("ts".into(), json!(store::now_secs()));
        let line = serde_json::to_string(&Value::Object(record)).map_err(|e| e.to_string())?;
        if let Err(e) = store::append_line(&self.path, &line) {
            self.failed = true;
            let why = format!(
                "could not write the replay log {}: {e}",
                self.path.display()
            );
            log(&why);
            return Err(why);
        }
        self.decisions += usize::from(decision);
        Ok(())
    }

    /// As decisões do arquivo.
    fn read(&self) -> Result<Vec<Value>, String> {
        match std::fs::metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            _ => store::read_log(&self.path).map(|l| l.decisions),
        }
    }

    /// Grava no `meta.json` os pedidos de troca de posição pendentes, se mudaram desde a última
    /// gravação (F11): são estado de tela, fora do log, e têm de sobreviver a um reinício. Só custa
    /// escrita quando alguém pede, aceita ou cancela uma troca; sem troca, nada é montado nem
    /// gravado.
    fn save_swaps(&mut self, issued: u64, requests: &[SwapRequest]) {
        let same = match &self.meta.swaps {
            Some(saved) => saved.is(issued, requests),
            None => issued == 0 && requests.is_empty(),
        };
        if same {
            return;
        }
        self.meta.swaps = SwapMeta::of(issued, requests);
        if let Err(e) = self.meta.write(&self.meta_path) {
            log(&format!(
                "não consegui gravar {}: {e}",
                self.meta_path.display()
            ));
        }
    }

    /// Marca a primeira entrada de um jogador no `meta.json`.
    fn mark_joined(&mut self) {
        if self.meta.joined {
            return;
        }
        self.meta.joined = true;
        if let Err(e) = self.meta.write(&self.meta_path) {
            log(&format!(
                "não consegui gravar {}: {e}",
                self.meta_path.display()
            ));
        }
    }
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
    Uncommit,
    FinishPlanning,
    Submit {
        request_id: Option<String>,
        selection: Value,
    },
    Rollback,
    /// `STARTING_POSITION`: a mensagem inteira (`op`, `destination`, `target`...).
    StartingPosition(Map<String, Value>),
    /// `CHEATS_GOLD`: a mensagem inteira (`hero_id`, `amount`).
    CheatsGold(Map<String, Value>),
}

/// O que o autor recebe de uma jogada aceita.
enum Reply {
    /// `ACTION_RESULT` (`_action_result_message`).
    Action(SessionResult),
    /// `ACTION_RESULT` do `CHEATS_GOLD`: sem `awaiting_input`, e `input_request` e `winner` nulos.
    Gold(SessionResult),
    /// `STARTING_POSITION_UPDATED`: só o aviso; o que mudou chega na `STATE_UPDATE`.
    PositionUpdated,
}

/// O que ir para o log de decisões depois de uma jogada aceita.
enum Logged {
    /// O registro de sempre da jogada (`commit`, `pass`, `uncommit`...), com a rodada e o turno de
    /// antes.
    Standard,
    /// Nada (pedir e cancelar troca de posição, recusar uma troca).
    Nothing,
    /// Um registro com formato próprio (`starting_position`, `cheat_gold`).
    Custom(Map<String, Value>),
}

struct Applied {
    reply: Reply,
    logged: Logged,
}

impl Applied {
    fn action(result: SessionResult) -> Applied {
        Applied {
            reply: Reply::Action(result),
            logged: Logged::Standard,
        }
    }
}

/// O `client_action_id` no fim da mensagem, como o `ws.py` faz com a resposta ao autor.
fn echo_action_id(mut message: Value, action_id: Option<&str>) -> Value {
    if let (Some(id), Some(m)) = (action_id, message.as_object_mut()) {
        m.insert("client_action_id".into(), json!(id));
    }
    message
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
    /// O log em disco; `None` com o log desligado (sem rewind, sem histórico, sem volta).
    log: Option<GameLog>,
    stats: Arc<Stats>,
    /// A proposta de rewind aberta, se houver (uma por vez).
    proposal: Option<Proposal>,
    override_timeout: Duration,
}

/// `GOA2_OVERRIDE_TIMEOUT_SECONDS`: o prazo de uma proposta (padrão 120 s).
pub const OVERRIDE_TIMEOUT: Duration = Duration::from_secs(120);

pub fn log(message: &str) {
    eprintln!("goa2-server: {message}");
}

pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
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
        options: GameOptions,
    ) -> Live {
        let session = Session::new(&game, &st, options);
        Live::resumed(id, game, st, session, hero_names, max_spectators)
    }

    /// Uma partida com a sessão já pronta (refeita do log).
    pub fn resumed(
        id: String,
        game: Game,
        st: State,
        session: Session,
        hero_names: Map<String, Value>,
        max_spectators: Option<usize>,
    ) -> Live {
        Live {
            id,
            game,
            st,
            session,
            hero_names,
            conns: Vec::new(),
            max_spectators,
            log: None,
            stats: Arc::new(Stats::new()),
            proposal: None,
            override_timeout: OVERRIDE_TIMEOUT,
        }
    }

    /// Liga o log em disco (o cabeçalho já está escrito, ou foi lido).
    pub fn with_log(mut self, log: GameLog) -> Live {
        self.log = Some(log);
        self
    }

    pub fn with_override_timeout(mut self, timeout: Duration) -> Live {
        self.override_timeout = timeout;
        self
    }

    /// O que o registro enxerga desta partida.
    pub fn stats(&self) -> Arc<Stats> {
        Arc::clone(&self.stats)
    }

    /// Quando a tarefa precisa acordar sem comando nenhum: o fim da votação aberta (o relógio da
    /// F6 entra aqui, num prazo só: o menor dos dois).
    pub fn next_deadline(&self) -> Option<Instant> {
        self.proposal.as_ref().map(|p| p.deadline)
    }

    /// Acordou pelo prazo: a proposta que venceu expira (uma recusa por falta de votos).
    pub fn on_deadline(&mut self) {
        if self
            .proposal
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.deadline)
        {
            self.resolve_override("expired");
        }
        self.sync_stats();
    }

    /// Pode sair da memória: ninguém conectado, nenhuma votação aberta, e há log de onde voltar.
    fn can_evict(&self) -> bool {
        self.conns.is_empty() && self.proposal.is_none() && self.log.is_some()
    }

    fn sync_stats(&self) {
        self.stats
            .touch(self.conns.len(), self.st.phase == Phase::GameOver);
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
            Cmd::History { seat, reply } => {
                let _ = reply.send(self.history(seat));
            }
            Cmd::Position { seat, reply } => {
                let _ = reply.send(GamePosition {
                    round: self.st.round,
                    turn: self.st.turn,
                    decisions: self.log.as_ref().map(|l| l.decisions),
                    hero: match seat {
                        Seat::Hero(h) => Some(self.game.heroes[h as usize].id.clone()),
                        Seat::Spectator => None,
                    },
                });
            }
            // Só `run` tem a fila para fechar; quem chega aqui não sai da memória.
            Cmd::Evict(reply) => {
                let _ = reply.send(false);
            }
        }
        self.sync_stats();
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
        m.insert(
            "view".into(),
            view::build_live(&self.game, &self.st, viewer, self.session.swap_requests()),
        );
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

    /// `ACTION_RESULT` do `CHEATS_GOLD` (`_handle_cheats_gold`): as seis chaves do Python, sem
    /// `awaiting_input`.
    fn gold_result(
        &self,
        result: &SessionResult,
        viewer: Viewer,
        action_id: Option<&str>,
    ) -> Value {
        let events = visibility::events_for(&self.game, &self.st, &result.events, viewer);
        echo_action_id(
            json!({
                "type": "ACTION_RESULT",
                "result_type": result.result_type.name(),
                "current_phase": result.phase.name(),
                "events": events,
                "input_request": null,
                "winner": null,
            }),
            action_id,
        )
    }

    /// Depois de uma jogada aceita: `ACTION_RESULT` ao autor, a `STATE_UPDATE` dele, e a dos outros
    /// (jogadores, depois a arquibancada, que recebe uma mensagem só). Tudo do mesmo estado.
    fn fan_out(&mut self, author: usize, result: &SessionResult, action_id: Option<&str>) {
        let shared = self.shared();
        let viewer = Self::viewer(self.conns[author].seat);
        let reply = self.action_result(result, &shared, viewer, action_id);
        self.deliver(author, &shared, reply, &result.events, action_id);
    }

    /// O envio de uma jogada: `reply` ao autor, a `STATE_UPDATE` dele e a dos outros, com os
    /// `events` (vazios: a chave `events` some).
    fn deliver(
        &mut self,
        author: usize,
        shared: &Shared,
        reply: Value,
        events: &[Value],
        action_id: Option<&str>,
    ) {
        let author_conn = self.conns[author].id;
        let mut dead = Vec::new();

        let viewer = Self::viewer(self.conns[author].seat);
        if !self.push(author, &encode(&reply)) {
            dead.push(author_conn);
        }
        let update = self.state_update(shared, viewer, events, action_id);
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
                    encode(&self.state_update(shared, Self::viewer(seat), events, None))
                }
                Seat::Spectator => Arc::clone(spectators.get_or_insert_with(|| {
                    encode(&self.state_update(shared, Viewer::Spectator, events, None))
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
        if matches!(seat, Seat::Hero(_))
            && let Some(log) = &mut self.log
        {
            log.mark_joined();
        }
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
            "UNCOMMIT_CARD" => self.mutate(ci, Mutation::Uncommit, action_id),
            "FINISH_PLANNING" => self.mutate(ci, Mutation::FinishPlanning, action_id),
            "STARTING_POSITION" => self.mutate(ci, Mutation::StartingPosition(data), action_id),
            "CHEATS_GOLD" => self.mutate(ci, Mutation::CheatsGold(data), action_id),
            "SUBMIT_INPUT" => {
                // Um `request_id` que não é texto é recusado pela sessão, depois da conferência da vez.
                let request_id = match data.get("request_id") {
                    None => Some(String::new()),
                    Some(Value::String(s)) => Some(s.clone()),
                    Some(_) => None,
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
            "ROLLBACK" => self.mutate(ci, Mutation::Rollback, action_id),
            // A votação não muda o jogo por si só (não é uma jogada): só o resultado muda.
            "PROPOSE_OVERRIDE" | "VOTE_OVERRIDE" | "CANCEL_OVERRIDE" => {
                if let Err(text) = self.override_message(ci, &msg_type, &data) {
                    self.error(ci, &text);
                }
            }
            // Existe no Python; entra com o relógio (F6).
            "SET_READY" => {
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

    /// As jogadas de mesa (`COMMIT_CARD`, `PASS_TURN`, `UNCOMMIT_CARD`, `FINISH_PLANNING`,
    /// `SUBMIT_INPUT`, `ROLLBACK`, `STARTING_POSITION`, `CHEATS_GOLD`): a transação do comando.
    fn mutate(&mut self, ci: usize, mutation: Mutation, action_id: Option<String>) {
        let Seat::Hero(hero) = self.conns[ci].seat else {
            return;
        };
        // O teto de registros (desligado por padrão): a partida para de aceitar jogadas, e o que
        // já está no log continua se refazendo.
        if self.log.as_ref().is_some_and(GameLog::is_full) {
            return self.error(ci, "Game log is full; no more moves are accepted");
        }
        // A rodada e o turno de **antes** da jogada, como o Python grava.
        let (round, turn) = (self.st.round, self.st.turn);
        let before = (self.st.clone(), self.session.clone());
        let Live {
            game, st, session, ..
        } = self;
        let applied = catch_unwind(AssertUnwindSafe(|| {
            Ok(match &mutation {
                Mutation::Commit(card_id) => {
                    Applied::action(session.commit_card(game, st, hero, card_id)?)
                }
                Mutation::Pass => Applied::action(session.pass_turn(game, st, hero)?),
                Mutation::Uncommit => Applied::action(session.uncommit_card(game, st, hero)?),
                Mutation::FinishPlanning => {
                    Applied::action(session.finish_planning(game, st, hero)?)
                }
                Mutation::Submit {
                    request_id,
                    selection,
                } => Applied::action(session.submit_with(
                    game,
                    st,
                    hero,
                    request_id.as_deref(),
                    selection,
                )?),
                Mutation::Rollback => Applied::action(session.rollback(game, st, hero)?),
                Mutation::StartingPosition(data) => Applied {
                    reply: Reply::PositionUpdated,
                    // Só a mudança aceita vai para o log: pedir e cancelar não.
                    logged: match session.starting_position(game, st, hero, data)? {
                        Some(change) => Logged::Custom(change.to_record(game)),
                        None => Logged::Nothing,
                    },
                },
                Mutation::CheatsGold(data) => {
                    let cheat = session.cheats_gold(game, st, data)?;
                    let mut record = Map::new();
                    record.insert("type".into(), json!("cheat_gold"));
                    record.insert("r".into(), json!(round));
                    record.insert("t".into(), json!(turn));
                    record.insert("hero".into(), json!(game.heroes[cheat.target as usize].id));
                    record.insert("amount".into(), json!(cheat.amount));
                    Applied {
                        reply: Reply::Gold(cheat.result),
                        logged: Logged::Custom(record),
                    }
                }
            })
        }));
        match applied {
            Ok(Ok(Applied { reply, logged })) => {
                // Os pedidos de troca antes do log: se a queda vier entre os dois, o pedido que a
                // jogada apagou não volta como pendente (o contrário deixaria uma troca já feita
                // pedir de novo).
                self.save_swaps();
                match logged {
                    Logged::Standard => self.record(&mutation, hero, round, turn),
                    Logged::Custom(record) => self.append_record(record),
                    Logged::Nothing => {}
                }
                let id = action_id.as_deref();
                match reply {
                    Reply::Action(result) => self.fan_out(ci, &result, id),
                    Reply::Gold(result) => {
                        let shared = self.shared();
                        let viewer = Self::viewer(self.conns[ci].seat);
                        let message = self.gold_result(&result, viewer, id);
                        self.deliver(ci, &shared, message, &result.events, id);
                    }
                    Reply::PositionUpdated => {
                        let shared = self.shared();
                        let message =
                            echo_action_id(json!({"type": "STARTING_POSITION_UPDATED"}), id);
                        self.deliver(ci, &shared, message, &[], id);
                    }
                }
            }
            Ok(Err::<Applied, CommandError>(e)) => {
                // Só o estado volta: uma recusa não muda a sessão, a não ser o `ROLLBACK`, que
                // descarta a foto velha antes de recusar (`GameSession.rollback`), e isso fica.
                self.st = before.0;
                if e.is_returned() {
                    // O Python devolve este erro como resposta (não o levanta): como toda mutação,
                    // ele ainda manda a `STATE_UPDATE` a todos, sem eventos.
                    let id = action_id.as_deref();
                    let shared = self.shared();
                    let message = echo_action_id(error_message(&e.to_string()), id);
                    self.deliver(ci, &shared, message, &[], id);
                } else {
                    self.error(ci, &e.to_string());
                }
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

    /// Grava a jogada aceita no log (`record_commit`, `record_pass`, `record_uncommit`,
    /// `record_finish_planning`, `record_input`, `record_rollback`), antes do envio. Sem log, não
    /// faz nada. Erro de disco não derruba a partida (como no Python): o log para e o servidor
    /// avisa.
    fn record(&mut self, mutation: &Mutation, hero: u8, round: u16, turn: u8) {
        let mut record = Map::new();
        let (kind, extra) = match mutation {
            Mutation::Commit(card) => ("commit", Some(("card", json!(card)))),
            Mutation::Pass => ("pass", None),
            Mutation::Uncommit => ("uncommit", None),
            Mutation::FinishPlanning => ("finish_planning", None),
            Mutation::Submit { selection, .. } => ("input", Some(("sel", selection.clone()))),
            Mutation::Rollback => ("rollback", None),
            // Estas gravam um registro próprio (`Logged::Custom`).
            Mutation::StartingPosition(_) | Mutation::CheatsGold(_) => return,
        };
        record.insert("type".into(), json!(kind));
        record.insert("r".into(), json!(round));
        record.insert("t".into(), json!(turn));
        record.insert("hero".into(), json!(self.game.heroes[hero as usize].id));
        if let Some((key, value)) = extra {
            record.insert(key.into(), value);
        }
        self.append_record(record);
    }

    fn append_record(&mut self, record: Map<String, Value>) {
        let Some(gl) = &mut self.log else {
            return;
        };
        if let Err(why) = gl.append(record) {
            log(&format!("partida {}: {why}", self.id));
        }
    }

    // ---- Votação e rewind -----------------------------------------------------------------------

    /// Os jogadores com uma conexão aberta, em ordem. Espectador não conta.
    fn connected_heroes(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .conns
            .iter()
            .filter_map(|c| match c.seat {
                Seat::Hero(h) => Some(self.game.heroes[h as usize].id.clone()),
                Seat::Spectator => None,
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// `PROPOSE_OVERRIDE`, `VOTE_OVERRIDE` e `CANCEL_OVERRIDE` (`_handle_override_message`). O
    /// erro é o texto do `ERROR` ao autor.
    fn override_message(
        &mut self,
        ci: usize,
        msg_type: &str,
        data: &Map<String, Value>,
    ) -> Result<(), String> {
        let Seat::Hero(h) = self.conns[ci].seat else {
            return Ok(());
        };
        let hero = self.game.heroes[h as usize].id.clone();
        if msg_type == "PROPOSE_OVERRIDE" {
            return self.propose(&hero, data);
        }
        let matches = self.proposal.as_ref().is_some_and(|p| {
            data.get("proposal_id").and_then(Value::as_str) == Some(p.id.as_str())
        });
        if !matches {
            return Err("No matching open proposal".into());
        }
        let Some(proposal) = self.proposal.as_mut() else {
            return Err("No matching open proposal".into());
        };
        if msg_type == "VOTE_OVERRIDE" {
            let approve = overrides::py_truthy(data.get("approve"));
            proposal.vote(&hero, approve).map_err(str::to_string)?;
            match proposal.outcome() {
                None => {
                    let update = proposal.updated_msg();
                    self.relay(&update, None);
                }
                Some(outcome) => self.resolve_override(outcome),
            }
            return Ok(());
        }
        // CANCEL_OVERRIDE
        if hero != proposal.proposer {
            return Err("Only the proposer may cancel an override proposal".into());
        }
        self.resolve_override("cancelled");
        Ok(())
    }

    /// `PROPOSE_OVERRIDE` (`create_proposal` e a conferência do alvo). Só o rewind existe.
    fn propose(&mut self, hero: &str, data: &Map<String, Value>) -> Result<(), String> {
        if self.proposal.is_some() {
            return Err("Another override proposal is already open".into());
        }
        let family = data.get("family").and_then(Value::as_str);
        if !family.is_some_and(|f| FAMILIES.contains(&f)) {
            return Err(format!("family must be one of: {}", FAMILIES.join(", ")));
        }
        if family != Some("rewind") {
            // As outras famílias chegam com a F7 (overrides) e a F6 (pausa).
            return Err(format!(
                "Override family '{}' is not supported by this server yet",
                family.unwrap_or_default()
            ));
        }
        let Some(to) = overrides::rewind_target(data) else {
            return Err("rewind requires a non-negative integer 'to'".into());
        };
        let eligible = self.connected_heroes();
        if !eligible.iter().any(|h| h == hero) {
            return Err("Proposer must be a connected player".into());
        }
        // Com o log ligado o alvo tem de existir; sem ele a proposta segue e é recusada na hora de
        // aplicar, com `no_replay` (como no Python).
        if let Some(log) = &self.log
            && to > log.decisions
        {
            return Err(format!(
                "Rewind target {to} out of range 0..{}",
                log.decisions
            ));
        }
        let id: String = crate::ids::ping_id().chars().take(12).collect();
        let proposal = Proposal::new(
            id,
            hero.to_string(),
            to,
            eligible,
            store::now_secs(),
            self.override_timeout,
        );
        let proposed = proposal.proposed_msg();
        let decided = proposal.outcome();
        self.proposal = Some(proposal);
        self.relay(&proposed, None);
        // Com um só jogador conectado, o "sim" do proponente já é a maioria.
        if decided == Some("applied") {
            self.resolve_override("applied");
        }
        Ok(())
    }

    /// `_resolve_override`: fecha a proposta aberta. Aprovada, refaz do log e troca a partida; se
    /// não der (sem log, log danificado, regra que mudou), a recusa leva o motivo e a partida
    /// fica como estava.
    fn resolve_override(&mut self, outcome: &str) {
        let Some(proposal) = self.proposal.take() else {
            return;
        };
        let mut outcome = outcome;
        let mut reason = None;
        if outcome == "applied"
            && let Err((code, message)) = self.apply_rewind(&proposal)
        {
            outcome = "rejected";
            reason = Some(json!({"code": code, "message": message}));
        }
        // O resultado primeiro, depois o estado novo.
        self.relay(&proposal.resolved_msg(outcome, reason), None);
        if outcome == "applied" {
            self.broadcast_state();
        }
    }

    /// O rewind aprovado: refaz do arquivo até `to` **sem tocar na partida**, grava o `ov_rewind`
    /// (o log nunca é cortado) e só então troca `game`, `st` e `session`. Qualquer falha antes da
    /// troca deixa a partida e o log como estavam.
    fn apply_rewind(&mut self, proposal: &Proposal) -> Result<(), (&'static str, String)> {
        let Some(gl) = self.log.as_mut() else {
            return Err(("no_replay", "This game has no replay log to rewind".into()));
        };
        if gl.failed {
            return Err((
                "invalid_op",
                "The replay log of this game could not be written; it cannot be rewound".into(),
            ));
        }
        let decisions = gl.read().map_err(|m| ("invalid_op", m))?;
        let board = self.game.board.clone();
        let rebuilt = catch_unwind(AssertUnwindSafe(|| {
            replay::rewind(
                &gl.setup,
                &decisions,
                proposal.to,
                board,
                &gl.heroes,
                gl.options,
            )
        }));
        let rebuilt = match rebuilt {
            Ok(Ok(rebuilt)) => rebuilt,
            Ok(Err(e)) => return Err(("invalid_op", e.to_string())),
            Err(payload) => {
                log(&format!(
                    "partida {}: pânico ao refazer o log no rewind: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                return Err((
                    "invalid_op",
                    "Internal error while rebuilding the game; the game was not changed".into(),
                ));
            }
        };
        let mut record = Map::new();
        record.insert("type".into(), json!("ov_rewind"));
        record.insert("r".into(), json!(self.st.round));
        record.insert("t".into(), json!(self.st.turn));
        record.insert("hero".into(), json!(proposal.proposer));
        record.insert("voters".into(), json!(proposal.voters()));
        record.insert("to".into(), json!(proposal.to));
        gl.append(record).map_err(|m| ("invalid_op", m))?;
        // Só estes três são trocados. O relógio (F6) é um campo de `Live`, fora do `State`, e
        // **continua como está**: o defeito 2 do Python (`docs/defeitos-do-python.md`) nasce de o
        // relógio morar dentro da sessão refeita. A F6 põe aqui só a reconciliação (pausar na
        // proposta e retomar depois), nunca recriar o relógio.
        self.game = rebuilt.game;
        self.st = rebuilt.st;
        self.session = rebuilt.session;
        self.save_swaps();
        Ok(())
    }

    /// Guarda no disco os pedidos de troca da sessão (ver `GameLog::save_swaps`). Sem log, nada.
    fn save_swaps(&mut self) {
        let Live { session, log, .. } = self;
        if let Some(gl) = log {
            let (issued, requests) = session.swap_state();
            gl.save_swaps(issued, requests);
        }
    }

    /// A `STATE_UPDATE` de cada conexão, sem eventos (depois de um rewind). A arquibancada recebe
    /// uma mensagem só.
    fn broadcast_state(&mut self) {
        let shared = self.shared();
        let mut spectators: Option<Arc<str>> = None;
        let mut dead = Vec::new();
        for i in 0..self.conns.len() {
            let seat = self.conns[i].seat;
            let msg = match seat {
                Seat::Hero(_) => encode(&self.state_update(&shared, Self::viewer(seat), &[], None)),
                Seat::Spectator => Arc::clone(spectators.get_or_insert_with(|| {
                    encode(&self.state_update(&shared, Viewer::Spectator, &[], None))
                })),
            };
            if !self.push(i, &msg) {
                dead.push(self.conns[i].id);
            }
        }
        self.drop_conns(&dead);
    }

    /// `GET /games/{id}/overrides/history`: as decisões do log com o rótulo do ponto de vista de
    /// quem pergunta. Sem log (ou sem arquivo ainda), a lista vazia.
    fn history(&self, seat: Seat) -> Result<Value, String> {
        let viewer = match seat {
            Seat::Hero(h) => Some(h),
            Seat::Spectator => None,
        };
        let Some(log) = &self.log else {
            return Ok(json!({"total": 0, "decisions": []}));
        };
        let decisions = log.read()?;
        Ok(history::build(&self.game, &self.st, &decisions, viewer))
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
                    // A segunda carta (Emmitt): no planejamento, a confirmada que espera a
                    // segunda; depois, a revelada (`ws.py`, `_normalize_ping_target`).
                    "EXTRA" => {
                        if self.st.phase == Phase::Planning && hero.pending_second.is_some() {
                            self.st
                                .pending_inputs
                                .iter()
                                .any(|(x, c)| usize::from(*x) == h && c.is_some())
                        } else {
                            hero.extra.is_some()
                        }
                    }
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

/// Dorme até `deadline`; sem prazo, nunca acorda.
async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}

/// A tarefa da partida: um comando por vez, até todos os remetentes sumirem (ou até ela mesma sair
/// da memória, a pedido do registro). O que muda a partida já está numa transação
/// (`Live::mutate`); esta rede de segurança cobre o resto (montar uma mensagem, entrar uma
/// conexão): um pânico ali perde aquele comando e a partida segue.
pub async fn run(mut live: Live, mut commands: mpsc::Receiver<Cmd>) {
    loop {
        let cmd = tokio::select! {
            cmd = commands.recv() => cmd,
            () = sleep_until(live.next_deadline()) => {
                if let Err(payload) = catch_unwind(AssertUnwindSafe(|| live.on_deadline())) {
                    log(&format!(
                        "partida {}: pânico no prazo, ignorado: {}",
                        live.id,
                        panic_message(payload.as_ref())
                    ));
                }
                continue;
            }
        };
        let Some(cmd) = cmd else {
            return;
        };
        if let Cmd::Evict(reply) = cmd {
            // Sair da memória: só parada, sem conexão e sem fila de comandos. Aceitando, a fila
            // fecha (quem mandar depois recebe erro e pede a partida de novo ao registro); quem
            // entrou na fila entre a conferência e o fechamento é mandado tentar mais tarde.
            if live.can_evict() && commands.is_empty() {
                commands.close();
                while let Ok(late) = commands.try_recv() {
                    if let Cmd::Join { tx, .. } = late {
                        let _ = tx.try_send(Out::Close(1013, "Try again later"));
                    }
                }
                let _ = reply.send(true);
                return;
            }
            let _ = reply.send(false);
            continue;
        }
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| live.handle(cmd))) {
            log(&format!(
                "partida {}: pânico fora da transação, comando perdido: {}",
                live.id,
                panic_message(payload.as_ref())
            ));
        }
    }
}
