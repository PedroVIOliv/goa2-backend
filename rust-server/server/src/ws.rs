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
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::Uri;
use axum::response::Response;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{Instant, interval, timeout};

/// Ping do protocolo a cada 20 s e queda sem resposta no ping seguinte (os padrões do uvicorn).
const PING_EVERY: Duration = Duration::from_secs(20);
/// Quanto esperar o `Close` do outro lado depois de mandar o nosso.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

pub async fn game_ws(
    State(reg): Reg,
    Path(game_id): Path<String>,
    uri: Uri,
    upgrade: WebSocketUpgrade,
) -> Response {
    let token = query_param(&uri, "token").unwrap_or_default();
    let config = &reg.config;
    // Buffers pequenos: o padrão do tungstenite é 128 KiB de leitura e de escrita por conexão.
    upgrade
        .max_message_size(config.max_message_bytes)
        .max_frame_size(config.max_message_bytes)
        .read_buffer_size(16 * 1024)
        .write_buffer_size(0)
        .on_upgrade(move |socket| serve(socket, reg, game_id, token))
}

async fn close(socket: &mut WebSocket, code: u16, reason: &'static str) {
    close_with(socket, code, reason.into()).await;
}

async fn close_with(socket: &mut WebSocket, code: u16, reason: String) {
    let frame = CloseFrame {
        code,
        reason: reason.into(),
    };
    if socket.send(Message::Close(Some(frame))).await.is_err() {
        return;
    }
    // Espera o `Close` do cliente (ou o fim da conexão): sair logo pode derrubar o TCP antes de
    // ele ler o nosso.
    let _ = timeout(CLOSE_WAIT, async {
        while let Some(Ok(_)) = socket.recv().await {}
    })
    .await;
}

async fn serve(mut socket: WebSocket, reg: Arc<Registry>, game_id: String, token: String) {
    let Some((token_game, seat)) = reg.resolve_token(&token) else {
        return close(&mut socket, 4001, "Invalid token").await;
    };
    if token_game != game_id {
        return close(&mut socket, 4003, "Token does not match game").await;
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
            Err(GameError::NotFound) => return close(&mut socket, 4004, "Game not found").await,
            Err(GameError::Busy) => return close(&mut socket, 1013, "Try again later").await,
            Err(GameError::Unrecoverable(why)) => {
                // A mesa lê o motivo no `ERROR` e o fechamento diz que não adianta reconectar.
                let error = serde_json::json!({
                    "type": "ERROR",
                    "detail": format!("The game could not be restored from its log: {why}"),
                });
                let _ = socket.send(Message::Text(error.to_string().into())).await;
                return close(&mut socket, 1011, "Game could not be restored").await;
            }
        };
        match commands.send(join).await {
            Ok(()) => break commands,
            Err(mpsc::error::SendError(back)) if tries < 2 => {
                join = back;
                tries += 1;
            }
            Err(_) => return close(&mut socket, 1011, "Game is gone").await,
        }
    };

    let limit = reg.config.max_msgs_per_sec;
    let mut window_start = Instant::now();
    let mut in_window = 0u32;
    let mut windows_over = 0u32;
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
                // A partida soltou esta conexão (fila cheia) ou morreu.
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
                        // Quadro acima do teto (`Capacity`) fecha com 1009; o resto é conexão caída.
                        if e.to_string().contains("too long") || e.to_string().contains("Space limit") {
                            close(&mut socket, 1009, "Message too big").await;
                        }
                        break;
                    }
                };
                if limit > 0 {
                    if window_start.elapsed() >= Duration::from_secs(1) {
                        windows_over = if in_window > limit { windows_over + 1 } else { 0 };
                        window_start = Instant::now();
                        in_window = 0;
                    }
                    in_window += 1;
                    if in_window > limit {
                        if windows_over >= 1 {
                            close(&mut socket, 1008, "Rate limit exceeded").await;
                            break;
                        }
                        if in_window == limit + 1 {
                            let error = r#"{"type":"ERROR","detail":"Rate limit exceeded"}"#;
                            if socket.send(Message::Text(error.into())).await.is_err() {
                                break;
                            }
                        }
                        continue;
                    }
                }
                // Fila de comandos cheia: o autor recebe `ERROR`, a partida não espera por ele.
                if commands.try_send(Cmd::Text { conn, text }).is_err() {
                    let error = r#"{"type":"ERROR","detail":"Server busy, try again"}"#;
                    if socket.send(Message::Text(error.into())).await.is_err() {
                        break;
                    }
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
    // Se a fila de comandos estiver cheia por muito tempo, esperar aqui é o certo: sair sem avisar
    // deixaria a conexão na lista da partida.
    let _ = commands.send(Cmd::Leave { conn }).await;
}
