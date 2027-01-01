//! The weights file (`goa2-net-v1`, written by `tools/conferencia/bot/exportar_rede.py`) and the
//! assembly of the network from it.
//!
//! The file: `GOA2NET1`, the header size (`u32` little-endian), the JSON header and the
//! block of little-endian `f32` (one tensor after another, each one's offset in the
//! header). The loader **refuses** what it does not know: a different format or architecture, a block
//! with a wrong CRC or size, a tensor that is missing, extra or with a shape different from what the
//! architecture asks for. There is no `unsafe` nor `panic` on data from the file.

use super::{Encoder, KindShape, Layer, Linear, Message, Net, NetError, Update, file_err};
use flate2::Crc;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const MAGIC: &[u8; 8] = b"GOA2NET1";
const FORMAT: &str = "goa2-net-v1";
const ARCHITECTURE: &str = "goa2-gen1-policy-stable-value-v1";
/// Cap for what the header may declare (width, layers, types): a defense against a corrupted file,
/// which must not be able to ask for unbounded memory.
const MAX_WIDTH: usize = 4096;
const MAX_KINDS: usize = 64;
const MAX_LAYERS: usize = 16;
const MAX_VOCAB: usize = 1 << 20;

/// Where the weights came from (the header's `source`): what the test checks against the manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub model_id: String,
    pub model_digest: String,
    pub weights_pt_sha256: String,
    pub weights_pt_length: u64,
}

/// The block's tensors, handed over one by one with the shape checked and counted as used.
struct Tensors<'a> {
    blob: &'a [u8],
    index: HashMap<String, (Vec<usize>, usize)>,
    used: usize,
}

impl Tensors<'_> {
    fn take(&mut self, name: &str, shape: &[usize]) -> Result<Vec<f32>, NetError> {
        let Some((have, offset)) = self.index.get(name) else {
            return file_err(format!("missing tensor {name}"));
        };
        if have != shape {
            return file_err(format!(
                "{name}: shape {have:?}, the architecture needs {shape:?}"
            ));
        }
        let n: usize = shape.iter().product();
        let Some(bytes) = self.blob.get(*offset..).and_then(|b| b.get(..n * 4)) else {
            return file_err(format!("{name}: outside the block"));
        };
        self.used += 1;
        let values: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        // A non-finite weight would contaminate every output (and the kernel does not skip a zero input).
        if values.iter().any(|w| !w.is_finite()) {
            return file_err(format!("{name}: non-finite weight"));
        }
        Ok(values)
    }

    /// A PyTorch linear layer `[output, input]`, transposed to `input × output`.
    fn linear(&mut self, prefix: &str, input: usize, output: usize) -> Result<Linear, NetError> {
        let w = self.take(&format!("{prefix}.weight"), &[output, input])?;
        let bias = self.take(&format!("{prefix}.bias"), &[output])?;
        Ok(Linear {
            wt: transpose(&w, output, input, 0, input),
            bias,
        })
    }
}

/// The columns `from..from+cols` of `w` (`rows × stride`), transposed: `cols × rows`.
fn transpose(w: &[f32], rows: usize, stride: usize, from: usize, cols: usize) -> Vec<f32> {
    let mut out = vec![0.0; cols * rows];
    for o in 0..rows {
        for i in 0..cols {
            out[i * rows + o] = w[o * stride + from + i];
        }
    }
    out
}

fn get<'a>(v: &'a Value, key: &str) -> Result<&'a Value, NetError> {
    v.get(key)
        .map_or_else(|| file_err(format!("header without {key}")), Ok)
}

fn text(v: &Value, key: &str) -> Result<String, NetError> {
    get(v, key)?
        .as_str()
        .map(str::to_string)
        .map_or_else(|| file_err(format!("{key} is not text")), Ok)
}

fn number(v: &Value, key: &str, max: usize) -> Result<usize, NetError> {
    match get(v, key)?.as_u64().map(usize::try_from) {
        Some(Ok(n)) if n <= max => Ok(n),
        _ => file_err(format!("{key} outside the range 0..={max}")),
    }
}

fn numbers(v: &Value, key: &str, max: usize) -> Result<Vec<usize>, NetError> {
    let Some(list) = get(v, key)?.as_array() else {
        return file_err(format!("{key} is not a list"));
    };
    list.iter()
        .map(|n| match n.as_u64().map(usize::try_from) {
            Some(Ok(n)) if n <= max => Ok(n),
            _ => file_err(format!("{key}: value outside the range")),
        })
        .collect()
}

fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, NetError> {
    match get(v, key)?.as_array() {
        Some(l) if l.len() <= MAX_KINDS => Ok(l),
        _ => file_err(format!("{key}: invalid list")),
    }
}

/// A `_RecordEncoder`: opens the first layer into columns and folds each embedding into it.
fn encoder(
    t: &mut Tensors<'_>,
    prefix: &str,
    name: &str,
    desc: &Value,
    width: usize,
) -> Result<Encoder, NetError> {
    let shape = KindShape {
        name: name.to_string(),
        numeric: number(desc, "numeric", MAX_WIDTH)?,
        vocab: numbers(desc, "vocab", MAX_VOCAB)?,
    };
    let emb = numbers(desc, "embedding", MAX_WIDTH)?;
    if emb.len() != shape.vocab.len() || number(desc, "width", MAX_WIDTH)? != width {
        return file_err(format!("{prefix}: inconsistent record description"));
    }
    let (nw, h) = (shape.numeric, width);
    let input = 1 + 2 * nw + emb.iter().sum::<usize>();
    if number(desc, "input", 1 << 20)? != input {
        return file_err(format!("{prefix}: inconsistent input width"));
    }
    let w1 = t.take(&format!("{prefix}.network.0.weight"), &[h, input])?;
    let b1 = t.take(&format!("{prefix}.network.0.bias"), &[h])?;
    let second = t.linear(&format!("{prefix}.network.3"), h, h)?;
    let base = (0..h).map(|o| w1[o * input] + b1[o]).collect();
    let mut cat = Vec::with_capacity(emb.len());
    let mut offset = 1 + 2 * nw;
    for (f, (&vocab, &e)) in shape.vocab.iter().zip(&emb).enumerate() {
        let table = t.take(&format!("{prefix}.embeddings.{f}.weight"), &[vocab, e])?;
        let mut folded = vec![0.0; vocab * h];
        for v in 0..vocab {
            for o in 0..h {
                let sum: f64 = (0..e)
                    .map(|k| f64::from(w1[o * input + offset + k]) * f64::from(table[v * e + k]))
                    .sum();
                folded[v * h + o] = sum as f32;
            }
        }
        cat.push(folded);
        offset += e;
    }
    Ok(Encoder {
        w_num: transpose(&w1, h, input, 1, nw),
        w_valid: transpose(&w1, h, input, 1 + nw, nw),
        shape,
        width,
        base,
        cat,
        second,
    })
}

impl Net {
    /// Reads the weights file.
    pub fn load(path: &Path) -> Result<Net, NetError> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    /// Builds the network from the bytes of a `goa2-net-v1` file.
    pub fn from_bytes(bytes: &[u8]) -> Result<Net, NetError> {
        if bytes.len() < 12 || &bytes[..8] != MAGIC {
            return file_err("not a goa2-net file");
        }
        let hlen = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        let (Some(head), Some(blob)) = (bytes.get(12..12 + hlen), bytes.get(12 + hlen..)) else {
            return file_err("truncated header");
        };
        let header: Value =
            serde_json::from_slice(head).map_err(|e| NetError::File(format!("header: {e}")))?;
        if text(&header, "format")? != FORMAT {
            return file_err("unknown format");
        }
        let arch = get(&header, "architecture")?;
        if text(arch, "id")? != ARCHITECTURE || number(arch, "version", 1 << 16)? != 1 {
            return file_err("unknown architecture (Rust implements v1)");
        }
        let (tw, sw, cw) = (
            number(arch, "token_width", MAX_WIDTH)?,
            number(arch, "state_width", MAX_WIDTH)?,
            number(arch, "candidate_width", MAX_WIDTH)?,
        );
        let layers = number(arch, "message_passing_layers", MAX_LAYERS)?;
        if tw == 0 || sw == 0 || cw == 0 {
            return file_err("zero width");
        }

        let blob_info = get(&header, "blob")?;
        if number(blob_info, "length", usize::MAX >> 1)? != blob.len() {
            return file_err("the weights block has the wrong size");
        }
        let mut crc = Crc::new();
        crc.update(blob);
        if format!("{:08x}", crc.sum()) != text(blob_info, "crc32")? {
            return file_err("the weights block's CRC does not match");
        }
        let mut index = HashMap::new();
        for item in list_unbounded(&header, "tensors")? {
            let name = text(item, "name")?;
            let shape = numbers(item, "shape", 1 << 30)?;
            let offset = number(item, "offset", usize::MAX >> 1)?;
            if index.insert(name.clone(), (shape, offset)).is_some() {
                return file_err(format!("repeated tensor: {name}"));
            }
        }
        let total = index.len();
        let mut t = Tensors {
            blob,
            index,
            used: 0,
        };

        let tokens = list(&header, "tokens")?;
        let relationships = list(&header, "relationships")?;
        let candidates = list(&header, "candidates")?;
        let token_enc = tokens
            .iter()
            .map(|d| {
                let k = text(d, "kind")?;
                encoder(&mut t, &format!("token_encoders.{k}"), &k, d, tw)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let edge_enc = relationships
            .iter()
            .map(|d| {
                let k = text(d, "kind")?;
                encoder(&mut t, &format!("edge_encoders.{k}"), &k, d, tw)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let candidate_enc = candidates
            .iter()
            .map(|d| {
                let k = text(d, "kind")?;
                encoder(&mut t, &format!("candidate_encoders.{k}"), &k, d, cw)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let decision = encoder(
            &mut t,
            "decision_encoder",
            "decision_context",
            get(&header, "decision_context")?,
            tw,
        )?;
        let value_context = encoder(
            &mut t,
            "value_context_encoder",
            "value_context",
            get(&header, "value_context")?,
            tw,
        )?;

        let mut message_layers = Vec::with_capacity(layers);
        for l in 0..layers {
            let mut messages = Vec::with_capacity(relationships.len());
            for r in &kind_names(relationships)? {
                let p = format!("message_layers.{l}.messages.{r}");
                let w1 = t.take(&format!("{p}.0.weight"), &[tw, 3 * tw])?;
                let b1 = t.take(&format!("{p}.0.bias"), &[tw])?;
                messages.push(Message {
                    w_src: transpose(&w1, tw, 3 * tw, 0, tw),
                    w_dst: transpose(&w1, tw, 3 * tw, tw, tw),
                    w_edge: transpose(&w1, tw, 3 * tw, 2 * tw, tw),
                    b1,
                    second: t.linear(&format!("{p}.3"), tw, tw)?,
                });
            }
            let mut updates = Vec::with_capacity(tokens.len());
            for k in &kind_names(tokens)? {
                let p = format!("message_layers.{l}.updates.{k}.0");
                let w = t.take(&format!("{p}.weight"), &[tw, 2 * tw])?;
                updates.push(Update {
                    w_val: transpose(&w, tw, 2 * tw, 0, tw),
                    w_agg: transpose(&w, tw, 2 * tw, tw, tw),
                    bias: t.take(&format!("{p}.bias"), &[tw])?,
                });
            }
            message_layers.push(Layer { messages, updates });
        }

        let state1 = t.linear("state_encoder.0", (tokens.len() + 1) * tw, sw)?;
        let state2 = t.linear("state_encoder.3", sw, sw)?;
        let pw = t.take("policy_head.0.weight", &[cw, cw + tw + 1 + sw])?;
        let pol_bias = t.take("policy_head.0.bias", &[cw])?;
        let pol_out = t.take("policy_head.3.weight", &[1, cw])?;
        let pol_out_bias = t.take("policy_head.3.bias", &[1])?[0];
        let val1 = t.linear("value_head.0", sw, sw)?;
        let val_out = t.take("value_head.3.weight", &[1, sw])?;
        let val_out_bias = t.take("value_head.3.bias", &[1])?[0];
        if t.used != total {
            return file_err(format!(
                "{} tensors in the file that the architecture does not use",
                total - t.used
            ));
        }

        let source = get(&header, "source")?;
        let candidate_numeric = candidate_enc
            .iter()
            .map(|e| e.shape.numeric)
            .max()
            .unwrap_or(0);
        let candidate_categorical = candidate_enc
            .iter()
            .map(|e| e.shape.vocab.len())
            .max()
            .unwrap_or(0);
        Ok(Net {
            token_width: tw,
            state_width: sw,
            candidate_width: cw,
            tokens: token_enc,
            edges: edge_enc,
            candidates: candidate_enc,
            decision,
            value_context,
            layers: message_layers,
            state1,
            state2,
            pol_cand: transpose(&pw, cw, cw + tw + 1 + sw, 0, cw),
            pol_target: transpose(&pw, cw, cw + tw + 1 + sw, cw, tw),
            pol_valid: transpose(&pw, cw, cw + tw + 1 + sw, cw + tw, 1),
            pol_state: transpose(&pw, cw, cw + tw + 1 + sw, cw + tw + 1, sw),
            pol_bias,
            pol_out,
            pol_out_bias,
            val1,
            val_out,
            val_out_bias,
            candidate_numeric,
            candidate_categorical,
            decision_digest: text(source, "decision_schema_digest")?,
            value_digest: text(source, "stable_value_schema_digest")?,
            model_digest: text(source, "model_digest")?,
            portable: false,
            source: Source {
                model_id: text(source, "model_id")?,
                model_digest: text(source, "model_digest")?,
                weights_pt_sha256: text(source, "weights_pt_sha256")?,
                weights_pt_length: get(source, "weights_pt_length")?.as_u64().unwrap_or(0),
            },
        })
    }

    /// Where the weights came from.
    pub fn source(&self) -> &Source {
        &self.source
    }
}

fn kind_names(kinds: &[Value]) -> Result<Vec<String>, NetError> {
    kinds.iter().map(|d| text(d, "kind")).collect()
}

/// The list of tensors, which is the only one in the header with more than `MAX_KINDS` items.
fn list_unbounded<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, NetError> {
    match get(v, key)?.as_array() {
        Some(l) if l.len() <= 1 << 16 => Ok(l),
        _ => file_err(format!("{key}: invalid list")),
    }
}
