//! Relatórios de bug: o envio de dentro da partida e a triagem do administrador
//! (`goa2/server/routes_bug_reports.py`).
//!
//! O envio existe sempre e usa o token da própria partida (jogador ou espectador); o servidor
//! calcula a posição do replay, o cliente só manda título e descrição. A triagem (`/bug-reports`)
//! só existe com `GOA2_REPLAY_API` ou `GOA2_ADMIN_TOKEN`, como as outras rotas de administração.

use crate::bugs::{self, DESCRIPTION_MAX_CHARS, NewReport, Refused, TITLE_MAX_CHARS};
use crate::live;
use crate::rest::{Reg, bearer, detail, game_error, json_response, require_admin};
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::path::PathBuf;

fn unprocessable(errors: Vec<Value>) -> Response {
    json_response(StatusCode::UNPROCESSABLE_ENTITY, &json!({"detail": errors}))
}

/// O corpo lido como JSON; o erro é o `json_invalid` do FastAPI.
fn parse_body(bytes: &[u8]) -> Result<Value, Response> {
    serde_json::from_slice(bytes)
        .map_err(|e| unprocessable(vec![crate::rest::json_invalid(bytes, &e)]))
}

fn pydantic(kind: &str, loc: &[&str], msg: &str, input: &Value) -> Value {
    let mut full = vec![json!("body")];
    full.extend(loc.iter().map(|l| json!(l)));
    json!({"type": kind, "loc": full, "msg": msg, "input": input})
}

/// `SubmitBugReportRequest`: `title` (de 1 a 120 caracteres depois de aparado) e `description`
/// (até 4.000, padrão vazio), cada um aparado. O texto de `msg` é o do Pydantic.
fn validate(body: &Value) -> Result<(String, String), Vec<Value>> {
    let Value::Object(map) = body else {
        return Err(vec![json!({
            "type": "model_attributes_type",
            "loc": ["body"],
            "msg": "Input should be a valid dictionary or object to extract fields from",
            "input": body,
        })]);
    };
    let mut errors = Vec::new();
    let mut text = |field: &str, required: bool, max: usize, nonempty: bool| -> String {
        let value = match map.get(field) {
            None if required => {
                errors.push(pydantic("missing", &[field], "Field required", body));
                return String::new();
            }
            None => return String::new(),
            Some(Value::String(s)) => s.trim().to_string(),
            Some(other) => {
                errors.push(pydantic(
                    "string_type",
                    &[field],
                    "Input should be a valid string",
                    other,
                ));
                return String::new();
            }
        };
        let why = if nonempty && value.is_empty() {
            Some(format!("{field} must not be empty"))
        } else if value.chars().count() > max {
            Some(format!("{field} must be at most {max} characters"))
        } else {
            None
        };
        if let Some(why) = why {
            let input = map.get(field).cloned().unwrap_or(Value::Null);
            let mut error = pydantic(
                "value_error",
                &[field],
                &format!("Value error, {why}"),
                &input,
            );
            error["ctx"] = json!({"error": {}});
            errors.push(error);
        }
        value
    };
    let title = text("title", true, TITLE_MAX_CHARS, true);
    let description = text("description", false, DESCRIPTION_MAX_CHARS, false);
    if errors.is_empty() {
        Ok((title, description))
    } else {
        Err(errors)
    }
}

fn bug_dir(reg: &crate::registry::Registry) -> Option<PathBuf> {
    reg.config.bug_report_dir.clone()
}

/// A pasta dos logs de decisão, de onde se corrigem os relatórios antigos.
fn replay_dir(reg: &crate::registry::Registry) -> Option<PathBuf> {
    reg.config.store.as_ref().map(|s| s.replays.clone())
}

fn disabled() -> Response {
    detail(
        StatusCode::SERVICE_UNAVAILABLE,
        "Bug reports are not enabled on this server",
    )
}

fn failed(why: &str) -> Response {
    live::log(&format!("relatórios de bug: {why}"));
    detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
}

/// `POST /games/{id}/bug-reports`.
pub async fn submit(
    State(reg): Reg,
    Path(game_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // Pedido grande demais nem é lido como JSON (um título e uma descrição cabem em muito menos).
    if body.len() > reg.config.max_bug_report_bytes {
        return detail(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large");
    }
    // A ordem do FastAPI: o JSON, a autenticação, e só então o modelo.
    let value = match parse_body(&body) {
        Ok(v) => v,
        Err(response) => return response,
    };
    let (token_game, seat) = match bearer(&reg, &headers) {
        Ok(found) => found,
        Err(response) => return response,
    };
    if token_game != game_id {
        return detail(StatusCode::FORBIDDEN, "Token does not match this game");
    }
    let (title, description) = match validate(&value) {
        Ok(fields) => fields,
        Err(errors) => return unprocessable(errors),
    };
    let Some(dir) = bug_dir(&reg) else {
        return disabled();
    };
    let position = match reg.position(&game_id, seat).await {
        Ok(p) => p,
        Err(error) => return game_error(&game_id, error),
    };
    let max_total = reg.config.max_bug_reports;
    let id = game_id.clone();
    let created = reg
        .heavy(move || {
            bugs::create(
                &dir,
                max_total,
                NewReport {
                    game_id: &id,
                    title: &title,
                    description: &description,
                    reporter_hero: position.hero,
                    decision_index: position.decisions,
                    round: u32::from(position.round),
                    turn: u32::from(position.turn),
                },
            )
        })
        .await;
    match created {
        Ok(Ok(report)) => json_response(StatusCode::CREATED, &report.response()),
        Ok(Err(Refused::GameFull)) => detail(
            StatusCode::TOO_MANY_REQUESTS,
            format!(
                "Report limit reached for this game ({})",
                bugs::MAX_PER_GAME
            ),
        ),
        Ok(Err(Refused::ServerFull(max))) => detail(
            StatusCode::TOO_MANY_REQUESTS,
            format!("Bug report limit reached on this server ({max})"),
        ),
        Ok(Err(Refused::Io(why))) => failed(&why),
        Err(why) => failed(&why),
    }
}

/// `GET /bug-reports`.
pub async fn list(State(reg): Reg, headers: HeaderMap) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let Some(dir) = bug_dir(&reg) else {
        return json_response(StatusCode::OK, &json!([]));
    };
    let replays = replay_dir(&reg);
    match reg
        .heavy(move || bugs::list(&dir, replays.as_deref()))
        .await
    {
        Ok(reports) => {
            let body: Vec<Value> = reports.iter().map(bugs::Report::response).collect();
            json_response(StatusCode::OK, &Value::Array(body))
        }
        Err(why) => failed(&why),
    }
}

fn not_found(id: &str) -> Response {
    detail(
        StatusCode::NOT_FOUND,
        format!("Bug report '{id}' not found"),
    )
}

/// `PATCH /bug-reports/{id}`: `{"status": "open" | "resolved"}`.
pub async fn update(
    State(reg): Reg,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // O corpo é lido antes da dependência de administrador, como o FastAPI.
    let value = match parse_body(&body) {
        Ok(v) => v,
        Err(response) => return response,
    };
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let Value::Object(map) = &value else {
        return unprocessable(vec![pydantic(
            "dict_type",
            &[],
            "Input should be a valid dictionary",
            &value,
        )]);
    };
    let status = match map.get("status").and_then(Value::as_str) {
        Some(s @ ("open" | "resolved")) => s.to_string(),
        _ => {
            return detail(
                StatusCode::UNPROCESSABLE_ENTITY,
                "status must be 'open' or 'resolved'",
            );
        }
    };
    let Some(dir) = bug_dir(&reg) else {
        return not_found(&id);
    };
    let wanted = id.clone();
    let replays = replay_dir(&reg);
    match reg
        .heavy(move || bugs::set_status(&dir, &wanted, &status, replays.as_deref()))
        .await
    {
        Ok(Ok(Some(report))) => json_response(StatusCode::OK, &report.response()),
        Ok(Ok(None)) => not_found(&id),
        Ok(Err(e)) => failed(&e.to_string()),
        Err(why) => failed(&why),
    }
}

/// `DELETE /bug-reports/{id}`.
pub async fn delete(State(reg): Reg, Path(id): Path<String>, headers: HeaderMap) -> Response {
    if let Err(denied) = require_admin(&reg, &headers) {
        return denied;
    }
    let Some(dir) = bug_dir(&reg) else {
        return not_found(&id);
    };
    let wanted = id.clone();
    match reg.heavy(move || bugs::delete(&dir, &wanted)).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => not_found(&id),
        Err(why) => failed(&why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_and_the_description_are_trimmed_and_checked_like_pydantic() {
        let ok = validate(&json!({"title": "  Bug  ", "description": " texto "})).unwrap();
        assert_eq!(ok, ("Bug".to_string(), "texto".to_string()));
        assert_eq!(
            validate(&json!({"title": "x"})).unwrap(),
            ("x".to_string(), String::new())
        );
        let errors = validate(&json!({"title": "   "})).unwrap_err();
        assert_eq!(errors[0]["type"], "value_error");
        assert_eq!(errors[0]["msg"], "Value error, title must not be empty");
        assert_eq!(errors[0]["loc"], json!(["body", "title"]));
        assert_eq!(errors[0]["input"], "   ");
        let errors = validate(&json!({"title": "a".repeat(121)})).unwrap_err();
        assert_eq!(
            errors[0]["msg"],
            "Value error, title must be at most 120 characters"
        );
        assert!(validate(&json!({"title": "a".repeat(120)})).is_ok());
        // Conta caracteres (como o `len` do Python), não bytes.
        assert!(validate(&json!({"title": "é".repeat(120)})).is_ok());
        let errors = validate(&json!({"title": "t", "description": "d".repeat(4001)})).unwrap_err();
        assert_eq!(errors[0]["loc"], json!(["body", "description"]));
        let errors = validate(&json!({"description": 3})).unwrap_err();
        assert_eq!(errors[0]["type"], "missing");
        assert_eq!(errors[1]["type"], "string_type");
        assert_eq!(
            validate(&json!([1])).unwrap_err()[0]["type"],
            "model_attributes_type"
        );
    }
}
