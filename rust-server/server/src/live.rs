//! A game's task: owner of `Game`, `State` and `Session`, serves **one command at a time**.
//!
//! This gives Python's message order for free (`outbound_lock` and `lock`): "`ACTION_RESULT`
//! to the author, then `STATE_UPDATE` to the author, then to the others, all from the same state". Nobody
//! else touches the state, so there is no lock. There is no game rule here: the server hands the
//! command to the engine session and builds the messages.
//!
//! **Each command is a transaction** (`Live::mutate`): a copy of the `State` and the session beforehand, and the
//! application inside `catch_unwind`. On a panic (or error) the copy comes back, only the author receives
//! `ERROR`, and the game goes on. The sending comes after the application, so nothing has gone out yet.
//!
//! **The log** (`GameLog`, optional): each accepted move becomes a line in the decision log, in
//! Python's format, **before** sending. The log is the save: the rewind and the return after a restart
//! redo the game from it (`goa2::engine::replay`). Without a log (`log: None`) none of this exists, and the
//! game costs nothing extra.
//!
//! **The clock** (F6, only in a game with `time_control`) lives here, beside the `State`, and not inside
//! it: the rewind swaps `game`, `st` and `session` and leaves the rest as it is, so there is no way to
//! lose the clock. The computation and the
//! coordinator belong to the engine (`goa2::engine::clock`); here we only decide **when** to call them: before
//! accepting each move (charges the time and applies what expired), after it (reconciles, writes the
//! clock into `meta.json` and arms the deadline) and when the single `select!` deadline expires.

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

/// Where the connection sits: a hero (index in `Game::heroes`) or the stands.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Seat {
    Hero(u8),
    Spectator,
}

/// What the game task sends to a connection's task.
#[derive(Debug)]
pub enum Out {
    /// A message already as JSON. The same allocation goes to all the spectators (`Bytes::clone` only
    /// counts one more reference), and it is what the WebSocket writes or compresses: nobody copies it.
    Text(Bytes),
    /// Close with this code and reason.
    Close(u16, &'static str),
}

/// What the connections and the registry send to the game task.
#[derive(Debug)]
pub enum Cmd {
    /// A new connection, already authenticated. The game sends it the whole `STATE_UPDATE`.
    Join {
        seat: Seat,
        conn: u64,
        tx: mpsc::Sender<Out>,
    },
    /// The connection ended.
    Leave { conn: u64 },
    /// A text message from the client, as it arrived.
    Text { conn: u64, text: String },
    /// `GET /games/{id}/overrides/history`: the log read, with the labels from `seat`'s point of view.
    History {
        seat: Seat,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    /// `POST /games/{id}/bug-reports`: where the game is now (round, turn, how many decisions
    /// the log has) and who is asking, so the report ties to the replay moment.
    Position {
        seat: Seat,
        reply: oneshot::Sender<GamePosition>,
    },
    /// The registry wants to remove the game from memory (the game cap): `true` if it accepted
    /// (idle, no connection, no open vote); if accepted, the task closes the queue and ends.
    Evict(oneshot::Sender<bool>),
    /// A bot's answer (F13), which decided outside the task. It only exists in a game with a bot.
    Bot(Answer),
    /// When starting a game task with a bot (created or returned from disk): the bots mark
    /// "ready" and check whether they must play.
    Poke,
    /// A REST route of the game (`GET /games/{id}`, `ready`, `cards`, `input`...): the same
    /// transaction as the WebSocket, with Python's REST response.
    Rest {
        seat: Seat,
        op: RestOp,
        reply: oneshot::Sender<RestReply>,
    },
}

/// Where the game is, for the bug report (`routes_bug_reports.py`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamePosition {
    pub round: u16,
    pub turn: u8,
    /// Decisions in the log (the replay cursor's position, `count_replay_decisions`); `None` with the log
    /// off.
    pub decisions: Option<usize>,
    /// The hero id of whoever asked; `None` for the spectator.
    pub hero: Option<String>,
}

/// What the registry sees of a game without asking it anything: serves to choose who leaves
/// memory (the one idle the longest and with no connection).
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

    /// Connections open now.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }

    /// How long since anybody touched the game.
    pub fn idle(&self) -> Duration {
        let last = Duration::from_millis(self.last_active_ms.load(Ordering::Relaxed));
        self.base.elapsed().saturating_sub(last)
    }

    /// The game ended (`GAME_OVER`).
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

/// A game's decision log on disk (`replays/<id>.jsonl`) and what is needed to
/// redo it. It only exists with the log on; without it `Live::log` is `None`.
///
/// In memory stays only what fits in a few bytes: how many decisions the file has (the rewind's `to`
/// measures in that space). The content is read from the file when someone asks (rewind, history).
pub struct GameLog {
    path: PathBuf,
    meta_path: PathBuf,
    meta: Meta,
    setup: Setup,
    options: GameOptions,
    heroes: Arc<Vec<HeroDef>>,
    decisions: usize,
    max_records: Option<usize>,
    /// Lines not yet written, in order. With the disk full or without permission the game goes on and the
    /// lines wait here; the next write writes them in front (Python rewrites the whole state
    /// on the next move, and the log must recover the same way). Limited by
    /// `BACKLOG_MAX`: overflowed, the log gives up for good (`failed`).
    backlog: VecDeque<String>,
    /// The header and the `meta.json` have not yet reached the disk (creation failed): the game is born
    /// only in memory and the first `flush` that succeeds writes them.
    header: Option<String>,
    /// The `meta.json` changed and the write failed: the next attempt writes it again.
    meta_dirty: bool,
    /// A line write failed: the end of the file may have a half line, which the next
    /// write trims before writing (`store::trim_partial_line`).
    torn: bool,
    /// The backlog cap overflowed: nothing more is written (the file remains a prefix that
    /// can be redone) and the rewind is refused, because redoing from the file would give another game.
    failed: bool,
}

/// How many log lines can wait for the disk to come back (a line has ~100 bytes: ~100 KB per game).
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

    /// A log whose creation on disk failed (disk full, folder without permission): the game exists only
    /// in memory and the `header` and the `meta.json` wait for the first write that succeeds.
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

    /// There is something the disk does not have yet: the log cannot be redone from the file, the game does not leave memory
    /// and the rewind is refused. Counts the pending `meta.json`: without it on disk, a game that left
    /// memory would not come back (or would come back without the clock and the swaps).
    pub fn is_behind(&self) -> bool {
        self.failed || self.header.is_some() || !self.backlog.is_empty() || self.meta_dirty
    }

    /// Writes what is pending, in order; stops at the first failure (the rest waits for the next).
    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(header) = &self.header {
            // The log first: without it the `meta.json` points to nothing.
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

    /// `flush`, warning only when the disk's state changes (failed now, or came back). `before` is the
    /// `is_behind` from before the new line entered the queue: measured here, it would always be true.
    fn try_flush(&mut self, before: bool) -> bool {
        match self.flush() {
            Ok(()) => {
                if before {
                    log(&format!(
                        "game {}: the disk is writing again, the log is up to date",
                        self.meta.game_id
                    ));
                }
                true
            }
            Err(e) => {
                if !before {
                    log(&format!(
                        "game {}: could not write to {}: {e}; the game goes on and the log waits for the disk",
                        self.meta.game_id,
                        self.path.display()
                    ));
                }
                false
            }
        }
    }

    /// The records cap (`GOA2_MAX_LOG_RECORDS`) was reached.
    pub fn is_full(&self) -> bool {
        self.max_records.is_some_and(|max| self.decisions >= max)
    }

    /// Appends a record (with the `ts`, like Python). With `queue`, the line the disk did not
    /// accept waits for the disk to come back (the move already counts in memory, like Python's failing save that
    /// is redone on the next move); without `queue` (an override or a rewind, which only count if they are
    /// written) the failure refuses the record and nothing stays in the queue. The overflowed backlog cap gives up.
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
        // Empty queue after a failure: the line was written and only the `meta.json` failed (it is
        // marked and comes back on the next write).
        if self.try_flush(before) || queue || self.backlog.is_empty() {
            self.decisions += usize::from(decision);
            return Ok(());
        }
        // The refused line is the last in the queue and did not reach the disk (the `flush` stops at the first
        // failure). The `flush` may have already removed lines from the front, so a size stored beforehand
        // will not do.
        self.backlog.pop_back();
        Err(format!(
            "could not write the replay log {}",
            self.path.display()
        ))
    }

    /// The file's decisions.
    fn read(&self) -> Result<Vec<Value>, String> {
        match std::fs::metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            _ => store::read_log(&self.path).map(|l| l.decisions),
        }
    }

    /// Writes to `meta.json` the pending position swap requests, if they changed since the last
    /// write (F11): they are screen state, outside the log, and must survive a restart. It only costs a
    /// write when someone requests, accepts or cancels a swap; without a swap, nothing is built or
    /// written.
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

    /// Writes the `meta.json`; if it fails, the log's next write tries it again.
    fn write_meta(&mut self) {
        if self.header.is_some() {
            return; // is born together with the header, on the first `flush`
        }
        match self.meta.write(&self.meta_path) {
            Ok(()) => self.meta_dirty = false,
            Err(e) => {
                self.meta_dirty = true;
                error(&format!(
                    "could not write {}: {e}",
                    self.meta_path.display()
                ));
            }
        }
    }

    /// Writes the clock state to `meta.json`, if it changed. It is state of a timed game, outside the
    /// log (which only carries the automatic choices): without this a restart would not know how much each
    /// player already spent.
    fn save_clock(&mut self, clock: Value) {
        if self.meta.clock.as_ref() == Some(&clock) {
            return;
        }
        self.meta.clock = Some(clock);
        self.write_meta();
    }

    /// Marks a player's first entry in `meta.json`.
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

/// What Python does with too many `PING` and `POINTER`: drops them silently.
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

/// The moves that change the game and that the server already serves (the others do not exist here yet).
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
    /// `STARTING_POSITION`: the whole message (`op`, `destination`, `target`...).
    StartingPosition(Map<String, Value>),
    /// `CHEATS_GOLD`: the whole message (`hero_id`, `amount`).
    CheatsGold(Map<String, Value>),
    /// `POST /games/{id}/advance` (REST only): runs the stack again, with no answer at all.
    Advance,
}

impl Mutation {
    /// The message's `type` (the `TIMING` line of the text log carries it).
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

/// What the author receives from an accepted move.
enum Reply {
    /// `ACTION_RESULT` (`_action_result_message`).
    Action(SessionResult),
    /// `CHEATS_GOLD`'s `ACTION_RESULT`: without `awaiting_input`, and `input_request` and `winner` null.
    Gold(SessionResult),
    /// `STARTING_POSITION_UPDATED`: only the notice; what changed arrives in the `STATE_UPDATE`.
    PositionUpdated,
}

/// What goes into the decision log after an accepted move.
enum Logged {
    /// The usual record of the move (`commit`, `pass`, `uncommit`...), with the round and turn from
    /// before.
    Standard,
    /// Nothing (requesting and canceling a position swap, refusing a swap).
    Nothing,
    /// A record with its own format (`starting_position`, `cheat_gold`).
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

/// What a move's transaction gave, before going to whoever asked for it. Each door (WebSocket, REST)
/// sends it in its own Python way.
enum Outcome {
    /// The log's records cap was reached.
    LogFull,
    /// The clock refused the move (game paused, suspended or waiting for the players): the text.
    Raised(String),
    /// The decision arrived after the deadline expired; `events` are the clock's notices.
    TimedOut { events: Vec<Value> },
    /// The move counts. `events` are the clock's notices, which go ahead of the move's.
    Accepted { reply: Reply, events: Vec<Value> },
    /// The engine refused; the state and the clock have already come back.
    Refused {
        error: CommandError,
        events: Vec<Value>,
    },
    /// Panic or engine error (`CommandError::Engine`) inside the transaction; the state, the session
    /// and the clock have already come back.
    Failed,
}

/// The `client_action_id` at the end of the message, as `ws.py` does with the response to the author.
fn echo_action_id(mut message: Value, action_id: Option<&str>) -> Value {
    if let (Some(id), Some(m)) = (action_id, message.as_object_mut()) {
        m.insert("client_action_id".into(), json!(id));
    }
    message
}

/// The live game. Public so the tests can drive it without a network (`handle`).
pub struct Live {
    pub id: String,
    /// What does not change after the game is born. In an `Arc` so a bot's decision (which runs on
    /// another thread) reads it without copying; replaced whole on the rewind.
    pub game: Arc<Game>,
    pub st: State,
    pub session: Session,
    /// `{hero_id: player name}`, in the order sent; empty if nobody gave a name.
    pub hero_names: Map<String, Value>,
    conns: Vec<Conn>,
    max_spectators: Option<usize>,
    /// The log on disk; `None` with the log off (no rewind, no history, no return).
    log: Option<GameLog>,
    stats: Arc<Stats>,
    /// The open proposal (rewind or pause), if any (one at a time).
    proposal: Option<Proposal>,
    override_timeout: Duration,
    /// The clock of the timed game; `None` in a game without time (which pays nothing for it).
    timed: Option<TimedGame>,
    /// The time, in ms since 1970. The tests swap it for one that advances when they say so.
    now: NowMs,
    /// The text log (`logs/games/<id>.log`); `None` off.
    text: Option<TextLog>,
    /// Each seat's token, `(hero id, token)`, for the table to deliver a player's link
    /// (`reveal_player`). Empty when nobody gave them (the tests without a network).
    player_tokens: Vec<(String, String)>,
    /// The game's bots (F13); `None` in a game without a bot, which pays nothing for them.
    bot: Option<Box<BotSide>>,
    /// The pieces of the view that hold from one send to the next (the board and the heroes, F3). Born
    /// empty; with no connection at all the game drops it.
    view: ViewCache,
    /// The size of the last built message (the next one's reserve, in `state_update`).
    last_message: Cell<usize>,
    /// What to do when the game ends: redo the log and check (`GOA2_VERIFY_REPLAYS`).
    /// `None` without a log, without a registry and with the check off.
    verify: Option<Hook>,
    /// The check was already requested (only one per game, even if more than one answer carries the
    /// winner).
    verified: bool,
}

/// What a command may touch, to undo on error or panic: the state, the session and the clock.
struct Snapshot {
    st: State,
    session: Session,
    clock: Option<Clock>,
}

/// `stop_clock_for_accepted_decision` when the game has a clock.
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

/// `mark_human_action` when the game has a clock.
fn mark_action(clock: &mut Option<&mut Clock>) {
    if let Some(c) = clock.as_deref_mut() {
        mark_human_action(c);
    }
}

/// `GOA2_OVERRIDE_TIMEOUT_SECONDS`: a proposal's deadline (default 120 s).
pub const OVERRIDE_TIMEOUT: Duration = Duration::from_secs(120);

/// A warning line (`WARNING`); `GOA2_LOG_LEVEL` says whether it goes out. Failures use `error`.
pub fn log(message: &str) {
    logging::emit(Level::Warning, message);
}

/// An informational line (`INFO`, the default level).
pub fn info(message: &str) {
    logging::emit(Level::Info, message);
}

/// A failure (`ERROR`).
pub fn error(message: &str) {
    logging::emit(Level::Error, message);
}

pub fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "panic with no message".into())
}

fn encode(value: &Value) -> Bytes {
    // `Value` does not fail to become text (keys are always text).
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

    /// A game with the session already ready (redone from the log).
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

    /// Turns on the log check at the end of the game (`GOA2_VERIFY_REPLAYS`).
    pub fn with_verify(mut self, hook: Option<Hook>) -> Live {
        self.verify = hook;
        self
    }

    /// `verify_replay_in_background`: the first time the game appears finished, the log is
    /// redone on a separate thread. A game that comes back (rewind) and ends again is checked
    /// again, as in Python, which checks on every answer with a winner.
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

    /// Turns on the log on disk (the header is already written, or was read).
    pub fn with_log(mut self, log: GameLog) -> Live {
        self.log = Some(log);
        self
    }

    pub fn with_override_timeout(mut self, timeout: Duration) -> Live {
        self.override_timeout = timeout;
        self
    }

    /// Turns on the clock (the game's `time_control`). `saved` is the clock that came from disk (the
    /// game came back from a restart); without it a new one is born, waiting for the players.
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

    /// Swaps the time source (the clock tests).
    pub fn with_time_source(mut self, now: NowMs) -> Live {
        self.now = now;
        self
    }

    /// Swaps the draw of the automatic choices (the clock tests).
    pub fn with_chooser(mut self, pick: Pick) -> Live {
        if let Some(t) = &mut self.timed {
            t.pick = pick;
        }
        self
    }

    /// The seats' tokens, `(hero id, token)`: what `reveal_player` delivers.
    pub fn with_player_tokens(mut self, tokens: Vec<(String, String)>) -> Live {
        self.player_tokens = tokens;
        self
    }

    /// Turns on the text log.
    pub fn with_text_log(mut self, text: TextLog) -> Live {
        self.text = Some(text);
        self
    }

    /// The clock of a game that came back from the log (restart or return to memory): the time it
    /// was idle is charged to nobody, and the deadline is armed again.
    pub fn resume_clock(&mut self) {
        let at = (self.now)();
        if let Some(((), out)) = self.clock_op(|t, _| t.resume_after_restart(at)) {
            let _ = self.absorb(out);
        }
        self.persist_clock();
        self.arm_clock(at);
    }

    /// The clock, for the tests to look at.
    pub fn clock(&self) -> Option<&Clock> {
        self.timed.as_ref().map(|t| &t.clock)
    }

    /// The instant (ms) when the clock's single deadline expires, if one is armed.
    pub fn clock_due_at(&self) -> Option<i64> {
        self.timed.as_ref().and_then(|t| t.due_at_ms)
    }

    /// What the registry sees of this game.
    pub fn stats(&self) -> Arc<Stats> {
        Arc::clone(&self.stats)
    }

    /// When the task needs to wake without any command: the end of the open vote or the end of the
    /// next active player's time. It is **a single deadline** in the `select!`: the smaller of the two.
    pub fn next_deadline(&self) -> Option<Instant> {
        let proposal = self.proposal.as_ref().map(|p| p.deadline);
        let clock = self.timed.as_ref().and_then(|t| t.deadline);
        let base = match (proposal, clock) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        // The bot's pause between two moves (F13) shares the same single deadline.
        match (base, self.bot_wake()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Woke up by the deadline: the proposal that expired lapses (a refusal for lack of votes) and the
    /// clock applies the automatic decision of whoever ran out of time.
    pub fn on_deadline(&mut self) {
        if self
            .proposal
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.deadline)
        {
            // Only an approved proposal can be refused here.
            let _ = self.resolve_override("expired");
        }
        self.clock_deadline();
        self.flush_text();
        self.sync_stats();
        self.release_view();
        // The bot's pause expired, or the clock decided for someone: who must play may have changed.
        self.poke_bots();
    }

    /// Can leave memory: nobody connected, no open vote, the clock is not
    /// running (an armed deadline would be lost), no bot is thinking (its answer would be
    /// lost) and there is a log to come back from.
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

    /// How many connections the game has now (for the cap and for the tests).
    pub fn connections(&self) -> usize {
        self.conns.len()
    }

    /// Serves a command. Waits for nothing: the sending is `try_send` on each connection's queue.
    pub fn handle(&mut self, cmd: Cmd) {
        // An outside command gives the turn back to the bots that stopped on a failure (F13).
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
            // Only `run` has the queue to close; whoever gets here does not leave memory.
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
        // Game with a bot: who must play now? Without a bot, `None` and nothing else.
        self.poke_bots();
    }

    /// With nobody connected nothing will be sent: the view pieces (~100 KB) do not stay in the memory
    /// of an idle game.
    fn release_view(&mut self) {
        if self.conns.is_empty() {
            self.view.clear();
        }
    }

    /// The hero id of a seat (`None` for the stands).
    fn seat_hero_id(&self, seat: Seat) -> Option<String> {
        match seat {
            Seat::Hero(h) => Some(self.game.heroes[h as usize].id.clone()),
            Seat::Spectator => None,
        }
    }

    /// Writes what the text log gathered in this command.
    fn flush_text(&mut self) {
        if let Some(text) = &mut self.text {
            text.flush();
        }
    }

    // ---- Sending ----------------------------------------------------------------------------------

    /// Sends to connection `i`. `false` if its queue was full or closed (it leaves the game).
    fn push(&self, i: usize, msg: &Bytes) -> bool {
        self.conns[i].tx.try_send(Out::Text(msg.clone())).is_ok()
    }

    /// Removes from the game the connections that did not accept the message. A full queue is a
    /// lagging client: dropping the `Sender` closes the channel and the connection closes (1013); the frontend reconnects and
    /// receives the whole state.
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
                "game {}: connection {} closed (queue full or closed)",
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

    /// Sends a ready message to a connection; if its queue does not accept it, it leaves.
    fn send(&mut self, conn: usize, msg: &Bytes) {
        if !self.push(conn, msg) {
            let id = self.conns[conn].id;
            self.drop_conns(&[id]);
        }
    }

    fn error(&mut self, conn: usize, detail: &str) {
        self.reply(conn, &error_message(detail));
    }

    // ---- Built messages -------------------------------------------------------------------------

    /// What is the same for all the recipients of a send.
    ///
    /// Also brings up to date the view in pieces (F3): the stored board and heroes, and what is
    /// the same for everyone built once (`ViewCache::parts`), for the current recipients.
    fn shared(&mut self) -> Shared {
        let request = self.session.input_request(&self.game, &self.st);
        let awaiting = visibility::awaiting(&self.game, &self.st);
        let winner = self.session.winner(&self.st);
        // The public snapshot of the clock, extrapolated to now (once per send, the same for everyone).
        let clock = self
            .timed
            .as_ref()
            .map_or(Value::Null, |t| t.clock.public_view((self.now)()));
        // What comes after the view and is the same for everyone: `awaiting_input`, `winner`, `hero_names`.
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
        // `time_control` and `clock` live outside the `State`: the engine's view carries `null` and the server
        // puts its own in the same place (the key order does not change).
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

    /// `_build_state_update`, plus the events and the echo of `client_action_id`: the whole message already
    /// as text, the same bytes as `serde_json::to_string` of the `Value` tree that Python
    /// builds (`tests/view_bytes.rs` checks the view; `server/tests/send.rs`, the message).
    fn state_update(
        &self,
        shared: &Shared,
        viewer: Viewer,
        events: &[Value],
        action_id: Option<&str>,
    ) -> Bytes {
        // The allocation in which the message is written is the one that goes to the queue and the WebSocket (F9): no
        // copying it to another, so the reserve must be tight (what is left over stays stuck in the queue). The
        // template's estimate errs both ways (from 10% under to 40% over); consecutive messages
        // of the same game have almost the same size, so the last one counts, with 1/8 slack.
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
        // `if events:` is about the whole list, before the filter.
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

    /// `_action_result_message`, only for the author.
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

    /// The `CHEATS_GOLD` `ACTION_RESULT` (`_handle_cheats_gold`): Python's six keys, without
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

    /// After an accepted move: `ACTION_RESULT` to the author, their `STATE_UPDATE`, and the others'
    /// (players, then the stands, which receive a single message). All from the same state.
    fn fan_out(&mut self, author: usize, result: &SessionResult, action_id: Option<&str>) {
        let shared = self.shared();
        let viewer = Self::viewer(self.conns[author].seat);
        let reply = self.action_result(result, &shared, viewer, action_id);
        self.deliver(author, &shared, reply, &result.events, action_id);
    }

    /// The sending of a move: `reply` to the author, their `STATE_UPDATE` and the others', with the
    /// `events` (empty: the `events` key disappears).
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

    // ---- Connections ----------------------------------------------------------------------------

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
        // One socket per player token: the new one drops the old (4002), which stays in its place
        // in the order, like a dictionary key.
        let previous = match seat {
            Seat::Hero(_) => self.conns.iter().position(|c| c.seat == seat),
            Seat::Spectator => None,
        };
        let superseded = previous.is_some();
        let at = match previous {
            Some(p) => {
                let old = std::mem::replace(&mut self.conns[p], conn);
                // Full queue: dropping the `Sender` is enough, the old connection closes anyway.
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
        // The connection notice comes before the sending: if the connection has already died, the disconnection that
        // `reply` records comes after it, as in Python.
        let hero = self.seat_hero_id(seat);
        if let Some(text) = &mut self.text {
            text.ws_connect(hero.as_deref());
            // The old connection ends right after (its handler's `finally`, in Python).
            if superseded {
                text.ws_disconnect(hero.as_deref());
            }
        }
        let shared = self.shared();
        let update = self.state_update(&shared, Self::viewer(seat), &[], None);
        self.send(at, &update);
    }

    // ---- Client messages --------------------------------------------------------------------------

    fn on_text(&mut self, conn_id: u64, text: &str) {
        let Some(ci) = self.conns.iter().position(|c| c.id == conn_id) else {
            return;
        };
        let seat = self.conns[ci].seat;
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return self.error(ci, "Invalid JSON");
        };
        let Value::Object(data) = value else {
            // Python lets the connection drop; here it is `ERROR` (intentional difference).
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
                // A `request_id` that is not text is refused by the session, after the turn check.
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
            // The vote does not change the game by itself (it is not a move): only the result changes.
            "PROPOSE_OVERRIDE" | "VOTE_OVERRIDE" | "CANCEL_OVERRIDE" => {
                if let Err(text) = self.override_message(ci, &msg_type, &data) {
                    let hero = self.seat_hero_id(seat).unwrap_or_default();
                    self.raised(ci, &hero, &text);
                }
            }
            "SET_READY" => self.set_ready(ci, &data, action_id),
            _ => {
                // Error returned by the handler (not raised): carries the echo of `client_action_id`.
                let mut reply = error_message(&format!("Unknown message type: {msg_type}"));
                if let (Some(id), Some(m)) = (&action_id, reply.as_object_mut()) {
                    m.insert("client_action_id".into(), json!(id));
                }
                self.reply(ci, &reply);
            }
        }
    }

    /// The table moves (`COMMIT_CARD`, `PASS_TURN`, `UNCOMMIT_CARD`, `FINISH_PLANNING`,
    /// `SUBMIT_INPUT`, `ROLLBACK`, `STARTING_POSITION`, `CHEATS_GOLD`) over the WebSocket: the transaction
    /// (`transact`) and the sending of what it gave to connection `ci` and the others.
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
                // Lost the race (an answer, not a raised error).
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
                        // `merge_timer_events`: the clock's notices ahead of the move's.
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
                    // Python returns this error as an answer (does not raise it): like every mutation,
                    // it still sends the `STATE_UPDATE` to everyone, with the clock's notices, if any.
                    let shared = self.shared();
                    let message = echo_action_id(error_message(&e.to_string()), id);
                    self.deliver(ci, &shared, message, &timer_events, id);
                    self.text_timing(&mutation, started, id);
                } else {
                    self.raised(ci, &hero_id, &e.to_string());
                    // The clock's notices already counted: everyone sees them, including whoever erred.
                    if !timer_events.is_empty() {
                        self.broadcast_events(&timer_events);
                    }
                }
            }
            Outcome::Failed => self.error(
                ci,
                "Internal error while processing the command; the game state was not changed",
            ),
        }
    }

    /// The transaction of a table move, **sending nothing**: the WebSocket (`mutate`) and REST
    /// (`rest_mutate`) each send what `Outcome` says, in each door's Python way.
    ///
    /// In a timed game, in `ws.py`'s order: the clock charges the time and applies what already
    /// expired (the `TIMER_EXPIRED` go ahead of the move's events); if the decision lost the
    /// race against the deadline, it is refused; otherwise the clock stops charging while the server
    /// works, the move runs, and the clock is reconciled and written before the sending. Each move is
    /// a transaction: on a refusal or panic the state and the clock come back.
    fn transact(&mut self, hero: u8, mutation: &Mutation) -> Outcome {
        // The records cap (off by default): the game stops accepting moves, and what
        // is already in the log can still be redone.
        if self.log.as_ref().is_some_and(GameLog::is_full) {
            return Outcome::LogFull;
        }
        let hero_id = self.game.heroes[hero as usize].id.clone();
        let at = (self.now)();

        // The clock charges the time and applies the expired decisions before the move.
        let mut before = self.snapshot();
        let timer_events = match self.prepare_clock(at) {
            Ok(events) => events,
            Err(why) => {
                self.restore(before);
                return Outcome::Raised(why);
            }
        };
        if !timer_events.is_empty() {
            // The automatic decisions already count: what the move undoes does not undo them.
            before = self.snapshot();
        }

        // The decision arrived after the deadline expired: lost the race.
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

        // The round and turn from **before** the move, as Python writes them.
        let (round, turn) = (self.st.round, self.st.turn);
        // The card an `UNCOMMIT_CARD` gives back, for the text log.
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
                    // After an automatic decision by time the planning is not undone
                    // (the phase comes first: `InvalidPhaseError` is Python's first error).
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
                    // Python does not write to the log, nor stop the clock: it only runs the stack.
                    let result = session.advance_none(game, st)?;
                    mark_action(&mut clock);
                    Applied {
                        reply: Reply::Action(result),
                        logged: Logged::Nothing,
                    }
                }
                Mutation::StartingPosition(data) => {
                    // Only the accepted change goes to the log: requesting and canceling does not.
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
                // The swap requests before the log: if a crash comes between the two, the request that the
                // move erased does not come back as pending (the opposite would let a swap already made
                // ask again).
                self.save_swaps();
                match logged {
                    Logged::Standard => self.record(mutation, hero, round, turn),
                    Logged::Custom(record) => self.append_record(record),
                    Logged::Nothing => {}
                }
                self.text_accepted(mutation, &hero_id, taken_back.as_deref(), &reply);
                // The clock after the move, before the sending: the view carries the current clock.
                self.finalize_clock();
                Outcome::Accepted {
                    reply,
                    events: timer_events,
                }
            }
            Ok(Err::<Applied, CommandError>(CommandError::Engine(fault))) => {
                // The step loop found a defect: like a panic, everything the command touched comes back.
                self.restore(before);
                self.finalize_clock();
                error(&format!(
                    "game {}: engine error in a command, state restored: {fault}",
                    self.id
                ));
                Outcome::Failed
            }
            Ok(Err::<Applied, CommandError>(e)) => {
                // Only the state comes back: a refusal does not change the session, except `ROLLBACK`, which
                // discards the old snapshot before refusing (`GameSession.rollback`), and that stays. The
                // clock comes back with the state: the refused move's `stop_clock` does not count.
                self.st = before.st;
                self.restore_clock(before.clock);
                self.finalize_clock();
                // Python registers the answer before the engine refuses it (the turn and the
                // `request_id` of the wrong type come out first; the rest does not).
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
                    "game {}: panic in a command, state restored: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                Outcome::Failed
            }
        }
    }

    // ---- Clock ------------------------------------------------------------------------------------

    /// A snapshot of what a command may touch.
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            st: self.st.clone(),
            session: self.session.clone(),
            clock: self.timed.as_ref().map(|t| t.clock.clone()),
        }
    }

    /// Undoes everything a command touched (panic, or the clock that refused the move).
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

    /// Runs an operation of the clock coordinator on the game. `None` without a clock.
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

    /// Writes what the clock operation produced: the decision log lines (`timer_timeout`,
    /// `clock`, `clock_turn`) and the automatic moves in the text log. Returns the events
    /// (`TIMER_EXPIRED` and those of the moves), which go ahead of the move's.
    fn absorb(&mut self, out: Emitted) -> Vec<Value> {
        // Each decision log `clock` is also a `CLOCK:` line of the text log.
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

    /// `prepare_timed_mutation`: charges the time and applies the expired decisions. The error is the
    /// `ERROR` text (game paused, suspended or waiting for the players). Whoever calls restores the snapshot.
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
                    // A move validation error, afterwards, cannot leave the automatic decision
                    // unwritten nor without a new deadline.
                    self.persist_clock();
                    self.arm_clock(at);
                }
                Ok(events)
            }
            Ok(Some((Err(e), _))) => Err(e.to_string()),
            Ok(None) => Ok(Vec::new()),
            Err(payload) => {
                error(&format!(
                    "game {}: panic while charging the time, state restored: {}",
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

    /// `finalize_timed_mutation`: reconciles the clock with what the game is asking now,
    /// writes the clock and arms the next deadline.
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
                "game {}: panic while reconciling the clock: {}",
                self.id,
                panic_message(payload.as_ref())
            )),
        }
        self.persist_clock();
        self.arm_clock(at);
    }

    /// Stores the clock in `meta.json` (only in a timed game with a log).
    fn persist_clock(&mut self) {
        if let (Some(t), Some(gl)) = (&self.timed, &mut self.log) {
            gl.save_clock(t.clock.to_json());
        }
    }

    /// The deadline of the next active player without time. With the records cap reached there is no way to
    /// write the automatic decision, so it is not armed.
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

    /// The clock's single deadline expired (`_deadline_worker`): applies the automatic decision of whoever
    /// ran out of time, does not charge the machine's own time, writes and warns everyone.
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
                // The server's work here is nobody's: the clock restarts from now.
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
                    "game {}: the clock deadline failed, state restored: {why}",
                    self.id
                ));
                self.restore(before);
                // No deadline until the next command: trying again would fail the same way.
                if let Some(t) = &mut self.timed {
                    t.deadline = None;
                    t.due_at_ms = None;
                }
            }
        }
    }

    /// `SET_READY` (`_handle_set_ready`): the check of the ready ones before the timed game
    /// starts (or comes back from a pause or suspension). The answer is `READY_UPDATED`.
    fn set_ready(&mut self, ci: usize, data: &Map<String, Value>, action_id: Option<String>) {
        let Seat::Hero(hero) = self.conns[ci].seat else {
            return;
        };
        let started = Instant::now();
        let hero_id = self.game.heroes[hero as usize].id.clone();
        // Every error raised by the handler goes through `finalize_timed_mutation` before going to the author.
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
                // The table's bots mark "ready" together (F13): without this the game with a human and a
                // bot would wait forever for someone who has no way to click.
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
                    "game {}: panic in SET_READY, state restored: {}",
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

    // ---- Text log -------------------------------------------------------------------------------

    /// An error **raised** by the handler (`log_error` and the `ERROR` only to the author).
    fn raised(&mut self, ci: usize, hero_id: &str, detail: &str) {
        if let Some(text) = &mut self.text {
            text.error(detail, Some(hero_id));
        }
        self.error(ci, detail);
    }

    /// What the handler writes to the text log for an accepted move, in Python's order.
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

    /// `log_timing`: one line per move that reached the sending.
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

    /// Writes the accepted move to the log (`record_commit`, `record_pass`, `record_uncommit`,
    /// `record_finish_planning`, `record_input`, `record_rollback`), before the sending. Without a log, it
    /// does nothing. A disk error does not take the game down (as in Python): the log stops and the server
    /// warns.
    fn record(&mut self, mutation: &Mutation, hero: u8, round: u16, turn: u8) {
        self.record_as(mutation, hero, round, turn, false);
    }

    /// `record`; `automatic` marks the answer to a request that a bot gave (`"automatic": true`).
    fn record_as(&mut self, mutation: &Mutation, hero: u8, round: u16, turn: u8, automatic: bool) {
        let mut record = Map::new();
        let (kind, extra) = match mutation {
            Mutation::Commit(card) => ("commit", Some(("card", json!(card)))),
            Mutation::Pass => ("pass", None),
            Mutation::Uncommit => ("uncommit", None),
            Mutation::FinishPlanning => ("finish_planning", None),
            Mutation::Submit { selection, .. } => ("input", Some(("sel", selection.clone()))),
            Mutation::Rollback => ("rollback", None),
            // These write a record of their own (`Logged::Custom`), or none (`advance`).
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
            log(&format!("game {}: {why}", self.id));
        }
    }

    // ---- Voting and rewind ----------------------------------------------------------------------

    /// The players with an open connection, in order. A spectator does not count.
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

    /// `PROPOSE_OVERRIDE`, `VOTE_OVERRIDE` and `CANCEL_OVERRIDE` (`_handle_override_message`). The
    /// error is the `ERROR` text to the author.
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
                Some(outcome) => return self.resolve_override(outcome),
            }
            return Ok(());
        }
        // CANCEL_OVERRIDE
        if hero != proposal.proposer {
            return Err("Only the proposer may cancel an override proposal".into());
        }
        self.resolve_override("cancelled")
    }

    /// `PROPOSE_OVERRIDE` (`create_proposal` and the target check). The rewind and the pause exist.
    fn propose(&mut self, hero: &str, data: &Map<String, Value>) -> Result<(), String> {
        let family = data.get("family").and_then(Value::as_str);
        // The clock comes before everything (`_handle_override_message`): a paused game only comes back
        // through ready consensus, not through a proposal.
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
        // With the log on the target must exist; without it the proposal goes ahead and is refused at the time of
        // applying, with `no_replay` (as in Python).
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
        // A lone player's proposal passes at once: on a stopped clock Python refuses it before
        // anyone hears of it.
        if decided == Some("applied")
            && let Some(why) = self.stopped_clock(proposal.family)
        {
            return Err(why);
        }
        self.proposal = Some(proposal);
        // While the table decides, no clock runs (the negotiation is not the players' doing).
        self.finalize_clock();
        self.relay(&proposed, None);
        // With only one player connected, the proposer's "yes" is already the majority.
        if decided == Some("applied") {
            return self.resolve_override("applied");
        }
        Ok(())
    }

    /// Why a passed proposal of this family cannot be applied now: the clock is waiting for the
    /// players, suspended or paused. Revealing a link changes nothing and is always possible.
    fn stopped_clock(&mut self, family: &str) -> Option<String> {
        let stopped = family != "reveal_player"
            && self
                .timed
                .as_ref()
                .is_some_and(|t| t.clock.status.is_waiting());
        // `prepare_clock` refuses a stopped clock before it charges anything, with Python's text.
        stopped
            .then(|| self.prepare_clock((self.now)()).err())
            .flatten()
    }

    /// `_resolve_override`: closes the open proposal. Approved, it applies (the rewind redoes from the log and
    /// swaps the game; the pause freezes the clock); if it cannot (no log, damaged log, rule that
    /// changed), the refusal carries the reason and the game stays as it was. In any outcome the
    /// clocks that the proposal stopped run again (unless the pause froze them).
    ///
    /// `Err` is Python's `prepare_timed_mutation` refusing on a stopped clock: the proposal is lost,
    /// whoever sent the last message gets the `ERROR` and nobody else hears anything.
    fn resolve_override(&mut self, outcome: &str) -> Result<(), String> {
        let Some(proposal) = self.proposal.take() else {
            return Ok(());
        };
        if outcome == "applied"
            && let Some(why) = self.stopped_clock(proposal.family)
        {
            self.finalize_clock();
            return Err(why);
        }
        let mut outcome = outcome;
        let mut reason = None;
        // What the applied operation gives back for the `STATE_UPDATE` (the events of the redone request).
        let mut events: Vec<Value> = Vec::new();
        if outcome == "applied" && proposal.family == "reveal_player" {
            // Revealing does not change the game and does not charge anyone's clock: it skips the time computation,
            // which also lets the table recover a seat in a game paused by whoever left.
            self.finalize_clock();
            self.relay(&proposal.resolved_msg(outcome, None), None);
            if let Some(hero) = proposal.args.get("hero_id").and_then(Value::as_str) {
                self.reveal_link(hero);
            }
            return Ok(());
        }
        if outcome == "applied" {
            // What already expired counts before the table's decision (`prepare_timed_mutation`).
            let at = (self.now)();
            let before = self.snapshot();
            let applied = match self.prepare_clock(at) {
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
        // The clocks run again (or stay paused, if the pause was applied).
        self.finalize_clock();
        // The result first, then the new state.
        self.relay(&proposal.resolved_msg(outcome, reason), None);
        if outcome == "applied" {
            self.broadcast_events(&events);
        }
        Ok(())
    }

    /// `PLAYER_LINK_REVEALED`: the seat's token goes only to the connected players. The stands
    /// watch the vote like any other, but the token is a seat at the table: it never goes out through a
    /// spectator connection.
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

    /// `reveal_player` at proposal creation: the hero must be from this game.
    fn reveal_draft(&self, data: &Map<String, Value>) -> Result<Draft, String> {
        // `str((data.get("args") or {}).get("hero_id", ""))`.
        let hero = match data.get("args") {
            Some(Value::Object(args)) => args.get("hero_id").map(py_str).unwrap_or_default(),
            _ => String::new(),
        };
        if !self.game.heroes.iter().any(|h| h.id == hero) {
            return Err("reveal_player requires a hero_id from this match".into());
        }
        // `_hero_label`: the name the player gave, otherwise the hero's.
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

    /// An approved `patch` or `unstick` operation: the engine applies it and redoes the open request,
    /// the log gets the `ov_patch`/`ov_unstick` (with the round and turn from **before**) and the events of the
    /// redone request go back to the `STATE_UPDATE`. Any failure undoes the operation, the log included
    /// (the record only enters after the operation passes).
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
                    "game {}: panic while applying the override {name}: {}",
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

    /// `pause_game_for_consensus`: the table voted the pause. The clock freezes and only comes back when
    /// everybody marks ready again.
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

    /// The approved rewind: redoes from the file up to `to` **without touching the game**, writes the `ov_rewind`
    /// (the log is never cut) and only then swaps `game`, `st` and `session`. Any failure before the
    /// swap leaves the game and the log as they were.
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
        let seats = replay::BotSeats {
            tracks_reveals: self.game.tracks_reveals,
            offer_filter: self.game.offer_filter,
            human_offer_filter: self.game.human_offer_filter,
        };
        let rebuilt = catch_unwind(AssertUnwindSafe(|| {
            replay::rewind_tracking(
                &gl.setup, &decisions, to, board, &gl.heroes, gl.options, seats,
            )
        }));
        let rebuilt = match rebuilt {
            Ok(Ok(rebuilt)) => rebuilt,
            Ok(Err(e)) => return Err(("invalid_op", e.to_string())),
            Err(payload) => {
                error(&format!(
                    "game {}: panic while redoing the log on rewind: {}",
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
        // Only these three are swapped. The clock is a field of `Live`, outside the `State`, and **stays
        // the same**: what the rewind changes is the turn the table is on (`after_rewind`).
        self.game = Arc::new(rebuilt.game);
        self.st = rebuilt.st;
        self.session = rebuilt.session;
        // The stored pieces belong to a `Game`: the redone one starts from zero.
        self.view.clear();
        // The game went back in time: the decision a bot was still computing was about the future.
        self.reset_bots();
        self.save_swaps();
        let at = (self.now)();
        if let Some(((), out)) = self.clock_op(|t, _| t.after_rewind(at)) {
            let _ = self.absorb(out);
        }
        Ok(())
    }

    /// Stores on disk the session's swap requests (see `GameLog::save_swaps`). Without a log, nothing.
    fn save_swaps(&mut self) {
        let Live { session, log, .. } = self;
        if let Some(gl) = log {
            let (issued, requests) = session.swap_state();
            gl.save_swaps(issued, requests);
        }
    }

    /// Each connection's `STATE_UPDATE`, with `events` (empty: the key disappears). It is the send after a
    /// rewind, a pause and a clock deadline. The stands receive a single message.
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

    /// `GET /games/{id}/overrides/history`: the log's decisions with the label from the point of view of
    /// whoever asks. Without a log (or without a file yet), the empty list.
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

    // ---- PING and POINTER (relay, without touching the game) -----------------------------------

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

    /// `_normalize_ping_target`: the `PING` target, validated. A card is by place at the table, not by id,
    /// to point at a face-down card without revealing which it is.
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
                    // The second card (Emmitt): in planning, the confirmed one that waits for the
                    // second; afterwards, the revealed one (`ws.py`, `_normalize_ping_target`).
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
                            // Cast spells (`CAST`): the hero's ones outside the book (`cast_spells`).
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

    /// Sends the same message to everyone (except `except`).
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

/// Python's `str.title()`: the first letter of each word in uppercase, the rest in lowercase.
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

/// `patch` and `unstick` at proposal creation (`create_proposal`): the operation exists and is of the
/// family, the arguments pass Pydantic's validation and the summary comes from them, raw.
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

/// What is the same for all the recipients of a send.
struct Shared {
    request: Option<Value>,
    awaiting: Vec<String>,
    /// The view in pieces: what is the same for everyone, ready, and the stored board and heroes.
    parts: ViewParts,
    /// What comes after the view and is the same for everyone, already as text: `,"awaiting_input":…`, the
    /// `winner` and the `hero_names`.
    fixed: String,
}

/// Sleeps until `deadline`; without a deadline, never wakes.
async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
        None => std::future::pending().await,
    }
}

/// The game task: one command at a time, until all the senders vanish (or until it leaves
/// memory itself, at the registry's request). What changes the game is already in a transaction
/// (`Live::mutate`); this safety net covers the rest (building a message, a
/// connection coming in): a panic there loses that command and the game goes on.
pub async fn run(mut live: Live, mut commands: mpsc::Receiver<Cmd>) {
    loop {
        let cmd = tokio::select! {
            cmd = commands.recv() => cmd,
            () = sleep_until(live.next_deadline()) => {
                if let Err(payload) = catch_unwind(AssertUnwindSafe(|| live.on_deadline())) {
                    error(&format!(
                        "game {}: panic at the deadline, ignored: {}",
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
            // Leaving memory: only idle, with no connection and no command queue. If accepted, the queue
            // closes (whoever sends afterwards gets an error and asks the registry for the game again); whoever
            // got into the queue between the check and the closing is told to try later.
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
                "game {}: panic outside the transaction, command lost: {}",
                live.id,
                panic_message(payload.as_ref())
            ));
        }
    }
}
