//! The process log level (`GOA2_LOG_LEVEL`, the names of Python's `logging`).
//!
//! In Python `server/app.py` sets the level on the `goa2` logger (default `INFO`); here it is an atomic
//! number read by whoever writes a line (`live::log`, `live::info`, `live::error`). No log
//! library: the line goes to `stderr`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// The `logging` levels, from the most talkative to the quietest.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug = 10,
    Info = 20,
    Warning = 30,
    Error = 40,
    Critical = 50,
}

impl Level {
    /// `logging.getLogger("goa2").setLevel(name.upper())`: the level name in any case, plus
    /// `WARN` and `FATAL`. `NOTSET` filters nothing, like `DEBUG`. Python refuses other text
    /// (`ValueError`), and the server does not start.
    pub fn parse(text: &str) -> Result<Level, String> {
        match text.trim().to_ascii_uppercase().as_str() {
            "DEBUG" | "NOTSET" => Ok(Level::Debug),
            "INFO" => Ok(Level::Info),
            "WARNING" | "WARN" => Ok(Level::Warning),
            "ERROR" => Ok(Level::Error),
            "CRITICAL" | "FATAL" => Ok(Level::Critical),
            _ => Err(format!(
                "GOA2_LOG_LEVEL={text:?} is not a level (DEBUG, INFO, WARNING, ERROR or CRITICAL)"
            )),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
            Level::Critical => "CRITICAL",
        }
    }
}

static LEVEL: AtomicU8 = AtomicU8::new(Level::Info as u8);

pub fn set_level(level: Level) {
    LEVEL.store(level as u8, Ordering::Relaxed);
}

pub fn enabled(level: Level) -> bool {
    level as u8 >= LEVEL.load(Ordering::Relaxed)
}

/// Test only: with this on, the lines written are also kept (`captured`).
static CAPTURING: AtomicBool = AtomicBool::new(false);
static CAPTURED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Turns line capture on or off (turning on clears what was there). The tests of the same process
/// share the log: each filters by its game's `game=`.
pub fn capture(on: bool) {
    if let Ok(mut lines) = CAPTURED.lock() {
        lines.clear();
    }
    CAPTURING.store(on, Ordering::Relaxed);
}

/// The lines kept since `capture(true)`.
pub fn captured() -> Vec<String> {
    CAPTURED.lock().map(|l| l.clone()).unwrap_or_default()
}

/// Writes the line if the level asks for it: `ERROR: goa2-server: message`.
pub fn emit(level: Level, message: &str) {
    if enabled(level) {
        let line = format!("{}: goa2-server: {message}", level.name());
        eprintln!("{line}");
        if CAPTURING.load(Ordering::Relaxed)
            && let Ok(mut lines) = CAPTURED.lock()
        {
            lines.push(line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_names_are_the_ones_of_the_python_logging() {
        for (text, level) in [
            ("info", Level::Info),
            (" Warning ", Level::Warning),
            ("WARN", Level::Warning),
            ("error", Level::Error),
            ("fatal", Level::Critical),
            ("CRITICAL", Level::Critical),
            ("debug", Level::Debug),
            ("notset", Level::Debug),
        ] {
            assert_eq!(Level::parse(text), Ok(level), "{text}");
        }
        for bad in ["", "10", "verbose", "infos"] {
            assert!(Level::parse(bad).is_err(), "{bad}");
        }
        assert!(Level::Debug < Level::Info && Level::Error < Level::Critical);
    }
}
