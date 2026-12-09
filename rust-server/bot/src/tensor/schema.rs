//! Os dois esquemas de tensores do modelo (`decision_schema.json` e `stable_value_schema.json`),
//! lidos como estão: colunas, vocabulários e a receita do hash de texto. O Python é a fonte
//! (`automata/models/shared_encoder/schema/feature_schema.py` e `vocabulary_v3.py`); o Rust não
//! copia vocabulário nenhum no código.
//!
//! Um esquema declara, por tipo de registro (peça, ligação, candidato ou contexto), quatro grupos
//! de colunas, nesta ordem: numéricas (cada uma com a marca de "válida"), de texto com hash
//! (largura fixa, `dimension` colunas numéricas no fim das numéricas), categóricas (índice no
//! vocabulário; `PAD`, `UNK`, `MISSING` abrem toda lista) e referências (a peça a que o registro
//! aponta). As colunas ignoradas só constam.

use serde_json::Value;
use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasherDefault, Hasher};

/// Erro ao ler um esquema ou ao ligá-lo ao que o tradutor sabe produzir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError(pub String);

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "esquema: {}", self.0)
    }
}

impl std::error::Error for SchemaError {}

pub(crate) fn schema_err<T>(msg: impl Into<String>) -> Result<T, SchemaError> {
    Err(SchemaError(msg.into()))
}

/// Um hash barato para os vocabulários (chaves curtas, sem ataque a temer): o do rustc.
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
    /// O número de itens de uma lista ou mapa.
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

/// `HashedStringFeature`: um vetor de `dimension` posições com o hash dos n-gramas de caracteres.
#[derive(Clone, Debug, PartialEq)]
pub struct HashedCol {
    pub source: String,
    pub namespace: Namespace,
    pub dimension: usize,
    pub min_n: usize,
    pub max_n: usize,
}

/// Uma coluna categórica: o vocabulário na ordem do esquema (o índice é a posição).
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
                "{kind}.{source}: o vocabulário não começa com PAD, UNK, MISSING"
            ));
        }
        let mut index = FxMap::default();
        for (i, word) in vocab.iter().enumerate() {
            if index.insert(word.as_str().into(), i as u32).is_some() {
                return schema_err(format!(
                    "{kind}.{source}: palavra repetida no vocabulário: {word}"
                ));
            }
        }
        Ok(CatCol {
            source,
            vocab,
            index,
        })
    }

    /// `index_of.get(raw, 1)`: o índice da palavra, ou `UNK` (1) se não está no vocabulário.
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

/// `RecordFeatureSchema`: as colunas de um tipo de registro.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub kind: String,
    pub numeric: Vec<NumericCol>,
    pub hashed: Vec<HashedCol>,
    pub categorical: Vec<CatCol>,
    pub references: Vec<RefCol>,
}

impl Record {
    /// `expanded_numeric_width`: as colunas numéricas mais as do hash.
    pub fn numeric_width(&self) -> usize {
        self.numeric.len() + self.hashed.iter().map(|h| h.dimension).sum::<usize>()
    }
}

/// O esquema da cabeça de jogada: o grafo, os candidatos e o contexto da decisão.
#[derive(Clone, Debug, PartialEq)]
pub struct DecisionSchema {
    pub id: String,
    pub digest: String,
    pub tokens: Vec<Record>,
    pub relationships: Vec<Record>,
    pub candidates: Vec<Record>,
    pub context: Record,
}

/// O esquema da cabeça de valor: o grafo e o contexto da fronteira.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueSchema {
    pub id: String,
    pub digest: String,
    pub tokens: Vec<Record>,
    pub relationships: Vec<Record>,
    pub context: Record,
}

/// Os dois esquemas de um modelo.
#[derive(Clone, Debug, PartialEq)]
pub struct Schemas {
    pub decision: DecisionSchema,
    pub value: ValueSchema,
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a Value, SchemaError> {
    v.get(key)
        .ok_or_else(|| SchemaError(format!("falta a chave {key}")))
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, SchemaError> {
    field(v, key)?
        .as_str()
        .ok_or_else(|| SchemaError(format!("{key} não é texto")))
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, SchemaError> {
    field(v, key)?
        .as_array()
        .ok_or_else(|| SchemaError(format!("{key} não é lista")))
}

fn count(v: &Value, key: &str) -> Result<usize, SchemaError> {
    field(v, key)?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| SchemaError(format!("{key} não é um número inteiro")))
}

fn record(v: &Value) -> Result<Record, SchemaError> {
    let kind = text(v, "kind")?.to_string();
    let mut numeric = Vec::new();
    for n in list(v, "numeric")? {
        let source = text(n, "source")?.to_string();
        if text(n, "normalization")? != "NONE" {
            return schema_err(format!(
                "{kind}.{source}: só se conhece a normalização NONE"
            ));
        }
        let dtype = match text(n, "dtype")? {
            "BOOLEAN" => Dtype::Boolean,
            "INTEGER" => Dtype::Integer,
            "FLOAT" => Dtype::Float,
            other => return schema_err(format!("{kind}.{source}: tipo {other}")),
        };
        let policy = match text(n, "policy")? {
            "DIRECT" => Policy::Direct,
            "COUNT" => Policy::Count,
            other => return schema_err(format!("{kind}.{source}: política {other}")),
        };
        let default = match field(n, "default")? {
            Value::Bool(b) => f64::from(u8::from(*b)),
            other => other
                .as_f64()
                .ok_or_else(|| SchemaError(format!("{kind}.{source}: padrão {other}")))?,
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
        // A receita do hash é uma só (a versão 1 do Python): o que o esquema diz além disso
        // não se sabe fazer, e o tradutor recusa em vez de errar em silêncio.
        for (key, expected) in [
            ("algorithm", "BLAKE2B_SIGNED_CHARACTER_NGRAM"),
            ("character_unit", "UNICODE_CODE_POINT"),
            ("framing", "CANONICAL_JSON_UTF8"),
            ("index_bytes", "DIGEST_0_TO_7_BIG_ENDIAN"),
            ("sign_bit", "DIGEST_BYTE_8_LOW_BIT"),
            ("normalization", "L2"),
        ] {
            if text(h, key)? != expected {
                return schema_err(format!("{kind}.{source}: {key} diferente de {expected}"));
            }
        }
        if count(h, "algorithm_version")? != 1
            || count(h, "digest_size")? != 16
            || field(h, "boundary_markers")? != &Value::Bool(true)
        {
            return schema_err(format!(
                "{kind}.{source}: receita do hash que não se conhece"
            ));
        }
        let namespace = match text(h, "namespace")? {
            "ACTION" => Namespace::Action,
            "OPTION" => Namespace::Option,
            other => return schema_err(format!("{kind}.{source}: espaço de nomes {other}")),
        };
        let (dimension, min_n, max_n) = (
            count(h, "dimension")?,
            count(h, "min_n")?,
            count(h, "max_n")?,
        );
        if dimension == 0 || min_n == 0 || min_n > max_n {
            return schema_err(format!("{kind}.{source}: dimensão ou n-gramas inválidos"));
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
                    .ok_or_else(|| SchemaError(format!("{kind}.{source}: palavra que não é texto")))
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
                .ok_or_else(|| SchemaError(format!("{kind}: required não é booleano")))?,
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

    /// Lê os dois arquivos de uma pasta de modelo (`decision_schema.json`, `stable_value_schema.json`).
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
