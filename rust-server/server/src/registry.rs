//! The game registry: which exist, which token opens which game, and creation.
//!
//! **The disk holds the truth about each game** (`games/<id>.meta.json` + `replays/<id>.jsonl`, F5). In
//! memory stays an index (id, tokens, spectator token) of all the known games and,
//! for those that are **loaded**, the task's command queue. An unloaded game (the cap
//! `GOA2_MAX_GAMES`, or the process restarted) is redone from the log on first access.
//!
//! Three states per game (`Slot`): `Live` (task running), `Unloaded` (only on disk) and `Broken`
//! (the log cannot be redone: a rule that changed, a damaged file; the game stays marked with the reason and
//! the others go on). Loading and unloading a game goes through the `admission` door, an async mutex:
//! two returns of the same game do not run together, and leaving memory does not run with the return.
//! The index `Mutex` is short and is never held across an `await`.

use crate::bot_spec::{BotKind, BotSpec};
use crate::bots;
use crate::config::Config;
use crate::draft_registry::Drafts;
use crate::ids;
use crate::live::{self, BotSide, Cmd, GameLog, GamePosition, Live, Seat, Stats};
use crate::rate_limit::Limiter;
use crate::store::{self, Meta};
use crate::textlog::TextLog;
use goa2::data::{HeroDef, heroes};
use goa2::domain::board::{Board, Team};
use goa2::domain::state::{Game, GameType, create_game};
use goa2::domain::wire::Events;
use goa2::effects::hero_is_ready;
use goa2::engine::clock::{Clock, TimeControl};
use goa2::engine::replay::{self, BotSeats, RULES_VERSION, Setup};
use goa2::engine::session::{GameOptions, Session, py_repr};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// Python's difficulty table (`HERO_DIFFICULTY_STARS`), in its order: it is the order of
/// `GET /heroes/metadata`. A hero that is not here comes out with 0 stars, at the end.
pub const HERO_STARS: [(&str, u8); 33] = [
    ("Arien", 1),
    ("Xargatha", 1),
    ("Wasp", 1),
    ("Brogan", 1),
    ("Tigerclaw", 1),
    ("Sabina", 1),
    ("Dodger", 1),
    ("Bain", 2),
    ("Whisper", 2),
    ("Rowenna", 2),
    ("Ursafar", 2),
    ("Min", 2),
    ("Misa", 2),
    ("Garrus", 2),
    ("Silverarrow", 2),
    ("Cordelia", 2),
    ("Mortimer", 3),
    ("Widget", 3),
    ("Trinkets", 3),
    ("Tali", 3),
    ("Brynn", 3),
    ("Cutter", 3),
    ("Hanu", 3),
    ("Mrak", 3),
    ("Swift", 3),
    ("Wuk", 3),
    ("Emmitt", 4),
    ("Gydion", 4),
    ("Ignatia", 4),
    ("NebKher", 4),
    ("Razzle", 4),
    ("Snorri", 4),
    ("Takahide", 4),
];

/// What `POST /games` asks for, already validated as to format.
pub struct NewGame {
    pub map_name: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub game_type: GameType,
    /// `cheats_enabled`: turns on `CHEATS_GOLD` in the game.
    pub cheats_enabled: bool,
    /// `{hero name: player name}`, as it came.
    pub player_names: Vec<(String, String)>,
    /// The game's time control (`time_control` of `POST /games`); `None` is no clock.
    pub time_control: Option<TimeControl>,
    /// The bot heroes (`bots` of `POST /games`): `(hero id, declaration)`. Empty is the usual
    /// game, with no bot at all.
    pub bots: Vec<(String, BotSpec)>,
}

pub struct Created {
    pub game_id: String,
    /// `(hero_id, token)`, reds then blues.
    pub player_tokens: Vec<(String, String)>,
    pub spectator_token: String,
}

/// Why creation failed (the text goes in the `detail`).
#[derive(Debug, PartialEq)]
pub enum CreateError {
    /// A map that does not exist (404).
    UnknownMap(String),
    /// Right format, but invalid or not yet served (400).
    Invalid(String),
    /// Cap on games in memory (503).
    Full,
    /// Server failure, such as having no system randomness (500).
    Internal(String),
}

impl CreateError {
    fn internal(e: impl std::fmt::Display) -> CreateError {
        CreateError::Internal(e.to_string())
    }
}

/// Why a game is not available.
#[derive(Debug, PartialEq)]
pub enum GameError {
    /// Does not exist (not even on disk).
    NotFound,
    /// Exists, but the log cannot be redone (the text says why). Stays that way until the server restarts.
    Unrecoverable(String),
    /// Cap on games in memory and none can leave now: try again.
    Busy,
}

/// Why the history did not come out.
#[derive(Debug, PartialEq)]
pub enum HistoryError {
    Game(GameError),
    /// The log cannot be read (damaged file).
    Log(String),
}

/// Where the game is.
enum Slot {
    /// With a task. `generation` tells this startup apart from the others of the same game: the fall notice
    /// from an old task does not undo the new task.
    Live {
        commands: mpsc::Sender<Cmd>,
        stats: Arc<Stats>,
        generation: u64,
    },
    /// Only on disk.
    Unloaded,
    /// The log cannot be redone.
    Broken(String),
}

struct Entry {
    spectator_token: String,
    slot: Slot,
}

#[derive(Default)]
struct Inner {
    games: HashMap<String, Entry>,
    /// token -> (game, seat). Also holds for the unloaded games.
    tokens: HashMap<String, (String, Seat)>,
    next_generation: u64,
}

/// How long to wait for a game's task to accept leaving memory.
const EVICT_WAIT: Duration = Duration::from_secs(2);
/// How many games to try to remove from memory at a time, from the idlest to the most recent.
const EVICT_TRIES: usize = 4;

/// A game id that serves as a file name (never goes outside the disk).
fn plausible_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub struct Registry {
    pub config: Config,
    heroes: Arc<Vec<HeroDef>>,
    /// Names of the ready heroes, in the data file's order. Only those in the difficulty table, which
    /// are the real heroes: `Knight` and `Rogue` (test pieces in the data) are not offered.
    ready: Vec<String>,
    boards: Vec<(String, Board)>,
    inner: Mutex<Inner>,
    /// The door for loading and unloading games (see the top of the file).
    admission: tokio::sync::Mutex<()>,
    next_conn: AtomicU64,
    /// The replay's heavy jobs (`GOA2_REPLAY_JOBS`): redoing a game for the omniscient
    /// view, baking a share, the reports. Each runs on a separate thread, and
    /// only these permits can be busy at the same time: their memory and cpu are capped.
    jobs: Arc<tokio::sync::Semaphore>,
    /// The `random` and `heuristic` decisions that can be computed at the same time across the whole process
    /// (the number of cpus, at least `GOA2_BOT_SEARCHES`); the others wait their turn.
    bot_permits: Arc<tokio::sync::Semaphore>,
    /// The `ismcts` searches at the same time across the whole process (`GOA2_BOT_SEARCHES`, Python's
    /// `PROD_SEARCH_CONCURRENCY`): whoever waits longer than `bot_queue_timeout` falls back to the
    /// rule of thumb.
    search_permits: Arc<tokio::sync::Semaphore>,
    /// The hybrid leaf's model (`GOA2_HYBRID_VALUE_MODEL`), loaded once per process: the
    /// weights are read-only and the search threads of all the games share them (`crate::model`).
    hybrid: Option<Arc<crate::model::HybridModel>>,
    /// Baking a share is one at a time across the process, and whoever waits finds the link ready.
    pub bake_gate: tokio::sync::Mutex<()>,
    /// The per-IP creation limit (`POST /games`; `POST /drafts` uses the same).
    pub creation: Limiter,
    /// The drafts (F10): in memory, with a cap and validity; only the last `claim` touches the
    /// games (`create_with`).
    pub drafts: Drafts,
    /// The WebSocket's deflate level and its state reserve (F9), one for the whole process.
    pub deflate: crate::socket::Deflate,
    /// How many finished games had the log redone, and how many of them did not match (F6 of
    /// `docs/varredura-python.md`, item 6). Only counters: the verdict goes to the process log.
    pub verified: AtomicU64,
    pub unverified: AtomicU64,
}

fn text_pt(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Registry {
    /// Reads the embedded heroes and maps once. Fails only if the embedded data is bad.
    pub fn new(config: Config) -> Result<Arc<Registry>, String> {
        // The network, if the variable asks for it: with the artifact missing or wrong the server does not start.
        let hybrid = match config.hybrid_model.as_deref() {
            None => None,
            Some(spec) => Some(Arc::new(
                crate::model::HybridModel::load(spec, config.hybrid_ceiling)
                    .map_err(|why| format!("GOA2_HYBRID_VALUE_MODEL did not load: {why}"))?,
            )),
        };
        let heroes = heroes().map_err(|e| format!("invalid embedded data: {}", text_pt(e)))?;
        let ready = heroes
            .iter()
            .filter(|h| HERO_STARS.iter().any(|(name, _)| *name == h.name))
            .filter(|h| hero_is_ready(h).unwrap_or(false))
            .map(|h| h.name.clone())
            .collect();
        let mut boards = Vec::new();
        for (name, _) in goa2::domain::board::BUILTIN_MAPS {
            boards.push((
                name.to_string(),
                Board::builtin(name)
                    .map_err(|e| format!("invalid embedded data: {}", text_pt(e)))?,
            ));
        }
        boards.sort_by(|a, b| a.0.cmp(&b.0));
        let inner = Self::scan_disk(&config);
        let jobs = Arc::new(tokio::sync::Semaphore::new(config.replay_jobs.max(1)));
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        let bot_permits = bots::permits(config.bot_searches.max(cpus));
        let search_permits = bots::permits(config.bot_searches);
        let create_limit = config.create_limit_per_hour;
        let drafts = Drafts::new(&config);
        let deflate = crate::socket::Deflate::new(config.ws_deflate_level);
        Ok(Arc::new(Registry {
            config,
            heroes: Arc::new(heroes),
            ready,
            boards,
            inner: Mutex::new(inner),
            admission: tokio::sync::Mutex::new(()),
            next_conn: AtomicU64::new(1),
            jobs,
            bot_permits,
            search_permits,
            hybrid,
            bake_gate: tokio::sync::Mutex::new(()),
            creation: Limiter::new(create_limit),
            drafts,
            deflate,
            verified: AtomicU64::new(0),
            unverified: AtomicU64::new(0),
        }))
    }

    /// The index of the games that are on disk (tokens and spectator token), all unloaded.
    /// The log is only read when someone accesses the game. A `meta.json` that cannot be read is warned about and
    /// skipped: never deleted.
    fn scan_disk(config: &Config) -> Inner {
        let mut inner = Inner::default();
        let Some(disk) = &config.store else {
            return inner;
        };
        for (path, meta) in store::read_metas(&disk.games) {
            let meta = match meta {
                Ok(m) => m,
                Err(e) => {
                    live::log(&format!("ignoring {}: {e}", path.display()));
                    continue;
                }
            };
            let id = meta.game_id.clone();
            let named =
                path.file_name().and_then(|n| n.to_str()) == Some(&format!("{id}.meta.json"));
            if !plausible_id(&id) || !named || !disk.log_path(&id).is_file() {
                live::log(&format!(
                    "ignoring {}: the id does not match or the game's log is missing",
                    path.display()
                ));
                continue;
            }
            let mut seats = Vec::new();
            for (token, hero) in &meta.player_tokens {
                let seat = hero
                    .as_str()
                    .and_then(|h| meta.heroes.iter().position(|id| id == h))
                    .and_then(|i| u8::try_from(i).ok());
                match seat {
                    Some(i) => seats.push((token.clone(), Seat::Hero(i))),
                    None => {
                        live::log(&format!(
                            "ignoring {}: token for a hero that does not exist",
                            path.display()
                        ));
                        seats.clear();
                        break;
                    }
                }
            }
            if seats.is_empty() {
                continue;
            }
            for (token, seat) in seats {
                inner.tokens.insert(token, (id.clone(), seat));
            }
            inner
                .tokens
                .insert(meta.spectator_token.clone(), (id.clone(), Seat::Spectator));
            inner.games.insert(
                id,
                Entry {
                    spectator_token: meta.spectator_token,
                    slot: Slot::Unloaded,
                },
            );
        }
        inner
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // What stayed inside the lock is only a map: another task's panic does not spoil it.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `GET /heroes`: the ready heroes, in the data's order. A beta hero (`is_playtest`) is not
    /// in the plan, so `include_playtest` does not change the list.
    pub fn hero_names(&self) -> &[String] {
        &self.ready
    }

    /// The heroes the draft draws (`routes_draft.py`, `start_draft`): the ready ones with 1 to
    /// `max_stars` stars, in registry order. A hero outside the table (0 stars) never enters.
    pub fn draft_heroes(&self, max_stars: u8) -> Vec<String> {
        self.ready
            .iter()
            .filter(|name| {
                let stars = HERO_STARS
                    .iter()
                    .find(|(n, _)| n == name)
                    .map_or(0, |(_, s)| *s);
                (1..=max_stars).contains(&stars)
            })
            .cloned()
            .collect()
    }

    /// `GET /heroes/metadata`: `(name, stars)` in the difficulty table's order.
    pub fn hero_metadata(&self) -> Vec<(&str, u8)> {
        let ready: HashSet<&str> = self.ready.iter().map(String::as_str).collect();
        let mut listed: Vec<(&str, u8)> = HERO_STARS
            .iter()
            .copied()
            .filter(|(name, _)| ready.contains(name))
            .collect();
        // Ready but outside the table: at the end, with 0 stars, like `get_hero_difficulty_stars`.
        listed.extend(
            self.ready
                .iter()
                .map(String::as_str)
                .filter(|n| !HERO_STARS.iter().any(|(s, _)| s == n))
                .map(|n| (n, 0)),
        );
        listed
    }

    /// `GET /drafts/maps`: the maps, in alphabetical order (Python's 6, one-lane and two-lane).
    pub fn map_names(&self) -> Vec<&str> {
        self.boards.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// The map exists: `POST /games` answers 404 if not.
    pub fn has_map(&self, name: &str) -> bool {
        self.boards.iter().any(|(n, _)| n == name)
    }

    /// The heroes of the embedded data (the replay viewer redoes games with them).
    pub fn heroes(&self) -> &[HeroDef] {
        &self.heroes
    }

    /// A copy of an embedded map's board.
    pub fn board(&self, name: &str) -> Option<Board> {
        self.boards
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.clone())
    }

    /// Runs a heavy replay job outside the runtime's tasks and any game, with one
    /// of the `GOA2_REPLAY_JOBS` permits (see `blocking`).
    pub async fn heavy<T, F>(&self, work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let _permit = Arc::clone(&self.jobs)
            .acquire_owned()
            .await
            .map_err(|e| e.to_string())?;
        Registry::blocking(work).await
    }

    /// On a separate thread (`spawn_blocking`) and inside `catch_unwind`: a panic becomes `Err` with
    /// the message, and the server and the games go on. Whoever calls limits how many run together
    /// (`heavy` with the permits; the bake with `bake_gate`).
    pub async fn blocking<T, F>(work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        match tokio::task::spawn_blocking(move || catch_unwind(AssertUnwindSafe(work))).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(payload)) => Err(live::panic_message(payload.as_ref())),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The number of the next connection.
    pub fn next_conn_id(&self) -> u64 {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }

    /// `registry.resolve_token`: which game and seat the token is for.
    pub fn resolve_token(&self, token: &str) -> Option<(String, Seat)> {
        self.lock().tokens.get(token).cloned()
    }

    /// A game's command queue; if it is only on disk, redoes from the log first (and, at the
    /// games cap, removes another from memory).
    pub async fn game(self: &Arc<Self>, game_id: &str) -> Result<mpsc::Sender<Cmd>, GameError> {
        if let Some(answer) = self.resident(game_id) {
            return answer;
        }
        let _gate = self.admission.lock().await;
        // Whoever went ahead may have loaded the game.
        if let Some(answer) = self.resident(game_id) {
            return answer;
        }
        self.load(game_id).await
    }

    /// The answer without waiting for anything, or `None` if the game needs to load. A closed queue belongs to
    /// a task that is leaving memory: counts as unloaded.
    fn resident(&self, game_id: &str) -> Option<Result<mpsc::Sender<Cmd>, GameError>> {
        match self.lock().games.get(game_id).map(|e| &e.slot) {
            None => Some(Err(GameError::NotFound)),
            Some(Slot::Live { commands, .. }) if !commands.is_closed() => {
                Some(Ok(commands.clone()))
            }
            Some(Slot::Broken(why)) => Some(Err(GameError::Unrecoverable(why.clone()))),
            Some(Slot::Live { .. } | Slot::Unloaded) => None,
        }
    }

    /// The game's spectator token.
    pub fn spectator_token(&self, game_id: &str) -> Option<String> {
        self.lock()
            .games
            .get(game_id)
            .map(|e| e.spectator_token.clone())
    }

    /// `GET /games/{id}/overrides/history`: the log read by the game task, with the labels from
    /// `seat`'s point of view.
    pub async fn history(
        self: &Arc<Self>,
        game_id: &str,
        seat: Seat,
    ) -> Result<Value, HistoryError> {
        for _ in 0..3 {
            let commands = self.game(game_id).await.map_err(HistoryError::Game)?;
            let (reply, answer) = oneshot::channel();
            if commands.send(Cmd::History { seat, reply }).await.is_err() {
                continue;
            }
            return match answer.await {
                Ok(Ok(body)) => Ok(body),
                Ok(Err(why)) => Err(HistoryError::Log(why)),
                Err(_) => continue,
            };
        }
        Err(HistoryError::Game(GameError::Busy))
    }

    /// Where the game is now and who is asking (`POST /games/{id}/bug-reports`); the game loads
    /// from the log if it was only on disk.
    pub async fn position(
        self: &Arc<Self>,
        game_id: &str,
        seat: Seat,
    ) -> Result<GamePosition, GameError> {
        for _ in 0..3 {
            let commands = self.game(game_id).await?;
            let (reply, answer) = oneshot::channel();
            if commands.send(Cmd::Position { seat, reply }).await.is_err() {
                continue;
            }
            if let Ok(position) = answer.await {
                return Ok(position);
            }
        }
        Err(GameError::Busy)
    }

    /// The hook a game calls when it ends (`verify_replay_in_background`): redoes the log
    /// on a replay thread and writes the verdict to the process log. `None` with
    /// `GOA2_VERIFY_REPLAYS=0` and outside a runtime (the tests that drive the game by hand).
    pub fn verifier(self: &Arc<Self>) -> Option<crate::verify::Hook> {
        if !self.config.verify_replays || self.config.store.is_none() {
            return None;
        }
        let registry = Arc::downgrade(self);
        Some(Arc::new(move |game_id: &str, path: PathBuf| {
            let (Some(registry), Ok(runtime)) =
                (registry.upgrade(), tokio::runtime::Handle::try_current())
            else {
                return;
            };
            let game_id = game_id.to_string();
            runtime.spawn(async move { registry.verify(game_id, path).await });
        }))
    }

    /// `verify_replay_in_background`: the log redone in full, the verdict in the process log.
    pub async fn verify(self: Arc<Self>, game_id: String, path: PathBuf) {
        let reg = Arc::clone(&self);
        let ran = self
            .heavy(move || crate::verify::verify_log(&path, |name| reg.board(name), &reg.heroes))
            .await;
        match ran {
            Ok(verdict) => {
                let (failed, line) = verdict.line(&game_id);
                if failed {
                    self.unverified.fetch_add(1, Ordering::Relaxed);
                    live::error(&line);
                } else {
                    live::info(&line);
                }
                self.verified.fetch_add(1, Ordering::Relaxed);
            }
            Err(why) => {
                self.unverified.fetch_add(1, Ordering::Relaxed);
                self.verified.fetch_add(1, Ordering::Relaxed);
                live::error(&format!(
                    "Replay verification errored for game {game_id}: {why}"
                ));
            }
        }
    }

    /// The task fell by a panic outside a command's transaction. With a log, the game comes back from disk
    /// on the next access; without a log, there is nowhere to come back from and it leaves the registry.
    fn crashed(&self, game_id: &str, generation: u64) {
        let mut inner = self.lock();
        let mine = matches!(
            inner.games.get(game_id).map(|e| &e.slot),
            Some(Slot::Live { generation: g, .. }) if *g == generation
        );
        if !mine {
            return;
        }
        if self.config.store.is_some() {
            if let Some(entry) = inner.games.get_mut(game_id) {
                entry.slot = Slot::Unloaded;
            }
        } else {
            inner.games.remove(game_id);
            inner.tokens.retain(|_, (g, _)| g != game_id);
        }
    }

    /// Starts a ready game's task and puts it in the index.
    fn spawn_game(self: &Arc<Self>, mut live: Live) -> mpsc::Sender<Cmd> {
        let (tx, rx) = mpsc::channel(self.config.command_queue);
        live = live.with_verify(self.verifier());
        if live.has_bots() {
            // The bots answer through the game's queue, without holding it open; the first command
            // tells them to mark "ready" and see whether any must play.
            live.bind_bots(tx.downgrade());
            let _ = tx.try_send(Cmd::Poke);
        }
        let id = live.id.clone();
        let stats = live.stats();
        let generation = {
            let mut inner = self.lock();
            inner.next_generation += 1;
            let generation = inner.next_generation;
            if let Some(entry) = inner.games.get_mut(&id) {
                entry.slot = Slot::Live {
                    commands: tx.clone(),
                    stats,
                    generation,
                };
            }
            generation
        };
        // If a game's task dies from a panic outside the command's transaction, only it falls: the
        // connections close and the other games do not even find out.
        let registry = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(e) = tokio::spawn(live::run(live, rx)).await {
                live::error(&format!("the task of game {id} died: {e}"));
                registry.crashed(&id, generation);
            }
        });
        tx
    }

    /// Redoes the game from disk and starts the task. Called with the `admission` door in hand.
    async fn load(self: &Arc<Self>, game_id: &str) -> Result<mpsc::Sender<Cmd>, GameError> {
        if self.config.store.is_none() {
            return Err(GameError::NotFound);
        }
        self.make_room().await?;
        let me = Arc::clone(self);
        let id = game_id.to_string();
        // Redoing is CPU and disk: outside the runtime's tasks. A panic in the middle does not get past here.
        let built = tokio::task::spawn_blocking(move || {
            catch_unwind(AssertUnwindSafe(|| me.build_live(&id)))
        })
        .await;
        let outcome = match built {
            Ok(Ok(result)) => result,
            Ok(Err(payload)) => Err(format!(
                "internal error while rebuilding the game: {}",
                live::panic_message(payload.as_ref())
            )),
            Err(e) => Err(format!("internal error while rebuilding the game: {e}")),
        };
        match outcome {
            Ok(live) => Ok(self.spawn_game(live)),
            Err(why) => {
                live::error(&format!(
                    "game {game_id} cannot be redone from the log: {why}"
                ));
                if let Some(entry) = self.lock().games.get_mut(game_id) {
                    entry.slot = Slot::Broken(why.clone());
                }
                Err(GameError::Unrecoverable(why))
            }
        }
    }

    /// The game's bots: the declarations, the process's slots and the search workers.
    fn bot_side(&self, game: &Game, game_id: &str, bots: &[(u8, BotSpec)]) -> BotSide {
        BotSide::with_specs(
            game,
            game_id,
            bots,
            self.config.bot_pace,
            Arc::clone(&self.bot_permits),
        )
        .with_search(
            Arc::clone(&self.search_permits),
            self.config.bot_queue_timeout,
            self.config.search_workers,
        )
        .with_model(self.hybrid.clone())
    }

    /// The heavy part of the return: reads `meta.json` and the log, cuts a half line at the end and redoes
    /// the game decision by decision (`goa2::engine::replay`).
    fn build_live(&self, game_id: &str) -> Result<Live, String> {
        let disk = self.config.store.as_ref().ok_or("the replay log is off")?;
        let meta = Meta::read(&disk.meta_path(game_id))
            .map_err(|e| format!("cannot read the game metadata: {e}"))?;
        let path = disk.log_path(game_id);
        let log = store::read_log(&path)?;
        if log.valid_len < log.file_len {
            // A crash in the middle of a write: the half line goes away, and the game returns to the last
            // whole move.
            store::truncate_log(&path, log.valid_len)
                .map_err(|e| format!("cannot trim the replay log: {e}"))?;
            live::log(&format!(
                "game {game_id}: half-written line at the end of the log discarded ({} bytes)",
                log.file_len - log.valid_len
            ));
        }
        let board = self
            .boards
            .iter()
            .find(|(n, _)| *n == log.setup.map)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| format!("map '{}' does not exist on this server", log.setup.map))?;
        // The bots come back as they were declared; each one's generator restarts from the seed.
        let declared: Vec<(String, BotSpec)> = meta
            .bot_specs
            .iter()
            .filter_map(|(hero, spec)| Some((hero.clone(), BotSpec::from_json(spec)?)))
            .filter(|(_, spec)| spec.unsupported().is_none())
            .collect();
        // The bot-only offer filter is on for the bots' seats from the first decision of the replay, so the
        // question that is open when the game comes back is the one the bot is owed.
        let offer_filter = replay::seat_mask(&log.setup, &self.heroes, |id| {
            declared.iter().any(|(bot, _)| bot == id)
        });
        let human_offer_filter = if self.config.human_offer_filter {
            replay::seat_mask(&log.setup, &self.heroes, |id| {
                !declared.iter().any(|(bot, _)| bot == id)
            })
        } else {
            0
        };
        let seats = BotSeats {
            tracks_reveals: declared.iter().any(|(_, s)| s.kind != BotKind::Random),
            offer_filter,
            human_offer_filter,
        };
        let mut replayed = replay::restore_tracking(
            &log.setup,
            &log.decisions,
            board,
            &self.heroes,
            meta.options(),
            seats,
        )
        .map_err(|e| e.to_string())?;
        // The pending position swap requests are not in the log: they come back from `meta.json`.
        if let Some(swaps) = &meta.swaps {
            replayed
                .session
                .restore_swaps(&replayed.st, swaps.issued, swaps.requests());
        }
        let ids: Vec<&String> = replayed.game.heroes.iter().map(|h| &h.id).collect();
        if ids.len() != meta.heroes.len() || ids.iter().zip(&meta.heroes).any(|(a, b)| *a != b) {
            return Err("the heroes in the game metadata do not match the replay log".into());
        }
        let bots: Vec<(u8, BotSpec)> = replayed
            .game
            .heroes
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let spec = declared.iter().find(|(id, _)| *id == h.id)?;
                Some((i as u8, spec.1.clone()))
            })
            .collect();
        let bot_side = (!bots.is_empty()).then(|| self.bot_side(&replayed.game, game_id, &bots));
        let decisions = log.decisions.len();
        let hero_names = meta.hero_names.clone();
        let tokens: Vec<(String, String)> = meta
            .player_tokens
            .iter()
            .filter_map(|(token, hero)| Some((hero.as_str()?.to_string(), token.clone())))
            .collect();
        let saved_clock = meta.clock.as_ref().and_then(Clock::from_json);
        let time_control = log.setup.time_control.clone();
        let gamelog = GameLog::new(
            disk,
            meta,
            log.setup,
            Arc::clone(&self.heroes),
            decisions,
            self.config.max_log_records,
        );
        let mut live = Live::resumed(
            game_id.to_string(),
            replayed.game,
            replayed.st,
            replayed.session,
            hero_names,
            self.config.max_spectators,
        )
        .with_log(gamelog)
        .with_player_tokens(tokens)
        .with_override_timeout(self.config.override_timeout);
        if let Some(side) = bot_side {
            live = live.with_bots(side);
        }
        if let Some(config) = time_control {
            if saved_clock.is_none() {
                live::log(&format!(
                    "game {game_id}: the clock was not on disk; it restarts waiting for the players"
                ));
            }
            live = live.with_clock(config, saved_clock);
            // Idle time (server down, game out of memory) is not charged.
            live.resume_clock();
        }
        if let Some(text) = &self.config.text_log {
            live = live.with_text_log(TextLog::open(text, game_id));
        }
        Ok(live)
    }

    /// Is there room for one more game in memory? At the cap, the idlest one without a connection leaves
    /// (needs a log: without it there would be no way to come back). Called with the `admission` door in hand.
    async fn make_room(&self) -> Result<(), GameError> {
        let Some(max) = self.config.max_games else {
            return Ok(());
        };
        loop {
            // (id, queue, generation, idle for how long); `None` if there is an open connection.
            let resident: Vec<(String, mpsc::Sender<Cmd>, u64, Option<Duration>)> = {
                let inner = self.lock();
                inner
                    .games
                    .iter()
                    .filter_map(|(id, e)| match &e.slot {
                        Slot::Live {
                            commands,
                            stats,
                            generation,
                        } if !commands.is_closed() => {
                            let idle = (stats.connections() == 0).then(|| stats.idle());
                            Some((id.clone(), commands.clone(), *generation, idle))
                        }
                        _ => None,
                    })
                    .collect()
            };
            if resident.len() < max {
                return Ok(());
            }
            if self.config.store.is_none() {
                return Err(GameError::Busy);
            }
            // Only those without a connection, the idlest first.
            let mut idle: Vec<_> = resident
                .into_iter()
                .filter_map(|(id, commands, generation, idle)| {
                    idle.map(|idle| (id, commands, generation, idle))
                })
                .collect();
            idle.sort_by_key(|a| std::cmp::Reverse(a.3));
            let mut freed = false;
            for (id, commands, generation, _) in idle.into_iter().take(EVICT_TRIES) {
                if self.evict(&id, &commands, generation).await {
                    freed = true;
                    break;
                }
            }
            if !freed {
                return Err(GameError::Busy);
            }
        }
    }

    /// Asks the task to leave memory. `true` if it left (the game becomes unloaded).
    async fn evict(&self, game_id: &str, commands: &mpsc::Sender<Cmd>, generation: u64) -> bool {
        let (reply, answer) = oneshot::channel();
        match commands.try_send(Cmd::Evict(reply)) {
            Ok(()) => {}
            // The queue is full: the game is busy, not the candidate.
            Err(mpsc::error::TrySendError::Full(_)) => return false,
            // The task has already left.
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
        let gone = match tokio::time::timeout(EVICT_WAIT, answer).await {
            Ok(Ok(accepted)) => accepted,
            Ok(Err(_)) => commands.is_closed(),
            Err(_) => false,
        };
        if gone {
            let mut inner = self.lock();
            if let Some(entry) = inner.games.get_mut(game_id)
                && matches!(&entry.slot, Slot::Live { generation: g, .. } if *g == generation)
            {
                entry.slot = Slot::Unloaded;
            }
        }
        gone
    }

    /// `POST /games`: creates the game and puts its task on the air. Must run inside a tokio
    /// runtime.
    pub async fn create(self: &Arc<Self>, new: NewGame) -> Result<Created, CreateError> {
        self.create_with(new, None).await
    }

    /// `create`, for the game of a draft (`drafted`): inside it, the team that won the draft draw
    /// (Python's `tie_breaker_team`), or `None` for a dealt mode, which has no draw, so the coin comes
    /// from the seed. The log header of a draft's game names the coin either way, as Python's does.
    pub async fn create_with(
        self: &Arc<Self>,
        new: NewGame,
        drafted: Option<Option<Team>>,
    ) -> Result<Created, CreateError> {
        let board = self
            .boards
            .iter()
            .find(|(n, _)| *n == new.map_name)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| CreateError::UnknownMap(new.map_name.clone()))?;

        // Hero by hero, reds then blues, like Python's `create_game`.
        let mut seen: HashSet<&str> = HashSet::new();
        for name in new.red.iter().chain(&new.blue) {
            let def = self
                .heroes
                .iter()
                .find(|h| h.name == *name)
                .ok_or_else(|| {
                    CreateError::Invalid(format!("Hero '{name}' not found in registry."))
                })?;
            if !seen.insert(def.id.as_str()) {
                return Err(CreateError::Invalid(format!(
                    "ID Collision: Entity with ID {} already exists!",
                    def.id
                )));
            }
            if !self.ready.contains(name) {
                return Err(CreateError::Invalid(format!(
                    "Hero '{name}' is not playable on this server yet"
                )));
            }
        }

        let seed = match self.config.test_seed {
            Some(seed) => seed,
            None => ids::uuid4().map_err(CreateError::internal)?,
        };
        let red: Vec<&str> = new.red.iter().map(String::as_str).collect();
        let blue: Vec<&str> = new.blue.iter().map(String::as_str).collect();
        let (mut game, mut st) = create_game(board, &self.heroes, &red, &blue, new.game_type, seed)
            .map_err(|e| CreateError::Invalid(e.to_string()))?;
        game.cheats_enabled = new.cheats_enabled;
        if let Some(Some(team)) = drafted {
            st.tie_breaker = team;
        }
        st.events = Events::on();

        // `bots`: the hero must be at the table (the text and the order are those of Python's `create_game`,
        // after `GameSetup.create_game`), and the type must be one this server plays.
        let bot_specs: BTreeMap<String, BotSpec> = new.bots.iter().cloned().collect();
        let unknown: Vec<String> = bot_specs
            .keys()
            .filter(|id| !game.heroes.iter().any(|h| h.id == **id))
            .map(|id| py_repr(id))
            .collect();
        if !unknown.is_empty() {
            return Err(CreateError::Invalid(format!(
                "bot_specs references hero(s) not in the game roster: [{}]",
                unknown.join(", ")
            )));
        }
        if let Some((id, what, spec)) = bot_specs
            .iter()
            .find_map(|(id, s)| s.unsupported().map(|what| (id, what, s)))
        {
            return Err(CreateError::Invalid(format!(
                "Bot kind '{}' (hero '{id}') asks for {what}, which this server does not play yet",
                spec.kind.name()
            )));
        }
        let bots: Vec<(u8, BotSpec)> = game
            .heroes
            .iter()
            .enumerate()
            .filter_map(|(i, h)| Some((i as u8, bot_specs.get(&h.id)?.clone())))
            .collect();
        // The real bot reads the publicly revealed cards: the game keeps them from the start.
        game.tracks_reveals = bots.iter().any(|(_, s)| s.kind != BotKind::Random);
        // The bot-only offer filter: on for the bots' seats, never for a human's. `GOA2_HUMAN_OFFER_FILTER`
        // marks, for the human seats, the options it would hide (off by default: production's questions).
        game.set_offer_filter(bots.iter().map(|(i, _)| *i));
        if self.config.human_offer_filter {
            let seats = game.heroes.len() as u8;
            game.set_human_offer_filter((0..seats).filter(|i| !bots.iter().any(|(b, _)| b == i)));
        }

        // `{hero name: player name}` to `{hero_id: name}`: a hero name that is not in the
        // game is discarded, and a long name is cut to 20 characters.
        let mut hero_names = Map::new();
        for (hero_name, display) in &new.player_names {
            let Some(g) = game.heroes.iter().find(|g| g.name == *hero_name) else {
                continue;
            };
            let cleaned: String = display.trim().chars().take(20).collect();
            if !cleaned.is_empty() {
                hero_names.insert(g.id.clone(), Value::String(cleaned));
            }
        }

        let mut player_tokens = Vec::with_capacity(game.heroes.len());
        for h in &game.heroes {
            let token = ids::uuid4().map_err(CreateError::internal)?;
            player_tokens.push((h.id.clone(), ids::hex(token)));
        }
        let spectator_token = ids::hex(ids::uuid4().map_err(CreateError::internal)?);

        // One creation at a time gets past here (the same door as a game's return).
        let _gate = self.admission.lock().await;
        self.make_room().await.map_err(|_| CreateError::Full)?;
        // The `game_id` is the first 12 digits of the seed, as in Python; with a test seed (the same in
        // every game) it comes out drawn.
        let taken = |id: &str| {
            self.lock().games.contains_key(id)
                || self
                    .config
                    .store
                    .as_ref()
                    .is_some_and(|d| d.log_path(id).exists())
        };
        let mut game_id = ids::hex(seed)[..12].to_string();
        while self.config.test_seed.is_some() && taken(&game_id) {
            game_id = ids::hex(ids::uuid4().map_err(CreateError::internal)?)[..12].to_string();
        }
        if taken(&game_id) {
            return Err(CreateError::Invalid("game id already in use".into()));
        }

        let options = GameOptions {
            undo: self.config.undo,
        };
        let gamelog = match &self.config.store {
            None => None,
            Some(disk) => {
                let setup = Setup {
                    map: new.map_name.clone(),
                    red: new.red.clone(),
                    blue: new.blue.clone(),
                    game_type: new.game_type,
                    cheats: new.cheats_enabled,
                    seed,
                    // The draft's coin; without a draft it comes from the seed and the header carries `null` (like Python).
                    tie_breaker: drafted.map(|_| st.tie_breaker),
                    rules_version: RULES_VERSION,
                    time_control: new.time_control.clone(),
                };
                let created_at = store::now_secs();
                let meta = Meta {
                    version: 1,
                    game_id: game_id.clone(),
                    heroes: game.heroes.iter().map(|h| h.id.clone()).collect(),
                    player_tokens: player_tokens
                        .iter()
                        .map(|(hero, token)| (token.clone(), Value::String(hero.clone())))
                        .collect(),
                    spectator_token: spectator_token.clone(),
                    hero_names: hero_names.clone(),
                    created_at,
                    joined: false,
                    undo: options.undo,
                    swaps: None,
                    clock: None,
                    bot_specs: bot_specs
                        .iter()
                        .map(|(id, spec)| (id.clone(), spec.to_json()))
                        .collect(),
                };
                let header = store::setup_line(&game_id, &setup, &hero_names, created_at)
                    .map_err(CreateError::internal)?;
                // The log first: without it `meta.json` points to nothing. A full disk or a folder without
                // permission does not stop the game (Python's save fails silently and the creation
                // answers 201): it is born only in memory, and the header and the `meta.json` wait for the
                // first write that succeeds (`GameLog::unwritten`).
                match store::create_log(&disk.log_path(&game_id), &header)
                    .and_then(|()| meta.write(&disk.meta_path(&game_id)))
                {
                    Ok(()) => Some(GameLog::new(
                        disk,
                        meta,
                        setup,
                        Arc::clone(&self.heroes),
                        0,
                        self.config.max_log_records,
                    )),
                    Err(e) => {
                        let _ = std::fs::remove_file(disk.log_path(&game_id));
                        crate::live::error(&format!(
                            "game {game_id}: could not write to disk: {e}; the game goes on only in memory until the disk comes back"
                        ));
                        Some(GameLog::unwritten(
                            disk,
                            meta,
                            setup,
                            Arc::clone(&self.heroes),
                            self.config.max_log_records,
                            header,
                        ))
                    }
                }
            }
        };

        {
            let mut inner = self.lock();
            for (i, (_, token)) in player_tokens.iter().enumerate() {
                inner
                    .tokens
                    .insert(token.clone(), (game_id.clone(), Seat::Hero(i as u8)));
            }
            inner
                .tokens
                .insert(spectator_token.clone(), (game_id.clone(), Seat::Spectator));
            inner.games.insert(
                game_id.clone(),
                Entry {
                    spectator_token: spectator_token.clone(),
                    slot: Slot::Unloaded,
                },
            );
        }

        let session = Session::new(&game, &st, options);
        let bot_side = (!bots.is_empty()).then(|| self.bot_side(&game, &game_id, &bots));
        let mut live = Live::resumed(
            game_id.clone(),
            game,
            st,
            session,
            hero_names,
            self.config.max_spectators,
        )
        .with_player_tokens(
            player_tokens
                .iter()
                .map(|(hero, token)| (hero.clone(), token.clone()))
                .collect(),
        )
        .with_override_timeout(self.config.override_timeout);
        if let Some(gamelog) = gamelog {
            live = live.with_log(gamelog);
        }
        if let Some(side) = bot_side {
            live = live.with_bots(side);
        }
        if let Some(config) = new.time_control {
            live = live.with_clock(config, None);
        }
        if let Some(text) = &self.config.text_log {
            let mut log = TextLog::open(text, &game_id);
            log.game_created(&new.red, &new.blue, &new.map_name);
            log.flush();
            live = live.with_text_log(log);
        }
        self.spawn_game(live);
        Ok(Created {
            game_id,
            player_tokens,
            spectator_token,
        })
    }
}

/// How long a game nobody opened waits before being deleted (`UNJOINED_GAME_TTL_SECONDS`).
pub const UNJOINED_TTL: Duration = Duration::from_secs(24 * 3600);
/// How often the cleanup runs (in Python: 5 min for the unopened ones, 1 h for the rest).
pub const SWEEP_EVERY: Duration = Duration::from_secs(300);

/// What a cleanup did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Games with no move for longer than `GOA2_GAME_TTL_DAYS`: the tokens stopped being valid and the
    /// `meta.json` was deleted (the log stays as a replay).
    pub stale: usize,
    /// Games no player opened in 24 h: `meta.json` and log deleted (the log stays if there is an
    /// open bug report or shared link).
    pub unjoined: usize,
    /// Replay logs with no write for longer than `GOA2_REPLAY_TTL_DAYS`.
    pub replays: usize,
    /// Finished games idle for an hour that left memory (they come back from the log).
    pub unloaded: usize,
}

/// Seconds since 1970 of a file instant.
fn secs_of(time: std::time::SystemTime) -> f64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn mtime(path: &std::path::Path) -> Option<f64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .map(secs_of)
}

/// What the cleanup sees of a game in the index.
struct Seen {
    id: String,
    connections: usize,
    finished: bool,
    idle: Duration,
    /// The queue and the generation, only for the loaded ones (to ask for the exit from memory).
    live: Option<(mpsc::Sender<Cmd>, u64)>,
}

impl Registry {
    /// The disk cleanup, on the wall clock. See `sweep_at`.
    pub async fn sweep(self: &Arc<Self>) -> Swept {
        self.sweep_at(store::now_secs()).await
    }

    /// The cleanup (Python's `cleanup_stale_games`, `expire_unjoined_games`, `unload_idle_finished_games` and
    /// `cleanup_old_replays`), with the time given in seconds since 1970:
    ///
    /// 1. game with no move (the time of the log file and of `meta.json`) for longer than
    ///    `game_ttl`: leaves the index and loses its `meta.json`; joining, watching and reconnecting do not count;
    /// 2. game that no player opened in 24 h, with no connection and no move: leaves the index
    ///    and loses its `meta.json` and log (the log stays if it is held by an open report or link);
    /// 3. replay log with no write for longer than `replay_ttl`, of a game that no longer exists and that is not
    ///    held by an open report or link;
    /// 4. game finished and idle for an hour: leaves memory (the log brings it back).
    ///
    /// Everything that touches a file runs outside the runtime's tasks. Without a log (`store: None`) there is nothing
    /// to clean.
    pub async fn sweep_at(self: &Arc<Self>, now: f64) -> Swept {
        let Some(disk) = self.config.store.clone() else {
            return Swept::default();
        };
        // The same door for loading and unloading games: no return runs together with the cleanup.
        let _gate = self.admission.lock().await;
        let seen: Vec<Seen> = self
            .lock()
            .games
            .iter()
            .map(|(id, entry)| match &entry.slot {
                Slot::Live {
                    commands,
                    stats,
                    generation,
                } => Seen {
                    id: id.clone(),
                    connections: stats.connections(),
                    finished: stats.finished(),
                    idle: stats.idle(),
                    live: (!commands.is_closed()).then(|| (commands.clone(), *generation)),
                },
                _ => Seen {
                    id: id.clone(),
                    connections: 0,
                    finished: false,
                    idle: Duration::ZERO,
                    live: None,
                },
            })
            .collect();

        let (game_ttl, replay_ttl) = (self.config.game_ttl, self.config.replay_ttl);
        let pinned = self.pinned_games();
        let ids: Vec<(String, usize, bool)> = seen
            .iter()
            .map(|s| (s.id.clone(), s.connections, s.finished))
            .collect();
        let disk_for_scan = disk.clone();
        let scanned = Registry::blocking(move || {
            let mut stale = Vec::new();
            let mut unjoined = Vec::new();
            for (id, connections, finished) in ids {
                let meta_path = disk_for_scan.meta_path(&id);
                let log_path = disk_for_scan.log_path(&id);
                let last = match (mtime(&meta_path), mtime(&log_path)) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    _ => None,
                };
                // Python's 5-minute loop (the game nobody opened) runs before the 1-hour one
                // (the age): one that is both leaves as unopened, and the log goes with it.
                if let Ok(meta) = Meta::read(&meta_path)
                    && !meta.joined
                    && connections == 0
                    && !finished
                    && meta.created_at <= now - UNJOINED_TTL.as_secs_f64()
                    // A move in the log proves someone played: then the game is not "unopened".
                    && store::read_log(&log_path).is_ok_and(|log| log.decisions.is_empty())
                {
                    unjoined.push(id);
                    continue;
                }
                // Without a file it is without a game (Python also drops the game with no save).
                if last.is_none_or(|t| game_ttl.is_some_and(|ttl| now - t > ttl.as_secs_f64())) {
                    stale.push(id);
                }
            }
            (stale, unjoined)
        })
        .await;
        let (stale, unjoined) = match scanned {
            Ok(found) => found,
            Err(why) => {
                live::error(&format!("cleanup: could not sweep the disk: {why}"));
                return Swept::default();
            }
        };

        // First the index (the tokens stop being valid), then the files.
        let gone: HashSet<String> = stale.iter().chain(&unjoined).cloned().collect();
        if !gone.is_empty() {
            let mut inner = self.lock();
            inner.games.retain(|id, _| !gone.contains(id));
            inner.tokens.retain(|_, (game, _)| !gone.contains(game));
        }
        let remaining: HashSet<String> = self.lock().games.keys().cloned().collect();
        let (stale_n, unjoined_n) = (stale.len(), unjoined.len());
        let text_log = self.config.text_log.clone();
        let deleted = Registry::blocking(move || {
            // The text log leaves with the game (Python deletes it on restart, as an orphan).
            for id in stale.iter().chain(&unjoined) {
                if let Some(text) = &text_log {
                    text.delete(id);
                }
            }
            for id in &stale {
                if let Err(e) = std::fs::remove_file(disk.meta_path(id))
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    live::log(&format!(
                        "cleanup: {id}: could not delete the meta.json: {e}"
                    ));
                }
            }
            for id in &unjoined {
                let _ = std::fs::remove_file(disk.meta_path(id));
                if !pinned.contains(id) {
                    let _ = std::fs::remove_file(disk.log_path(id));
                }
            }
            // Expired replays: by write time, except those of games that still exist and those
            // held by an open report or link.
            let mut replays = 0;
            if let Some(ttl) = replay_ttl
                && let Ok(entries) = std::fs::read_dir(&disk.replays)
            {
                for entry in entries.filter_map(Result::ok) {
                    let path = entry.path();
                    let Some(id) = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|n| n.strip_suffix(".jsonl"))
                    else {
                        continue;
                    };
                    if pinned.contains(id) || remaining.contains(id) {
                        continue;
                    }
                    if mtime(&path).is_some_and(|t| now - t > ttl.as_secs_f64())
                        && std::fs::remove_file(&path).is_ok()
                    {
                        replays += 1;
                    }
                }
            }
            replays
        })
        .await
        .unwrap_or_else(|why| {
            live::error(&format!("cleanup: could not delete the files: {why}"));
            0
        });

        // The finished and idle ones leave memory.
        let mut unloaded = 0;
        for seen in seen {
            if gone.contains(&seen.id)
                || !seen.finished
                || seen.connections > 0
                || seen.idle < self.config.finished_idle
            {
                continue;
            }
            if let Some((commands, generation)) = &seen.live
                && self.evict(&seen.id, commands, *generation).await
            {
                unloaded += 1;
            }
        }
        let swept = Swept {
            stale: stale_n,
            unjoined: unjoined_n,
            replays: deleted,
            unloaded,
        };
        if swept != Swept::default() {
            live::info(&format!("limpeza: {swept:?}"));
        }
        swept
    }

    /// The held games: with an open bug report or shared link (Python's `open_report_game_ids`
    /// and `shared_game_ids`). Their log is not deleted.
    fn pinned_games(&self) -> HashSet<String> {
        let mut pinned = HashSet::new();
        if let Some(dir) = &self.config.bug_report_dir {
            pinned.extend(
                crate::bugs::list(dir, None)
                    .into_iter()
                    .filter(|r| r.status == "open")
                    .map(|r| r.game_id),
            );
        }
        if let Some(root) = &self.config.share_dir {
            pinned.extend(
                crate::shares::list(root)
                    .iter()
                    .filter_map(|s| s["game_id"].as_str().map(str::to_string)),
            );
        }
        pinned
    }

    /// The periodic cleanup, in a single task. A panic in one round does not take down the next.
    pub fn spawn_sweeper(self: &Arc<Self>, every: Duration) -> tokio::task::JoinHandle<()> {
        let registry = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let round = Arc::clone(&registry);
                // Expired drafts leave memory (the computation is short and does not touch the disk).
                registry.drafts.sweep(store::now_secs());
                if let Err(e) = tokio::spawn(async move { round.sweep().await }).await {
                    live::error(&format!("cleanup: the pass died: {e}"));
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_game(red: &str, blue: &str) -> NewGame {
        NewGame {
            map_name: "forgotten_island".into(),
            red: vec![red.into()],
            blue: vec![blue.into()],
            game_type: GameType::Long,
            cheats_enabled: false,
            player_names: vec![("Arien".into(), "  Maria da Silva Sauro Pereira  ".into())],
            time_control: None,
            bots: Vec::new(),
        }
    }

    #[test]
    fn star_table_names_match_the_hero_data() {
        let all = heroes().expect("embedded data");
        for (name, stars) in HERO_STARS {
            assert!(
                all.iter().any(|h| h.name == name),
                "{name} is not in the data"
            );
            assert!((1..=4).contains(&stars));
        }
        let outside: Vec<&str> = all
            .iter()
            .map(|h| h.name.as_str())
            .filter(|n| !HERO_STARS.iter().any(|(s, _)| s == n))
            .collect();
        assert_eq!(
            outside,
            ["Knight", "Rogue"],
            "a new hero needs a row in the table"
        );
    }

    #[test]
    fn metadata_lists_only_ready_heroes_in_table_order() {
        let reg = Registry::new(Config::default()).expect("registry");
        let meta = reg.hero_metadata();
        assert_eq!(meta.len(), reg.hero_names().len());
        let order: Vec<usize> = meta
            .iter()
            .map(|(n, _)| HERO_STARS.iter().position(|(s, _)| s == n).unwrap())
            .collect();
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "out of the table order: {meta:?}"
        );
        assert!(meta.iter().all(|(n, _)| *n != "Cordelia"));
    }

    #[test]
    fn maps_are_sorted_and_include_the_two_lane_ones() {
        let reg = Registry::new(Config::default()).expect("registry");
        let maps = reg.map_names();
        assert!(maps.windows(2).all(|w| w[0] < w[1]));
        // Python's list: the `.json` files of the maps directory, in order.
        assert_eq!(
            maps,
            [
                "across_the_river",
                "forgotten_island",
                "magma_and_ice",
                "narrow_passages",
                "vexing_cliffs",
                "vexing_cliffs_v2"
            ]
        );
    }

    /// The cleanup releases from memory the finished and idle game (and only it): the one that still has a connection,
    /// the one that did not finish and the one idle for less than the limit stay.
    #[tokio::test]
    async fn the_sweep_unloads_only_finished_games_with_nobody_connected() {
        let config = Config {
            store: Some(crate::store::Store {
                replays: std::env::temp_dir().join(format!("goa2-sweep-r-{}", std::process::id())),
                games: std::env::temp_dir().join(format!("goa2-sweep-g-{}", std::process::id())),
            }),
            finished_idle: Duration::ZERO,
            test_seed: Some(3),
            ..Config::default()
        };
        let dirs = config.store.clone().expect("store");
        let reg = Registry::new(config).expect("registry");
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(
                reg.create(new_game("Arien", "Brogan"))
                    .await
                    .expect("create")
                    .game_id,
            );
        }
        let stats = |id: &str| match &reg.lock().games[id].slot {
            Slot::Live { stats, .. } => Arc::clone(stats),
            _ => panic!("the game should be in memory"),
        };
        // Finished and with no connection; finished with a connection; not finished.
        stats(&ids[0]).touch(0, true);
        stats(&ids[1]).touch(1, true);
        stats(&ids[2]).touch(0, false);
        assert_eq!(reg.sweep().await.unloaded, 1);
        let slots: Vec<bool> = ids
            .iter()
            .map(|id| matches!(reg.lock().games[id].slot, Slot::Unloaded))
            .collect();
        assert_eq!(slots, [true, false, false]);
        // Whoever was released comes back from the log on the next access.
        assert!(reg.game(&ids[0]).await.is_ok());
        // With the default limit (1 h), a just-finished game stays.
        let slow = Registry::new(Config {
            store: Some(dirs.clone()),
            ..Config::default()
        })
        .expect("registry");
        let id = slow
            .create(new_game("Arien", "Brogan"))
            .await
            .expect("create")
            .game_id;
        if let Slot::Live { stats, .. } = &slow.lock().games[&id].slot {
            stats.touch(0, true);
        }
        assert_eq!(slow.sweep().await.unloaded, 0);
        let _ = std::fs::remove_dir_all(&dirs.replays);
        let _ = std::fs::remove_dir_all(&dirs.games);
    }

    #[tokio::test]
    async fn creation_validates_and_respects_the_game_ceiling() {
        let config = Config {
            max_games: Some(1),
            test_seed: Some(7),
            ..Config::default()
        };
        let reg = Registry::new(config).expect("registry");
        let bad_map = NewGame {
            map_name: "nao_existe".into(),
            ..new_game("Arien", "Brogan")
        };
        assert_eq!(
            reg.create(bad_map).await.err(),
            Some(CreateError::UnknownMap("nao_existe".into()))
        );
        assert!(matches!(
            reg.create(new_game("Arien", "Arien")).await,
            Err(CreateError::Invalid(m)) if m.contains("ID Collision")
        ));
        // Beta hero: exists in Python but is not ported until it is officially released.
        assert!(matches!(
            reg.create(new_game("Arien", "Cordelia")).await,
            Err(CreateError::Invalid(m)) if m.contains("not playable")
        ));
        let created = reg
            .create(new_game("Arien", "Brogan"))
            .await
            .expect("create");
        assert_eq!(created.player_tokens.len(), 2);
        assert_eq!(
            reg.resolve_token(&created.spectator_token),
            Some((created.game_id.clone(), Seat::Spectator))
        );
        assert_eq!(
            reg.create(new_game("Arien", "Brogan")).await.err(),
            Some(CreateError::Full)
        );
    }

    /// The two-lane maps exist for 4 versus 4 and 5 versus 5: creation accepts them.
    #[tokio::test]
    async fn two_lane_maps_take_four_and_five_heroes_a_side() {
        let reg = Registry::new(Config::default()).expect("registry");
        let team = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let big = |map: &str, red: &[&str], blue: &[&str]| NewGame {
            map_name: map.into(),
            red: team(red),
            blue: team(blue),
            ..new_game("Arien", "Brogan")
        };
        let five = reg
            .create(big(
                "magma_and_ice",
                &["Arien", "Wuk", "Tali", "Dodger", "Swift"],
                &["Brogan", "Mortimer", "Hanu", "Ignatia", "Emmitt"],
            ))
            .await
            .expect("5 versus 5 on Magma and Ice");
        assert_eq!(five.player_tokens.len(), 10);
        let four = reg
            .create(big(
                "across_the_river",
                &["Rowenna", "Misa", "Garrus", "Bain"],
                &["Tigerclaw", "Silverarrow", "Snorri", "Ursafar"],
            ))
            .await
            .expect("4 versus 4 on Across the River");
        assert_eq!(four.player_tokens.len(), 8);
    }
}
