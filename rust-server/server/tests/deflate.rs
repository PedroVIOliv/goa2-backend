//! WebSocket compression (F9): `permessage-deflate` negotiated as the browser offers, server messages
//! compressed with no window between one and another, compressed client messages accepted,
//! offers the server does not fulfill refused without dropping the connection and the size cap holding
//! after decompressing. The server is the real one, on a port, spoken to by the client of
//! `support/net.rs`. The parity check against Python is the probe `tools/servidor/gravar_sessao.py`.

use goa2_server::config::Config;
#[path = "support/net.rs"]
mod net;
use net::{Ws, create, start, ws_path};
use serde_json::{Value, json};

/// What Chrome, Firefox and Safari send.
const BROWSER: &str = "permessage-deflate; client_max_window_bits";

/// What the server answers to it: no window between messages in both directions.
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

/// The response's `Sec-WebSocket-Extensions` header, if any.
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

    // The first message is the whole view: compressed, and much smaller than the text.
    let (first, wire) = ws.recv_raw();
    assert!(first.compressed, "the view comes out with RSV1");
    let text = first.text();
    assert!(text.starts_with(r#"{"type":"STATE_UPDATE""#));
    assert!(
        wire * 3 < text.len(),
        "{wire} bytes on the wire for {} of text",
        text.len()
    );

    // The view request again too.
    ws.send(&json!({"type": "GET_VIEW"}));
    assert_eq!(ws.recv().unwrap()["type"], "STATE_UPDATE");

    // A short message is not worth the deflate state: it goes out as plain text.
    ws.send_text("not JSON");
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
    // Two in a row: each client message is compressed on its own (`client_no_context_takeover`).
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
    // The same offer, with the server's 15-bit window and the takeover notices, works.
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

    // At the exact cap, compressed, it passes.
    let (mut ok, _) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    ok.recv().unwrap();
    ok.send_deflated(&pad(2048));
    assert_eq!(ok.recv().unwrap()["type"], "STATE_UPDATE");

    // One byte above: 1009, even with the wire far below the cap.
    let (mut big, _) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    big.recv().unwrap();
    big.send_deflated(&pad(2049));
    assert_eq!(big.recv().unwrap_err().0, 1009);

    // A bomb (1 MiB of `x` fits in ~1 KB compressed) does not get past a 1009 close.
    let (mut bomb, _) = Ws::connect_with(addr, &ws_path(&game, &token), Some(BROWSER));
    bomb.recv().unwrap();
    bomb.send_deflated(&pad(1 << 20));
    assert_eq!(bomb.recv().unwrap_err().0, 1009);
}
