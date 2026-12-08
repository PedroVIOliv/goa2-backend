//! A conexão WebSocket do servidor (F9): a biblioteca de WebSocket (`yawc`) atrás de quatro
//! operações (`recv`, `send_text`, `ping`, `close`), e a negociação do `permessage-deflate`.
//!
//! As rotas (`ws.rs`, `draft_ws.rs`) só falam com `Socket`; trocar a biblioteca é mexer neste
//! arquivo. A escolha, por medição, está em `docs/pesquisa/servidor-rust.md` (seção 1).
//!
//! **Compressão.** Como o uvicorn, o servidor aceita `permessage-deflate` de quem o oferece (os
//! navegadores sempre oferecem) e comprime cada mensagem que sai. Diferenças de propósito (seção
//! 7 do desenho): a resposta leva `server_no_context_takeover` e `client_no_context_takeover`
//! (cada mensagem é comprimida sozinha, e o estado do deflate, de uns 400 KB, só existe durante o
//! envio, numa reserva comum a todas as conexões, em vez de ficar preso a cada uma como no
//! uvicorn); em mensagens de 60 a 100 KB isso custa 2% a 3% de bytes a mais. O nível é medido
//! (`GOA2_WS_DEFLATE_LEVEL`, padrão 2).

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

/// Quanto esperar o `Close` do outro lado depois de mandar o nosso.
pub const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Mensagens menores que isto (em bytes) saem sem compressão (o `PING`, o `ERROR` e o eco do `POINTER` não
/// encolhem, e comprimir custa o estado do deflate); a extensão permite escolher por mensagem.
const COMPRESS_FROM: usize = 128;

/// O nível do deflate e a reserva de estados que as conexões dividem.
///
/// Sem `context takeover` nenhuma conexão guarda estado entre mensagens: o compressor (e o
/// descompressor, para o que o cliente manda) é tirado da reserva para uma mensagem e devolvido.
/// A memória cresce com os envios ao mesmo tempo (no máximo um por thread de trabalho), não com as
/// conexões abertas; a reserva guarda no máximo `pool` estados parados de cada tipo.
#[derive(Clone, Debug)]
pub struct Deflate {
    level: u32,
    pool: DeflatePool,
}

impl Deflate {
    /// `level` de 1 a 9; `0` desliga (a extensão nunca é aceita).
    pub fn new(level: u32) -> Deflate {
        // Uma compressão por thread de trabalho ao mesmo tempo, no máximo.
        let workers = std::thread::available_parallelism().map_or(2, usize::from);
        Deflate {
            level: level.min(9),
            pool: DeflatePool::new(workers.clamp(2, 8)),
        }
    }

    pub fn level(&self) -> u32 {
        self.level
    }

    /// As opções de uma conexão: tamanho máximo da mensagem recebida (`max_message_bytes` passa, um
    /// byte a mais fecha com 1009), texto UTF-8 conferido na entrada e a compressão.
    pub fn options(&self, max_message_bytes: usize) -> Options {
        // A biblioteca fecha quando o quadro chega ao teto (`>=`), então o teto dela é um acima.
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

/// A oferta de `permessage-deflate` do cliente, reduzida ao que a biblioteca cumpre.
///
/// Devolve o cabeçalho que a biblioteca deve ver, ou `None` se a extensão não deve ser negociada
/// (o servidor responde sem ela, que é o que a RFC 7692 permite a quem não aceita os termos):
/// - uma oferta com parâmetro que não conhecemos ou com `server_max_window_bits` menor que 15 é
///   recusada (a janela do compressor é sempre de 15 bits);
/// - `client_max_window_bits`, com ou sem valor, é só a capacidade do cliente: some da oferta e o
///   servidor responde sem ele, e o cliente comprime com a janela inteira;
/// - com várias ofertas, vale a primeira aceitável.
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

/// O extrator do upgrade: o da biblioteca, depois de a oferta de extensões ser reduzida por
/// `acceptable_offer`. Sem pedido de upgrade válido, responde 400 (como o extrator do axum).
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
    /// Aceita o upgrade e entrega o socket a `serve`, numa tarefa à parte. A resposta (101, com a
    /// extensão que foi aceita) é o que a rota devolve.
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
                    // Só termina depois de a resposta sair e a conexão virar WebSocket.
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

/// O que `recv` entrega.
#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    /// Uma mensagem de texto (ou binária lida como texto, como o Python faz com JSON válido).
    Text(String),
    /// A resposta ao nosso `ping`.
    Pong,
    /// O cliente pediu o fim. A resposta já está na fila da biblioteca: `settle` a manda.
    Close,
    /// `Ping` do cliente (a biblioteca já respondeu) e o que não importa.
    Other,
}

/// Por que a leitura falhou. Nos dois casos a biblioteca já pôs o `Close` dela na fila: `settle`
/// o manda.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// Mensagem acima do teto: fecha com 1009.
    TooBig,
    /// Protocolo quebrado, UTF-8 inválido, conexão caída.
    Gone,
}

/// Uma conexão WebSocket. `S` é o fluxo de baixo (o upgrade do hyper no servidor; um `duplex` ou um
/// ralo nos testes e na régua).
pub struct Socket<S = HttpStream> {
    ws: WebSocket<S>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Socket<S> {
    pub fn new(ws: WebSocket<S>) -> Socket<S> {
        Socket { ws }
    }

    /// A próxima coisa que o cliente mandou. `None`: a conexão acabou. Cancelável (serve num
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

    /// Manda uma mensagem de texto já montada (a mesma alocação que está na fila, sem copiar).
    /// `false`: a conexão caiu.
    pub async fn send_text(&mut self, text: Bytes) -> bool {
        self.ws.send(Frame::text(text)).await.is_ok()
    }

    /// Um `ping` do protocolo, sem dados. `false`: a conexão caiu.
    pub async fn ping(&mut self) -> bool {
        self.ws.send(Frame::ping(Bytes::new())).await.is_ok()
    }

    /// Fecha com `code` e `reason` e espera o `Close` do cliente (ou o fim da conexão): sair logo
    /// pode derrubar o TCP antes de ele ler o nosso.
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

    /// Depois de `Incoming::Close` ou de uma `Failure`: manda o que a biblioteca deixou na fila (a
    /// resposta ao `Close` do cliente, ou o `Close` do erro). A biblioteca só o escreve na próxima
    /// leitura.
    pub async fn settle(&mut self) {
        let _ = timeout(CLOSE_WAIT, self.ws.next_frame()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_offer_is_accepted_without_the_window_it_cannot_ask_for() {
        // O que o Chrome, o Firefox e o Safari mandam.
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
        // Janela de 15 bits é a nossa: serve. Menor, não: o cliente decodificaria com a janela dele.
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
        // Várias ofertas: a primeira que dá.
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
