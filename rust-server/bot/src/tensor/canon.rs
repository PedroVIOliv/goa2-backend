//! `json.dumps(valor, sort_keys=True, separators=(",", ":"))` do Python (o `_canonical` do
//! codificador de grafo): a chave de ordem das cartas viradas, que a numeração das cartas anônimas
//! segue. Chaves em ordem de ponto de código (o mesmo que a ordem dos bytes do UTF-8), texto só
//! em ASCII (`ensure_ascii`: o resto vira `\uXXXX`, com par substituto fora do plano básico).
//!
//! Só inteiros, texto, booleanos, nulo, listas e objetos aparecem numa carta da visão; um decimal
//! sairia na forma do `serde_json`, que pode diferir da do Python (`repr`).

use serde_json::Value;
use std::fmt::Write;

fn string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (' '..='~').contains(&c) => out.push(c),
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

/// O texto canônico de `value`, acrescentado a `out`.
pub fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => {
            let _ = write!(out, "{n}");
        }
        Value::String(s) => string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                string(out, key);
                out.push(':');
                canonical(&map[key.as_str()], out);
            }
            out.push('}');
        }
    }
}
