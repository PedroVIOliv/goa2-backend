//! A autoverificação do log no fim da partida (`verify_replay` e `verify_replay_in_background`
//! do `server/replay.py`, `GOA2_VERIFY_REPLAYS`).
//!
//! Um log que não se refaz não serve para compartilhar, ver nem voltar, e a falha só aparece meses
//! depois, quando alguém tenta. No fim da partida o servidor o refaz do começo e diz no log do
//! processo se confere. Nunca atrapalha a partida que acabou: roda numa thread à parte (um dos
//! `GOA2_REPLAY_JOBS`), e uma falha vira uma linha `ERROR`, nunca uma exceção.

use crate::store;
use goa2::data::HeroDef;
use goa2::domain::board::Board;
use goa2::engine::replay::{self, ReplayError};
use goa2::engine::session::GameOptions;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// O que a partida chama no fim: o id e o caminho do log. Quem a monta (o registro) decide onde
/// e com que cuidado a verificação roda.
pub type Hook = Arc<dyn Fn(&str, PathBuf) + Send + Sync>;

/// O veredito de `verify_replay`.
#[derive(Debug, PartialEq)]
pub struct Verdict {
    pub ok: bool,
    /// Quantas decisões o log tem.
    pub total: usize,
    /// A posição da decisão que não se refaz.
    pub at: Option<usize>,
    pub error: Option<String>,
    /// O servidor que gravou o log (`engine` do cabeçalho) e o de agora.
    pub recorded_engine: Option<String>,
    pub current_engine: String,
}

impl Verdict {
    /// Corrigir uma regra invalida os replays das partidas que usaram a regra velha, então a falha
    /// só é menos misteriosa se o veredito diz qual servidor gravou o log.
    pub fn engine_changed(&self) -> bool {
        self.recorded_engine
            .as_deref()
            .is_some_and(|recorded| recorded != self.current_engine)
    }

    /// A linha do log do processo: `(é erro?, texto)`, nos textos do Python.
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

/// `verify_replay`: lê o log, refaz do começo (os `ov_rewind` resolvidos) e diz se confere. Nunca
/// falha: quem chama quer o veredito.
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
    // O desfazer ligado: um `rollback` do log precisa da foto que a partida viva tinha.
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
