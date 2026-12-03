//! WP-0359 (decision store-port, VV-0356-TD-005): the Sourcebook store port over the engine's
//! store client. Sourcebook crates reach the store only through `voxvulgi_kernel::StorePort`;
//! this is the one engine file that implements it. Nothing here changes an engine row.

use serde_json::Value;
use voxvulgi_kernel::lock_order::{self, LockLevel};
use voxvulgi_kernel::schema::is_additive;
use voxvulgi_kernel::{StoreError, StorePort};

use crate::surreal_trial::SurrealTrial;

/// Maps the engine's error texts (`surreal_trial.rs` query) to typed store errors. The engine
/// drops THROW texts, so a refused statement is only ever "SurrealDB statement failed".
pub fn map_engine_error(error: String) -> StoreError {
    if error.contains("storage is slow") {
        StoreError::Slow(error)
    } else if error.contains("SurrealDB transaction conflicted") {
        StoreError::Conflict
    } else if error.contains("SurrealDB statement failed") || error.contains("SurrealDB refused the request")
        || error.contains("Could not encode the SurrealDB request")
    {
        StoreError::Refused(error)
    } else if error.contains("Invalid SurrealDB response") {
        StoreError::Decode(error)
    } else {
        StoreError::Unavailable(error)
    }
}

/// The one request a commit sends: the statements inside one transaction. A request holding
/// BEGIN is never retried by the engine (it is not a read).
pub fn commit_request(sql: &str) -> String {
    format!("BEGIN TRANSACTION; {} COMMIT TRANSACTION;", sql.trim())
}

/// The results of the statements of `sql`: the engine answers one result for BEGIN and one for
/// COMMIT around them (SurrealDB 4.0.1, proven by the host store test).
fn inner_results(mut results: Vec<Value>) -> Result<Vec<Value>, StoreError> {
    if results.len() < 2 {
        return Err(StoreError::Decode("the commit answer lacks its BEGIN and COMMIT results".into()));
    }
    results.pop();
    results.remove(0);
    Ok(results)
}

impl StorePort for SurrealTrial {
    fn read(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        self.query(sql, params).map_err(map_engine_error)
    }

    fn commit(&self, sql: &str, params: Value) -> Result<Vec<Value>, StoreError> {
        inner_results(self.query(&commit_request(sql), params).map_err(map_engine_error)?)
    }

    fn define(&self, statements: &[&str]) -> Result<(), StoreError> {
        if let Some(refused) = statements.iter().find(|statement| !is_additive(statement)) {
            return Err(StoreError::Refused(format!("not an additive Sourcebook definition: {refused}")));
        }
        for statement in statements {
            self.query(statement, serde_json::json!({})).map_err(map_engine_error)?;
        }
        Ok(())
    }

    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
        let _level = lock_order::enter(LockLevel::EngineWrite);
        let _writes = self.lock_trial_work().map_err(StoreError::Unavailable)?;
        work()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offline_store() -> SurrealTrial {
        // Never contacted: the port is closed and the tests below send no request.
        SurrealTrial::connect_for_store_test(9, "test-token".into(), "0123456789abcdef0123456789abcdef".into()).unwrap()
    }

    #[test]
    fn wp0359_port_maps_engine_errors() {
        let cases = [
            ("SurrealDB request failed (SELECT x): storage is slow: no answer within 60 s", "slow"),
            ("SurrealDB request failed (SELECT x): storage is slow: the answer did not arrive within 60 s", "slow"),
            ("SurrealDB transaction conflicted", "conflict"),
            ("SurrealDB statement failed", "refused"),
            ("SurrealDB refused the request", "refused"),
            ("Could not encode the SurrealDB request", "refused"),
            ("Invalid SurrealDB response", "decode"),
            ("Could not read the SurrealDB response", "unavailable"),
            ("SurrealDB request failed (SELECT x): Connection refused", "unavailable"),
            ("SurrealDB worker writer lock poisoned", "unavailable"),
        ];
        for (text, want) in cases {
            let got = match map_engine_error(text.to_owned()) {
                StoreError::Slow(_) => "slow",
                StoreError::Conflict => "conflict",
                StoreError::Refused(_) => "refused",
                StoreError::Decode(_) => "decode",
                StoreError::Unavailable(_) => "unavailable",
            };
            assert_eq!(got, want, "{text}");
        }
    }

    #[test]
    fn wp0359_port_commit_wraps_once() {
        let request = commit_request("  LET $a = 1; RETURN $a;  ");
        assert_eq!(request, "BEGIN TRANSACTION; LET $a = 1; RETURN $a; COMMIT TRANSACTION;");
        assert_eq!(request.matches("BEGIN TRANSACTION").count(), 1);
        assert_eq!(request.matches("COMMIT TRANSACTION").count(), 1);
        // The engine retries only requests without a write keyword; BEGIN is one, so a commit
        // is sent exactly once.
        assert!(request.to_ascii_uppercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "BEGIN"));
        let inner = inner_results(vec![Value::Null, serde_json::json!(1), serde_json::json!([0]), Value::Null]).unwrap();
        assert_eq!(inner, vec![serde_json::json!(1), serde_json::json!([0])]);
        assert!(matches!(inner_results(vec![Value::Null]), Err(StoreError::Decode(_))));
    }

    #[test]
    fn wp0359_port_define_refuses_non_additive() {
        let store = offline_store();
        for bad in [
            "DEFINE TABLE sb_item SCHEMALESS;",
            "DEFINE TABLE IF NOT EXISTS library_item SCHEMALESS;",
            "DEFINE INDEX IF NOT EXISTS idx_sb_item_hash ON sb_item FIELDS hash CONCURRENTLY;",
            "REMOVE TABLE sb_item;",
            "DEFINE TABLE IF NOT EXISTS sb_a SCHEMALESS; DEFINE TABLE IF NOT EXISTS sb_b SCHEMALESS;",
        ] {
            // Refused before any request: the closed port would answer Unavailable instead.
            match store.define(&["DEFINE TABLE IF NOT EXISTS sb_ok SCHEMALESS;", bad]) {
                Err(StoreError::Refused(reason)) => assert!(reason.contains("not an additive"), "{reason}"),
                other => panic!("{bad}: {other:?}"),
            }
        }
    }

    #[test]
    fn wp0359_port_engine_lock_enters_lock_order() {
        let store = offline_store();
        let mut seen = Vec::new();
        store.with_engine_write_lock(&mut || {
            seen = lock_order::held();
            // The engine's write mutex is held: another taker cannot get it now.
            assert!(store.writes.try_lock().is_err());
            Ok(())
        }).unwrap();
        assert_eq!(seen, vec![LockLevel::EngineWrite]);
        assert!(lock_order::held().is_empty());
        assert!(store.writes.try_lock().is_ok());
    }

    #[test]
    #[should_panic(expected = "lock order violated: EngineWrite then SaveLock")]
    fn wp0359_port_engine_lock_refuses_the_save_lock_inside() {
        let store = offline_store();
        let _ = store.with_engine_write_lock(&mut || {
            let _save = lock_order::enter(LockLevel::SaveLock);
            Ok(())
        });
    }
}
