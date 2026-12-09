//! O nível do log do processo (`GOA2_LOG_LEVEL`, os nomes do `logging` do Python).
//!
//! No Python o `server/app.py` põe o nível no logger `goa2` (padrão `INFO`); aqui é um número
//! atômico lido por quem escreve uma linha (`live::log`, `live::info`, `live::error`). Nada de
//! biblioteca de log: a linha vai para o `stderr`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

/// Os níveis do `logging`, do mais falante ao mais calado.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug = 10,
    Info = 20,
    Warning = 30,
    Error = 40,
    Critical = 50,
}

impl Level {
    /// `logging.getLogger("goa2").setLevel(name.upper())`: o nome do nível em qualquer caixa, mais
    /// `WARN` e `FATAL`. `NOTSET` não filtra nada, como `DEBUG`. Outro texto o Python recusa
    /// (`ValueError`), e o servidor não sobe.
    pub fn parse(text: &str) -> Result<Level, String> {
        match text.trim().to_ascii_uppercase().as_str() {
            "DEBUG" | "NOTSET" => Ok(Level::Debug),
            "INFO" => Ok(Level::Info),
            "WARNING" | "WARN" => Ok(Level::Warning),
            "ERROR" => Ok(Level::Error),
            "CRITICAL" | "FATAL" => Ok(Level::Critical),
            _ => Err(format!(
                "GOA2_LOG_LEVEL={text:?} não é um nível (DEBUG, INFO, WARNING, ERROR ou CRITICAL)"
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

/// Só para teste: com isto ligado, as linhas escritas também ficam guardadas (`captured`).
static CAPTURING: AtomicBool = AtomicBool::new(false);
static CAPTURED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Liga ou desliga a captura das linhas (ligar zera o que havia). Os testes de um mesmo processo
/// dividem o log: cada um filtra pelo `game=` da sua partida.
pub fn capture(on: bool) {
    if let Ok(mut lines) = CAPTURED.lock() {
        lines.clear();
    }
    CAPTURING.store(on, Ordering::Relaxed);
}

/// As linhas guardadas desde `capture(true)`.
pub fn captured() -> Vec<String> {
    CAPTURED.lock().map(|l| l.clone()).unwrap_or_default()
}

/// Escreve a linha se o nível pede: `ERROR: goa2-server: mensagem`.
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
