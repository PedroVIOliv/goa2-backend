//! O laço do gerador: as threads, a retomada e o registro das partidas quebradas.
//!
//! Referência: o `main` de `gen1_selfplay_npz.py` (a lista de partidas sem a pasta já pronta, o
//! pool de processos, a linha de cada partida, o `FAILED` que não para a noite).
//!
//! - **Threads**: `threads` partidas ao mesmo tempo, no mesmo processo; as partidas saem de uma
//!   fila em ordem (o índice só anda para a frente) e cada thread joga uma por vez do começo ao
//!   fim. Os pesos da rede são uma cópia só.
//! - **Retomada**: a partida cuja pasta já existe está pronta e não se refaz (a pasta só aparece,
//!   renomeada, com a partida terminada). As escondidas (`.<nome>.<pid>-<n>`) de uma execução que
//!   morreu não contam e podem ser apagadas à mão.
//! - **Partida quebrada**: erro ou pânico numa partida (a busca falhou, o condutor recusou, a
//!   gravação não coube) vira uma linha em `falhas.jsonl` (semente, pasta, erro) e a execução
//!   segue; a partida volta na próxima retomada. A partida cortada (passou de `--max-rounds`)
//!   não é erro nem se publica; também volta na retomada, como no Python.

use crate::generate::game::{Played, play_game};
use crate::generate::plan::GameSpec;
use crate::generate::{GenerateError, Shared};
use serde_json::json;
use std::fs::OpenOptions;
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// O teto de threads (cada uma segura uma partida inteira).
pub const MAX_THREADS: usize = 256;

/// Como o laço roda.
#[derive(Clone, Debug)]
pub struct RunOptions {
    pub threads: usize,
    /// Onde as partidas quebradas são registradas (`falhas.jsonl`, uma linha JSON por partida).
    pub failures: Option<PathBuf>,
}

/// O resumo de uma execução.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Partidas que o plano já tinha prontas (a retomada as pula).
    pub skipped: usize,
    pub played: usize,
    pub failed: usize,
    pub cut: usize,
    pub red_wins: usize,
    pub blue_wins: usize,
    pub rounds: u64,
    pub policy_rows: u64,
    pub value_rows: u64,
    pub hours: f64,
}

#[derive(Default)]
struct Totals {
    summary: Summary,
    finished: usize,
}

/// Joga as partidas de `games` que ainda não têm pasta. `log` recebe uma linha por partida.
pub fn run(
    shared: &Shared,
    games: &[GameSpec],
    opts: &RunOptions,
    log: &(dyn Fn(&str) + Sync),
) -> Summary {
    let todo: Vec<&GameSpec> = games.iter().filter(|g| !g.dir.exists()).collect();
    let skipped = games.len() - todo.len();
    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let totals = Mutex::new(Totals {
        summary: Summary {
            skipped,
            ..Summary::default()
        },
        finished: 0,
    });
    let ledger = Mutex::new(());
    let threads = opts.threads.clamp(1, MAX_THREADS).min(todo.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(spec) = todo.get(at) else { break };
                    let begun = Instant::now();
                    let result = catch_unwind(AssertUnwindSafe(|| play_game(shared, spec)))
                        .unwrap_or_else(|payload| {
                            Err(GenerateError::Game(format!("pânico: {}", panic_text(&payload))))
                        });
                    let minutes = begun.elapsed().as_secs_f64() / 60.0;
                    let name = game_name(spec);
                    let text = {
                        let mut t = match totals.lock() {
                            Ok(t) => t,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        t.finished += 1;
                        let text = match &result {
                            Ok(Played::Published {
                                published,
                                winner,
                                rounds,
                                ..
                            }) => {
                                let s = &mut t.summary;
                                s.played += 1;
                                s.rounds += u64::from(*rounds);
                                s.policy_rows += published.policy_rows as u64;
                                s.value_rows += published.value_rows as u64;
                                if *winner == "RED" {
                                    s.red_wins += 1;
                                } else {
                                    s.blue_wins += 1;
                                }
                                format!(
                                    "{name}: game_over {winner} in {rounds} rounds, {} policy and {} value rows, {minutes:.1} min",
                                    published.policy_rows, published.value_rows
                                )
                            }
                            Ok(Played::Cut { reason, rounds }) => {
                                t.summary.cut += 1;
                                format!("{name}: cut ({reason}) at round {rounds}, {minutes:.1} min")
                            }
                            Err(e) => {
                                t.summary.failed += 1;
                                format!("{name}: FAILED {e}")
                            }
                        };
                        let hours = started.elapsed().as_secs_f64() / 3600.0;
                        let done = t.summary.played as f64;
                        format!(
                            "[{}/{} {:.1}/h] {text}",
                            t.finished,
                            todo.len(),
                            done / hours.max(1e-9)
                        )
                    };
                    log(&text);
                    if let (Err(e), Some(path)) = (&result, &opts.failures) {
                        let _guard = ledger.lock();
                        let line = json!({"seed": spec.seed, "game": name, "error": e.to_string()});
                        if let Ok(mut file) =
                            OpenOptions::new().create(true).append(true).open(path)
                        {
                            let _ = writeln!(file, "{line}");
                        }
                    }
                }
            });
        }
    });
    let mut summary = match totals.into_inner() {
        Ok(t) => t.summary,
        Err(poisoned) => poisoned.into_inner().summary,
    };
    summary.hours = started.elapsed().as_secs_f64() / 3600.0;
    summary
}

/// `train/0005002-2v2`, o nome que a linha e o registro usam.
fn game_name(spec: &GameSpec) -> String {
    let leaf = spec
        .dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    format!("{}/{}", spec.purpose.folder(), leaf.unwrap_or_default())
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "pânico sem mensagem".into())
}
