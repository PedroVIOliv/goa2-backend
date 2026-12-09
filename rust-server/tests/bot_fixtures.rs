//! O material do bot (`tests/fixtures/bot/`, gravado por `tools/conferencia/bot/`) está inteiro.
//!
//! Não confere o bot (ele ainda não existe no Rust): confere o que o B0 prometeu. Todo arquivo diz
//! o commit da referência em que foi gravado e é o mesmo em todos, cada linha dos `.jsonl.gz` é um
//! JSON, a pasta cabe em 15 MB e nenhum peso de rede entrou no git.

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
        .expect("ler a pasta")
        .map(|e| e.expect("entrada").path())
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

/// As linhas de um `.jsonl.gz`, cada uma já lida como JSON.
fn lines(path: &Path) -> Vec<Value> {
    let file = std::fs::File::open(path).expect("abrir");
    BufReader::new(flate2::read::GzDecoder::new(file))
        .lines()
        .map(|l| {
            let l = l.expect("linha");
            serde_json::from_str(&l)
                .unwrap_or_else(|e| panic!("{}: JSON inválido: {e}", name(path)))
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
            assert!(lines.len() > 1, "{n}: sem partidas");
            assert_eq!(lines[0]["type"], "header", "{n}: sem cabeçalho");
            lines[0]["ref"].clone()
        } else if n.ends_with(".json") && n != "meta.json" {
            let text = std::fs::read_to_string(&path).expect("ler");
            serde_json::from_str::<Value>(&text).expect("JSON")["ref"].clone()
        } else {
            continue;
        };
        let commit = reference["commit"]
            .as_str()
            .unwrap_or_else(|| panic!("{n}: sem `ref.commit`"));
        assert_eq!(reference["src_sujo"], false, "{n}: gravado com `src` sujo");
        commits.insert(commit.to_string());
        seen += 1;
    }
    assert!(
        seen > 0,
        "nenhum arquivo de material em {}",
        root().display()
    );
    assert_eq!(
        commits.len(),
        1,
        "commits de referência misturados: {commits:?}"
    );
}

#[test]
fn the_folder_fits_in_the_limit_and_holds_no_net_weights() {
    let mut total = 0;
    for path in all_files() {
        let n = name(&path);
        for bad in [".safetensors", ".pt", ".pth", ".onnx", ".ckpt"] {
            assert!(!n.ends_with(bad), "{n}: pesos da rede não vão para o git");
        }
        total += std::fs::metadata(&path).expect("tamanho").len();
    }
    assert!(
        total <= LIMIT_BYTES,
        "material com {total} bytes, o teto é {LIMIT_BYTES}"
    );
}

#[test]
fn every_recorded_game_has_its_folder_with_moves() {
    // Cada partida dos gravadores aponta para `train/<dir>/meta.json` com a lista de lances.
    let mut checked = 0;
    for path in all_files() {
        let n = name(&path);
        if !n.ends_with(".jsonl.gz") {
            continue;
        }
        for game in lines(&path).iter().skip(1) {
            let dir = game["dir"]
                .as_str()
                .unwrap_or_else(|| panic!("{n}: partida sem `dir`"));
            let meta = root().join("train").join(dir).join("meta.json");
            let text = std::fs::read_to_string(&meta)
                .unwrap_or_else(|e| panic!("{n}: {}: {e}", meta.display()));
            let meta: Value = serde_json::from_str(&text).expect("meta.json");
            assert!(
                meta["moves"].as_array().is_some_and(|m| !m.is_empty()),
                "{n}: {dir} sem lances"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "nenhuma partida gravada");
}
