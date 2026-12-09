//! A decisão de bot que custa caro, com teto (`goa2/server/bounded_compute.py`).
//!
//! Só o `ismcts` é limitado (`is_bounded_compute_agent`); o `heuristic` e o `random` decidem direto.
//! Uma decisão do `ismcts`:
//!
//! 1. espera uma vaga das `GOA2_BOT_SEARCHES` do processo por até `PROD_QUEUE_TIMEOUT_SECONDS`
//!    (1 s); sem vaga, **cai** para a regra de bolso (`fallback=queue_timeout`);
//! 2. busca numa thread à parte, com o prazo do `search` (`decision_timeout_seconds`); a busca para
//!    sozinha em 90% dele e devolve o que simulou, e se nenhuma simulação acabou o erro é o prazo
//!    (`fallback=search_timeout source=internal_deadline`); se a thread nem devolve a tempo, a
//!    decisão cai (`fallback=search_timeout`) e a busca abandonada recebe o pedido de parar: o
//!    resultado dela, quando chega, é descartado (`late_completion`);
//! 3. uma jogada que não serve ao pedido cai (`fallback=invalid_decision`) e qualquer outro erro,
//!    inclusive pânico, também (`fallback=error`).
//!
//! A queda é a regra de bolso simples (`HeuristicAgent(seed)`, `game_entropy ^ sha1(hero_id)`),
//! decidida na hora, **sem** vaga. Se ela também falha, o bot para (`heuristic fallback also failed`).
//! As linhas de log têm o texto do Python, e as métricas (`BoundedComputeMetrics`) são do processo.
//!
//! O que o Python não faz e aqui vale: a busca abandonada **para** (o pedido de parar a acorda a
//! cada 8 passos do simulador), em vez de seguir até o fim na thread; e a partida que fecha no
//! meio de uma busca a para do mesmo jeito, sem esperar a resposta.

use crate::bots::Choice;
use crate::brain::{Brain, Ctx, Failure, decide, fallback_thumb};
use crate::live::panic_message;
use crate::logging::{self, Level};
use goa2_bot::Thumb;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// `PROD_QUEUE_TIMEOUT_SECONDS`: quanto uma decisão espera uma vaga antes de cair.
pub const QUEUE_TIMEOUT: Duration = Duration::from_secs(1);

/// Os dois prazos de uma decisão limitada.
#[derive(Copy, Clone, Debug)]
pub struct Bounds {
    /// A espera pela vaga.
    pub queue: Duration,
    /// O prazo da busca (`decision_timeout_seconds` do `search`).
    pub search: Duration,
}

/// `BoundedComputeMetrics`, do processo todo.
struct Metrics {
    total_calls: AtomicU64,
    fallback_queue_timeout: AtomicU64,
    fallback_search_timeout: AtomicU64,
    fallback_error: AtomicU64,
    fallback_invalid_decision: AtomicU64,
    queue_wait_micros: AtomicU64,
    search_micros: AtomicU64,
    queue_depth: AtomicUsize,
    peak_queue_depth: AtomicUsize,
    late_completions: AtomicU64,
}

static METRICS: Metrics = Metrics {
    total_calls: AtomicU64::new(0),
    fallback_queue_timeout: AtomicU64::new(0),
    fallback_search_timeout: AtomicU64::new(0),
    fallback_error: AtomicU64::new(0),
    fallback_invalid_decision: AtomicU64::new(0),
    queue_wait_micros: AtomicU64::new(0),
    search_micros: AtomicU64::new(0),
    queue_depth: AtomicUsize::new(0),
    peak_queue_depth: AtomicUsize::new(0),
    late_completions: AtomicU64::new(0),
};

/// Uma foto das métricas (os mesmos nomes do Python, os tempos em segundos).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub total_calls: u64,
    pub fallback_queue_timeout: u64,
    pub fallback_search_timeout: u64,
    pub fallback_error: u64,
    pub fallback_invalid_decision: u64,
    pub total_queue_wait_seconds: f64,
    pub total_search_seconds: f64,
    pub current_queue_depth: usize,
    pub peak_queue_depth: usize,
    pub late_completions: u64,
}

pub fn metrics() -> Snapshot {
    let m = &METRICS;
    let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
    Snapshot {
        total_calls: get(&m.total_calls),
        fallback_queue_timeout: get(&m.fallback_queue_timeout),
        fallback_search_timeout: get(&m.fallback_search_timeout),
        fallback_error: get(&m.fallback_error),
        fallback_invalid_decision: get(&m.fallback_invalid_decision),
        total_queue_wait_seconds: get(&m.queue_wait_micros) as f64 / 1e6,
        total_search_seconds: get(&m.search_micros) as f64 / 1e6,
        current_queue_depth: m.queue_depth.load(Ordering::Relaxed),
        peak_queue_depth: m.peak_queue_depth.load(Ordering::Relaxed),
        late_completions: get(&m.late_completions),
    }
}

/// `reset_bounded_compute_metrics`.
pub fn reset_metrics() {
    let m = &METRICS;
    for a in [
        &m.total_calls,
        &m.fallback_queue_timeout,
        &m.fallback_search_timeout,
        &m.fallback_error,
        &m.fallback_invalid_decision,
        &m.queue_wait_micros,
        &m.search_micros,
        &m.late_completions,
    ] {
        a.store(0, Ordering::Relaxed);
    }
    m.peak_queue_depth
        .store(m.queue_depth.load(Ordering::Relaxed), Ordering::Relaxed);
}

fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

fn add_time(counter: &AtomicU64, t: Duration) {
    counter.fetch_add(
        u64::try_from(t.as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

fn say(level: Level, message: &str) {
    logging::emit(level, message);
}

/// O que uma decisão leva para a thread e traz de volta.
pub struct Play {
    pub ctx: Ctx,
    pub brain: Box<Brain>,
    /// O agente de reserva do herói, se já nasceu (nasce na primeira queda).
    pub fallback: Option<Box<Thumb>>,
    pub fallback_seed: u64,
    /// O pedido de parar desta decisão (a partida fechou, o rewind a trocou, o prazo passou).
    pub cancel: Arc<AtomicBool>,
    pub game_id: String,
    /// O id do herói que decide, como o Python o escreve no log (`owner=`).
    pub owner: String,
    /// `Some` só no `ismcts`: o `heuristic` decide direto.
    pub bounds: Option<Bounds>,
}

/// O que volta de uma decisão. O agente volta com ela, para o próximo lance do herói; `None` se a
/// thread se perdeu (o servidor o refaz da semente).
pub struct Finished {
    pub brain: Option<Box<Brain>>,
    pub fallback: Option<Box<Thumb>>,
    pub outcome: Result<Choice, String>,
}

/// O motivo de uma falha, como o texto que o servidor loga ao parar os bots.
fn describe(failure: Failure, owner: &str) -> String {
    match failure {
        Failure::Deadline => "the search deadline passed with no simulation done".into(),
        Failure::Cancelled => "the decision was cancelled".into(),
        Failure::Illegal(why) => format!("illegal bot decision for '{owner}': {why}"),
        Failure::Error(why) => why,
        Failure::Abstain => "the bot has nothing to offer now".into(),
    }
}

/// A decisão na thread: o agente decide, e o pânico dele vira erro (a partida segue).
fn compute(brain: &mut Brain, ctx: &Ctx, cancel: &Arc<AtomicBool>) -> Result<Choice, Failure> {
    brain.set_cancel(cancel);
    let decided = catch_unwind(AssertUnwindSafe(|| brain.decide(ctx)));
    if let Some(warning) = brain.take_warning() {
        say(Level::Warning, &warning);
    }
    match decided {
        Ok(result) => result,
        Err(payload) => Err(Failure::Error(format!(
            "the bot panicked: {}",
            panic_message(payload.as_ref())
        ))),
    }
}

/// `heuristic` e `random`: decidem direto, depois de uma vaga e sem prazo nem queda.
pub async fn run_plain(permits: Arc<Semaphore>, play: Play) -> Finished {
    let Play {
        ctx,
        mut brain,
        fallback,
        cancel,
        owner,
        ..
    } = play;
    let Ok(permit) = permits.acquire_owned().await else {
        return Finished {
            brain: Some(brain),
            fallback,
            outcome: Err("the bot limit was closed".into()),
        };
    };
    let joined = tokio::task::spawn_blocking(move || {
        // A vaga volta quando a decisão acaba, com ou sem pânico.
        let _permit = permit;
        let result = compute(&mut brain, &ctx, &cancel);
        (brain, result)
    })
    .await;
    match joined {
        Ok((brain, result)) => Finished {
            brain: Some(brain),
            fallback,
            outcome: result.map_err(|f| describe(f, &owner)),
        },
        Err(e) => Finished {
            brain: None,
            fallback,
            outcome: Err(format!("the bot thread failed: {e}")),
        },
    }
}

/// A regra de bolso simples decide no lugar da busca (`_fallback_inspect`). Sem vaga: o Python também
/// não pede.
async fn fall_back(
    ctx: Ctx,
    fallback: Option<Box<Thumb>>,
    seed: u64,
    game_id: &str,
    owner: &str,
    reason: &str,
) -> (Option<Box<Thumb>>, Result<Choice, String>) {
    let joined = tokio::task::spawn_blocking(move || {
        let mut thumb = fallback.unwrap_or_else(|| fallback_thumb(&ctx.game, seed));
        let decided = catch_unwind(AssertUnwindSafe(|| decide(&mut *thumb, &ctx)));
        (thumb, decided)
    })
    .await;
    let failed = |why: String| {
        say(
            Level::Error,
            &format!(
                "ismcts: heuristic fallback also failed game={game_id} owner={owner} \
                 reason={reason}\n{why}"
            ),
        );
        why
    };
    match joined {
        Ok((thumb, Ok(Ok(choice)))) => (Some(thumb), Ok(choice)),
        Ok((thumb, Ok(Err(failure)))) => (Some(thumb), Err(failed(describe(failure, owner)))),
        Ok((thumb, Err(payload))) => (
            Some(thumb),
            Err(failed(format!(
                "the fallback panicked: {}",
                panic_message(payload.as_ref())
            ))),
        ),
        Err(e) => (
            None,
            Err(failed(format!("the fallback thread failed: {e}"))),
        ),
    }
}

/// `bounded_inspect_next_decision` para um agente de busca.
pub async fn run_bounded(permits: Arc<Semaphore>, play: Play) -> Finished {
    let Play {
        ctx,
        mut brain,
        fallback,
        fallback_seed,
        cancel,
        game_id,
        owner,
        bounds,
    } = play;
    let bounds = bounds.unwrap_or(Bounds {
        queue: QUEUE_TIMEOUT,
        search: Duration::from_secs(5),
    });
    let m = &METRICS;
    bump(&m.total_calls);
    let depth = m.queue_depth.fetch_add(1, Ordering::Relaxed) + 1;
    m.peak_queue_depth.fetch_max(depth, Ordering::Relaxed);
    let queued = Instant::now();
    let acquired = tokio::time::timeout(bounds.queue, permits.acquire_owned()).await;
    m.queue_depth.fetch_sub(1, Ordering::Relaxed);
    let queue_wait = queued.elapsed();
    add_time(&m.queue_wait_micros, queue_wait);

    let permit = match acquired {
        Err(_) => {
            bump(&m.fallback_queue_timeout);
            say(
                Level::Info,
                &format!(
                    "ismcts: fallback=queue_timeout game={game_id} owner={owner} \
                     queue_wait={:.3}s",
                    queue_wait.as_secs_f64()
                ),
            );
            let (fallback, outcome) = fall_back(
                ctx,
                fallback,
                fallback_seed,
                &game_id,
                &owner,
                "queue_timeout",
            )
            .await;
            return Finished {
                brain: Some(brain),
                fallback,
                outcome,
            };
        }
        Ok(Err(_)) => {
            return Finished {
                brain: Some(brain),
                fallback,
                outcome: Err("the bot limit was closed".into()),
            };
        }
        Ok(Ok(permit)) => permit,
    };
    // A partida fechou enquanto esperava a vaga: nada a calcular.
    if cancel.load(Ordering::Relaxed) {
        return Finished {
            brain: Some(brain),
            fallback,
            outcome: Err(describe(Failure::Cancelled, &owner)),
        };
    }

    let started = Instant::now();
    let (job_ctx, job_cancel) = (ctx.clone(), Arc::clone(&cancel));
    let mut handle = tokio::task::spawn_blocking(move || {
        // A vaga fica com a thread até ela acabar, mesmo abandonada: é o teto de buscas.
        let _permit = permit;
        let result = compute(&mut brain, &job_ctx, &job_cancel);
        (brain, result)
    });
    let timeout = bounds.search.as_secs_f64();
    let wall = |t: Instant| t.elapsed().as_secs_f64();

    match tokio::time::timeout(bounds.search, &mut handle).await {
        // A thread devolveu a tempo.
        Ok(Ok((brain, result))) => {
            let search_wall = started.elapsed();
            add_time(&m.search_micros, search_wall);
            let reason = match result {
                Ok(choice) => {
                    say(
                        Level::Debug,
                        &format!(
                            "ismcts: ok game={game_id} owner={owner} queue_wait={:.3}s \
                             search_wall={:.3}s",
                            queue_wait.as_secs_f64(),
                            search_wall.as_secs_f64()
                        ),
                    );
                    return Finished {
                        brain: Some(brain),
                        fallback,
                        outcome: Ok(choice),
                    };
                }
                Err(Failure::Cancelled) => {
                    return Finished {
                        brain: Some(brain),
                        fallback,
                        outcome: Err(describe(Failure::Cancelled, &owner)),
                    };
                }
                Err(Failure::Abstain) => {
                    return Finished {
                        brain: Some(brain),
                        fallback,
                        outcome: Err(describe(Failure::Abstain, &owner)),
                    };
                }
                Err(Failure::Deadline) => {
                    bump(&m.fallback_search_timeout);
                    say(
                        Level::Info,
                        &format!(
                            "ismcts: fallback=search_timeout source=internal_deadline \
                             game={game_id} owner={owner} search_wait={:.3}s timeout={timeout:.3}s",
                            search_wall.as_secs_f64()
                        ),
                    );
                    "internal_deadline"
                }
                Err(Failure::Illegal(why)) => {
                    bump(&m.fallback_invalid_decision);
                    say(
                        Level::Warning,
                        &format!(
                            "ismcts: fallback=invalid_decision game={game_id} owner={owner} \
                             reason={why} search_wall={:.3}s",
                            search_wall.as_secs_f64()
                        ),
                    );
                    "invalid_decision"
                }
                Err(Failure::Error(why)) => {
                    bump(&m.fallback_error);
                    say(
                        Level::Error,
                        &format!(
                            "ismcts: fallback=error game={game_id} owner={owner} \
                             search_wall={:.3}s\n{why}",
                            search_wall.as_secs_f64()
                        ),
                    );
                    "error"
                }
            };
            let (fallback, outcome) =
                fall_back(ctx, fallback, fallback_seed, &game_id, &owner, reason).await;
            Finished {
                brain: Some(brain),
                fallback,
                outcome,
            }
        }
        // A thread se perdeu (o `catch_unwind` da decisão não pega isto): o agente foi com ela.
        Ok(Err(joined)) => {
            let search_wall = started.elapsed();
            add_time(&m.search_micros, search_wall);
            bump(&m.fallback_error);
            say(
                Level::Error,
                &format!(
                    "ismcts: fallback=error game={game_id} owner={owner} search_wall={:.3}s\n\
                     the search thread failed: {joined}",
                    search_wall.as_secs_f64()
                ),
            );
            let (fallback, outcome) =
                fall_back(ctx, fallback, fallback_seed, &game_id, &owner, "error").await;
            Finished {
                brain: None,
                fallback,
                outcome,
            }
        }
        // O prazo passou e a thread ainda busca: a decisão cai, a busca recebe o pedido de parar e
        // o resultado dela, quando vier, é descartado.
        Err(_) => {
            bump(&m.fallback_search_timeout);
            say(
                Level::Info,
                &format!(
                    "ismcts: fallback=search_timeout game={game_id} owner={owner} \
                     search_wait={:.3}s timeout={timeout:.3}s",
                    wall(started)
                ),
            );
            cancel.store(true, Ordering::Relaxed);
            let fell = fall_back(
                ctx,
                fallback,
                fallback_seed,
                &game_id,
                &owner,
                "search_timeout",
            );
            let (fell, late) = tokio::join!(fell, &mut handle);
            bump(&m.late_completions);
            say(
                Level::Info,
                &format!(
                    "ismcts: late_completion (dropped) game={game_id} owner={owner} \
                     search_wall={:.3}s",
                    wall(started)
                ),
            );
            let (fallback, outcome) = fell;
            Finished {
                brain: late.ok().map(|(brain, _)| brain),
                fallback,
                outcome,
            }
        }
    }
}
