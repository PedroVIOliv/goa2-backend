//! A compressão do WebSocket (F9): `permessage-deflate` negociado como o navegador oferece, mensagens
//! do servidor comprimidas sem janela entre uma e outra, mensagens comprimidas do cliente aceitas,
//! ofertas que o servidor não cumpre recusadas sem derrubar a conexão e o teto de tamanho valendo
//! depois de descomprimir. O servidor é o de verdade, numa porta, falado pelo cliente de
//! `support/net.rs`. A conferência contra o Python é a sonda `tools/servidor/gravar_sessao.py`.

use goa2_server::config::Config;
#[path = "support/net.rs"]
mod net;
use net::{Ws, create, start, ws_path};
use serde_json::{Value, json};

/// O que o Chrome, o Firefox e o Safari mandam.
const BROWSER: &str = "permessage-deflate; client_max_window_bits";

/// O que o servidor responde a ela: sem janela entre mensagens nos dois sentidos.
const ANSWER: &str = "permessage-deflate; server_no_context_takeover; client_no_context_takeover";

fn tokens(created: &Value) -> (String, String) {
    (
        created["game_id"].as_str().unwrap().to_string(),
        created["player_tokens"][0]["token"]
            .as_str()
            .unwrap()
            .to_string(),
    )
}

/// O cabeçalho `Sec-WebSocket-Extensions` da resposta, se houver.
fn extensions(head: &str) -> Option<String> {
    head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("sec-websocket-extensions")
            .then(|| value.trim().to_string())
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_offer_gets_deflate_and_the_updates_arrive_compressed() {
    let addr = start(Config::default()).await;
    let (game, token) = tokens(&create(addr));
    let (mut ws, head) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    assert_eq!(extensions(&head).as_deref(), Some(ANSWER), "{head}");

    // A primeira mensagem é a visão inteira: comprimida, e bem menor que o texto.
    let (first, wire) = ws.recv_raw();
    assert!(first.compressed, "a visão sai com RSV1");
    let text = first.text();
    assert!(text.starts_with(r#"{"type":"STATE_UPDATE""#));
    assert!(
        wire * 3 < text.len(),
        "{wire} bytes no fio para {} de texto",
        text.len()
    );

    // O pedido de visão de novo também.
    ws.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(ws.recv().unwrap()["type"], "STATE_UPDATE");

    // Mensagem curta não vale o estado do deflate: sai como texto puro.
    ws.send_text("não é JSON");
    let (error, _) = ws.recv_raw();
    assert!(!error.compressed);
    assert_eq!(error.text(), r#"{"type":"ERROR","detail":"Invalid JSON"}"#);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compressed_message_from_the_client_is_understood() {
    let addr = start(Config::default()).await;
    let (game, token) = tokens(&create(addr));
    let (mut ws, head) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    assert!(extensions(&head).is_some());
    ws.recv().unwrap();
    // Duas seguidas: cada mensagem do cliente é comprimida sozinha (`client_no_context_takeover`).
    for _ in 0..2 {
        ws.send_deflated(r#"{"type":"GET_VIEW"}"#);
        assert_eq!(ws.recv().unwrap()["type"], "STATE_UPDATE");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_an_offer_or_with_the_level_at_zero_nothing_is_negotiated() {
    let addr = start(Config::default()).await;
    let (game, token) = tokens(&create(addr));
    let (mut plain, head) = Ws::connect_with(addr, &ws_path(&game, &token), None);
    assert_eq!(extensions(&head), None, "{head}");
    assert!(!plain.recv_raw().0.compressed);

    let off = start(Config {
        ws_deflate_level: 0,
        ..Config::default()
    })
    .await;
    let (game, token) = tokens(&create(off));
    let (mut ws, head) = Ws::connect_with(off, &ws_path(&game, &token), Some(BROWSER));
    assert_eq!(extensions(&head), None, "{head}");
    assert!(!ws.recv_raw().0.compressed);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offer_the_server_cannot_honour_is_answered_without_the_extension() {
    let addr = start(Config::default()).await;
    let (game, token) = tokens(&create(addr));
    for offer in [
        "permessage-deflate; server_max_window_bits=10",
        "permessage-deflate; bogus=1",
        "x-webkit-deflate-frame",
    ] {
        let (mut ws, head) = Ws::connect_with(addr, &ws_path(&game, &token), Some(offer));
        assert_eq!(extensions(&head), None, "{offer}: {head}");
        assert!(!ws.recv_raw().0.compressed, "{offer}");
    }
    // A mesma oferta, com a janela de 15 bits do servidor e os avisos de takeover, serve.
    let offer = "permessage-deflate; server_max_window_bits=15; client_no_context_takeover";
    let (_, head) = Ws::connect_with(addr, &ws_path(&game, &token), Some(offer));
    assert!(extensions(&head).is_some(), "{head}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ceiling_counts_the_decompressed_message() {
    let addr = start(Config {
        max_message_bytes: 2048,
        ..Config::default()
    })
    .await;
    let (game, token) = tokens(&create(addr));
    let pad = |size: usize| {
        let base = r#"{"type":"GET_VIEW","pad":""}"#.len();
        format!(
            r#"{{"type":"GET_VIEW","pad":"{}"}}"#,
            "x".repeat(size - base)
        )
    };

    // No teto exato, comprimida, passa.
    let (mut ok, _) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    ok.recv().unwrap();
    ok.send_deflated(&pad(2048));
    assert_eq!(ok.recv().unwrap()["type"], "STATE_UPDATE");

    // Um byte acima: 1009, mesmo com o fio muito abaixo do teto.
    let (mut big, _) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    big.recv().unwrap();
    big.send_deflated(&pad(2049));
    assert_eq!(big.recv().unwrap_err().0, 1009);

    // Uma bomba (1 MiB de `x` cabe em ~1 KB comprimido) não passa de um fecho 1009.
    let (mut bomb, _) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    bomb.recv().unwrap();
    bomb.send_deflated(&pad(1 << 20));
    assert_eq!(bomb.recv().unwrap_err().0, 1009);
}
