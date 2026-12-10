//! B6: Rust's `.npz` and `meta.json` against those Python recorded (B0's material).
//!
//! - the `.npy` that Rust writes is, byte for byte, what numpy wrote in each entry of the 47
//!   slices of `tests/fixtures/bot/train/*/*.npz`;
//! - each game with an `.npz` is read, cut into rows (without the padding), re-recorded by the
//!   `GameRecorder` (chunks of 64, padding redone) and the new folder has to have the same
//!   files, the same keys in the same order, the same `.npy` and the same `meta.json`;
//! - the recorder's memory cap (64 rows per type), the refusal of a row that is too large or with a
//!   non-finite value and the hidden folder's cleanup.
//!
//! The Python side (`np.load`, the training reader and a training step over the re-recorded folder) lives
//! in `tools/conferencia/bot/conferir_npz.py`; this test does not need Python.

mod support;

use goa2_bot::npz::{Array, Data, read_npz, read_zip};
use goa2_bot::record::{CHUNK_ROWS, Finish, GameRecorder, Head, MAX_ROW_BYTES, Row, rewrite_game};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use support::fixtures;

/// The `train/` folders that have an `.npz`, in order.
fn games_with_npz() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(fixtures().join("train"))
        .expect("train/")
        .map(|e| e.expect("entry").path())
        .filter(|d| {
            fs::read_dir(d).is_ok_and(|mut it| {
                it.any(|f| f.is_ok_and(|f| f.path().extension().is_some_and(|e| e == "npz")))
            })
        })
        .collect();
    dirs.sort();
    dirs
}

fn npz_files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("folder")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".npz"))
        .collect();
    names.sort();
    names
}

fn scratch(name: &str) -> PathBuf {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("npz-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temporary folder");
    dir
}

#[test]
fn npy_written_equals_numpy_byte_for_byte() {
    let (mut files, mut arrays) = (0, 0);
    for game in games_with_npz() {
        for name in npz_files(&game) {
            let bytes = fs::read(game.join(&name)).expect("npz");
            for (entry, raw) in read_zip(&bytes).expect("zip") {
                let array = Array::from_npy(&raw).unwrap_or_else(|e| panic!("{name}/{entry}: {e}"));
                assert!(
                    array.to_npy() == raw,
                    "{}/{name}/{entry}: Rust's .npy differs from numpy's",
                    game.display()
                );
                arrays += 1;
            }
            files += 1;
        }
    }
    assert_eq!((files, arrays), (47, 9296), "slices and tensors");
    eprintln!("{files} slices, {arrays} tensors: Rust's .npy is numpy's, byte for byte");
}

#[test]
fn games_roundtrip_through_the_recorder() {
    let out = scratch("roundtrip");
    let (mut games, mut chunks, mut rows_total) = (0, 0, 0);
    let mut meta_bytes_equal = 0;
    for game in games_with_npz() {
        let name = game
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        let text = fs::read_to_string(game.join("meta.json")).expect("meta.json");
        let meta: Value = serde_json::from_str(&text).expect("JSON");
        let keys: Vec<&String> = meta.as_object().expect("object").keys().collect();
        let rows = rewrite_game(&game, &out.join(&name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        rows_total += rows;
        assert_eq!(
            rows as u64,
            meta["policy_rows"].as_u64().unwrap() + meta["value_rows"].as_u64().unwrap()
        );

        // The same files, the same keys in the same order and the same `.npy` in each.
        let mine = out.join(&name);
        assert_eq!(npz_files(&mine), npz_files(&game), "{name}: files");
        for file in npz_files(&game) {
            let (theirs_raw, mine_raw) = (
                read_zip(&fs::read(game.join(&file)).expect("npz")).expect("zip"),
                read_zip(&fs::read(mine.join(&file)).expect("npz")).expect("zip"),
            );
            let names =
                |v: &[(String, Vec<u8>)]| v.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
            assert_eq!(
                names(&mine_raw),
                names(&theirs_raw),
                "{name}/{file}: keys or order"
            );
            for ((key, a), (_, b)) in mine_raw.iter().zip(&theirs_raw) {
                assert!(
                    a == b,
                    "{name}/{file}/{key}: the re-recorded tensor differs from the original"
                );
            }
            chunks += 1;
        }
        // The `meta.json`: the same keys, in the same order, with the same values.
        let new_text = fs::read_to_string(mine.join("meta.json")).expect("new meta.json");
        let new_meta: Value = serde_json::from_str(&new_text).expect("new JSON");
        let new_keys: Vec<&String> = new_meta.as_object().expect("object").keys().collect();
        assert_eq!(new_keys, keys, "{name}: meta.json keys");
        assert_eq!(new_meta, meta, "{name}: meta.json values");
        if new_text == text {
            meta_bytes_equal += 1;
        }
        games += 1;
    }
    eprintln!(
        "{games} games, {chunks} slices, {rows_total} re-recorded rows equal; meta.json byte-for-byte equal in {meta_bytes_equal}"
    );
    assert_eq!(games, 9);
    assert_eq!(
        meta_bytes_equal, games,
        "the meta.json text differs from what json.dumps(indent=1) writes"
    );
    fs::remove_dir_all(&out).expect("cleanup");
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
