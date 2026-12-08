//! O cliente mínimo dos testes de servidor: sobe o servidor de verdade numa porta, fala HTTP e
//! WebSocket só com a biblioteca padrão. Incluído com `#[path]` por `http.rs` e `room.rs`.
#![allow(dead_code)]

use goa2_server::app;
use goa2_server::config::Config;
use goa2_server::registry::Registry;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

pub async fn start(config: Config) -> SocketAddr {
    let registry = Registry::new(config).expect("registro");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("porta");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        // Com o endereço de quem conectou, como o binário: o limite de criação é por IP.
        let service = app(registry).into_make_service_with_connect_info::<SocketAddr>();
        let _ = axum::serve(listener, service).await;
    });
    addr
}

/// `(status, corpo)` de um pedido com `Connection: close`.
pub fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    auth: Option<&str>,
) -> (u16, String) {
    let (status, _, body) = http_full(addr, method, path, body, auth, &[]);
    (status, body)
}

/// Como `http`, com cabeçalhos a mais no pedido e o cabeçalho da resposta de volta.
pub fn http_full(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
    auth: Option<&str>,
    extra: &[(&str, &str)],
) -> (u16, String, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let body = body.unwrap_or("");
    let auth = auth
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let extra: String = extra.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nContent-Type: application/json\r\n{auth}{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(request.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head.to_string(), body.to_string())
}

pub fn json_of(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("não é JSON ({e}): {text}"))
}

pub const NEW_GAME: &str = r#"{"map_name":"forgotten_island","red_heroes":["Arien"],"blue_heroes":["Brogan"],"game_type":"LONG"}"#;

pub fn create(addr: SocketAddr) -> Value {
    let (status, body) = http(addr, "POST", "/games", Some(NEW_GAME), None);
    assert_eq!(status, 201, "{body}");
    json_of(&body)
}

/// Um quadro de texto mascarado (a máscara é fixa), de qualquer tamanho.
pub fn frame(payload: &[u8]) -> Vec<u8> {
    frame_with(0x81, payload)
}

fn frame_with(first: u8, payload: &[u8]) -> Vec<u8> {
    let mask = [1u8, 2, 3, 4];
    let mut frame = vec![first];
    match payload.len() {
        n if n < 126 => frame.push(0x80 | n as u8),
        n if n < 65_536 => {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(&mask);
    frame.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    frame
}

/// Um cliente de WebSocket mínimo: quadros de texto mascarados, quadros do servidor sem máscara.
pub struct Ws(pub TcpStream);

impl Ws {
    pub fn connect(addr: SocketAddr, path: &str) -> Ws {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        s.write_all(request.as_bytes()).unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 101"));
        Ws(s)
    }

    pub fn send(&mut self, value: &Value) {
        self.send_text(&serde_json::to_string(value).unwrap());
    }

    /// Um quadro de texto com o texto dado, de qualquer tamanho (a máscara é fixa).
    pub fn send_text(&mut self, text: &str) {
        self.send_frame(0x81, text.as_bytes());
    }

    /// Um quadro mascarado com este primeiro byte (`0x81` texto, `0x82` binário).
    pub fn send_frame(&mut self, first: u8, payload: &[u8]) {
        self.send_raw(&frame_with(first, payload));
    }

    /// Bytes já montados (vários quadros num só `write`).
    pub fn send_raw(&mut self, bytes: &[u8]) {
        self.0.write_all(bytes).unwrap();
    }

    /// O próximo quadro se já há algo a ler (espera uns 50 ms); `None` se não há.
    pub fn try_next(&mut self) -> Option<Result<Value, (u16, String)>> {
        self.0
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut byte = [0u8; 1];
        let ready = match self.0.peek(&mut byte) {
            Ok(0) => return Some(Err((1006, "conexão fechada sem aviso".into()))),
            Ok(_) => true,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                false
            }
            Err(e) => panic!("erro de leitura: {e}"),
        };
        self.0
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        ready.then(|| self.recv())
    }

    /// O próximo quadro: `Ok(JSON)` de texto ou `Err((código, motivo))` de fechamento.
    pub fn recv(&mut self) -> Result<Value, (u16, String)> {
        loop {
            let mut head = [0u8; 2];
            self.0.read_exact(&mut head).unwrap();
            let mut len = u64::from(head[1] & 0x7f);
            if len == 126 {
                let mut b = [0u8; 2];
                self.0.read_exact(&mut b).unwrap();
                len = u64::from(u16::from_be_bytes(b));
            } else if len == 127 {
                let mut b = [0u8; 8];
                self.0.read_exact(&mut b).unwrap();
                len = u64::from_be_bytes(b);
            }
            let mut payload = vec![0u8; len as usize];
            self.0.read_exact(&mut payload).unwrap();
            match head[0] & 0x0f {
                1 => return Ok(json_of(std::str::from_utf8(&payload).unwrap())),
                8 => {
                    let code = u16::from_be_bytes([payload[0], payload[1]]);
                    return Err((code, String::from_utf8_lossy(&payload[2..]).into_owned()));
                }
                _ => continue, // ping do protocolo
            }
        }
    }
}

pub fn ws_path(game: &str, token: &str) -> String {
    format!("/games/{game}/ws?token={token}")
}
