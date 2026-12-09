//! The server's WebSocket connection (F9): the WebSocket library (`yawc`) behind four
//! operations (`recv`, `send_text`, `ping`, `close`), and the `permessage-deflate` negotiation.
//!
//! The routes (`ws.rs`, `draft_ws.rs`) only talk to `Socket`; swapping the library is a change to this
//! file. The choice, by measurement, is in `docs/pesquisa/servidor-rust.md` (section 1).
//!
//! **Compression.** Like uvicorn, the server accepts `permessage-deflate` from whoever offers it (browsers
//! always offer it) and compresses every message that goes out. Intentional differences (section
//! 7 of the design): the response carries `server_no_context_takeover` and `client_no_context_takeover`
//! (each message is compressed on its own, and the deflate state, about 400 KB, only exists during
//! sending, in a pool shared by all connections, instead of staying tied to each one as in
//! uvicorn); on messages of 60 to 100 KB this costs 2% to 3% more bytes. The level is measured
//! (`GOA2_WS_DEFLATE_LEVEL`, default 2).

use bytes::Bytes;
use futures::SinkExt;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;
use yawc::close::CloseCode;
use yawc::frame::{Frame, OpCode};
use yawc::{
    CompressionLevel, DeflateOptions, DeflatePool, HttpStream, IncomingUpgrade, Options, WebSocket,
    WebSocketError,
};

/// How long to wait for the other side's `Close` after sending ours.
pub const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Messages smaller than this (in bytes) go out uncompressed (the `PING`, the `ERROR` and the `POINTER` echo do not
/// shrink, and compressing costs deflate state); the extension allows choosing per message.
const COMPRESS_FROM: usize = 128;

/// The deflate level and the state pool that the connections share.
///
/// Without `context takeover` no connection keeps state between messages: the compressor (and the
/// decompressor, for what the client sends) is taken from the pool for one message and returned.
/// Memory grows with the sends at the same time (at most one per worker thread), not with the
/// open connections; the pool keeps at most `pool` idle states of each kind.
#[derive(Clone, Debug)]
pub struct Deflate {
    level: u32,
    pool: DeflatePool,
}

impl Deflate {
    /// `level` from 1 to 9; `0` turns off (the extension is never accepted).
    pub fn new(level: u32) -> Deflate {
        // One compression per worker thread at the same time, at most.
        let workers = std::thread::available_parallelism().map_or(2, usize::from);
        Deflate {
            level: level.min(9),
            pool: DeflatePool::new(workers.clamp(2, 8)),
        }
    }

    pub fn level(&self) -> u32 {
        self.level
    }

    /// A connection's options: maximum size of the received message (`max_message_bytes` passes, one
    /// byte more closes with 1009), UTF-8 text checked on input and the compression.
    pub fn options(&self, max_message_bytes: usize) -> Options {
        // The library closes when the frame reaches the cap (`>=`), so its cap is one above.
        let ceiling = max_message_bytes.saturating_add(1);
        let mut options = Options::default()
            .with_max_payload_read(ceiling)
            .with_max_read_buffer(ceiling)
            .with_utf8();
        if self.level > 0 {
            options.compression = Some(DeflateOptions {
                level: CompressionLevel::new(self.level),
                server_no_context_takeover: true,
                client_no_context_takeover: true,
                compression_threshold: COMPRESS_FROM,
                pool: Some(self.pool.clone()),
                ..DeflateOptions::default()
            });
        }
        options
    }
}

/// The client's `permessage-deflate` offer, reduced to what the library fulfills.
///
/// Returns the header the library should see, or `None` if the extension must not be negotiated
/// (the server answers without it, which is what RFC 7692 allows whoever does not accept the terms):
/// - an offer with a parameter we do not know or with `server_max_window_bits` less than 15 is
///   refused (the compressor's window is always 15 bits);
/// - `client_max_window_bits`, with or without a value, is only the client's capability: it disappears from the offer and the
///   server answers without it, and the client compresses with the full window;
/// - with several offers, the first acceptable one counts.
fn acceptable_offer(header: &str) -> Option<String> {
    'offers: for offer in header.split(',') {
        let mut parts = offer.split(';').map(str::trim);
        if parts.next() != Some("permessage-deflate") {
            continue;
        }
        let mut kept = String::from("permessage-deflate");
        for param in parts {
            let (name, value) = match param.split_once('=') {
                Some((n, v)) => (n.trim(), Some(v.trim().trim_matches('"'))),
                None => (param, None),
            };
            match (name, value) {
                ("client_no_context_takeover" | "server_no_context_takeover", None) => {
                    kept.push_str("; ");
                    kept.push_str(name);
                }
                ("client_max_window_bits", _) => {}
                ("server_max_window_bits", Some("15")) => {}
                _ => continue 'offers,
            }
        }
        return Some(kept);
    }
    None
}

/// The upgrade extractor: the library's, after the extensions offer is reduced by
/// `acceptable_offer`. With no valid upgrade request, it answers 400 (like axum's extractor).
pub struct Upgrade(IncomingUpgrade);

impl<S: Sync> axum::extract::FromRequestParts<S> for Upgrade {
    type Rejection = axum::http::StatusCode;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        use axum::http::header::SEC_WEBSOCKET_EXTENSIONS;
        let offers: Vec<String> = parts
            .headers
            .get_all(SEC_WEBSOCKET_EXTENSIONS)
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_owned))
            .collect();
        parts.headers.remove(SEC_WEBSOCKET_EXTENSIONS);
        if let Some(kept) = offers.iter().find_map(|o| acceptable_offer(o))
            && let Ok(value) = kept.parse()
        {
            parts.headers.insert(SEC_WEBSOCKET_EXTENSIONS, value);
        }
        IncomingUpgrade::from_request_parts(parts, state)
            .await
            .map(Upgrade)
    }
}

impl Upgrade {
    /// Accepts the upgrade and hands the socket to `serve`, in a separate task. The response (101, with the
    /// extension that was accepted) is what the route returns.
    pub fn accept<F, Fut>(
        self,
        deflate: &Deflate,
        max_message_bytes: usize,
        serve: F,
    ) -> axum::response::Response
    where
        F: FnOnce(Socket) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        use axum::response::IntoResponse;
        match self.0.upgrade(deflate.options(max_message_bytes)) {
            Ok((response, upgraded)) => {
                tokio::spawn(async move {
                    // Only ends after the response goes out and the connection becomes a WebSocket.
                    if let Ok(ws) = upgraded.await {
                        serve(Socket::new(ws)).await;
                    }
                });
                response.into_response()
            }
            Err(_) => axum::http::StatusCode::BAD_REQUEST.into_response(),
        }
    }
}

/// What `recv` delivers.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    /// A text message (or binary read as text, as Python does with valid JSON).
    Text(String),
    /// The answer to our `ping`.
    Pong,
    /// The client asked for the end. The answer is already in the library's queue: `settle` sends it.
    Close,
    /// The client's `Ping` (the library already answered) and what does not matter.
    Other,
}

/// Why the read failed. In both cases the library already put its `Close` in the queue: `settle`
/// sends it.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// Message above the cap: closes with 1009.
    TooBig,
    /// Broken protocol, invalid UTF-8, dropped connection.
    Gone,
}

/// A WebSocket connection. `S` is the underlying stream (hyper's upgrade on the server; a `duplex` or a
/// sink in the tests and in the benchmark).
pub struct Socket<S = HttpStream> {
    ws: WebSocket<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Socket<S> {
    pub fn new(ws: WebSocket<S>) -> Socket<S> {
        Socket { ws }
    }

    /// The next thing the client sent. `None`: the connection ended. Cancelable (serves in a
    /// `select!`).
    pub async fn recv(&mut self) -> Option<Result<Incoming, Failure>> {
        match self.ws.next_frame().await {
            Ok(frame) => Some(Ok(match frame.opcode() {
                OpCode::Text => match std::str::from_utf8(frame.payload()) {
                    Ok(text) => Incoming::Text(text.to_owned()),
                    Err(_) => return Some(Err(Failure::Gone)),
                },
                OpCode::Binary => {
                    Incoming::Text(String::from_utf8_lossy(frame.payload()).into_owned())
                }
                OpCode::Pong => Incoming::Pong,
                OpCode::Close => Incoming::Close,
                OpCode::Ping | OpCode::Continuation => Incoming::Other,
            })),
            Err(WebSocketError::ConnectionClosed) => None,
            Err(WebSocketError::FrameTooLarge) => Some(Err(Failure::TooBig)),
            Err(_) => Some(Err(Failure::Gone)),
        }
    }

    /// Sends an already-built text message (the same allocation that is in the queue, without copying).
    /// `false`: the connection dropped.
    pub async fn send_text(&mut self, text: Bytes) -> bool {
        self.ws.send(Frame::text(text)).await.is_ok()
    }

    /// A protocol `ping`, with no data. `false`: the connection dropped.
    pub async fn ping(&mut self) -> bool {
        self.ws.send(Frame::ping(Bytes::new())).await.is_ok()
    }

    /// Closes with `code` and `reason` and waits for the client's `Close` (or the end of the connection): leaving at once
    /// may drop the TCP before it reads ours.
    pub async fn close(&mut self, code: u16, reason: &str) {
        if self
            .ws
            .send(Frame::close(CloseCode::from(code), reason.as_bytes()))
            .await
            .is_err()
        {
            return;
        }
        let _ = timeout(CLOSE_WAIT, async {
            while let Some(Ok(_)) = self.recv().await {}
        })
        .await;
    }

    /// After `Incoming::Close` or a `Failure`: sends what the library left in the queue (the
    /// answer to the client's `Close`, or the error's `Close`). The library only writes it on the next
    /// read.
    pub async fn settle(&mut self) {
        let _ = timeout(CLOSE_WAIT, self.ws.next_frame()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_offer_is_accepted_without_the_window_it_cannot_ask_for() {
        // What Chrome, Firefox and Safari send.
        assert_eq!(
            acceptable_offer("permessage-deflate; client_max_window_bits").as_deref(),
            Some("permessage-deflate")
        );
        assert_eq!(
            acceptable_offer("permessage-deflate").as_deref(),
            Some("permessage-deflate")
        );
        assert_eq!(
            acceptable_offer("permessage-deflate; client_max_window_bits=12").as_deref(),
            Some("permessage-deflate")
        );
    }

    #[test]
    fn takeover_flags_pass_and_a_window_the_compressor_cannot_honour_is_refused() {
        assert_eq!(
            acceptable_offer(
                "permessage-deflate; client_no_context_takeover; server_no_context_takeover"
            )
            .as_deref(),
            Some("permessage-deflate; client_no_context_takeover; server_no_context_takeover")
        );
        // A 15-bit window is ours: it serves. Smaller, no: the client would decode with its own window.
        assert_eq!(
            acceptable_offer("permessage-deflate; server_max_window_bits=15").as_deref(),
            Some("permessage-deflate")
        );
        assert_eq!(
            acceptable_offer("permessage-deflate; server_max_window_bits=10"),
            None
        );
        assert_eq!(
            acceptable_offer("permessage-deflate; server_max_window_bits"),
            None
        );
    }

    #[test]
    fn unknown_parameters_other_extensions_and_junk_decline_the_offer() {
        assert_eq!(acceptable_offer("permessage-deflate; bogus=1"), None);
        assert_eq!(acceptable_offer("x-webkit-deflate-frame"), None);
        assert_eq!(acceptable_offer(""), None);
        assert_eq!(acceptable_offer("permessage-deflater"), None);
        // Several offers: the first that works.
        assert_eq!(
            acceptable_offer(
                "permessage-deflate; bogus, permessage-deflate; client_max_window_bits"
            )
            .as_deref(),
            Some("permessage-deflate")
        );
        assert_eq!(
            acceptable_offer("foo, permessage-deflate").as_deref(),
            Some("permessage-deflate")
        );
    }
}
