//! O plano de um tipo de registro: as colunas do esquema ligadas a casas de um vetor de valores.
//!
//! Quem monta um registro (uma peça, uma ligação, um candidato) escreve cada valor numa casa de
//! `[V; N]` (as casas de cada tipo ficam nas listas `NAMES` de `graph.rs` e `decision.rs`), e o
//! plano, feito uma vez ao carregar o esquema, diz que coluna lê que casa e como. Assim a ordem e a
//! largura das colunas são as do esquema e o tradutor só diz o que cada nome vale; um nome do
//! esquema que o tradutor não conhece é recusado na carga, não vira coluna zerada em silêncio.

use super::hash::{HashCache, Scratch};
use super::schema::{CatCol, Dtype, HashedCol, Policy, Record, SchemaError, schema_err};
use std::fmt;

/// O valor de um nome para um registro: o que o `features.get(nome)` do Python devolve.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum V<'a> {
    /// `None` (ou a chave ausente): vale o padrão, com a marca de inválido.
    Missing,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    /// O tamanho de uma lista ou mapa (a política `COUNT`).
    Count(usize),
    /// A peça a que o registro aponta: (índice do tipo no esquema, linha na tabela do tipo).
    Ref(u8, u32),
}

/// Erro ao montar uma linha: dado que o esquema não aceita ou posição que não dá para traduzir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateError(pub String);

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tradução: {}", self.0)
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

/// Uma coluna numérica ligada a uma casa.
#[derive(Clone, Debug)]
struct Num {
    slot: u8,
    dtype: Dtype,
    policy: Policy,
    default: f32,
}

/// O plano de um tipo de registro.
#[derive(Clone, Debug)]
pub struct Plan {
    pub kind: String,
    numeric: Vec<Num>,
    /// (casa, índice da coluna de hash no registro).
    hashed: Vec<(u8, usize)>,
    /// (casa, índice da coluna categórica).
    cat: Vec<(u8, usize)>,
    /// (casa, obrigatória).
    refs: Vec<(u8, bool)>,
    /// Colunas numéricas com o hash expandido (`expanded_numeric_width`).
    pub numeric_width: usize,
}

impl Plan {
    /// Liga cada coluna de `record` ao nome na lista `names` (a posição é a casa).
    pub fn new(record: &Record, names: &[&str]) -> Result<Plan, SchemaError> {
        let slot = |source: &str| -> Result<u8, SchemaError> {
            names
                .iter()
                .position(|n| *n == source)
                .map(|i| i as u8)
                .ok_or_else(|| {
                    SchemaError(format!(
                        "{}: o tradutor não conhece a coluna {source}",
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
            return schema_err(format!("{}: casas demais", record.kind));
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

/// Casas por registro (o maior tipo tem umas 20).
pub const MAX_SLOTS: usize = 32;

/// Um vetor de valores vazio (tudo `Missing`).
pub fn blank<'a>() -> [V<'a>; MAX_SLOTS] {
    [V::Missing; MAX_SLOTS]
}

/// Onde uma linha vai parar: os vetores de uma tabela de tipo, em ordem de linha.
pub struct Sink<'t> {
    pub numeric: &'t mut Vec<f32>,
    pub valid: &'t mut Vec<bool>,
    pub categorical: &'t mut Vec<u32>,
    /// Por referência: a linha (-1 se não há) e o índice do tipo (-1 se não há).
    pub ref_index: &'t mut Vec<i64>,
    pub ref_kind: &'t mut Vec<i64>,
}

fn numeric_value(plan: &Plan, col: &Num, v: V<'_>) -> Result<(f32, bool), TranslateError> {
    let bad = |what: &str| {
        fail(format!(
            "{}: {what} (coluna numérica {}, valor {v:?})",
            plan.kind, col.slot
        ))
    };
    Ok(match (v, col.policy) {
        (V::Missing, _) => (col.default, false),
        (V::Count(n), Policy::Count) => (n as f64 as f32, true),
        (_, Policy::Count) => return bad("COUNT pede lista ou mapa"),
        (V::Bool(b), Policy::Direct) if col.dtype == Dtype::Boolean => {
            (f32::from(u8::from(b)), true)
        }
        (V::Int(i), Policy::Direct) if matches!(col.dtype, Dtype::Integer | Dtype::Float) => {
            (i as f64 as f32, true)
        }
        (V::Float(x), Policy::Direct) if col.dtype == Dtype::Float && x.is_finite() => {
            (x as f32, true)
        }
        _ => return bad("tipo que a coluna não aceita"),
    })
}

impl Plan {
    /// Escreve uma linha: o numérico (com o hash no fim), as categorias e as referências.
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
                    "{}.{}: pede texto não vazio",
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
                        "{}.{}: valor categórico que não é texto: {other:?}",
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
                        "{}: referência {position} inválida ({other:?}, obrigatória: {required})",
                        self.kind
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Cria as listas de nomes de um tipo: `slots!(Hero [Level = "level", ...])` define o `enum Hero`
/// (a casa de cada nome) e `Hero::NAMES`.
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
