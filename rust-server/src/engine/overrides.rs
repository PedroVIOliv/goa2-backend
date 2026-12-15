//! The consensus overrides (`goa2/engine/overrides.py`): the 19 operations that the table approves by
//! vote to fix a game (`patch`, values and pieces) or unblock it (`unstick`, flow).
//!
//! Only what changes the game lives here, pure: no vote, clock or network (that belongs to the server). The
//! path is a single one, live and in the log redo (`apply_override_decision`): it reads the arguments like
//! Python's Pydantic (integer coming from text, from `true` or from `5.0`; extra keys ignored; the
//! error text the same), applies, and **redoes the open request** against the new board (the old
//! `request_id` stops being valid). Failure at any point returns the state as it was.
//!
//! Intentional differences (the Rust compact model, see `docs/pesquisa/servidor-rust.md`):
//! - gold above 65535, wave or life above 255, item or marker outside -128..127 are
//!   refused (`invalid_result`): the fields are `u16`, `u8` and `i8`;
//! - `add_effect` takes what production takes (free ids, a source that is no unit, closing steps, a
//!   granted passive, any turn) but for a `source_card_id` or a `token_id` that names nothing, a
//!   `split_axis` outside `q`, `r` and `s`, a `finishing_steps` step `steps/json.rs` does not read (all but
//!   `restore_card_initiative`) and the granted passive of an effect not ported; those are refused with
//!   `invalid_args` (`docs/varredura-python.md`, section (ii));
//! - a marker does not accept a `source_id` that is not a unit of the game (Python's `"system"`
//!   does not exist here);
//! - `end_turn` and the resumption of `set_life_counters` need a hero as the actor (Python accepts
//!   a minion and continues without a hero); with a minion, the operation is refused.

use crate::data::{CardState, Color, Stat, Tier};
use crate::domain::board::{Hex, MinionType, Team};
use crate::domain::state::{
    CardId, EntityId, EntityKind, FOREIGN, Game, Marker, MarkerType, Phase, State,
};
use crate::engine::active::{
    ActiveEffect, AffectsFilter, Axis, DisplacementType, DurationType, EffectScope, EffectType,
    NAMED_EFFECT_BASE, Shape, TURN_CLAMP,
};
use crate::engine::combat::{Victory, Winner};
use crate::engine::session::{Session, SessionResult, py_repr, py_str};
use crate::engine::steps::Step;
use crate::engine::{try_process_stack, try_process_stack_anchored};
use crate::error::EngineError;
use serde_json::{Map, Value};
use std::fmt;

/// A refused operation: `code` is the machine text that the client reads (`reason.code`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverrideError {
    pub code: &'static str,
    pub message: String,
}

impl fmt::Display for OverrideError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for OverrideError {}

/// The step loop found a defect while the operation ran the stack. The server restores the copy it
/// took before the operation, so the proposal fails and the game goes on.
fn engine_failure(e: EngineError) -> OverrideError {
    OverrideError {
        code: "invalid_result",
        message: e.to_string(),
    }
}

fn fail<T>(code: &'static str, message: impl Into<String>) -> Result<T, OverrideError> {
    Err(OverrideError {
        code,
        message: message.into(),
    })
}

/// An operation's family (`family` of `OverrideOp`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Family {
    Patch,
    Unstick,
}

impl Family {
    pub fn name(self) -> &'static str {
        match self {
            Family::Patch => "patch",
            Family::Unstick => "unstick",
        }
    }
}

/// A registry operation: the name, the family, the label (which appears when the summary fails) and the
/// summary template (`summary_template`, with `{field}`).
#[derive(Debug)]
pub struct OpInfo {
    pub name: &'static str,
    pub family: Family,
    pub label: &'static str,
    template: &'static str,
}

const fn op(
    name: &'static str,
    family: Family,
    label: &'static str,
    template: &'static str,
) -> OpInfo {
    OpInfo {
        name,
        family,
        label,
        template,
    }
}

/// `OVERRIDE_OPS`: the 19 operations.
pub const OPS: [OpInfo; 19] = [
    op(
        "move_entity",
        Family::Patch,
        "Move entity",
        "Move {entity_id} to {hex}",
    ),
    op(
        "remove_entity",
        Family::Patch,
        "Remove entity from board",
        "Remove {entity_id} from the board",
    ),
    op(
        "place_entity",
        Family::Patch,
        "Place entity on board",
        "Place {entity_id} at {hex}",
    ),
    op(
        "set_gold",
        Family::Patch,
        "Set gold",
        "Set {hero_id} gold to {value}",
    ),
    op(
        "set_level",
        Family::Patch,
        "Set level",
        "Set {hero_id} level to {value}",
    ),
    op(
        "set_wave_counter",
        Family::Patch,
        "Set wave counter",
        "Set wave counter of {lane_id} to {value}",
    ),
    op(
        "set_tie_breaker_team",
        Family::Patch,
        "Set tie-breaker / coin face",
        "Set tie-breaker team to {team}",
    ),
    op(
        "set_life_counters",
        Family::Patch,
        "Set life counters",
        "Set {team} life counters to {value}",
    ),
    op(
        "move_card",
        Family::Patch,
        "Move card between zones",
        "Move card {card_id} of {hero_id} to {zone}",
    ),
    op(
        "swap_item_card",
        Family::Patch,
        "Swap upgrade with its item",
        "Swap {hero_id}'s {color} tier {tier} upgrade with its item",
    ),
    op(
        "set_item",
        Family::Patch,
        "Set item count",
        "Set {hero_id} {stat} items to {value}",
    ),
    op(
        "add_marker",
        Family::Patch,
        "Place marker",
        "Place {marker_type} marker on {target_id}",
    ),
    op(
        "remove_marker",
        Family::Patch,
        "Return marker to supply",
        "Return {marker_type} marker to supply",
    ),
    op(
        "add_effect",
        Family::Patch,
        "Add active effect",
        "Add effect {effect}",
    ),
    op(
        "remove_effect",
        Family::Patch,
        "Remove active effect",
        "Remove effect {effect_id}",
    ),
    op(
        "skip_input",
        Family::Unstick,
        "Skip the pending input",
        "Skip the pending input request",
    ),
    op(
        "abort_action",
        Family::Unstick,
        "Abort the current action",
        "Abort the current action",
    ),
    op(
        "end_turn",
        Family::Unstick,
        "Force end of hero turn",
        "Force the current hero turn to end",
    ),
    op(
        "force_actor",
        Family::Unstick,
        "Fix the current actor",
        "Set the current actor to {hero_id}",
    ),
];

/// `get_op`: the operation by name.
pub fn find_op(name: &str) -> Option<&'static OpInfo> {
    OPS.iter().find(|o| o.name == name)
}

/// The error of `get_op` for a name that does not exist.
pub fn unknown_op(name: &str) -> OverrideError {
    OverrideError {
        code: "unknown_op",
        message: format!("Unknown override op {}", py_repr(name)),
    }
}

/// `summarize_op`: the summary template with the **raw** arguments (as the client sent them). A
/// missing key falls back to `"{label}: {args}"`. `None` when the arguments are not even an object (Python's
/// `format(**args)` raises; the history label handles that).
pub fn summarize(op: &OpInfo, args: &Value) -> Option<String> {
    let Value::Object(map) = args else {
        return None;
    };
    let mut out = String::with_capacity(op.template.len() + 16);
    let mut rest = op.template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        // The templates are ours: every `{` has its `}`.
        let close = after.find('}')?;
        match map.get(&after[..close]) {
            Some(value) => out.push_str(&py_str(value)),
            None => return Some(format!("{}: {}", op.label, py_str(args))),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Some(out)
}

// ---- The arguments, read like Python's Pydantic ---------------------------------------------------

/// A Pydantic validation error: where, of what type, the text and the received value.
struct PyErr {
    loc: Vec<&'static str>,
    ty: &'static str,
    msg: String,
    input: Value,
}

/// `repr()` of the value, which is what Pydantic shows in `input_value`.
fn repr_value(value: &Value) -> String {
    match value {
        Value::String(s) => py_repr(s),
        other => py_str(other),
    }
}

/// Pydantic's `repr` for `input_value`: above 50 bytes the start (25) stays, `...` and the end
/// (24), cut at a character boundary.
fn truncated(value: &Value) -> String {
    let text = repr_value(value);
    if text.len() <= 50 {
        return text;
    }
    let mut head = 25;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - 24;
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}...{}", &text[..head], &text[tail..])
}

/// The Python type name (`input_type`).
fn py_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// The text of Pydantic 2.13's `ValidationError`.
fn pydantic_text(model: &str, errors: &[PyErr]) -> String {
    let n = errors.len();
    let mut out = format!(
        "{n} validation error{} for {model}",
        if n == 1 { "" } else { "s" }
    );
    for e in errors {
        out.push('\n');
        if !e.loc.is_empty() {
            out.push_str(&e.loc.join("."));
            out.push('\n');
        }
        out.push_str(&format!(
            "  {} [type={}, input_value={}, input_type={}]\n    For further information visit https://errors.pydantic.dev/2.13/v/{}",
            e.msg,
            e.ty,
            truncated(&e.input),
            py_type(&e.input),
            e.ty
        ));
    }
    out
}

/// "'A'", "'A' or 'B'" or "'A', 'B' or 'C'": the list of values Pydantic accepts.
fn one_of(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} or {last}", init.join(", ")),
    }
}

/// An integer as Pydantic reads it in the default mode: integer, `true`/`false`, decimal without a fraction
/// (`5.0`) or text (`"5"`, `" 5 "`, `"+5"`, `"1_0"`, `"5.0"`). `Err((type, text))` if it cannot.
pub(crate) fn lax_int(value: &Value) -> Result<i128, (&'static str, &'static str)> {
    const PARSING: (&str, &str) = (
        "int_parsing",
        "Input should be a valid integer, unable to parse string as an integer",
    );
    match value {
        Value::Bool(b) => Ok(i128::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i128::from(i))
            } else if let Some(u) = n.as_u64() {
                Ok(i128::from(u))
            } else {
                let f = n.as_f64().unwrap_or(f64::NAN);
                if f.is_finite() && f.fract() == 0.0 {
                    // Above `i128` the value is just "huge": the fields' limits refuse it.
                    Ok(f as i128)
                } else {
                    Err((
                        "int_from_float",
                        "Input should be a valid integer, got a number with a fractional part",
                    ))
                }
            }
        }
        Value::String(s) => {
            let text = s.trim();
            let (negative, digits) = match text.as_bytes().first() {
                Some(b'-') => (true, &text[1..]),
                Some(b'+') => (false, &text[1..]),
                _ => (false, text),
            };
            // `5.0` is valid, `5.5` and `5e0` are not.
            let whole = match digits.split_once('.') {
                Some((whole, frac)) if !frac.is_empty() && frac.bytes().all(|b| b == b'0') => whole,
                Some(_) => return Err(PARSING),
                None => digits,
            };
            let valid = !whole.is_empty()
                && !whole.starts_with('_')
                && !whole.ends_with('_')
                && !whole.contains("__")
                && whole.bytes().all(|b| b.is_ascii_digit() || b == b'_');
            if !valid {
                return Err(PARSING);
            }
            let clean: String = whole.chars().filter(|c| *c != '_').collect();
            match clean.parse::<i128>() {
                Ok(n) => Ok(if negative { -n } else { n }),
                Err(_) => Ok(if negative { i128::MIN } else { i128::MAX }),
            }
        }
        _ => Err(("int_type", "Input should be a valid integer")),
    }
}

/// Reads the fields of an argument object and gathers the errors, like Pydantic.
struct Reader<'a> {
    model: &'static str,
    obj: &'a Map<String, Value>,
    /// The whole object: it is the `input_value` of a missing field.
    whole: &'a Value,
    /// The path prefix (`hex` inside `hex.q`).
    prefix: Vec<&'static str>,
    errors: Vec<PyErr>,
}

impl<'a> Reader<'a> {
    /// `Err(text)` if the arguments are not even an object.
    fn new(model: &'static str, args: &'a Value) -> Result<Reader<'a>, String> {
        match args {
            Value::Object(obj) => Ok(Reader {
                model,
                obj,
                whole: args,
                prefix: Vec::new(),
                errors: Vec::new(),
            }),
            other => Err(pydantic_text(
                model,
                &[PyErr {
                    loc: Vec::new(),
                    ty: "model_type",
                    msg: format!("Input should be a valid dictionary or instance of {model}"),
                    input: other.clone(),
                }],
            )),
        }
    }

    fn push(&mut self, name: &'static str, ty: &'static str, msg: String, input: &Value) {
        let mut loc = self.prefix.clone();
        loc.push(name);
        self.errors.push(PyErr {
            loc,
            ty,
            msg,
            input: input.clone(),
        });
    }

    fn missing(&mut self, name: &'static str) {
        let whole = self.whole.clone();
        self.push(name, "missing", "Field required".into(), &whole);
    }

    fn string(&mut self, name: &'static str) -> Option<String> {
        match self.obj.get(name) {
            None => {
                self.missing(name);
                None
            }
            Some(Value::String(s)) => Some(s.clone()),
            Some(other) => {
                let other = other.clone();
                self.push(
                    name,
                    "string_type",
                    "Input should be a valid string".into(),
                    &other,
                );
                None
            }
        }
    }

    /// An integer with limits; `required` says whether absence is an error (otherwise returns `default`).
    fn int(
        &mut self,
        name: &'static str,
        required: bool,
        default: i128,
        ge: Option<i128>,
        le: Option<i128>,
    ) -> Option<i128> {
        let Some(value) = self.obj.get(name) else {
            if required {
                self.missing(name);
                return None;
            }
            return Some(default);
        };
        let value = value.clone();
        match lax_int(&value) {
            Err((ty, msg)) => {
                self.push(name, ty, msg.into(), &value);
                None
            }
            Ok(n) => {
                if let Some(min) = ge.filter(|min| n < *min) {
                    self.push(
                        name,
                        "greater_than_equal",
                        format!("Input should be greater than or equal to {min}"),
                        &value,
                    );
                    return None;
                }
                if let Some(max) = le.filter(|max| n > *max) {
                    self.push(
                        name,
                        "less_than_equal",
                        format!("Input should be less than or equal to {max}"),
                        &value,
                    );
                    return None;
                }
                Some(n)
            }
        }
    }

    /// `int | None = None`: absence and `null` are `None`.
    fn opt_int(&mut self, name: &'static str, ge: i128, le: i128) -> Option<Option<i128>> {
        match self.obj.get(name) {
            None | Some(Value::Null) => Some(None),
            Some(_) => self.int(name, true, 0, Some(ge), Some(le)).map(Some),
        }
    }

    /// A value from a set of texts. `literal` changes the error type (`Literal` and `Enum` have
    /// different types in Pydantic) and `shown` the text of each value in the message.
    fn choice<T: Copy>(
        &mut self,
        name: &'static str,
        options: &[(&str, T)],
        ty: &'static str,
        shown: &[String],
    ) -> Option<T> {
        let Some(value) = self.obj.get(name) else {
            self.missing(name);
            return None;
        };
        if let Some((_, found)) = value
            .as_str()
            .and_then(|s| options.iter().find(|(text, _)| *text == s))
        {
            return Some(*found);
        }
        let value = value.clone();
        self.push(
            name,
            ty,
            format!("Input should be {}", one_of(shown)),
            &value,
        );
        None
    }

    fn quoted(options: &[&str]) -> Vec<String> {
        options.iter().map(|o| format!("'{o}'")).collect()
    }

    fn team(&mut self, name: &'static str) -> Option<Team> {
        self.choice(
            name,
            &[("RED", Team::Red), ("BLUE", Team::Blue)],
            "enum",
            &Self::quoted(&["RED", "BLUE"]),
        )
    }

    fn hex(&mut self, name: &'static str) -> Option<HexArg> {
        let Some(value) = self.obj.get(name) else {
            self.missing(name);
            return None;
        };
        let Value::Object(inner) = value else {
            let value = value.clone();
            self.push(
                name,
                "model_type",
                "Input should be a valid dictionary or instance of HexArg".into(),
                &value,
            );
            return None;
        };
        let mut nested = Reader {
            model: "HexArg",
            obj: inner,
            whole: value,
            prefix: {
                let mut p = self.prefix.clone();
                p.push(name);
                p
            },
            errors: Vec::new(),
        };
        let q = nested.int("q", true, 0, None, None);
        let r = nested.int("r", true, 0, None, None);
        let s = nested.int("s", true, 0, None, None);
        self.errors.append(&mut nested.errors);
        Some(HexArg {
            q: q?,
            r: r?,
            s: s?,
        })
    }

    fn finish(self) -> Result<(), String> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(pydantic_text(self.model, &self.errors))
        }
    }
}

/// `HexArg`: three integers that are not yet a tile (the sum is checked on apply).
#[derive(Copy, Clone, Debug)]
struct HexArg {
    q: i128,
    r: i128,
    s: i128,
}

/// The zone of `move_card`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Zone {
    Hand,
    Discard,
    Played,
    Deck,
}

/// An operation's arguments, already read.
#[derive(Debug)]
enum Args {
    MoveEntity {
        entity_id: String,
        hex: HexArg,
    },
    RemoveEntity {
        entity_id: String,
    },
    PlaceEntity {
        entity_id: String,
        hex: HexArg,
    },
    SetGold {
        hero_id: String,
        value: i128,
    },
    SetLevel {
        hero_id: String,
        value: i128,
    },
    SetWaveCounter {
        lane_id: String,
        value: i128,
    },
    SetTieBreakerTeam {
        team: Team,
    },
    SetLifeCounters {
        team: Team,
        value: i128,
    },
    MoveCard {
        hero_id: String,
        card_id: String,
        zone: Zone,
        slot: Option<i128>,
    },
    SwapItemCard {
        hero_id: String,
        color: Color,
        tier: Tier,
    },
    SetItem {
        hero_id: String,
        stat: Stat,
        value: i128,
    },
    AddMarker {
        marker_type: MarkerType,
        target_id: String,
        value: i128,
        source_id: String,
    },
    RemoveMarker {
        marker_type: MarkerType,
    },
    AddEffect {
        effect: Map<String, Value>,
    },
    RemoveEffect {
        effect_id: String,
    },
    SkipInput,
    AbortAction,
    EndTurn,
    ForceActor {
        hero_id: String,
    },
}

const STATS: [(&str, Stat); 6] = [
    ("ATTACK", Stat::Attack),
    ("DEFENSE", Stat::Defense),
    ("MOVEMENT", Stat::Movement),
    ("INITIATIVE", Stat::Initiative),
    ("RANGE", Stat::Range),
    ("RADIUS", Stat::Radius),
];

const MARKERS: [(&str, MarkerType); 3] = [
    ("venom", MarkerType::Venom),
    ("poison", MarkerType::Poison),
    ("bounty", MarkerType::Bounty),
];

/// `Model.model_validate(args)`: the operation's arguments, or the text of the `ValidationError`.
fn parse(op: &OpInfo, args: &Value) -> Result<Args, String> {
    // The Pydantic class name (comes out on the first line of the error).
    let model = match op.name {
        "move_entity" => "MoveEntityArgs",
        "remove_entity" => "RemoveEntityArgs",
        "place_entity" => "PlaceEntityArgs",
        "set_gold" => "SetGoldArgs",
        "set_level" => "SetLevelArgs",
        "set_wave_counter" => "SetWaveCounterArgs",
        "set_tie_breaker_team" => "SetTieBreakerArgs",
        "set_life_counters" => "SetLifeCountersArgs",
        "move_card" => "MoveCardArgs",
        "swap_item_card" => "SwapItemCardArgs",
        "set_item" => "SetItemArgs",
        "add_marker" => "AddMarkerArgs",
        "remove_marker" => "RemoveMarkerArgs",
        "add_effect" => "AddEffectArgs",
        "remove_effect" => "RemoveEffectArgs",
        "force_actor" => "ForceActorArgs",
        _ => "NoArgs",
    };
    let mut r = Reader::new(model, args)?;
    // Each field is read even if one before it failed: Pydantic gathers all the errors.
    let parsed = match op.name {
        "move_entity" => {
            let (entity_id, hex) = (r.string("entity_id"), r.hex("hex"));
            Some(Args::MoveEntity {
                entity_id: entity_id.unwrap_or_default(),
                hex: hex.unwrap_or(HexArg { q: 0, r: 0, s: 0 }),
            })
        }
        "remove_entity" => Some(Args::RemoveEntity {
            entity_id: r.string("entity_id").unwrap_or_default(),
        }),
        "place_entity" => {
            let (entity_id, hex) = (r.string("entity_id"), r.hex("hex"));
            Some(Args::PlaceEntity {
                entity_id: entity_id.unwrap_or_default(),
                hex: hex.unwrap_or(HexArg { q: 0, r: 0, s: 0 }),
            })
        }
        "set_gold" => {
            let (hero_id, value) = (r.string("hero_id"), r.int("value", true, 0, Some(0), None));
            Some(Args::SetGold {
                hero_id: hero_id.unwrap_or_default(),
                value: value.unwrap_or_default(),
            })
        }
        "set_level" => {
            let (hero_id, value) = (
                r.string("hero_id"),
                r.int("value", true, 0, Some(1), Some(8)),
            );
            Some(Args::SetLevel {
                hero_id: hero_id.unwrap_or_default(),
                value: value.unwrap_or_default(),
            })
        }
        "set_wave_counter" => {
            let (lane_id, value) = (r.string("lane_id"), r.int("value", true, 0, Some(0), None));
            Some(Args::SetWaveCounter {
                lane_id: lane_id.unwrap_or_default(),
                value: value.unwrap_or_default(),
            })
        }
        "set_tie_breaker_team" => Some(Args::SetTieBreakerTeam {
            team: r.team("team").unwrap_or(Team::Red),
        }),
        "set_life_counters" => {
            let (team, value) = (r.team("team"), r.int("value", true, 0, Some(0), None));
            Some(Args::SetLifeCounters {
                team: team.unwrap_or(Team::Red),
                value: value.unwrap_or_default(),
            })
        }
        "move_card" => {
            let hero_id = r.string("hero_id");
            let card_id = r.string("card_id");
            let zone = r.choice(
                "zone",
                &[
                    ("hand", Zone::Hand),
                    ("discard", Zone::Discard),
                    ("played", Zone::Played),
                    ("deck", Zone::Deck),
                ],
                "literal_error",
                &Reader::quoted(&["hand", "discard", "played", "deck"]),
            );
            let slot = r.opt_int("slot", 1, 4);
            Some(Args::MoveCard {
                hero_id: hero_id.unwrap_or_default(),
                card_id: card_id.unwrap_or_default(),
                zone: zone.unwrap_or(Zone::Hand),
                slot: slot.flatten(),
            })
        }
        "swap_item_card" => {
            let hero_id = r.string("hero_id");
            let color = r.choice(
                "color",
                &[
                    ("RED", Color::Red),
                    ("BLUE", Color::Blue),
                    ("GREEN", Color::Green),
                ],
                "literal_error",
                &[
                    "<CardColor.RED: 'RED'>".to_string(),
                    "<CardColor.BLUE: 'BLUE'>".to_string(),
                    "<CardColor.GREEN: 'GREEN'>".to_string(),
                ],
            );
            let tier = r.choice(
                "tier",
                &[("II", Tier::Ii), ("III", Tier::Iii)],
                "literal_error",
                &[
                    "<CardTier.II: 'II'>".to_string(),
                    "<CardTier.III: 'III'>".to_string(),
                ],
            );
            Some(Args::SwapItemCard {
                hero_id: hero_id.unwrap_or_default(),
                color: color.unwrap_or(Color::Red),
                tier: tier.unwrap_or(Tier::Ii),
            })
        }
        "set_item" => {
            let hero_id = r.string("hero_id");
            let stat = r.choice(
                "stat",
                &STATS,
                "enum",
                &Reader::quoted(&STATS.map(|(n, _)| n)),
            );
            let value = r.int("value", true, 0, Some(0), None);
            Some(Args::SetItem {
                hero_id: hero_id.unwrap_or_default(),
                stat: stat.unwrap_or(Stat::Attack),
                value: value.unwrap_or_default(),
            })
        }
        "add_marker" => {
            let marker_type = r.choice(
                "marker_type",
                &MARKERS,
                "enum",
                &Reader::quoted(&MARKERS.map(|(n, _)| n)),
            );
            let target_id = r.string("target_id");
            let value = r.int("value", false, 0, None, None);
            let source_id = r.string("source_id");
            Some(Args::AddMarker {
                marker_type: marker_type.unwrap_or(MarkerType::Venom),
                target_id: target_id.unwrap_or_default(),
                value: value.unwrap_or_default(),
                source_id: source_id.unwrap_or_default(),
            })
        }
        "remove_marker" => Some(Args::RemoveMarker {
            marker_type: r
                .choice(
                    "marker_type",
                    &MARKERS,
                    "enum",
                    &Reader::quoted(&MARKERS.map(|(n, _)| n)),
                )
                .unwrap_or(MarkerType::Venom),
        }),
        "add_effect" => {
            let effect = match r.obj.get("effect") {
                None => {
                    r.missing("effect");
                    None
                }
                Some(Value::Object(m)) => Some(m.clone()),
                Some(other) => {
                    let other = other.clone();
                    r.push(
                        "effect",
                        "dict_type",
                        "Input should be a valid dictionary".into(),
                        &other,
                    );
                    None
                }
            };
            Some(Args::AddEffect {
                effect: effect.unwrap_or_default(),
            })
        }
        "remove_effect" => Some(Args::RemoveEffect {
            effect_id: r.string("effect_id").unwrap_or_default(),
        }),
        "skip_input" => Some(Args::SkipInput),
        "abort_action" => Some(Args::AbortAction),
        "end_turn" => Some(Args::EndTurn),
        "force_actor" => Some(Args::ForceActor {
            hero_id: r.string("hero_id").unwrap_or_default(),
        }),
        _ => None,
    };
    r.finish()?;
    parsed.ok_or_else(|| format!("unknown override op {}", op.name))
}

/// The `args_model.model_validate(args)` of proposal creation: only checks, without applying.
pub fn validate_args(op: &OpInfo, args: &Value) -> Result<(), String> {
    parse(op, args).map(drop)
}

// ---- Lookups -------------------------------------------------------------------------------------

fn hero_index(game: &Game, id: &str) -> Option<u8> {
    game.heroes.iter().position(|h| h.id == id).map(|h| h as u8)
}

/// `_require_hero`.
fn require_hero(game: &Game, id: &str) -> Result<u8, OverrideError> {
    match hero_index(game, id) {
        Some(h) => Ok(h),
        None => fail("unknown_hero", format!("Unknown hero {}", py_repr(id))),
    }
}

/// The entity by Python id. The Turret only counts (`get_entity`) after the first placement;
/// with `registered` false it always counts (its absent position is what answers).
fn find_entity(game: &Game, st: &State, id: &str, registered: bool) -> Option<EntityId> {
    st.entities
        .iter()
        .position(|e| game.entity_py_id(e) == id)
        .filter(|&e| {
            let ent = &st.entities[e];
            !(registered && ent.kind == EntityKind::Turret && ent.owner.is_none())
        })
        .map(|e| e as EntityId)
}

/// `_resolve_board_entity_id`: the multi-piece hero's id counts as its single piece on the
/// board; with none or more than one the operation is refused (`ambiguous_entity`). The other
/// ids pass as they are.
fn resolve_board_entity(
    game: &Game,
    st: &State,
    found: Option<EntityId>,
    id: &str,
) -> Result<Option<EntityId>, OverrideError> {
    let Some(e) = found else {
        return Ok(None);
    };
    let EntityKind::Hero(h) = st.entities[e as usize].kind else {
        return Ok(found);
    };
    if game.heroes[h as usize].pieces.is_empty() {
        return Ok(found);
    }
    let pieces = st.piece_ids(game, h);
    if let [only] = pieces[..] {
        return Ok(Some(only));
    }
    let listed = if pieces.is_empty() {
        "no pieces on board".to_string()
    } else {
        let ids: Vec<String> = pieces
            .iter()
            .map(|&p| py_repr(&py_id(game, st, p)))
            .collect();
        format!("[{}]", ids.join(", "))
    };
    fail(
        "ambiguous_entity",
        format!("{id} is a multi-piece hero; specify one of its piece ids ({listed})"),
    )
}

fn py_id(game: &Game, st: &State, e: EntityId) -> String {
    game.entity_py_id(&st.entities[e as usize])
}

/// Python's `str(Hex)`: a tuple `(q, r, s)`.
fn hex_text(hex: HexArg) -> String {
    format!("({}, {}, {})", hex.q, hex.r, hex.s)
}

/// `HexArg.to_hex()`: Python's `Hex(q, r, s)`, which refuses what does not sum to zero.
fn to_hex(hex: HexArg) -> Result<HexArg, OverrideError> {
    if hex.q + hex.r + hex.s == 0 {
        return Ok(hex);
    }
    let error = PyErr {
        loc: vec!["s"],
        ty: "value_error",
        msg: format!(
            "Value error, Hex coordinates ({}, {}, {}) must sum to 0",
            hex.q, hex.r, hex.s
        ),
        input: Value::from(i64::try_from(hex.s).unwrap_or(i64::MAX)),
    };
    fail("invalid_result", pydantic_text("Hex", &[error]))
}

/// `state.place_entity`: the tile must be on the map and free (or be the entity's own).
fn place_entity(
    game: &Game,
    st: &mut State,
    e: EntityId,
    id: &str,
    hex: HexArg,
) -> Result<(), OverrideError> {
    let hex = to_hex(hex)?;
    let on_map = match (i8::try_from(hex.q), i8::try_from(hex.r)) {
        (Ok(q), Ok(r)) => game.board.tile_at(Hex::new(q, r)),
        _ => None,
    };
    let Some(tile) = on_map else {
        return fail(
            "invalid_result",
            format!(
                "Cannot place entity {id} at {}: Hex is not on the board",
                hex_text(hex)
            ),
        );
    };
    if let Some(other) = st.occupant[tile as usize].filter(|o| *o != e) {
        return fail(
            "invalid_result",
            format!(
                "Cannot place entity {id} at {}: Tile is occupied by {}",
                hex_text(hex),
                py_id(game, st, other)
            ),
        );
    }
    st.place(e, tile);
    Ok(())
}

// ---- The operations ----------------------------------------------------------------------------

/// It fits in the Rust field or the operation is refused (Python stores unbounded integers).
fn narrow<T: TryFrom<i128>>(value: i128, what: &str, max: &str) -> Result<T, OverrideError> {
    T::try_from(value).or_else(|_| {
        fail(
            "invalid_result",
            format!("{what} must be at most {max} on this server"),
        )
    })
}

/// The hero's card that has this id (`c.id == card_id`) in a list of cards.
fn card_named(game: &Game, c: CardId, id: &str) -> bool {
    game.cards[c as usize].id == id
}

fn apply_op(game: &Game, st: &mut State, args: &Args) -> Result<(), OverrideError> {
    match args {
        Args::MoveEntity { entity_id, hex } => {
            let found =
                resolve_board_entity(game, st, find_entity(game, st, entity_id, false), entity_id)?
                    .filter(|&e| st.pos[e as usize].is_some());
            let Some(e) = found else {
                return fail(
                    "not_on_board",
                    format!("{entity_id} is not on the board (use place_entity)"),
                );
            };
            place_entity(game, st, e, &py_id(game, st, e), *hex)
        }
        Args::RemoveEntity { entity_id } => {
            let found =
                resolve_board_entity(game, st, find_entity(game, st, entity_id, false), entity_id)?
                    .filter(|&e| st.pos[e as usize].is_some());
            let Some(e) = found else {
                return fail("not_on_board", format!("{entity_id} is not on the board"));
            };
            st.remove(e);
            Ok(())
        }
        Args::PlaceEntity { entity_id, hex } => {
            let Some(e) = find_entity(game, st, entity_id, true) else {
                return fail(
                    "unknown_entity",
                    format!("Unknown entity {}", py_repr(entity_id)),
                );
            };
            let e = resolve_board_entity(game, st, Some(e), entity_id)?.unwrap_or(e);
            place_entity(game, st, e, &py_id(game, st, e), *hex)
        }
        Args::SetGold { hero_id, value } => {
            let h = require_hero(game, hero_id)?;
            st.heroes[h as usize].gold = narrow(*value, "gold", "65535")?;
            Ok(())
        }
        Args::SetLevel { hero_id, value } => {
            let h = require_hero(game, hero_id)?;
            st.heroes[h as usize].level = narrow(*value, "level", "8")?;
            Ok(())
        }
        Args::SetWaveCounter { lane_id, value } => {
            let Some(lane) = game.board.lanes.iter().position(|l| l.id == *lane_id) else {
                let mut ids: Vec<&str> = game.board.lanes.iter().map(|l| l.id.as_str()).collect();
                ids.sort_unstable();
                let list: Vec<String> = ids.iter().map(|id| py_repr(id)).collect();
                return fail(
                    "unknown_lane",
                    format!(
                        "Unknown lane {} (lanes: [{}])",
                        py_repr(lane_id),
                        list.join(", ")
                    ),
                );
            };
            let value: u8 = narrow(*value, "wave counter", "255")?;
            std::sync::Arc::make_mut(&mut st.waves)[lane] = value;
            Ok(())
        }
        Args::SetTieBreakerTeam { team } => {
            st.tie_breaker = *team;
            Ok(())
        }
        Args::SetLifeCounters { team, value } => set_life_counters(game, st, *team, *value),
        Args::MoveCard {
            hero_id,
            card_id,
            zone,
            slot,
        } => move_card(game, st, hero_id, card_id, *zone, *slot),
        Args::SwapItemCard {
            hero_id,
            color,
            tier,
        } => swap_item_card(game, st, hero_id, *color, *tier),
        Args::SetItem {
            hero_id,
            stat,
            value,
        } => {
            let h = require_hero(game, hero_id)?;
            let items = &mut st.heroes[h as usize].items;
            if *value != 0 {
                let value: i8 = narrow(*value, "item count", "127")?;
                match items.iter_mut().find(|(s, _)| s == stat) {
                    Some((_, n)) => *n = value,
                    None => items.push((*stat, value)),
                }
            } else {
                items.retain(|(s, _)| s != stat);
            }
            Ok(())
        }
        Args::AddMarker {
            marker_type,
            target_id,
            value,
            source_id,
        } => {
            let target = find_entity(game, st, target_id, true);
            let Some(target) = target else {
                return fail(
                    "unknown_entity",
                    format!("Unknown marker target {}", py_repr(target_id)),
                );
            };
            let Some(source) = find_entity(game, st, source_id, true) else {
                return fail(
                    "unknown_entity",
                    format!("Unknown marker source {}", py_repr(source_id)),
                );
            };
            let value: i8 = narrow(*value, "marker value", "127")?;
            st.markers[*marker_type as usize] = Some(Marker {
                target,
                value,
                source: Some(source),
            });
            // `get_marker`: the first placement creates the entry, which the view lists afterwards.
            st.marker_order.insert(*marker_type);
            Ok(())
        }
        Args::RemoveMarker { marker_type } => {
            st.markers[*marker_type as usize] = None;
            Ok(())
        }
        Args::AddEffect { effect } => add_effect(game, st, effect),
        Args::RemoveEffect { effect_id } => {
            let known = st.active_effects.iter().any(|e| e.id_text() == *effect_id);
            if !known {
                return fail(
                    "unknown_effect",
                    format!("No active effect with id {}", py_repr(effect_id)),
                );
            }
            st.active_effects.retain(|e| e.id_text() != *effect_id);
            crate::engine::active::sync_topology(st);
            Ok(())
        }
        Args::SkipInput => {
            if st.request.is_none() || st.stack.is_empty() {
                return fail("nothing_pending", "No pending input request to skip");
            }
            // `submit_input(state, {"selection": "SKIP"})`: records the answer in the top step, without
            // checking anything. A request that does not read "SKIP" (choosing the actor, the upgrade) ignores it in
            // Python and asks again: here the answer is left unrecorded and the redone request is the same.
            let _ = crate::engine::submit_input(
                st,
                crate::engine::Sel::Choice(crate::engine::Choice::Skip),
            );
            Ok(())
        }
        Args::AbortAction => {
            if st.request.is_some() && !st.stack.is_empty() {
                st.stack.pop();
            }
            st.request = None;
            crate::engine::clear_after_abort(st);
            Ok(())
        }
        Args::EndTurn => {
            if st.phase != Phase::Resolution {
                return fail(
                    "wrong_phase",
                    format!(
                        "end_turn only applies during RESOLUTION (phase is {})",
                        st.phase.name()
                    ),
                );
            }
            let actor = st.current_actor;
            let hero = match actor {
                None => None,
                Some(a) => match st.hero_of(a) {
                    Some(h) => Some(h),
                    None => {
                        return fail(
                            "invalid_result",
                            "The current actor is not a hero; end_turn is not supported for it on this server",
                        );
                    }
                },
            };
            st.stack.clear();
            st.request = None;
            match hero {
                Some(hero) => st.stack.push(Step::FinalizeHeroTurn { hero }.into()),
                None => {
                    st.ctx.clear();
                    st.stack.push(Step::FindNextActor.into());
                }
            }
            Ok(())
        }
        Args::ForceActor { hero_id } => {
            let h = require_hero(game, hero_id)?;
            st.current_actor = Some(st.hero_entity(h));
            st.resolution_owner = Some(h);
            Ok(())
        }
    }
}

/// `_apply_set_life_counters`.
fn set_life_counters(
    game: &Game,
    st: &mut State,
    team: Team,
    value: i128,
) -> Result<(), OverrideError> {
    let value: u8 = narrow(value, "life counters", "255")?;
    let was_finished = st.phase == Phase::GameOver;
    let old = st.lives[team.index()];
    st.lives[team.index()] = value;
    if value == 0 && !was_finished {
        // Zeroing a team must end the game with a winner (the other team).
        st.stack.push(
            Step::TriggerGameOver {
                winner: Winner::Team(team.other()),
                condition: Victory::OverrideLifeCounters,
            }
            .into(),
        );
        if st.phase == Phase::Planning {
            // `advance` does not apply in planning: the end of the game is resolved here.
            try_process_stack(game, st).map_err(engine_failure)?;
        }
        return Ok(());
    }
    if was_finished && old == 0 && value > 0 {
        // The only fix that resurrects a finished game: the phase leaves GAME_OVER and the turn
        // resumes through the normal path (the stack was emptied by the end).
        let resume = match st.current_actor {
            None => Step::FindNextActor,
            Some(a) => match st.hero_of(a) {
                Some(hero) => Step::FinalizeHeroTurn { hero },
                None => {
                    return fail(
                        "invalid_result",
                        "The current actor is not a hero; the game cannot be resumed on this server",
                    );
                }
            },
        };
        st.winner = None;
        st.individual_winner = None;
        st.phase = Phase::Resolution;
        st.stack.push(resume.into());
    }
    Ok(())
}

/// `_apply_move_card`.
fn move_card(
    game: &Game,
    st: &mut State,
    hero_id: &str,
    card_id: &str,
    zone: Zone,
    slot: Option<i128>,
) -> Result<(), OverrideError> {
    let h = require_hero(game, hero_id)?;
    if slot.is_some() && zone != Zone::Played {
        return fail("bad_args", "slot only applies to zone 'played'");
    }
    let mut slot = slot.map(|s| s as usize);
    if zone == Zone::Played {
        let hero = &st.heroes[h as usize];
        // A slot after the last resolved turn belongs to a turn that has not come yet: the engine
        // overwrites it on resolving and the card is lost.
        let held = |n: usize| hero.played.get(n - 1).copied().flatten();
        let open: Vec<usize> = (1..=usize::from(hero.resolved_turn_count))
            .filter(|&n| held(n).is_none_or(|c| card_named(game, c, card_id)))
            .collect();
        match slot {
            None => match open.first() {
                Some(&first) => slot = Some(first),
                None => {
                    return fail(
                        "slot_unavailable",
                        format!("{hero_id} has no empty slot for a finished turn"),
                    );
                }
            },
            Some(n) if n > usize::from(hero.resolved_turn_count) => {
                return fail(
                    "slot_unavailable",
                    format!("Turn {n} has not been played yet by {hero_id}"),
                );
            }
            Some(n) if !open.contains(&n) => {
                let holder = held(n).map(|c| game.cards[c as usize].id.as_str());
                return fail(
                    "slot_occupied",
                    format!(
                        "Played slot {n} of {hero_id} already holds {}",
                        py_repr(holder.unwrap_or_default())
                    ),
                );
            }
            Some(_) => {}
        }
    }
    let card = detach_card(game, st, h, card_id).or_else(|| take_from_deck(game, st, h, card_id));
    let Some(card) = card else {
        return fail(
            "unknown_card",
            format!(
                "Card {} not found in a movable zone of {hero_id} (hand / discard / played / current / extra / deck)",
                py_repr(card_id)
            ),
        );
    };
    let inst = &mut st.cards[card as usize];
    inst.set_state(match zone {
        Zone::Hand => CardState::Hand,
        Zone::Discard => CardState::Discard,
        Zone::Played => CardState::Resolved,
        Zone::Deck => CardState::Deck,
    });
    inst.facedown = false;
    inst.played_this_round = zone == Zone::Played;
    let hero = &mut st.heroes[h as usize];
    match zone {
        Zone::Hand => hero.hand.push(card),
        Zone::Discard => hero.discard.push(card),
        // `hero.deck` is the master list: a card that no live zone holds is in the deck.
        Zone::Deck => {}
        Zone::Played => {
            let slot = slot.unwrap_or(1);
            while hero.played.len() < slot {
                hero.played.push(None);
            }
            hero.played[slot - 1] = Some(card);
        }
    }
    Ok(())
}

/// `_detach_card`: removes the card from every live zone that holds it, in Python's order.
fn detach_card(game: &Game, st: &mut State, h: u8, id: &str) -> Option<CardId> {
    let hero = &mut st.heroes[h as usize];
    if let Some(i) = hero.hand.iter().position(|&c| card_named(game, c, id)) {
        return Some(hero.hand.remove(i));
    }
    if let Some(i) = hero.discard.iter().position(|&c| card_named(game, c, id)) {
        return Some(hero.discard.remove(i));
    }
    if let Some(slot) = hero
        .played
        .iter_mut()
        .find(|c| c.is_some_and(|c| card_named(game, c, id)))
    {
        return slot.take();
    }
    if hero.current.is_some_and(|c| card_named(game, c, id)) {
        return hero.current.take();
    }
    if hero.extra.is_some_and(|c| card_named(game, c, id)) {
        return hero.extra.take();
    }
    None
}

/// `_take_from_deck`: a card from the deck that no live zone holds (an unbought upgrade,
/// a retired card). Item and passive stay out: `hero.items` and the ultimate read them instead.
fn take_from_deck(game: &Game, st: &State, h: u8, id: &str) -> Option<CardId> {
    game.heroes[h as usize].deck.clone().find(|&c| {
        card_named(game, c, id)
            && !matches!(
                st.cards[c as usize].state,
                CardState::Item | CardState::Passive
            )
    })
}

/// `_apply_swap_item_card`.
fn swap_item_card(
    game: &Game,
    st: &mut State,
    hero_id: &str,
    color: Color,
    tier: Tier,
) -> Result<(), OverrideError> {
    let h = require_hero(game, hero_id)?;
    let siblings: Vec<CardId> = game.heroes[h as usize]
        .deck
        .clone()
        .filter(|&c| {
            let def = &game.cards[c as usize];
            def.color == Some(color) && def.tier == tier
        })
        .collect();
    let item = siblings
        .iter()
        .copied()
        .find(|&c| st.cards[c as usize].state == CardState::Item);
    let other = siblings
        .iter()
        .copied()
        .find(|&c| st.cards[c as usize].state != CardState::Item);
    let (Some(item), Some(other)) = (item, other) else {
        let tier = match tier {
            Tier::Ii => "II",
            _ => "III",
        };
        return fail(
            "no_item",
            format!("{hero_id} has no {} tier {tier} item to swap", color.name()),
        );
    };
    crate::engine::steps::cards::swap_item_cards(h, item, other, game, st);
    if st.cards[item as usize].state == CardState::Item {
        return fail(
            "swap_failed",
            format!(
                "{} is not in a zone its item sibling can take",
                py_repr(&game.cards[other as usize].id)
            ),
        );
    }
    Ok(())
}

// ---- add_effect ---------------------------------------------------------------------------------

/// The `ActiveEffect` object the client sent, in Rust's reduced model.
fn add_effect(game: &Game, st: &mut State, raw: &Map<String, Value>) -> Result<(), OverrideError> {
    let effect = effect_from_payload(game, st, raw)?;
    let text = effect.id_text();
    if st.active_effects.iter().any(|e| e.id_text() == text) {
        return fail(
            "duplicate_effect",
            format!("Effect id {} already active", py_repr(&text)),
        );
    }
    st.active_effects.push(effect);
    crate::engine::active::sync_topology(st);
    Ok(())
}

fn invalid_effect(why: impl fmt::Display) -> OverrideError {
    OverrideError {
        code: "invalid_args",
        message: format!("Invalid effect payload: {why}"),
    }
}

/// An optional text field (`None` if missing or `null`).
fn payload_str<'a>(
    raw: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, OverrideError> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(invalid_effect(format!("{key} must be a string"))),
    }
}

fn payload_int(raw: &Map<String, Value>, key: &str, default: i128) -> Result<i128, OverrideError> {
    match raw.get(key) {
        None => Ok(default),
        Some(v) => lax_int(v).map_err(|(_, msg)| invalid_effect(format!("{key}: {msg}"))),
    }
}

fn payload_opt_int(raw: &Map<String, Value>, key: &str) -> Result<Option<i128>, OverrideError> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => lax_int(v)
            .map(Some)
            .map_err(|(_, msg)| invalid_effect(format!("{key}: {msg}"))),
    }
}

fn payload_bool(raw: &Map<String, Value>, key: &str, default: bool) -> Result<bool, OverrideError> {
    match raw.get(key) {
        None => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(invalid_effect(format!("{key} must be a boolean"))),
    }
}

/// A `serde` enum value (`"RED"`, `"snake_case"`...), or an error with the field.
fn payload_enum<T: serde::de::DeserializeOwned>(
    value: &Value,
    key: &str,
) -> Result<T, OverrideError> {
    serde_json::from_value(value.clone()).map_err(|_| invalid_effect(format!("{key} is not valid")))
}

fn payload_list<T: serde::de::DeserializeOwned>(
    raw: &Map<String, Value>,
    key: &str,
) -> Result<Vec<T>, OverrideError> {
    match raw.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(|v| payload_enum(v, key)).collect(),
        Some(_) => Err(invalid_effect(format!("{key} must be a list"))),
    }
}

/// A `{q, r, s}` tile (Python's `Hex`: the sum must be zero) or `None` if missing or null.
fn payload_hex(raw: &Map<String, Value>, key: &str) -> Result<Option<Hex>, OverrideError> {
    let object = match raw.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(o)) => o,
        Some(_) => return Err(invalid_effect(format!("{key} must be an object"))),
    };
    let coord = |name: &str| -> Result<i128, OverrideError> {
        let v = object
            .get(name)
            .ok_or_else(|| invalid_effect(format!("{key}.{name} is required")))?;
        lax_int(v).map_err(|(_, msg)| invalid_effect(format!("{key}.{name}: {msg}")))
    };
    let (q, r, s) = (coord("q")?, coord("r")?, coord("s")?);
    if q + r + s != 0 {
        return Err(invalid_effect(format!(
            "{key} ({q}, {r}, {s}) must sum to 0"
        )));
    }
    let small = |n: i128| {
        i8::try_from(n).map_err(|_| invalid_effect(format!("{key} is out of range on this server")))
    };
    Ok(Some(Hex::new(small(q)?, small(r)?)))
}

/// The internal id of an effect and its free name, from the text the override gave as `id`. The text
/// `eff_e_<n>` (the engine's own form, `n` as `str(int)` writes it, below `NAMED_EFFECT_BASE`) is the
/// number itself; any other text (`fix_ignatia_init_restore`, `eff_e_007`, `""`) is a name that lives
/// in `EffectExtra` and stands for the first free number from `NAMED_EFFECT_BASE` up.
fn effect_id_from(st: &State, text: &str) -> Result<(u16, Option<Box<str>>), OverrideError> {
    let plain = text
        .strip_prefix("eff_e_")
        .filter(|d| d.bytes().all(|b| b.is_ascii_digit()) && (*d == "0" || !d.starts_with('0')))
        .and_then(|d| d.parse::<u16>().ok())
        .filter(|n| *n < NAMED_EFFECT_BASE);
    if let Some(n) = plain {
        return Ok((n, None));
    }
    let free =
        (NAMED_EFFECT_BASE..=u16::MAX).find(|n| !st.active_effects.iter().any(|e| e.id == *n));
    match free {
        Some(n) => Ok((n, Some(text.into()))),
        None => Err(invalid_effect(
            "there are too many effects with a free id on this server",
        )),
    }
}

fn effect_from_payload(
    game: &Game,
    st: &State,
    raw: &Map<String, Value>,
) -> Result<ActiveEffect, OverrideError> {
    let required = |key: &str| {
        raw.get(key)
            .ok_or_else(|| invalid_effect(format!("{key} is required")))
    };
    let id = payload_str(raw, "id")?.ok_or_else(|| invalid_effect("id is required"))?;
    let (number, name) = effect_id_from(st, id)?;
    // A unit of the game or, as Python's `get_entity` finds none for a text that is not one, `FOREIGN`.
    let unit_or_foreign = |text: &str| find_entity(game, st, text, true).unwrap_or(FOREIGN);
    let entity = |key: &str, text: &str| {
        find_entity(game, st, text, true).ok_or_else(|| {
            invalid_effect(format!(
                "{key} {} is not a unit of this game",
                py_repr(text)
            ))
        })
    };
    let source =
        payload_str(raw, "source_id")?.ok_or_else(|| invalid_effect("source_id is required"))?;
    let source = unit_or_foreign(source);
    let source_card = match payload_str(raw, "source_card_id")? {
        None => None,
        Some(text) => Some(game.card_by_id(text).ok_or_else(|| {
            invalid_effect(format!("source_card_id {} is not a card", py_repr(text)))
        })?),
    };
    let subject = payload_str(raw, "subject_id")?.map(unit_or_foreign);
    let controlled_card = match payload_str(raw, "controlled_card_id")? {
        None => None,
        Some(text) => Some(game.card_by_id(text).ok_or_else(|| {
            invalid_effect(format!(
                "controlled_card_id {} is not a card",
                py_repr(text)
            ))
        })?),
    };
    let granted_passive = payload_str(raw, "granted_passive_effect_id")?;
    // An effect nobody registered grants nothing, in Python as here; one of a hero not ported has no
    // steps to offer yet.
    if let Some(id) = granted_passive
        && crate::effects::granted_info(id).is_some_and(|info| !info.is_ready())
    {
        return Err(invalid_effect(format!(
            "granted_passive_effect_id {} is an effect this server has not ported",
            py_repr(id)
        )));
    }
    let passive_uses = payload_int(raw, "passive_uses_this_turn", 0)?;
    let finishing_steps = match raw.get("finishing_steps") {
        None => Vec::new(),
        Some(Value::Array(items)) => crate::engine::steps::json::read_steps(game, st, items)
            .map_err(|why| invalid_effect(format!("finishing_steps: {why}")))?,
        Some(_) => return Err(invalid_effect("finishing_steps must be a list")),
    };
    // `marker_type` only anchors the effect to a marker in Python's model: no rule reads it.
    match payload_str(raw, "marker_type")? {
        None | Some("venom" | "poison" | "bounty") => {}
        Some(_) => return Err(invalid_effect("marker_type is not valid")),
    }
    let token = match payload_str(raw, "token_id")? {
        None => None,
        Some(text) => Some(entity("token_id", text)?),
    };
    let barrier_origin_text = payload_str(raw, "barrier_origin_id")?;
    let barrier_origin = barrier_origin_text.map(unit_or_foreign);
    let effect_type: EffectType = payload_enum(required("effect_type")?, "effect_type")?;
    let scope = match required("scope")? {
        Value::Object(s) => s,
        _ => return Err(invalid_effect("scope must be an object")),
    };
    // `direction` (0 to 5, only the LINE shape cites it) no rule reads it: it is only checked to be an integer.
    payload_opt_int(scope, "direction")?;
    let origin_hex = payload_hex(scope, "origin_hex")?;
    let shape: Shape = payload_enum(
        scope
            .get("shape")
            .ok_or_else(|| invalid_effect("scope.shape is required"))?,
        "scope.shape",
    )?;
    let affects: AffectsFilter = match scope.get("affects") {
        None => AffectsFilter::AllUnits,
        Some(v) => payload_enum(v, "scope.affects")?,
    };
    let origin_text = payload_str(scope, "origin_id")?;
    let origin = origin_text.map(unit_or_foreign);
    let duration: DurationType = payload_enum(required("duration")?, "duration")?;
    let small = |key: &str, value: i128, max: i128| {
        if (0..=max).contains(&value) {
            Ok(value)
        } else {
            Err(invalid_effect(format!(
                "{key} is out of range on this server"
            )))
        }
    };
    let counter = |key: &str, max: i128| -> Result<i128, OverrideError> {
        let value =
            lax_int(required(key)?).map_err(|(_, msg)| invalid_effect(format!("{key}: {msg}")))?;
        small(key, value, max)
    };
    // Python's int, any size: a turn is 1 to 4, so past `TURN_CLAMP` every value acts the same.
    let created_at_turn = lax_int(required("created_at_turn")?)
        .map_err(|(_, msg)| invalid_effect(format!("created_at_turn: {msg}")))?
        .clamp(-i128::from(TURN_CLAMP), i128::from(TURN_CLAMP)) as i16;
    let created_at_round = counter("created_at_round", 65535)?;
    let mut e = ActiveEffect::new(
        effect_type,
        EffectScope {
            shape,
            range: i32::try_from(payload_int(scope, "range", 0)?)
                .map_err(|_| invalid_effect("scope.range is out of range on this server"))?,
            origin,
            affects,
        },
        duration,
    );
    e.id = number;
    e.finishing_steps = finishing_steps;
    if name.is_some()
        || granted_passive.is_some()
        || passive_uses != 0
        || origin == Some(FOREIGN)
        || barrier_origin == Some(FOREIGN)
    {
        let extra = e.extra_mut();
        extra.name = name;
        extra.granted_passive = granted_passive.map(Into::into);
        extra.passive_uses = passive_uses.clamp(-1_000_000, 1_000_000) as i32;
        if origin == Some(FOREIGN) {
            extra.origin_text = origin_text.map(Into::into);
        }
        if barrier_origin == Some(FOREIGN) {
            extra.barrier_origin_text = barrier_origin_text.map(Into::into);
        }
    }
    e.token = token;
    e.barrier_origin = barrier_origin;
    e.origin_hex = origin_hex;
    e.split_axis = match payload_str(raw, "split_axis")? {
        None => None,
        Some("q") => Some(Axis::Q),
        Some("r") => Some(Axis::R),
        Some("s") => Some(Axis::S),
        Some(_) => {
            return Err(invalid_effect(
                "split_axis must be q, r or s on this server",
            ));
        }
    };
    e.split_value = i8::try_from(payload_int(raw, "split_value", 0)?)
        .map_err(|_| invalid_effect("split_value is out of range on this server"))?;
    e.isolated_hex = payload_hex(raw, "isolated_hex")?;
    e.named_color = match raw.get("named_color") {
        None | Some(Value::Null) => None,
        Some(v) => Some(payload_enum::<Color>(v, "named_color")?),
    };
    e.source = source;
    e.source_card = source_card;
    e.subject = subject;
    e.controlled_card = controlled_card;
    e.restrictions = payload_list::<crate::data::Action>(raw, "restrictions")?
        .into_iter()
        .collect();
    e.displacement_blocks = payload_list::<DisplacementType>(raw, "displacement_blocks")?
        .into_iter()
        .collect();
    e.except_card_colors = payload_list::<Color>(raw, "except_card_colors")?
        .into_iter()
        .collect();
    let attackers: Vec<EntityId> = match raw.get("except_attacker_ids") {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| match v.as_str() {
                Some(text) => Ok(unit_or_foreign(text)),
                None => Err(invalid_effect("except_attacker_ids must be strings")),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(invalid_effect("except_attacker_ids must be a list")),
    };
    if !attackers.is_empty() {
        e.extra_mut().except_attackers = attackers;
    }
    e.basic_attacks_only = payload_bool(raw, "basic_attacks_only", false)?;
    e.non_basic_attacks_only = payload_bool(raw, "non_basic_attacks_only", false)?;
    e.stat_type = match raw.get("stat_type") {
        None | Some(Value::Null) => None,
        Some(v) => Some(payload_enum::<Stat>(v, "stat_type")?),
    };
    e.stat_value = i32::try_from(payload_int(raw, "stat_value", 0)?)
        .map_err(|_| invalid_effect("stat_value is out of range on this server"))?;
    e.apply_stat_value_only_if_result_at_least =
        match payload_opt_int(raw, "apply_stat_value_only_if_result_at_least")? {
            None => None,
            Some(n) => Some(i8::try_from(n).map_err(|_| {
                invalid_effect(
                    "apply_stat_value_only_if_result_at_least is out of range on this server",
                )
            })?),
        };
    e.max_value = match payload_opt_int(raw, "max_value")? {
        None => None,
        Some(n) => Some(
            i16::try_from(n)
                .map_err(|_| invalid_effect("max_value is out of range on this server"))?,
        ),
    };
    e.limit_actions_only = payload_bool(raw, "limit_actions_only", false)?;
    e.created_at_turn = created_at_turn;
    e.created_at_round = created_at_round as u16;
    e.is_active = payload_bool(raw, "is_active", false)?;
    e.blocks_enemy_actors = payload_bool(raw, "blocks_enemy_actors", true)?;
    e.blocks_friendly_actors = payload_bool(raw, "blocks_friendly_actors", false)?;
    e.blocks_self = payload_bool(raw, "blocks_self", false)?;
    e.origin_action_type = match raw.get("origin_action_type") {
        None | Some(Value::Null) => None,
        Some(v) => Some(payload_enum::<crate::data::Action>(
            v,
            "origin_action_type",
        )?),
    };
    e.origin_attack_is_basic = match raw.get("origin_attack_is_basic") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(invalid_effect("origin_attack_is_basic must be a boolean")),
    };
    e.allowed_discard_colors = payload_list::<Color>(raw, "allowed_discard_colors")?
        .into_iter()
        .collect();
    e.protected_minion_types = payload_list::<String>(raw, "protected_minion_types")?
        .iter()
        .map(|t| match t.as_str() {
            "MELEE" => Ok(MinionType::Melee),
            "RANGED" => Ok(MinionType::Ranged),
            "HEAVY" => Ok(MinionType::Heavy),
            _ => Err(invalid_effect("protected_minion_types is not valid")),
        })
        .collect::<Result<_, _>>()?;
    e.barrier_radius = i16::try_from(payload_int(raw, "barrier_radius", 0)?)
        .map_err(|_| invalid_effect("barrier_radius is out of range on this server"))?;
    e.sacrifice_origin_token = payload_bool(raw, "sacrifice_origin_token", false)?;
    e.discard_or_defeat = payload_bool(raw, "discard_or_defeat", false)?;
    e.grants_pass_through_obstacles = payload_bool(raw, "grants_pass_through_obstacles", false)?;
    Ok(e)
}

// ---- The single path ----------------------------------------------------------------------------

/// `apply_override_decision`: validates, applies and redoes the open request. The real path, live
/// and in the log redo. Returns the result of the redone stack (the new request, if there was one) or
/// `None` in planning, where `advance` does not apply and the clients rely on the view sent.
///
/// On error the state stays as it was (the session only changes after the last failure point).
pub fn apply_override_decision(
    session: &mut Session,
    game: &Game,
    st: &mut State,
    name: &str,
    args: &Value,
) -> Result<Option<SessionResult>, OverrideError> {
    let op = find_op(name).ok_or_else(|| unknown_op(name))?;
    let parsed = parse(op, args).map_err(|message| OverrideError {
        code: "invalid_args",
        message,
    })?;
    let baseline = st.clone();
    if let Err(e) = apply_op(game, st, &parsed) {
        *st = baseline;
        return Err(e);
    }
    // What the operation emitted along the way (the item swap, the game end in planning) does not
    // reach anyone: Python discards it.
    drop(st.take_events());
    session.forget_request();
    if st.phase == Phase::Planning {
        return Ok(None);
    }
    st.request = None;
    let boundary = try_process_stack_anchored(game, st).map_err(engine_failure)?;
    Ok(Some(session.finish_result(game, st, boundary)))
}
