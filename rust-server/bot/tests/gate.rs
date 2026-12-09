//! O portão de dependências: o `goa2-bot` (e o motor) não trazem tokio, axum nem hyper.
//!
//! O servidor depende do bot (o `random` usa as escolhas do `RandomBot`), então a direção da
//! dependência importa: o bot só pode depender do motor. O teste lê o `Cargo.lock` e percorre as
//! dependências de cada pacote (o mesmo que `cargo tree -p goa2-bot` mostra, sem rodar o cargo).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// O nome de cada pacote do `Cargo.lock` e os nomes de que ele depende (sem a versão).
fn lock() -> BTreeMap<String, Vec<String>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut packages: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut current: Option<String> = None;
    let mut in_dependencies = false;
    for line in text.lines() {
        if line == "[[package]]" {
            current = None;
            in_dependencies = false;
        } else if let Some(name) = line.strip_prefix("name = ") {
            let name = name.trim_matches('"').to_string();
            packages.entry(name.clone()).or_default();
            current = Some(name);
        } else if line.starts_with("dependencies = [") {
            in_dependencies = true;
        } else if line == "]" {
            in_dependencies = false;
        } else if in_dependencies && let Some(name) = &current {
            // `"nome"` ou `"nome 1.2.3"` (quando há duas versões do mesmo pacote).
            let dep = line.trim().trim_end_matches(',').trim_matches('"');
            let dep = dep.split(' ').next().unwrap_or(dep);
            packages
                .entry(name.clone())
                .or_default()
                .push(dep.to_string());
        }
    }
    packages
}

/// Tudo de que `root` depende, direta ou indiretamente.
fn closure(packages: &BTreeMap<String, Vec<String>>, root: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![root.to_string()];
    while let Some(name) = todo.pop() {
        for dep in packages.get(&name).into_iter().flatten() {
            if seen.insert(dep.clone()) {
                todo.push(dep.clone());
            }
        }
    }
    seen
}

#[test]
fn the_bot_and_the_engine_do_not_bring_the_server_stack() {
    let packages = lock();
    for root in ["goa2", "goa2-bot"] {
        assert!(packages.contains_key(root), "{root} não está no Cargo.lock");
        let all = closure(&packages, root);
        for banned in ["tokio", "axum", "hyper"] {
            assert!(!all.contains(banned), "{root} depende de {banned}");
        }
    }
    // A direção é do servidor para o bot, nunca o contrário.
    let bot = closure(&packages, "goa2-bot");
    assert!(!bot.contains("goa2-server"));
    assert!(closure(&packages, "goa2-server").contains("goa2-bot"));
    // O portão enxerga: o servidor traz as três.
    let server = closure(&packages, "goa2-server");
    assert!(
        ["tokio", "axum", "hyper"]
            .iter()
            .all(|n| server.contains(*n))
    );
}
