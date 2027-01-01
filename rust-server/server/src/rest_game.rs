//! The REST routes of the moves (`routes_games.py`): `GET /games/{id}`, `ready`, `cards`, `uncommit`,
//! `pass`, `planning-done`, `input`, `advance`, `rollback` and `cheats/gold`.
//!
//! The order of checks is FastAPI's: **body that is not JSON (422), authentication (401, 403),
//! body fields (422), spectator (403)** and only then the game (`live/rest_side.rs`), which goes
//! through the same transaction as the WebSocket moves. Whoever does not declare a body in Python (`uncommit`,
//! `pass`, `planning-done`, `advance`, `rollback`) does not read the body here either.

use crate::live::{Cmd, RestOp, Seat};
use crate::registry::{GameError, Registry};
use crate::rest::{Reg, bearer, detail, text_response};
use crate::rest_draft::{Fields, model, read_body};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use std::sync::Arc;
use tokio::sync::oneshot;

/// `get_current_player`: the token is from the URL's game.
fn identify(reg: &Registry, headers: &HeaderMap, game_id: &str) -> Result<Seat, Response> {
    let (token_game, seat) = bearer(reg, headers)?;
    if token_game != game_id {
        return Err(detail(
            StatusCode::FORBIDDEN,
            "Token does not match this game",
        ));
    }
    Ok(seat)
}

/// Who plays: the spectator is refused with each route's text.
fn player(seat: Seat, spectator: &'static str) -> Result<Seat, Response> {
    match seat {
        Seat::Hero(_) => Ok(seat),
        Seat::Spectator => Err(detail(StatusCode::FORBIDDEN, spectator)),
    }
}

/// `GameNotFoundError`, which Python returns as 404 with the id.
fn game_error(game_id: &str, error: GameError) -> Response {
    match error {
        GameError::NotFound => detail(StatusCode::NOT_FOUND, format!("Game '{game_id}' not found")),
        other => crate::rest::game_error(game_id, other),
    }
}

/// Hands the operation to the game task and returns its answer.
async fn run(reg: &Arc<Registry>, game_id: &str, seat: Seat, op: RestOp) -> Response {
    // A game that left memory between the `game` and the send (the queue closed) loads again.
    let mut op = Some(op);
    for _ in 0..3 {
        let commands = match reg.game(game_id).await {
            Ok(commands) => commands,
            Err(error) => return game_error(game_id, error),
        };
        let (reply, answer) = oneshot::channel();
        let Some(next) = op.take() else {
            break;
        };
        let cmd = Cmd::Rest {
            seat,
            op: next,
            reply,
        };
        if let Err(failed) = commands.send(cmd).await {
            // The queue closed before the game read the command: the `op` goes back for the next pass.
            if let Cmd::Rest { op: back, .. } = failed.0 {
                op = Some(back);
            }
            continue;
        }
        return match answer.await {
            Ok(Ok(body)) => text_response(StatusCode::OK, body),
            Ok(Err(failure)) => detail(
                StatusCode::from_u16(failure.status).unwrap_or(StatusCode::BAD_REQUEST),
                failure.detail,
            ),
            // The task fell with the command in hand (panic outside the transaction).
            Err(_) => detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error"),
        };
    }
    game_error(game_id, GameError::Busy)
}

/// `GET /games/{id}`.
pub async fn view(State(reg): Reg, Path(game_id): Path<String>, headers: HeaderMap) -> Response {
    match identify(&reg, &headers, &game_id) {
        Ok(seat) => run(&reg, &game_id, seat, RestOp::View).await,
        Err(response) => response,
    }
}

/// A route with no body: authenticates, refuses the spectator and sends the operation.
async fn bodyless(
    reg: Arc<Registry>,
    game_id: String,
    headers: HeaderMap,
    spectator: &'static str,
    op: RestOp,
) -> Response {
    let seat = match identify(&reg, &headers, &game_id).and_then(|s| player(s, spectator)) {
        Ok(seat) => seat,
        Err(response) => return response,
    };
    run(&reg, &game_id, seat, op).await
}

/// `POST /games/{id}/uncommit`.
pub async fn uncommit(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let spectator = "Spectators cannot uncommit cards";
    bodyless(reg, game_id, headers, spectator, RestOp::Uncommit).await
}

/// `POST /games/{id}/pass`.
pub async fn pass(State(reg): Reg, Path(game_id): Path<String>, headers: HeaderMap) -> Response {
    bodyless(
        reg,
        game_id,
        headers,
        "Spectators cannot pass",
        RestOp::Pass,
    )
    .await
}

/// `POST /games/{id}/planning-done`.
pub async fn planning_done(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let spectator = "Spectators cannot finish planning";
    bodyless(reg, game_id, headers, spectator, RestOp::PlanningDone).await
}

/// `POST /games/{id}/advance`.
pub async fn advance(State(reg): Reg, Path(game_id): Path<String>, headers: HeaderMap) -> Response {
    let spectator = "Spectators cannot advance";
    bodyless(reg, game_id, headers, spectator, RestOp::Advance).await
}

/// `POST /games/{id}/rollback`.
pub async fn rollback(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let spectator = "Spectators cannot rollback";
    bodyless(reg, game_id, headers, spectator, RestOp::Rollback).await
}

/// `POST /games/{id}/ready`: `{"ready": bool}` (true if missing).
pub async fn ready(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let seat = match identify(&reg, &headers, &game_id) {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    let map = match model(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut fields = Fields::new(&map);
    let ready = fields.boolean("ready", true);
    if let Err(r) = fields.done() {
        return r;
    }
    let seat = match player(seat, "Spectators cannot change ready state") {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    run(&reg, &game_id, seat, RestOp::Ready(ready)).await
}

/// `POST /games/{id}/cards`: `{"card_id": str}`.
pub async fn commit_card(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let seat = match identify(&reg, &headers, &game_id) {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    let map = match model(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut fields = Fields::new(&map);
    let card_id = fields.string("card_id", None);
    if let Err(r) = fields.done() {
        return r;
    }
    let seat = match player(seat, "Spectators cannot commit cards") {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    let Some(card_id) = card_id else {
        return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    };
    run(&reg, &game_id, seat, RestOp::Commit(card_id)).await
}

/// `POST /games/{id}/input`: `{"request_id": str (non-empty), "selection": anything}`.
pub async fn input(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let seat = match identify(&reg, &headers, &game_id) {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    let map = match model(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut fields = Fields::new(&map);
    let request_id = fields.nonempty_string("request_id");
    let selection = fields.any("selection");
    if let Err(r) = fields.done() {
        return r;
    }
    let seat = match player(seat, "Spectators cannot submit input") {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    let Some(request_id) = request_id else {
        return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    };
    let op = RestOp::Input {
        request_id,
        selection,
    };
    run(&reg, &game_id, seat, op).await
}

/// `POST /games/{id}/cheats/gold`: `{"hero_id": str, "amount": int}`.
pub async fn cheats_gold(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let seat = match identify(&reg, &headers, &game_id) {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    let map = match model(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut fields = Fields::new(&map);
    let hero_id = fields.string("hero_id", None);
    let amount = fields.required_integer("amount");
    if let Err(r) = fields.done() {
        return r;
    }
    let seat = match player(seat, "Spectators cannot use cheats") {
        Ok(seat) => seat,
        Err(r) => return r,
    };
    let (Some(hero_id), Some(amount)) = (hero_id, amount) else {
        return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    };
    run(&reg, &game_id, seat, RestOp::CheatGold { hero_id, amount }).await
}
