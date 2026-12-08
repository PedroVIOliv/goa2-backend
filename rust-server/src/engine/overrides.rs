//! Os overrides de consenso (`goa2/engine/overrides.py`): as 19 operações que a mesa aprova por
//! votação para consertar uma partida (`patch`, valores e peças) ou destravá-la (`unstick`, fluxo).
//!
//! Aqui só mora o que muda o jogo, puro: nenhuma votação, relógio ou rede (isso é do servidor). O
//! caminho é um só, ao vivo e no refazer do log (`apply_override_decision`): lê os argumentos como o
//! Pydantic do Python (inteiro vindo de texto, de `true` ou de `5.0`; chaves a mais ignoradas; o
//! texto do erro igual), aplica, e **refaz o pedido em aberto** contra o tabuleiro novo (o
//! `request_id` antigo deixa de valer). Falha em qualquer ponto devolve o estado como estava.
//!
//! Diferenças de propósito (modelo compacto do Rust, ver `docs/pesquisa/servidor-rust.md`):
//! - ouro acima de 65535, onda ou vida acima de 255, item ou marcador fora de -128..127 são
//!   recusados (`invalid_result`): os campos são `u16`, `u8` e `i8`;
//! - `add_effect` só entende o modelo reduzido do `ActiveEffect` (id `eff_e_N`, sem passos de
//!   encerramento, topologia, ficha ligada...); o resto é recusado com `invalid_args`;
//! - um marcador não aceita `source_id` que não seja uma unidade da partida (o `"system"` do Python
//!   não existe aqui);
//! - `end_turn` e a retomada de `set_life_counters` precisam de um herói como ator (o Python aceita
//!   um lacaio e segue sem herói); com lacaio, a operação é recusada.

use crate::data::{CardState, Color, Stat, Tier};
use crate::domain::board::{Hex, MinionType, Team};
use crate::domain::state::{CardId, EntityId, EntityKind, Game, Marker, MarkerType, Phase, State};
use crate::engine::active::{
    ActiveEffect, AffectsFilter, Axis, DisplacementType, DurationType, EffectScope, EffectType,
    Shape,
};
use crate::engine::combat::{Victory, Winner};
use crate::engine::session::{Session, SessionResult, py_repr, py_str};
use crate::engine::steps::Step;
use crate::engine::{process_stack, process_stack_anchored};
use serde_json::{Map, Value};
use std::fmt;

/// Uma operação recusada: `code` é o texto de máquina que o cliente lê (`reason.code`).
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

fn fail<T>(code: &'static str, message: impl Into<String>) -> Result<T, OverrideError> {
    Err(OverrideError {
        code,
        message: message.into(),
    })
}

/// A família de uma operação (`family` do `OverrideOp`).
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

/// Uma operação do registro: o nome, a família, o rótulo (que aparece quando o resumo falha) e o
/// modelo do resumo (`summary_template`, com `{campo}`).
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

/// `OVERRIDE_OPS`: as 19 operações.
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

/// `get_op`: a operação pelo nome.
pub fn find_op(name: &str) -> Option<&'static OpInfo> {
    OPS.iter().find(|o| o.name == name)
}

/// O erro de `get_op` para um nome que não existe.
pub fn unknown_op(name: &str) -> OverrideError {
    OverrideError {
        code: "unknown_op",
        message: format!("Unknown override op {}", py_repr(name)),
    }
}

/// `summarize_op`: o modelo do resumo com os argumentos **crus** (como o cliente os mandou). Uma
/// chave que falta cai no `"{rótulo}: {args}"`. `None` quando os argumentos nem são um objeto (o
/// `format(**args)` do Python levanta; o rótulo do histórico trata isso).
pub fn summarize(op: &OpInfo, args: &Value) -> Option<String> {
    let Value::Object(map) = args else {
        return None;
    };
    let mut out = String::with_capacity(op.template.len() + 16);
    let mut rest = op.template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        // Os modelos são nossos: todo `{` tem o seu `}`.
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

// ---- Os argumentos, lidos como o Pydantic do Python ---------------------------------------------

/// Um erro de validação do Pydantic: onde, de que tipo, o texto e o valor recebido.
struct PyErr {
    loc: Vec<&'static str>,
    ty: &'static str,
    msg: String,
    input: Value,
}

/// `repr()` do valor, que é o que o Pydantic mostra em `input_value`.
fn repr_value(value: &Value) -> String {
    match value {
        Value::String(s) => py_repr(s),
        other => py_str(other),
    }
}

/// O `repr` do Pydantic para `input_value`: acima de 50 bytes fica o começo (25), `...` e o fim
/// (24), cortados em fronteira de caractere.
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

/// O nome do tipo do Python (`input_type`).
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

/// O texto do `ValidationError` do Pydantic 2.13.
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

/// "'A'", "'A' or 'B'" ou "'A', 'B' or 'C'": a lista de valores que o Pydantic aceita.
fn one_of(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} or {last}", init.join(", ")),
    }
}

/// Um inteiro como o Pydantic o lê no modo padrão: inteiro, `true`/`false`, decimal sem fração
/// (`5.0`) ou texto (`"5"`, `" 5 "`, `"+5"`, `"1_0"`, `"5.0"`). `Err((tipo, texto))` se não der.
fn lax_int(value: &Value) -> Result<i128, (&'static str, &'static str)> {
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
                    // Acima do `i128` o valor é só "enorme": os limites dos campos o recusam.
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
            // `5.0` vale, `5.5` e `5e0` não.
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

/// Lê os campos de um objeto de argumentos e junta os erros, como o Pydantic.
struct Reader<'a> {
    model: &'static str,
    obj: &'a Map<String, Value>,
    /// O objeto inteiro: é o `input_value` de um campo que falta.
    whole: &'a Value,
    /// O prefixo do caminho (`hex` dentro de `hex.q`).
    prefix: Vec<&'static str>,
    errors: Vec<PyErr>,
}

impl<'a> Reader<'a> {
    /// `Err(texto)` se os argumentos nem são um objeto.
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

    /// Um inteiro com limites; `required` diz se a falta é erro (senão devolve `default`).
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

    /// `int | None = None`: a falta e o `null` valem `None`.
    fn opt_int(&mut self, name: &'static str, ge: i128, le: i128) -> Option<Option<i128>> {
        match self.obj.get(name) {
            None | Some(Value::Null) => Some(None),
            Some(_) => self.int(name, true, 0, Some(ge), Some(le)).map(Some),
        }
    }

    /// Um valor de um conjunto de textos. `literal` troca o tipo do erro (`Literal` e `Enum` têm
    /// tipos diferentes no Pydantic) e `shown` o texto de cada valor na mensagem.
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

/// `HexArg`: três inteiros que ainda não são uma casa (a soma é conferida ao aplicar).
#[derive(Copy, Clone, Debug)]
struct HexArg {
    q: i128,
    r: i128,
    s: i128,
}

/// A zona de `move_card`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Zone {
    Hand,
    Discard,
    Played,
    Deck,
}

/// Os argumentos de uma operação, já lidos.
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

/// `Model.model_validate(args)`: os argumentos da operação, ou o texto do `ValidationError`.
fn parse(op: &OpInfo, args: &Value) -> Result<Args, String> {
    // O nome da classe do Pydantic (sai na primeira linha do erro).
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
    // Cada campo é lido mesmo que um antes dele tenha falhado: o Pydantic junta todos os erros.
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

/// O `args_model.model_validate(args)` da criação da proposta: só confere, sem aplicar.
pub fn validate_args(op: &OpInfo, args: &Value) -> Result<(), String> {
    parse(op, args).map(drop)
}

// ---- Buscas -------------------------------------------------------------------------------------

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

/// A entidade pelo id do Python. A Turret só vale (`get_entity`) depois da primeira colocação;
/// com `registered` falso ela vale sempre (a posição dela, ausente, é que responde).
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

/// `_resolve_board_entity_id`: o id do herói de várias peças vale pela única peça dele no
/// tabuleiro; com nenhuma ou mais de uma a operação é recusada (`ambiguous_entity`). Os demais
/// ids passam como estão.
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

/// `str(Hex)` do Python: uma tupla `(q, r, s)`.
fn hex_text(hex: HexArg) -> String {
    format!("({}, {}, {})", hex.q, hex.r, hex.s)
}

/// `HexArg.to_hex()`: o `Hex(q, r, s)` do Python, que recusa o que não soma zero.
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

/// `state.place_entity`: a casa tem de estar no mapa e livre (ou ser da própria entidade).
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

// ---- As operações -------------------------------------------------------------------------------

/// Cabe no campo do Rust ou a operação é recusada (o Python guarda inteiros sem limite).
fn narrow<T: TryFrom<i128>>(value: i128, what: &str, max: &str) -> Result<T, OverrideError> {
    T::try_from(value).or_else(|_| {
        fail(
            "invalid_result",
            format!("{what} must be at most {max} on this server"),
        )
    })
}

/// A carta do herói que tem este id (`c.id == card_id`) numa lista de cartas.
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
            // `get_marker`: a primeira colocação cria a entrada, que a visão lista depois.
            st.marker_order.insert(*marker_type);
            Ok(())
        }
        Args::RemoveMarker { marker_type } => {
            st.markers[*marker_type as usize] = None;
            Ok(())
        }
        Args::AddEffect { effect } => add_effect(game, st, effect),
        Args::RemoveEffect { effect_id } => {
            let known = st
                .active_effects
                .iter()
                .any(|e| format!("eff_e_{}", e.id) == *effect_id);
            if !known {
                return fail(
                    "unknown_effect",
                    format!("No active effect with id {}", py_repr(effect_id)),
                );
            }
            st.active_effects
                .retain(|e| format!("eff_e_{}", e.id) != *effect_id);
            crate::engine::active::sync_topology(st);
            Ok(())
        }
        Args::SkipInput => {
            if st.request.is_none() || st.stack.is_empty() {
                return fail("nothing_pending", "No pending input request to skip");
            }
            // `submit_input(state, {"selection": "SKIP"})`: grava a resposta no passo do topo, sem
            // conferir nada. Um pedido que não lê "SKIP" (escolher o ator, o upgrade) o ignora no
            // Python e pergunta de novo: aqui a resposta fica sem gravar e o pedido refeito é o mesmo.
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
        // Zerar um time tem de acabar a partida com vencedor (o outro time).
        st.stack.push(
            Step::TriggerGameOver {
                winner: Winner::Team(team.other()),
                condition: Victory::OverrideLifeCounters,
            }
            .into(),
        );
        if st.phase == Phase::Planning {
            // `advance` não vale no planejamento: o fim de jogo se resolve aqui.
            process_stack(game, st);
        }
        return Ok(());
    }
    if was_finished && old == 0 && value > 0 {
        // O único conserto que ressuscita uma partida acabada: a fase sai de GAME_OVER e o turno
        // retoma pelo caminho normal (a pilha foi esvaziada pelo fim).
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
        // Uma vaga depois do último turno resolvido é de um turno que ainda não veio: o motor a
        // sobrescreve ao resolver e a carta se perde.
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
        // `hero.deck` é a lista mestra: uma carta que nenhuma zona viva guarda está no baralho.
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

/// `_detach_card`: tira a carta de toda zona viva que a guarda, na ordem do Python.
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

/// `_take_from_deck`: uma carta do baralho que nenhuma zona viva guarda (melhoria não comprada,
/// carta aposentada). Item e passiva ficam de fora: `hero.items` e a ultimate as leem no lugar.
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

/// O objeto do `ActiveEffect` que o cliente mandou, no modelo reduzido do Rust.
fn add_effect(game: &Game, st: &mut State, raw: &Map<String, Value>) -> Result<(), OverrideError> {
    let effect = effect_from_payload(game, st, raw)?;
    if st.active_effects.iter().any(|e| e.id == effect.id) {
        return fail(
            "duplicate_effect",
            format!(
                "Effect id {} already active",
                py_repr(&format!("eff_e_{}", effect.id))
            ),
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

/// Um campo de texto opcional (`None` se falta ou é `null`).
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

/// Um valor de enum do `serde` (`"RED"`, `"snake_case"`...), ou erro com o campo.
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

/// Uma casa `{q, r, s}` (o `Hex` do Python: a soma tem de dar zero) ou `None` se falta ou é nula.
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

/// O que o modelo reduzido não guarda: um valor diferente do padrão é recusado.
fn unsupported(raw: &Map<String, Value>, key: &str, default: &Value) -> Result<(), OverrideError> {
    match raw.get(key) {
        None => Ok(()),
        Some(v) if v == default => Ok(()),
        Some(_) => Err(invalid_effect(format!(
            "{key} is not supported by this server"
        ))),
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
    let number = id
        .strip_prefix("eff_e_")
        .and_then(|n| n.parse::<u16>().ok())
        .ok_or_else(|| invalid_effect("id must look like eff_e_<number> on this server"))?;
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
    let source = entity("source_id", source)?;
    let source_card = match payload_str(raw, "source_card_id")? {
        None => None,
        Some(text) => Some(game.card_by_id(text).ok_or_else(|| {
            invalid_effect(format!("source_card_id {} is not a card", py_repr(text)))
        })?),
    };
    let subject = match payload_str(raw, "subject_id")? {
        None => None,
        Some(text) => Some(entity("subject_id", text)?),
    };
    let controlled_card = match payload_str(raw, "controlled_card_id")? {
        None => None,
        Some(text) => Some(game.card_by_id(text).ok_or_else(|| {
            invalid_effect(format!(
                "controlled_card_id {} is not a card",
                py_repr(text)
            ))
        })?),
    };
    // A passiva concedida e o contador dela (Cordelia, beta) e os passos de encerramento (que o
    // Rust guarda como passos de verdade, sem leitor de JSON) ficam recusados.
    unsupported(raw, "granted_passive_effect_id", &Value::Null)?;
    unsupported(raw, "passive_uses_this_turn", &Value::from(0))?;
    unsupported(raw, "finishing_steps", &Value::Array(Vec::new()))?;
    // `marker_type` só ancora o efeito a um marcador no modelo do Python: nenhuma regra o lê.
    match payload_str(raw, "marker_type")? {
        None | Some("venom" | "poison" | "bounty") => {}
        Some(_) => return Err(invalid_effect("marker_type is not valid")),
    }
    let token = match payload_str(raw, "token_id")? {
        None => None,
        Some(text) => Some(entity("token_id", text)?),
    };
    let barrier_origin = match payload_str(raw, "barrier_origin_id")? {
        None => None,
        Some(text) => Some(entity("barrier_origin_id", text)?),
    };
    let effect_type: EffectType = payload_enum(required("effect_type")?, "effect_type")?;
    let scope = match required("scope")? {
        Value::Object(s) => s,
        _ => return Err(invalid_effect("scope must be an object")),
    };
    // `direction` (0 a 5, só a forma LINE o cita) nenhuma regra o lê: só se confere que é inteiro.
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
    let origin = match payload_str(scope, "origin_id")? {
        None => None,
        Some(text) => Some(entity("scope.origin_id", text)?),
    };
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
    let created_at_turn = counter("created_at_turn", 255)?;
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
    e.except_attackers = match raw.get("except_attacker_ids") {
        None => Box::default(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| match v.as_str() {
                Some(text) => entity("except_attacker_ids", text),
                None => Err(invalid_effect("except_attacker_ids must be strings")),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err(invalid_effect("except_attacker_ids must be a list")),
    };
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
    e.created_at_turn = created_at_turn as u8;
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

// ---- O caminho único ----------------------------------------------------------------------------

/// `apply_override_decision`: valida, aplica e refaz o pedido em aberto. O caminho de verdade, ao
/// vivo e no refazer do log. Devolve o resultado da pilha refeita (o pedido novo, se havia um) ou
/// `None` no planejamento, onde `advance` não vale e os clientes contam com a visão enviada.
///
/// Em erro o estado fica como estava (a sessão só muda depois do último ponto de falha).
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
    // O que a operação emitiu pelo caminho (a troca de item, o fim de jogo no planejamento) não
    // chega a ninguém: o Python o descarta.
    drop(st.take_events());
    session.forget_request();
    if st.phase == Phase::Planning {
        return Ok(None);
    }
    st.request = None;
    let boundary = process_stack_anchored(game, st);
    Ok(Some(session.finish_result(game, st, boundary)))
}
