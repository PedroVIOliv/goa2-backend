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
//! partida não custa nada a mais.
//!
//! **O relógio** (F6, só em partida com `time_control`) mora aqui, ao lado do `State`, e não dentro
//! dele: o rewind troca `game`, `st` e `session` e deixa o resto como está, então não há como
//! perder o relógio (o defeito 2 do Python, `docs/defeitos-do-python.md`). A conta e o
//! coordenador são do motor (`goa2::engine::clock`); aqui só se decide **quando** chamá-los: antes
//! de aceitar cada jogada (cobra o tempo e aplica o que venceu), depois dela (reconcilia, grava o
//! relógio no `meta.json` e arma o prazo) e quando o prazo único do `select!` vence.

mod bot_side;
mod rest_side;

pub use bot_side::BotSide;
pub use rest_side::{RestFailure, RestOp, RestReply};

use crate::bots::Answer;
use crate::history;
use crate::logging::{self, Level};
use crate::overrides::{self, Draft, FAMILIES, Proposal};
use crate::store::{self, Meta, Store, SwapMeta};
use crate::textlog::TextLog;
use crate::timed::{NowMs, Pick, TimedGame, wall_ms};
use crate::verify::Hook;
use bytes::Bytes;
use goa2::data::HeroDef;
use goa2::domain::state::{Game, Phase, State};
use goa2::domain::view::Viewer;
use goa2::domain::view_bytes::{ViewCache, ViewParts, json_into};
use goa2::domain::visibility;
use goa2::engine::clock::timed::{
    Emitted, Timed, client_decision_timed_out, mark_human_action, stop_clock_for_accepted_decision,
};
use goa2::engine::clock::{Clock, ClockStatus, TimeControl};
use goa2::engine::overrides as ops;
use goa2::engine::replay::{self, Setup, is_decision};
use goa2::engine::session::{CommandError, GameOptions, Session, SessionResult, py_str};
use goa2::engine::starting_positions::SwapRequest;
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::VecDeque;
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
    /// Uma mensagem já em JSON. A mesma alocação vai a todos os espectadores (`Bytes::clone` só
    /// conta mais uma referência), e é a que o WebSocket escreve ou comprime: ninguém a copia.
    Text(Bytes),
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
    /// A resposta de um bot (F13), que decidiu fora da tarefa. Só existe em partida com bot.
    Bot(Answer),
    /// Ao subir a tarefa de uma partida com bot (criada ou voltada do disco): os bots marcam
    /// "pronto" e olham se devem jogar.
    Poke,
    /// Uma rota REST da partida (`GET /games/{id}`, `ready`, `cards`, `input`...): a mesma
    /// transação do WebSocket, com a resposta do REST do Python.
    Rest {
        seat: Seat,
        op: RestOp,
        reply: oneshot::Sender<RestReply>,
    },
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
    /// Linhas ainda não escritas, em ordem. Com o disco cheio ou sem permissão a partida segue e as
    /// linhas esperam aqui; a próxima gravação as escreve na frente (o Python regrava o estado
    /// inteiro na jogada seguinte, e o log tem de se recuperar do mesmo jeito). Limitado por
    /// `BACKLOG_MAX`: estourado, o log desiste de vez (`failed`).
    backlog: VecDeque<String>,
    /// O cabeçalho e o `meta.json` ainda não chegaram ao disco (a criação falhou): a partida nasce
    /// só na memória e o primeiro `flush` que der certo os escreve.
    header: Option<String>,
    /// O `meta.json` mudou e a gravação falhou: a próxima tentativa o escreve de novo.
    meta_dirty: bool,
    /// Uma escrita de linha falhou: o fim do arquivo pode ter uma linha pela metade, que a próxima
    /// gravação apara antes de escrever (`store::trim_partial_line`).
    torn: bool,
    /// O teto do backlog estourou: nada mais é escrito (o arquivo continua um prefixo que se
    /// refaz) e o rewind é recusado, porque refazer do arquivo daria outra partida.
    failed: bool,
}

/// Quantas linhas de log podem esperar o disco voltar (uma linha tem ~100 bytes: ~100 KB por partida).
const BACKLOG_MAX: usize = 1024;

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
            backlog: VecDeque::new(),
            header: None,
            meta_dirty: false,
            torn: false,
            failed: false,
        }
    }

    /// Um log cuja criação no disco falhou (disco cheio, pasta sem permissão): a partida existe só
    /// na memória e o `header` e o `meta.json` esperam a primeira gravação que der certo.
    pub fn unwritten(
        store: &Store,
        meta: Meta,
        setup: Setup,
        heroes: Arc<Vec<HeroDef>>,
        max_records: Option<usize>,
        header: String,
    ) -> GameLog {
        let mut log = GameLog::new(store, meta, setup, heroes, 0, max_records);
        log.header = Some(header);
        log.meta_dirty = true;
        log
    }

    /// Há algo que o disco ainda não tem: o log não se refaz do arquivo, a partida não sai da memória
    /// e o rewind é recusado. Conta o `meta.json` pendente: sem ele no disco, a partida que saísse da
    /// memória não voltaria (ou voltaria sem o relógio e as trocas).
    pub fn is_behind(&self) -> bool {
        self.failed || self.header.is_some() || !self.backlog.is_empty() || self.meta_dirty
    }

    /// Escreve o que está pendente, em ordem; para na primeira falha (o resto espera a próxima).
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(header) = &self.header {
            // O log primeiro: sem ele o `meta.json` aponta para nada.
            store::create_log(&self.path, header).inspect_err(|_| {
                let _ = std::fs::remove_file(&self.path);
            })?;
            self.header = None;
        }
        if self.torn {
            store::trim_partial_line(&self.path)?;
            self.torn = false;
        }
        while let Some(line) = self.backlog.front() {
            if let Err(e) = store::append_line(&self.path, line) {
                self.torn = true;
                return Err(e);
            }
            self.backlog.pop_front();
        }
        if self.meta_dirty {
            self.meta.write(&self.meta_path)?;
            self.meta_dirty = false;
        }
        Ok(())
    }

    /// `flush`, avisando só quando o estado do disco muda (falhou agora, ou voltou). `before` é o
    /// `is_behind` de antes da linha nova entrar na fila: medido aqui, daria sempre verdadeiro.
    fn try_flush(&mut self, before: bool) -> bool {
        match self.flush() {
            Ok(()) => {
                if before {
                    log(&format!(
                        "partida {}: o disco voltou a gravar, o log está em dia",
                        self.meta.game_id
                    ));
                }
                true
            }
            Err(e) => {
                if !before {
                    log(&format!(
                        "partida {}: não consegui gravar em {}: {e}; a partida segue e o log espera o disco",
                        self.meta.game_id,
                        self.path.display()
                    ));
                }
                false
            }
        }
    }

    /// O teto de registros (`GOA2_MAX_LOG_RECORDS`) foi atingido.
    pub fn is_full(&self) -> bool {
        self.max_records.is_some_and(|max| self.decisions >= max)
    }

    /// Acrescenta um registro (com o `ts`, como o Python). Com `queue`, a linha que o disco não
    /// aceitou espera o disco voltar (o lance já vale na memória, como o save do Python que falha e
    /// é refeito na jogada seguinte); sem `queue` (um override ou um rewind, que só valem se ficam
    /// gravados) a falha recusa o registro e nada fica na fila. O teto do backlog estourado desiste.
    fn append(&mut self, mut record: Map<String, Value>, queue: bool) -> Result<(), String> {
        if self.failed {
            return Err("the replay log stopped after a write error".into());
        }
        let decision = is_decision(&Value::Object(record.clone()));
        record.insert("ts".into(), json!(store::now_secs()));
        let line = serde_json::to_string(&Value::Object(record)).map_err(|e| e.to_string())?;
        if self.backlog.len() >= BACKLOG_MAX {
            self.failed = true;
            self.backlog.clear();
            self.header = None;
            let why = format!(
                "could not write the replay log {} (the disk stayed unavailable)",
                self.path.display()
            );
            log(&why);
            return Err(why);
        }
        let before = self.is_behind();
        self.backlog.push_back(line);
        // Fila vazia depois de uma falha: a linha foi gravada e só o `meta.json` falhou (fica
        // marcado e volta na próxima gravação).
        if self.try_flush(before) || queue || self.backlog.is_empty() {
            self.decisions += usize::from(decision);
            return Ok(());
        }
        // A linha recusada é a última da fila e não chegou ao disco (o `flush` para na primeira
        // falha). O `flush` já pode ter tirado linhas da frente, então um tamanho guardado antes
        // não serve.
        self.backlog.pop_back();
        Err(format!(
            "could not write the replay log {}",
            self.path.display()
        ))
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
        self.write_meta();
    }

    /// Grava o `meta.json`; se falha, a próxima gravação do log o tenta de novo.
    fn write_meta(&mut self) {
        if self.header.is_some() {
            return; // nasce junto com o cabeçalho, no primeiro `flush`
        }
        match self.meta.write(&self.meta_path) {
            Ok(()) => self.meta_dirty = false,
            Err(e) => {
                self.meta_dirty = true;
                error(&format!(
                    "não consegui gravar {}: {e}",
                    self.meta_path.display()
                ));
            }
        }
    }

    /// Grava o estado do relógio no `meta.json`, se mudou. É estado de partida com tempo, fora do
    /// log (que só leva as escolhas automáticas): sem isto um reinício não saberia quanto cada
    /// jogador já gastou.
    fn save_clock(&mut self, clock: Value) {
        if self.meta.clock.as_ref() == Some(&clock) {
            return;
        }
        self.meta.clock = Some(clock);
        self.write_meta();
    }

    /// Marca a primeira entrada de um jogador no `meta.json`.
    fn mark_joined(&mut self) {
        if self.meta.joined {
            return;
        }
        self.meta.joined = true;
        self.write_meta();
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
    /// `POST /games/{id}/advance` (só o REST): roda a pilha de novo, sem resposta nenhuma.
    Advance,
}

impl Mutation {
    /// O `type` da mensagem do cliente (a linha `TIMING` do log de texto leva).
    fn name(&self) -> &'static str {
        match self {
            Mutation::Commit(_) => "COMMIT_CARD",
            Mutation::Pass => "PASS_TURN",
            Mutation::Uncommit => "UNCOMMIT_CARD",
            Mutation::FinishPlanning => "FINISH_PLANNING",
            Mutation::Submit { .. } => "SUBMIT_INPUT",
            Mutation::Rollback => "ROLLBACK",
            Mutation::StartingPosition(_) => "STARTING_POSITION",
            Mutation::CheatsGold(_) => "CHEATS_GOLD",
            Mutation::Advance => "ADVANCE",
        }
    }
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

/// O que a transação de uma jogada deu, antes de ir a quem a pediu. Cada porta (WebSocket, REST)
/// manda isso do jeito do Python dela.
enum Outcome {
    /// O teto de registros do log foi atingido.
    LogFull,
    /// O relógio recusou a jogada (partida pausada, suspensa ou esperando os jogadores): o texto.
    Raised(String),
    /// A decisão chegou depois de o prazo vencer; `events` são os avisos do relógio.
    TimedOut { events: Vec<Value> },
    /// A jogada vale. `events` são os avisos do relógio, que vão na frente dos da jogada.
    Accepted { reply: Reply, events: Vec<Value> },
    /// O motor recusou; o estado e o relógio já voltaram.
    Refused {
        error: CommandError,
        events: Vec<Value>,
    },
    /// Pânico dentro da transação; o estado e o relógio já voltaram.
    Panicked,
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
    /// O que não muda depois de a partida nascer. Em `Arc` para a decisão de um bot (que roda em
    /// outra thread) a ler sem cópia; troca-se inteiro no rewind.
    pub game: Arc<Game>,
    pub st: State,
    pub session: Session,
    /// `{hero_id: nome do jogador}`, na ordem enviada; vazio se ninguém deu nome.
    pub hero_names: Map<String, Value>,
    conns: Vec<Conn>,
    max_spectators: Option<usize>,
    /// O log em disco; `None` com o log desligado (sem rewind, sem histórico, sem volta).
    log: Option<GameLog>,
    stats: Arc<Stats>,
    /// A proposta aberta (rewind ou pausa), se houver (uma por vez).
    proposal: Option<Proposal>,
    override_timeout: Duration,
    /// O relógio da partida com tempo; `None` numa partida sem tempo (que não paga nada por ele).
    timed: Option<TimedGame>,
    /// A hora, em ms desde 1970. Os testes a trocam por uma que anda quando eles mandam.
    now: NowMs,
    /// O log de texto (`logs/games/<id>.log`); `None` desligado.
    text: Option<TextLog>,
    /// O token de cada lugar, `(id do herói, token)`, para a mesa entregar o link de um jogador
    /// (`reveal_player`). Vazio quando ninguém os deu (os testes sem rede).
    player_tokens: Vec<(String, String)>,
    /// Os bots da partida (F13); `None` numa partida sem bot, que não paga nada por eles.
    bot: Option<Box<BotSide>>,
    /// Os pedaços da visão que valem de um envio para o outro (o tabuleiro e os heróis, F3). Nasce
    /// vazio; sem conexão nenhuma a partida o solta.
    view: ViewCache,
    /// O tamanho da última mensagem montada (a reserva da próxima, em `state_update`).
    last_message: Cell<usize>,
    /// O que fazer quando a partida acaba: refazer o log e conferir (`GOA2_VERIFY_REPLAYS`).
    /// `None` sem log, sem registro e com a conferência desligada.
    verify: Option<Hook>,
    /// A conferência já foi pedida (uma só por partida, ainda que mais de uma resposta traga o
    /// vencedor).
    verified: bool,
}

/// O que um comando pode mexer, para desfazer em erro ou pânico: o estado, a sessão e o relógio.
struct Snapshot {
    st: State,
    session: Session,
    clock: Option<Clock>,
}

/// `stop_clock_for_accepted_decision` quando a partida tem relógio.
fn stop_clock(
    clock: &mut Option<&mut Clock>,
    hero_id: &str,
    request_id: Option<&str>,
    completes_planning: bool,
    at: i64,
) {
    if let Some(c) = clock.as_deref_mut() {
        stop_clock_for_accepted_decision(c, hero_id, request_id, completes_planning, at);
    }
}

/// `mark_human_action` quando a partida tem relógio.
fn mark_action(clock: &mut Option<&mut Clock>) {
    if let Some(c) = clock.as_deref_mut() {
        mark_human_action(c);
    }
}

/// `GOA2_OVERRIDE_TIMEOUT_SECONDS`: o prazo de uma proposta (padrão 120 s).
pub const OVERRIDE_TIMEOUT: Duration = Duration::from_secs(120);

/// Uma linha de aviso (`WARNING`); `GOA2_LOG_LEVEL` diz se sai. As falhas usam `error`.
pub fn log(message: &str) {
    logging::emit(Level::Warning, message);
}

/// Uma linha informativa (`INFO`, o nível padrão).
pub fn info(message: &str) {
    logging::emit(Level::Info, message);
}

/// Uma falha (`ERROR`).
pub fn error(message: &str) {
    logging::emit(Level::Error, message);
}

pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "pânico sem mensagem".into())
}

fn encode(value: &Value) -> Bytes {
    // `Value` não falha ao virar texto (chaves são sempre texto).
    Bytes::from(serde_json::to_string(value).unwrap_or_default())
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
            game: Arc::new(game),
            st,
            session,
            hero_names,
            conns: Vec::new(),
            max_spectators,
            log: None,
            stats: Arc::new(Stats::new()),
            proposal: None,
            override_timeout: OVERRIDE_TIMEOUT,
            timed: None,
            now: Arc::new(wall_ms),
            text: None,
            player_tokens: Vec::new(),
            bot: None,
            view: ViewCache::new(),
            last_message: Cell::new(0),
            verify: None,
            verified: false,
        }
    }

    /// Liga a conferência do log no fim da partida (`GOA2_VERIFY_REPLAYS`).
    pub fn with_verify(mut self, hook: Option<Hook>) -> Live {
        self.verify = hook;
        self
    }

    /// `verify_replay_in_background`: a primeira vez que a partida aparece terminada, o log é
    /// refeito numa thread à parte. Uma partida que volta (rewind) e termina de novo é conferida
    /// de novo, como no Python, que confere a cada resposta com vencedor.
    fn check_replay(&mut self) {
        if self.st.phase != Phase::GameOver {
            self.verified = false;
            return;
        }
        if self.verified {
            return;
        }
        self.verified = true;
        if let (Some(hook), Some(log)) = (&self.verify, &self.log)
            && !log.is_behind()
        {
            hook(&self.id, log.path.clone());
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

    /// Liga o relógio (`time_control` da partida). `saved` é o relógio que veio do disco (a
    /// partida voltou de um reinício); sem ele nasce um novo, esperando os jogadores.
    pub fn with_clock(mut self, config: TimeControl, saved: Option<Clock>) -> Live {
        let clock = saved.unwrap_or_else(|| {
            Clock::new(
                &config,
                self.game.heroes.iter().map(|h| h.id.clone()),
                u32::from(self.st.round),
                u32::from(self.st.turn),
            )
        });
        self.timed = Some(TimedGame::new(config, clock));
        self
    }

    /// Troca a fonte de hora (os testes do relógio).
    pub fn with_time_source(mut self, now: NowMs) -> Live {
        self.now = now;
        self
    }

    /// Troca o sorteio das escolhas automáticas (os testes do relógio).
    pub fn with_chooser(mut self, pick: Pick) -> Live {
        if let Some(t) = &mut self.timed {
            t.pick = pick;
        }
        self
    }

    /// Os tokens dos lugares, `(id do herói, token)`: o que o `reveal_player` entrega.
    pub fn with_player_tokens(mut self, tokens: Vec<(String, String)>) -> Live {
        self.player_tokens = tokens;
        self
    }

    /// Liga o log de texto.
    pub fn with_text_log(mut self, text: TextLog) -> Live {
        self.text = Some(text);
        self
    }

    /// O relógio de uma partida que voltou do log (reinício ou volta à memória): o tempo em que
    /// ela esteve parada não é cobrado de ninguém, e o prazo é armado de novo.
    pub fn resume_clock(&mut self) {
        let at = (self.now)();
        if let Some(((), out)) = self.clock_op(|t, _| t.resume_after_restart(at)) {
            let _ = self.absorb(out);
        }
        self.persist_clock();
        self.arm_clock(at);
    }

    /// O relógio, para os testes olharem.
    pub fn clock(&self) -> Option<&Clock> {
        self.timed.as_ref().map(|t| &t.clock)
    }

    /// O instante (ms) em que o prazo único do relógio vence, se há um armado.
    pub fn clock_due_at(&self) -> Option<i64> {
        self.timed.as_ref().and_then(|t| t.due_at_ms)
    }

    /// O que o registro enxerga desta partida.
    pub fn stats(&self) -> Arc<Stats> {
        Arc::clone(&self.stats)
    }

    /// Quando a tarefa precisa acordar sem comando nenhum: o fim da votação aberta ou o fim do
    /// tempo do próximo jogador ativo. É **um prazo só** no `select!`: o menor dos dois.
    pub fn next_deadline(&self) -> Option<Instant> {
        let proposal = self.proposal.as_ref().map(|p| p.deadline);
        let clock = self.timed.as_ref().and_then(|t| t.deadline);
        let base = match (proposal, clock) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        // A pausa do bot entre duas jogadas (F13) divide o mesmo prazo único.
        match (base, self.bot_wake()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Acordou pelo prazo: a proposta que venceu expira (uma recusa por falta de votos) e o
    /// relógio aplica a decisão automática de quem ficou sem tempo.
    pub fn on_deadline(&mut self) {
        if self
            .proposal
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.deadline)
        {
            self.resolve_override("expired");
        }
        self.clock_deadline();
        self.flush_text();
        self.sync_stats();
        self.release_view();
        // A pausa do bot venceu, ou o relógio decidiu por alguém: quem deve jogar pode ter mudado.
        self.poke_bots();
    }

    /// Pode sair da memória: ninguém conectado, nenhuma votação aberta, o relógio não está
    /// andando (um prazo armado se perderia), nenhum bot está pensando (a resposta dele se
    /// perderia) e há log de onde voltar.
    fn can_evict(&self) -> bool {
        self.conns.is_empty()
            && self.proposal.is_none()
            && self.timed.as_ref().is_none_or(|t| t.deadline.is_none())
            && !self.bot_busy()
            && self.log.as_ref().is_some_and(|l| !l.is_behind())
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
        // Um comando de fora volta a dar a vez aos bots que pararam numa falha (F13).
        if let Some(bot) = &mut self.bot
            && !matches!(cmd, Cmd::Bot(_))
        {
            bot.resume();
        }
        match cmd {
            Cmd::Join { seat, conn, tx } => self.join(seat, conn, tx),
            Cmd::Leave { conn } => {
                if let Some(c) = self.conns.iter().find(|c| c.id == conn) {
                    let hero = self.seat_hero_id(c.seat);
                    if let Some(text) = &mut self.text {
                        text.ws_disconnect(hero.as_deref());
                    }
                }
                self.conns.retain(|c| c.id != conn);
            }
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
            Cmd::Bot(answer) => self.bot_answer(answer),
            Cmd::Poke => self.bot_lifecycle(),
            Cmd::Rest { seat, op, reply } => {
                let _ = reply.send(self.rest(seat, op));
            }
        }
        self.flush_text();
        self.sync_stats();
        self.release_view();
        // Partida com bot: quem deve jogar agora? Sem bot, `None` e nada mais.
        self.poke_bots();
    }

    /// Sem ninguém conectado nada será enviado: os pedaços da visão (~100 KB) não ficam na memória
    /// de uma partida parada.
    fn release_view(&mut self) {
        if self.conns.is_empty() {
            self.view.clear();
        }
    }

    /// O id do herói de um assento (`None` para a arquibancada).
    fn seat_hero_id(&self, seat: Seat) -> Option<String> {
        match seat {
            Seat::Hero(h) => Some(self.game.heroes[h as usize].id.clone()),
            Seat::Spectator => None,
        }
    }

    /// Escreve o que o log de texto juntou neste comando.
    fn flush_text(&mut self) {
        if let Some(text) = &mut self.text {
            text.flush();
        }
    }

    // ---- Envio ---------------------------------------------------------------------------------

    /// Manda à conexão `i`. `false` se a fila dela estava cheia ou fechada (ela sai da partida).
    fn push(&self, i: usize, msg: &Bytes) -> bool {
        self.conns[i].tx.try_send(Out::Text(msg.clone())).is_ok()
    }

    /// Tira da partida as conexões que não aceitaram a mensagem. A fila cheia é um cliente
    /// atrasado: soltar o `Sender` fecha o canal e a conexão fecha (1013); o frontend reconecta e
    /// recebe o estado inteiro.
    fn drop_conns(&mut self, dead: &[u64]) {
        if dead.is_empty() {
            return;
        }
        let seats: Vec<Seat> = self
            .conns
            .iter()
            .filter(|c| dead.contains(&c.id))
            .map(|c| c.seat)
            .collect();
        for c in self.conns.iter().filter(|c| dead.contains(&c.id)) {
            log(&format!(
                "partida {}: conexão {} fechada (fila cheia ou fechada)",
                self.id, c.id
            ));
        }
        self.conns.retain(|c| !dead.contains(&c.id));
        for seat in seats {
            let hero = self.seat_hero_id(seat);
            if let Some(text) = &mut self.text {
                text.ws_disconnect(hero.as_deref());
            }
        }
    }

    fn reply(&mut self, conn: usize, value: &Value) {
        self.send(conn, &encode(value));
    }

    /// Manda uma mensagem pronta a uma conexão; se a fila dela não a aceita, ela sai.
    fn send(&mut self, conn: usize, msg: &Bytes) {
        if !self.push(conn, msg) {
            let id = self.conns[conn].id;
            self.drop_conns(&[id]);
        }
    }

    fn error(&mut self, conn: usize, detail: &str) {
        self.reply(conn, &error_message(detail));
    }

    // ---- Mensagens montadas ----------------------------------------------------------------------

    /// O que é igual para todos os destinatários de um envio.
    ///
    /// Também põe em dia a visão em pedaços (F3): o tabuleiro e os heróis guardados, e o que é
    /// igual para todos montado uma vez (`ViewCache::parts`), para os destinatários de agora.
    fn shared(&mut self) -> Shared {
        let request = self.session.input_request(&self.game, &self.st);
        let awaiting = visibility::awaiting(&self.game, &self.st);
        let winner = self.session.winner(&self.st);
        // A foto pública do relógio, extrapolada até agora (uma vez por envio, igual para todos).
        let clock = self
            .timed
            .as_ref()
            .map_or(Value::Null, |t| t.clock.public_view((self.now)()));
        // O que vem depois da visão e é igual para todos: `awaiting_input`, `winner`, `hero_names`.
        let mut fixed = String::from(r#","awaiting_input":"#);
        json_into(&mut fixed, &awaiting);
        if let Some(winner) = winner {
            fixed.push_str(r#","winner":"#);
            json_into(&mut fixed, &winner);
        }
        if !self.hero_names.is_empty() {
            fixed.push_str(r#","hero_names":"#);
            json_into(&mut fixed, &self.hero_names);
        }
        // `time_control` e `clock` moram fora do `State`: a visão do motor leva `null` e o servidor
        // põe o que é dele no mesmo lugar (a ordem das chaves não muda).
        let time_control = self.timed.as_ref().map_or(&Value::Null, |t| &t.config_json);
        let viewers: Vec<Viewer> = self.conns.iter().map(|c| Self::viewer(c.seat)).collect();
        let parts = self
            .view
            .parts(&self.game, &self.st, &viewers, time_control, &clock);
        Shared {
            request,
            awaiting,
            parts,
            fixed,
        }
    }

    /// `_build_state_update`, mais os eventos e o eco do `client_action_id`: a mensagem inteira já
    /// em texto, os mesmos bytes de `serde_json::to_string` da árvore de `Value` que o Python
    /// monta (`tests/view_bytes.rs` confere a visão; `server/tests/send.rs`, a mensagem).
    fn state_update(
        &self,
        shared: &Shared,
        viewer: Viewer,
        events: &[Value],
        action_id: Option<&str>,
    ) -> Bytes {
        // A alocação em que a mensagem é escrita é a que vai à fila e ao WebSocket (F9): nada de
        // copiá-la para outra, então a reserva tem de ser justa (a que sobra fica presa na fila). A
        // estimativa do molde erra para os dois lados (de 10% a menos a 40% a mais); mensagens
        // seguidas da mesma partida têm quase o mesmo tamanho, então vale a última, com 1/8 de folga.
        let reserve = match self.last_message.get() {
            0 => shared.parts.size_hint(),
            last => last + last / 8,
        };
        let mut out = String::with_capacity(reserve + 512 * events.len());
        out.push_str(r#"{"type":"STATE_UPDATE","view":"#);
        shared.parts.write(
            &self.game,
            &self.st,
            viewer,
            self.session.swap_requests(),
            &mut out,
        );
        if let Some(request) = &shared.request
            && let Some(mine) = visibility::request_for(&self.game, &self.st, request, viewer)
        {
            out.push_str(r#","input_request":"#);
            json_into(&mut out, &mine);
        }
        out.push_str(&shared.fixed);
        // `if events:` é sobre a lista inteira, antes do filtro.
        if !events.is_empty() {
            let mine = visibility::events_for(&self.game, &self.st, events, viewer);
            out.push_str(r#","events":"#);
            json_into(&mut out, &mine);
        }
        if let Some(id) = action_id {
            out.push_str(r#","client_action_id":"#);
            json_into(&mut out, id);
        }
        out.push('}');
        self.last_message.set(out.len());
        Bytes::from(out)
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
        if !self.push(author, &update) {
            dead.push(author_conn);
        }

        let mut spectators: Option<Bytes> = None;
        for i in 0..self.conns.len() {
            if i == author {
                continue;
            }
            let seat = self.conns[i].seat;
            let msg = match seat {
                Seat::Hero(_) => self.state_update(shared, Self::viewer(seat), events, None),
                Seat::Spectator => Bytes::clone(spectators.get_or_insert_with(|| {
                    self.state_update(shared, Viewer::Spectator, events, None)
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
        let superseded = previous.is_some();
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
        // O aviso de conexão vem antes do envio: se a conexão já morreu, a desconexão que
        // `reply` registra fica depois dele, como no Python.
        let hero = self.seat_hero_id(seat);
        if let Some(text) = &mut self.text {
            text.ws_connect(hero.as_deref());
            // A conexão velha acaba logo depois (o `finally` do tratador dela, no Python).
            if superseded {
                text.ws_disconnect(hero.as_deref());
            }
        }
        let shared = self.shared();
        let update = self.state_update(&shared, Self::viewer(seat), &[], None);
        self.send(at, &update);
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
                self.send(ci, &update);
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
                    let hero = self.seat_hero_id(seat).unwrap_or_default();
                    self.raised(ci, &hero, &text);
                }
            }
            "SET_READY" => self.set_ready(ci, &data, action_id),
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
    /// `SUBMIT_INPUT`, `ROLLBACK`, `STARTING_POSITION`, `CHEATS_GOLD`) pelo WebSocket: a transação
    /// (`transact`) e o envio do que ela deu à conexão `ci` e às outras.
    fn mutate(&mut self, ci: usize, mutation: Mutation, action_id: Option<String>) {
        let Seat::Hero(hero) = self.conns[ci].seat else {
            return;
        };
        let started = Instant::now();
        let hero_id = self.game.heroes[hero as usize].id.clone();
        let id = action_id.as_deref();
        match self.transact(hero, &mutation) {
            Outcome::LogFull => self.error(ci, "Game log is full; no more moves are accepted"),
            Outcome::Raised(why) => self.raised(ci, &hero_id, &why),
            Outcome::TimedOut { events } => {
                // Perdeu a corrida (resposta, não erro levantado).
                let shared = self.shared();
                let message = echo_action_id(error_message("Decision already timed out"), id);
                self.deliver(ci, &shared, message, &events, id);
                self.text_timing(&mutation, started, id);
            }
            Outcome::Accepted {
                reply,
                events: timer_events,
            } => {
                match reply {
                    Reply::Action(mut result) => {
                        // `merge_timer_events`: os avisos do relógio na frente dos da jogada.
                        result.events.splice(0..0, timer_events);
                        self.fan_out(ci, &result, id);
                    }
                    Reply::Gold(mut result) => {
                        result.events.splice(0..0, timer_events);
                        let shared = self.shared();
                        let viewer = Self::viewer(self.conns[ci].seat);
                        let message = self.gold_result(&result, viewer, id);
                        self.deliver(ci, &shared, message, &result.events, id);
                    }
                    Reply::PositionUpdated => {
                        let shared = self.shared();
                        let message =
                            echo_action_id(json!({"type": "STARTING_POSITION_UPDATED"}), id);
                        self.deliver(ci, &shared, message, &timer_events, id);
                    }
                }
                self.text_timing(&mutation, started, id);
            }
            Outcome::Refused {
                error: e,
                events: timer_events,
            } => {
                if e.is_returned() {
                    // O Python devolve este erro como resposta (não o levanta): como toda mutação,
                    // ele ainda manda a `STATE_UPDATE` a todos, com os avisos do relógio, se houver.
                    let shared = self.shared();
                    let message = echo_action_id(error_message(&e.to_string()), id);
                    self.deliver(ci, &shared, message, &timer_events, id);
                    self.text_timing(&mutation, started, id);
                } else {
                    self.raised(ci, &hero_id, &e.to_string());
                    // Os avisos do relógio já valeram: todos os veem, inclusive quem errou.
                    if !timer_events.is_empty() {
                        self.broadcast_events(&timer_events);
                    }
                }
            }
            Outcome::Panicked => self.error(
                ci,
                "Internal error while processing the command; the game state was not changed",
            ),
        }
    }

    /// A transação de uma jogada de mesa, **sem enviar nada**: o WebSocket (`mutate`) e o REST
    /// (`rest_mutate`) mandam cada um o que `Outcome` diz, do jeito do Python de cada porta.
    ///
    /// Numa partida com tempo, na ordem do `ws.py`: o relógio cobra o tempo e aplica o que já
    /// venceu (os `TIMER_EXPIRED` vão na frente dos eventos da jogada); se a decisão perdeu a
    /// corrida contra o prazo, ela é recusada; senão o relógio para de cobrar enquanto o servidor
    /// trabalha, a jogada roda, e o relógio é reconciliado e gravado antes do envio. Cada jogada é
    /// uma transação: em recusa ou pânico o estado e o relógio voltam.
    fn transact(&mut self, hero: u8, mutation: &Mutation) -> Outcome {
        // O teto de registros (desligado por padrão): a partida para de aceitar jogadas, e o que
        // já está no log continua se refazendo.
        if self.log.as_ref().is_some_and(GameLog::is_full) {
            return Outcome::LogFull;
        }
        let hero_id = self.game.heroes[hero as usize].id.clone();
        let at = (self.now)();

        // O relógio cobra o tempo e aplica as decisões vencidas antes da jogada.
        let mut before = self.snapshot();
        let timer_events = match self.prepare_clock(at) {
            Ok(events) => events,
            Err(why) => {
                self.restore(before);
                return Outcome::Raised(why);
            }
        };
        if !timer_events.is_empty() {
            // As decisões automáticas já valem: o que a jogada desfizer não as desfaz.
            before = self.snapshot();
        }

        // A decisão chegou depois de o prazo vencer: perdeu a corrida.
        let request_id = match mutation {
            Mutation::Submit { request_id, .. } => Some(request_id.clone().unwrap_or_default()),
            _ => None,
        };
        let races = matches!(
            mutation,
            Mutation::Commit(_)
                | Mutation::Pass
                | Mutation::Uncommit
                | Mutation::FinishPlanning
                | Mutation::Submit { .. }
        );
        if races && client_decision_timed_out(&timer_events, &hero_id, request_id.as_deref()) {
            return Outcome::TimedOut {
                events: timer_events,
            };
        }

        // A rodada e o turno de **antes** da jogada, como o Python grava.
        let (round, turn) = (self.st.round, self.st.turn);
        // A carta que um `UNCOMMIT_CARD` devolve, para o log de texto.
        let taken_back = matches!(mutation, Mutation::Uncommit)
            .then(|| {
                self.st
                    .pending_inputs
                    .iter()
                    .find(|(h, _)| *h == hero)
                    .and_then(|(_, card)| *card)
                    .map(|card| self.game.cards[card as usize].id.clone())
            })
            .flatten();
        let Live {
            game,
            st,
            session,
            timed,
            ..
        } = self;
        let hero_name = hero_id.as_str();
        let mut clock = timed.as_mut().map(|t| &mut t.clock);
        let applied = catch_unwind(AssertUnwindSafe(|| {
            Ok(match mutation {
                Mutation::Commit(card_id) => {
                    stop_clock(&mut clock, hero_name, None, true, at);
                    let result = session.commit_card(game, st, hero, card_id)?;
                    mark_action(&mut clock);
                    Applied::action(result)
                }
                Mutation::Pass => {
                    stop_clock(&mut clock, hero_name, None, true, at);
                    let result = session.pass_turn(game, st, hero)?;
                    mark_action(&mut clock);
                    Applied::action(result)
                }
                Mutation::Uncommit => {
                    // Depois de uma decisão automática por tempo o planejamento não se desfaz
                    // (a fase vem antes: `InvalidPhaseError` é o primeiro erro do Python).
                    if st.phase == Phase::Planning
                        && clock
                            .as_deref()
                            .and_then(|c| c.player(hero_name))
                            .is_some_and(|p| p.planning_locked_by_timeout)
                    {
                        return Err(CommandError::BadMessage(
                            "Planning is locked after an automatic timeout decision",
                        ));
                    }
                    stop_clock(&mut clock, hero_name, None, true, at);
                    let result = session.uncommit_card(game, st, hero)?;
                    mark_action(&mut clock);
                    Applied::action(result)
                }
                Mutation::FinishPlanning => {
                    stop_clock(&mut clock, hero_name, None, true, at);
                    let result = session.finish_planning(game, st, hero)?;
                    mark_action(&mut clock);
                    Applied::action(result)
                }
                Mutation::Submit {
                    request_id,
                    selection,
                } => {
                    stop_clock(&mut clock, hero_name, request_id.as_deref(), false, at);
                    let result =
                        session.submit_with(game, st, hero, request_id.as_deref(), selection)?;
                    mark_action(&mut clock);
                    Applied::action(result)
                }
                Mutation::Rollback => {
                    let open = session.request_id();
                    stop_clock(&mut clock, hero_name, open.as_deref(), false, at);
                    let result = session.rollback(game, st, hero)?;
                    mark_action(&mut clock);
                    Applied::action(result)
                }
                Mutation::Advance => {
                    // O Python não grava no log, nem para o relógio: só roda a pilha.
                    let result = session.advance_none(game, st)?;
                    mark_action(&mut clock);
                    Applied {
                        reply: Reply::Action(result),
                        logged: Logged::Nothing,
                    }
                }
                Mutation::StartingPosition(data) => {
                    // Só a mudança aceita vai para o log: pedir e cancelar não.
                    let logged = match session.starting_position(game, st, hero, data)? {
                        Some(change) => Logged::Custom(change.to_record(game)),
                        None => Logged::Nothing,
                    };
                    mark_action(&mut clock);
                    Applied {
                        reply: Reply::PositionUpdated,
                        logged,
                    }
                }
                Mutation::CheatsGold(data) => {
                    stop_clock(&mut clock, hero_name, None, true, at);
                    let cheat = session.cheats_gold(game, st, data)?;
                    mark_action(&mut clock);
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
                    Logged::Standard => self.record(mutation, hero, round, turn),
                    Logged::Custom(record) => self.append_record(record),
                    Logged::Nothing => {}
                }
                self.text_accepted(mutation, &hero_id, taken_back.as_deref(), &reply);
                // O relógio depois da jogada, antes do envio: a visão leva o relógio de agora.
                self.finalize_clock();
                Outcome::Accepted {
                    reply,
                    events: timer_events,
                }
            }
            Ok(Err::<Applied, CommandError>(e)) => {
                // Só o estado volta: uma recusa não muda a sessão, a não ser o `ROLLBACK`, que
                // descarta a foto velha antes de recusar (`GameSession.rollback`), e isso fica. O
                // relógio volta com o estado: o `stop_clock` da jogada recusada não vale.
                self.st = before.st;
                self.restore_clock(before.clock);
                self.finalize_clock();
                // O Python registra a resposta antes de o motor a recusar (a vez e o
                // `request_id` do tipo errado saem antes; o resto, não).
                if let Mutation::Submit { selection, .. } = mutation
                    && matches!(
                        e,
                        CommandError::AdvanceInPlanning
                            | CommandError::NoPendingStep
                            | CommandError::NoIssuedRequest
                            | CommandError::RequestIdMismatch { .. }
                            | CommandError::InvalidSelection
                    )
                    && let Some(text) = &mut self.text
                {
                    text.input_response(&hero_id, selection);
                }
                Outcome::Refused {
                    error: e,
                    events: timer_events,
                }
            }
            Err(payload) => {
                self.restore(before);
                self.finalize_clock();
                error(&format!(
                    "partida {}: pânico num comando, estado restaurado: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                Outcome::Panicked
            }
        }
    }

    // ---- Relógio -------------------------------------------------------------------------------

    /// Uma foto do que um comando pode mexer.
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            st: self.st.clone(),
            session: self.session.clone(),
            clock: self.timed.as_ref().map(|t| t.clock.clone()),
        }
    }

    /// Desfaz tudo o que um comando mexeu (pânico, ou o relógio que recusou a jogada).
    fn restore(&mut self, snapshot: Snapshot) {
        self.st = snapshot.st;
        self.session = snapshot.session;
        self.restore_clock(snapshot.clock);
    }

    fn restore_clock(&mut self, clock: Option<Clock>) {
        if let (Some(t), Some(clock)) = (&mut self.timed, clock) {
            t.clock = clock;
        }
    }

    /// Roda uma operação do coordenador do relógio sobre a partida. `None` sem relógio.
    fn clock_op<R>(
        &mut self,
        f: impl FnOnce(&mut Timed<'_>, &mut dyn FnMut(usize) -> usize) -> R,
    ) -> Option<(R, Emitted)> {
        let override_pending = self.proposal.is_some();
        let Live {
            game,
            st,
            session,
            timed,
            ..
        } = self;
        let TimedGame {
            config,
            clock,
            pick,
            ..
        } = timed.as_mut()?;
        let mut out = Emitted::default();
        let result = {
            let mut t = Timed {
                game,
                st,
                session,
                clock,
                config,
                override_pending,
                out: &mut out,
            };
            f(&mut t, &mut **pick)
        };
        Some((result, out))
    }

    /// Grava o que a operação do relógio produziu: as linhas do log de decisões (`timer_timeout`,
    /// `clock`, `clock_turn`) e os lances automáticos no log de texto. Devolve os eventos
    /// (`TIMER_EXPIRED` e os dos lances), que vão na frente dos da jogada.
    fn absorb(&mut self, out: Emitted) -> Vec<Value> {
        // Cada `clock` do log de decisões é também uma linha `CLOCK:` do log de texto.
        let clock_events: Vec<String> = out
            .records
            .iter()
            .filter(|r| r["type"] == "clock")
            .filter_map(|r| r["event"].as_str().map(str::to_string))
            .collect();
        for record in out.records {
            if let Value::Object(record) = record {
                self.append_record(record);
            }
        }
        if let Some(text) = &mut self.text {
            for (result, round, turn) in &out.results {
                text.session_result(result, *round, *turn);
            }
            for event in &clock_events {
                text.clock(event);
            }
        }
        out.events
    }

    /// `prepare_timed_mutation`: cobra o tempo e aplica as decisões vencidas. O erro é o texto do
    /// `ERROR` (partida pausada, suspensa ou esperando os jogadores). Quem chama restaura a foto.
    fn prepare_clock(&mut self, at: i64) -> Result<Vec<Value>, String> {
        if self.timed.is_none() {
            return Ok(Vec::new());
        }
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.clock_op(|t, pick| t.prepare_timed_mutation(at, pick))
        }));
        match ran {
            Ok(Some((Ok(()), out))) => {
                let events = self.absorb(out);
                if !events.is_empty() {
                    // Um erro de validação da jogada, depois, não pode deixar a decisão automática
                    // sem gravar nem sem prazo novo.
                    self.persist_clock();
                    self.arm_clock(at);
                }
                Ok(events)
            }
            Ok(Some((Err(e), _))) => Err(e.to_string()),
            Ok(None) => Ok(Vec::new()),
            Err(payload) => {
                error(&format!(
                    "partida {}: pânico ao cobrar o tempo, estado restaurado: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                Err(
                    "Internal error while processing the command; the game state was not changed"
                        .into(),
                )
            }
        }
    }

    /// `finalize_timed_mutation`: reconcilia o relógio com o que a partida está pedindo agora,
    /// grava o relógio e arma o prazo seguinte.
    fn finalize_clock(&mut self) {
        self.check_replay();
        if self.timed.is_none() {
            return;
        }
        let at = (self.now)();
        let ran = catch_unwind(AssertUnwindSafe(|| self.clock_op(|t, _| t.reconcile(at))));
        match ran {
            Ok(Some(((), out))) => {
                let _ = self.absorb(out);
            }
            Ok(None) => {}
            Err(payload) => error(&format!(
                "partida {}: pânico ao reconciliar o relógio: {}",
                self.id,
                panic_message(payload.as_ref())
            )),
        }
        self.persist_clock();
        self.arm_clock(at);
    }

    /// Guarda o relógio no `meta.json` (só numa partida com tempo e com log).
    fn persist_clock(&mut self) {
        if let (Some(t), Some(gl)) = (&self.timed, &mut self.log) {
            gl.save_clock(t.clock.to_json());
        }
    }

    /// O prazo do próximo jogador ativo sem tempo. Com o teto de registros atingido não há como
    /// gravar a decisão automática, então não se arma.
    fn arm_clock(&mut self, at: i64) {
        let full = self.log.as_ref().is_some_and(GameLog::is_full);
        if let Some(t) = &mut self.timed {
            t.arm(at);
            if full {
                t.deadline = None;
                t.due_at_ms = None;
            }
        }
    }

    /// O prazo único do relógio venceu (`_deadline_worker`): aplica a decisão automática de quem
    /// ficou sem tempo, não cobra o tempo da própria máquina, grava e avisa todos.
    fn clock_deadline(&mut self) {
        let now = (self.now)();
        let Some(due) = self
            .timed
            .as_ref()
            .filter(|t| t.is_due(now))
            .and_then(|t| t.due_at_ms)
        else {
            return;
        };
        let at = now.max(due);
        let before = self.snapshot();
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.clock_op(|t, pick| t.apply_due_timeouts(at, pick))
        }));
        match ran {
            Ok(Some((Ok(()), out))) => {
                let events = self.absorb(out);
                // O trabalho do servidor aqui não é de ninguém: o relógio recomeça de agora.
                let after = (self.now)();
                if let Some(t) = &mut self.timed {
                    t.clock.last_settled_at_ms = Some(after);
                }
                self.persist_clock();
                self.broadcast_events(&events);
                self.arm_clock(after);
            }
            failed => {
                let why = match failed {
                    Ok(Some((Err(e), _))) => e.to_string(),
                    Err(payload) => panic_message(payload.as_ref()),
                    _ => String::new(),
                };
                error(&format!(
                    "partida {}: o prazo do relógio falhou, estado restaurado: {why}",
                    self.id
                ));
                self.restore(before);
                // Sem prazo até o próximo comando: tentar de novo já falharia do mesmo jeito.
                if let Some(t) = &mut self.timed {
                    t.deadline = None;
                    t.due_at_ms = None;
                }
            }
        }
    }

    /// `SET_READY` (`_handle_set_ready`): a conferência de prontos antes de a partida com tempo
    /// começar (ou voltar de uma pausa ou suspensão). A resposta é `READY_UPDATED`.
    fn set_ready(&mut self, ci: usize, data: &Map<String, Value>, action_id: Option<String>) {
        let Seat::Hero(hero) = self.conns[ci].seat else {
            return;
        };
        let started = Instant::now();
        let hero_id = self.game.heroes[hero as usize].id.clone();
        // Todo erro levantado pelo tratador passa pelo `finalize_timed_mutation` antes de ir ao autor.
        let Some(Value::Bool(ready)) = data.get("ready") else {
            self.finalize_clock();
            return self.raised(ci, &hero_id, "ready must be a boolean");
        };
        let ready = *ready;
        if self.timed.is_none() {
            return self.raised(ci, &hero_id, "This match does not use time controls");
        }
        let at = (self.now)();
        let before = self.snapshot();
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.clock_op(|t, _| t.set_player_ready(&hero_id, ready, at))
        }));
        match ran {
            Ok(Some((Ok(_), out))) => {
                let mut events = self.absorb(out);
                // Os bots da mesa marcam "pronto" junto (F13): sem isso a partida com humano e
                // bot esperaria para sempre quem não tem como clicar.
                if ready && let Some(more) = self.auto_ready_bots(at) {
                    events.extend(more);
                }
                self.finalize_clock();
                let id = action_id.as_deref();
                let shared = self.shared();
                let message = echo_action_id(
                    json!({"type": "READY_UPDATED", "hero_id": hero_id, "ready": ready}),
                    id,
                );
                self.deliver(ci, &shared, message, &events, id);
                if let Some(text) = &mut self.text {
                    let clients = self.conns.len();
                    text.timing(
                        "SET_READY",
                        started.elapsed().as_secs_f64() * 1000.0,
                        clients,
                        id,
                    );
                }
            }
            Ok(Some((Err(e), _))) => {
                self.restore(before);
                self.finalize_clock();
                self.raised(ci, &hero_id, &e.to_string());
            }
            Ok(None) => {}
            Err(payload) => {
                self.restore(before);
                error(&format!(
                    "partida {}: pânico em SET_READY, estado restaurado: {}",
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

    // ---- Log de texto --------------------------------------------------------------------------

    /// Um erro **levantado** pelo tratador (`log_error` e o `ERROR` só ao autor).
    fn raised(&mut self, ci: usize, hero_id: &str, detail: &str) {
        if let Some(text) = &mut self.text {
            text.error(detail, Some(hero_id));
        }
        self.error(ci, detail);
    }

    /// O que o tratador escreve no log de texto de uma jogada aceita, na ordem do Python.
    fn text_accepted(
        &mut self,
        mutation: &Mutation,
        hero_id: &str,
        taken_back: Option<&str>,
        reply: &Reply,
    ) {
        let Some(text) = &mut self.text else {
            return;
        };
        match mutation {
            Mutation::Submit { selection, .. } => text.input_response(hero_id, selection),
            Mutation::Commit(card) => text.card_commit(hero_id, card),
            Mutation::Uncommit => {
                if let Some(card) = taken_back {
                    text.card_uncommit(hero_id, card);
                }
            }
            Mutation::Pass => text.pass_turn(hero_id),
            _ => {}
        }
        match reply {
            Reply::Action(result) => text.session_result(result, self.st.round, self.st.turn),
            Reply::Gold(result) => text.events(&result.events),
            Reply::PositionUpdated => {}
        }
    }

    /// `log_timing`: uma linha por jogada que chegou ao envio.
    fn text_timing(&mut self, mutation: &Mutation, started: Instant, action_id: Option<&str>) {
        let clients = self.conns.len();
        if let Some(text) = &mut self.text {
            text.timing(
                mutation.name(),
                started.elapsed().as_secs_f64() * 1000.0,
                clients,
                action_id,
            );
        }
    }

    /// Grava a jogada aceita no log (`record_commit`, `record_pass`, `record_uncommit`,
    /// `record_finish_planning`, `record_input`, `record_rollback`), antes do envio. Sem log, não
    /// faz nada. Erro de disco não derruba a partida (como no Python): o log para e o servidor
    /// avisa.
    fn record(&mut self, mutation: &Mutation, hero: u8, round: u16, turn: u8) {
        self.record_as(mutation, hero, round, turn, false);
    }

    /// `record`; `automatic` marca a resposta de pedido que um bot deu (`"automatic": true`).
    fn record_as(&mut self, mutation: &Mutation, hero: u8, round: u16, turn: u8, automatic: bool) {
        let mut record = Map::new();
        let (kind, extra) = match mutation {
            Mutation::Commit(card) => ("commit", Some(("card", json!(card)))),
            Mutation::Pass => ("pass", None),
            Mutation::Uncommit => ("uncommit", None),
            Mutation::FinishPlanning => ("finish_planning", None),
            Mutation::Submit { selection, .. } => ("input", Some(("sel", selection.clone()))),
            Mutation::Rollback => ("rollback", None),
            // Estas gravam um registro próprio (`Logged::Custom`), ou nenhum (`advance`).
            Mutation::StartingPosition(_) | Mutation::CheatsGold(_) | Mutation::Advance => return,
        };
        record.insert("type".into(), json!(kind));
        record.insert("r".into(), json!(round));
        record.insert("t".into(), json!(turn));
        record.insert("hero".into(), json!(self.game.heroes[hero as usize].id));
        if let Some((key, value)) = extra {
            record.insert(key.into(), value);
        }
        if automatic {
            record.insert("automatic".into(), json!(true));
        }
        self.append_record(record);
    }

    fn append_record(&mut self, record: Map<String, Value>) {
        let Some(gl) = &mut self.log else {
            return;
        };
        if let Err(why) = gl.append(record, true) {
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

    /// `PROPOSE_OVERRIDE` (`create_proposal` e a conferência do alvo). Existem o rewind e a pausa.
    fn propose(&mut self, hero: &str, data: &Map<String, Value>) -> Result<(), String> {
        let family = data.get("family").and_then(Value::as_str);
        // O relógio vem antes de tudo (`_handle_override_message`): uma partida pausada só volta
        // por consenso de prontos, não por proposta.
        let status = self.timed.as_ref().map(|t| t.clock.status);
        if status == Some(ClockStatus::Paused) && family != Some("reveal_player") {
            return Err("The match is paused; every player must ready up to resume".into());
        }
        if family == Some("pause") {
            match status {
                None => return Err("This match does not use time control".into()),
                Some(s) if s != ClockStatus::Running => {
                    return Err("Only a running timed match can be paused".into());
                }
                Some(_) => {}
            }
        }
        if self.proposal.is_some() {
            return Err("Another override proposal is already open".into());
        }
        if !family.is_some_and(|f| FAMILIES.contains(&f)) {
            return Err(format!("family must be one of: {}", FAMILIES.join(", ")));
        }
        let draft = match family {
            Some("pause") => {
                if overrides::py_truthy(data.get("op")) || overrides::py_truthy(data.get("args")) {
                    return Err("pause proposals take no op or args".into());
                }
                Draft {
                    family: "pause",
                    op: None,
                    args: json!({}),
                    to: None,
                    summary: "Pause the match".into(),
                }
            }
            Some("reveal_player") => self.reveal_draft(data)?,
            Some("rewind") => {
                let Some(to) = overrides::rewind_target(data) else {
                    return Err("rewind requires a non-negative integer 'to'".into());
                };
                Draft {
                    family: "rewind",
                    op: None,
                    args: json!({}),
                    to: Some(to),
                    summary: format!("Rewind the game to decision {to}"),
                }
            }
            Some("unstick") => op_draft("unstick", data)?,
            _ => op_draft("patch", data)?,
        };
        let to = draft.to;
        let eligible = self.connected_heroes();
        if !eligible.iter().any(|h| h == hero) {
            return Err("Proposer must be a connected player".into());
        }
        // Com o log ligado o alvo tem de existir; sem ele a proposta segue e é recusada na hora de
        // aplicar, com `no_replay` (como no Python).
        if let (Some(log), Some(to)) = (&self.log, to)
            && to > log.decisions
        {
            return Err(format!(
                "Rewind target {to} out of range 0..{}",
                log.decisions
            ));
        }
        let id: String = crate::ids::ping_id().chars().take(12).collect();
        let proposal = Proposal::open(
            id,
            hero.to_string(),
            draft,
            eligible,
            store::now_secs(),
            self.override_timeout,
        );
        let proposed = proposal.proposed_msg();
        let decided = proposal.outcome();
        self.proposal = Some(proposal);
        // Enquanto a mesa decide, nenhum relógio anda (a negociação não é obra de quem joga).
        self.finalize_clock();
        self.relay(&proposed, None);
        // Com um só jogador conectado, o "sim" do proponente já é a maioria.
        if decided == Some("applied") {
            self.resolve_override("applied");
        }
        Ok(())
    }

    /// `_resolve_override`: fecha a proposta aberta. Aprovada, aplica (o rewind refaz do log e
    /// troca a partida; a pausa congela o relógio); se não der (sem log, log danificado, regra que
    /// mudou), a recusa leva o motivo e a partida fica como estava. Em qualquer desfecho os
    /// relógios que a proposta parou voltam a andar (a menos que a pausa os tenha congelado).
    fn resolve_override(&mut self, outcome: &str) {
        let Some(proposal) = self.proposal.take() else {
            return;
        };
        let mut outcome = outcome;
        let mut reason = None;
        // O que a operação aplicada devolve para a `STATE_UPDATE` (os eventos do pedido refeito).
        let mut events: Vec<Value> = Vec::new();
        if outcome == "applied" && proposal.family == "reveal_player" {
            // Revelar não muda a partida e não cobra o relógio de ninguém: pula a conta do tempo,
            // o que também deixa a mesa recuperar um lugar com a partida pausada por quem saiu.
            self.finalize_clock();
            self.relay(&proposal.resolved_msg(outcome, None), None);
            if let Some(hero) = proposal.args.get("hero_id").and_then(Value::as_str) {
                self.reveal_link(hero);
            }
            return;
        }
        if outcome == "applied" {
            // O que já venceu vale antes de a decisão da mesa (`prepare_timed_mutation`). Com o
            // relógio parado (esperando, suspenso, pausado) não há o que cobrar e a proposta
            // segue: o Python recusa aí com um `ERROR` ao último voto e perde a proposta.
            let running = self
                .timed
                .as_ref()
                .is_some_and(|t| t.clock.status == ClockStatus::Running);
            let at = (self.now)();
            let before = self.snapshot();
            let prepared = if running {
                self.prepare_clock(at)
            } else {
                Ok(Vec::new())
            };
            let applied = match prepared {
                Err(why) => {
                    self.restore(before);
                    Err(("invalid_op", why))
                }
                Ok(_) if proposal.family == "pause" => self.apply_pause(&proposal, at),
                Ok(_) if proposal.family == "rewind" => self.apply_rewind(&proposal),
                Ok(_) => self.apply_patch(&proposal).map(|e| events = e),
            };
            if let Err((code, message)) = applied {
                outcome = "rejected";
                reason = Some(json!({"code": code, "message": message}));
            }
        }
        // Os relógios voltam a andar (ou ficam pausados, se a pausa foi aplicada).
        self.finalize_clock();
        // O resultado primeiro, depois o estado novo.
        self.relay(&proposal.resolved_msg(outcome, reason), None);
        if outcome == "applied" {
            self.broadcast_events(&events);
        }
    }

    /// `PLAYER_LINK_REVEALED`: o token do lugar vai só aos jogadores conectados. A arquibancada
    /// assiste à votação como qualquer outra, mas o token é um assento na mesa: nunca sai por uma
    /// conexão de espectador.
    fn reveal_link(&mut self, hero: &str) {
        let Some((_, token)) = self.player_tokens.iter().find(|(h, _)| h == hero) else {
            return;
        };
        let msg = encode(&json!({"type": "PLAYER_LINK_REVEALED", "hero_id": hero, "token": token}));
        let mut dead = Vec::new();
        for i in 0..self.conns.len() {
            if matches!(self.conns[i].seat, Seat::Hero(_)) && !self.push(i, &msg) {
                dead.push(self.conns[i].id);
            }
        }
        self.drop_conns(&dead);
    }

    /// `reveal_player` na criação da proposta: o herói tem de ser desta partida.
    fn reveal_draft(&self, data: &Map<String, Value>) -> Result<Draft, String> {
        // `str((data.get("args") or {}).get("hero_id", ""))`.
        let hero = match data.get("args") {
            Some(Value::Object(args)) => args.get("hero_id").map(py_str).unwrap_or_default(),
            _ => String::new(),
        };
        if !self.game.heroes.iter().any(|h| h.id == hero) {
            return Err("reveal_player requires a hero_id from this match".into());
        }
        // `_hero_label`: o nome que o jogador deu, senão o do herói.
        let label = self
            .hero_names
            .get(&hero)
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                title_case(
                    &hero
                        .strip_prefix("hero_")
                        .unwrap_or(&hero)
                        .replace('_', " "),
                )
            });
        Ok(Draft {
            family: "reveal_player",
            op: None,
            args: json!({"hero_id": hero}),
            to: None,
            summary: format!("Share {label}'s player link"),
        })
    }

    /// Uma operação de `patch` ou `unstick` aprovada: o motor a aplica e refaz o pedido em aberto,
    /// o log ganha o `ov_patch`/`ov_unstick` (com a rodada e o turno de **antes**) e os eventos do
    /// pedido refeito voltam para a `STATE_UPDATE`. Qualquer falha desfaz a operação, o log inclusive
    /// (o registro só entra depois de a operação passar).
    fn apply_patch(&mut self, proposal: &Proposal) -> Result<Vec<Value>, (&'static str, String)> {
        let Some(name) = proposal.op.as_deref() else {
            return Err(("invalid_op", "an override needs an op".into()));
        };
        let (round, turn) = (self.st.round, self.st.turn);
        let before = self.snapshot();
        let ran = catch_unwind(AssertUnwindSafe(|| {
            ops::apply_override_decision(
                &mut self.session,
                &self.game,
                &mut self.st,
                name,
                &proposal.args,
            )
        }));
        let events = match ran {
            Ok(Ok(result)) => result.map(|r| r.events).unwrap_or_default(),
            Ok(Err(e)) => {
                self.restore(before);
                return Err((e.code, e.message));
            }
            Err(payload) => {
                error(&format!(
                    "partida {}: pânico ao aplicar o override {name}: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                self.restore(before);
                return Err((
                    "invalid_result",
                    "Internal error while applying the override; the game was not changed".into(),
                ));
            }
        };
        if let Some(gl) = self.log.as_mut() {
            let mut record = Map::new();
            record.insert("type".into(), json!(format!("ov_{}", proposal.family)));
            record.insert("r".into(), json!(round));
            record.insert("t".into(), json!(turn));
            record.insert("hero".into(), json!(proposal.proposer));
            record.insert("voters".into(), json!(proposal.voters()));
            record.insert("op".into(), json!(name));
            record.insert("args".into(), proposal.args.clone());
            if let Err(m) = gl.append(record, false) {
                self.restore(before);
                return Err(("invalid_op", m));
            }
        }
        Ok(events)
    }

    /// `pause_game_for_consensus`: a mesa votou a pausa. O relógio congela e só volta quando
    /// todos marcarem pronto de novo.
    fn apply_pause(&mut self, proposal: &Proposal, at: i64) -> Result<(), (&'static str, String)> {
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.clock_op(|t, _| t.pause_for_consensus(&proposal.proposer, at))
        }));
        match ran {
            Ok(Some((Ok(()), out))) => {
                let _ = self.absorb(out);
                Ok(())
            }
            Ok(Some((Err(e), _))) => Err(("invalid_op", e.to_string())),
            Ok(None) => Err((
                "invalid_op",
                "This match does not use time controls".to_string(),
            )),
            Err(_) => Err((
                "invalid_op",
                "Internal error while pausing the match; the game was not changed".into(),
            )),
        }
    }

    /// O rewind aprovado: refaz do arquivo até `to` **sem tocar na partida**, grava o `ov_rewind`
    /// (o log nunca é cortado) e só então troca `game`, `st` e `session`. Qualquer falha antes da
    /// troca deixa a partida e o log como estavam.
    fn apply_rewind(&mut self, proposal: &Proposal) -> Result<(), (&'static str, String)> {
        let Some(gl) = self.log.as_mut() else {
            return Err(("no_replay", "This game has no replay log to rewind".into()));
        };
        if gl.is_behind() {
            return Err((
                "invalid_op",
                "The replay log of this game could not be written; it cannot be rewound".into(),
            ));
        }
        let Some(to) = proposal.to else {
            return Err(("invalid_op", "rewind requires a target".into()));
        };
        let decisions = gl.read().map_err(|m| ("invalid_op", m))?;
        let board = self.game.board.clone();
        let tracks_reveals = self.game.tracks_reveals;
        let rebuilt = catch_unwind(AssertUnwindSafe(|| {
            replay::rewind_tracking(
                &gl.setup,
                &decisions,
                to,
                board,
                &gl.heroes,
                gl.options,
                tracks_reveals,
            )
        }));
        let rebuilt = match rebuilt {
            Ok(Ok(rebuilt)) => rebuilt,
            Ok(Err(e)) => return Err(("invalid_op", e.to_string())),
            Err(payload) => {
                error(&format!(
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
        record.insert("to".into(), json!(to));
        gl.append(record, false).map_err(|m| ("invalid_op", m))?;
        // Só estes três são trocados. O relógio é um campo de `Live`, fora do `State`, e **continua
        // o mesmo**, com o que cada jogador já gastou: o defeito 2 do Python
        // (`docs/defeitos-do-python.md`) nasce de o relógio morar dentro da sessão refeita. O
        // que o rewind muda é o turno em que a mesa está (`after_rewind`).
        self.game = Arc::new(rebuilt.game);
        self.st = rebuilt.st;
        self.session = rebuilt.session;
        // Os pedaços guardados são de um `Game`: o refeito começa do zero.
        self.view.clear();
        // A partida voltou no tempo: a decisão que um bot ainda calculava era sobre o futuro.
        self.reset_bots();
        self.save_swaps();
        let at = (self.now)();
        if let Some(((), out)) = self.clock_op(|t, _| t.after_rewind(at)) {
            let _ = self.absorb(out);
        }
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

    /// A `STATE_UPDATE` de cada conexão, com `events` (vazios: a chave some). É o envio depois de um
    /// rewind, de uma pausa e de um prazo do relógio. A arquibancada recebe uma mensagem só.
    fn broadcast_events(&mut self, events: &[Value]) {
        let shared = self.shared();
        let mut spectators: Option<Bytes> = None;
        let mut dead = Vec::new();
        for i in 0..self.conns.len() {
            let seat = self.conns[i].seat;
            let msg = match seat {
                Seat::Hero(_) => self.state_update(&shared, Self::viewer(seat), events, None),
                Seat::Spectator => Bytes::clone(spectators.get_or_insert_with(|| {
                    self.state_update(&shared, Viewer::Spectator, events, None)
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
                            // Magias lançadas (`CAST`): as do herói fora do livro (`cast_spells`).
                            _ => {
                                self.game.heroes[h]
                                    .spells
                                    .clone()
                                    .filter(|&c| {
                                        self.st.cards[c as usize].state
                                            == goa2::data::CardState::OutsideSpellbook
                                    })
                                    .count()
                                    > index
                            }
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

/// `str.title()` do Python: a primeira letra de cada palavra em maiúscula, o resto em minúscula.
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_letter = false;
    for c in text.chars() {
        if c.is_alphabetic() {
            if after_letter {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
            after_letter = true;
        } else {
            out.push(c);
            after_letter = false;
        }
    }
    out
}

/// `patch` e `unstick` na criação da proposta (`create_proposal`): a operação existe e é da
/// família, os argumentos passam na validação do Pydantic e o resumo sai deles, crus.
fn op_draft(family: &'static str, data: &Map<String, Value>) -> Result<Draft, String> {
    let name = data.get("op").map(py_str).unwrap_or_default();
    let Some(op) = ops::find_op(&name) else {
        return Err(ops::unknown_op(&name).message);
    };
    if op.family.name() != family {
        return Err(format!(
            "op {} belongs to family {}",
            goa2::engine::session::py_repr(&name),
            goa2::engine::session::py_repr(op.family.name())
        ));
    }
    // `data.get("args") or {}`.
    let args = match data.get("args") {
        Some(v) if overrides::py_truthy(Some(v)) => v.clone(),
        _ => json!({}),
    };
    ops::validate_args(op, &args).map_err(|why| format!("Invalid args for {name}: {why}"))?;
    Ok(Draft {
        family,
        op: Some(name),
        summary: ops::summarize(op, &args).unwrap_or_default(),
        args,
        to: None,
    })
}

/// O que é igual para todos os destinatários de um envio.
struct Shared {
    request: Option<Value>,
    awaiting: Vec<String>,
    /// A visão em pedaços: o que é igual para todos, pronto, e o tabuleiro e os heróis guardados.
    parts: ViewParts,
    /// O que vem depois da visão e é igual para todos, já em texto: `,"awaiting_input":…`, o
    /// `winner` e os `hero_names`.
    fixed: String,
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
                    error(&format!(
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
            error(&format!(
                "partida {}: pânico fora da transação, comando perdido: {}",
                live.id,
                panic_message(payload.as_ref())
            ));
        }
    }
}
