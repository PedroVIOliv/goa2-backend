//! REST and WebSocket server of Guards of Atlantis II on top of the `goa2` engine.
//!
//! Only input and output: routes, WebSocket, each game's task, the registry, the tokens. The game
//! rule, the session (`session`), the view (`view`) and the visibility filter (`visibility`) belong
//! to the engine. The design is in `docs/pesquisa/servidor-rust.md`.

pub mod bot_spec;
pub mod bots;
pub mod bounded;
pub mod brain;
pub mod bugs;
pub mod config;
pub mod cors;
pub mod draft;
pub mod draft_registry;
pub mod draft_ws;
pub mod history;
pub mod ids;
pub mod live;
pub mod logging;
pub mod model;
pub mod overrides;
pub mod rate_limit;
pub mod registry;
pub mod replays;
pub mod rest;
pub mod rest_bugs;
pub mod rest_draft;
pub mod rest_game;
pub mod rest_replay;
pub mod shares;
pub mod socket;
pub mod store;
pub mod textlog;
pub mod timed;
pub mod verify;
pub mod ws;

use axum::Router;
use axum::routing::{delete, get, patch, post};
use registry::Registry;
use std::sync::Arc;

/// The server's routes. The admin ones (`/replays`, `/shares`, `/bug-reports`) are only
/// registered with `GOA2_REPLAY_API` or `GOA2_ADMIN_TOKEN`: without them the omniscient view does not exist.
pub fn app(registry: Arc<Registry>) -> Router {
    let admin = registry.config.admin != config::Admin::Off;
    let router = Router::new()
        .route("/heroes", get(rest::heroes))
        .route("/heroes/metadata", get(rest::heroes_metadata))
        .route("/drafts/maps", get(rest::draft_maps))
        .route("/drafts/modes", get(rest_draft::modes))
        .route("/drafts", post(rest_draft::create))
        .route("/drafts/{id}", get(rest_draft::get))
        .route("/drafts/{id}/settings", patch(rest_draft::settings))
        .route("/drafts/{id}/join", post(rest_draft::join))
        .route("/drafts/{id}/team", post(rest_draft::team))
        .route("/drafts/{id}/leave-team", post(rest_draft::leave_team))
        .route(
            "/drafts/{id}/randomize-teams",
            post(rest_draft::randomize_teams),
        )
        .route("/drafts/{id}/captain", post(rest_draft::captain))
        .route("/drafts/{id}/start", post(rest_draft::start))
        .route("/drafts/{id}/action", post(rest_draft::action))
        .route("/drafts/{id}/claim", post(rest_draft::claim))
        .route("/drafts/{id}/ws", get(draft_ws::draft_ws))
        .route("/games", post(rest::create_game))
        .route("/games/{id}", get(rest_game::view))
        .route("/games/{id}/ready", post(rest_game::ready))
        .route("/games/{id}/cards", post(rest_game::commit_card))
        .route("/games/{id}/uncommit", post(rest_game::uncommit))
        .route("/games/{id}/pass", post(rest_game::pass))
        .route("/games/{id}/planning-done", post(rest_game::planning_done))
        .route("/games/{id}/input", post(rest_game::input))
        .route("/games/{id}/advance", post(rest_game::advance))
        .route("/games/{id}/rollback", post(rest_game::rollback))
        .route("/games/{id}/cheats/gold", post(rest_game::cheats_gold))
        .route("/games/{id}/spectator-token", get(rest::spectator_token))
        .route("/overrides/schema", get(rest::overrides_schema))
        .route(
            "/games/{id}/overrides/history",
            get(rest::overrides_history),
        )
        .route("/games/{id}/ws", get(ws::game_ws))
        .route("/games/{id}/share", post(rest_replay::create_player_share))
        .route("/games/{id}/bug-reports", post(rest_bugs::submit))
        // The link's token is the credential: whoever receives the link is not an administrator.
        .route("/shared/{token}", get(rest_replay::shared_meta))
        .route("/shared/{token}/state", get(rest_replay::shared_state));
    let router = if admin {
        router
            .route("/replays", get(rest_replay::list_replays))
            .route("/replays/{id}", get(rest_replay::replay_meta))
            .route("/replays/{id}/state", get(rest_replay::replay_state))
            .route(
                "/replays/{id}/share",
                post(rest_replay::create_replay_share),
            )
            .route("/shares", get(rest_replay::list_shares))
            .route("/shares/{token}", delete(rest_replay::revoke_share))
            .route("/bug-reports", get(rest_bugs::list))
            .route(
                "/bug-reports/{id}",
                patch(rest_bugs::update).delete(rest_bugs::delete),
            )
    } else {
        router
    };
    let cors = registry.config.cors.clone();
    let router = router
        .fallback(rest::not_found)
        .method_not_allowed_fallback(rest::method_not_allowed);
    // CORS sits outside everything, including the 404 and the 405 (Python's `app.add_middleware`).
    let router = match cors {
        Some(cors) => router.layer(axum::middleware::from_fn_with_state(cors, cors::layer)),
        None => router,
    };
    router.with_state(registry)
}
