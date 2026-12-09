//! The replay routes: the administrator viewer (`/replays`), the shared link
//! (`/games/{id}/share`, `/shared/{token}`) and the links' administration (`/shares`), like
//! Python's `routes_replays.py`, `routes_shares.py` and `routes_games.py`.
//!
//! Everything that redoes a game runs outside its task (`Registry::heavy`/`blocking`): the live
//! game never waits for a replay. The admin routes only exist with `GOA2_REPLAY_API` or
//! `GOA2_ADMIN_TOKEN` (`app` registers them only then); `/shared/{token}` and `POST /games/{id}/share`
//! always exist, because the link's token is the credential.

use crate::live::{self, Seat};
use crate::registry::Registry;
use crate::replays::{self, LoadError, Target};
use crate::rest::{Reg, bearer, detail, json_response, query_param, require_admin, text_response};
use crate::shares::{self, BakeError};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

/// The validation error of a whole `query`, in Pydantic's format.
fn bad_int(name: &str, value: &str) -> Response {
    json_response(
        StatusCode::UNPROCESSABLE_ENTITY,
        &json!({"detail": [{
            "type": "int_parsing",
            "loc": ["query", name],
            "msg": "Input should be a valid integer, unable to parse string as an integer",
            "input": value,
        }]}),
    )
}

fn int_query(uri: &Uri, name: &str) -> Result<Option<i64>, Response> {
    match query_param(uri, name) {
        None => Ok(None),
        Some(v) => v
            .trim()
            .parse::<i64>()
            .map(Some)
            .map_err(|_| bad_int(name, &v)),
    }
}

/// `?decision=N` beats `?round=R[&turn=T]`, which beats the end of the game.
fn target_of(uri: &Uri) -> Result<Target, Response> {
    let decision = int_query(uri, "decision")?;
    let round = int_query(uri, "round")?;
    let turn = int_query(uri, "turn")?;
    Ok(match (decision, round) {
        (Some(n), _) => Target::Decision(n),
        (None, Some(round)) => Target::RoundTurn { round, turn },
        (None, None) => Target::End,
    })
}

/// An error of the work outside the runtime (panic): stays in the process log and the answer is 500.
fn crashed(what: &str, why: &str) -> Response {
    live::log(&format!("{what}: {why}"));
    detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

fn replay_dir(reg: &Registry) -> Option<PathBuf> {
    reg.config.store.as_ref().map(|s| s.replays.clone())
}

/// The log path of an id that serves as a file name; `None` if the id is refused or the log is
/// off.
fn replay_path(reg: &Registry, id: &str) -> Option<PathBuf> {
    let store = reg.config.store.as_ref()?;
    replays::safe_id(id).then(|| store.log_path(id))
}

/// Why a replay request did not go out.
enum Fail {
    NotFound,
    Unprocessable(String),
}

impl Fail {
    fn response(self, id: &str) -> Response {
        match self {
            Fail::NotFound => detail(StatusCode::NOT_FOUND, format!("Replay '{id}' not found")),
            Fail::Unprocessable(why) => detail(StatusCode::UNPROCESSABLE_ENTITY, why),
        }
    }
}

impl From<LoadError> for Fail {
    fn from(e: LoadError) -> Fail {
        match e {
            LoadError::Missing => Fail::NotFound,
            LoadError::Bad(why) => Fail::Unprocessable(why),
        }
    }
}

// ---- Viewer (administrator) ----------------------------------------------------------------------

/// `GET /replays`.
pub async fn list_replays(State(reg): Reg, headers: HeaderMap) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let Some(dir) = replay_dir(&reg) else {
        return text_response(StatusCode::OK, "[]".into());
    };
    let cap = reg.config.max_replay_list;
    match reg
        .heavy(move || serde_json::to_string(&replays::list(&dir, cap)))
        .await
    {
        Ok(Ok(text)) => text_response(StatusCode::OK, text),
        Ok(Err(e)) => crashed("replay list", &e.to_string()),
        Err(why) => crashed("replay list", &why),
    }
}

/// `GET /replays/{id}`: the header and the raw decisions.
pub async fn replay_meta(State(reg): Reg, Path(id): Path<String>, headers: HeaderMap) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let Some(path) = replay_path(&reg, &id) else {
        return Fail::NotFound.response(&id);
    };
    let answer = reg
        .heavy(move || -> Result<String, Fail> {
            let loaded = replays::load(&path)?;
            serde_json::to_string(&replays::meta(&loaded))
                .map_err(|e| Fail::Unprocessable(e.to_string()))
        })
        .await;
    match answer {
        Ok(Ok(text)) => text_response(StatusCode::OK, text),
        Ok(Err(fail)) => fail.response(&id),
        Err(why) => crashed("replay", &why),
    }
}

/// `GET /replays/{id}/state`: redoes up to the position and returns the omniscient view.
pub async fn replay_state(
    State(reg): Reg,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let target = match target_of(&uri) {
        Ok(t) => t,
        Err(response) => return response,
    };
    let Some(path) = replay_path(&reg, &id) else {
        return Fail::NotFound.response(&id);
    };
    let me = Arc::clone(&reg);
    let answer = reg
        .heavy(move || -> Result<String, Fail> {
            let loaded = replays::load(&path)?;
            let board = me.board(&loaded.log.setup.map).ok_or_else(|| {
                Fail::Unprocessable(format!(
                    "Replay reconstruction failed at decision 0: map '{}' does not exist on this server",
                    loaded.log.setup.map
                ))
            })?;
            let body = replays::state_at(&loaded, target, board, me.heroes())
                .map_err(Fail::Unprocessable)?;
            serde_json::to_string(&body).map_err(|e| Fail::Unprocessable(e.to_string()))
        })
        .await;
    match answer {
        Ok(Ok(text)) => text_response(StatusCode::OK, text),
        Ok(Err(fail)) => fail.response(&id),
        Err(why) => crashed("replay", &why),
    }
}

// ---- Creating the link ---------------------------------------------------------------------------

fn link(token: &str) -> Response {
    json_response(
        StatusCode::CREATED,
        &json!({"token": token, "url": format!("/shared/{token}")}),
    )
}

/// `mint_replay_share`: the game's link, baking the replay if there is not one yet. One bake at a time in the
/// process (`bake_gate`): whoever waits finds the link ready, so two players pressing together
/// do not bake twice.
async fn mint(reg: &Arc<Registry>, game_id: &str) -> Response {
    let Some(store) = reg.config.store.clone() else {
        return detail(StatusCode::NOT_FOUND, "Replay not found");
    };
    let Some(root) = reg.config.share_dir.clone() else {
        return detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Replay sharing is not enabled on this server",
        );
    };
    let _one_bake_at_a_time = reg.bake_gate.lock().await;
    let (me, id, path) = (
        Arc::clone(reg),
        game_id.to_string(),
        store.log_path(game_id),
    );
    let answer = Registry::blocking(move || -> Result<String, (StatusCode, String)> {
        if let Some(token) = shares::share_for_game(&root, &id) {
            return Ok(token);
        }
        let loaded = replays::load(&path).map_err(|e| match e {
            LoadError::Missing => (StatusCode::NOT_FOUND, "Replay not found".to_string()),
            LoadError::Bad(why) => (StatusCode::UNPROCESSABLE_ENTITY, why),
        })?;
        let board = me.board(&loaded.log.setup.map).ok_or_else(|| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                format!(
                    "Replay reconstruction failed at decision 0: map '{}' does not exist on this server",
                    loaded.log.setup.map
                ),
            )
        })?;
        shares::bake(&root, &id, &loaded, board, me.heroes()).map_err(|e| match e {
            BakeError::Unfinished => (
                StatusCode::CONFLICT,
                "Only finished games can be shared; this game has no winner yet".to_string(),
            ),
            BakeError::Drift { at, error } => (
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("Replay reconstruction failed at decision {at}: {error}"),
            ),
            BakeError::Io(why) => {
                live::error(&format!("game {id}: could not write the link: {why}"));
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Could not save the replay share".to_string(),
                )
            }
        })
    })
    .await;
    match answer {
        Ok(Ok(token)) => link(&token),
        Ok(Err((status, why))) => detail(status, why),
        Err(why) => {
            live::error(&format!("game {game_id}: the bake died: {why}"));
            detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "The bake process died; check server logs",
            )
        }
    }
}

/// `POST /games/{id}/share`: the replay link of a finished game, for whoever played.
pub async fn create_player_share(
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
    if seat == Seat::Spectator {
        return detail(
            StatusCode::FORBIDDEN,
            "Spectators cannot create replay shares",
        );
    }
    mint(&reg, &game_id).await
}

/// `POST /replays/{id}/share` (administrator): the same, by replay id.
pub async fn create_replay_share(
    State(reg): Reg,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    if !replays::safe_id(&id) {
        return detail(StatusCode::NOT_FOUND, "Replay not found");
    }
    mint(&reg, &id).await
}

// ---- The links (administrator) -------------------------------------------------------------------

/// `GET /shares`.
pub async fn list_shares(State(reg): Reg, headers: HeaderMap) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let Some(root) = reg.config.share_dir.clone() else {
        return text_response(StatusCode::OK, "[]".into());
    };
    match reg.heavy(move || shares::list(&root)).await {
        Ok(list) => json_response(StatusCode::OK, &Value::Array(list)),
        Err(why) => crashed("link list", &why),
    }
}

/// `DELETE /shares/{token}`.
pub async fn revoke_share(
    State(reg): Reg,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let Some(root) = reg.config.share_dir.clone() else {
        return detail(StatusCode::NOT_FOUND, "Share not found");
    };
    match reg.heavy(move || shares::revoke(&root, &token)).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => detail(StatusCode::NOT_FOUND, "Share not found"),
        Err(why) => crashed("revoke link", &why),
    }
}

// ---- The link (public) --------------------------------------------------------------------------

fn share_not_found() -> Response {
    detail(StatusCode::NOT_FOUND, "Share not found")
}

/// `GET /shared/{token}`: the header and the decision list, from `meta.json` as they are (the `setup`
/// carries the 128-bit seed intact).
pub async fn shared_meta(State(reg): Reg, Path(token): Path<String>) -> Response {
    let Some(root) = reg.config.share_dir.clone() else {
        return share_not_found();
    };
    let answer = reg
        .heavy(move || {
            shares::load_meta(&root, &token).map(|m| {
                format!(
                    r#"{{"setup":{},"decisions":{}}}"#,
                    m.setup.get(),
                    m.decisions.get()
                )
            })
        })
        .await;
    match answer {
        Ok(Some(text)) => text_response(StatusCode::OK, text),
        Ok(None) => share_not_found(),
        Err(why) => crashed("shared link", &why),
    }
}

/// What `GET /shared/{token}/state` finds on disk.
enum Served {
    NotFound,
    /// The position's file is not there (damaged link).
    Missing(usize),
    /// A share from before the groups: one position's gzip.
    Position(Vec<u8>),
    Group {
        body: Vec<u8>,
        encoding: &'static str,
        target: usize,
        start: usize,
    },
}

const CACHE: &str = "public, max-age=31536000, immutable";

/// `GET /shared/{token}/state?decision=N`: the group that has the position, as it was baked. Whoever
/// accepts brotli receives the bytes from disk without touching them; the client applies the patches up to the
/// position (a group covers ~175 positions: moving inside it asks for nothing).
pub async fn shared_state(
    State(reg): Reg,
    Path(token): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let target = match target_of(&uri) {
        Ok(t) => t,
        Err(response) => return response,
    };
    let Some(root) = reg.config.share_dir.clone() else {
        return share_not_found();
    };
    let accepts_brotli = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("br"));
    let answer = reg
        .heavy(move || {
            let Some(meta) = shares::load_meta(&root, &token) else {
                return Served::NotFound;
            };
            let total = meta.total_decisions;
            // The `meta.json` decisions are only read when the request is by round and turn.
            let index = match target {
                Target::RoundTurn { .. } => {
                    let decisions: Vec<Value> =
                        serde_json::from_str(meta.decisions.get()).unwrap_or_default();
                    target.index(&decisions)
                }
                Target::Decision(n) => n.clamp(0, total as i64) as usize,
                Target::End => total,
            };
            if !meta.is_grouped() {
                return match shares::read_position(&root, &token, index) {
                    Some(body) => Served::Position(body),
                    None => Served::Missing(index),
                };
            }
            let start = meta.group_start_for(index);
            match shares::read_group(&root, &token, start, accepts_brotli) {
                Some((body, encoding)) => Served::Group {
                    body,
                    encoding,
                    target: index,
                    start,
                },
                None => Served::Missing(index),
            }
        })
        .await;
    let ok = |body: Vec<u8>, encoding: &'static str| {
        let mut response = (StatusCode::OK, body).into_response();
        let h = response.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE));
        response
    };
    match answer {
        Ok(Served::NotFound) => share_not_found(),
        Ok(Served::Missing(index)) => detail(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Share is missing position {index}"),
        ),
        Ok(Served::Position(body)) => ok(body, "gzip"),
        Ok(Served::Group {
            body,
            encoding,
            target,
            start,
        }) => {
            let mut response = ok(body, encoding);
            let h = response.headers_mut();
            // Two encodings behind one URL: the cache must separate by both.
            h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            h.insert("x-replay-position", HeaderValue::from(target));
            h.insert("x-replay-group-start", HeaderValue::from(start));
            response
        }
        Err(why) => crashed("shared link", &why),
    }
}
