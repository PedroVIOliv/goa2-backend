//! Python's `json.dumps(value, sort_keys=True, separators=(",", ":"))` (the graph encoder's
//! `_canonical`): the ordering key of the turned cards, which the numbering of the anonymous cards
//! follows. Keys in code point order (the same as the UTF-8 byte order), text in ASCII
//! only (`ensure_ascii`: the rest becomes `\uXXXX`, with a surrogate pair outside the basic plane).
//!
//! Only integers, text, booleans, null, lists and objects appear in a view card; a decimal
//! would come out in `serde_json`'s form, which may differ from Python's (`repr`).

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

/// The canonical text of `value`, appended to `out`.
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
