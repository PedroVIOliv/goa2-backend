//! The REST routes. Errors come out as `{"detail": ...}`, with Python's statuses and texts.

use crate::bot_spec::{BotSpec, parse_bots};
use crate::config::Admin;
use crate::rate_limit;
use crate::registry::{CreateError, GameError, HistoryError, NewGame, Registry};
use axum::body::Bytes;
use axum::extract::connect_info::ConnectInfo;
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use goa2::domain::state::GameType;
use goa2::engine::clock::TimeControl;
use serde_json::{Map, Value, json};
use std::net::SocketAddr;
use std::sync::Arc;

pub type Reg = State<Arc<Registry>>;

pub fn json_response(status: StatusCode, body: &Value) -> Response {
    let text = serde_json::to_string(body).unwrap_or_default();
    (status, [(header::CONTENT_TYPE, "application/json")], text).into_response()
}

/// A JSON body that is already text (those that carry a 128-bit number or raw values).
pub fn text_response(status: StatusCode, text: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], text).into_response()
}

pub fn detail(status: StatusCode, text: impl Into<String>) -> Response {
    json_response(status, &json!({"detail": text.into()}))
}

pub async fn not_found() -> Response {
    detail(StatusCode::NOT_FOUND, "Not Found")
}

pub async fn method_not_allowed() -> Response {
    detail(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed")
}

/// `require_admin`: without the variables the routes do not even exist; with the token, `Bearer` equal in constant
/// time.
pub fn require_admin(reg: &Registry, headers: &HeaderMap) -> Result<(), Response> {
    match &reg.config.admin {
        Admin::Open => Ok(()),
        Admin::Off => Err(detail(StatusCode::NOT_FOUND, "Not found")),
        Admin::Token(token) => {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let supplied = auth.strip_prefix("Bearer ").unwrap_or("");
            if !supplied.is_empty() && constant_time_eq(supplied.as_bytes(), token.as_bytes()) {
                Ok(())
            } else {
                Err(detail(StatusCode::UNAUTHORIZED, "Invalid admin token"))
            }
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// `GET /heroes`. `include_playtest` changes nothing: a beta hero is not offered.
pub async fn heroes(State(reg): Reg) -> Response {
    json_response(StatusCode::OK, &json!(reg.hero_names()))
}

/// `GET /heroes/metadata`.
pub async fn heroes_metadata(State(reg): Reg) -> Response {
    let list: Vec<Value> = reg
        .hero_metadata()
        .into_iter()
        .map(|(id, stars)| json!({"id": id, "difficulty_stars": stars}))
        .collect();
    json_response(StatusCode::OK, &Value::Array(list))
}

/// The overrides catalog that FastAPI serves (`tools/conferencia/export_overrides_schema.py`),
/// embedded byte for byte: it is static and does not depend on the game.
const OVERRIDES_SCHEMA: &str = include_str!("../../data/overrides_schema.json");

/// `GET /overrides/schema`: the 19 operations, sorted by `(family, name)`, with the JSON Schema of
/// each one's arguments.
pub async fn overrides_schema() -> Response {
    text_response(StatusCode::OK, OVERRIDES_SCHEMA.to_string())
}

/// `GET /drafts/maps`.
pub async fn draft_maps(State(reg): Reg) -> Response {
    json_response(StatusCode::OK, &json!(reg.map_names()))
}

/// A validation error in Pydantic's format (`{"type","loc","msg","input"}`).
fn pydantic(kind: &str, loc: Vec<Value>, msg: &str, input: &Value) -> Value {
    json!({"type": kind, "loc": loc, "msg": msg, "input": input})
}

fn body_loc(field: &str) -> Vec<Value> {
    vec![json!("body"), json!(field)]
}

/// A `str` field with a default.
fn string_field(
    body: &Map<String, Value>,
    field: &str,
    default: &str,
    errors: &mut Vec<Value>,
) -> String {
    match body.get(field) {
        None => default.to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => {
            errors.push(pydantic(
                "string_type",
                body_loc(field),
                "Input should be a valid string",
                other,
            ));
            default.to_string()
        }
    }
}

/// A `list[str]` field: appends the errors and returns the list if it is right.
fn string_list(
    body: &Map<String, Value>,
    field: &str,
    required: bool,
    errors: &mut Vec<Value>,
) -> Option<Vec<String>> {
    match body.get(field) {
        None if required => {
            errors.push(pydantic(
                "missing",
                body_loc(field),
                "Field required",
                &json!(body),
            ));
            None
        }
        None => Some(Vec::new()),
        Some(Value::Array(items)) => {
            let mut out = Vec::new();
            let mut ok = true;
            for (i, item) in items.iter().enumerate() {
                match item.as_str() {
                    Some(s) => out.push(s.to_string()),
                    None => {
                        let mut loc = body_loc(field);
                        loc.push(json!(i));
                        errors.push(pydantic(
                            "string_type",
                            loc,
                            "Input should be a valid string",
                            item,
                        ));
                        ok = false;
                    }
                }
            }
            ok.then_some(out)
        }
        Some(other) => {
            errors.push(pydantic(
                "list_type",
                body_loc(field),
                "Input should be a valid list",
                other,
            ));
            None
        }
    }
}

/// Pydantic's `bool` in default mode: accepts `true`/`false`, 0/1 and some texts.
fn lax_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => match n.as_i64() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        Value::String(s) => match s.to_lowercase().as_str() {
            "true" | "t" | "yes" | "y" | "on" | "1" => Some(true),
            "false" | "f" | "no" | "n" | "off" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// The `POST /games` body (`CreateGameRequest`): Python's fields, types and defaults.
struct CreateBody {
    map_name: String,
    red: Vec<String>,
    blue: Vec<String>,
    cheats_enabled: bool,
    game_type: String,
    time_control: Option<TimeControl>,
    player_names: Vec<(String, String)>,
    /// `bots`: `{hero id: declaration}`, in the order they came.
    bots: Vec<(String, BotSpec)>,
}

/// FastAPI's `json_invalid` error for a body that is not JSON. The `loc` carries the error's position in
/// characters, like the `pos` of Python's `json.JSONDecodeError`: `serde_json` counts line and
/// column in bytes, and at the end of the text the column is already the position; in other errors it is that of the byte
/// read, one more. The `ctx.error` text comes from each side's library.
pub(crate) fn json_invalid(bytes: &[u8], error: &serde_json::Error) -> Value {
    let line_start = if error.line() > 1 {
        bytes
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'\n')
            .nth(error.line() - 2)
            .map_or(bytes.len(), |(i, _)| i + 1)
    } else {
        0
    };
    let column = if error.classify() == serde_json::error::Category::Eof {
        error.column()
    } else {
        error.column().saturating_sub(1)
    };
    let offset = (line_start + column).min(bytes.len());
    let position = String::from_utf8_lossy(&bytes[..offset]).chars().count();
    json!({
        "type": "json_invalid",
        "loc": ["body", position],
        "msg": "JSON decode error",
        "input": {},
        "ctx": {"error": error.to_string()},
    })
}

fn parse_create(bytes: &[u8]) -> Result<CreateBody, Value> {
    let invalid = |errors: Vec<Value>| json!({"detail": errors});
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| invalid(vec![json_invalid(bytes, &e)]))?;
    let Value::Object(body) = &value else {
        return Err(invalid(vec![json!({
            "type": "model_attributes_type",
            "loc": ["body"],
            "msg": "Input should be a valid dictionary or object to extract fields from",
            "input": value,
        })]));
    };
    let mut errors = Vec::new();

    let map_name = string_field(body, "map_name", "forgotten_island", &mut errors);
    let red = string_list(body, "red_heroes", true, &mut errors);
    let blue = string_list(body, "blue_heroes", true, &mut errors);
    let cheats_enabled = match body.get("cheats_enabled") {
        None => false,
        Some(v) => lax_bool(v).unwrap_or_else(|| {
            errors.push(pydantic(
                "bool_parsing",
                body_loc("cheats_enabled"),
                "Input should be a valid boolean, unable to interpret input",
                v,
            ));
            false
        }),
    };
    let game_type = string_field(body, "game_type", "LONG", &mut errors);
    let time_control = match body.get("time_control") {
        None | Some(Value::Null) => None,
        Some(v) => match TimeControl::validate(v) {
            Ok(config) => Some(config),
            Err(issues) => {
                errors.extend(issues.iter().map(|i| i.to_json(&["body", "time_control"])));
                None
            }
        },
    };
    let mut player_names = Vec::new();
    match body.get("player_names") {
        None => {}
        Some(Value::Object(names)) => {
            for (k, v) in names {
                match v.as_str() {
                    Some(s) => player_names.push((k.clone(), s.to_string())),
                    None => {
                        let mut loc = body_loc("player_names");
                        loc.push(json!(k));
                        errors.push(pydantic(
                            "string_type",
                            loc,
                            "Input should be a valid string",
                            v,
                        ));
                    }
                }
            }
        }
        Some(other) => errors.push(pydantic(
            "dict_type",
            body_loc("player_names"),
            "Input should be a valid dictionary",
            other,
        )),
    }
    let bots = match body.get("bots") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => parse_bots(v, &mut errors),
    };

    match (red, blue) {
        (Some(red), Some(blue)) if errors.is_empty() => Ok(CreateBody {
            map_name,
            red,
            blue,
            cheats_enabled,
            game_type,
            time_control,
            player_names,
            bots,
        }),
        _ => Err(invalid(errors)),
    }
}

/// The creation limit's 429: Python's text and `Retry-After` in seconds.
pub(crate) fn too_many_games(wait: u64) -> Response {
    let body = json!({"detail": rate_limit::too_many_text(wait)});
    (
        StatusCode::TOO_MANY_REQUESTS,
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::RETRY_AFTER, wait.to_string()),
        ],
        serde_json::to_string(&body).unwrap_or_default(),
    )
        .into_response()
}

/// `POST /games`. The order is Python's: the body (422), the IP's creation limit (429), and only
/// then the map, the type and the heroes; the limit only spends when the game is created.
pub async fn create_game(
    State(reg): Reg,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match parse_create(&body) {
        Ok(b) => b,
        Err(detail) => return json_response(StatusCode::UNPROCESSABLE_ENTITY, &detail),
    };
    let ip = rate_limit::client_ip(
        peer.map(|Extension(ConnectInfo(addr))| addr),
        &headers,
        &reg.config.forwarded_allow_ips,
    );
    let budget = match reg.creation.begin(&ip).await {
        Ok(budget) => budget,
        Err(wait) => return too_many_games(wait),
    };
    // Python's order: map (404), game type (400), then the heroes (400).
    if !reg.has_map(&body.map_name) {
        return detail(
            StatusCode::NOT_FOUND,
            format!("Map '{}' not found", body.map_name),
        );
    }
    let game_type = match body.game_type.as_str() {
        "QUICK" => GameType::Quick,
        "LONG" => GameType::Long,
        other => {
            return detail(
                StatusCode::BAD_REQUEST,
                format!("Invalid game_type '{other}'. Must be QUICK or LONG."),
            );
        }
    };
    let new = NewGame {
        map_name: body.map_name,
        red: body.red,
        blue: body.blue,
        game_type,
        cheats_enabled: body.cheats_enabled,
        player_names: body.player_names,
        time_control: body.time_control,
        bots: body.bots,
    };
    match reg.create(new).await {
        Ok(created) => {
            budget.spend();
            let tokens: Vec<Value> = created
                .player_tokens
                .iter()
                .map(|(hero_id, token)| json!({"hero_id": hero_id, "token": token}))
                .collect();
            json_response(
                StatusCode::CREATED,
                &json!({
                    "game_id": created.game_id,
                    "player_tokens": tokens,
                    "spectator_token": created.spectator_token,
                }),
            )
        }
        Err(CreateError::UnknownMap(name)) => {
            detail(StatusCode::NOT_FOUND, format!("Map '{name}' not found"))
        }
        Err(CreateError::Invalid(text)) => detail(StatusCode::BAD_REQUEST, text),
        Err(CreateError::Full) => detail(StatusCode::SERVICE_UNAVAILABLE, "Server is full"),
        Err(CreateError::Internal(why)) => {
            crate::live::error(&format!("failed to create game: {why}"));
            detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not create the game",
            )
        }
    }
}

/// `get_current_player`: the `Authorization: Bearer` token.
pub fn bearer(
    reg: &Registry,
    headers: &HeaderMap,
) -> Result<(String, crate::live::Seat), Response> {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let Some(token) = auth.strip_prefix("Bearer ") else {
        return Err(detail(
            StatusCode::UNAUTHORIZED,
            "Missing or invalid Authorization header",
        ));
    };
    reg.resolve_token(token)
        .ok_or_else(|| detail(StatusCode::UNAUTHORIZED, "Invalid token"))
}

/// `GET /games/{id}/spectator-token`.
pub async fn spectator_token(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (token_game, _) = match bearer(&reg, &headers) {
        Ok(found) => found,
        Err(response) => return response,
    };
    if token_game != game_id {
        return detail(StatusCode::FORBIDDEN, "Token does not match this game");
    }
    match reg.spectator_token(&game_id) {
        Some(token) => json_response(
            StatusCode::OK,
            &json!({"game_id": game_id, "spectator_token": token}),
        ),
        None => detail(StatusCode::NOT_FOUND, format!("Game '{game_id}' not found")),
    }
}

/// `GET /games/{id}/overrides/history`: the log's decisions, with the label from the point of view of
/// whoever asks. **Difference from Python** (which lets a token from another game read): the token must
/// be from this game.
pub async fn overrides_history(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let (token_game, seat) = match bearer(&reg, &headers) {
        Ok(found) => found,
        Err(response) => return response,
    };
    if token_game != game_id {
        return detail(StatusCode::FORBIDDEN, "Token does not match this game");
    }
    match reg.history(&game_id, seat).await {
        Ok(body) => json_response(StatusCode::OK, &body),
        Err(HistoryError::Game(error)) => game_error(&game_id, error),
        Err(HistoryError::Log(why)) => {
            crate::live::log(&format!("game {game_id}: history: {why}"));
            detail(StatusCode::INTERNAL_SERVER_ERROR, why)
        }
    }
}

/// The response for a game that is not available.
pub fn game_error(game_id: &str, error: GameError) -> Response {
    match error {
        GameError::NotFound => detail(StatusCode::NOT_FOUND, "Game not found"),
        GameError::Unrecoverable(why) => detail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Game '{game_id}' could not be restored from its log: {why}"),
        ),
        GameError::Busy => detail(StatusCode::SERVICE_UNAVAILABLE, "Server is full"),
    }
}

/// The value of the first occurrence of `name` in the query, with `%XX` decoded.
pub fn query_param(uri: &Uri, name: &str) -> Option<String> {
    let query = uri.query()?;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (percent_decode(key) == name).then(|| percent_decode(value))
    })
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if bytes.len() >= i + 3 => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The position that Python (`json.JSONDecodeError.pos`) gives, for the defects a real client
    /// commits: truncated body, unquoted key, missing value, across more than one line and with
    /// an accent before the error (the position is in characters, not bytes).
    #[test]
    fn json_invalid_position_is_the_one_of_the_python_decoder() {
        for (text, pos) in [
            ("{", 1),
            ("{x", 1),
            (r#"{"a":"#, 5),
            ("{\n\"a\":x}", 6),
            ("[\n\n", 3),
            (r#"{"a": 1}x"#, 8),
            (r#"{"a":"é", "b": ]}"#, 15),
        ] {
            let error = serde_json::from_str::<Value>(text).unwrap_err();
            let found = json_invalid(text.as_bytes(), &error);
            assert_eq!(found["loc"], json!(["body", pos]), "{text:?}");
            assert_eq!(found["type"], "json_invalid");
        }
    }
}
