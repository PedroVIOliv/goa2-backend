//! Applies an RFC 6902 patch like the frontend's `jsonPatch.ts` (`add`, `remove`, `replace`, `move`,
//! `copy`). Tests only: included by `src/shares.rs` (unit) and `tests/share.rs` via `#[path]`.

use serde_json::Value;

pub fn apply_patch(doc: &mut Value, ops: &[Value]) {
    fn tokens(pointer: &str) -> Vec<String> {
        if pointer.is_empty() {
            return Vec::new();
        }
        pointer[1..]
            .split('/')
            .map(|t| t.replace("~1", "/").replace("~0", "~"))
            .collect()
    }
    fn parent<'a>(doc: &'a mut Value, tokens: &[String]) -> &'a mut Value {
        let mut node = doc;
        for token in tokens {
            node = match node {
                Value::Array(a) => &mut a[token.parse::<usize>().unwrap()],
                Value::Object(o) => o.get_mut(token).unwrap(),
                _ => panic!("the path does not resolve"),
            };
        }
        node
    }
    fn remove_at(doc: &mut Value, pointer: &str) -> Value {
        let t = tokens(pointer);
        let (last, init) = t.split_last().unwrap();
        match parent(doc, init) {
            Value::Array(a) => a.remove(last.parse::<usize>().unwrap()),
            Value::Object(o) => o.shift_remove(last).unwrap(),
            _ => panic!("the path does not resolve"),
        }
    }
    fn insert_at(doc: &mut Value, pointer: &str, value: Value, replace: bool) {
        let t = tokens(pointer);
        let Some((last, init)) = t.split_last() else {
            *doc = value;
            return;
        };
        match parent(doc, init) {
            Value::Array(a) => {
                let i = if last == "-" {
                    a.len()
                } else {
                    last.parse::<usize>().unwrap()
                };
                if replace {
                    a[i] = value;
                } else {
                    a.insert(i, value);
                }
            }
            Value::Object(o) => {
                o.insert(last.clone(), value);
            }
            _ => panic!("the path does not resolve"),
        }
    }
    for op in ops {
        let kind = op["op"].as_str().unwrap();
        let path = op["path"].as_str().unwrap();
        match kind {
            "add" => insert_at(doc, path, op["value"].clone(), false),
            "replace" => insert_at(doc, path, op["value"].clone(), true),
            "remove" => {
                remove_at(doc, path);
            }
            "move" => {
                let v = remove_at(doc, op["from"].as_str().unwrap());
                insert_at(doc, path, v, false);
            }
            "copy" => {
                let from = tokens(op["from"].as_str().unwrap());
                let (last, init) = from.split_last().unwrap();
                let v = match parent(doc, init) {
                    Value::Array(a) => a[last.parse::<usize>().unwrap()].clone(),
                    Value::Object(o) => o[last].clone(),
                    _ => panic!(),
                };
                insert_at(doc, path, v, false);
            }
            other => panic!("op {other}"),
        }
    }
}
