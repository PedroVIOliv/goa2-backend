//! The dependency gate: `goa2-bot` (and the engine) do not bring tokio, axum or hyper.
//!
//! The server depends on the bot (`random` uses the `RandomBot`'s choices), so the direction of the
//! dependency matters: the bot can only depend on the engine. The test reads `Cargo.lock` and walks the
//! dependencies of each package (the same as `cargo tree -p goa2-bot` shows, without running cargo).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The name of each package in `Cargo.lock` and the names it depends on (without the version).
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
            // `"name"` or `"name 1.2.3"` (when there are two versions of the same package).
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

/// Everything `root` depends on, directly or indirectly.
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
        assert!(packages.contains_key(root), "{root} is not in Cargo.lock");
        let all = closure(&packages, root);
        for banned in ["tokio", "axum", "hyper"] {
            assert!(!all.contains(banned), "{root} depends on {banned}");
        }
    }
    // The direction is from the server to the bot, never the reverse.
    let bot = closure(&packages, "goa2-bot");
    assert!(!bot.contains("goa2-server"));
    assert!(closure(&packages, "goa2-server").contains("goa2-bot"));
    // The gate sees it: the server brings all three.
    let server = closure(&packages, "goa2-server");
    assert!(
        ["tokio", "axum", "hyper"]
            .iter()
            .all(|n| server.contains(*n))
    );
}
