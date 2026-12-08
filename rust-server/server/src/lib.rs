//! Servidor REST e WebSocket do Guards of Atlantis II sobre o motor `goa2`.
//!
//! Só entrada e saída: rotas, WebSocket, a tarefa de cada partida, o registro, os tokens. A regra
//! do jogo, a sessão (`session`), a visão (`view`) e o filtro de visibilidade (`visibility`) são
//! do motor. O desenho está em `docs/pesquisa/servidor-rust.md`.

pub mod config;
pub mod history;
pub mod ids;
pub mod live;
pub mod overrides;
pub mod registry;
pub mod rest;
pub mod store;
pub mod ws;

use axum::Router;
use axum::routing::{get, post};
use registry::Registry;
use std::sync::Arc;

/// As rotas do servidor.
pub fn app(registry: Arc<Registry>) -> Router {
    Router::new()
        .route("/heroes", get(rest::heroes))
        .route("/heroes/metadata", get(rest::heroes_metadata))
        .route("/drafts/maps", get(rest::draft_maps))
        .route("/games", post(rest::create_game))
        .route("/games/{id}/spectator-token", get(rest::spectator_token))
        .route(
            "/games/{id}/overrides/history",
            get(rest::overrides_history),
        )
        .route("/games/{id}/ws", get(ws::game_ws))
        .fallback(rest::not_found)
        .method_not_allowed_fallback(rest::method_not_allowed)
        .with_state(registry)
}
