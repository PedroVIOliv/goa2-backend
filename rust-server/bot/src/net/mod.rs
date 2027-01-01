//! The bot's network, with the computation written by hand (B5): the two heads of `Gen1PolicyValueModel`
//! (move and value) over the weights of a simple file, without any network library.
//!
//! Design in `docs/pesquisa/bot-no-rust.md` (sections 3.4, 4 and 6.2). Python is the referee: the computation
//! reproduces `automata/models/shared_encoder/gen1_model.py` and `model.py` (weights file written
//! by `tools/conferencia/bot/exportar_rede.py`, which refuses an architecture that Rust does not
//! implement). Each piece and each edge becomes a vector; two rounds of messages over the edges;
//! a summary (mean per piece type plus the context); two heads.
//!
//! **A single entry point:** the search's leaf calls [`Net::value`] (or [`Net::policy`]) with the
//! already translated position ([`Position`]) and its own [`Scratch`], and receives the score. The scratch keeps
//! all the buffers between calls (nothing is allocated per evaluation after the first position of
//! the size). It is the only place that would change for batches on a graphics card.
//!
//! **Same math, another order of sums** (hence the check is by tolerance, 1e-5):
//! - each categorical column already enters the record's first layer as `embedding × weights`,
//!   a `vocabulary × width` table built on load;
//! - each message's first layer is linear in the three parts (origin, destination, edge): the
//!   origin part and the destination part are computed once per piece, and the edge's once per type
//!   (or per edge, in the type that has columns);
//! - the message's second layer is linear and the destination only sums the messages: what comes out of the
//!   first layer is summed per destination and the second layer is applied once per piece (plus the count
//!   times the bias).
//!
//! Memory: the weights stay transposed (3.4 MB in `h3-b`); the scratch of a 3×3 position has
//! a few MB and only grows up to the largest position seen, which `Position::check` limits.

mod forward;
mod load;

pub use load::Source;

use crate::record::Row;
use std::fmt;

/// Caps that `Net::check` imposes, summing all the types: a 3×3 position has about 1,000
/// records and 6,000 edges; what goes past this is the translator's defect. They limit the
/// scratch (at the cap, about 90 MB; in a real position, 3 MB).
pub const MAX_RECORDS: usize = 1 << 14;
pub const MAX_EDGES: usize = 1 << 16;
pub const MAX_CANDIDATES: usize = 1 << 12;

/// Error loading the network or evaluating a position.
#[derive(Debug)]
pub enum NetError {
    Io(std::io::Error),
    /// The weights file is not what this code implements.
    File(String),
    /// The position does not match the network (widths, vocabulary, caps).
    Input(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::File(m) => write!(f, "weights file: {m}"),
            Self::Input(m) => write!(f, "position: {m}"),
        }
    }
}

impl std::error::Error for NetError {}

impl From<std::io::Error> for NetError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub(crate) fn file_err<T>(m: impl Into<String>) -> Result<T, NetError> {
    Err(NetError::File(m.into()))
}

pub(crate) fn input_err<T>(m: impl Into<String>) -> Result<T, NetError> {
    Err(NetError::Input(m.into()))
}

/// The shape of a record type (piece, edge, candidate or context): the name, the numeric
/// columns (each with its valid mark) and the vocabulary of each categorical column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KindShape {
    pub name: String,
    pub numeric: usize,
    pub vocab: Vec<usize>,
}

/// A linear layer stored transposed (`input × output`), with an optional bias.
struct Linear {
    wt: Vec<f32>,
    bias: Vec<f32>,
}

/// Python's `_RecordEncoder`: `[1, numeric, valid, embeddings] → layer → ReLU → layer`, with
/// the first layer opened into columns (the constant, the numeric, the valid and one table per
/// categorical column).
struct Encoder {
    shape: KindShape,
    width: usize,
    base: Vec<f32>,
    w_num: Vec<f32>,
    w_valid: Vec<f32>,
    cat: Vec<Vec<f32>>,
    second: Linear,
}

/// The message of an edge type: the first layer opened into origin, destination and edge.
struct Message {
    w_src: Vec<f32>,
    w_dst: Vec<f32>,
    w_edge: Vec<f32>,
    b1: Vec<f32>,
    second: Linear,
}

/// The update of a piece type: `value + ReLU(W·[value, mean of the messages] + b)`.
struct Update {
    w_val: Vec<f32>,
    w_agg: Vec<f32>,
    bias: Vec<f32>,
}

struct Layer {
    messages: Vec<Message>,
    updates: Vec<Update>,
}

/// The loaded network: read only, can be shared between threads.
pub struct Net {
    token_width: usize,
    state_width: usize,
    candidate_width: usize,
    tokens: Vec<Encoder>,
    edges: Vec<Encoder>,
    candidates: Vec<Encoder>,
    decision: Encoder,
    value_context: Encoder,
    layers: Vec<Layer>,
    state1: Linear,
    state2: Linear,
    /// `policy_head.0` opened: candidate, target, "valid target" and state.
    pol_cand: Vec<f32>,
    pol_target: Vec<f32>,
    pol_valid: Vec<f32>,
    pol_state: Vec<f32>,
    pol_bias: Vec<f32>,
    pol_out: Vec<f32>,
    pol_out_bias: f32,
    val1: Linear,
    val_out: Vec<f32>,
    val_out_bias: f32,
    candidate_numeric: usize,
    candidate_categorical: usize,
    decision_digest: String,
    value_digest: String,
    model_digest: String,
    source: Source,
    /// Only x86_64 has one more path (AVX2) to turn off.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    portable: bool,
}

impl Net {
    /// The piece types, in the schema's order (the index that the edges and the targets use).
    pub fn tokens(&self) -> impl Iterator<Item = &KindShape> {
        self.tokens.iter().map(|e| &e.shape)
    }

    /// The edge types, in the schema's order.
    pub fn relationships(&self) -> impl Iterator<Item = &KindShape> {
        self.edges.iter().map(|e| &e.shape)
    }

    /// The candidate types, in the schema's order (the `.npz`'s `kind_indices`).
    pub fn candidate_kinds(&self) -> impl Iterator<Item = &KindShape> {
        self.candidates.iter().map(|e| &e.shape)
    }

    /// The decision's context (move head) and the value's.
    pub fn decision_context(&self) -> &KindShape {
        &self.decision.shape
    }

    pub fn value_context(&self) -> &KindShape {
        &self.value_context.shape
    }

    /// The width of the numeric and categorical columns of the candidate table (the largest of all the
    /// types; each type reads the first ones it declares).
    pub fn candidate_widths(&self) -> (usize, usize) {
        (self.candidate_numeric, self.candidate_categorical)
    }

    /// The digests of the two tensor schemas the model was trained with (they go in `meta.json`).
    pub fn schema_digests(&self) -> (&str, &str) {
        (&self.decision_digest, &self.value_digest)
    }

    /// The model's digest (the `manifest.json` one).
    pub fn model_digest(&self) -> &str {
        &self.model_digest
    }

    /// With `true`, the computation does not use the AVX2 instructions even if the CPU has them: it is the path of
    /// the other processors (Mac, Pi), to check and measure here. The result is the same.
    pub fn set_portable(&mut self, portable: bool) {
        self.portable = portable;
    }

    /// How many bytes the weights occupy in memory (the embedding tables were already folded into the
    /// first layer, so it is a little different from the file).
    pub fn weight_bytes(&self) -> usize {
        let lin = |l: &Linear| l.wt.len() + l.bias.len();
        let enc = |e: &Encoder| {
            e.base.len()
                + e.w_num.len()
                + e.w_valid.len()
                + e.cat.iter().map(Vec::len).sum::<usize>()
                + lin(&e.second)
        };
        let n = self.tokens.iter().map(enc).sum::<usize>()
            + self.edges.iter().map(enc).sum::<usize>()
            + self.candidates.iter().map(enc).sum::<usize>()
            + enc(&self.decision)
            + enc(&self.value_context)
            + self
                .layers
                .iter()
                .map(|l| {
                    l.messages
                        .iter()
                        .map(|m| {
                            m.w_src.len()
                                + m.w_dst.len()
                                + m.w_edge.len()
                                + m.b1.len()
                                + lin(&m.second)
                        })
                        .sum::<usize>()
                        + l.updates
                            .iter()
                            .map(|u| u.w_val.len() + u.w_agg.len() + u.bias.len())
                            .sum::<usize>()
                })
                .sum::<usize>()
            + lin(&self.state1)
            + lin(&self.state2)
            + self.pol_cand.len()
            + self.pol_target.len()
            + self.pol_valid.len()
            + self.pol_state.len()
            + self.pol_bias.len()
            + self.pol_out.len()
            + lin(&self.val1)
            + self.val_out.len()
            + 2;
        n * 4
    }
}

/// The records of a type: `rows` rows, in row order. The widths come from the network
/// (`KindShape::numeric` and the number of categorical columns); `numeric` and `valid` have
/// `rows × numeric width`, `categorical` has `rows × categorical columns`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub rows: usize,
    pub numeric: Vec<f32>,
    pub valid: Vec<bool>,
    pub categorical: Vec<u32>,
}

impl Table {
    pub fn clear(&mut self) {
        self.rows = 0;
        self.numeric.clear();
        self.valid.clear();
        self.categorical.clear();
    }
}

/// The edges of a type: each one's columns (if the type has them) and the endpoints. `source` and
/// `target` are rows of the table of piece type `source_kind`/`target_kind` (the schema's
/// index). An edge with an endpoint outside the position does not count, as in Python.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edges {
    pub table: Table,
    pub source: Vec<u32>,
    pub target: Vec<u32>,
    pub source_kind: Vec<u8>,
    pub target_kind: Vec<u8>,
}

impl Edges {
    pub fn clear(&mut self) {
        self.table.clear();
        self.source.clear();
        self.target.clear();
        self.source_kind.clear();
        self.target_kind.clear();
    }
}

/// The decision's candidates (move head), in the engine's order. The table has the **maximum**
/// numeric and categorical width (`Net::candidate_widths`); `kind` is the type index and
/// `target` the piece the candidate refers to (its first reference), if any.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidates {
    pub table: Table,
    pub kind: Vec<u8>,
    pub target: Vec<Option<(u8, u32)>>,
}

impl Candidates {
    pub fn clear(&mut self) {
        self.table.clear();
        self.kind.clear();
        self.target.clear();
    }
}

/// A translated position, ready for the network. The vectors keep their capacity between positions:
/// `clear` and filling again does not allocate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Position {
    /// One per piece type, in the order of `Net::tokens`.
    pub tokens: Vec<Table>,
    /// One per edge type, in the order of `Net::relationships`.
    pub edges: Vec<Edges>,
    /// One row: the decision's context (for `policy`) or the value's (for `value`).
    pub context: Table,
    /// Only for `policy`.
    pub candidates: Candidates,
}

impl Position {
    /// An empty position with a table for each of the network's types.
    pub fn new(net: &Net) -> Self {
        Self {
            tokens: vec![Table::default(); net.tokens.len()],
            edges: vec![Edges::default(); net.edges.len()],
            context: Table::default(),
            candidates: Candidates::default(),
        }
    }

    pub fn clear(&mut self) {
        self.tokens.iter_mut().for_each(Table::clear);
        self.edges.iter_mut().for_each(Edges::clear);
        self.context.clear();
        self.candidates.clear();
    }

    /// Reads a row of the `.npz` (the output of `record::split_rows`, without padding) as a position: the
    /// context is `d/*` (move head) or `v/*` (value), and the candidates, `c/*`. It is the bridge
    /// between the training tensors and the network, for the check tests.
    pub fn from_row(net: &Net, row: &Row, policy: bool) -> Result<Self, NetError> {
        let get = |k: &str| {
            row.iter()
                .find(|(n, _)| n == k)
                .map(|(_, a)| a)
                .ok_or_else(|| NetError::Input(format!("the row has no {k}")))
        };
        let table = |prefix: &str, masked: bool| -> Result<Table, NetError> {
            let rows = get(&format!("{prefix}/mask"))?;
            let bad = |e: crate::npz::NpzError| NetError::Input(format!("{prefix}: {e}"));
            let mask = rows.bools().map_err(bad)?;
            if masked && mask.iter().any(|&m| !m) {
                return input_err(format!("{prefix}: row with padding (use split_rows)"));
            }
            let categorical = get(&format!("{prefix}/categorical"))?
                .i64s()
                .map_err(bad)?
                .iter()
                .map(|&v| u32::try_from(v).unwrap_or(u32::MAX))
                .collect();
            Ok(Table {
                rows: mask.len(),
                numeric: get(&format!("{prefix}/numeric"))?
                    .f32s()
                    .map_err(bad)?
                    .to_vec(),
                valid: get(&format!("{prefix}/numeric_valid"))?
                    .bools()
                    .map_err(bad)?
                    .to_vec(),
                categorical,
            })
        };
        let bad = |e: crate::npz::NpzError| NetError::Input(e.to_string());
        let mut pos = Self::new(net);
        for (k, shape) in net.tokens().enumerate() {
            pos.tokens[k] = table(&format!("t/{}", shape.name), true)?;
        }
        for (k, shape) in net.relationships().enumerate() {
            let prefix = format!("r/{}", shape.name);
            let ints = |name: &str| -> Result<Vec<i64>, NetError> {
                Ok(get(&format!("{prefix}/{name}"))?
                    .i64s()
                    .map_err(bad)?
                    .to_vec())
            };
            let index = |v: Vec<i64>| -> Vec<u32> {
                v.into_iter()
                    .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
                    .collect()
            };
            let kind = |v: Vec<i64>| -> Vec<u8> {
                v.into_iter()
                    .map(|i| u8::try_from(i).unwrap_or(u8::MAX))
                    .collect()
            };
            pos.edges[k] = Edges {
                table: table(&prefix, true)?,
                source: index(ints("source_indices")?),
                target: index(ints("target_indices")?),
                source_kind: kind(ints("source_kind_indices")?),
                target_kind: kind(ints("target_kind_indices")?),
            };
        }
        pos.context = table(if policy { "d" } else { "v" }, true)?;
        if policy {
            let mut c = Candidates {
                table: table("c", true)?,
                ..Candidates::default()
            };
            let ints = |name: &str| -> Result<&[i64], NetError> {
                get(&format!("c/{name}"))?.i64s().map_err(bad)
            };
            let (kinds, idx, tkind) = (
                ints("kind_indices")?,
                ints("target_indices")?,
                ints("target_kind_indices")?,
            );
            let valid = get("c/target_valid")?.bools().map_err(bad)?;
            for i in 0..c.table.rows {
                c.kind.push(u8::try_from(kinds[i]).unwrap_or(u8::MAX));
                c.target.push(if valid[i] {
                    Some((
                        u8::try_from(tkind[i]).unwrap_or(u8::MAX),
                        u32::try_from(idx[i]).unwrap_or(u32::MAX),
                    ))
                } else {
                    None
                });
            }
            pos.candidates = c;
        }
        Ok(pos)
    }
}

pub use forward::Scratch;
