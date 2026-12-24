//! B6: the `.npz` recorder: the padding, the memory cap (64 rows per type), the refusal of a row that is too
//! large or with a non-finite value, and the hidden folder's cleanup.

mod support;

use goa2_bot::npz::{Array, Data, read_npz};
use goa2_bot::record::{CHUNK_ROWS, Finish, GameRecorder, Head, MAX_ROW_BYTES, Row};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("npz-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temporary folder");
    dir
}

/// A synthetic row: a tensor of indices and one of numbers, both `[1, r, 2]`, the mask and the `red`.
fn row(r: usize, seed: f32) -> Row {
    let f = |shape: Vec<usize>, n: usize| {
        Array::new(shape, Data::F32((0..n).map(|i| seed + i as f32).collect())).expect("f32")
    };
    vec![
        ("t/A/numeric".into(), f(vec![1, r, 2], r * 2)),
        (
            "t/A/references".into(),
            Array::new(vec![1, r, 2], Data::I64(vec![7; r * 2])).expect("i64"),
        ),
        (
            "t/A/mask".into(),
            Array::new(vec![1, r], Data::Bool(vec![true; r])).expect("bool"),
        ),
        (
            "red".into(),
            Array::new(vec![1], Data::Bool(vec![r.is_multiple_of(2)])).expect("bool"),
        ),
    ]
}

#[test]
fn padding_follows_stack_rows() {
    let out = scratch("padding");
    let mut rec =
        GameRecorder::new(&out.join("g"), vec![], ("d".into(), "v".into())).expect("recorder");
    for (r, seed) in [(2, 1.0), (0, 2.0), (3, 3.0)] {
        rec.push(Head::Value, row(r, seed)).expect("row");
    }
    rec.finish(Finish {
        winner: Some("RED"),
        rounds: 3,
        game: serde_json::json!({"game_id": "x"}),
        trailing: vec![],
    })
    .expect("finish");
    let arrays = read_npz(&fs::read(out.join("g/value-00000.npz")).expect("npz")).expect("npz");
    let get = |k: &str| &arrays.iter().find(|(n, _)| n == k).expect("key").1;
    assert_eq!(
        arrays.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        ["t/A/numeric", "t/A/references", "t/A/mask", "red"]
    );
    assert_eq!(get("t/A/numeric").shape, [3, 3, 2]);
    assert_eq!(
        get("t/A/numeric").f32s().expect("f32")[..4],
        [1.0, 2.0, 3.0, 4.0]
    );
    assert_eq!(
        get("t/A/numeric").f32s().expect("f32")[4..12],
        [0.0; 8],
        "number padding is 0"
    );
    let refs = get("t/A/references").i64s().expect("i64");
    assert_eq!(&refs[..6], &[7, 7, 7, 7, -1, -1], "index padding is -1");
    assert_eq!(&refs[6..12], &[-1; 6]);
    assert_eq!(
        get("t/A/mask").bools().expect("bool")[..3],
        [true, true, false]
    );
    assert_eq!(
        get("red").shape,
        [3],
        "a one-dimensional tensor is only joined"
    );
    let meta: Value =
        serde_json::from_str(&fs::read_to_string(out.join("g/meta.json")).expect("meta"))
            .expect("JSON");
    assert_eq!(meta["value_rows"], 3);
    assert_eq!(meta["value_chunks"], 1);
    assert_eq!(meta["policy_chunks"], 0);
    assert_eq!(meta["game_id"], "x");
    fs::remove_dir_all(&out).expect("cleanup");
}

#[test]
fn recorder_memory_is_capped_and_bad_rows_are_refused() {
    let out = scratch("teto");
    let mut rec =
        GameRecorder::new(&out.join("g"), vec![], ("d".into(), "v".into())).expect("recorder");
    let mut peak = 0;
    for i in 0..(3 * CHUNK_ROWS + 5) {
        rec.push(Head::Policy, row(1 + i % 4, i as f32))
            .expect("row");
        peak = peak.max(rec.pending_rows());
    }
    assert_eq!(
        peak,
        CHUNK_ROWS - 1,
        "never {CHUNK_ROWS} rows waiting: on reaching 64 the chunk goes out"
    );
    assert_eq!(rec.pending_rows(), 5);

    let mut bad = row(1, 0.0);
    bad[0].1 = Array::new(vec![1, 1, 2], Data::F32(vec![0.0, f32::NAN])).expect("f32");
    assert!(rec.push(Head::Value, bad).is_err(), "non-finite value");
    let huge = vec![(
        "x".to_string(),
        Array::new(
            vec![1, MAX_ROW_BYTES / 4 + 1],
            Data::F32(vec![0.0; MAX_ROW_BYTES / 4 + 1]),
        )
        .expect("f32"),
    )];
    assert!(rec.push(Head::Value, huge).is_err(), "row above the cap");
    assert_eq!(rec.pending_rows(), 5, "the refusal keeps nothing");

    // Without `finish`, the hidden folder goes away and the final one never appears.
    drop(rec);
    assert_eq!(
        fs::read_dir(&out).expect("folder").count(),
        0,
        "a folder was left"
    );
    assert!(
        GameRecorder::new(&out, vec![], (String::new(), String::new())).is_err(),
        "the folder exists"
    );
    fs::remove_dir_all(&out).expect("cleanup");
}
