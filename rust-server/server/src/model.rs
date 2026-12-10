//! The live server's network (B11b): `GOA2_HYBRID_VALUE_MODEL`, the `ismcts` hybrid leaf.
//!
//! # `GOA2_HYBRID_VALUE_MODEL=path:digest`
//!
//! The format is Python's (`bot_factory.py`: `path, _, digest = value.rpartition(":")`), and the
//! `path` is **the model's artifact folder** (`runs/gen1/h3-b-model`): the same variable serves
//! both servers. Python reads `weights.pt` with PyTorch; Rust does not read pickle, it reads **the same
//! converted model** (`tools/conferencia/bot/exportar_rede.py`) in a file **beside the folder**
//! (`runs/gen1/h3-b-model.goa2net`), outside it: Python's loader refuses the artifact folder
//! with any extra file.
//!
//! What is checked at startup (Python checks the digest with PyTorch's loader; here the chain is):
//! 1. `manifest.json` must be from a `GEN1_POLICY_STABLE_VALUE` and its `model_digest` must
//!    be the variable's `digest`;
//! 2. the folder's `decision_schema.json` and `stable_value_schema.json` must match the manifest's sha256 and
//!    size (they are what the translator reads) and the schemas' digests, those of the network;
//! 3. the `.goa2net` must have been exported from that model: the `model_digest` and the sha256 of the
//!    `weights.pt` that it stores are the manifest's (the exporter only exports after
//!    PyTorch's loader has checked the artifact's executable digest). If the folder has
//!    the `weights.pt`, it is also checked against the manifest.
//!
//! **Any failure refuses to start** (`Registry::new` returns the reason and the process exits with an error):
//! a server configured to play with the network and playing with the material leaf, with nobody
//! seeing, is worse than a server that does not start. Python starts and lets each decision fall back to the rule
//! of thumb; Rust, which is the bot's reference since 2026-12-09, does not copy that.
//!
//! # Scope
//!
//! The network was trained on one map and one game type: `forgotten_island`, `LONG`, with the manifest's
//! heroes (Python's `_gen1_requirements`). In a game outside that the `ismcts` plays with the material
//! leaf (Python's one raises `ArtifactError` on every leaf and falls back to the rule of thumb on every
//! decision). The choice is made when assembling the hero's agent.
//!
//! # Memory
//!
//! The weights (3.4 MB) load once per process and are shared by reference among
//! games and threads; the scratch (`NetValue`) is borrowed from a pool and the total is limited by the
//! search threads that run at the same time (`NetPool`).

use goa2::domain::state::{Game, GameType};
use goa2_bot::net::Net;
use goa2_bot::search::NetPool;
use goa2_bot::tensor::schema::Schemas;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The leaf's input cap on the server (records and links of a position): B9's proposal
/// for the Pi, about 5.5 MiB of scratch per search thread. Python has no cap.
pub const DEFAULT_CEILING: (usize, usize) = (2048, 12_288);

/// The artifact type the hybrid leaf reads.
const GEN1_KIND: &str = "GEN1_POLICY_STABLE_VALUE";

/// The `_gen1_requirements` scope: the only map and game type that the hybrid leaf evaluates.
const SCOPE_MAP: &str = "forgotten_island";

/// The hybrid leaf's model, loaded: the weights and the lendable `NetValue`s.
pub struct HybridModel {
    pool: Arc<NetPool>,
    digest: String,
    heroes: HashSet<String>,
}

/// `path, _, digest = spec.rpartition(":")`.
fn split_spec(spec: &str) -> (&str, &str) {
    match spec.rfind(':') {
        Some(at) => (&spec[..at], &spec[at + 1..]),
        None => ("", spec),
    }
}

/// The converted weights file: beside the artifact folder, with `.goa2net` in the name.
pub fn weights_file(dir: &Path) -> PathBuf {
    match dir.file_name() {
        // Also with the slash at the end (`Path::new("a/b/")` is `a/b`).
        Some(name) => {
            let mut converted = name.to_owned();
            converted.push(".goa2net");
            dir.with_file_name(converted)
        }
        None => dir.join("model.goa2net"),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// `files.<name>` from the manifest: the sha256 and the size the file must have.
fn manifest_file<'a>(manifest: &'a Value, name: &str) -> Result<(&'a str, u64), String> {
    let record = manifest
        .get("files")
        .and_then(|f| f.get(name))
        .ok_or_else(|| format!("the manifest does not list {name}"))?;
    match (
        record.get("sha256").and_then(Value::as_str),
        record.get("length").and_then(Value::as_u64),
    ) {
        (Some(sha), Some(length)) => Ok((sha, length)),
        _ => Err(format!("the manifest entry for {name} is malformed")),
    }
}

/// Reads `name` from the folder and checks the sha256 and size against the manifest.
fn checked_file(dir: &Path, manifest: &Value, name: &str) -> Result<Vec<u8>, String> {
    let (sha, length) = manifest_file(manifest, name)?;
    let bytes = read(&dir.join(name))?;
    if bytes.len() as u64 != length || sha256_hex(&bytes) != sha {
        return Err(format!(
            "artifact file integrity hash or length mismatch: {name}"
        ));
    }
    Ok(bytes)
}

impl HybridModel {
    /// Loads and checks (see the top of the module). `Err` is the reason, in the format of a log line.
    pub fn load(spec: &str, ceiling: Option<(usize, usize)>) -> Result<HybridModel, String> {
        let (path, digest) = split_spec(spec);
        if path.is_empty() {
            return Err(format!(
                "GOA2_HYBRID_VALUE_MODEL must be 'path:digest', got {spec:?}"
            ));
        }
        let dir = Path::new(path);
        let manifest: Value = serde_json::from_slice(&read(&dir.join("manifest.json"))?)
            .map_err(|e| format!("invalid artifact manifest: {e}"))?;
        if manifest.get("artifact_kind").and_then(Value::as_str) != Some(GEN1_KIND) {
            return Err(format!("{path} is not a {GEN1_KIND} artifact"));
        }
        let manifest_digest = manifest.get("model_digest").and_then(Value::as_str);
        if manifest_digest != Some(digest) {
            return Err(format!("model digest mismatch for {path}"));
        }
        let decision = checked_file(dir, &manifest, "decision_schema.json")?;
        let value = checked_file(dir, &manifest, "stable_value_schema.json")?;
        let schemas = Schemas::from_json(&utf8(&decision)?, &utf8(&value)?)
            .map_err(|e| format!("the tensor schemas do not load: {e}"))?;

        let weights = weights_file(dir);
        let net = Net::load(&weights).map_err(|e| {
            format!(
                "{e}; the weights come from the converted file {} (tools/conferencia/bot/exportar_rede.py, branch python-tools)",
                weights.display()
            )
        })?;
        let source = net.source();
        let (weights_sha, weights_length) = manifest_file(&manifest, "weights.pt")?;
        // The original `weights.pt` is not read (the network comes from the converted one), but, if the folder has it
        // (Python's has), it must be the manifest's: Python always checks it.
        if dir.join("weights.pt").exists() {
            checked_file(dir, &manifest, "weights.pt")?;
        }
        if source.model_digest != digest
            || source.weights_pt_sha256 != weights_sha
            || source.weights_pt_length != weights_length
        {
            return Err(format!(
                "{} was not exported from the artifact {path} (digest {})",
                weights.display(),
                source.model_digest
            ));
        }
        let heroes = manifest
            .get("supported_heroes")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|h| h.as_str().map(str::to_string))
                    .collect::<HashSet<_>>()
            })
            .filter(|set| !set.is_empty())
            .ok_or("the manifest has no supported heroes")?;
        let pool = NetPool::new(Arc::new(net), schemas, ceiling)
            .map_err(|e| format!("the net does not match its schemas: {e}"))?;
        Ok(HybridModel {
            pool: Arc::new(pool),
            digest: digest.to_string(),
            heroes,
        })
    }

    pub fn pool(&self) -> &Arc<NetPool> {
        &self.pool
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The scope of Python's `_gen1_requirements`: map `forgotten_island`, type `LONG` and the manifest's
    /// heroes. Outside it each Python leaf raises `ArtifactError`.
    pub fn scope(&self, game: &Game) -> Result<(), String> {
        if game.board.map_id != SCOPE_MAP {
            return Err(format!(
                "observation map does not match runtime requirements ({} is not {SCOPE_MAP})",
                game.board.map_id
            ));
        }
        if game.game_type != GameType::Long {
            return Err(
                "observation game type does not match runtime requirements (not LONG)".into(),
            );
        }
        match game.heroes.iter().find(|h| !self.heroes.contains(&h.name)) {
            Some(hero) => Err(format!(
                "Gen1 runtime has unsupported required hero scope ({})",
                hero.name
            )),
            None => Ok(()),
        }
    }
}

fn utf8(bytes: &[u8]) -> Result<String, String> {
    String::from_utf8(bytes.to_vec()).map_err(|e| format!("not UTF-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_splits_like_rpartition() {
        assert_eq!(split_spec("a/b:c"), ("a/b", "c"));
        assert_eq!(split_spec("a:b:c"), ("a:b", "c"));
        assert_eq!(split_spec("solo"), ("", "solo"));
    }

    #[test]
    fn the_weights_file_sits_beside_the_artifact_directory() {
        assert_eq!(
            weights_file(Path::new("runs/gen1/h3-b-model")),
            PathBuf::from("runs/gen1/h3-b-model.goa2net")
        );
        assert_eq!(
            weights_file(Path::new("runs/gen1/h3-b-model/")),
            PathBuf::from("runs/gen1/h3-b-model.goa2net")
        );
        assert_eq!(
            weights_file(Path::new("h3-b-model")),
            PathBuf::from("h3-b-model.goa2net")
        );
    }
}
