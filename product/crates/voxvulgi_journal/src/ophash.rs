//! The canonical operation hash (WP-0363 MT-01 S2, decision split-first), moved as it was from
//! the host's `lib.rs`; the host re-exports `canonical_sha256`.

use std::collections::BTreeMap;

use serde_json::Value;

/// Lowercase hex SHA-256 of the canonical JSON of `value` (object keys sorted at every level).
pub fn canonical_sha256(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let ordered: BTreeMap<&String, Value> = map.iter().map(|(k, v)| (k, sorted(v))).collect();
                Value::Object(ordered.into_iter().map(|(k, v)| (k.clone(), v)).collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    hex::encode(Sha256::digest(serde_json::to_vec(&sorted(value)).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_canonical_hash_ignores_key_order() {
        let a = serde_json::json!({"b": 1, "a": {"y": [1, {"d": 1, "c": 2}], "x": null}});
        let b = serde_json::json!({"a": {"x": null, "y": [1, {"c": 2, "d": 1}]}, "b": 1});
        assert_eq!(canonical_sha256(&a), canonical_sha256(&b));
        assert_ne!(canonical_sha256(&a), canonical_sha256(&serde_json::json!({"b": 2})));
        assert_eq!(canonical_sha256(&a).len(), 64);
    }
}
