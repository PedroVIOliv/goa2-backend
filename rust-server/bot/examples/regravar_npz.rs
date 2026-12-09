//! Regrava partidas `.npz` com o gravador do Rust (B6): a ferramenta que o
//! `tools/conferencia/bot/conferir_npz.py` usa para o lado Python da conferência.
//!
//! Uso: `regravar_npz <pasta de saída> <pasta de partida>...`. Cada partida de entrada (pasta com
//! `meta.json` e os `.npz`) vira `<saída>/<mesmo nome>`; a saída não pode ter essa pasta.

use goa2_bot::record::rewrite_game;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((out, games)) = args.split_first().filter(|(_, g)| !g.is_empty()) else {
        eprintln!("uso: regravar_npz <pasta de saída> <pasta de partida>...");
        std::process::exit(2);
    };
    for game in games {
        let Some(name) = Path::new(game).file_name() else {
            eprintln!("{game}: sem nome");
            std::process::exit(2);
        };
        match rewrite_game(Path::new(game), &Path::new(out).join(name)) {
            Ok(rows) => println!("{}: {rows} linhas", name.to_string_lossy()),
            Err(e) => {
                eprintln!("{game}: {e}");
                std::process::exit(1);
            }
        }
    }
}
