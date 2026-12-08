//! O cliente mínimo dos testes de servidor: sobe o servidor de verdade numa porta, fala HTTP e
//! WebSocket só com a biblioteca padrão. Incluído com `#[path]` por `http.rs` e `room.rs`.
#![allow(dead_code)]

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress};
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

/// Uma mensagem comprimida como o `permessage-deflate` pede (RFC 7692, 7.2.1): deflate cru, esvaziado
/// com `Z_SYNC_FLUSH`, sem os quatro bytes finais `00 00 ff ff`. Sem janela entre mensagens.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut compress = Compress::new(Compression::new(6), false);
    // Folga de sobra para o pior caso (dado que não comprime): uma chamada consome tudo.
    let mut out = Vec::with_capacity(data.len() + data.len() / 8 + 1024);
    compress
        .compress_vec(data, &mut out, FlushCompress::Sync)
        .expect("deflate");
    assert_eq!(compress.total_in(), data.len() as u64);
    assert!(out.ends_with(&[0, 0, 0xff, 0xff]));
    out.truncate(out.len() - 4);
    out
}

/// O contrário: devolve os quatro bytes e descomprime. `None` se o fluxo está quebrado.
pub fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut input = data.to_vec();
    input.extend_from_slice(&[0, 0, 0xff, 0xff]);
    let mut decompress = Decompress::new(false);
    let mut out = Vec::with_capacity(data.len() * 8 + 64);
    loop {
        let (in_before, out_before) = (decompress.total_in(), decompress.total_out());
        out.reserve(64 * 1024);
        decompress
            .decompress_vec(
                &input[in_before as usize..],
                &mut out,
                FlushDecompress::Sync,
            )
            .ok()?;
        if decompress.total_in() as usize >= input.len() && out.capacity() > out.len() {
            return Some(out);
        }
        if decompress.total_in() == in_before && decompress.total_out() == out_before {
            return None;
        }
    }
}

/// Um quadro do servidor, já sem a compressão: o opcode, se veio comprimido (RSV1) e o conteúdo.
pub struct Received {
    pub opcode: u8,
    pub compressed: bool,
    pub payload: Vec<u8>,
}

impl Received {
    pub fn text(&self) -> String {
        String::from_utf8(self.payload.clone()).expect("UTF-8")
    }
}

/// Um cliente de WebSocket mínimo: quadros de texto mascarados, quadros do servidor sem máscara.
/// Mensagens com RSV1 são descomprimidas (a extensão só vem se `connect_with` a ofereceu).
pub struct Ws(pub TcpStream);

impl Ws {
    pub fn connect(addr: SocketAddr, path: &str) -> Ws {
        Ws::connect_with(addr, path, None).0
    }

    /// Conecta oferecendo `extensions` (o valor de `Sec-WebSocket-Extensions`); devolve também o
    /// cabeçalho da resposta, para ver o que o servidor aceitou.
    pub fn connect_with(addr: SocketAddr, path: &str, extensions: Option<&str>) -> (Ws, String) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let offer = extensions
            .map(|e| format!("Sec-WebSocket-Extensions: {e}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n{offer}\r\n"
        );
        s.write_all(request.as_bytes()).unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            s.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).into_owned();
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        (Ws(s), head)
    }

    pub fn send(&mut self, value: &Value) {
        self.send_text(&serde_json::to_string(value).unwrap());
    }

    /// Um quadro de texto com o texto dado, de qualquer tamanho (a máscara é fixa).
    pub fn send_text(&mut self, text: &str) {
        self.send_frame(0x81, text.as_bytes());
    }

    /// Um quadro de texto comprimido (RSV1): só vale se a extensão foi negociada.
    pub fn send_deflated(&mut self, text: &str) {
        self.send_frame(0xc1, &deflate(text.as_bytes()));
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

    /// O próximo quadro de dados ou de fechamento, com os bytes que ele ocupou no fio (só o
    /// conteúdo, sem o cabeçalho do quadro). O ping do protocolo é respondido e pulado, o pong só é pulado.
    pub fn recv_raw(&mut self) -> (Received, usize) {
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
            let opcode = head[0] & 0x0f;
            if opcode == 9 {
                // O servidor derruba quem não responde ao ping do protocolo (20 s, depois 20 s).
                self.send_frame(0x8a, &payload);
                continue;
            }
            if opcode == 10 {
                continue;
            }
            let compressed = head[0] & 0x40 != 0;
            let on_wire = payload.len();
            if compressed {
                payload = inflate(&payload).expect("mensagem comprimida do servidor");
            }
            return (
                Received {
                    opcode,
                    compressed,
                    payload,
                },
                on_wire,
            );
        }
    }

    /// O próximo quadro: `Ok(JSON)` de texto ou `Err((código, motivo))` de fechamento.
    pub fn recv(&mut self) -> Result<Value, (u16, String)> {
        let (frame, _) = self.recv_raw();
        match frame.opcode {
            1 => Ok(json_of(&frame.text())),
            8 => {
                let code = u16::from_be_bytes([frame.payload[0], frame.payload[1]]);
                Err((
                    code,
                    String::from_utf8_lossy(&frame.payload[2..]).into_owned(),
                ))
            }
            other => panic!("quadro inesperado (opcode {other})"),
        }
    }
}

pub fn ws_path(game: &str, token: &str) -> String {
    format!("/games/{game}/ws?token={token}")
}
