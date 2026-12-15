//! Re-records `.npz` games with Rust's recorder (B6): the tool that
//! `tools/conferencia/bot/conferir_npz.py` uses for the Python side of the check.
//!
//! Usage: `regravar_npz <output folder> <game folder>...`. Each input game (a folder with
//! `meta.json` and the `.npz` files) becomes `<output>/<same name>`; the output cannot have that folder.

use goa2_bot::record::rewrite_game;
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((out, games)) = args.split_first().filter(|(_, g)| !g.is_empty()) else {
        eprintln!("usage: regravar_npz <output folder> <game folder>...");
        std::process::exit(2);
    };
    for game in games {
        let Some(name) = Path::new(game).file_name() else {
            eprintln!("{game}: no name");
            std::process::exit(2);
        };
        match rewrite_game(Path::new(game), &Path::new(out).join(name)) {
            Ok(rows) => println!("{}: {rows} rows", name.to_string_lossy()),
            Err(e) => {
                eprintln!("{game}: {e}");
                std::process::exit(1);
            }
        }
    }
}
