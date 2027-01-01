//! The process configuration, read from environment variables.
//!
//! The product caps (games in memory, spectators) are born **off**; those that protect
//! memory against a defective client (frame size, queues, messages per second)
//! are born on with slack. All change by variable (Jonathan's decision 5, 2026-12-07).

use crate::cors::Cors;
use crate::logging::Level;
use crate::store::Store;
use crate::textlog::{self, TextLogConfig};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Product cap: `None` is off.
pub type Cap = Option<usize>;

/// Who can use the admin routes (`/replays`, `/shares`, `/bug-reports`), which show
/// everyone's hands and face-down cards (`server/admin.py`). Without either of the two variables the
/// routes do not even exist (404), and the omniscient view is out of reach.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Admin {
    /// The routes are not registered (the default).
    Off,
    /// `GOA2_REPLAY_API` on (development): no authentication.
    Open,
    /// `GOA2_ADMIN_TOKEN`: `Authorization: Bearer <token>` on every request.
    Token(String),
}

#[derive(Clone, Debug)]
pub struct Config {
    /// `GOA2_HOST` and `GOA2_PORT` (default `0.0.0.0:8000`).
    pub bind: SocketAddr,
    /// `GOA2_MAX_GAMES`: games in memory at the same time. Off. When full, the game idle for the
    /// longest and with no connection leaves memory and comes back from the log on the next access; if none can
    /// leave (all with a connection, or without a log), creation gets 503 and a game's return, 1013.
    pub max_games: Cap,
    /// `GOA2_MAX_SPECTATORS`: spectators per game. Off. When full, the WebSocket closes with
    /// 1013 (try again later).
    pub max_spectators: Cap,
    /// `GOA2_MAX_MESSAGE_BYTES`: size of a received message. Default 64 KiB; above it, 1009.
    pub max_message_bytes: usize,
    /// `GOA2_OUT_QUEUE`: messages awaiting sending per connection. Default 16; when full, the slow
    /// connection is closed (1013) and the frontend reconnects and receives the whole state. A full
    /// table acting at once is eleven messages to a seat (ten views and its own result).
    pub out_queue: usize,
    /// `GOA2_COMMAND_QUEUE`: commands waiting in the game task. Default 64; when full, the author
    /// gets `ERROR`.
    pub command_queue: usize,
    /// `GOA2_MAX_MSGS_PER_SEC`: messages per connection per second. Default 100; `0` turns it off. Past it,
    /// the author gets `ERROR`; two seconds in a row past it, the connection closes (1008).
    pub max_msgs_per_sec: u32,
    /// `GOA2_TEST_SEED`: the seed (decimal, up to 128 bits) of every game created. **Test only**:
    /// it lets the probe repeat in Rust the game it recorded in Python.
    pub test_seed: Option<u128>,
    /// `GOA2_UNDO`: the undo (`ROLLBACK`) in the created games. Default on, as in Python;
    /// `0`, `false` or `off` turns it off: no snapshot is stored and `can_rollback` does not appear.
    pub undo: bool,
    /// The disk: the decision log and each game's `meta.json`. `None` is the log off
    /// (`GOA2_REPLAY=0`): nothing goes to file or to memory, and there is no rewind, history or
    /// return after a restart. The **process** default is on (`from_env`); this structure's
    /// `Default` is off, so the tests do not write to the working folder.
    pub store: Option<Store>,
    /// `GOA2_MAX_LOG_RECORDS`: decision records per game (default 50,000, ~5 MB; 0 turns it off).
    /// When full, the game stops accepting moves (what is already in the log can still be replayed).
    pub max_log_records: Cap,
    /// `GOA2_OVERRIDE_TIMEOUT_SECONDS`: the deadline of a rewind proposal. Default 120 s.
    pub override_timeout: Duration,
    /// `GOA2_REPLAY_API` and `GOA2_ADMIN_TOKEN` (see `Admin`).
    pub admin: Admin,
    /// `GOA2_SHARE_DIR` (default `data/shares`): the already baked shared replays. `None` (the
    /// structure's `Default`, so the tests do not write to the working folder) turns
    /// sharing off: no link is born and every `/shared/...` is 404.
    pub share_dir: Option<PathBuf>,
    /// `GOA2_BUG_REPORT_DIR` (default `data/bug_reports`): one file per report. `None` turns off
    /// sending (`POST .../bug-reports` answers 503).
    pub bug_report_dir: Option<PathBuf>,
    /// `GOA2_MAX_BUG_REPORTS`: reports on disk, across the whole server (default 5,000, ~4 MB; `0`
    /// turns the cap off). When full, sending gets 429. Python only limits 10 per game.
    pub max_bug_reports: Cap,
    /// `GOA2_MAX_BUG_REPORT_BYTES`: size of a report's body (default 64 KiB, which covers the
    /// 120-character title and the 4,000-character description even written as `\uXXXX`); above it, 413.
    pub max_bug_report_bytes: usize,
    /// `GOA2_REPLAY_JOBS`: how many heavy replay jobs run together (redoing a game
    /// for the omniscient view, baking a share, the reports). Default 2; each is a
    /// separate thread with a `State` and a view in memory, outside any game's task.
    pub replay_jobs: usize,
    /// `GOA2_MAX_REPLAY_LIST`: how many replays `GET /replays` lists, the newest (default
    /// 10,000; `0` turns it off). Python lists all.
    pub max_replay_list: Cap,
    /// `GOA2_CREATE_LIMIT_PER_HOUR`: games created per IP per hour (default 5, as Python;
    /// zero or negative also gives 5, because Python has no way to turn it off). Past it, `POST /games`
    /// gets 429 with `Retry-After`.
    pub create_limit_per_hour: usize,
    /// `FORWARDED_ALLOW_IPS` (uvicorn's name and default: `127.0.0.1`; `*` trusts everyone): whose
    /// `X-Forwarded-For` counts for finding the client's IP for the creation limit.
    pub forwarded_allow_ips: Vec<String>,
    /// `GOA2_GAME_TTL_DAYS` (default 5, as Python; `0` turns it off): a game with no move
    /// for that long leaves the server (the tokens stop being valid). Joining, watching and reconnecting do not
    /// count. The log stays as a replay until the `replay_ttl`.
    pub game_ttl: Option<Duration>,
    /// `GOA2_REPLAY_TTL_DAYS` (default 30, as Python; `0` turns it off): a replay with no write for
    /// that long is deleted, unless the game still exists, has an open bug report or
    /// a shared link.
    pub replay_ttl: Option<Duration>,
    /// `GOA2_MAX_DRAFTS`: drafts in memory (off by default, as in Python, which
    /// never removes any: decision 5; the Pi turns its own on, suggestion 64). At the cap the oldest leaves so
    /// the new one fits.
    pub max_drafts: Cap,
    /// `GOA2_DRAFT_TTL_HOURS`: how long a draft is valid since creation (off by default,
    /// decision 5; suggestion for the Pi: 24). Once past, it is as if it did not exist.
    pub draft_ttl: Option<Duration>,
    /// `GOA2_TEST_DRAFT_SEED`: the seed (decimal, up to 128 bits) of every draft draw (drawing
    /// the teams, the first team's coin, the chaos mode's heroes). **Test only**: the probe
    /// repeats in Rust what Python drew with the same seed.
    pub test_draft_seed: Option<u128>,
    /// Each game's text log (`logs/games/<id>.log`, as Python). `None` is off
    /// (`GOA2_TEXT_LOG=0`). The process is born with it on (`from_env`); the structure's `Default`
    /// is off, so the tests do not write to the working folder.
    pub text_log: Option<TextLogConfig>,
    /// How long a finished game, with no connection, sits idle in memory before leaving it
    /// (Python's `FINISHED_GAME_IDLE_SECONDS`: 1 h). No environment variable: only the tests touch it.
    pub finished_idle: Duration,
    /// `GOA2_BOT_PACE_MS` (default 500, Python's `BOT_ACTION_PACING_SECONDS`): the pause between two
    /// bot moves at a table with a human, so the screen can keep up. A table of only bots does not wait.
    /// `0` turns the pause off (the tests).
    pub bot_pace: Duration,
    /// `GOA2_BOT_SEARCHES` (default 2, Python's `PROD_SEARCH_CONCURRENCY`): how many bot
    /// decisions are computed at the same time across the whole process. The others wait their turn.
    pub bot_searches: usize,
    /// `GOA2_SEARCH_WORKERS` (default 1, Python's `search_workers()`): how many threads search each
    /// `ismcts` decision. Above `goa2_bot::search::MAX_WORKERS` it stays at the cap. Zero or
    /// negative becomes 1, like Python's `max(1, int(...))`.
    pub search_workers: usize,
    /// `GOA2_HYBRID_VALUE_MODEL` (`path:digest`, the same value as the Python server): the `ismcts`
    /// without `artifact` evaluates the leaves with the network (B11b, `crate::model`). `None`: material leaf.
    pub hybrid_model: Option<String>,
    /// `GOA2_HUMAN_OFFER_FILTER` (off by default): the human seats see what the bot-only offer filter would
    /// hide marked disabled instead (`Game::human_offer_filter`): an attack, skill, spell or "choose one"
    /// mode that would stop for lack of a target before doing anything, a skill that changes nothing, a
    /// copied action's fast travel with nowhere safe to go, and an idle repeat's YES stay on offer, listed
    /// in the request's `disabled_options` with a reason (`NO_VALID_TARGET`, `NO_EFFECT`,
    /// `NO_SAFE_DESTINATION`, `NOTHING_TO_REPEAT`). Nothing is hidden, so answers are accepted as always.
    /// The bot-only answers stay the bots' (NebKher's laugh keeps its NO, nothing is forced). Python has no
    /// such setting (intentional difference, this server only): off, a human gets production's exact
    /// questions, with no `disabled_options` key.
    pub human_offer_filter: bool,
    /// `GOA2_HYBRID_MAX_RECORDS` and `GOA2_HYBRID_MAX_EDGES` (default 2048 and 12288, B9's proposal
    /// for the Pi: about 5.5 MiB of scratch per search thread): a hybrid leaf position above
    /// the cap is not evaluated and the decision falls back to the rule of thumb (`fallback=error`). Python
    /// has no cap (intentional difference). `0` on both: the network's own cap (16384 and 65536).
    pub hybrid_ceiling: Option<(usize, usize)>,
    /// How long an `ismcts` decision waits for a slot in `bot_searches` before falling back to the rule
    /// of thumb (`PROD_QUEUE_TIMEOUT_SECONDS`: 1 s). No environment variable: only the tests touch it.
    pub bot_queue_timeout: Duration,
    /// `GOA2_WS_DEFLATE_LEVEL` (default 2): the deflate level of the WebSocket messages, from 1 (the
    /// fastest) to 9; `0` does not accept compression (the server answers without the extension).
    /// uvicorn uses level 6; 2 costs 1/3 of the time and 18% more bytes (section 4.1 of the design).
    pub ws_deflate_level: u32,
    /// `GOA2_CORS_ORIGINS` and `GOA2_CORS_ORIGIN_REGEX`: Starlette's CORS (`cors.rs`). `None`
    /// (the default, as in Python) is off: no CORS header and no preflight.
    pub cors: Option<Arc<Cors>>,
    /// `GOA2_LOG_LEVEL` (default `INFO`, as Python): which process lines go to `stderr`.
    pub log_level: Level,
    /// `GOA2_VERIFY_REPLAYS` (default on; only the text `0` turns it off, as in Python): at the end of the
    /// game the server redoes the log from the start and warns in the process log if it does not match.
    pub verify_replays: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            bind: SocketAddr::from(([0, 0, 0, 0], 8000)),
            max_games: None,
            max_spectators: None,
            max_message_bytes: 64 * 1024,
            out_queue: 16,
            command_queue: 64,
            max_msgs_per_sec: 100,
            test_seed: None,
            undo: true,
            store: None,
            max_log_records: Some(50_000),
            override_timeout: crate::live::OVERRIDE_TIMEOUT,
            admin: Admin::Off,
            text_log: None,
            share_dir: None,
            bug_report_dir: None,
            max_bug_reports: Some(5_000),
            max_bug_report_bytes: 64 * 1024,
            replay_jobs: 2,
            max_replay_list: Some(10_000),
            create_limit_per_hour: crate::rate_limit::DEFAULT_PER_HOUR,
            forwarded_allow_ips: vec!["127.0.0.1".into()],
            game_ttl: Some(Duration::from_secs(5 * 86_400)),
            replay_ttl: Some(Duration::from_secs(30 * 86_400)),
            finished_idle: Duration::from_secs(3600),
            max_drafts: None,
            draft_ttl: None,
            test_draft_seed: None,
            bot_pace: Duration::from_millis(500),
            bot_searches: 2,
            search_workers: 1,
            hybrid_model: None,
            human_offer_filter: false,
            hybrid_ceiling: Some(crate::model::DEFAULT_CEILING),
            bot_queue_timeout: Duration::from_secs(1),
            ws_deflate_level: 2,
            cors: None,
            log_level: Level::Info,
            verify_replays: true,
        }
    }
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn number<T: std::str::FromStr>(name: &str) -> Result<Option<T>, String> {
    match var(name) {
        None => Ok(None),
        Some(v) => v
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| format!("{name}={v:?} is not a valid number")),
    }
}

/// An on/off key that Python reads as `("1", "true", "yes", "on")`; empty is off, and
/// so is whatever is not recognized (`GOA2_REPLAY_API=banana` does not open the omniscient view).
fn flag(name: &str) -> bool {
    var(name).is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// The Python variables that turn on a search model this server does not port: here they have no
/// effect (`GOA2_HYBRID_VALUE_MODEL` is read, B11b; the compact model and the search with `search.artifact`
/// are intentional differences, `docs/pesquisa/servidor-rust.md` section 7).
pub const LEARNED_SEARCH_ENV: [&str; 2] = ["GOA2_COMPACT_VALUE_MODEL", "GOA2_MODEL_ARTIFACT_ROOT"];

/// Those of `LEARNED_SEARCH_ENV` that are set (and not empty) in this process.
pub fn learned_search_env_set() -> Vec<&'static str> {
    LEARNED_SEARCH_ENV
        .into_iter()
        .filter(|name| var(name).is_some())
        .collect()
}

impl Config {
    /// Reads the environment. A value that is not a number is an error (better not to start than to start with another cap).
    pub fn from_env() -> Result<Config, String> {
        let mut c = Config::default();
        let host = var("GOA2_HOST").unwrap_or_else(|| c.bind.ip().to_string());
        let port = number::<u16>("GOA2_PORT")?.unwrap_or(c.bind.port());
        c.bind = format!("{host}:{port}")
            .parse()
            .map_err(|_| format!("GOA2_HOST={host:?} is not a valid address"))?;
        // Product cap: absent or 0 = off.
        let cap = |name: &str| number::<usize>(name).map(|n| n.filter(|n| *n > 0));
        c.max_games = cap("GOA2_MAX_GAMES")?;
        c.max_spectators = cap("GOA2_MAX_SPECTATORS")?;
        // Memory protection: needs a positive value.
        let positive = |name: &str, current: usize| -> Result<usize, String> {
            match number::<usize>(name)? {
                None => Ok(current),
                Some(0) => Err(format!("{name} must be greater than zero")),
                Some(n) => Ok(n),
            }
        };
        c.max_message_bytes = positive("GOA2_MAX_MESSAGE_BYTES", c.max_message_bytes)?;
        c.out_queue = positive("GOA2_OUT_QUEUE", c.out_queue)?;
        c.command_queue = positive("GOA2_COMMAND_QUEUE", c.command_queue)?;
        c.max_msgs_per_sec = number("GOA2_MAX_MSGS_PER_SEC")?.unwrap_or(c.max_msgs_per_sec);
        c.test_seed = number("GOA2_TEST_SEED")?;
        if let Some(v) = var("GOA2_UNDO") {
            c.undo = match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" => true,
                "0" | "false" | "off" => false,
                _ => return Err(format!("GOA2_UNDO={v:?} must be 0 or 1")),
            };
        }
        c.max_log_records = match number::<usize>("GOA2_MAX_LOG_RECORDS")? {
            None => c.max_log_records,
            Some(0) => None,
            Some(n) => Some(n),
        };
        if let Some(secs) = number::<u64>("GOA2_OVERRIDE_TIMEOUT_SECONDS")? {
            if secs == 0 {
                return Err("GOA2_OVERRIDE_TIMEOUT_SECONDS must be greater than zero".into());
            }
            c.override_timeout = Duration::from_secs(secs);
        }
        c.admin = match (flag("GOA2_REPLAY_API"), var("GOA2_ADMIN_TOKEN")) {
            (true, _) => Admin::Open,
            (false, Some(token)) => Admin::Token(token.trim().to_string()),
            (false, None) => Admin::Off,
        };
        c.share_dir = Some(PathBuf::from(
            var("GOA2_SHARE_DIR").unwrap_or_else(|| "data/shares".into()),
        ));
        c.bug_report_dir = Some(PathBuf::from(
            var("GOA2_BUG_REPORT_DIR").unwrap_or_else(|| "data/bug_reports".into()),
        ));
        c.max_bug_reports = match number::<usize>("GOA2_MAX_BUG_REPORTS")? {
            None => c.max_bug_reports,
            Some(0) => None,
            Some(n) => Some(n),
        };
        c.max_bug_report_bytes = positive("GOA2_MAX_BUG_REPORT_BYTES", c.max_bug_report_bytes)?;
        c.replay_jobs = positive("GOA2_REPLAY_JOBS", c.replay_jobs)?;
        c.bot_searches = positive("GOA2_BOT_SEARCHES", c.bot_searches)?;
        if let Some(n) = number::<i64>("GOA2_SEARCH_WORKERS")? {
            // `max(1, int(...))`; the cap (`MAX_WORKERS`) is `SearchBot`'s.
            c.search_workers = usize::try_from(n.max(1)).unwrap_or(1);
        }
        c.hybrid_model = var("GOA2_HYBRID_VALUE_MODEL");
        c.human_offer_filter = flag("GOA2_HUMAN_OFFER_FILTER");
        let records = number::<usize>("GOA2_HYBRID_MAX_RECORDS")?;
        let edges = number::<usize>("GOA2_HYBRID_MAX_EDGES")?;
        if records.is_some() || edges.is_some() {
            let (default_records, default_edges) = crate::model::DEFAULT_CEILING;
            let pair = (
                records.unwrap_or(default_records),
                edges.unwrap_or(default_edges),
            );
            // `0` on both turns off the server's cap (the network's stays); only one at `0` is a mistake.
            c.hybrid_ceiling = match pair {
                (0, 0) => None,
                (0, _) | (_, 0) => {
                    return Err(
                        "GOA2_HYBRID_MAX_RECORDS and GOA2_HYBRID_MAX_EDGES: set both to 0 or neither"
                            .into(),
                    );
                }
                pair => Some(pair),
            };
        }
        if let Some(level) = number::<u32>("GOA2_WS_DEFLATE_LEVEL")? {
            if level > 9 {
                return Err(format!(
                    "GOA2_WS_DEFLATE_LEVEL={level} must be between 0 and 9"
                ));
            }
            c.ws_deflate_level = level;
        }
        c.verify_replays = std::env::var("GOA2_VERIFY_REPLAYS").map_or(true, |v| v != "0");
        if let Some(level) = var("GOA2_LOG_LEVEL") {
            c.log_level = Level::parse(&level)?;
        }
        c.cors = Cors::from_vars(
            &var("GOA2_CORS_ORIGINS").unwrap_or_default(),
            &var("GOA2_CORS_ORIGIN_REGEX").unwrap_or_default(),
        )?
        .map(Arc::new);
        if let Some(ms) = number::<u64>("GOA2_BOT_PACE_MS")? {
            c.bot_pace = Duration::from_millis(ms);
        }
        c.max_replay_list = match number::<usize>("GOA2_MAX_REPLAY_LIST")? {
            None => c.max_replay_list,
            Some(0) => None,
            Some(n) => Some(n),
        };
        // As in Python: whatever is not positive falls back to the default.
        if let Some(n) = number::<i64>("GOA2_CREATE_LIMIT_PER_HOUR")?
            && let Ok(n) = usize::try_from(n)
            && n > 0
        {
            c.create_limit_per_hour = n;
        }
        if let Some(list) = var("FORWARDED_ALLOW_IPS") {
            c.forwarded_allow_ips = list
                .split(',')
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty())
                .collect();
        }
        let days = |name: &str, current: Option<Duration>| -> Result<Option<Duration>, String> {
            Ok(match number::<u64>(name)? {
                None => current,
                Some(0) => None,
                Some(d) => Some(Duration::from_secs(d.saturating_mul(86_400))),
            })
        };
        c.max_drafts = match number::<usize>("GOA2_MAX_DRAFTS")? {
            None => c.max_drafts,
            Some(0) => None,
            Some(n) => Some(n),
        };
        c.draft_ttl = match number::<u64>("GOA2_DRAFT_TTL_HOURS")? {
            None => c.draft_ttl,
            Some(0) => None,
            Some(h) => Some(Duration::from_secs(h.saturating_mul(3600))),
        };
        c.test_draft_seed = number("GOA2_TEST_DRAFT_SEED")?;
        c.game_ttl = days("GOA2_GAME_TTL_DAYS", c.game_ttl)?;
        c.replay_ttl = days("GOA2_REPLAY_TTL_DAYS", c.replay_ttl)?;
        // The log is born on, like the rest of what Python already has (decision 7).
        let replay = match var("GOA2_REPLAY") {
            None => true,
            Some(v) => match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" => true,
                "0" | "false" | "off" => false,
                _ => return Err(format!("GOA2_REPLAY={v:?} must be 0 or 1")),
            },
        };
        if replay {
            c.store = Some(Store {
                replays: PathBuf::from(
                    var("GOA2_REPLAY_DIR").unwrap_or_else(|| "data/replays".into()),
                ),
                games: PathBuf::from(var("GOA2_SAVE_DIR").unwrap_or_else(|| "data/games".into())),
            });
        }
        // The text log is born on, like Python's, but with a cap of 1 MiB per game.
        let text = match var("GOA2_TEXT_LOG") {
            None => true,
            Some(v) => match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" => true,
                "0" | "false" | "off" => false,
                _ => return Err(format!("GOA2_TEXT_LOG={v:?} must be 0 or 1")),
            },
        };
        if text {
            c.text_log = Some(TextLogConfig {
                dir: PathBuf::from(var("GOA2_LOG_DIR").unwrap_or_else(|| "logs/games".into())),
                max_bytes: match number::<u64>("GOA2_TEXT_LOG_MAX_BYTES")? {
                    None => Some(textlog::DEFAULT_MAX_BYTES),
                    Some(0) => None,
                    Some(n) => Some(n),
                },
            });
        }
        Ok(c)
    }

    /// The folders of games, replays and text logs that exist must be readable: without
    /// that the server would start empty, as if the games had vanished. Python does not start either
    /// when the logs one cannot be read (`_cleanup_orphaned_logs`). One that does not yet exist is born on the
    /// first write, and a read-only one starts (writes wait for the disk, as in Python).
    pub fn check_dirs(&self) -> Result<(), String> {
        let dirs = self
            .store
            .iter()
            .flat_map(|s| [&s.games, &s.replays])
            .chain(self.text_log.iter().map(|t| &t.dir));
        for dir in dirs {
            if let Err(e) = std::fs::read_dir(dir)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("cannot read the folder {}: {e}", dir.display()));
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn an_unreadable_folder_stops_the_server_and_a_missing_or_read_only_one_does_not() {
        let root = std::env::temp_dir().join(format!("goa2-check-dirs-{}", std::process::id()));
        let logs = root.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let config = Config {
            store: Some(Store {
                replays: root.join("data/replays"),
                games: root.join("data/games"),
            }),
            text_log: Some(TextLogConfig {
                dir: logs.clone(),
                max_bytes: None,
            }),
            ..Config::default()
        };
        assert_eq!(
            config.check_dirs(),
            Ok(()),
            "the data one does not exist yet"
        );
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert_eq!(config.check_dirs(), Ok(()), "read-only still starts");
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = config.check_dirs();
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let message = refused.unwrap_err();
        assert!(message.contains(&logs.display().to_string()), "{message}");
    }
}
