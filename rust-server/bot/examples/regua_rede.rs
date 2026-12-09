//! The network benchmark (B5): milliseconds per evaluation, on one core, on B0's real positions
//! (`tests/fixtures/bot/rede.json`: 536 rows of 1x1, 2x2 and 3x3), by game size and by
//! head. Compares with `tools/conferencia/bot/regua_rede.py` (PyTorch on CPU, `set_num_threads(1)`,
//! the same rows, a batch of 1 of the real size).
//!
//! Recipe (from the repo root; on a PC with the generation running, only on the free cpus):
//!
//! ```text
//! taskset -c 5 nice -n 19 cargo run --release -p goa2-bot --example regua_rede -- [seconds per group]
//! ```
//!
//! On the Mac: `cargo run --release -p goa2-bot --example regua_rede` (no `taskset`; macOS does not
//! pin a core, so close what you can and repeat 3 times). On the Pi 4: the same command, after
//! `cargo build --release -p goa2-bot --example regua_rede` (the build there takes about 15 minutes
//! and about 800 MB of memory; build on the PC with `--target aarch64-unknown-linux-gnu` if you prefer) and
//! `taskset -c 3 target/release/examples/regua_rede`. What matters is the `ms/eval.` column.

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
    let mut net = Net::load(&fixtures.join("rede/h3-b.goa2net")).expect("weights");
    net.set_portable(portable);
    let rede: Value = serde_json::from_str(
        &std::fs::read_to_string(fixtures.join("bot/rede.json")).expect("rede.json"),
    )
    .expect("JSON");

    // (size, head) -> positions
    let mut groups: BTreeMap<(String, bool), Vec<Position>> = BTreeMap::new();
    for game in rede["games"].as_array().expect("games") {
        let dir = game["dir"].as_str().expect("dir");
        let size = ["1v1", "2v2", "3v3"]
            .into_iter()
            .find(|s| dir.contains(s))
            .expect("size")
            .to_string();
        for (head, policy) in [("policy", true), ("value", false)] {
            for chunk in game[head].as_array().expect("chunks") {
                let name = chunk["chunk"].as_str().expect("chunk");
                let bytes =
                    std::fs::read(fixtures.join("bot/train").join(dir).join(name)).expect("npz");
                let rows = split_rows(&read_npz(&bytes).expect("npz")).expect("rows");
                for r in chunk["rows"].as_array().expect("rows") {
                    let row = &rows[r.as_u64().expect("index") as usize];
                    groups
                        .entry((size.clone(), policy))
                        .or_default()
                        .push(Position::from_row(&net, row, policy).expect("position"));
                }
            }
        }
    }

    println!(
        "weights: {:.2} MB in memory; one thread; computation {}",
        net.weight_bytes() as f64 / 1e6,
        if portable {
            "portable (no AVX2)"
        } else {
            "with the best the CPU has (AVX2 on x86_64)"
        }
    );
    println!(
        "{:<5} {:<7} {:>6} {:>10} {:>10} {:>10}",
        "table", "head", "rows", "ms/eval.", "min ms", "eval./s"
    );
    let mut sc = Scratch::new();
    let mut logits = Vec::new();
    let mut checksum = 0f32;
    for ((size, policy), positions) in &groups {
        let mut pass = |sc: &mut Scratch| {
            let start = Instant::now();
            for p in positions {
                if *policy {
                    net.policy(p, sc, &mut logits).expect("move");
                    checksum += logits.iter().sum::<f32>();
                } else {
                    checksum += net.value(p, sc).expect("value");
                }
            }
            start.elapsed().as_secs_f64()
        };
        pass(&mut sc); // warms up (and sizes the scratch)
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
            if *policy { "move" } else { "value" },
            positions.len(),
            total / evals as f64 * 1e3,
            best / positions.len() as f64 * 1e3,
            evals as f64 / total
        );
    }
    println!("scratch: {:.2} MB reserved", sc.bytes() as f64 / 1e6);
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS"))
        {
            println!("{line}");
        }
    }
    eprintln!("(checksum {checksum})");
}
