//! The minimal client of the server tests: brings up the real server on a port, speaks HTTP and
//! WebSocket with only the standard library. Included with `#[path]` by `http.rs` and `room.rs`.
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
    let registry = Registry::new(config).expect("registry");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        // With the address of whoever connected, like the binary: the creation limit is per IP.
        let service = app(registry).into_make_service_with_connect_info::<SocketAddr>();
        let _ = axum::serve(listener, service).await;
    });
    addr
}

/// `(status, body)` of a request with `Connection: close`.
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

/// Like `http`, with extra request headers and the response header returned.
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
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

pub const NEW_GAME: &str = r#"{"map_name":"forgotten_island","red_heroes":["Arien"],"blue_heroes":["Brogan"],"game_type":"LONG"}"#;

pub fn create(addr: SocketAddr) -> Value {
    let (status, body) = http(addr, "POST", "/games", Some(NEW_GAME), None);
    assert_eq!(status, 201, "{body}");
    json_of(&body)
}

/// A masked text frame (the mask is fixed), of any size.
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

/// A message compressed as `permessage-deflate` requires (RFC 7692, 7.2.1): raw deflate, flushed
/// with `Z_SYNC_FLUSH`, without the four final bytes `00 00 ff ff`. No window between messages.
pub fn deflate(data: &[u8]) -> Vec<u8> {
    let mut compress = Compress::new(Compression::new(6), false);
    // Plenty of room for the worst case (data that does not compress): one call consumes everything.
    let mut out = Vec::with_capacity(data.len() + data.len() / 8 + 1024);
    compress
        .compress_vec(data, &mut out, FlushCompress::Sync)
        .expect("deflate");
    assert_eq!(compress.total_in(), data.len() as u64);
    assert!(out.ends_with(&[0, 0, 0xff, 0xff]));
    out.truncate(out.len() - 4);
    out
}

/// The opposite: puts back the four bytes and decompresses. `None` if the stream is broken.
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

/// A server frame, already decompressed: the opcode, whether it came compressed (RSV1) and the content.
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

/// A minimal WebSocket client: masked text frames, unmasked server frames.
/// Messages with RSV1 are decompressed (the extension only comes if `connect_with` offered it).
pub struct Ws(pub TcpStream);

impl Ws {
    pub fn connect(addr: SocketAddr, path: &str) -> Ws {
        Ws::connect_with(addr, path, None).0
    }

    /// Connects offering `extensions` (the `Sec-WebSocket-Extensions` value); also returns the
    /// response header, to see what the server accepted.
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

    /// A text frame with the given text, of any size (the mask is fixed).
    pub fn send_text(&mut self, text: &str) {
        self.send_frame(0x81, text.as_bytes());
    }

    /// A compressed text frame (RSV1): only valid if the extension was negotiated.
    pub fn send_deflated(&mut self, text: &str) {
        self.send_frame(0xc1, &deflate(text.as_bytes()));
    }

    /// A masked frame with this first byte (`0x81` text, `0x82` binary).
    pub fn send_frame(&mut self, first: u8, payload: &[u8]) {
        self.send_raw(&frame_with(first, payload));
    }

    /// Already assembled bytes (several frames in a single `write`).
    pub fn send_raw(&mut self, bytes: &[u8]) {
        self.0.write_all(bytes).unwrap();
    }

    /// The next frame if there is already something to read (waits about 50 ms); `None` if there is not.
    pub fn try_next(&mut self) -> Option<Result<Value, (u16, String)>> {
        self.0
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut byte = [0u8; 1];
        let ready = match self.0.peek(&mut byte) {
            Ok(0) => return Some(Err((1006, "connection closed without notice".into()))),
            Ok(_) => true,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                false
            }
            Err(e) => panic!("read error: {e}"),
        };
        self.0
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        ready.then(|| self.recv())
    }

    /// The next data or close frame, with the bytes it took on the wire (just the
    /// content, without the frame header). The protocol ping is answered and skipped, the pong is only skipped.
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
                // The server drops whoever does not answer the protocol ping (20 s, then 20 s).
                self.send_frame(0x8a, &payload);
                continue;
            }
            if opcode == 10 {
                continue;
            }
            let compressed = head[0] & 0x40 != 0;
            let on_wire = payload.len();
            if compressed {
                payload = inflate(&payload).expect("compressed message from the server");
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

    /// The next frame: `Ok(JSON)` of text or `Err((code, reason))` of close.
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
            other => panic!("unexpected frame (opcode {other})"),
        }
    }
}

pub fn ws_path(game: &str, token: &str) -> String {
    format!("/games/{game}/ws?token={token}")
}
