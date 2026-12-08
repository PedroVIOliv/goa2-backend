//! O relógio de uma partida com tempo, do lado do servidor: o estado do relógio ao lado do `State`
//! (nunca dentro dele, nunca recriado pelo rewind), a fonte de tempo, o sorteio das escolhas
//! automáticas e o prazo que a tarefa da partida espera no `select!`.
//!
//! A conta e o coordenador são do motor (`goa2::engine::clock`), puros. Aqui só mora o que é do
//! processo: ler a hora, guardar o prazo como `Instant` e o sorteio.

use goa2::engine::clock::{Clock, TimeControl};
use serde_json::Value;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A hora em milissegundos desde 1970 (o `time.time_ns() // 1_000_000` do Python). Os testes
/// trocam esta função por uma que anda quando eles mandam (`Live::with_time_source`).
pub type NowMs = Arc<dyn Fn() -> i64 + Send + Sync>;

/// O relógio de parede.
pub fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// O sorteio das escolhas automáticas: `n` opções, devolve um índice. Os testes põem um que
/// responde sempre o mesmo.
pub type Pick = Box<dyn FnMut(usize) -> usize + Send>;

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// O sorteio de verdade: o aleatório do sistema semeia um gerador pequeno (`splitmix64`). A
/// escolha automática não é segredo de ninguém, então não precisa de mais que isso.
pub fn system_pick() -> Pick {
    let seed = crate::ids::random_u128().map_or_else(
        |_| u64::try_from(wall_ms()).unwrap_or(1),
        |s| (s as u64) ^ ((s >> 64) as u64),
    );
    let mut state = seed;
    Box::new(move |n| {
        if n <= 1 {
            0
        } else {
            (splitmix(&mut state) % n as u64) as usize
        }
    })
}

/// O relógio e tudo o que a tarefa da partida precisa dele.
pub struct TimedGame {
    pub config: TimeControl,
    /// `time_control` como vai na visão (`model_dump(mode="json")`): não muda na partida.
    pub config_json: Value,
    pub clock: Clock,
    pub pick: Pick,
    /// Quando o próximo jogador ativo fica sem tempo (ms desde 1970); `None` se nada age sobre
    /// isso (partida só de aviso, parada, pausada, esperando). É o único prazo do relógio.
    pub due_at_ms: Option<i64>,
    /// O mesmo prazo no relógio do processo, que é o que o `select!` da tarefa espera.
    pub deadline: Option<Instant>,
}

impl TimedGame {
    pub fn new(config: TimeControl, clock: Clock) -> TimedGame {
        TimedGame {
            config_json: config.to_json(),
            config,
            clock,
            pick: system_pick(),
            due_at_ms: None,
            deadline: None,
        }
    }

    /// Recalcula o prazo a partir do estado do relógio, no instante `at` (ms). `Instant::now()` só
    /// entra aqui, nunca no motor.
    pub fn arm(&mut self, at: i64) {
        self.due_at_ms = self.clock.ms_until_next_exhaustion().map(|ms| {
            self.clock
                .last_settled_at_ms
                .unwrap_or(at)
                .saturating_add(ms)
        });
        self.deadline = self.due_at_ms.map(|due| {
            let wait = u64::try_from(due.saturating_sub(at)).unwrap_or(0);
            Instant::now() + Duration::from_millis(wait)
        });
    }

    /// O prazo venceu: pelo relógio do processo (a tarefa acordou) ou pela hora injetada (teste).
    pub fn is_due(&self, now_ms: i64) -> bool {
        self.due_at_ms
            .is_some_and(|due| now_ms >= due || self.deadline.is_some_and(|d| Instant::now() >= d))
    }
}
