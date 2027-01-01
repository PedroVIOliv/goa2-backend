//! Each game's text log (Python's `GameLogger`, `logs/games/<id>.log`): one line per
//! event, for whoever needs to read what happened in a game without redoing it. The content and
//! format are Python's (`%(asctime)s | %(levelname)-7s | %(message)s`), except the time: here it
//! comes out in UTC (Python uses the process's local time).
//!
//! **Has a cap** (a memory decision, `docs/pesquisa/servidor-rust.md` 2.4): 1 MiB per game
//! (`GOA2_TEXT_LOG_MAX_BYTES`, 0 removes the cap). On reaching it, it writes a warning and stops writing
//! (the game goes on). Python also writes a list of events in JSON (`<id>.json`) that grows
//! without a cap in memory; that one does not exist here.
//!
//! **Can be turned off** (`GOA2_TEXT_LOG=0`): without a text log the game keeps nothing of it, neither
//! memory nor file (`Live::textlog` is `None`).
//!
//! The lines of a command are gathered into one text and go out in a single write (`flush`), after the
//! command.

use goa2::engine::session::{SessionResult, py_repr, py_str};
use serde_json::Value;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// 1 MiB per game.
pub const DEFAULT_MAX_BYTES: u64 = 1 << 20;

/// Where the text log is and its cap. `None` in the configuration is off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLogConfig {
    /// `GOA2_LOG_DIR` (default `logs/games`, as Python).
    pub dir: PathBuf,
    /// `GOA2_TEXT_LOG_MAX_BYTES`; `None` is no cap.
    pub max_bytes: Option<u64>,
}

impl Default for TextLogConfig {
    fn default() -> TextLogConfig {
        TextLogConfig {
            dir: PathBuf::from("logs/games"),
            max_bytes: Some(DEFAULT_MAX_BYTES),
        }
    }
}

impl TextLogConfig {
    pub fn path(&self, game_id: &str) -> PathBuf {
        self.dir.join(format!("{game_id}.log"))
    }

    /// Deletes the text log of a game that left the disk (Python's `delete_game_logs`, only the
    /// `.log`: the JSON event list does not exist here). A file that does not exist is not an error.
    pub fn delete(&self, game_id: &str) {
        let _ = fs::remove_file(self.path(game_id));
    }
}

/// Days since 1970 for (year, month, day) of the Gregorian calendar (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `%(asctime)s` of Python's logging: `2026-12-08 10:15:30,123`.
fn asctime() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0));
    let (secs, millis) = (ms.div_euclid(1000), ms.rem_euclid(1000));
    let (year, month, day) = civil(secs.div_euclid(86_400));
    let tod = secs.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02},{millis:03}",
        tod / 3600,
        tod % 3600 / 60,
        tod % 60
    )
}

/// The characters Python counts (`str[:n]` cuts at code points).
fn truncate_chars(text: &str, n: usize) -> &str {
    match text.char_indices().nth(n) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// Python's `repr()` of a list of texts: `['Arien', 'Rowenna']`.
fn py_list(items: &[String]) -> String {
    let items: Vec<String> = items.iter().map(|i| py_repr(i)).collect();
    format!("[{}]", items.join(", "))
}

/// A game's text log.
pub struct TextLog {
    path: PathBuf,
    max_bytes: Option<u64>,
    /// Bytes the file already has (what was already there plus what this task wrote).
    written: u64,
    /// The cap was reached or the write failed: nothing more is written.
    stopped: bool,
    /// The lines of the command in progress.
    buf: String,
    /// The last phase written, to avoid repeating (Python's `_phase`, `_round`, `_turn`).
    last_phase: String,
    last_round: u64,
    last_turn: u64,
}

impl TextLog {
    /// Opens (creates) the game's log. A new or empty file opens with the `STARTED` banner; one that already
    /// had text (the game came back from a restart) opens with `RESTORED`.
    pub fn open(config: &TextLogConfig, game_id: &str) -> TextLog {
        let path = config.path(game_id);
        let size = fs::metadata(&path).map_or(0, |m| m.len());
        let mut log = TextLog {
            path,
            max_bytes: config.max_bytes,
            written: size,
            stopped: false,
            buf: String::new(),
            last_phase: String::new(),
            last_round: 0,
            last_turn: 0,
        };
        if size == 0 {
            log.info(&"=".repeat(60));
            log.info(&format!("GAME {game_id} STARTED"));
            log.info(&"=".repeat(60));
        } else {
            log.info(&"-".repeat(60));
            log.info(&format!("GAME {game_id} RESTORED"));
            log.info(&"-".repeat(60));
        }
        log.flush();
        log
    }

    fn line(&mut self, level: &str, message: &str) {
        if self.stopped {
            return;
        }
        let _ = writeln!(self.buf, "{} | {level:<7} | {message}", asctime());
    }

    fn info(&mut self, message: &str) {
        self.line("INFO", message);
    }

    /// Writes the gathered lines, respecting the cap: what does not fit is not written, and a warning
    /// in its place warns whoever reads. A disk error also stops the log (the game does not care).
    pub fn flush(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        let mut text = std::mem::take(&mut self.buf);
        if let Some(max) = self.max_bytes {
            let room = max.saturating_sub(self.written);
            if text.len() as u64 > room {
                // Cuts at the end of a whole line that still fits.
                let fits = usize::try_from(room).unwrap_or(usize::MAX).min(text.len());
                let cut = text[..fits].rfind('\n').map_or(0, |i| i + 1);
                text.truncate(cut);
                let _ = writeln!(
                    text,
                    "{} | WARNING | text log reached its {max}-byte cap; later lines are not written",
                    asctime()
                );
                self.stopped = true;
            }
        }
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            Ok(mut file) => {
                if file.write_all(text.as_bytes()).is_err() {
                    self.stopped = true;
                } else {
                    self.written += text.len() as u64;
                }
            }
            Err(_) => {
                // The folder may not exist yet: tries to create it once.
                if let Some(dir) = self.path.parent()
                    && fs::create_dir_all(dir).is_ok()
                    && let Ok(mut file) = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&self.path)
                    && file.write_all(text.as_bytes()).is_ok()
                {
                    self.written += text.len() as u64;
                } else {
                    self.stopped = true;
                }
            }
        }
    }

    /// `log_game_created`.
    pub fn game_created(&mut self, red: &[String], blue: &[String], map_name: &str) {
        self.info(&format!(
            "Game created: RED={}, BLUE={}, map={map_name}",
            py_list(red),
            py_list(blue)
        ));
    }

    /// `log_phase_change`: does not repeat the same phase in the same round and turn.
    pub fn phase_change(&mut self, phase: &str, round: u16, turn: u8) {
        let (round, turn) = (u64::from(round), u64::from(turn));
        if phase == self.last_phase && round == self.last_round && turn == self.last_turn {
            return;
        }
        self.last_phase = phase.to_string();
        self.last_round = round;
        self.last_turn = turn;
        self.info(&format!("Phase: {phase} (Round {round}, Turn {turn})"));
    }

    pub fn card_commit(&mut self, hero: &str, card: &str) {
        self.info(&format!("COMMIT: {hero} -> {card}"));
    }

    pub fn card_uncommit(&mut self, hero: &str, card: &str) {
        self.info(&format!("UNCOMMIT: {hero} <- {card}"));
    }

    pub fn pass_turn(&mut self, hero: &str) {
        self.info(&format!("PASS: {hero}"));
    }

    /// `log_input_request`: the request in the format of `to_dict()`.
    pub fn input_request(&mut self, request: &Value) {
        let text =
            |key: &str, default: &str| request.get(key).map_or_else(|| default.to_string(), py_str);
        self.info(&format!(
            "INPUT_REQUEST: {} for {}",
            text("type", "UNKNOWN"),
            text("player_id", "?")
        ));
        self.line("DEBUG", &format!("  Prompt: {}", text("prompt", "")));
    }

    /// `log_input_response`: the choice as Python writes it, at most 200 characters.
    pub fn input_response(&mut self, hero: &str, selection: &Value) {
        let text = py_str(selection);
        self.info(&format!(
            "INPUT_RESPONSE: {hero} -> {}",
            truncate_chars(&text, 200)
        ));
    }

    /// `log_events`: one event per line, as the engine emitted it (no filter per player).
    pub fn events(&mut self, events: &[Value]) {
        for event in events {
            let field = |key: &str| event.get(key).filter(|v| !is_falsy(v));
            let kind = event
                .get("event_type")
                .map_or_else(|| "UNKNOWN".to_string(), py_str);
            let mut parts = vec![format!("EVENT: {kind}")];
            if let Some(actor) = field("actor_id") {
                parts.push(format!("actor={}", py_str(actor)));
            }
            if let Some(target) = field("target_id") {
                parts.push(format!("target={}", py_str(target)));
            }
            if let Some(from) = field("from_hex") {
                parts.push(format!("from={}", py_str(from)));
            }
            if let Some(to) = field("to_hex") {
                parts.push(format!("to={}", py_str(to)));
            }
            self.info(&parts.join(" | "));
        }
    }

    /// `log_error`.
    pub fn error(&mut self, message: &str, hero: Option<&str>) {
        let who = hero.map_or_else(String::new, |h| format!(" (player={h})"));
        self.line("ERROR", &format!("ERROR{who}: {message}"));
    }

    /// `log_game_over` (without the JSON recording, which does not exist here).
    pub fn game_over(&mut self, winner: Option<&str>) {
        self.info(&"=".repeat(60));
        self.info(&format!("GAME OVER - Winner: {}", winner.unwrap_or("None")));
        self.info(&"=".repeat(60));
    }

    /// `log_session_result` (`result_logging.py`): the phase (without repeating), the events, the request that
    /// stayed open and the end of the game. `round` and `turn` are those of the state **after** the move.
    pub fn session_result(&mut self, result: &SessionResult, round: u16, turn: u8) {
        self.phase_change(result.phase.name(), round, turn);
        if !result.events.is_empty() {
            self.events(&result.events);
        }
        if let Some(request) = &result.input_request {
            self.input_request(request);
        }
        if let Some(winner) = result.winner {
            self.game_over(Some(winner));
        }
    }

    /// `log_timing`: one line per move that reached the sending. Python separates the engine's time,
    /// the views' assembly and the sending; here the server measures the whole move (one task per
    /// game, with no lock queue) and the rest stays at zero, with the same keys.
    pub fn timing(&mut self, action: &str, total_ms: f64, clients: usize, action_id: Option<&str>) {
        let r = |v: f64| format!("{v:.1}");
        self.info(&format!(
            "TIMING: {action} | lock_wait=0.0ms engine={t}ms board=0.0ms recipient_views=0.0ms \
             fanout=0.0ms actor_update={t}ms send=0.0ms total={t}ms clients={clients} \
             action_id={}",
            action_id.unwrap_or("-"),
            t = r(total_ms),
        ));
    }

    /// `log_clock`: a clock notice (`STARTED`, `PAUSED`, `RESUMED`, `SUSPENDED`...).
    pub fn clock(&mut self, event: &str) {
        self.info(&format!("CLOCK: {event}"));
    }

    pub fn ws_connect(&mut self, hero: Option<&str>) {
        self.info(&format!("WS_CONNECT: {}", hero.unwrap_or("spectator")));
    }

    pub fn ws_disconnect(&mut self, hero: Option<&str>) {
        self.info(&format!("WS_DISCONNECT: {}", hero.unwrap_or("spectator")));
    }

    /// Where the file is.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Python's `if value:` for what an event carries: absent, null, empty or zero do not count.
fn is_falsy(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_date_is_the_python_asctime_shape() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(19_723), (2024, 1, 1));
        assert_eq!(civil(20_795), (2026, 12, 8));
        assert_eq!(civil(11_016), (2000, 2, 29));
        let s = asctime();
        assert_eq!(s.len(), 23);
        assert_eq!(&s[4..5], "-");
        assert_eq!(&s[19..20], ",");
    }

    #[test]
    fn lines_follow_the_python_format() {
        let dir = std::env::temp_dir().join(format!("goa2-textlog-{}", std::process::id()));
        let config = TextLogConfig {
            dir: dir.clone(),
            max_bytes: Some(100_000),
        };
        let mut log = TextLog::open(&config, "g1");
        log.game_created(&["Arien".into()], &["Brogan".into()], "forgotten_island");
        log.phase_change("PLANNING", 1, 1);
        log.phase_change("PLANNING", 1, 1);
        log.card_commit("hero_arien", "card_x");
        log.input_response("hero_arien", &json!({"q": 1}));
        log.events(&[json!({
            "event_type": "UNIT_MOVED", "actor_id": "hero_arien", "target_id": null,
            "from_hex": {"q": 1, "r": 0, "s": -1}, "to_hex": null, "metadata": {}
        })]);
        log.error("boom", Some("hero_arien"));
        log.flush();
        let text = std::fs::read_to_string(config.path("g1")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let bodies: Vec<&str> = text
            .lines()
            .map(|l| l.split_once(" | ").unwrap().1)
            .collect();
        assert_eq!(bodies[0], "INFO    | ".to_string() + &"=".repeat(60));
        assert_eq!(bodies[1], "INFO    | GAME g1 STARTED");
        assert_eq!(
            bodies[3],
            "INFO    | Game created: RED=['Arien'], BLUE=['Brogan'], map=forgotten_island"
        );
        assert_eq!(bodies[4], "INFO    | Phase: PLANNING (Round 1, Turn 1)");
        assert_eq!(bodies[5], "INFO    | COMMIT: hero_arien -> card_x");
        assert_eq!(
            bodies[6],
            "INFO    | INPUT_RESPONSE: hero_arien -> {'q': 1}"
        );
        assert_eq!(
            bodies[7],
            "INFO    | EVENT: UNIT_MOVED | actor=hero_arien | from={'q': 1, 'r': 0, 's': -1}"
        );
        assert_eq!(bodies[8], "ERROR   | ERROR (player=hero_arien): boom");
        assert_eq!(bodies.len(), 9);
    }

    #[test]
    fn the_cap_stops_the_file_with_a_warning() {
        let dir = std::env::temp_dir().join(format!("goa2-textlog-cap-{}", std::process::id()));
        let config = TextLogConfig {
            dir: dir.clone(),
            max_bytes: Some(2_000),
        };
        let mut log = TextLog::open(&config, "g2");
        for i in 0..200 {
            log.card_commit("hero_arien", &format!("card_{i}"));
            log.flush();
        }
        let size = std::fs::metadata(config.path("g2")).unwrap().len();
        let text = std::fs::read_to_string(config.path("g2")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(size <= 2_000 + 200, "{size}");
        assert!(
            text.lines()
                .last()
                .unwrap()
                .contains("text log reached its 2000-byte cap")
        );
        // Reopening a full log writes nothing more beyond the banner (the cap is by the file).
    }
}
