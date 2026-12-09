//! B5: a rede escrita à mão contra o PyTorch.
//!
//! `tests/fixtures/bot/rede.json` guarda a saída do `Gen1PolicyValueModel` de produção (h3-b, CPU,
//! `float32`, uma thread) para 536 linhas dos `.npz` do B0: a nota (logit) de cada candidato na
//! cabeça de jogada e o valor na de valor. Aqui o Rust lê os mesmos `.npz`, corta cada linha sem
//! o enchimento, roda a conta sobre os pesos exportados (`tests/fixtures/rede/h3-b.goa2net`) e
//! tem de dar a mesma nota até 1e-5 nas duas cabeças.
//!
//! Também: o arquivo de pesos corresponde ao manifesto do modelo (digest e sha256 do
//! `weights.pt`), um peso trocado faz a conferência falhar (mutação de sanidade), e um arquivo
//! corrompido ou de outra arquitetura é recusado.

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

/// Uma linha da amostra: a posição pronta e a nota que o PyTorch deu (uma por candidato, ou uma só).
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
    let tolerance = rede["tolerance"].as_f64().expect("tolerância") as f32;
    let mut out = Vec::new();
    for game in rede["games"].as_array().expect("jogos") {
        let dir = game["dir"].as_str().expect("dir");
        for (head, policy) in [("policy", true), ("value", false)] {
            for chunk in game[head].as_array().expect("pedaços") {
                let name = chunk["chunk"].as_str().expect("pedaço");
                let bytes = fs::read(fixtures().join("train").join(dir).join(name)).expect("npz");
                let rows = split_rows(&read_npz(&bytes).expect("npz")).expect("linhas");
                let picked = chunk["rows"].as_array().expect("linhas");
                let outs = chunk["out"].as_array().expect("saídas");
                assert_eq!(picked.len(), outs.len());
                for (r, o) in picked.iter().zip(outs) {
                    let row = &rows[r.as_u64().expect("índice") as usize];
                    let expected = if policy {
                        o.as_array().expect("logits").iter().map(hex32).collect()
                    } else {
                        vec![hex32(o)]
                    };
                    out.push(Sample {
                        game: dir.to_string(),
                        policy,
                        position: Position::from_row(net, row, policy).expect("posição"),
                        expected,
                    });
                }
            }
        }
    }
    (out, tolerance)
}

/// A diferença da rede para o PyTorch numa nota: absoluta até |nota| = 1 e relativa daí em diante
/// (`|a - b| / max(1, |b|)`, o `allclose` do numpy com `atol = rtol`). As notas de jogada chegam a
/// -99, onde um `float32` tem passo de 7,6e-6: uma tolerância absoluta de 1e-5 ali pede o mesmo
/// último bit do PyTorch, que nem o próprio PyTorch tem (contra a mesma conta em `float64` ele
/// erra até 3,7e-5 nestas linhas, como o Rust erra até 4,7e-5).
fn scaled(a: f32, b: f32) -> f32 {
    (a - b).abs() / b.abs().max(1.0)
}

/// As maiores diferenças da rede contra o PyTorch nas linhas dadas.
struct Diff {
    /// Jogada, escalada (`scaled`).
    policy: f32,
    /// Jogada, absoluta.
    policy_abs: f32,
    /// Valor (as saídas da `tanh` cabem em [-1, 1]: absoluta é a escalada).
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
            assert_eq!(logits.len(), s.expected.len(), "{}: candidatos", s.game);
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
fn net_matches_pytorch_on_536_rows() {
    let mut net = Net::load(&weights_path()).expect("pesos");
    let (all, tolerance) = samples(&net);
    assert_eq!(all.len(), 536);
    assert_eq!(tolerance, 1e-5);
    let (policy_rows, candidates) = all
        .iter()
        .filter(|s| s.policy)
        .fold((0, 0), |(r, c), s| (r + 1, c + s.expected.len()));
    // O caminho com AVX2 (o que esta CPU escolhe, se tiver) e o portátil (o do Mac e o do Pi).
    for portable in [false, true] {
        net.set_portable(portable);
        let d = max_diff(&net, all.iter());
        eprintln!(
            "{} linhas ({policy_rows} de jogada com {candidates} candidatos, {} de valor), conta {}: maior diferença escalada {:.3e} na jogada (absoluta {:.3e}) e {:.3e} no valor",
            all.len(),
            all.len() - policy_rows,
            if portable { "portátil" } else { "padrão" },
            d.policy,
            d.policy_abs,
            d.value
        );
        assert!(
            d.policy <= tolerance,
            "jogada: {:e} > {tolerance:e}",
            d.policy
        );
        assert!(d.value <= tolerance, "valor: {:e} > {tolerance:e}", d.value);
    }
}

/// O caminho com AVX2 só muda a largura dos registradores, não a ordem das somas: as duas contas
/// dão os mesmos bits.
#[test]
fn the_portable_path_gives_the_same_bits() {
    let mut net = Net::load(&weights_path()).expect("pesos");
    let (all, _) = samples(&net);
    let run = |net: &Net| -> Vec<u32> {
        let mut sc = Scratch::new();
        let mut logits = Vec::new();
        let mut bits = Vec::new();
        for s in all.iter().step_by(3) {
            if s.policy {
                net.policy(&s.position, &mut sc, &mut logits)
                    .expect("jogada");
                bits.extend(logits.iter().map(|x| x.to_bits()));
            } else {
                bits.push(net.value(&s.position, &mut sc).expect("valor").to_bits());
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
    let net = Net::load(&weights_path()).expect("pesos");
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
    // A amostra do PyTorch é deste mesmo modelo.
    let rede: Value =
        serde_json::from_str(&fs::read_to_string(fixtures().join("rede.json")).expect("rede.json"))
            .expect("JSON");
    assert_eq!(rede["model_digest"], manifest["model_digest"]);
    // O arquivo cabe no teto do desenho.
    let size = fs::metadata(weights_path()).expect("arquivo").len();
    assert!(size <= 4_000_000, "{size} bytes");
}

/// Uma cópia do arquivo de pesos com `delta` somado ao primeiro peso do tensor `name` (ou a todos,
/// com `whole`: um peso sozinho pode ser de uma unidade apagada pela ReLU nas linhas da amostra),
/// com o CRC do bloco recalculado no cabeçalho (senão o carregador recusaria o arquivo antes da
/// conta).
fn mutated(name: &str, whole: bool, delta: f32) -> Vec<u8> {
    let mut bytes = fs::read(weights_path()).expect("pesos");
    let hlen = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    let header: Value = serde_json::from_slice(&bytes[12..12 + hlen]).expect("cabeçalho");
    let tensor = header["tensors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("sem {name}"));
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
    let net = Net::load(&weights_path()).expect("pesos");
    let (all, tolerance) = samples(&net);
    let bad = Net::from_bytes(&mutated(
        "token_encoders.GLOBAL.network.0.weight",
        false,
        0.5,
    ))
    .expect("carrega");
    let d = max_diff(&bad, all.iter().step_by(11));
    assert!(
        d.policy > tolerance,
        "um peso trocado passou: {:e}",
        d.policy
    );
}

#[test]
fn a_changed_tensor_fails_the_comparison() {
    let net = Net::load(&weights_path()).expect("pesos");
    let (all, tolerance) = samples(&net);
    // Um peso de cada parte da rede, trocado por outro: a conferência tem de acusar. As linhas são
    // espaçadas para o teste não custar uma avaliação inteira por mutação.
    let spaced = || all.iter().step_by(11);
    let d0 = max_diff(&net, spaced());
    assert!(
        d0.policy <= tolerance && d0.value <= tolerance,
        "sem mutação: {:e} {:e}",
        d0.policy,
        d0.value
    );
    for (name, head) in [
        ("token_encoders.GLOBAL.network.0.weight", "ambas"),
        ("token_encoders.TILE.embeddings.0.weight", "ambas"),
        ("edge_encoders.UNIT_TO_UNIT.network.3.bias", "ambas"),
        ("message_layers.0.messages.HEX_ADJACENT.0.weight", "ambas"),
        ("message_layers.1.messages.HEX_ADJACENT.3.bias", "ambas"),
        ("message_layers.1.updates.UNIT.0.bias", "ambas"),
        ("state_encoder.3.weight", "ambas"),
        ("decision_encoder.network.0.weight", "jogada"),
        ("candidate_encoders.ACTION.network.3.weight", "jogada"),
        ("policy_head.0.weight", "jogada"),
        ("policy_head.3.bias", "jogada"),
        ("value_context_encoder.network.3.bias", "valor"),
        ("value_head.0.weight", "valor"),
        ("value_head.3.weight", "valor"),
    ] {
        let bad = Net::from_bytes(&mutated(name, true, 0.01)).expect("carrega");
        let d = max_diff(&bad, spaced());
        let seen = match head {
            "jogada" => d.policy > tolerance,
            "valor" => d.value > tolerance,
            _ => d.policy > tolerance || d.value > tolerance,
        };
        assert!(
            seen,
            "{name}: o peso trocado passou ({:e}, {:e})",
            d.policy, d.value
        );
    }
}

#[test]
fn corrupt_or_foreign_files_are_refused() {
    let good = fs::read(weights_path()).expect("pesos");
    let file_err = |bytes: &[u8]| matches!(Net::from_bytes(bytes), Err(NetError::File(_)));
    assert!(file_err(&good[..good.len() - 4]), "truncado");
    assert!(file_err(&good[..100]), "cabeçalho cortado");
    assert!(file_err(b"nao e um arquivo de pesos"), "assinatura");
    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    assert!(file_err(&flipped), "bit trocado no bloco (CRC)");
    // Peso NaN com o CRC refeito: o cabeçalho está certo, o conteúdo não presta.
    assert!(
        file_err(&mutated("policy_head.3.bias", false, f32::NAN)),
        "peso NaN"
    );
    // Arquitetura que o Rust não implementa: o cabeçalho diz outra, com o CRC certo.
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
    // Um tensor a mais ou uma forma diferente no cabeçalho.
    let extra = text.replace(
        "\"name\":\"value_head.3.bias\"",
        "\"name\":\"value_head.3.biaz\"",
    );
    let mut other = good.clone();
    other[12..12 + hlen].copy_from_slice(extra.as_bytes());
    assert!(file_err(&other), "tensor com outro nome");
}

#[test]
fn a_position_of_the_wrong_shape_is_an_error_not_a_panic() {
    let net = Net::load(&weights_path()).expect("pesos");
    let (all, _) = samples(&net);
    let mut sc = Scratch::new();
    let good = &all.iter().find(|s| !s.policy).expect("valor").position;
    assert!(net.value(good, &mut sc).is_ok());
    let mut input_err = |p: &Position| matches!(net.value(p, &mut sc), Err(NetError::Input(_)));

    let mut p = good.clone();
    p.tokens.pop();
    assert!(input_err(&p), "tipo de peça a menos");
    let mut p = good.clone();
    let k = (0..p.tokens.len())
        .find(|&k| !p.tokens[k].categorical.is_empty())
        .unwrap();
    p.tokens[k].categorical[0] = u32::MAX;
    assert!(input_err(&p), "categoria fora do vocabulário");
    let mut p = good.clone();
    p.tokens[0].numeric[0] = f32::NAN;
    assert!(input_err(&p), "valor não finito");
    let mut p = good.clone();
    p.tokens[0].numeric.pop();
    assert!(input_err(&p), "largura numérica errada");
    let mut p = good.clone();
    p.context.rows = 2;
    assert!(input_err(&p), "contexto com duas linhas");
    // O teto vale para a posição inteira, não só para cada tipo de peça.
    let mut p = good.clone();
    for (t, shape) in p.tokens.iter_mut().zip(net.tokens()).take(2) {
        let rows = 10_000;
        t.rows = rows;
        t.numeric = vec![0.0; rows * shape.numeric];
        t.valid = vec![false; rows * shape.numeric];
        t.categorical = vec![0; rows * shape.vocab.len()];
    }
    assert!(input_err(&p), "registros demais no total");
    // Extremo fora da posição: a ligação é ignorada, como no Python (não é erro).
    let mut p = good.clone();
    let r = (0..p.edges.len())
        .find(|&r| !p.edges[r].source.is_empty())
        .unwrap();
    p.edges[r].source[0] = u32::MAX;
    assert!(
        net.value(&p, &mut sc).is_ok(),
        "ligação com extremo fora é ignorada"
    );
}
