//! The seeds and the identity of the generator's game (B10).
//!
//! Reference: `derive_native_generation_seed` and `_game_identity` in
//! `automata/training/native_generation.py`, `native_game_id` in `native_dataset.py`.
//!
//! **Seeds.** Each team has three streams (`SEARCH`, `ACTION`, `ENVIRONMENT`), each one with the
//! SHA-256 of the canonical JSON (keys in order, no space) of `{recipe, namespace, world_seed,
//! stream}`, read as a 256-bit integer, most significant first. The hybrid generator uses
//! `SEARCH` (the search seed) and `ENVIRONMENT` (the team's rule of thumb); `ACTION` only serves
//! the search that samples the visits, which the hybrid does not use.
//!
//! **Identity.** The `game_id` is the SHA-256 of the canonical JSON of the game's fields (Python's
//! computation, equal); the `search_config_id` and the `generator_config_id` are the Rust generator's (the text
//! that summarizes them is another, the Python generator's depends on its own class configuration).

use goa2::domain::board::Team;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

/// The seed recipe (`_SEED_RECIPE`).
pub const SEED_RECIPE: &str =
    "sha256(native-gen1-generation-stream-v1,namespace,world-seed,stream)";

/// A team's draw streams.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Stream {
    Search,
    Action,
    Environment,
}

impl Stream {
    fn name(self) -> &'static str {
        match self {
            Stream::Search => "SEARCH",
            Stream::Action => "ACTION",
            Stream::Environment => "ENVIRONMENT",
        }
    }
}

/// `json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)`.
pub fn canonical(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                let mut out = Map::new();
                for key in keys {
                    out.insert(key.clone(), sorted(&map[key]));
                }
                Value::Object(out)
            }
            Value::Array(list) => Value::Array(list.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    // A `Value` is always writable (no number that is not finite: `serde_json` refuses them).
    serde_json::to_string(&sorted(value)).unwrap_or_default()
}

/// The SHA-256 of a text, in lowercase hexadecimal.
pub fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The 256-bit seed of the `stream` stream of team `side` in game `world_seed`, in bytes (most
/// significant first), which is what `PyRandom::from_magnitude_be` and `SearchBotConfig` ask for.
pub fn derive(namespace: &str, world_seed: u64, side: Team, stream: Stream) -> [u8; 32] {
    let payload = json!({
        "recipe": SEED_RECIPE,
        "namespace": namespace,
        "world_seed": world_seed,
        "stream": format!("{}_{}", side.name(), stream.name()),
    });
    Sha256::digest(canonical(&payload).as_bytes()).into()
}

/// The game's identity (`NativeGameIdentity`), as `meta.json` stores it in `game`.
#[derive(Clone, Debug)]
pub struct Identity {
    pub world_seed: u64,
    pub map_id: String,
    pub game_type: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub generation_id: String,
    pub source_revision: String,
    pub dirty_tree_hash: String,
    pub source_model_digest: String,
    pub search_config_id: String,
    pub generator_config_id: String,
}

impl Identity {
    /// `native_game_id`.
    pub fn game_id(&self) -> String {
        let mut values = self.fields();
        values.insert("namespace".into(), json!("native-game-v1"));
        sha256_hex(&canonical(&Value::Object(values)))
    }

    fn fields(&self) -> Map<String, Value> {
        let mut map = Map::new();
        for (key, value) in [
            ("world_seed", json!(self.world_seed)),
            ("map_id", json!(self.map_id)),
            ("game_type", json!(self.game_type)),
            ("red_composition", json!(self.red)),
            ("blue_composition", json!(self.blue)),
            ("generation_id", json!(self.generation_id)),
            ("source_revision", json!(self.source_revision)),
            ("dirty_tree_hash", json!(self.dirty_tree_hash)),
            ("source_model_digest", json!(self.source_model_digest)),
            ("search_config_id", json!(self.search_config_id)),
            ("generator_config_id", json!(self.generator_config_id)),
        ] {
            map.insert(key.into(), value);
        }
        map
    }

    /// The `meta.json`'s `game`: `game_id` first, then the fields in Python's order.
    pub fn json(&self) -> Value {
        let mut map = Map::new();
        map.insert("game_id".into(), json!(self.game_id()));
        map.extend(self.fields());
        Value::Object(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The values come from Python's `derive_native_generation_seed` (the same computation, run on the
    /// reference) for the namespace `gen1-npz-v1`.
    #[test]
    fn the_seeds_are_the_pythons_digests() {
        let ns = "gen1-npz-v1";
        let cases = [
            (
                7000,
                Team::Red,
                Stream::Search,
                "5d3b3ee68e7ed1e423cb97feac9adbe80473b0cc709216970c3bcddd32c65772",
            ),
            (
                7000,
                Team::Blue,
                Stream::Environment,
                "2cc4a5032280255e3386359473bc62c88c9825c1a0c2fe3530f99f2fdca1b136",
            ),
            (
                1_000_000,
                Team::Red,
                Stream::Action,
                "b03774919972671126190e43d760b488175164ba899cf91a4b47cf394055e493",
            ),
        ];
        for (seed, side, stream, want) in cases {
            assert_eq!(hex(&derive(ns, seed, side, stream)), want);
        }
    }

    #[test]
    fn the_game_id_is_the_pythons_digest() {
        let id = Identity {
            world_seed: 7000,
            map_id: "forgotten_island".into(),
            game_type: "LONG".into(),
            red: vec!["Arien".into()],
            blue: vec!["Brogan".into()],
            generation_id: "gen1-npz-v1:x".into(),
            source_revision: "rev".into(),
            dirty_tree_hash: "clean".into(),
            source_model_digest: "ab".repeat(32),
            search_config_id: "cd".repeat(32),
            generator_config_id: "ef".repeat(32),
        };
        assert_eq!(
            id.game_id(),
            "c3dfa3c5b9a340ba37994b740938f1854b40d16e1f05365cae1c3a6cdb159349"
        );
        let json = id.json();
        assert_eq!(json["game_id"], id.game_id());
        let keys: Vec<&String> = json
            .as_object()
            .map(|m| m.keys().collect())
            .unwrap_or_default();
        assert_eq!(keys[0], "game_id");
        assert_eq!(keys[1], "world_seed");
        assert_eq!(keys.len(), 12);
    }

    #[test]
    fn canonical_json_sorts_keys_and_has_no_spaces() {
        let v = json!({"b": [1, {"z": 1, "a": 2}], "a": "x"});
        assert_eq!(canonical(&v), r#"{"a":"x","b":[1,{"a":2,"z":1}]}"#);
    }
}
