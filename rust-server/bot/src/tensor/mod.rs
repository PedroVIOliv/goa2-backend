//! A tradução da posição para a rede (B4): do estado do motor aos tensores que o treino do Python
//! grava, idênticos bit a bit (as linhas `t/…`, `r/…`, `d/…`, `c/…`, `v/…` dos `.npz`).
//!
//! - `schema`: os dois esquemas do modelo (`decision_schema.json`, `stable_value_schema.json`);
//! - `blake2b`, `hash`: o hash de texto das colunas `hashed`, à mão;
//! - `canon`: o JSON canônico (a ordem das cartas viradas).
//!
//! Referência: `automata/observation/` e `automata/models/shared_encoder/schema/` do Python.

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
