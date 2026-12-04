//! Engine-free read helpers over [`StorePort`] (WP-0360, VV-0360-TD-003): typed reads, counts and
//! the decode error. Bodies as the host's `port_ext.rs` had them; the host keeps `engine_error` and
//! re-exports these, and `voxvulgi_sourcebook` uses them directly.

use crate::error::SbError;
use crate::store::{StoreError, StorePort};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

/// Statement `index` of a read, decoded.
pub fn read_at<T: DeserializeOwned>(port: &dyn StorePort, sql: &str, params: Value, index: usize) -> Result<T, SbError> {
    let mut results = port.read(sql, params)?;
    let value = results.get_mut(index).map(Value::take).ok_or_else(|| decode("a statement result is missing"))?;
    serde_json::from_value(value).map_err(|error| decode(&error.to_string()))
}

/// The last statement of a read, decoded.
pub fn read_last<T: DeserializeOwned>(port: &dyn StorePort, sql: &str, params: Value) -> Result<T, SbError> {
    let mut results = port.read(sql, params)?;
    let value = results.pop().ok_or_else(|| decode("no statement result"))?;
    serde_json::from_value(value).map_err(|error| decode(&error.to_string()))
}

pub fn decode(why: &str) -> SbError {
    SbError::from(StoreError::Decode(why.to_owned()))
}

/// A row count: `SELECT count() ... GROUP ALL` answers `[{count}]` or `[]`.
pub fn count_of(port: &dyn StorePort, sql: &str, params: Value) -> Result<u64, SbError> {
    let rows: Vec<Value> = read_last(port, sql, params)?;
    Ok(rows.first().and_then(|row| row["count"].as_u64()).unwrap_or(0))
}

pub fn no_params() -> Value {
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use std::path::Path;
    use std::sync::Mutex;

    /// Answers each read with the given results and records the requests.
    struct Canned {
        answer: Result<Vec<Value>, StoreError>,
        seen: Mutex<Vec<(String, Value)>>,
    }

    impl StorePort for Canned {
        fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
            self.seen.lock().unwrap().push((sql.to_owned(), params));
            self.answer.clone()
        }
        fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
            unreachable!("store_ext only reads")
        }
        fn define(&self, _: &[&str]) -> Result<(), StoreError> {
            unreachable!("store_ext only reads")
        }
        fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
            work()
        }
    }

    fn canned(answer: Result<Vec<Value>, StoreError>) -> Canned {
        Canned { answer, seen: Mutex::new(Vec::new()) }
    }

    /// The function bodies of `src` (one `fn` item each, signature line through its closing brace),
    /// with `pub(crate) ` and `pub ` removed, keyed by name.
    fn bodies(src: &str) -> std::collections::BTreeMap<String, String> {
        let src = src.replace("\r\n", "\n");
        let mut out = std::collections::BTreeMap::new();
        let lines: Vec<&str> = src.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i].trim_start();
            let stripped = line.trim_start_matches("pub(crate) ").trim_start_matches("pub ");
            if let Some(rest) = stripped.strip_prefix("fn ") {
                let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                let mut body = vec![stripped.to_owned()];
                let mut j = i;
                while !lines[j].starts_with('}') && j + 1 < lines.len() {
                    j += 1;
                    body.push(lines[j].to_owned());
                }
                out.insert(name, body.join("\n"));
                i = j;
            }
            i += 1;
        }
        out
    }

    #[test]
    fn wp0360_store_ext_matches_host_helpers() {
        // Behaviour: decoded statements, the decode error, counts and empty params.
        let port = canned(Ok(vec![json!([1, 2]), json!({"a": "b"}), json!([{"count": 7}])]));
        let first: Vec<u64> = read_at(&port, "SQL", json!({"x": 1}), 0).unwrap();
        assert_eq!(first, vec![1, 2]);
        let last: Vec<Value> = read_last(&port, "SQL", no_params()).unwrap();
        assert_eq!(last, vec![json!({"count": 7})]);
        assert_eq!(count_of(&port, "SQL", no_params()).unwrap(), 7);
        assert_eq!(port.seen.lock().unwrap()[0], ("SQL".to_owned(), json!({"x": 1})));
        assert_eq!(no_params(), json!({}));
        let missing = read_at::<Value>(&port, "SQL", no_params(), 5).unwrap_err();
        assert_eq!(missing.code, ErrorCode::StoreRefused);
        assert!(missing.message.contains("a statement result is missing"), "{}", missing.message);
        let wrong = read_at::<Vec<u64>>(&port, "SQL", no_params(), 1).unwrap_err();
        assert_eq!(wrong.code, ErrorCode::StoreRefused);
        assert_eq!(count_of(&canned(Ok(vec![json!([])])), "SQL", no_params()).unwrap(), 0, "GROUP ALL over no rows answers []");
        assert_eq!(read_last::<Value>(&canned(Ok(vec![])), "SQL", no_params()).unwrap_err().code, ErrorCode::StoreRefused);
        assert_eq!(read_last::<Value>(&canned(Err(StoreError::Conflict)), "SQL", no_params()).unwrap_err().code, ErrorCode::StoreConflict);
        assert_eq!(decode("why").code, ErrorCode::StoreRefused);

        // Text: while the host still defines a helper itself (before WP-0360 MT-03 makes port_ext.rs
        // re-export this module), its body equals this module's body; once it re-exports, the
        // re-export names this module.
        let host = Path::new(env!("CARGO_MANIFEST_DIR")).join("../voxvulgi_sourcebook_host/src/port_ext.rs");
        let host_text = std::fs::read_to_string(&host).expect("host port_ext.rs");
        let mine = bodies(include_str!("store_ext.rs").split("#[cfg(test)]").next().unwrap());
        let theirs = bodies(&host_text);
        let names = ["read_at", "read_last", "decode", "count_of", "no_params"];
        for name in names {
            assert!(mine.contains_key(name), "store_ext defines {name}");
            match theirs.get(name) {
                Some(body) => assert_eq!(body, &mine[name], "host port_ext.rs {name} differs from store_ext"),
                None => assert!(
                    host_text.contains("voxvulgi_kernel::store_ext") && host_text.contains(name),
                    "host port_ext.rs neither defines nor re-exports {name}"
                ),
            }
        }
        assert!(theirs.contains_key("engine_error") || host_text.contains("engine_error"), "the host keeps engine_error");
    }
}
