//! A régua da rede (B5): milissegundos por avaliação, num núcleo, nas posições reais do B0
//! (`tests/fixtures/bot/rede.json`: 536 linhas de 1x1, 2x2 e 3x3), por tamanho de partida e por
//! cabeça. Compara com `tools/conferencia/bot/regua_rede.py` (PyTorch em CPU, `set_num_threads(1)`,
//! as mesmas linhas, um lote de 1 do tamanho real).
//!
//! Receita (da raiz do repositório; num PC com a geração rodando, só nas cpus livres):
//!
//! ```text
//! taskset -c 5 nice -n 19 cargo run --release -p goa2-bot --example regua_rede -- [segundos por grupo]
//! ```
//!
//! No Mac: `cargo run --release -p goa2-bot --example regua_rede` (sem `taskset`; o macOS não
//! fixa núcleo, então feche o que puder e repita 3 vezes). No Pi 4: o mesmo comando, depois de
//! `cargo build --release -p goa2-bot --example regua_rede` (a compilação lá leva uns 15 minutos
//! e uns 800 MB de memória; compile no PC com `--target aarch64-unknown-linux-gnu` se preferir) e
//! `taskset -c 3 target/release/examples/regua_rede`. O que importa é a coluna `ms/aval.`.

use goa2_bot::net::{Net, Position, Scratch};
use goa2_bot::npz::read_npz;
use goa2_bot::record::split_rows;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let portable = args.iter().any(|a| a == "--portatil");
    let seconds: f64 = args.iter().find_map(|a| a.parse().ok()).unwrap_or(3.0);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures");
    let mut net = Net::load(&fixtures.join("rede/h3-b.goa2net")).expect("pesos");
    net.set_portable(portable);
    let rede: Value = serde_json::from_str(
        &std::fs::read_to_string(fixtures.join("bot/rede.json")).expect("rede.json"),
    )
    .expect("JSON");

    // (tamanho, cabeça) -> posições
    let mut groups: BTreeMap<(String, bool), Vec<Position>> = BTreeMap::new();
    for game in rede["games"].as_array().expect("jogos") {
        let dir = game["dir"].as_str().expect("dir");
        let size = ["1v1", "2v2", "3v3"]
            .into_iter()
            .find(|s| dir.contains(s))
            .expect("tamanho")
            .to_string();
        for (head, policy) in [("policy", true), ("value", false)] {
            for chunk in game[head].as_array().expect("pedaços") {
                let name = chunk["chunk"].as_str().expect("pedaço");
                let bytes =
                    std::fs::read(fixtures.join("bot/train").join(dir).join(name)).expect("npz");
                let rows = split_rows(&read_npz(&bytes).expect("npz")).expect("linhas");
                for r in chunk["rows"].as_array().expect("linhas") {
                    let row = &rows[r.as_u64().expect("índice") as usize];
                    groups
                        .entry((size.clone(), policy))
                        .or_default()
                        .push(Position::from_row(&net, row, policy).expect("posição"));
                }
            }
        }
    }

    println!(
        "pesos: {:.2} MB na memória; uma thread; conta {}",
        net.weight_bytes() as f64 / 1e6,
        if portable {
            "portátil (sem AVX2)"
        } else {
            "com o melhor que a CPU tem (AVX2 em x86_64)"
        }
    );
    println!(
        "{:<5} {:<7} {:>6} {:>10} {:>10} {:>10}",
        "mesa", "cabeça", "linhas", "ms/aval.", "min ms", "aval./s"
    );
    let mut sc = Scratch::new();
    let mut logits = Vec::new();
    let mut checksum = 0f32;
    for ((size, policy), positions) in &groups {
        let mut pass = |sc: &mut Scratch| {
            let start = Instant::now();
            for p in positions {
                if *policy {
                    net.policy(p, sc, &mut logits).expect("jogada");
                    checksum += logits.iter().sum::<f32>();
                } else {
                    checksum += net.value(p, sc).expect("valor");
                }
            }
            start.elapsed().as_secs_f64()
        };
        pass(&mut sc); // aquece (e dimensiona o rascunho)
        let (mut total, mut best, mut evals) = (0.0, f64::MAX, 0usize);
        while total < seconds {
            let t = pass(&mut sc);
            total += t;
            best = best.min(t);
            evals += positions.len();
        }
        println!(
            "{:<5} {:<7} {:>6} {:>10.3} {:>10.3} {:>10.1}",
            size,
            if *policy { "jogada" } else { "valor" },
            positions.len(),
            total / evals as f64 * 1e3,
            best / positions.len() as f64 * 1e3,
            evals as f64 / total
        );
    }
    println!("rascunho: {:.2} MB reservados", sc.bytes() as f64 / 1e6);
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS"))
        {
            println!("{line}");
        }
    }
    eprintln!("(soma de controle {checksum})");
}
