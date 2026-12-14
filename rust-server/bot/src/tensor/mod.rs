//! The translation of the position for the network (B4): from the engine's state to the tensors that Python's training
//! records, bit-for-bit identical (the `t/…`, `r/…`, `d/…`, `c/…`, `v/…` rows of the `.npz`).
//!
//! - `schema`: the model's two schemas (`decision_schema.json`, `stable_value_schema.json`);
//! - `blake2b`, `hash`: the text hash of the `hashed` columns, by hand;
//! - `canon`: the canonical JSON (the order of the turned cards).
//!
//! Reference: Python's `automata/observation/` and `automata/models/shared_encoder/schema/`.

pub mod blake2b;
pub mod boundary;
pub mod canon;
pub mod decision;
pub mod direct;
pub mod hash;
pub mod kinds;
pub mod map;
pub mod plan;
pub mod row;
pub mod schema;
pub mod translate;
