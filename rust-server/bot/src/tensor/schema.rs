//! The model's two tensor schemas (`decision_schema.json` and `stable_value_schema.json`),
//! read as they are: columns, vocabularies and the text hash recipe. Python is the source
//! (`automata/models/shared_encoder/schema/feature_schema.py` and `vocabulary_v3.py`); Rust does not
//! copy any vocabulary into the code.
//!
//! A schema declares, per record type (piece, edge, candidate or context), four groups
//! of columns, in this order: numeric (each with a "valid" mark), hashed text
//! (fixed width, `dimension` numeric columns at the end of the numeric ones), categorical (index into the
//! vocabulary; `PAD`, `UNK`, `MISSING` open every list) and references (the piece the record
//! points to). The ignored columns are only listed.

use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasherDefault, Hasher};

/// Error reading a schema or tying it to what the translator knows how to produce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError(pub String);

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "schema: {}", self.0)
    }
}

impl std::error::Error for SchemaError {}

pub(crate) fn schema_err<T>(msg: impl Into<String>) -> Result<T, SchemaError> {
    Err(SchemaError(msg.into()))
}

/// A cheap hash for the vocabularies (short keys, no attack to fear): rustc's.
#[derive(Default, Clone, Copy)]
pub struct Fx(u64);

impl Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
}

pub type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Dtype {
    Boolean,
    Integer,
    Float,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Policy {
    Direct,
    /// The number of items of a list or map.
    Count,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NumericCol {
    pub source: String,
    pub dtype: Dtype,
    pub default: f64,
    pub policy: Policy,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Namespace {
    Action,
    Option,
}

impl Namespace {
    pub fn name(self) -> &'static str {
        match self {
            Namespace::Action => "ACTION",
            Namespace::Option => "OPTION",
        }
    }
}

/// `HashedStringFeature`: a vector of `dimension` positions with the hash of the character n-grams.
#[derive(Clone, Debug, PartialEq)]
pub struct HashedCol {
    pub source: String,
    pub namespace: Namespace,
    pub dimension: usize,
    pub min_n: usize,
    pub max_n: usize,
}

/// A categorical column: the vocabulary in the schema's order (the index is the position).
#[derive(Clone, Debug)]
pub struct CatCol {
    pub source: String,
    pub vocab: Vec<String>,
    index: FxMap<Box<str>, u32>,
}

impl CatCol {
    fn new(kind: &str, source: String, vocab: Vec<String>) -> Result<CatCol, SchemaError> {
        if vocab.len() < 3 || vocab[..3] != ["PAD", "UNK", "MISSING"] {
            return schema_err(format!(
                "{kind}.{source}: the vocabulary does not start with PAD, UNK, MISSING"
            ));
        }
        let mut index = FxMap::default();
        for (i, word) in vocab.iter().enumerate() {
            if index.insert(word.as_str().into(), i as u32).is_some() {
                return schema_err(format!(
                    "{kind}.{source}: repeated word in the vocabulary: {word}"
                ));
            }
        }
        Ok(CatCol {
            source,
            vocab,
            index,
        })
    }

    /// `index_of.get(raw, 1)`: the word's index, or `UNK` (1) if it is not in the vocabulary.
    #[inline]
    pub fn index_of(&self, word: &str) -> u32 {
        self.index.get(word).copied().unwrap_or(1)
    }
}

impl PartialEq for CatCol {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.vocab == other.vocab
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefCol {
    pub source: String,
    pub required: bool,
}

/// `RecordFeatureSchema`: the columns of a record type.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub kind: String,
    pub numeric: Vec<NumericCol>,
    pub hashed: Vec<HashedCol>,
    pub categorical: Vec<CatCol>,
    pub references: Vec<RefCol>,
}

impl Record {
    /// `expanded_numeric_width`: the numeric columns plus those of the hash.
    pub fn numeric_width(&self) -> usize {
        self.numeric.len() + self.hashed.iter().map(|h| h.dimension).sum::<usize>()
    }
}

/// The move head's schema: the graph, the candidates and the decision's context.
#[derive(Clone, Debug, PartialEq)]
pub struct DecisionSchema {
    pub id: String,
    pub digest: String,
    pub tokens: Vec<Record>,
    pub relationships: Vec<Record>,
    pub candidates: Vec<Record>,
    pub context: Record,
}

/// The value head's schema: the graph and the boundary's context.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueSchema {
    pub id: String,
    pub digest: String,
    pub tokens: Vec<Record>,
    pub relationships: Vec<Record>,
    pub context: Record,
}

/// A model's two schemas.
#[derive(Clone, Debug, PartialEq)]
pub struct Schemas {
    pub decision: DecisionSchema,
    pub value: ValueSchema,
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a Value, SchemaError> {
    v.get(key)
        .ok_or_else(|| SchemaError(format!("missing key {key}")))
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, SchemaError> {
    field(v, key)?
        .as_str()
        .ok_or_else(|| SchemaError(format!("{key} is not text")))
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, SchemaError> {
    field(v, key)?
        .as_array()
        .ok_or_else(|| SchemaError(format!("{key} is not a list")))
}

fn count(v: &Value, key: &str) -> Result<usize, SchemaError> {
    field(v, key)?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| SchemaError(format!("{key} is not an integer")))
}

fn record(v: &Value) -> Result<Record, SchemaError> {
    let kind = text(v, "kind")?.to_string();
    let mut numeric = Vec::new();
    for n in list(v, "numeric")? {
        let source = text(n, "source")?.to_string();
        if text(n, "normalization")? != "NONE" {
            return schema_err(format!(
                "{kind}.{source}: only the NONE normalization is known"
            ));
        }
        let dtype = match text(n, "dtype")? {
            "BOOLEAN" => Dtype::Boolean,
            "INTEGER" => Dtype::Integer,
            "FLOAT" => Dtype::Float,
            other => return schema_err(format!("{kind}.{source}: type {other}")),
        };
        let policy = match text(n, "policy")? {
            "DIRECT" => Policy::Direct,
            "COUNT" => Policy::Count,
            other => return schema_err(format!("{kind}.{source}: policy {other}")),
        };
        let default = match field(n, "default")? {
            Value::Bool(b) => f64::from(u8::from(*b)),
            other => other
                .as_f64()
                .ok_or_else(|| SchemaError(format!("{kind}.{source}: default {other}")))?,
        };
        numeric.push(NumericCol {
            source,
            dtype,
            default,
            policy,
        });
    }
    let mut hashed = Vec::new();
    for h in list(v, "hashed")? {
        let source = text(h, "source")?.to_string();
        // The hash recipe is just one (Python's version 1): what the schema says beyond that
        // is not known how to do, and the translator refuses instead of erring silently.
        for (key, expected) in [
            ("algorithm", "BLAKE2B_SIGNED_CHARACTER_NGRAM"),
            ("character_unit", "UNICODE_CODE_POINT"),
            ("framing", "CANONICAL_JSON_UTF8"),
            ("index_bytes", "DIGEST_0_TO_7_BIG_ENDIAN"),
            ("sign_bit", "DIGEST_BYTE_8_LOW_BIT"),
            ("normalization", "L2"),
        ] {
            if text(h, key)? != expected {
                return schema_err(format!("{kind}.{source}: {key} different from {expected}"));
            }
        }
        if count(h, "algorithm_version")? != 1
            || count(h, "digest_size")? != 16
            || field(h, "boundary_markers")? != &Value::Bool(true)
        {
            return schema_err(format!("{kind}.{source}: unknown hash recipe"));
        }
        let namespace = match text(h, "namespace")? {
            "ACTION" => Namespace::Action,
            "OPTION" => Namespace::Option,
            other => return schema_err(format!("{kind}.{source}: namespace {other}")),
        };
        let (dimension, min_n, max_n) = (
            count(h, "dimension")?,
            count(h, "min_n")?,
            count(h, "max_n")?,
        );
        if dimension == 0 || min_n == 0 || min_n > max_n {
            return schema_err(format!("{kind}.{source}: invalid dimension or n-grams"));
        }
        hashed.push(HashedCol {
            source,
            namespace,
            dimension,
            min_n,
            max_n,
        });
    }
    let mut categorical = Vec::new();
    for c in list(v, "categorical")? {
        let source = text(c, "source")?.to_string();
        let vocab = list(c, "vocabulary")?
            .iter()
            .map(|w| {
                w.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| SchemaError(format!("{kind}.{source}: word that is not text")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        categorical.push(CatCol::new(&kind, source, vocab)?);
    }
    let mut references = Vec::new();
    for r in list(v, "references")? {
        references.push(RefCol {
            source: text(r, "source")?.to_string(),
            required: field(r, "required")?
                .as_bool()
                .ok_or_else(|| SchemaError(format!("{kind}: required is not a boolean")))?,
        });
    }
    Ok(Record {
        kind,
        numeric,
        hashed,
        categorical,
        references,
    })
}

fn records(v: &Value, key: &str) -> Result<Vec<Record>, SchemaError> {
    list(v, key)?.iter().map(record).collect()
}

impl DecisionSchema {
    pub fn from_json(json: &str) -> Result<DecisionSchema, SchemaError> {
        let v: Value = serde_json::from_str(json).map_err(|e| SchemaError(e.to_string()))?;
        Ok(DecisionSchema {
            id: text(&v, "schema_id")?.to_string(),
            digest: text(&v, "digest")?.to_string(),
            tokens: records(&v, "tokens")?,
            relationships: records(&v, "relationships")?,
            candidates: records(&v, "candidates")?,
            context: record(field(&v, "decision_context")?)?,
        })
    }
}

impl ValueSchema {
    pub fn from_json(json: &str) -> Result<ValueSchema, SchemaError> {
        let v: Value = serde_json::from_str(json).map_err(|e| SchemaError(e.to_string()))?;
        Ok(ValueSchema {
            id: text(&v, "schema_id")?.to_string(),
            digest: text(&v, "digest")?.to_string(),
            tokens: records(&v, "tokens")?,
            relationships: records(&v, "relationships")?,
            context: record(field(&v, "value_context")?)?,
        })
    }
}

impl Schemas {
    pub fn from_json(decision: &str, value: &str) -> Result<Schemas, SchemaError> {
        Ok(Schemas {
            decision: DecisionSchema::from_json(decision)?,
            value: ValueSchema::from_json(value)?,
        })
    }

    /// Reads the two files of a model folder (`decision_schema.json`, `stable_value_schema.json`).
    pub fn load(dir: &std::path::Path) -> Result<Schemas, SchemaError> {
        let read = |name: &str| {
            std::fs::read_to_string(dir.join(name))
                .map_err(|e| SchemaError(format!("{}: {e}", dir.join(name).display())))
        };
        Schemas::from_json(
            &read("decision_schema.json")?,
            &read("stable_value_schema.json")?,
        )
    }
}
