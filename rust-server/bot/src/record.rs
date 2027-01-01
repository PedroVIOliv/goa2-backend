//! The recording of a game for training (B6): `policy-NNNNN.npz`, `value-NNNNN.npz` and `meta.json`.
//!
//! Reference: `NpzGameRecorder` in `automata/training/native_npz.py` and the production generator's
//! `meta.json` (`gen1_selfplay_npz.py`, `native_generation.py`). Training (`train_gen1_npz.py`)
//! reads only the tensors and, from `meta.json`, `format`, the two schema digests, `winner` and the
//! row and chunk counts.
//!
//! A row is the list of tensors of a position, with the first dimension 1 (`[1, R, ...]`; the
//! single-dimension ones, `[1]`), in the order of the Python generator's keys. The recorder gathers up to
//! `CHUNK_ROWS` (64) rows per type, pads up to the largest `R` of each key (-1 in the index
//! fields, 0 in the rest) and writes the chunk. **Memory:** at most `2 × CHUNK_ROWS` rows of up to
//! `MAX_ROW_BYTES` stay in memory, and each chunk goes out key by key (the extra peak is one stacked
//! tensor, a few MB); the folder only appears (renamed) with the game finished.

use crate::npz::{Array, Data, NpzError, ZipWriter, read_npz};
use serde::Serialize;
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Rows per chunk. Do not change: each chunk weighs the same in a training step.
pub const CHUNK_ROWS: usize = 64;
/// The cap of a row in memory (a 3×3 position has about 230 KB). Above that it is a defect of
/// whoever translated the position, and the recording refuses instead of growing.
pub const MAX_ROW_BYTES: usize = 1 << 20;
/// O `format` do `meta.json`.
pub const FORMAT: &str = "goa2-gen1-npz-v1";

/// The fields that hold indices: their padding is -1 (Python's `_INDEX_FIELDS`).
const INDEX_FIELDS: [&str; 7] = [
    "references",
    "reference_kind_indices",
    "source_indices",
    "target_indices",
    "source_kind_indices",
    "target_kind_indices",
    "kind_indices",
];

/// A row: the tensors of a position, in the order of the keys.
pub type Row = Vec<(String, Array)>;

/// Which of the two heads the row feeds.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// `policy-NNNNN.npz`: one row per decision, with the target `policy_targets`.
    Policy,
    /// `value-NNNNN.npz`: one row per stable boundary and per spectator, with `red`.
    Value,
}

impl Head {
    fn name(self) -> &'static str {
        match self {
            Head::Policy => "policy",
            Head::Value => "value",
        }
    }
}

/// The end of the game, as Python's `record_outcome` receives it.
#[derive(Clone, Debug)]
pub struct Finish<'a> {
    /// `"RED"` or `"BLUE"`. The generator only publishes a game with a winner (`None` is for whoever records
    /// a cut game, like B0's material).
    pub winner: Option<&'a str>,
    pub rounds: u32,
    /// The game's identity (`game`, with `game_id` inside): the Rust generator's own text.
    pub game: Value,
    /// Keys that go after the counts and the digests (B0's material `partial`).
    pub trailing: Vec<(String, Value)>,
}

/// Records a game. On any exit without `finish` the hidden folder is deleted.
pub struct GameRecorder {
    target: PathBuf,
    pending: PathBuf,
    meta: Vec<(String, Value)>,
    digests: (String, String),
    rows: [Vec<Row>; 2],
    counts: [usize; 2],
    chunks: [usize; 2],
    boundaries: usize,
    done: bool,
}

impl GameRecorder {
    /// `directory` must not exist. `meta` are the keys that come before `format` (`red`, `blue`,
    /// `split`, `world_seed`, `agent`, `moves`...), in order; `digests` are those of the two schemas
    /// (`decision_schema_digest`, `value_schema_digest`, which the network file carries).
    pub fn new(
        directory: &Path,
        meta: Vec<(String, Value)>,
        digests: (String, String),
    ) -> Result<Self, NpzError> {
        if directory.exists() {
            return Err(NpzError::Format(format!(
                "the game already exists: {}",
                directory.display()
            )));
        }
        let (Some(parent), Some(name)) = (directory.parent(), directory.file_name()) else {
            return Err(NpzError::Format("folder without a name".into()));
        };
        fs::create_dir_all(parent)?;
        let mut pending = None;
        for n in 0..1000 {
            let candidate = parent.join(format!(
                ".{}.{}-{n}",
                name.to_string_lossy(),
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    pending = Some(candidate);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let Some(pending) = pending else {
            return Err(NpzError::Format(
                "no free name for the hidden folder".into(),
            ));
        };
        Ok(Self {
            target: directory.to_path_buf(),
            pending,
            meta,
            digests,
            rows: [
                Vec::with_capacity(CHUNK_ROWS),
                Vec::with_capacity(CHUNK_ROWS),
            ],
            counts: [0; 2],
            chunks: [0; 2],
            boundaries: 0,
            done: false,
        })
    }

    /// One more `meta.json` key (before `format`), like Python's `add_meta`.
    pub fn add_meta(&mut self, key: &str, value: Value) {
        match self.meta.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.meta.push((key.to_string(), value)),
        }
    }

    /// A stable boundary (`meta.json`'s `boundaries`); its rows enter through `push`.
    pub fn boundary(&mut self) {
        self.boundaries += 1;
    }

    /// Stores a row; on reaching 64, writes the chunk.
    pub fn push(&mut self, head: Head, row: Row) -> Result<(), NpzError> {
        let mut bytes = 0;
        for (key, array) in &row {
            if array.has_non_finite() {
                return Err(NpzError::Format(format!(
                    "tensor {key} with a non-finite value ({})",
                    head.name()
                )));
            }
            bytes += array.bytes();
        }
        if bytes > MAX_ROW_BYTES {
            return Err(NpzError::Format(format!(
                "row of {bytes} bytes exceeds the cap of {MAX_ROW_BYTES}"
            )));
        }
        let h = head as usize;
        self.rows[h].push(row);
        self.counts[h] += 1;
        if self.rows[h].len() >= CHUNK_ROWS {
            self.flush(head)?;
        }
        Ok(())
    }

    /// What is waiting to become a chunk (for the memory-cap test).
    pub fn pending_rows(&self) -> usize {
        self.rows[0].len() + self.rows[1].len()
    }

    /// Writes what is left, writes the `meta.json` and publishes the folder (renames the hidden one).
    pub fn finish(mut self, fin: Finish<'_>) -> Result<(), NpzError> {
        self.flush(Head::Policy)?;
        self.flush(Head::Value)?;
        let mut meta = Map::new();
        for (k, v) in &self.meta {
            meta.insert(k.clone(), v.clone());
        }
        let game_id = fin.game.get("game_id").cloned().unwrap_or(Value::Null);
        for (k, v) in [
            ("format", Value::from(FORMAT)),
            ("game_id", game_id),
            ("game", fin.game),
            ("winner", fin.winner.map_or(Value::Null, Value::from)),
            ("rounds", Value::from(fin.rounds)),
            ("policy_rows", Value::from(self.counts[0])),
            ("value_rows", Value::from(self.counts[1])),
            ("policy_chunks", Value::from(self.chunks[0])),
            ("value_chunks", Value::from(self.chunks[1])),
            ("boundaries", Value::from(self.boundaries)),
            (
                "decision_schema_digest",
                Value::from(self.digests.0.as_str()),
            ),
            ("value_schema_digest", Value::from(self.digests.1.as_str())),
        ] {
            meta.insert(k.to_string(), v);
        }
        for (k, v) in fin.trailing {
            meta.insert(k, v);
        }
        // Python's `json.dumps(meta, indent=1)`: one space per level.
        let mut text = Vec::new();
        let mut ser = serde_json::Serializer::with_formatter(
            &mut text,
            serde_json::ser::PrettyFormatter::with_indent(b" "),
        );
        Value::Object(meta)
            .serialize(&mut ser)
            .map_err(|e| NpzError::Format(e.to_string()))?;
        fs::write(self.pending.join("meta.json"), text)?;
        fs::rename(&self.pending, &self.target)?;
        self.done = true;
        Ok(())
    }

    fn flush(&mut self, head: Head) -> Result<(), NpzError> {
        let h = head as usize;
        if self.rows[h].is_empty() {
            return Ok(());
        }
        let path = self
            .pending
            .join(format!("{}-{:05}.npz", head.name(), self.chunks[h]));
        let mut zip = ZipWriter::new(BufWriter::new(File::create(path)?));
        let rows = &self.rows[h];
        for position in 0..rows[0].len() {
            let key = &rows[0][position].0;
            let stacked = stack(key, rows, position)?;
            zip.add(&format!("{key}.npy"), &stacked.to_npy())?;
        }
        zip.finish()?.flush()?;
        self.chunks[h] += 1;
        self.rows[h].clear();
        Ok(())
    }
}

impl Drop for GameRecorder {
    fn drop(&mut self) {
        if !self.done {
            // Only the hidden folder that this recorder created.
            let _ = fs::remove_dir_all(&self.pending);
        }
    }
}

/// Python's `stack_rows` for a key: the rows stacked in the first dimension, the second
/// padded up to the largest (-1 in the index fields, 0 in the rest); the single-dimension ones, joined.
fn stack(key: &str, rows: &[Row], position: usize) -> Result<Array, NpzError> {
    let mut parts = Vec::with_capacity(rows.len());
    for row in rows {
        match row.get(position) {
            Some((k, array)) if k == key => parts.push(array),
            _ => {
                return Err(NpzError::Format(format!(
                    "the chunk's rows do not have the same keys ({key})"
                )));
            }
        }
    }
    let first = &parts[0].shape;
    let same_kind =
        |a: &Array| std::mem::discriminant(&a.data) == std::mem::discriminant(&parts[0].data);
    if parts
        .iter()
        .any(|a| a.shape.len() != first.len() || !same_kind(a))
    {
        return Err(NpzError::Format(format!(
            "{key}: the rows differ in type or number of dimensions"
        )));
    }
    if first.len() <= 1 {
        let total: usize = parts.iter().map(|a| a.len()).sum();
        let data = match &parts[0].data {
            Data::F32(_) => Data::F32(collect(&parts, total, |d| match d {
                Data::F32(v) => Some(v),
                _ => None,
            })),
            Data::I64(_) => Data::I64(collect(&parts, total, |d| match d {
                Data::I64(v) => Some(v),
                _ => None,
            })),
            Data::Bool(_) => Data::Bool(collect(&parts, total, |d| match d {
                Data::Bool(v) => Some(v),
                _ => None,
            })),
        };
        return Array::new(vec![total], data);
    }
    let rest = &first[2..];
    if parts.iter().any(|a| &a.shape[2..] != rest) {
        return Err(NpzError::Format(format!(
            "{key}: the rows differ in the last dimensions"
        )));
    }
    let size = parts.iter().map(|a| a.shape[1]).max().unwrap_or(0);
    let batch: usize = parts.iter().map(|a| a.shape[0]).sum();
    let inner: usize = rest.iter().product();
    let index = INDEX_FIELDS.contains(&key.rsplit('/').next().unwrap_or(key));
    let shape = [vec![batch, size], rest.to_vec()].concat();
    let data = match &parts[0].data {
        Data::F32(_) => Data::F32(pad(
            &parts,
            batch * size * inner,
            size * inner,
            0.0,
            |d| match d {
                Data::F32(v) => Some(v),
                _ => None,
            },
        )),
        Data::I64(_) => Data::I64(pad(
            &parts,
            batch * size * inner,
            size * inner,
            if index { -1 } else { 0 },
            |d| match d {
                Data::I64(v) => Some(v),
                _ => None,
            },
        )),
        Data::Bool(_) => Data::Bool(pad(
            &parts,
            batch * size * inner,
            size * inner,
            false,
            |d| match d {
                Data::Bool(v) => Some(v),
                _ => None,
            },
        )),
    };
    Array::new(shape, data)
}

fn collect<T: Copy>(parts: &[&Array], total: usize, get: fn(&Data) -> Option<&Vec<T>>) -> Vec<T> {
    let mut out = Vec::with_capacity(total);
    for p in parts {
        out.extend_from_slice(get(&p.data).map_or(&[][..], |v| v));
    }
    out
}

/// Copies each row to its place in a grid of `stride` elements per item, filling the rest.
fn pad<T: Copy>(
    parts: &[&Array],
    total: usize,
    stride: usize,
    fill: T,
    get: fn(&Data) -> Option<&Vec<T>>,
) -> Vec<T> {
    let mut out = vec![fill; total];
    let mut at = 0;
    for p in parts {
        let src: &[T] = get(&p.data).map_or(&[][..], |v| v);
        let d0 = p.shape[0];
        let per_item = src.len().checked_div(d0).unwrap_or(0);
        for j in 0..d0 {
            out[(at + j) * stride..][..per_item].copy_from_slice(&src[j * per_item..][..per_item]);
        }
        at += d0;
    }
    out
}

/// The inverse of stacking, to read a chunk row by row: cuts each tensor in the first
/// dimension and removes the second's padding by the row's mask (`<group>/mask`; `policy_targets`
/// uses `c/mask`; `red` is single-dimension and goes whole). The mask is a prefix (the padding only
/// comes at the end).
pub fn split_rows(arrays: &[(String, Array)]) -> Result<Vec<Row>, NpzError> {
    let find = |k: &str| arrays.iter().find(|(name, _)| name == k).map(|(_, a)| a);
    let Some(n) = arrays.first().and_then(|(_, a)| a.shape.first().copied()) else {
        return Ok(Vec::new());
    };
    let mut rows: Vec<Row> = (0..n).map(|_| Vec::with_capacity(arrays.len())).collect();
    for (key, array) in arrays {
        if array.shape.first() != Some(&n) {
            return Err(NpzError::Format(format!(
                "{key}: first dimension differs from the others"
            )));
        }
        let group = if key == "policy_targets" {
            Some("c".to_string())
        } else {
            key.rsplit_once('/').map(|(g, _)| g.to_string())
        };
        let mask = match (&group, array.shape.len()) {
            (Some(g), d) if d >= 2 => find(&format!("{g}/mask")),
            _ => None,
        };
        let per_item: usize = array.shape.iter().skip(1).product();
        let rest: usize = array.shape.iter().skip(2).product();
        for (i, row) in rows.iter_mut().enumerate() {
            let size = match (mask, array.shape.len()) {
                (Some(m), _) => m.bools()?[i * array.shape[1]..][..array.shape[1]]
                    .iter()
                    .filter(|&&b| b)
                    .count(),
                (None, d) if d >= 2 => array.shape[1],
                _ => 0,
            };
            let (shape, lo, len) = if array.shape.len() >= 2 {
                let shape = [vec![1, size], array.shape[2..].to_vec()].concat();
                (shape, i * per_item, size * rest)
            } else {
                (vec![1], i, 1)
            };
            let data = match &array.data {
                Data::F32(v) => Data::F32(v[lo..lo + len].to_vec()),
                Data::I64(v) => Data::I64(v[lo..lo + len].to_vec()),
                Data::Bool(v) => Data::Bool(v[lo..lo + len].to_vec()),
            };
            row.push((key.clone(), Array::new(shape, data)?));
        }
    }
    Ok(rows)
}

/// Reads a recorded game (by Python or by this recorder) and records it again with the
/// `GameRecorder`: the rows come back without the padding, the chunks of 64 and the padding are redone
/// and the `meta.json` comes out with the same keys, in the same order. It is the round trip that the test and
/// `examples/regravar_npz.rs` check. Returns the number of rows. So that `meta.json`'s decimals
/// do not lose 1 ULP, whoever calls builds `serde_json` with `float_roundtrip` (the
/// test and the example do, through the `dev-dependencies`).
pub fn rewrite_game(src: &Path, dst: &Path) -> Result<usize, NpzError> {
    let bad = |m: &str| NpzError::Format(format!("{}: {m}", src.display()));
    let meta: Value = serde_json::from_str(&fs::read_to_string(src.join("meta.json"))?)
        .map_err(|e| bad(&e.to_string()))?;
    let object = meta
        .as_object()
        .ok_or_else(|| bad("meta.json is not an object"))?;
    let text = |k: &str| {
        object
            .get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| bad(&format!("no {k}")))
    };
    let count = |k: &str| {
        object
            .get(k)
            .and_then(Value::as_u64)
            .ok_or_else(|| bad(&format!("no {k}")))
    };
    let position = |k: &str| {
        object
            .keys()
            .position(|x| x == k)
            .ok_or_else(|| bad(&format!("no {k}")))
    };
    let take = |from: usize, to: usize| -> Vec<(String, Value)> {
        object
            .iter()
            .skip(from)
            .take(to.saturating_sub(from))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    let digests = (
        text("decision_schema_digest")?.to_string(),
        text("value_schema_digest")?.to_string(),
    );
    let mut rec = GameRecorder::new(dst, take(0, position("format")?), digests)?;
    for _ in 0..count("boundaries")? {
        rec.boundary();
    }
    let mut rows = 0;
    for (head, prefix) in [(Head::Policy, "policy"), (Head::Value, "value")] {
        for i in 0..count(&format!("{prefix}_chunks"))? {
            let bytes = fs::read(src.join(format!("{prefix}-{i:05}.npz")))?;
            for row in split_rows(&read_npz(&bytes)?)? {
                rec.push(head, row)?;
                rows += 1;
            }
        }
    }
    rec.finish(Finish {
        winner: object.get("winner").and_then(Value::as_str),
        rounds: u32::try_from(count("rounds")?).map_err(|_| bad("rounds"))?,
        game: object.get("game").cloned().unwrap_or(Value::Null),
        trailing: take(position("value_schema_digest")? + 1, object.len()),
    })?;
    Ok(rows)
}
