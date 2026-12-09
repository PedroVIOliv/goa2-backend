//! As rotas REST do draft (`server/routes_draft.py`): erros no formato do Python (`{"detail": ...}`,
//! com os status e os textos dele), corpo lido e validado como o FastAPI e o Pydantic leem, e a
//! ordem das conferências do Python: **corpo que não é JSON, autenticação, campos do corpo, e só
//! então a regra** (`draft.rs`). Quem guarda os rascunhos é `draft_registry.rs`.
//!
//! **Diferenças de propósito do Python** (todas na seção 7 do desenho): o teto e a validade dos
//! rascunhos.

use crate::draft::{
    Change, DraftError, Fault, Mode, NewDraft, Settings, VALID_TOTALS, normalize_name,
};
use crate::draft_registry::{ClaimStep, CreateFault, Identity, JoinFault};
use crate::registry::{CreateError, NewGame, Registry};
use crate::rest::{Reg, detail, json_response, text_response, too_many_games};
use crate::{rate_limit, store};
use axum::body::Bytes;
use axum::extract::connect_info::ConnectInfo;
use axum::extract::{Extension, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2::engine::clock::TimeControl;
use serde_json::{Map, Value, json};
use std::net::SocketAddr;

// ---- O corpo ----

/// O corpo como o FastAPI o entrega: vazio, JSON (com `Content-Type` de JSON) ou o texto cru.
pub(crate) enum Body {
    Empty,
    Json(Value),
    Text(String),
}

fn unprocessable(errors: Vec<Value>) -> Response {
    json_response(StatusCode::UNPROCESSABLE_ENTITY, &json!({"detail": errors}))
}

fn json_content_type(headers: &HeaderMap) -> bool {
    let media = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    media == "application/json" || (media.starts_with("application/") && media.ends_with("+json"))
}

/// A primeira etapa: JSON que não se lê é 422 antes mesmo da autenticação. Sem `Content-Type` de
/// JSON o corpo vai cru e o modelo o recusa (`model_attributes_type`).
pub(crate) fn read_body(headers: &HeaderMap, bytes: &[u8]) -> Result<Body, Response> {
    if bytes.is_empty() {
        return Ok(Body::Empty);
    }
    if !json_content_type(headers) {
        return Ok(Body::Text(String::from_utf8_lossy(bytes).into_owned()));
    }
    serde_json::from_slice(bytes)
        .map(Body::Json)
        .map_err(|e| unprocessable(vec![crate::rest::json_invalid(bytes, &e)]))
}

/// O corpo de um modelo do Pydantic: tem de ser um objeto.
pub(crate) fn model(body: Body) -> Result<Map<String, Value>, Response> {
    let wrong_type = |input: Value| {
        unprocessable(vec![json!({
            "type": "model_attributes_type",
            "loc": ["body"],
            "msg": "Input should be a valid dictionary or object to extract fields from",
            "input": input,
        })])
    };
    match body {
        // `null` é corpo ausente para o FastAPI.
        Body::Empty | Body::Json(Value::Null) => Err(unprocessable(vec![json!({
            "type": "missing", "loc": ["body"], "msg": "Field required", "input": null,
        })])),
        Body::Text(text) => Err(wrong_type(Value::String(text))),
        Body::Json(Value::Object(map)) => Ok(map),
        Body::Json(other) => Err(wrong_type(other)),
    }
}

/// Os campos de um modelo, um a um, juntando os erros na ordem em que o Pydantic os acha.
pub(crate) struct Fields<'a> {
    map: &'a Map<String, Value>,
    errors: Vec<Value>,
}

/// `int` do Pydantic no modo padrão: inteiro, decimal sem parte fracionária, texto numérico
/// (com sinal, ou decimal de fração zero) e `bool`. (A mesma conta de `engine::clock`.)
fn lax_int(value: &Value) -> Result<i64, (&'static str, &'static str)> {
    const NOT_INT: (&str, &str) = (
        "int_parsing",
        "Input should be a valid integer, unable to parse string as an integer",
    );
    match value {
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok(i);
            }
            if n.as_u64().is_some() {
                return Ok(i64::MAX);
            }
            match n.as_f64() {
                Some(f) if f.abs() >= 1.0e19 => Err((
                    "int_parsing_size",
                    "Unable to parse input string as an integer, exceeded maximum size",
                )),
                Some(f) if f.fract() == 0.0 => Ok(f as i64),
                _ => Err((
                    "int_from_float",
                    "Input should be a valid integer, got a number with a fractional part",
                )),
            }
        }
        Value::String(s) => {
            let s = s.trim();
            let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
            if !fraction.bytes().all(|b| b == b'0') {
                return Err(NOT_INT);
            }
            match whole.parse::<i128>() {
                Ok(n) => Ok(i64::try_from(n).unwrap_or(if n < 0 { i64::MIN } else { i64::MAX })),
                Err(_) => Err(NOT_INT),
            }
        }
        _ => Err(("int_type", "Input should be a valid integer")),
    }
}

/// `bool` do Pydantic no modo padrão.
fn lax_bool(value: &Value) -> Result<bool, (&'static str, &'static str)> {
    const UNKNOWN: (&str, &str) = (
        "bool_parsing",
        "Input should be a valid boolean, unable to interpret input",
    );
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => match n.as_f64() {
            Some(0.0) => Ok(false),
            Some(1.0) => Ok(true),
            _ if n.is_i64() || n.is_u64() => Err(UNKNOWN),
            _ => Err(("bool_type", "Input should be a valid boolean")),
        },
        Value::String(s) => match s.to_lowercase().as_str() {
            "true" | "t" | "yes" | "y" | "on" | "1" => Ok(true),
            "false" | "f" | "no" | "n" | "off" | "0" => Ok(false),
            _ => Err(UNKNOWN),
        },
        _ => Err(("bool_type", "Input should be a valid boolean")),
    }
}

impl<'a> Fields<'a> {
    pub(crate) fn new(map: &'a Map<String, Value>) -> Fields<'a> {
        Fields {
            map,
            errors: Vec::new(),
        }
    }

    fn fail(&mut self, field: &str, kind: &str, msg: &str, input: &Value) {
        self.errors.push(json!({
            "type": kind, "loc": ["body", field], "msg": msg, "input": input,
        }));
    }

    fn missing(&mut self, field: &str) {
        let whole = Value::Object(self.map.clone());
        self.fail(field, "missing", "Field required", &whole);
    }

    /// `campo: str` (obrigatório) ou `campo: str = padrão`.
    pub(crate) fn string(&mut self, field: &str, default: Option<&str>) -> Option<String> {
        match self.map.get(field) {
            None => match default {
                Some(d) => Some(d.to_string()),
                None => {
                    self.missing(field);
                    None
                }
            },
            Some(Value::String(s)) => Some(s.clone()),
            Some(other) => {
                self.fail(
                    field,
                    "string_type",
                    "Input should be a valid string",
                    other,
                );
                None
            }
        }
    }

    /// `campo: str = Field(min_length=1)`: texto obrigatório e não vazio.
    pub(crate) fn nonempty_string(&mut self, field: &str) -> Option<String> {
        let value = self.string(field, None)?;
        if value.is_empty() {
            self.errors.push(json!({
                "type": "string_too_short",
                "loc": ["body", field],
                "msg": "String should have at least 1 character",
                "input": "",
                "ctx": {"min_length": 1},
            }));
            return None;
        }
        Some(value)
    }

    /// `campo: int` obrigatório.
    pub(crate) fn required_integer(&mut self, field: &str) -> Option<i64> {
        match self.map.get(field) {
            None => {
                self.missing(field);
                None
            }
            Some(v) => match lax_int(v) {
                Ok(n) => Some(n),
                Err((kind, msg)) => {
                    self.fail(field, kind, msg, v);
                    None
                }
            },
        }
    }

    /// `campo: Any = None`: o valor como veio, `null` se faltou.
    pub(crate) fn any(&self, field: &str) -> Value {
        self.map.get(field).cloned().unwrap_or(Value::Null)
    }

    /// `campo: str | None = None`: ausente e `null` são os dois "não mudar".
    fn opt_string(&mut self, field: &str) -> Option<String> {
        match self.map.get(field) {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(other) => {
                self.fail(
                    field,
                    "string_type",
                    "Input should be a valid string",
                    other,
                );
                None
            }
        }
    }

    /// Um nome de jogador: texto, sem espaços nas pontas, até 20 caracteres, não vazio.
    fn name(&mut self, field: &str) -> Option<String> {
        let raw = self.string(field, None)?;
        let cleaned = normalize_name(&raw);
        if cleaned.is_none() {
            self.errors.push(json!({
                "type": "value_error",
                "loc": ["body", field],
                "msg": "Value error, name must not be blank",
                "input": raw,
                "ctx": {"error": {}},
            }));
        }
        cleaned
    }

    pub(crate) fn boolean(&mut self, field: &str, default: bool) -> bool {
        match self.map.get(field) {
            None => default,
            Some(v) => lax_bool(v).unwrap_or_else(|(kind, msg)| {
                self.fail(field, kind, msg, v);
                default
            }),
        }
    }

    fn opt_boolean(&mut self, field: &str) -> Option<bool> {
        match self.map.get(field) {
            None | Some(Value::Null) => None,
            Some(v) => match lax_bool(v) {
                Ok(b) => Some(b),
                Err((kind, msg)) => {
                    self.fail(field, kind, msg, v);
                    None
                }
            },
        }
    }

    fn integer(&mut self, field: &str, default: i64) -> i64 {
        match self.map.get(field) {
            None => default,
            Some(v) => lax_int(v).unwrap_or_else(|(kind, msg)| {
                self.fail(field, kind, msg, v);
                default
            }),
        }
    }

    fn opt_integer(&mut self, field: &str) -> Option<i64> {
        match self.map.get(field) {
            None | Some(Value::Null) => None,
            Some(v) => match lax_int(v) {
                Ok(n) => Some(n),
                Err((kind, msg)) => {
                    self.fail(field, kind, msg, v);
                    None
                }
            },
        }
    }

    /// `campo: TimeControlConfig | None`: presente (mesmo `null`) é um valor; ausente, não.
    fn time_control(&mut self, field: &str) -> Change<Option<TimeControl>> {
        match self.map.get(field) {
            None => Change::Keep,
            Some(Value::Null) => Change::Set(None),
            Some(v) => match TimeControl::validate(v) {
                Ok(config) => Change::Set(Some(config)),
                Err(issues) => {
                    self.errors
                        .extend(issues.iter().map(|i| i.to_json(&["body", field])));
                    Change::Keep
                }
            },
        }
    }

    /// 422 se algum campo falhou.
    pub(crate) fn done(self) -> Result<(), Response> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(unprocessable(self.errors))
        }
    }
}

/// O corpo `{"<campo>": str}` das rotas `team`, `captain`, `action` e `claim`.
fn one_string(body: Body, field: &str) -> Result<String, Response> {
    let map = model(body)?;
    let mut fields = Fields::new(&map);
    let value = fields.string(field, None);
    fields.done()?;
    value.ok_or_else(|| detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error"))
}

// ---- As respostas ----

fn draft_error(error: DraftError) -> Response {
    let status = StatusCode::from_u16(error.fault.status()).unwrap_or(StatusCode::BAD_REQUEST);
    detail(status, error.message)
}

fn respond(result: Result<String, DraftError>) -> Response {
    match result {
        Ok(text) => text_response(StatusCode::OK, text),
        Err(error) => draft_error(error),
    }
}

/// `get_draft_player`: o `Bearer` do rascunho.
fn identify(
    reg: &Registry,
    headers: &HeaderMap,
    draft_id: &str,
    now: f64,
) -> Result<Identity, Response> {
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
    let Some(who) = reg.drafts.resolve(token, now) else {
        return Err(detail(StatusCode::UNAUTHORIZED, "Invalid token"));
    };
    if who.draft_id != draft_id {
        return Err(detail(
            StatusCode::FORBIDDEN,
            "Token does not match this draft",
        ));
    }
    Ok(who)
}

fn reject_spectator(who: &Identity) -> Result<(), Response> {
    if who.spectator {
        return Err(detail(
            StatusCode::FORBIDDEN,
            "Spectators cannot modify the draft",
        ));
    }
    Ok(())
}

fn require_host(who: &Identity, message: &str) -> Result<(), Response> {
    if who.host {
        return Ok(());
    }
    Err(draft_error(DraftError::new(Fault::NotHost, message)))
}

fn bad_request(text: impl Into<String>) -> Response {
    detail(StatusCode::BAD_REQUEST, text)
}

fn parse_game_type(text: &str) -> Result<GameType, Response> {
    match text {
        "QUICK" => Ok(GameType::Quick),
        "LONG" => Ok(GameType::Long),
        _ => Err(bad_request("game_type must be QUICK or LONG")),
    }
}

fn parse_mode(text: &str) -> Result<Mode, Response> {
    Mode::from_name(text).ok_or_else(|| bad_request(format!("Unknown draft_mode '{text}'")))
}

fn parse_stars(stars: i64) -> Result<u8, Response> {
    u8::try_from(stars)
        .ok()
        .filter(|s| (1..=4).contains(s))
        .ok_or_else(|| bad_request("max_hero_stars must be between 1 and 4"))
}

/// `_map_path`: 404 se o mapa não existe.
fn check_map(reg: &Registry, name: &str) -> Result<(), Response> {
    if !reg.has_map(name) {
        return Err(detail(
            StatusCode::NOT_FOUND,
            format!("Map '{name}' not found"),
        ));
    }
    Ok(())
}

// ---- As rotas ----

/// `GET /drafts/modes`.
pub async fn modes() -> Response {
    let list: Vec<Value> = Mode::ALL
        .iter()
        .map(|m| json!({"name": m.name(), "description": m.description()}))
        .collect();
    json_response(StatusCode::OK, &Value::Array(list))
}

/// `POST /drafts`: o corpo (422), o limite de criação do IP (429, o mesmo das partidas), o tipo, o
/// modo, as estrelas, o mapa (400 e 404, nesta ordem) e só então o rascunho; o limite só gasta
/// quando ele nasce.
pub async fn create(
    State(reg): Reg,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let map = match model(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut f = Fields::new(&map);
    let host_name = f.name("host_name");
    let map_name = f.string("map_name", Some("forgotten_island"));
    let game_type = f.string("game_type", Some("LONG"));
    let draft_mode = f.string("draft_mode", Some("sequential_ban_pick"));
    let cheats = f.boolean("cheats_enabled", false);
    let stars = f.integer("max_hero_stars", 4);
    let time_control = match f.time_control("time_control") {
        Change::Set(config) => config,
        Change::Keep => None,
    };
    if let Err(r) = f.done() {
        return r;
    }
    let (Some(host_name), Some(map_name), Some(game_type), Some(draft_mode)) =
        (host_name, map_name, game_type, draft_mode)
    else {
        return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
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
    let game_type = match parse_game_type(&game_type) {
        Ok(g) => g,
        Err(r) => return r,
    };
    let mode = match parse_mode(&draft_mode) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let max_hero_stars = match parse_stars(stars) {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Err(r) = check_map(&reg, &map_name) {
        return r;
    }
    let spec = NewDraft {
        host_name,
        map_name,
        game_type,
        mode,
        cheats,
        max_hero_stars,
        time_control,
    };
    match reg.drafts.create(spec, store::now_secs()) {
        Ok(created) => {
            budget.spend();
            json_response(
                StatusCode::CREATED,
                &json!({
                    "draft_id": created.draft_id,
                    "player_id": "p1",
                    "player_token": created.player_token,
                    "spectator_token": created.spectator_token,
                }),
            )
        }
        Err(CreateFault::Draft(error)) => draft_error(error),
        Err(CreateFault::Internal(why)) => {
            crate::live::error(&format!("falha ao criar o rascunho: {why}"));
            detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not create the draft",
            )
        }
    }
}

/// `PATCH /drafts/{id}/settings`.
pub async fn settings(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let map = match model(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut f = Fields::new(&map);
    let map_name = f.opt_string("map_name");
    let game_type = f.opt_string("game_type");
    let draft_mode = f.opt_string("draft_mode");
    let cheats = f.opt_boolean("cheats_enabled");
    let stars = f.opt_integer("max_hero_stars");
    let time_control = f.time_control("time_control");
    if let Err(r) = f.done() {
        return r;
    }
    if let Err(r) = require_host(&who, "Only the host may change draft settings") {
        return r;
    }
    let game_type = match game_type.as_deref().map(parse_game_type).transpose() {
        Ok(g) => g,
        Err(r) => return r,
    };
    let mode = match draft_mode.as_deref().map(parse_mode).transpose() {
        Ok(m) => m,
        Err(r) => return r,
    };
    let max_hero_stars = match stars.map(parse_stars).transpose() {
        Ok(s) => s,
        Err(r) => return r,
    };
    if let Some(name) = &map_name
        && let Err(r) = check_map(&reg, name)
    {
        return r;
    }
    let change = Settings {
        map_name,
        game_type,
        mode,
        cheats,
        max_hero_stars,
        time_control,
    };
    respond(reg.drafts.act(&who, now, |d| d.update_settings(change)))
}

/// `POST /drafts/{id}/join`: não precisa de token, e responde 200.
pub async fn join(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let map = match model(body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let mut f = Fields::new(&map);
    let name = f.name("display_name");
    if let Err(r) = f.done() {
        return r;
    }
    let Some(name) = name else {
        return detail(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error");
    };
    match reg.drafts.join(&draft_id, name, store::now_secs()) {
        Ok((player_id, token)) => json_response(
            StatusCode::OK,
            &json!({"draft_id": draft_id, "player_id": player_id, "player_token": token}),
        ),
        Err(JoinFault::Draft(error)) => draft_error(error),
        Err(JoinFault::Internal(why)) => {
            crate::live::error(&format!("falha ao entrar no rascunho: {why}"));
            detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not join the draft",
            )
        }
    }
}

/// `GET /drafts/{id}`.
pub async fn get(State(reg): Reg, Path(draft_id): Path<String>, headers: HeaderMap) -> Response {
    let now = store::now_secs();
    match identify(&reg, &headers, &draft_id, now) {
        Ok(who) => respond(reg.drafts.view(&who, now)),
        Err(r) => r,
    }
}

/// `POST /drafts/{id}/team`.
pub async fn team(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let text = match one_string(body, "team") {
        Ok(t) => t,
        Err(r) => return r,
    };
    if let Err(r) = reject_spectator(&who) {
        return r;
    }
    let team = match text.as_str() {
        "RED" => Team::Red,
        "BLUE" => Team::Blue,
        other => {
            return draft_error(DraftError::new(
                Fault::InvalidTeam,
                format!("Invalid team '{other}'"),
            ));
        }
    };
    respond(
        reg.drafts
            .act(&who, now, |d| d.set_team(&who.player_id, team)),
    )
}

/// `POST /drafts/{id}/leave-team`: sem corpo.
pub async fn leave_team(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    if let Err(r) = reject_spectator(&who) {
        return r;
    }
    respond(reg.drafts.act(&who, now, |d| d.leave_team(&who.player_id)))
}

/// `POST /drafts/{id}/randomize-teams`: só o anfitrião, sem corpo.
pub async fn randomize_teams(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    if let Err(r) = require_host(&who, "Only the host may randomize teams") {
        return r;
    }
    let mut rng = reg.drafts.rng();
    respond(reg.drafts.act(&who, now, |d| d.randomize_teams(&mut rng)))
}

/// `POST /drafts/{id}/captain`: só o anfitrião.
pub async fn captain(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let player_id = match one_string(body, "player_id") {
        Ok(p) => p,
        Err(r) => return r,
    };
    if let Err(r) = require_host(&who, "Only the host may set captains") {
        return r;
    }
    respond(reg.drafts.act(&who, now, |d| d.set_captain(&player_id)))
}

/// `POST /drafts/{id}/start`: só o anfitrião, sem corpo. O total de jogadores nos times tem de ser
/// um chaveamento do motor, e só entram no sorteio os heróis prontos de 1 a N estrelas.
pub async fn start(State(reg): Reg, Path(draft_id): Path<String>, headers: HeaderMap) -> Response {
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    if let Err(r) = require_host(&who, "Only the host may start the draft") {
        return r;
    }
    let mut rng = reg.drafts.rng();
    respond(reg.drafts.act(&who, now, |d| {
        let total = d.players.iter().filter(|p| p.team.is_some()).count();
        if !VALID_TOTALS.contains(&total) {
            return Err(DraftError::new(
                Fault::BadRequest,
                format!(
                    "{total} assigned players is not a valid match size (must be one of {VALID_TOTALS:?})."
                ),
            ));
        }
        let eligible = reg.draft_heroes(d.max_hero_stars);
        d.start(&eligible, &mut rng)
    }))
}

/// `POST /drafts/{id}/action`: o capitão da vez bane ou escolhe.
pub async fn action(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let hero = match one_string(body, "hero") {
        Ok(h) => h,
        Err(r) => return r,
    };
    if let Err(r) = reject_spectator(&who) {
        return r;
    }
    respond(
        reg.drafts
            .act(&who, now, |d| d.apply_action(&who.player_id, &hero)),
    )
}

/// `POST /drafts/{id}/claim`: cada jogador pega o herói do time dele. O último cria a partida,
/// pelo mesmo caminho do `POST /games` (com a moeda do draft), antes de responder.
pub async fn claim(
    State(reg): Reg,
    Path(draft_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body = match read_body(&headers, &body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let now = store::now_secs();
    let who = match identify(&reg, &headers, &draft_id, now) {
        Ok(w) => w,
        Err(r) => return r,
    };
    let hero = match one_string(body, "hero") {
        Ok(h) => h,
        Err(r) => return r,
    };
    if let Err(r) = reject_spectator(&who) {
        return r;
    }
    // Um `claim` de cada vez: o que cria a partida acaba antes de o seguinte olhar o rascunho.
    let gate = match reg.drafts.claim_gate(&draft_id, now) {
        Ok(g) => g,
        Err(e) => return draft_error(e),
    };
    let _turn = gate.lock().await;
    let plan = match reg.drafts.claim(&who, &hero, now) {
        Ok(ClaimStep::Done(view)) => return text_response(StatusCode::OK, view),
        Ok(ClaimStep::Create(plan)) => plan,
        Err(e) => return draft_error(e),
    };
    let new = NewGame {
        map_name: plan.map_name.clone(),
        red: plan.red.clone(),
        blue: plan.blue.clone(),
        game_type: plan.game_type,
        cheats_enabled: plan.cheats,
        player_names: plan.player_names.clone(),
        time_control: plan.time_control.clone(),
        bots: Vec::new(),
    };
    let created = match reg.create_with(new, plan.tie_breaker).await {
        Ok(c) => c,
        Err(CreateError::UnknownMap(name)) => {
            return detail(StatusCode::NOT_FOUND, format!("Map '{name}' not found"));
        }
        Err(CreateError::Invalid(text)) => return bad_request(text),
        Err(CreateError::Full) => {
            return detail(StatusCode::SERVICE_UNAVAILABLE, "Server is full");
        }
        Err(CreateError::Internal(why)) => {
            crate::live::error(&format!("falha ao criar a partida do rascunho: {why}"));
            return detail(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not create the game",
            );
        }
    };
    // O token de cada jogador na partida: o do herói que ele pegou.
    let game_tokens: Vec<(String, String)> = plan
        .claims
        .iter()
        .filter_map(|(player, hero_name)| {
            let hero_id = &reg.heroes().iter().find(|h| h.name == *hero_name)?.id;
            let (_, token) = created.player_tokens.iter().find(|(id, _)| id == hero_id)?;
            Some((player.clone(), token.clone()))
        })
        .collect();
    respond(reg.drafts.complete(
        &who,
        &created.game_id,
        &created.spectator_token,
        game_tokens,
        store::now_secs(),
    ))
}
