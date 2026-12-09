//! B6: o `.npz` e o `meta.json` do Rust contra os que o Python gravou (material do B0).
//!
//! - o `.npy` que o Rust escreve é, byte a byte, o que o numpy escreveu em cada entrada das 46
//!   fatias de `tests/fixtures/bot/train/*/*.npz`;
//! - cada partida com `.npz` é lida, cortada em linhas (sem o enchimento), regravada pelo
//!   `GameRecorder` (pedaços de 64, enchimento refeito) e a pasta nova tem de ter os mesmos
//!   arquivos, as mesmas chaves na mesma ordem, os mesmos `.npy` e o mesmo `meta.json`;
//! - o teto de memória do gravador (64 linhas por tipo), a recusa de linha grande demais ou com
//!   valor não finito e a limpeza da pasta escondida.
//!
//! O lado Python (`np.load`, o leitor do treino e um passo de treino sobre a pasta regravada) fica
//! em `tools/conferencia/bot/conferir_npz.py`; este teste não precisa de Python.

mod support;

use goa2_bot::npz::{Array, Data, read_npz, read_zip};
use goa2_bot::record::{CHUNK_ROWS, Finish, GameRecorder, Head, MAX_ROW_BYTES, Row, rewrite_game};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use support::fixtures;

/// As pastas de `train/` que têm `.npz`, em ordem.
fn games_with_npz() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(fixtures().join("train"))
        .expect("train/")
        .map(|e| e.expect("entrada").path())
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
        .expect("pasta")
        .map(|e| {
            e.expect("entrada")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|n| n.ends_with(".npz"))
        .collect();
    names.sort();
    names
}

fn scratch(name: &str) -> PathBuf {
    let dir =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("npz-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("pasta temporária");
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
                    "{}/{name}/{entry}: o .npy do Rust difere do do numpy",
                    game.display()
                );
                arrays += 1;
            }
            files += 1;
        }
    }
    assert_eq!((files, arrays), (46, 9094), "fatias e tensores");
    eprintln!("{files} fatias, {arrays} tensores: o .npy do Rust é o do numpy, byte a byte");
}

#[test]
fn games_roundtrip_through_the_recorder() {
    let out = scratch("roundtrip");
    let (mut games, mut chunks, mut rows_total) = (0, 0, 0);
    let mut meta_bytes_equal = 0;
    for game in games_with_npz() {
        let name = game
            .file_name()
            .expect("nome")
            .to_string_lossy()
            .into_owned();
        let text = fs::read_to_string(game.join("meta.json")).expect("meta.json");
        let meta: Value = serde_json::from_str(&text).expect("JSON");
        let keys: Vec<&String> = meta.as_object().expect("objeto").keys().collect();
        let rows = rewrite_game(&game, &out.join(&name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        rows_total += rows;
        assert_eq!(
            rows as u64,
            meta["policy_rows"].as_u64().unwrap() + meta["value_rows"].as_u64().unwrap()
        );

        // Os mesmos arquivos, as mesmas chaves na mesma ordem e o mesmo `.npy` em cada uma.
        let mine = out.join(&name);
        assert_eq!(npz_files(&mine), npz_files(&game), "{name}: arquivos");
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
                "{name}/{file}: chaves ou ordem"
            );
            for ((key, a), (_, b)) in mine_raw.iter().zip(&theirs_raw) {
                assert!(
                    a == b,
                    "{name}/{file}/{key}: o tensor regravado difere do original"
                );
            }
            chunks += 1;
        }
        // O `meta.json`: as mesmas chaves, na mesma ordem, com os mesmos valores.
        let new_text = fs::read_to_string(mine.join("meta.json")).expect("meta.json novo");
        let new_meta: Value = serde_json::from_str(&new_text).expect("JSON novo");
        let new_keys: Vec<&String> = new_meta.as_object().expect("objeto").keys().collect();
        assert_eq!(new_keys, keys, "{name}: chaves do meta.json");
        assert_eq!(new_meta, meta, "{name}: valores do meta.json");
        if new_text == text {
            meta_bytes_equal += 1;
        }
        games += 1;
    }
    eprintln!(
        "{games} partidas, {chunks} fatias, {rows_total} linhas regravadas iguais; meta.json igual byte a byte em {meta_bytes_equal}"
    );
    assert_eq!(games, 9);
    assert_eq!(
        meta_bytes_equal, games,
        "o texto do meta.json difere do que o json.dumps(indent=1) escreve"
    );
    fs::remove_dir_all(&out).expect("limpeza");
}

/// Uma linha sintética: um tensor de índices e um de números, ambos `[1, r, 2]`, a máscara e o `red`.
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
        GameRecorder::new(&out.join("g"), vec![], ("d".into(), "v".into())).expect("gravador");
    for (r, seed) in [(2, 1.0), (0, 2.0), (3, 3.0)] {
        rec.push(Head::Value, row(r, seed)).expect("linha");
    }
    rec.finish(Finish {
        winner: Some("RED"),
        rounds: 3,
        game: serde_json::json!({"game_id": "x"}),
        trailing: vec![],
    })
    .expect("finish");
    let arrays = read_npz(&fs::read(out.join("g/value-00000.npz")).expect("npz")).expect("npz");
    let get = |k: &str| &arrays.iter().find(|(n, _)| n == k).expect("chave").1;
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
        "enchimento de número é 0"
    );
    let refs = get("t/A/references").i64s().expect("i64");
    assert_eq!(
        &refs[..6],
        &[7, 7, 7, 7, -1, -1],
        "enchimento de índice é -1"
    );
    assert_eq!(&refs[6..12], &[-1; 6]);
    assert_eq!(
        get("t/A/mask").bools().expect("bool")[..3],
        [true, true, false]
    );
    assert_eq!(get("red").shape, [3], "tensor de uma dimensão só é juntado");
    let meta: Value =
        serde_json::from_str(&fs::read_to_string(out.join("g/meta.json")).expect("meta"))
            .expect("JSON");
    assert_eq!(meta["value_rows"], 3);
    assert_eq!(meta["value_chunks"], 1);
    assert_eq!(meta["policy_chunks"], 0);
    assert_eq!(meta["game_id"], "x");
    fs::remove_dir_all(&out).expect("limpeza");
}

#[test]
fn recorder_memory_is_capped_and_bad_rows_are_refused() {
    let out = scratch("teto");
    let mut rec =
        GameRecorder::new(&out.join("g"), vec![], ("d".into(), "v".into())).expect("gravador");
    let mut peak = 0;
    for i in 0..(3 * CHUNK_ROWS + 5) {
        rec.push(Head::Policy, row(1 + i % 4, i as f32))
            .expect("linha");
        peak = peak.max(rec.pending_rows());
    }
    assert_eq!(
        peak,
        CHUNK_ROWS - 1,
        "nunca {CHUNK_ROWS} linhas esperando: ao chegar a 64 o pedaço sai"
    );
    assert_eq!(rec.pending_rows(), 5);

    let mut bad = row(1, 0.0);
    bad[0].1 = Array::new(vec![1, 1, 2], Data::F32(vec![0.0, f32::NAN])).expect("f32");
    assert!(rec.push(Head::Value, bad).is_err(), "valor não finito");
    let huge = vec![(
        "x".to_string(),
        Array::new(
            vec![1, MAX_ROW_BYTES / 4 + 1],
            Data::F32(vec![0.0; MAX_ROW_BYTES / 4 + 1]),
        )
        .expect("f32"),
    )];
    assert!(rec.push(Head::Value, huge).is_err(), "linha acima do teto");
    assert_eq!(rec.pending_rows(), 5, "a recusa não guarda nada");

    // Sem `finish`, a pasta escondida some e a final nunca aparece.
    drop(rec);
    assert_eq!(
        fs::read_dir(&out).expect("pasta").count(),
        0,
        "sobrou pasta"
    );
    assert!(
        GameRecorder::new(&out, vec![], (String::new(), String::new())).is_err(),
        "a pasta existe"
    );
    fs::remove_dir_all(&out).expect("limpeza");
}
