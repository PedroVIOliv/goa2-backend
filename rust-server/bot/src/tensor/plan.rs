//! The plan of a record type: the schema's columns tied to slots of a value vector.
//!
//! Whoever builds a record (a piece, an edge, a candidate) writes each value into a slot of
//! `[V; N]` (each type's slots are in the `NAMES` lists of `graph.rs` and `decision.rs`), and the
//! plan, made once when the schema is loaded, says which column reads which slot and how. This way the order and
//! width of the columns are the schema's and the translator only says what each name is worth; a schema
//! name that the translator does not know is refused at load, it does not become a zeroed column silently.

use super::hash::{HashCache, Scratch};
use super::schema::{CatCol, Dtype, HashedCol, Policy, Record, SchemaError, schema_err};
use std::fmt;

/// The value of a name for a record: what Python's `features.get(name)` returns.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum V<'a> {
    /// `None` (or the missing key): the default holds, with the invalid mark.
    Missing,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    /// The size of a list or map (the `COUNT` policy).
    Count(usize),
    /// The piece the record points to: (type index in the schema, row in the type's table).
    Ref(u8, u32),
}

/// Error building a row: data that the schema does not accept or a position that cannot be translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateError(pub String);

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "translation: {}", self.0)
    }
}

impl std::error::Error for TranslateError {}

impl From<SchemaError> for TranslateError {
    fn from(e: SchemaError) -> Self {
        TranslateError(e.0)
    }
}

pub(crate) fn fail<T>(msg: impl Into<String>) -> Result<T, TranslateError> {
    Err(TranslateError(msg.into()))
}

/// A numeric column tied to a slot.
#[derive(Clone, Debug)]
struct Num {
    slot: u8,
    dtype: Dtype,
    policy: Policy,
    default: f32,
}

/// The plan of a record type.
#[derive(Clone, Debug)]
pub struct Plan {
    pub kind: String,
    numeric: Vec<Num>,
    /// (slot, index of the hash column in the record).
    hashed: Vec<(u8, usize)>,
    /// (slot, index of the categorical column).
    cat: Vec<(u8, usize)>,
    /// (slot, required).
    refs: Vec<(u8, bool)>,
    /// Numeric columns with the hash expanded (`expanded_numeric_width`).
    pub numeric_width: usize,
}

impl Plan {
    /// Ties each column of `record` to the name in the list `names` (the position is the slot).
    pub fn new(record: &Record, names: &[&str]) -> Result<Plan, SchemaError> {
        let slot = |source: &str| -> Result<u8, SchemaError> {
            names
                .iter()
                .position(|n| *n == source)
                .map(|i| i as u8)
                .ok_or_else(|| {
                    SchemaError(format!(
                        "{}: the translator does not know the column {source}",
                        record.kind
                    ))
                })
        };
        let mut numeric = Vec::new();
        for n in &record.numeric {
            numeric.push(Num {
                slot: slot(&n.source)?,
                dtype: n.dtype,
                policy: n.policy,
                default: n.default as f32,
            });
        }
        let mut hashed = Vec::new();
        for (i, h) in record.hashed.iter().enumerate() {
            hashed.push((slot(&h.source)?, i));
        }
        let mut cat = Vec::new();
        for (i, c) in record.categorical.iter().enumerate() {
            cat.push((slot(&c.source)?, i));
        }
        let mut refs = Vec::new();
        for r in &record.references {
            refs.push((slot(&r.source)?, r.required));
        }
        if names.len() > MAX_SLOTS {
            return schema_err(format!("{}: too many tiles", record.kind));
        }
        Ok(Plan {
            kind: record.kind.clone(),
            numeric,
            hashed,
            cat,
            refs,
            numeric_width: record.numeric_width(),
        })
    }

    pub fn categorical_width(&self) -> usize {
        self.cat.len()
    }

    pub fn reference_width(&self) -> usize {
        self.refs.len()
    }
}

/// Slots per record (the largest type has about 20).
pub const MAX_SLOTS: usize = 32;

/// An empty value vector (everything `Missing`).
pub fn blank<'a>() -> [V<'a>; MAX_SLOTS] {
    [V::Missing; MAX_SLOTS]
}

/// Where a row ends up: the vectors of a type table, in row order.
pub struct Sink<'t> {
    pub numeric: &'t mut Vec<f32>,
    pub valid: &'t mut Vec<bool>,
    pub categorical: &'t mut Vec<u32>,
    /// Per reference: the row (-1 if there is none) and the type index (-1 if there is none).
    pub ref_index: &'t mut Vec<i64>,
    pub ref_kind: &'t mut Vec<i64>,
}

fn numeric_value(plan: &Plan, col: &Num, v: V<'_>) -> Result<(f32, bool), TranslateError> {
    let bad = |what: &str| {
        fail(format!(
            "{}: {what} (numeric column {}, value {v:?})",
            plan.kind, col.slot
        ))
    };
    Ok(match (v, col.policy) {
        (V::Missing, _) => (col.default, false),
        (V::Count(n), Policy::Count) => (n as f64 as f32, true),
        (_, Policy::Count) => return bad("COUNT needs a list or map"),
        (V::Bool(b), Policy::Direct) if col.dtype == Dtype::Boolean => {
            (f32::from(u8::from(b)), true)
        }
        (V::Int(i), Policy::Direct) if matches!(col.dtype, Dtype::Integer | Dtype::Float) => {
            (i as f64 as f32, true)
        }
        (V::Float(x), Policy::Direct) if col.dtype == Dtype::Float && x.is_finite() => {
            (x as f32, true)
        }
        _ => return bad("type the column does not accept"),
    })
}

impl Plan {
    /// Writes a row: the numeric (with the hash at the end), the categories and the references.
    pub fn push(
        &self,
        record: &Record,
        values: &[V<'_>; MAX_SLOTS],
        hashers: &mut [HashCache],
        scratch: &mut Scratch,
        tmp: &mut Vec<f32>,
        sink: &mut Sink<'_>,
    ) -> Result<(), TranslateError> {
        for col in &self.numeric {
            let (x, valid) = numeric_value(self, col, values[col.slot as usize])?;
            sink.numeric.push(x);
            sink.valid.push(valid);
        }
        for &(slot, h) in &self.hashed {
            let col: &HashedCol = &record.hashed[h];
            let V::Str(text) = values[slot as usize] else {
                return fail(format!(
                    "{}.{}: needs non-empty text",
                    self.kind, col.source
                ));
            };
            let vector = hashers[h].vector(col, text, scratch, tmp)?;
            sink.numeric.extend_from_slice(vector);
            sink.valid.extend(std::iter::repeat_n(true, vector.len()));
        }
        for &(slot, c) in &self.cat {
            let col: &CatCol = &record.categorical[c];
            sink.categorical.push(match values[slot as usize] {
                V::Str(s) => col.index_of(s),
                V::Missing => 2,
                other => {
                    return fail(format!(
                        "{}.{}: categorical value that is not text: {other:?}",
                        self.kind, col.source
                    ));
                }
            });
        }
        for (position, &(slot, required)) in self.refs.iter().enumerate() {
            match values[slot as usize] {
                V::Ref(kind, row) => {
                    sink.ref_index.push(i64::from(row));
                    sink.ref_kind.push(i64::from(kind));
                }
                V::Missing if !required => {
                    sink.ref_index.push(-1);
                    sink.ref_kind.push(-1);
                }
                other => {
                    return fail(format!(
                        "{}: invalid reference {position} ({other:?}, required: {required})",
                        self.kind
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Creates a type's name lists: `slots!(Hero [Level = "level", ...])` defines the `enum Hero`
/// (each name's slot) and `Hero::NAMES`.
macro_rules! slots {
    ($name:ident [$($variant:ident = $text:literal),+ $(,)?]) => {
        #[derive(Copy, Clone)]
        #[allow(dead_code, clippy::enum_variant_names)]
        #[repr(u8)]
        pub(crate) enum $name { $($variant),+ }
        impl $name {
            pub(crate) const NAMES: &'static [&'static str] = &[$($text),+];
        }
    };
}
pub(crate) use slots;
