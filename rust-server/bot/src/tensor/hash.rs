//! The text hash of the `hashed` columns (Python's `TensorFeatureSchema._hashed_string`): a
//! text becomes a vector of `dimension` positions with the character n-grams, each one by a
//! 16-byte BLAKE2b over the canonical JSON `[space, [[kind, symbol], ...]]`.
//!
//! Recipe (schema version 1): the symbols are `START`, one per Unicode character and `END`; for
//! each size `n` from `min_n` to `max_n` and each window of `n` symbols, the index comes from the first 8
//! bytes of the digest (big-endian) modulo `dimension` and the sign from the low-order bit of the 9th byte; the
//! vector is divided by the L2 norm in `f64` and becomes `f32`.
//!
//! No allocation per known text: the result goes to a bounded cache (`MAX_CACHED`); a new text
//! uses the `Scratch` buffers, which stay between calls.

use super::blake2b::blake2b;
use super::schema::{FxMap, HashedCol, SchemaError, schema_err};

/// How many distinct texts a cache keeps (the game's action and option ids are a few hundred;
/// past that, the text is computed again each time, without growing).
pub const MAX_CACHED: usize = 4096;

/// The computation's buffers: each symbol's JSON and each window's payload.
#[derive(Default)]
pub struct Scratch {
    symbols: Vec<u8>,
    ends: Vec<usize>,
    payload: Vec<u8>,
    counts: Vec<i32>,
    /// The card-numbering working text (`card_refs`): reused at each translation.
    pub(super) text: String,
}

/// A cache of vectors per text, for one column.
#[derive(Default)]
pub struct HashCache {
    map: FxMap<Box<str>, Box<[f32]>>,
}

impl HashCache {
    /// The text's vector: from the cache, or computed now (and stored while there is room).
    pub fn vector<'a>(
        &'a mut self,
        col: &HashedCol,
        text: &str,
        scratch: &mut Scratch,
        tmp: &'a mut Vec<f32>,
    ) -> Result<&'a [f32], SchemaError> {
        if self.map.contains_key(text) {
            return Ok(&self.map[text]);
        }
        tmp.clear();
        tmp.resize(col.dimension, 0.0);
        hash_text(col, text, scratch, tmp)?;
        if self.map.len() < MAX_CACHED {
            let slot = self
                .map
                .entry(text.into())
                .or_insert_with(|| tmp.as_slice().into());
            Ok(slot)
        } else {
            Ok(tmp)
        }
    }
}

fn push_symbol(buf: &mut Vec<u8>, kind: &str, text: &str) {
    buf.extend_from_slice(b"[\"");
    buf.extend_from_slice(kind.as_bytes());
    buf.extend_from_slice(b"\",\"");
    for c in text.chars() {
        match c {
            '"' => buf.extend_from_slice(b"\\\""),
            '\\' => buf.extend_from_slice(b"\\\\"),
            '\n' => buf.extend_from_slice(b"\\n"),
            '\r' => buf.extend_from_slice(b"\\r"),
            '\t' => buf.extend_from_slice(b"\\t"),
            '\u{8}' => buf.extend_from_slice(b"\\b"),
            '\u{c}' => buf.extend_from_slice(b"\\f"),
            c if (c as u32) < 0x20 => {
                buf.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes());
            }
            c => {
                let mut utf8 = [0u8; 4];
                buf.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
            }
        }
    }
    buf.extend_from_slice(b"\"],");
}

/// The (normalized) vector of `text` for column `col`, in `out` (`col.dimension` positions).
pub fn hash_text(
    col: &HashedCol,
    text: &str,
    scratch: &mut Scratch,
    out: &mut [f32],
) -> Result<(), SchemaError> {
    if text.is_empty() {
        return schema_err(format!("{}: empty text has no hash", col.source));
    }
    debug_assert_eq!(out.len(), col.dimension);
    let Scratch {
        symbols,
        ends,
        payload,
        counts,
        text: _,
    } = scratch;
    symbols.clear();
    ends.clear();
    ends.push(0);
    push_symbol(symbols, "BOUNDARY", "START");
    ends.push(symbols.len());
    let mut char_buf = [0u8; 4];
    for c in text.chars() {
        push_symbol(symbols, "CHARACTER", c.encode_utf8(&mut char_buf));
        ends.push(symbols.len());
    }
    push_symbol(symbols, "BOUNDARY", "END");
    ends.push(symbols.len());
    let total = ends.len() - 1;
    counts.clear();
    counts.resize(col.dimension, 0);
    let namespace = col.namespace.name();
    for size in col.min_n..=col.max_n {
        if size > total {
            break;
        }
        for start in 0..=(total - size) {
            payload.clear();
            payload.extend_from_slice(b"[\"");
            payload.extend_from_slice(namespace.as_bytes());
            payload.extend_from_slice(b"\",[");
            // The window's last symbol loses the comma that follows.
            payload.extend_from_slice(&symbols[ends[start]..ends[start + size] - 1]);
            payload.extend_from_slice(b"]]");
            let digest = blake2b(payload, 16);
            let mut head = [0u8; 8];
            head.copy_from_slice(&digest[..8]);
            let index = (u64::from_be_bytes(head) % col.dimension as u64) as usize;
            counts[index] += if digest[8] & 1 == 1 { 1 } else { -1 };
        }
    }
    let norm = counts
        .iter()
        .map(|&c| f64::from(c) * f64::from(c))
        .sum::<f64>()
        .sqrt();
    if norm == 0.0 {
        return schema_err(format!("{}: the text produced an empty vector", col.source));
    }
    for (slot, &c) in out.iter_mut().zip(counts.iter()) {
        *slot = (f64::from(c) / norm) as f32;
    }
    Ok(())
}
