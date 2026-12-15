//! B5: the hand-written network against PyTorch.
//!
//! `tests/fixtures/bot/rede.json` keeps the output of the production `Gen1PolicyValueModel` (h3-b, CPU,
//! `float32`, one thread) for 538 rows of B0's `.npz`: the score (logit) of each candidate in the
//! move head and the value in the value head. Here Rust reads the same `.npz`, cuts each row without
//! the padding, runs the computation over the exported weights (`tests/fixtures/rede/h3-b.goa2net`) and
//! has to give the same score to 1e-5 in both heads.
//!
//! Also: the weights file matches the model's manifest (digest and sha256 of
//! `weights.pt`), a swapped weight makes the check fail (sanity mutation), and a
//! corrupted file or one of another architecture is refused.

mod support;

use goa2_bot::net::{Net, NetError, Position, Scratch};
use goa2_bot::npz::read_npz;
use goa2_bot::record::split_rows;
use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use support::fixtures;

fn rede_dir() -> PathBuf {
    fixtures().join("../rede")
}

fn weights_path() -> PathBuf {
    rede_dir().join("h3-b.goa2net")
}

fn hex32(v: &Value) -> f32 {
    f32::from_bits(u32::from_str_radix(v.as_str().expect("hex"), 16).expect("hex"))
}

/// A row of the sample: the ready position and the score PyTorch gave (one per candidate, or a single one).
struct Sample {
    game: String,
    policy: bool,
    position: Position,
    expected: Vec<f32>,
}

fn samples(net: &Net) -> (Vec<Sample>, f32) {
    let rede: Value =
        serde_json::from_str(&fs::read_to_string(fixtures().join("rede.json")).expect("rede.json"))
            .expect("JSON");
    let tolerance = rede["tolerance"].as_f64().expect("tolerance") as f32;
    let mut out = Vec::new();
    for game in rede["games"].as_array().expect("games") {
        let dir = game["dir"].as_str().expect("dir");
        for (head, policy) in [("policy", true), ("value", false)] {
            for chunk in game[head].as_array().expect("chunks") {
                let name = chunk["chunk"].as_str().expect("chunk");
                let bytes = fs::read(fixtures().join("train").join(dir).join(name)).expect("npz");
                let rows = split_rows(&read_npz(&bytes).expect("npz")).expect("rows");
                let picked = chunk["rows"].as_array().expect("rows");
                let outs = chunk["out"].as_array().expect("outputs");
                assert_eq!(picked.len(), outs.len());
                for (r, o) in picked.iter().zip(outs) {
                    let row = &rows[r.as_u64().expect("index") as usize];
                    let expected = if policy {
                        o.as_array().expect("logits").iter().map(hex32).collect()
                    } else {
                        vec![hex32(o)]
                    };
                    out.push(Sample {
                        game: dir.to_string(),
                        policy,
                        position: Position::from_row(net, row, policy).expect("position"),
                        expected,
                    });
                }
            }
        }
    }
    (out, tolerance)
}

/// The network's difference from PyTorch in a score: absolute up to |score| = 1 and relative from there on
/// (`|a - b| / max(1, |b|)`, numpy's `allclose` with `atol = rtol`). The move scores reach
/// -99, where a `float32` has a step of 7.6e-6: an absolute tolerance of 1e-5 there asks for the same
/// last bit as PyTorch, which not even PyTorch itself has (against the same computation in `float64` it
/// errs up to 3.7e-5 on these rows, as Rust errs up to 4.7e-5).
fn scaled(a: f32, b: f32) -> f32 {
    (a - b).abs() / b.abs().max(1.0)
}

/// The largest differences of the network against PyTorch in the given rows.
struct Diff {
    /// Move, scaled (`scaled`).
    policy: f32,
    /// Move, absolute.
    policy_abs: f32,
    /// Value (the `tanh` outputs fit in [-1, 1]: absolute is the scale).
    value: f32,
}

fn max_diff<'a>(net: &Net, samples: impl Iterator<Item = &'a Sample>) -> Diff {
    let mut sc = Scratch::new();
    let mut logits = Vec::new();
    let mut d = Diff {
        policy: 0.0,
        policy_abs: 0.0,
        value: 0.0,
    };
    for s in samples {
        if s.policy {
            net.policy(&s.position, &mut sc, &mut logits)
                .unwrap_or_else(|e| panic!("{}: {e}", s.game));
            assert_eq!(logits.len(), s.expected.len(), "{}: candidates", s.game);
            for (a, b) in logits.iter().zip(&s.expected) {
                d.policy = d.policy.max(scaled(*a, *b));
                d.policy_abs = d.policy_abs.max((a - b).abs());
            }
        } else {
            let v = net
                .value(&s.position, &mut sc)
                .unwrap_or_else(|e| panic!("{}: {e}", s.game));
            d.value = d.value.max(scaled(v, s.expected[0]));
        }
    }
    d
}

#[test]
fn net_matches_pytorch_on_538_rows() {
    let mut net = Net::load(&weights_path()).expect("weights");
    let (all, tolerance) = samples(&net);
    assert_eq!(all.len(), 538);
    assert_eq!(tolerance, 1e-5);
    let (policy_rows, candidates) = all
        .iter()
        .filter(|s| s.policy)
        .fold((0, 0), |(r, c), s| (r + 1, c + s.expected.len()));
    // The AVX2 path (what this CPU chooses, if it has it) and the portable one (the Mac's and the Pi's).
    for portable in [false, true] {
        net.set_portable(portable);
        let d = max_diff(&net, all.iter());
        eprintln!(
            "{} rows ({policy_rows} move with {candidates} candidates, {} value), computation {}: largest scaled difference {:.3e} on the move (absolute {:.3e}) and {:.3e} on the value",
            all.len(),
            all.len() - policy_rows,
            if portable { "portable" } else { "default" },
            d.policy,
            d.policy_abs,
            d.value
        );
        assert!(
            d.policy <= tolerance,
            "move: {:e} > {tolerance:e}",
            d.policy
        );
        assert!(d.value <= tolerance, "value: {:e} > {tolerance:e}", d.value);
    }
}

/// The AVX2 path only changes the width of the registers, not the order of the sums: the two computations
/// give the same bits.
#[test]
fn the_portable_path_gives_the_same_bits() {
    let mut net = Net::load(&weights_path()).expect("weights");
    let (all, _) = samples(&net);
    let run = |net: &Net| -> Vec<u32> {
        let mut sc = Scratch::new();
        let mut logits = Vec::new();
        let mut bits = Vec::new();
        for s in all.iter().step_by(3) {
            if s.policy {
                net.policy(&s.position, &mut sc, &mut logits).expect("move");
                bits.extend(logits.iter().map(|x| x.to_bits()));
            } else {
                bits.push(net.value(&s.position, &mut sc).expect("value").to_bits());
            }
        }
        bits
    };
    let fast = run(&net);
    net.set_portable(true);
    assert_eq!(fast, run(&net));
}

#[test]
fn weights_file_matches_the_model_manifest() {
    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(rede_dir().join("manifest.json")).expect("manifest.json"),
    )
    .expect("JSON");
    let net = Net::load(&weights_path()).expect("weights");
    let source = net.source();
    let weights = &manifest["files"]["weights.pt"];
    assert_eq!(
        source.weights_pt_sha256,
        weights["sha256"].as_str().unwrap()
    );
    assert_eq!(
        source.weights_pt_length,
        weights["length"].as_u64().unwrap()
    );
    assert_eq!(
        source.model_digest,
        manifest["model_digest"].as_str().unwrap()
    );
    assert_eq!(source.model_id, manifest["model_id"].as_str().unwrap());
    let (decision, value) = net.schema_digests();
    assert_eq!(
        decision,
        manifest["decision_tensor_schema_digest"].as_str().unwrap()
    );
    assert_eq!(
        value,
        manifest["stable_value_tensor_schema_digest"]
            .as_str()
            .unwrap()
    );
    // PyTorch's sample is from this same model.
    let rede: Value =
        serde_json::from_str(&fs::read_to_string(fixtures().join("rede.json")).expect("rede.json"))
            .expect("JSON");
    assert_eq!(rede["model_digest"], manifest["model_digest"]);
    // The file fits under the design's cap.
    let size = fs::metadata(weights_path()).expect("file").len();
    assert!(size <= 4_000_000, "{size} bytes");
}

/// A copy of the weights file with `delta` added to the first weight of tensor `name` (or to all of them,
/// with `whole`: a single weight may belong to a unit erased by the ReLU in the sample rows),
/// with the block's CRC recomputed in the header (otherwise the loader would refuse the file before the
/// computation).
fn mutated(name: &str, whole: bool, delta: f32) -> Vec<u8> {
    let mut bytes = fs::read(weights_path()).expect("weights");
    let hlen = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let header: Value = serde_json::from_slice(&bytes[12..12 + hlen]).expect("header");
    let tensor = header["tensors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("no {name}"));
    let offset = tensor["offset"].as_u64().unwrap() as usize;
    let count = if whole {
        tensor["shape"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d.as_u64().unwrap() as usize)
            .product()
    } else {
        1
    };
    for k in 0..count {
        let at = 12 + hlen + offset + 4 * k;
        let w = f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) + delta;
        bytes[at..at + 4].copy_from_slice(&w.to_le_bytes());
    }
    let mut crc = flate2::Crc::new();
    crc.update(&bytes[12 + hlen..]);
    let old = header["blob"]["crc32"].as_str().unwrap().to_string();
    let head = std::str::from_utf8(&bytes[12..12 + hlen]).unwrap().replace(
        &format!("\"crc32\":\"{old}\""),
        &format!("\"crc32\":\"{:08x}\"", crc.sum()),
    );
    bytes[12..12 + hlen].copy_from_slice(head.as_bytes());
    bytes
}

#[test]
fn a_single_changed_weight_fails_the_comparison() {
    let net = Net::load(&weights_path()).expect("weights");
    let (all, tolerance) = samples(&net);
    let bad = Net::from_bytes(&mutated(
        "token_encoders.GLOBAL.network.0.weight",
        false,
        0.5,
    ))
    .expect("loads");
    let d = max_diff(&bad, all.iter().step_by(11));
    assert!(
        d.policy > tolerance,
        "a swapped weight went through: {:e}",
        d.policy
    );
}

#[test]
fn a_changed_tensor_fails_the_comparison() {
    let net = Net::load(&weights_path()).expect("weights");
    let (all, tolerance) = samples(&net);
    // One weight of each part of the network, swapped for another: the check has to flag it. The rows are
    // spaced so the test does not cost a whole evaluation per mutation.
    let spaced = || all.iter().step_by(11);
    let d0 = max_diff(&net, spaced());
    assert!(
        d0.policy <= tolerance && d0.value <= tolerance,
        "no mutation: {:e} {:e}",
        d0.policy,
        d0.value
    );
    for (name, head) in [
        ("token_encoders.GLOBAL.network.0.weight", "both"),
        ("token_encoders.TILE.embeddings.0.weight", "both"),
        ("edge_encoders.UNIT_TO_UNIT.network.3.bias", "both"),
        ("message_layers.0.messages.HEX_ADJACENT.0.weight", "both"),
        ("message_layers.1.messages.HEX_ADJACENT.3.bias", "both"),
        ("message_layers.1.updates.UNIT.0.bias", "both"),
        ("state_encoder.3.weight", "both"),
        ("decision_encoder.network.0.weight", "move"),
        ("candidate_encoders.ACTION.network.3.weight", "move"),
        ("policy_head.0.weight", "move"),
        ("policy_head.3.bias", "move"),
        ("value_context_encoder.network.3.bias", "value"),
        ("value_head.0.weight", "value"),
        ("value_head.3.weight", "value"),
    ] {
        let bad = Net::from_bytes(&mutated(name, true, 0.01)).expect("loads");
        let d = max_diff(&bad, spaced());
        let seen = match head {
            "move" => d.policy > tolerance,
            "value" => d.value > tolerance,
            _ => d.policy > tolerance || d.value > tolerance,
        };
        assert!(
            seen,
            "{name}: the swapped weight went through ({:e}, {:e})",
            d.policy, d.value
        );
    }
}

#[test]
fn corrupt_or_foreign_files_are_refused() {
    let good = fs::read(weights_path()).expect("weights");
    let file_err = |bytes: &[u8]| matches!(Net::from_bytes(bytes), Err(NetError::File(_)));
    assert!(file_err(&good[..good.len() - 4]), "truncado");
    assert!(file_err(&good[..100]), "truncated header");
    assert!(file_err(b"not a weights file"), "signature");
    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    assert!(file_err(&flipped), "flipped bit in the block (CRC)");
    // A NaN weight with the CRC redone: the header is right, the content is no good.
    assert!(
        file_err(&mutated("policy_head.3.bias", false, f32::NAN)),
        "NaN weight"
    );
    // An architecture that Rust does not implement: the header says another, with the right CRC.
    let hlen = u32::from_le_bytes(good[8..12].try_into().unwrap()) as usize;
    let text = std::str::from_utf8(&good[12..12 + hlen]).unwrap();
    for (from, to) in [
        (
            "goa2-gen1-policy-stable-value-v1\",\"version\":1",
            "goa2-gen1-policy-stable-value-v2\",\"version\":1",
        ),
        ("\"goa2-net-v1\"", "\"goa2-net-v2\""),
        (
            "\"message_passing_layers\":2",
            "\"message_passing_layers\":3",
        ),
    ] {
        assert!(text.contains(from), "{from}");
        let mut other = good.clone();
        other[12..12 + hlen].copy_from_slice(text.replace(from, to).as_bytes());
        assert!(file_err(&other), "{to}");
    }
    // One tensor too many or a different shape in the header.
    let extra = text.replace(
        "\"name\":\"value_head.3.bias\"",
        "\"name\":\"value_head.3.biaz\"",
    );
    let mut other = good.clone();
    other[12..12 + hlen].copy_from_slice(extra.as_bytes());
    assert!(file_err(&other), "tensor with another name");
}

#[test]
fn a_position_of_the_wrong_shape_is_an_error_not_a_panic() {
    let net = Net::load(&weights_path()).expect("weights");
    let (all, _) = samples(&net);
    let mut sc = Scratch::new();
    let good = &all.iter().find(|s| !s.policy).expect("value").position;
    assert!(net.value(good, &mut sc).is_ok());
    let mut input_err = |p: &Position| matches!(net.value(p, &mut sc), Err(NetError::Input(_)));

    let mut p = good.clone();
    p.tokens.pop();
    assert!(input_err(&p), "one piece type fewer");
    let mut p = good.clone();
    let k = (0..p.tokens.len())
        .find(|&k| !p.tokens[k].categorical.is_empty())
        .unwrap();
    p.tokens[k].categorical[0] = u32::MAX;
    assert!(input_err(&p), "category outside the vocabulary");
    let mut p = good.clone();
    p.tokens[0].numeric[0] = f32::NAN;
    assert!(input_err(&p), "non-finite value");
    let mut p = good.clone();
    p.tokens[0].numeric.pop();
    assert!(input_err(&p), "wrong numeric width");
    let mut p = good.clone();
    p.context.rows = 2;
    assert!(input_err(&p), "context with two rows");
    // The cap holds for the whole position, not only for each piece type.
    let mut p = good.clone();
    for (t, shape) in p.tokens.iter_mut().zip(net.tokens()).take(2) {
        let rows = 10_000;
        t.rows = rows;
        t.numeric = vec![0.0; rows * shape.numeric];
        t.valid = vec![false; rows * shape.numeric];
        t.categorical = vec![0; rows * shape.vocab.len()];
    }
    assert!(input_err(&p), "too many records in total");
    // An endpoint outside the position: the edge is ignored, as in Python (it is not an error).
    let mut p = good.clone();
    let r = (0..p.edges.len())
        .find(|&r| !p.edges[r].source.is_empty())
        .unwrap();
    p.edges[r].source[0] = u32::MAX;
    assert!(
        net.value(&p, &mut sc).is_ok(),
        "an edge with an endpoint outside is ignored"
    );
}
