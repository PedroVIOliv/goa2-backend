//! The log's self-verification at the end of the game (`verify_replay` and `verify_replay_in_background`
//! of `server/replay.py`, `GOA2_VERIFY_REPLAYS`).
//!
//! A log that cannot be redone is no use for sharing, viewing or going back, and the failure only shows up months
//! later, when someone tries. At the end of the game the server redoes it from the start and says in the process
//! log whether it matches. It never gets in the way of the game that ended: it runs on a separate thread (one of the
//! `GOA2_REPLAY_JOBS`), and a failure becomes an `ERROR` line, never an exception.

use crate::store;
use goa2::data::HeroDef;
use goa2::domain::board::Board;
use goa2::engine::replay::{self, ReplayError};
use goa2::engine::session::GameOptions;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What the game calls at the end: the id and the log path. Whoever builds it (the registry) decides where
/// and how carefully the verification runs.
pub type Hook = Arc<dyn Fn(&str, PathBuf) + Send + Sync>;

/// The verdict of `verify_replay`.
#[derive(Debug, PartialEq)]
pub struct Verdict {
    pub ok: bool,
    /// How many decisions the log has.
    pub total: usize,
    /// The position of the decision that cannot be redone.
    pub at: Option<usize>,
    pub error: Option<String>,
    /// The server that wrote the log (the header's `engine`) and the current one.
    pub recorded_engine: Option<String>,
    pub current_engine: String,
}

impl Verdict {
    /// Fixing a rule invalidates the replays of games that used the old rule, so the failure
    /// is only less mysterious if the verdict says which server wrote the log.
    pub fn engine_changed(&self) -> bool {
        self.recorded_engine
            .as_deref()
            .is_some_and(|recorded| recorded != self.current_engine)
    }

    /// The process log line: `(is it an error?, text)`, in Python's texts.
    pub fn line(&self, game_id: &str) -> (bool, String) {
        if self.ok {
            return (
                false,
                format!(
                    "Replay verified for game {game_id} ({} decisions)",
                    self.total
                ),
            );
        }
        let note = if self.engine_changed() {
            format!(
                " (recorded on engine {}, verifying on {} — an engine change invalidates replays \
                 of games that exercised the old behaviour)",
                self.recorded_engine.as_deref().unwrap_or(""),
                self.current_engine
            )
        } else {
            String::new()
        };
        let at = self
            .at
            .map_or_else(|| "None".to_string(), |at| at.to_string());
        (
            true,
            format!(
                "Replay for game {game_id} does NOT reconstruct: failed at decision {at} of {}: {}{note}",
                self.total,
                self.error.as_deref().unwrap_or("")
            ),
        )
    }
}

/// `verify_replay`: reads the log, redoes from the start (the `ov_rewind`s resolved) and says whether it matches. Never
/// fails: whoever calls wants the verdict.
pub fn verify_log(
    path: &Path,
    board: impl Fn(&str) -> Option<Board>,
    heroes: &[HeroDef],
) -> Verdict {
    let mut verdict = Verdict {
        ok: false,
        total: 0,
        at: None,
        error: None,
        recorded_engine: None,
        current_engine: store::engine_name(),
    };
    let log = match store::read_log(path) {
        Ok(log) => log,
        Err(why) => {
            verdict.error = Some(why);
            return verdict;
        }
    };
    verdict.total = log.decisions.len();
    verdict.recorded_engine = serde_json::from_str::<Value>(&log.header)
        .ok()
        .and_then(|h| h.get("engine")?.as_str().map(str::to_string));
    let Some(board) = board(&log.setup.map) else {
        verdict.error = Some(format!(
            "map '{}' does not exist on this server",
            log.setup.map
        ));
        return verdict;
    };
    // The undo on: a log `rollback` needs the snapshot the live game had.
    let options = GameOptions { undo: true };
    match replay::restore(&log.setup, &log.decisions, board, heroes, options) {
        Ok(_) => verdict.ok = true,
        Err(e) => {
            verdict.at = match &e {
                ReplayError::Record { index, .. } => *index,
                _ => None,
            };
            verdict.error = Some(e.to_string());
        }
    }
    verdict
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(recorded: Option<&str>, ok: bool) -> Verdict {
        Verdict {
            ok,
            total: 12,
            at: Some(7),
            error: Some("boom".into()),
            recorded_engine: recorded.map(str::to_string),
            current_engine: "goa2-rust-9".into(),
        }
    }

    #[test]
    fn the_lines_are_the_ones_of_the_python_log() {
        assert_eq!(
            verdict(None, true).line("g1"),
            (false, "Replay verified for game g1 (12 decisions)".into())
        );
        assert_eq!(
            verdict(None, false).line("g1"),
            (
                true,
                "Replay for game g1 does NOT reconstruct: failed at decision 7 of 12: boom".into()
            )
        );
        let old = verdict(Some("abc1234"), false);
        assert!(old.engine_changed());
        assert!(
            old.line("g1")
                .1
                .ends_with("(recorded on engine abc1234, verifying on goa2-rust-9 — an engine change invalidates replays of games that exercised the old behaviour)")
        );
        assert!(!verdict(Some("goa2-rust-9"), false).engine_changed());
    }
}
