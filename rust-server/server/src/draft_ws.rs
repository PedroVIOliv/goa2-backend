//! O WebSocket do draft (`GET /drafts/{id}/ws?token=`, `server/draft_ws.py`): **só leitura**. Quem
//! muda o rascunho é o REST; cada mudança manda a `STATE_UPDATE` de cada um a todos os sockets
//! (`draft_registry`). De entrada só vale `{"type": "GET_VIEW"}`, que pede o estado de novo.
//!
//! **Diferenças de propósito do Python** (seção 7 do desenho): link inválido fecha com 4001, 4003
//! ou 4004 depois do handshake em vez de HTTP 403 (decisão 3 do Jonathan, igual à partida); um
//! socket novo do mesmo token de jogador derruba o antigo com 4002 (o Python deixa o antigo aberto e
//! mudo); JSON que não é objeto recebe o `ERROR` de somente leitura (o Python cai em `AttributeError`
//! e fecha a conexão); `NaN` no JSON é "Invalid JSON"; e o mesmo teto de mensagens por segundo do
//! WebSocket da partida.

use crate::draft_registry::ConnectFault;
use crate::live::Out;
use crate::rest::{Reg, query_param};
use crate::store;
use crate::ws::{CLOSE_WAIT, Gate, PING_EVERY, RateGate, close};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::Uri;
use axum::response::Response;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval, timeout};

pub async fn draft_ws(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    uri: Uri,
    upgrade: WebSocketUpgrade,
) -> Response {
    let token = query_param(&uri, "token").unwrap_or_default();
    let config = &reg.config;
    upgrade
        .max_message_size(config.max_message_bytes)
        .max_frame_size(config.max_message_bytes)
        .read_buffer_size(16 * 1024)
        .write_buffer_size(0)
        .on_upgrade(move |socket| serve(socket, reg, draft_id, token))
}

/// A resposta a uma mensagem do cliente: `GET_VIEW` pede o estado; o resto é erro.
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
    mut socket: WebSocket,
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
        Err(ConnectFault::InvalidToken) => return close(&mut socket, 4001, "Invalid token").await,
        Err(ConnectFault::TokenMismatch) => {
            return close(&mut socket, 4003, "Token does not match draft").await;
        }
        Err(ConnectFault::TooManySpectators) => {
            return close(&mut socket, 1013, "Try again later").await;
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
                    if socket.send(Message::Text(text.as_ref().into())).await.is_err() {
                        break;
                    }
                }
                Some(Out::Close(code, reason)) => {
                    close(&mut socket, code, reason).await;
                    break;
                }
                // O rascunho soltou este socket (fila cheia) ou saiu da memória.
                None => {
                    close(&mut socket, 1013, "Try again later").await;
                    break;
                }
            },
            incoming = socket.recv() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text.as_str().to_string(),
                    Some(Ok(Message::Binary(bytes))) => String::from_utf8_lossy(&bytes).into_owned(),
                    Some(Ok(Message::Pong(_))) => {
                        waiting_pong = false;
                        continue;
                    }
                    Some(Ok(Message::Ping(_))) => continue,
                    Some(Ok(Message::Close(_))) => {
                        // O tungstenite só manda a resposta ao `Close` do cliente na próxima leitura.
                        let _ = timeout(CLOSE_WAIT, socket.recv()).await;
                        break;
                    }
                    None => break,
                    Some(Err(e)) => {
                        if e.to_string().contains("too long") || e.to_string().contains("Space limit") {
                            close(&mut socket, 1009, "Message too big").await;
                        }
                        break;
                    }
                };
                match gate.admit(Instant::now()) {
                    Gate::Pass => {}
                    Gate::Warn => {
                        let error = r#"{"type":"ERROR","detail":"Rate limit exceeded"}"#;
                        if socket.send(Message::Text(error.into())).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    Gate::Drop => continue,
                    Gate::Close => {
                        close(&mut socket, 1008, "Rate limit exceeded").await;
                        break;
                    }
                }
                let reply = match answer(&text) {
                    Reply::Error(error) => error,
                    Reply::View => match reg.drafts.state_message(&who, store::now_secs()) {
                        Ok(message) => message.to_string(),
                        Err(_) => {
                            close(&mut socket, 4004, "Draft not found").await;
                            break;
                        }
                    },
                };
                if socket.send(Message::Text(reply.into())).await.is_err() {
                    break;
                }
            }
            _ = ticker.tick() => {
                if waiting_pong {
                    break;
                }
                waiting_pong = true;
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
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
