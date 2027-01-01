//! The draft WebSocket (`GET /drafts/{id}/ws?token=`, `server/draft_ws.py`): **read-only**. Whoever
//! changes the draft is REST; each change sends each one's `STATE_UPDATE` to all the sockets
//! (`draft_registry`). Of input only `{"type": "GET_VIEW"}` counts, which asks for the state again.
//!
//! **Intentional differences from Python** (section 7 of the design): an invalid link closes with 4001, 4003
//! or 4004 after the handshake instead of HTTP 403 (Jonathan's decision 3, same as the game); a new
//! socket of the same player token drops the old one with 4002 (Python leaves the old one open and
//! mute); JSON that is not an object receives the read-only `ERROR` (Python falls into `AttributeError`
//! and closes the connection); `NaN` in the JSON is "Invalid JSON"; and the same cap on messages per second as the
//! game's WebSocket.

use crate::draft_registry::ConnectFault;
use crate::live::Out;
use crate::rest::{Reg, query_param};
use crate::socket::{Incoming, Socket, Upgrade};
use crate::store;
use crate::ws::{Gate, PING_EVERY, RateGate};
use axum::extract::{Path, State};
use axum::http::Uri;
use axum::response::Response;
use bytes::Bytes;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval};

pub async fn draft_ws(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    uri: Uri,
    upgrade: Upgrade,
) -> Response {
    let token = query_param(&uri, "token").unwrap_or_default();
    let (deflate, ceiling) = (reg.deflate.clone(), reg.config.max_message_bytes);
    upgrade.accept(&deflate, ceiling, move |socket| {
        serve(socket, reg, draft_id, token)
    })
}

/// The answer to a client message: `GET_VIEW` asks for the state; the rest is an error.
enum Reply {
    View,
    Error(String),
}

fn answer(text: &str) -> Reply {
    let error = |detail: &str| Reply::Error(json!({"type": "ERROR", "detail": detail}).to_string());
    match serde_json::from_str::<Value>(text) {
        Err(_) => error("Invalid JSON"),
        Ok(data) if data.get("type") == Some(&Value::String("GET_VIEW".into())) => Reply::View,
        Ok(_) => error(
            "Draft WS is read-only; mutate via REST. Send {\"type\": \"GET_VIEW\"} to refresh.",
        ),
    }
}

async fn serve(
    mut socket: Socket,
    reg: Arc<crate::registry::Registry>,
    draft_id: String,
    token: String,
) {
    let conn = reg.next_conn_id();
    let (out_tx, mut out_rx) = mpsc::channel::<Out>(reg.config.out_queue);
    let who = match reg
        .drafts
        .connect(&draft_id, &token, conn, out_tx, store::now_secs())
    {
        Ok(who) => who,
        Err(ConnectFault::InvalidToken) => return socket.close(4001, "Invalid token").await,
        Err(ConnectFault::TokenMismatch) => {
            return socket.close(4003, "Token does not match draft").await;
        }
        Err(ConnectFault::TooManySpectators) => {
            return socket.close(1013, "Try again later").await;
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
                // The draft dropped this socket (full queue) or left memory.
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
                let reply = match answer(&text) {
                    Reply::Error(error) => error,
                    Reply::View => match reg.drafts.state_message(&who, store::now_secs()) {
                        Ok(message) => message,
                        Err(_) => {
                            socket.close(4004, "Draft not found").await;
                            break;
                        }
                    },
                };
                if !socket.send_text(Bytes::from(reply)).await {
                    break;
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
    reg.drafts.disconnect(&draft_id, conn);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_get_view_asks_for_the_state_and_everything_else_is_an_error() {
        assert!(matches!(answer(r#"{"type":"GET_VIEW"}"#), Reply::View));
        assert!(matches!(
            answer(r#"{"type": "GET_VIEW", "x": 1}"#),
            Reply::View
        ));
        let invalid = r#"{"type":"ERROR","detail":"Invalid JSON"}"#;
        for text in ["", "nope", "{", "{\"type\": NaN}"] {
            assert!(
                matches!(answer(text), Reply::Error(e) if e == invalid),
                "{text}"
            );
        }
        let read_only = r#"{"type":"ERROR","detail":"Draft WS is read-only; mutate via REST. Send {\"type\": \"GET_VIEW\"} to refresh."}"#;
        for text in [
            r#"{"type":"CLAIM"}"#,
            r#"{}"#,
            r#"[]"#,
            r#"null"#,
            r#""GET_VIEW""#,
            r#"7"#,
            r#"{"type":["GET_VIEW"]}"#,
        ] {
            assert!(
                matches!(answer(text), Reply::Error(e) if e == read_only),
                "{text}"
            );
        }
    }
}
