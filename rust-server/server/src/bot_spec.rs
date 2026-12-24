//! The `bots` field of `POST /games` (Python's `CreateBotSpec` and `SearchSettings`): reading and
//! validation with 422 errors in Pydantic's format, checked against the reference server
//! (`tools/servidor/sonda_bots.py`).
//!
//! Only the format is validated here. What the server knows how to play is another question (`BotSpec::unsupported`
//! and `Registry::create_with`): `random`, `heuristic` and the classic `ismcts` play; `ismcts` with
//! `artifact` (the learned search, B11b) and with `leaf_mode: "immediate"` (the leaf's immediate edge,
//! not yet ported) pass validation, as in Python, and are only then refused with 400.

use serde_json::{Map, Value, json};

/// A hero's bot type (Python's `BotKind`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BotKind {
    Random,
    Heuristic,
    Ismcts,
}

impl BotKind {
    pub fn name(self) -> &'static str {
        match self {
            BotKind::Random => "random",
            BotKind::Heuristic => "heuristic",
            BotKind::Ismcts => "ismcts",
        }
    }

    pub fn from_name(name: &str) -> Option<BotKind> {
        match name {
            "random" => Some(BotKind::Random),
            "heuristic" => Some(BotKind::Heuristic),
            "ismcts" => Some(BotKind::Ismcts),
            _ => None,
        }
    }
}

/// `PROD_DEFAULT_ITERATIONS`, `PROD_DEFAULT_DECISION_TIMEOUT_SECONDS` and the default `horizon` of
/// `SearchSettings`.
pub const DEFAULT_ITERATIONS: u32 = 200;
pub const DEFAULT_TIMEOUT_SECONDS: f64 = 5.0;
pub const DEFAULT_HORIZON: u16 = 2;

/// `ModelArtifactSpec`: the learned search's artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub reference: String,
    pub digest: String,
}

/// `SearchSettings`: the limits of an `ismcts` search, as Python stores them in `meta.json`.
#[derive(Clone, Debug, PartialEq)]
pub struct Search {
    pub iterations: u32,
    pub timeout_seconds: f64,
    pub learned_policy: bool,
    pub learned_value: bool,
    /// `leaf_mode == "immediate"`.
    pub immediate: bool,
    pub horizon: u16,
    pub artifact: Option<Artifact>,
}

impl Default for Search {
    /// `SearchSettings()`: what an `ismcts` without `search` uses.
    fn default() -> Search {
        Search {
            iterations: DEFAULT_ITERATIONS,
            timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
            learned_policy: false,
            learned_value: false,
            immediate: false,
            horizon: DEFAULT_HORIZON,
            artifact: None,
        }
    }
}

impl Search {
    /// `SearchSettings.model_dump()`, in the order of Python's fields.
    pub fn to_json(&self) -> Value {
        let source = |learned| if learned { "learned" } else { "heuristic" };
        json!({
            "iterations": self.iterations,
            "decision_timeout_seconds": self.timeout_seconds,
            "policy_source": source(self.learned_policy),
            "value_source": source(self.learned_value),
            "leaf_mode": if self.immediate { "immediate" } else { "bounded_continuation" },
            "horizon": self.horizon,
            "artifact": self.artifact.as_ref().map(|a| json!({
                "reference": a.reference,
                "digest": a.digest,
            })),
        })
    }

    /// The opposite of `to_json`, for the `meta.json` that comes back from disk. A field that is missing or does not
    /// fit stays at the default (the `meta.json` is ours, but may come from an older server).
    pub fn from_json(value: &Value) -> Search {
        let d = Search::default();
        let uint = |key: &str| value.get(key).and_then(Value::as_u64);
        let learned = |key: &str| value.get(key).and_then(Value::as_str) == Some("learned");
        Search {
            iterations: uint("iterations")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(d.iterations),
            timeout_seconds: value
                .get("decision_timeout_seconds")
                .and_then(Value::as_f64)
                .unwrap_or(d.timeout_seconds),
            learned_policy: learned("policy_source"),
            learned_value: learned("value_source"),
            immediate: value.get("leaf_mode").and_then(Value::as_str) == Some("immediate"),
            horizon: uint("horizon")
                .and_then(|n| u16::try_from(n).ok())
                .unwrap_or(d.horizon),
            artifact: value.get("artifact").and_then(|a| {
                Some(Artifact {
                    reference: a.get("reference")?.as_str()?.to_string(),
                    digest: a.get("digest")?.as_str()?.to_string(),
                })
            }),
        }
    }
}

/// A bot hero's declaration (`CreateBotSpec`): the type and, in `ismcts`, the search.
#[derive(Clone, Debug, PartialEq)]
pub struct BotSpec {
    pub kind: BotKind,
    pub search: Option<Search>,
}

impl BotSpec {
    pub fn new(kind: BotKind) -> BotSpec {
        BotSpec { kind, search: None }
    }

    /// As Python writes it in `meta.json` (`BotSpec.model_dump`): `{"kind", "search"}`.
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind.name(),
            "search": self.search.as_ref().map(Search::to_json),
        })
    }

    /// The opposite, for the game that comes back from disk; `None` if the JSON is not a known bot.
    pub fn from_json(value: &Value) -> Option<BotSpec> {
        let kind = BotKind::from_name(value.get("kind")?.as_str()?)?;
        let search = value
            .get("search")
            .filter(|s| s.is_object())
            .map(Search::from_json);
        Some(BotSpec { kind, search })
    }

    /// The search the bot uses: the declared one, or the default (`spec.search or SearchSettings()`).
    pub fn search_settings(&self) -> Search {
        self.search.clone().unwrap_or_default()
    }

    /// Does this server not yet play what the bot asks for? The reason, for the 400 on creation. These are valid:
    /// `random`, `heuristic` and the classic `ismcts` with a `bounded_continuation` leaf.
    pub fn unsupported(&self) -> Option<&'static str> {
        let search = self.search.as_ref()?;
        if search.artifact.is_some() {
            Some("a learned search ('artifact')")
        } else if search.immediate {
            Some("leaf_mode 'immediate'")
        } else {
            None
        }
    }
}

type Loc = Vec<Value>;

fn at(loc: &[Value], key: impl Into<Value>) -> Loc {
    let mut out = loc.to_vec();
    out.push(key.into());
    out
}

fn issue(kind: &str, loc: &[Value], msg: &str, input: &Value, ctx: Option<Value>) -> Value {
    let mut m = Map::new();
    m.insert("type".into(), json!(kind));
    m.insert("loc".into(), Value::Array(loc.to_vec()));
    m.insert("msg".into(), json!(msg));
    m.insert("input".into(), input.clone());
    if let Some(ctx) = ctx {
        m.insert("ctx".into(), ctx);
    }
    Value::Object(m)
}

/// `model_attributes_type`: the field is a model and something else came (FastAPI validates from
/// attributes, so the text is not plain Pydantic's `model_type`).
fn not_a_model(loc: &[Value], input: &Value) -> Value {
    issue(
        "model_attributes_type",
        loc,
        "Input should be a valid dictionary or object to extract fields from",
        input,
        None,
    )
}

/// A validator's `ValueError`: FastAPI serializes the exception, not the text (`ctx.error` comes out `{}`).
fn value_error(loc: &[Value], why: &str, input: &Value) -> Value {
    issue(
        "value_error",
        loc,
        &format!("Value error, {why}"),
        input,
        Some(json!({"error": {}})),
    )
}

fn missing(loc: &[Value], input: &Value) -> Value {
    issue("missing", loc, "Field required", input, None)
}

fn extra_forbidden(loc: &[Value], input: &Value) -> Value {
    issue(
        "extra_forbidden",
        loc,
        "Extra inputs are not permitted",
        input,
        None,
    )
}

/// `Literal[...]`: the value must be one of these texts.
fn literal(
    loc: &[Value],
    value: &Value,
    options: &[&str],
    errors: &mut Vec<Value>,
) -> Option<usize> {
    if let Some(i) = value
        .as_str()
        .and_then(|s| options.iter().position(|o| *o == s))
    {
        return Some(i);
    }
    let quoted: Vec<String> = options.iter().map(|o| format!("'{o}'")).collect();
    let expected = match quoted.as_slice() {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} or {last}", init.join(", ")),
    };
    errors.push(issue(
        "literal_error",
        loc,
        &format!("Input should be {expected}"),
        value,
        Some(json!({"expected": expected})),
    ));
    None
}

/// The digits of a Python integer with `_` between digits (`int("1_0") == 10`).
fn digits(text: &str) -> Option<i128> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || bytes[0] == b'_' || bytes[bytes.len() - 1] == b'_' {
        return None;
    }
    let mut value: i128 = 0;
    let mut last_underscore = false;
    let mut overflow = false;
    for b in bytes {
        match b {
            b'0'..=b'9' => {
                last_underscore = false;
                match value
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(i128::from(b - b'0')))
                {
                    Some(v) => value = v,
                    None => overflow = true,
                }
            }
            b'_' if !last_underscore => last_underscore = true,
            _ => return None,
        }
    }
    Some(if overflow { i128::MAX } else { value })
}

/// Pydantic's `int` in default mode: integer, decimal without a fractional part, numeric text (with
/// sign, spaces and `_`, or a zero-fraction decimal) and `bool`. Above 38 digits it saturates.
fn lax_int(value: &Value) -> Result<i128, (&'static str, &'static str)> {
    const NOT_INT: (&str, &str) = (
        "int_parsing",
        "Input should be a valid integer, unable to parse string as an integer",
    );
    match value {
        Value::Bool(b) => Ok(i128::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok(i128::from(i));
            }
            if let Some(u) = n.as_u64() {
                return Ok(i128::from(u));
            }
            match n.as_f64() {
                Some(f) if f.abs() >= 9.223_372_036_854_776e18 => Err((
                    "int_parsing_size",
                    "Unable to parse input string as an integer, exceeded maximum size",
                )),
                Some(f) if f.fract() == 0.0 => Ok(f as i128),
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
            let (negative, body) = match whole.as_bytes().first() {
                Some(b'-') => (true, &whole[1..]),
                Some(b'+') => (false, &whole[1..]),
                _ => (false, whole),
            };
            match digits(body) {
                Some(n) if negative => Ok(-n),
                Some(n) => Ok(n),
                None => Err(NOT_INT),
            }
        }
        _ => Err(("int_type", "Input should be a valid integer")),
    }
}

/// Pydantic's `float` in default mode: number, numeric text and `bool`.
fn lax_float(value: &Value) -> Result<f64, (&'static str, &'static str)> {
    match value {
        Value::Bool(b) => Ok(f64::from(u8::from(*b))),
        Value::Number(n) => n
            .as_f64()
            .ok_or(("float_type", "Input should be a valid number")),
        Value::String(s) => s.trim().parse::<f64>().map_err(|_| {
            (
                "float_parsing",
                "Input should be a valid number, unable to parse string as a number",
            )
        }),
        _ => Err(("float_type", "Input should be a valid number")),
    }
}

/// An `int` with `ge` and `le` (Pydantic's order: the cap first).
fn bounded_int(loc: &[Value], value: &Value, ge: i64, le: i64, errors: &mut Vec<Value>) {
    match lax_int(value) {
        Err((kind, msg)) => errors.push(issue(kind, loc, msg, value, None)),
        Ok(n) if n > i128::from(le) => errors.push(issue(
            "less_than_equal",
            loc,
            &format!("Input should be less than or equal to {le}"),
            value,
            Some(json!({"le": le})),
        )),
        Ok(n) if n < i128::from(ge) => errors.push(issue(
            "greater_than_equal",
            loc,
            &format!("Input should be greater than or equal to {ge}"),
            value,
            Some(json!({"ge": ge})),
        )),
        Ok(_) => {}
    }
}

/// A `float` with `ge` and `le`. `NaN` does not pass the cap, as in Python.
fn bounded_float(loc: &[Value], value: &Value, ge: f64, le: f64, errors: &mut Vec<Value>) {
    match lax_float(value) {
        Err((kind, msg)) => errors.push(issue(kind, loc, msg, value, None)),
        Ok(f) if f.is_nan() || f > le => errors.push(issue(
            "less_than_equal",
            loc,
            &format!("Input should be less than or equal to {le}"),
            value,
            Some(json!({"le": le})),
        )),
        Ok(f) if f < ge => errors.push(issue(
            "greater_than_equal",
            loc,
            &format!("Input should be greater than or equal to {ge}"),
            value,
            Some(json!({"ge": ge})),
        )),
        Ok(_) => {}
    }
}

/// `ModelArtifactSpec._safe_relative_reference`: a relative path, without `..`, without a backslash,
/// without control characters and without `:` in the first segment (`PurePosixPath` discards `//` and `.`).
fn safe_reference(value: &str) -> bool {
    if value != value.trim() || value.chars().any(char::is_control) || value.contains('\\') {
        return false;
    }
    if value.starts_with('/') {
        return false;
    }
    let mut parts = value.split('/').filter(|p| !p.is_empty() && *p != ".");
    let first = parts.next();
    if first == Some("..") || parts.any(|p| p == "..") {
        return false;
    }
    !first.is_some_and(|p| p.contains(':'))
}

/// `ModelArtifactSpec` (strict, no extra field): returns `true` if everything is right.
fn artifact(loc: &[Value], value: &Value, errors: &mut Vec<Value>) -> bool {
    let Value::Object(obj) = value else {
        errors.push(not_a_model(loc, value));
        return false;
    };
    let before = errors.len();
    match obj.get("reference") {
        None => errors.push(missing(&at(loc, "reference"), value)),
        Some(Value::String(s)) if s.is_empty() => errors.push(issue(
            "string_too_short",
            &at(loc, "reference"),
            "String should have at least 1 character",
            &obj["reference"],
            Some(json!({"min_length": 1})),
        )),
        Some(Value::String(s)) => {
            if !safe_reference(s) {
                errors.push(value_error(
                    &at(loc, "reference"),
                    "artifact reference must be a safe relative path",
                    &obj["reference"],
                ));
            }
        }
        Some(other) => errors.push(issue(
            "string_type",
            &at(loc, "reference"),
            "Input should be a valid string",
            other,
            None,
        )),
    }
    match obj.get("digest") {
        None => errors.push(missing(&at(loc, "digest"), value)),
        Some(Value::String(s)) => {
            let hex = s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
            if !hex {
                errors.push(issue(
                    "string_pattern_mismatch",
                    &at(loc, "digest"),
                    "String should match pattern '^[0-9a-f]{64}$'",
                    &obj["digest"],
                    Some(json!({"pattern": "^[0-9a-f]{64}$"})),
                ));
            }
        }
        Some(other) => errors.push(issue(
            "string_type",
            &at(loc, "digest"),
            "Input should be a valid string",
            other,
            None,
        )),
    }
    for (key, extra) in obj {
        if key != "reference" && key != "digest" {
            errors.push(extra_forbidden(&at(loc, key.as_str()), extra));
        }
    }
    errors.len() == before
}

/// `SearchSettings` (no extra field): the seven fields in Python's order, then the leftover ones,
/// then the rule "artifact exactly when there is a learned source".
fn search(loc: &[Value], value: &Value, errors: &mut Vec<Value>) -> Option<Search> {
    let Value::Object(obj) = value else {
        errors.push(not_a_model(loc, value));
        return None;
    };
    let before = errors.len();
    let sources = ["heuristic", "learned"];
    let mut found = Search::default();
    let mut learned = false;
    if let Some(v) = obj.get("iterations") {
        bounded_int(&at(loc, "iterations"), v, 1, 1000, errors);
        if let Ok(n) = lax_int(v) {
            found.iterations = u32::try_from(n).unwrap_or(found.iterations);
        }
    }
    if let Some(v) = obj.get("decision_timeout_seconds") {
        bounded_float(&at(loc, "decision_timeout_seconds"), v, 0.05, 15.0, errors);
        if let Ok(f) = lax_float(v) {
            found.timeout_seconds = f;
        }
    }
    for field in ["policy_source", "value_source"] {
        if let Some(v) = obj.get(field) {
            let chosen = literal(&at(loc, field), v, &sources, errors);
            learned |= chosen == Some(1);
            match field {
                "policy_source" => found.learned_policy = chosen == Some(1),
                _ => found.learned_value = chosen == Some(1),
            }
        }
    }
    if let Some(v) = obj.get("leaf_mode") {
        let chosen = literal(
            &at(loc, "leaf_mode"),
            v,
            &["immediate", "bounded_continuation"],
            errors,
        );
        found.immediate = chosen == Some(0);
    }
    if let Some(v) = obj.get("horizon") {
        bounded_int(&at(loc, "horizon"), v, 0, 10, errors);
        if let Ok(n) = lax_int(v) {
            found.horizon = u16::try_from(n).unwrap_or(found.horizon);
        }
    }
    let mut has_artifact = false;
    match obj.get("artifact") {
        None | Some(Value::Null) => {}
        Some(v) => {
            has_artifact = artifact(&at(loc, "artifact"), v, errors);
            if has_artifact {
                found.artifact = Some(Artifact {
                    reference: v["reference"].as_str().unwrap_or_default().to_string(),
                    digest: v["digest"].as_str().unwrap_or_default().to_string(),
                });
            }
        }
    }
    const KNOWN: [&str; 7] = [
        "iterations",
        "decision_timeout_seconds",
        "policy_source",
        "value_source",
        "leaf_mode",
        "horizon",
        "artifact",
    ];
    for (key, extra) in obj {
        if !KNOWN.contains(&key.as_str()) {
            errors.push(extra_forbidden(&at(loc, key.as_str()), extra));
        }
    }
    if errors.len() == before && learned != has_artifact {
        errors.push(value_error(
            loc,
            "artifact is required exactly when a learned source is configured",
            value,
        ));
    }
    (errors.len() == before).then_some(found)
}

/// `CreateBotSpec`: `kind` and `search` in Python's order, and the rule "`search` only with `ismcts`".
fn spec(loc: &[Value], value: &Value, errors: &mut Vec<Value>) -> Option<BotSpec> {
    let Value::Object(obj) = value else {
        errors.push(not_a_model(loc, value));
        return None;
    };
    let before = errors.len();
    let kind = match obj.get("kind") {
        None => {
            errors.push(missing(&at(loc, "kind"), value));
            None
        }
        Some(v) => literal(
            &at(loc, "kind"),
            v,
            &["random", "heuristic", "ismcts"],
            errors,
        )
        .and_then(|i| BotKind::from_name(["random", "heuristic", "ismcts"][i])),
    };
    let mut settings = None;
    if let Some(v) = obj.get("search").filter(|v| !v.is_null()) {
        let loc = at(loc, "search");
        settings = search(&loc, v, errors);
        // The field's validator only runs if the field itself passed.
        if settings.is_some() && kind != Some(BotKind::Ismcts) {
            errors.push(value_error(
                &loc,
                "search settings are only valid for kind='ismcts'",
                v,
            ));
        }
    }
    if errors.len() == before {
        kind.map(|kind| BotSpec {
            kind,
            search: settings,
        })
    } else {
        None
    }
}

/// `bots: dict[str, CreateBotSpec] | None` of the `POST /games` body. The errors go to `errors`
/// (`loc` with `body` in front); with no error, the list in the order the keys came.
pub fn parse_bots(value: &Value, errors: &mut Vec<Value>) -> Vec<(String, BotSpec)> {
    let loc: Loc = vec![json!("body"), json!("bots")];
    let Value::Object(map) = value else {
        errors.push(issue(
            "dict_type",
            &loc,
            "Input should be a valid dictionary",
            value,
            None,
        ));
        return Vec::new();
    };
    let mut out = Vec::new();
    for (hero, v) in map {
        if let Some(parsed) = spec(&at(&loc, hero.as_str()), v, errors) {
            out.push((hero.clone(), parsed));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors_of(bots: Value) -> Vec<Value> {
        let mut errors = Vec::new();
        parse_bots(&bots, &mut errors);
        errors
    }

    fn kinds(errors: &[Value]) -> Vec<&str> {
        errors
            .iter()
            .map(|e| e["type"].as_str().unwrap_or("?"))
            .collect()
    }

    #[test]
    fn valid_specs_keep_the_order_of_the_keys() {
        let mut errors = Vec::new();
        let got = parse_bots(
            &json!({
                "hero_brogan": {"kind": "random"},
                "hero_arien": {"kind": "ismcts", "search": {"iterations": "10", "horizon": 3.0}},
                "hero_x": {"kind": "heuristic", "ignored": 1},
            }),
            &mut errors,
        );
        assert!(errors.is_empty(), "{errors:?}");
        let names: Vec<&str> = got.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(names, ["hero_brogan", "hero_arien", "hero_x"]);
        assert_eq!(got[1].1.kind, BotKind::Ismcts);
        // The declared search stays in the declaration (with the default for what was missing) and the one that did not come does not.
        let search = got[1].1.search.as_ref().expect("the declared search");
        assert_eq!((search.iterations, search.horizon), (10, 3));
        assert_eq!(search.timeout_seconds, DEFAULT_TIMEOUT_SECONDS);
        assert!(got[0].1.search.is_none() && got[2].1.search.is_none());
        assert!(got.iter().all(|(_, s)| s.unsupported().is_none()));
    }

    #[test]
    fn shapes_of_the_top_level() {
        let e = errors_of(json!(5));
        assert_eq!(
            e[0],
            json!({"type": "dict_type", "loc": ["body", "bots"],
                   "msg": "Input should be a valid dictionary", "input": 5})
        );
        let e = errors_of(json!({"h": 5}));
        assert_eq!(kinds(&e), ["model_attributes_type"]);
        assert_eq!(e[0]["loc"], json!(["body", "bots", "h"]));
        let e = errors_of(json!({"h": {}}));
        assert_eq!(
            e[0],
            json!({"type": "missing", "loc": ["body", "bots", "h", "kind"],
                   "msg": "Field required", "input": {}})
        );
    }

    #[test]
    fn kind_literal_error_names_the_three_kinds() {
        let e = errors_of(json!({"h": {"kind": ["random"]}}));
        assert_eq!(
            e[0],
            json!({"type": "literal_error", "loc": ["body", "bots", "h", "kind"],
                   "msg": "Input should be 'random', 'heuristic' or 'ismcts'", "input": ["random"],
                   "ctx": {"expected": "'random', 'heuristic' or 'ismcts'"}})
        );
        for bad in [json!("Random"), json!(" random"), json!(null), json!(3)] {
            assert_eq!(
                kinds(&errors_of(json!({"h": {"kind": bad}}))),
                ["literal_error"]
            );
        }
    }

    #[test]
    fn search_is_only_for_ismcts() {
        let e = errors_of(json!({"h": {"kind": "random", "search": {}}}));
        assert_eq!(
            e[0],
            json!({"type": "value_error", "loc": ["body", "bots", "h", "search"],
                   "msg": "Value error, search settings are only valid for kind='ismcts'",
                   "input": {}, "ctx": {"error": {}}})
        );
        // Without a valid `kind` the rule also applies, after the `kind` error.
        let e = errors_of(json!({"h": {"kind": "foo", "search": {}}}));
        assert_eq!(kinds(&e), ["literal_error", "value_error"]);
        // A `search` that did not pass its own fields does not reach the rule.
        let e = errors_of(json!({"h": {"kind": "random", "search": {"iterations": 0}}}));
        assert_eq!(kinds(&e), ["greater_than_equal"]);
        let e = errors_of(json!({"h": {"kind": "foo", "search": 5}}));
        assert_eq!(kinds(&e), ["literal_error", "model_attributes_type"]);
        // `null` is the same as absent.
        assert!(errors_of(json!({"h": {"kind": "random", "search": null}})).is_empty());
    }

    #[test]
    fn search_numbers_follow_pydantic_lax_mode() {
        let ok = |s: Value| errors_of(json!({"h": {"kind": "ismcts", "search": s}}));
        for good in [
            json!({"iterations": 10}),
            json!({"iterations": "10"}),
            json!({"iterations": " 10 "}),
            json!({"iterations": "+10"}),
            json!({"iterations": "1_0"}),
            json!({"iterations": "10.0"}),
            json!({"iterations": true}),
            json!({"iterations": 1.0}),
            json!({"iterations": 1000}),
            json!({"decision_timeout_seconds": 5}),
            json!({"decision_timeout_seconds": "5.5"}),
            json!({"decision_timeout_seconds": " 5 "}),
            json!({"decision_timeout_seconds": "1e1"}),
            json!({"decision_timeout_seconds": true}),
            json!({"decision_timeout_seconds": 0.05}),
            json!({"decision_timeout_seconds": 15}),
            json!({"horizon": 0}),
            json!({"horizon": "3"}),
        ] {
            assert!(ok(good.clone()).is_empty(), "{good}");
        }
        let bad = |s: Value| kinds(&ok(s)).first().map(|k| (*k).to_string());
        assert_eq!(
            bad(json!({"iterations": "1e1"})).as_deref(),
            Some("int_parsing")
        );
        assert_eq!(
            bad(json!({"iterations": ""})).as_deref(),
            Some("int_parsing")
        );
        assert_eq!(bad(json!({"iterations": []})).as_deref(), Some("int_type"));
        assert_eq!(
            bad(json!({"iterations": false})).as_deref(),
            Some("greater_than_equal")
        );
        assert_eq!(
            bad(json!({"iterations": 1001})).as_deref(),
            Some("less_than_equal")
        );
        assert_eq!(
            bad(json!({"iterations": 10.5})).as_deref(),
            Some("int_from_float")
        );
        assert_eq!(
            bad(json!({"iterations": 1e30})).as_deref(),
            Some("int_parsing_size")
        );
        assert_eq!(
            bad(json!({"iterations": "99999999999999999999999"})).as_deref(),
            Some("less_than_equal")
        );
        assert_eq!(
            bad(json!({"decision_timeout_seconds": "nan"})).as_deref(),
            Some("less_than_equal")
        );
        assert_eq!(
            bad(json!({"decision_timeout_seconds": ""})).as_deref(),
            Some("float_parsing")
        );
        assert_eq!(
            bad(json!({"decision_timeout_seconds": null})).as_deref(),
            Some("float_type")
        );
        assert_eq!(
            bad(json!({"decision_timeout_seconds": 0})).as_deref(),
            Some("greater_than_equal")
        );
        assert_eq!(
            bad(json!({"horizon": 11})).as_deref(),
            Some("less_than_equal")
        );
        // Messages and `ctx` of the limits.
        let e = ok(json!({"decision_timeout_seconds": 15.5}));
        assert_eq!(e[0]["msg"], "Input should be less than or equal to 15");
        assert_eq!(e[0]["ctx"], json!({"le": 15.0}));
        let e = ok(json!({"decision_timeout_seconds": 0.01}));
        assert_eq!(e[0]["msg"], "Input should be greater than or equal to 0.05");
        assert_eq!(e[0]["ctx"], json!({"ge": 0.05}));
    }

    #[test]
    fn search_reports_every_field_then_extras_in_order() {
        let e = errors_of(json!({"h": {"kind": "ismcts", "search": {
            "zzz": 1, "value_source": "x", "policy_source": "y", "leaf_mode": "z",
            "horizon": 99, "iterations": 0, "aaa": 2}}}));
        let locs: Vec<String> = e
            .iter()
            .map(|x| x["loc"].as_array().unwrap().last().unwrap().to_string())
            .collect();
        assert_eq!(
            locs,
            [
                "\"iterations\"",
                "\"policy_source\"",
                "\"value_source\"",
                "\"leaf_mode\"",
                "\"horizon\"",
                "\"zzz\"",
                "\"aaa\"",
            ]
        );
    }

    #[test]
    fn learned_sources_need_an_artifact() {
        let digest = "a".repeat(64);
        let with = |s: Value| errors_of(json!({"h": {"kind": "ismcts", "search": s}}));
        assert!(
            with(json!({"policy_source": "learned",
                        "artifact": {"reference": "a/b", "digest": digest}}))
            .is_empty()
        );
        let e = with(json!({"policy_source": "learned", "artifact": null}));
        assert_eq!(
            e[0]["msg"],
            "Value error, artifact is required exactly when a learned source is configured"
        );
        assert_eq!(e[0]["loc"], json!(["body", "bots", "h", "search"]));
        let e = with(json!({"artifact": {"reference": "a", "digest": digest}}));
        assert_eq!(kinds(&e), ["value_error"]);
    }

    #[test]
    fn artifact_reference_and_digest_rules() {
        let digest = "a".repeat(64);
        let bad_ref = |r: Value| {
            let e = errors_of(json!({"h": {"kind": "ismcts", "search": {
                "policy_source": "learned", "artifact": {"reference": r, "digest": digest}}}}));
            kinds(&e).first().map(|k| (*k).to_string())
        };
        for ok in ["a/b", "a//b", "a/./b", "a/b/", "."] {
            assert_eq!(bad_ref(json!(ok)), None, "{ok}");
        }
        for unsafe_ref in ["../b", " a", "/a", "a\\b", "c:/b", "a\u{1}b", "a/../b"] {
            assert_eq!(
                bad_ref(json!(unsafe_ref)).as_deref(),
                Some("value_error"),
                "{unsafe_ref}"
            );
        }
        assert_eq!(bad_ref(json!("")).as_deref(), Some("string_too_short"));
        assert_eq!(bad_ref(json!(5)).as_deref(), Some("string_type"));
        let e = errors_of(json!({"h": {"kind": "ismcts", "search": {
            "policy_source": "learned", "artifact": {"reference": "a", "digest": "A".repeat(64)}}}}));
        assert_eq!(kinds(&e), ["string_pattern_mismatch"]);
        let e = errors_of(json!({"h": {"kind": "ismcts", "search": {
            "policy_source": "learned", "artifact": {"digest": digest, "x": 1}}}}));
        assert_eq!(kinds(&e), ["missing", "extra_forbidden"]);
        assert_eq!(e[0]["input"], json!({"digest": digest, "x": 1}));
        let e = errors_of(json!({"h": {"kind": "ismcts", "search": {"artifact": 5}}}));
        assert_eq!(kinds(&e), ["model_attributes_type"]);
    }

    #[test]
    fn spec_round_trips_through_the_meta_format() {
        let spec = BotSpec::new(BotKind::Random);
        assert_eq!(spec.to_json(), json!({"kind": "random", "search": null}));
        assert_eq!(BotSpec::from_json(&spec.to_json()), Some(spec));
        assert_eq!(BotSpec::from_json(&json!({"kind": "nope"})), None);
        assert_eq!(BotSpec::from_json(&json!(3)), None);
        // The search goes to disk as Python's `model_dump` and comes back the same.
        let mut errors = Vec::new();
        let got = parse_bots(
            &json!({"h": {"kind": "ismcts", "search": {"iterations": "7", "decision_timeout_seconds": 2,
                                                       "leaf_mode": "immediate", "horizon": 1}}}),
            &mut errors,
        );
        assert!(errors.is_empty(), "{errors:?}");
        let spec = got[0].1.clone();
        assert_eq!(
            spec.to_json(),
            json!({"kind": "ismcts", "search": {
                "iterations": 7, "decision_timeout_seconds": 2.0, "policy_source": "heuristic",
                "value_source": "heuristic", "leaf_mode": "immediate", "horizon": 1,
                "artifact": null}})
        );
        assert_eq!(BotSpec::from_json(&spec.to_json()), Some(spec.clone()));
        // What this server does not yet play: the immediate edge and the artifact.
        assert_eq!(spec.unsupported(), Some("leaf_mode 'immediate'"));
        let digest = "a".repeat(64);
        let mut errors = Vec::new();
        let got = parse_bots(
            &json!({"h": {"kind": "ismcts", "search": {"policy_source": "learned",
                    "artifact": {"reference": "a/b", "digest": digest}}}}),
            &mut errors,
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            got[0].1.unsupported(),
            Some("a learned search ('artifact')")
        );
        assert_eq!(
            BotSpec::from_json(&got[0].1.to_json()),
            Some(got[0].1.clone())
        );
    }
}
