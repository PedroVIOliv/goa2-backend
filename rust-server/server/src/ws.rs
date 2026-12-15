//! The game's WebSocket (`GET /games/{id}/ws?token=`): one task per connection, which only binds the
//! socket to the game task (`live`). It has no game rule.
//!
//! **Intentional difference from Python** (Jonathan's decision 3, 2026-12-07): an invalid link is not
//! refused with HTTP 403 before the handshake. The server accepts and closes with 4001 (`Invalid token`),
//! 4003 (`Token does not match game`) or 4004 (`Game not found`), which is what the frontend expects
//! in order to show "invalid link" and stop reconnecting.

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

/// Protocol ping every 20 s and a drop with no answer at the following ping (uvicorn's defaults).
pub(crate) const PING_EVERY: Duration = Duration::from_secs(20);

/// A connection's message pace (`GOA2_MAX_MSGS_PER_SEC`; zero turns it off): a 1 s window.
/// Past the cap, the author receives an `ERROR` (once per window) and the rest of the window is
/// discarded; two seconds in a row above it, the connection closes (1008). A silence of a whole
/// window zeroes the count: two separate bursts are not "two seconds in a row".
pub struct RateGate {
    limit: u32,
    window_start: Instant,
    in_window: u32,
    windows_over: u32,
}

/// What to do with the message that arrived.
#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    /// Goes on to the game.
    Pass,
    /// The first above the window's cap: answers `ERROR` and discards.
    Warn,
    /// Above the cap: discards silently.
    Drop,
    /// Two seconds in a row above: closes with 1008.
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
            // Only the immediately preceding window counts for "in a row".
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
    // The game may be only on disk (comes back from the log here) or be leaving memory right now (the queue
    // closes between finding the game and entering it): in that case it asks again, and it comes back.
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
                // The table reads the reason in the `ERROR` and the close says it is no use reconnecting.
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
                // The game dropped this connection (full queue) or died.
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
                    // The answer to the client's `Close` (or the error's `Close`: 1009 if the message
                    // went past the cap) only goes out on the next read.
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
                // Full command queue: the author receives `ERROR`, the game does not wait for them.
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
    // If the command queue stays full for a long time, waiting here is right: leaving without warning
    // would leave the connection in the game's list.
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
        // The next window, also above: closes on the first excess message.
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
        // A whole window of silence: the next burst warns again, does not close.
        let later = burst(&mut gate, t0 + s(2), 5);
        assert_eq!(
            later,
            [Gate::Pass, Gate::Pass, Gate::Pass, Gate::Warn, Gate::Drop]
        );
        // Within the cap in every window: always passes.
        let mut polite = RateGate::new(3, t0);
        for second in 0..10 {
            assert!(
                burst(&mut polite, t0 + s(second), 3)
                    .iter()
                    .all(|g| *g == Gate::Pass)
            );
        }
        // A zero cap turns it off.
        let mut off = RateGate::new(0, t0);
        assert!(burst(&mut off, t0, 1000).iter().all(|g| *g == Gate::Pass));
    }
}
