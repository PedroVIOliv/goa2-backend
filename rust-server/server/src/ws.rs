//! O WebSocket da partida (`GET /games/{id}/ws?token=`): uma tarefa por conexão, que só liga o
//! socket à tarefa da partida (`live`). Não tem regra de jogo.
//!
//! **Diferença de propósito do Python** (decisão 3 do Jonathan, 07/12/2026): link inválido não é
//! recusado com HTTP 403 antes do handshake. O servidor aceita e fecha com 4001 (`Invalid token`),
//! 4003 (`Token does not match game`) ou 4004 (`Game not found`), que é o que o frontend espera
//! para mostrar "link inválido" e parar de reconectar.

use crate::live::{Cmd, Out};
use crate::registry::{GameError, Registry};
use crate::rest::{Reg, query_param};
use crate::socket::{Incoming, Socket, Upgrade};
use axum::extract::{Path, State};
use axum::http::Uri;
use axum::response::Response;
use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval};

/// Ping do protocolo a cada 20 s e queda sem resposta no ping seguinte (os padrões do uvicorn).
pub(crate) const PING_EVERY: Duration = Duration::from_secs(20);

/// O ritmo de mensagens de uma conexão (`GOA2_MAX_MSGS_PER_SEC`; zero desliga): uma janela de 1 s.
/// Passou do teto, o autor recebe um `ERROR` (uma vez por janela) e o resto da janela é
/// descartado; dois segundos seguidos acima, a conexão fecha (1008). Um silêncio de uma janela
/// inteira zera a conta: duas rajadas separadas não são "dois segundos seguidos".
pub struct RateGate {
    limit: u32,
    window_start: Instant,
    in_window: u32,
    windows_over: u32,
}

/// O que fazer com a mensagem que chegou.
#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    /// Segue para a partida.
    Pass,
    /// A primeira acima do teto da janela: responde `ERROR` e descarta.
    Warn,
    /// Acima do teto: descarta calado.
    Drop,
    /// Dois segundos seguidos acima: fecha com 1008.
    Close,
}

impl RateGate {
    pub fn new(limit: u32, now: Instant) -> RateGate {
        RateGate {
            limit,
            window_start: now,
            in_window: 0,
            windows_over: 0,
        }
    }

    pub fn admit(&mut self, now: Instant) -> Gate {
        if self.limit == 0 {
            return Gate::Pass;
        }
        let elapsed = now.saturating_duration_since(self.window_start);
        if elapsed >= Duration::from_secs(1) {
            // Só a janela imediatamente anterior conta para "seguidos".
            let consecutive = elapsed < Duration::from_secs(2) && self.in_window > self.limit;
            self.windows_over = if consecutive {
                self.windows_over + 1
            } else {
                0
            };
            self.window_start = now;
            self.in_window = 0;
        }
        self.in_window = self.in_window.saturating_add(1);
        if self.in_window <= self.limit {
            Gate::Pass
        } else if self.windows_over >= 1 {
            Gate::Close
        } else if self.in_window == self.limit + 1 {
            Gate::Warn
        } else {
            Gate::Drop
        }
    }
}

pub async fn game_ws(
    State(reg): Reg,
    Path(game_id): Path<String>,
    uri: Uri,
    upgrade: Upgrade,
) -> Response {
    let token = query_param(&uri, "token").unwrap_or_default();
    let (deflate, ceiling) = (reg.deflate.clone(), reg.config.max_message_bytes);
    upgrade.accept(&deflate, ceiling, move |socket| {
        serve(socket, reg, game_id, token)
    })
}

async fn serve(mut socket: Socket, reg: Arc<Registry>, game_id: String, token: String) {
    let Some((token_game, seat)) = reg.resolve_token(&token) else {
        return socket.close(4001, "Invalid token").await;
    };
    if token_game != game_id {
        return socket.close(4003, "Token does not match game").await;
    }
    let conn = reg.next_conn_id();
    let (out_tx, mut out_rx) = mpsc::channel::<Out>(reg.config.out_queue);
    // A partida pode estar só no disco (volta do log aqui) ou estar saindo da memória agora (a fila
    // fecha entre achar a partida e entrar nela): nesse caso pede de novo, que ela volta.
    let mut join = Cmd::Join {
        seat,
        conn,
        tx: out_tx,
    };
    let mut tries = 0;
    let commands = loop {
        let commands = match reg.game(&game_id).await {
            Ok(commands) => commands,
            Err(GameError::NotFound) => return socket.close(4004, "Game not found").await,
            Err(GameError::Busy) => return socket.close(1013, "Try again later").await,
            Err(GameError::Unrecoverable(why)) => {
                // A mesa lê o motivo no `ERROR` e o fechamento diz que não adianta reconectar.
                let error = serde_json::json!({
                    "type": "ERROR",
                    "detail": format!("The game could not be restored from its log: {why}"),
                });
                socket.send_text(Bytes::from(error.to_string())).await;
                return socket.close(1011, "Game could not be restored").await;
            }
        };
        match commands.send(join).await {
            Ok(()) => break commands,
            Err(mpsc::error::SendError(back)) if tries < 2 => {
                join = back;
                tries += 1;
            }
            Err(_) => return socket.close(1011, "Game is gone").await,
        }
    };

    let mut gate = RateGate::new(reg.config.max_msgs_per_sec, Instant::now());
    let mut ticker = interval(PING_EVERY);
    ticker.tick().await;
    let mut waiting_pong = false;

    loop {
        tokio::select! {
            out = out_rx.recv() => match out {
                Some(Out::Text(text)) => {
                    if !socket.send_text(text).await {
                        break;
                    }
                }
                Some(Out::Close(code, reason)) => {
                    socket.close(code, reason).await;
                    break;
                }
                // A partida soltou esta conexão (fila cheia) ou morreu.
                None => {
                    socket.close(1013, "Try again later").await;
                    break;
                }
            },
            incoming = socket.recv() => {
                let text = match incoming {
                    Some(Ok(Incoming::Text(text))) => text,
                    Some(Ok(Incoming::Pong)) => {
                        waiting_pong = false;
                        continue;
                    }
                    Some(Ok(Incoming::Other)) => continue,
                    // A resposta ao `Close` do cliente (ou o `Close` do erro: 1009 se a mensagem
                    // passou do teto) só sai na próxima leitura.
                    Some(Ok(Incoming::Close) | Err(_)) => {
                        socket.settle().await;
                        break;
                    }
                    None => break,
                };
                match gate.admit(Instant::now()) {
                    Gate::Pass => {}
                    Gate::Warn => {
                        let error = r#"{"type":"ERROR","detail":"Rate limit exceeded"}"#;
                        if !socket.send_text(Bytes::from_static(error.as_bytes())).await {
                            break;
                        }
                        continue;
                    }
                    Gate::Drop => continue,
                    Gate::Close => {
                        socket.close(1008, "Rate limit exceeded").await;
                        break;
                    }
                }
                // Fila de comandos cheia: o autor recebe `ERROR`, a partida não espera por ele.
                if commands.try_send(Cmd::Text { conn, text }).is_err() {
                    let error = r#"{"type":"ERROR","detail":"Server busy, try again"}"#;
                    if !socket.send_text(Bytes::from_static(error.as_bytes())).await {
                        break;
                    }
                }
            }
            _ = ticker.tick() => {
                if waiting_pong {
                    break;
                }
                waiting_pong = true;
                if !socket.ping().await {
                    break;
                }
            }
        }
    }
    // Se a fila de comandos estiver cheia por muito tempo, esperar aqui é o certo: sair sem avisar
    // deixaria a conexão na lista da partida.
    let _ = commands.send(Cmd::Leave { conn }).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn burst(gate: &mut RateGate, at: Instant, n: u32) -> Vec<Gate> {
        (0..n).map(|_| gate.admit(at)).collect()
    }

    #[test]
    fn over_the_ceiling_warns_once_then_drops_and_two_seconds_in_a_row_close() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut gate = RateGate::new(3, t0);
        let first = burst(&mut gate, t0, 6);
        assert_eq!(
            first,
            [
                Gate::Pass,
                Gate::Pass,
                Gate::Pass,
                Gate::Warn,
                Gate::Drop,
                Gate::Drop
            ]
        );
        // A janela seguinte, também acima: fecha na primeira mensagem de sobra.
        let second = burst(&mut gate, t0 + s(1), 5);
        assert_eq!(
            second,
            [Gate::Pass, Gate::Pass, Gate::Pass, Gate::Close, Gate::Close]
        );
    }

    #[test]
    fn a_quiet_second_resets_the_count_and_a_polite_client_never_hits_it() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut gate = RateGate::new(3, t0);
        burst(&mut gate, t0, 6);
        // Uma janela inteira de silêncio: a rajada seguinte avisa de novo, não fecha.
        let later = burst(&mut gate, t0 + s(2), 5);
        assert_eq!(
            later,
            [Gate::Pass, Gate::Pass, Gate::Pass, Gate::Warn, Gate::Drop]
        );
        // Dentro do teto em todas as janelas: sempre passa.
        let mut polite = RateGate::new(3, t0);
        for second in 0..10 {
            assert!(
                burst(&mut polite, t0 + s(second), 3)
                    .iter()
                    .all(|g| *g == Gate::Pass)
            );
        }
        // Teto zero desliga.
        let mut off = RateGate::new(0, t0);
        assert!(burst(&mut off, t0, 1000).iter().all(|g| *g == Gate::Pass));
    }
}
