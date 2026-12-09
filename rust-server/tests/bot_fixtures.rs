//! The bot material (`tests/fixtures/bot/`, recorded by `tools/conferencia/bot/`) is intact.
//!
//! It does not check the bot (it does not exist in Rust yet): it checks what B0 promised. Every file says
//! the reference commit it was recorded at and the code is the same in all, every line of the `.jsonl.gz`s is a
//! JSON, the folder fits in 15 MB and no network weight entered git.

use serde_json::Value;
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

const LIMIT_BYTES: u64 = 15_000_000;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bot")
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("read the folder")
        .map(|e| e.expect("entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn all_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    files(&root(), &mut out);
    out
}

fn name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string()
}

/// The lines of a `.jsonl.gz`, each already read as JSON.
fn lines(path: &Path) -> Vec<Value> {
    let file = std::fs::File::open(path).expect("open");
    BufReader::new(flate2::read::GzDecoder::new(file))
        .lines()
        .map(|l| {
            let l = l.expect("line");
            serde_json::from_str(&l).unwrap_or_else(|e| panic!("{}: invalid JSON: {e}", name(path)))
        })
        .collect()
}

#[test]
fn every_file_names_the_same_reference_commit() {
    let mut commits = BTreeSet::new();
    let mut seen = 0;
    for path in all_files() {
        let n = name(&path);
        let reference = if n.ends_with(".jsonl.gz") {
            let lines = lines(&path);
            assert!(lines.len() > 1, "{n}: no games");
            assert_eq!(lines[0]["type"], "header", "{n}: no header");
            lines[0]["ref"].clone()
        } else if n.ends_with(".json") && n != "meta.json" {
            let text = std::fs::read_to_string(&path).expect("read");
            serde_json::from_str::<Value>(&text).expect("JSON")["ref"].clone()
        } else {
            continue;
        };
        let commit = reference["commit"]
            .as_str()
            .unwrap_or_else(|| panic!("{n}: no `ref.commit`"));
        assert_eq!(
            reference["src_sujo"], false,
            "{n}: recorded with a dirty `src`"
        );
        commits.insert(commit.to_string());
        seen += 1;
    }
    assert!(seen > 0, "no material file in {}", root().display());
    // Reference commits with the same code: `5239cd0` only changed `docs/ia/` relative to
    // `bd1adbe`. A commit that changes `src/` does not enter here without re-recording the whole material.
    let same_source: BTreeSet<&str> = [
        "bd1adbedee5765b63d7ed87cf88bd2d5ced7b887",
        "5239cd0570acf3a6db0aafc1f2d4c3f92c2d66a4",
    ]
    .into();
    assert!(
        commits.iter().all(|c| same_source.contains(c.as_str())),
        "reference commits with different code: {commits:?}"
    );
}

#[test]
fn the_folder_fits_in_the_limit_and_holds_no_net_weights() {
    let mut total = 0;
    for path in all_files() {
        let n = name(&path);
        for bad in [".safetensors", ".pt", ".pth", ".onnx", ".ckpt"] {
            assert!(!n.ends_with(bad), "{n}: network weights do not go into git");
        }
        total += std::fs::metadata(&path).expect("size").len();
    }
    assert!(
        total <= LIMIT_BYTES,
        "material with {total} bytes, the cap is {LIMIT_BYTES}"
    );
}

#[test]
fn every_recorded_game_has_its_folder_with_moves() {
    // Each recorder game points to `train/<dir>/meta.json` with the list of moves.
    let mut checked = 0;
    for path in all_files() {
        let n = name(&path);
        if !n.ends_with(".jsonl.gz") {
            continue;
        }
        for game in lines(&path).iter().skip(1) {
            let Some(dir) = game["dir"].as_str() else {
                // The search agent's recorder (B11a) keeps the moves in the line itself, without a folder.
                assert!(
                    game["moves"].as_array().is_some_and(|m| !m.is_empty()),
                    "{n}: game with no `dir` and no `moves`"
                );
                checked += 1;
                continue;
            };
            let meta = root().join("train").join(dir).join("meta.json");
            let text = std::fs::read_to_string(&meta)
                .unwrap_or_else(|e| panic!("{n}: {}: {e}", meta.display()));
            let meta: Value = serde_json::from_str(&text).expect("meta.json");
            assert!(
                meta["moves"].as_array().is_some_and(|m| !m.is_empty()),
                "{n}: {dir} with no moves"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no recorded game");
}
