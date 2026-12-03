//! The store port (decision store-port): the host implements it for the engine's store client
//! in `product/engine/src/sourcebook_port.rs`; Sourcebook crates see only this trait.

use crate::error::{ErrorCode, SbError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The store answered too slowly ("storage is slow").
    Slow(String),
    /// The transaction conflicted with another writer.
    Conflict,
    /// A statement failed or was refused.
    Refused(String),
    /// The store could not be reached.
    Unavailable(String),
    /// The answer could not be read.
    Decode(String),
}

impl From<StoreError> for SbError {
    fn from(error: StoreError) -> SbError {
        match error {
            StoreError::Slow(detail) => SbError::new(
                ErrorCode::StoreSlow,
                format!("The library store is answering slowly; wait a moment and try again ({detail})."),
            ),
            StoreError::Conflict => SbError::new(
                ErrorCode::StoreConflict,
                "Another change reached the library store at the same time; try again.",
            ),
            StoreError::Refused(detail) => SbError::new(
                ErrorCode::StoreRefused,
                format!("The library store refused the change; check Diagnostics ({detail})."),
            ),
            StoreError::Unavailable(detail) => SbError::new(
                ErrorCode::StoreUnavailable,
                format!("The library store is not reachable; restart VoxVulgi ({detail})."),
            ),
            StoreError::Decode(detail) => SbError::new(
                ErrorCode::StoreRefused,
                format!("The library store sent an answer Sourcebook cannot read; check Diagnostics ({detail})."),
            ),
        }
    }
}

/// Access to the one SurrealDB store.
///
/// - `read` sends `sql` once as given (the engine retries a request that only reads) and returns
///   one result per statement.
/// - `commit` sends `BEGIN TRANSACTION; {sql} COMMIT TRANSACTION;` exactly once and returns the
///   results of the statements of `sql` (without BEGIN and COMMIT).
/// - `define` validates every statement with [`crate::schema::is_additive`] and sends each as its
///   own request (no CONCURRENTLY).
/// - `with_engine_write_lock` calls `lock_order::enter(LockLevel::EngineWrite)`, then holds the
///   engine's write mutex while `work` runs.
pub trait StorePort: Send + Sync {
    fn read(&self, sql: &str, params: serde_json::Value) -> Result<Vec<serde_json::Value>, StoreError>;
    fn commit(&self, sql: &str, params: serde_json::Value) -> Result<Vec<serde_json::Value>, StoreError>;
    fn define(&self, statements: &[&str]) -> Result<(), StoreError>;
    fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_store_error_to_sb_error() {
        let cases = [
            (StoreError::Slow("storage is slow".into()), ErrorCode::StoreSlow),
            (StoreError::Conflict, ErrorCode::StoreConflict),
            (StoreError::Refused("SurrealDB statement failed".into()), ErrorCode::StoreRefused),
            (StoreError::Unavailable("connection refused".into()), ErrorCode::StoreUnavailable),
            (StoreError::Decode("expected array".into()), ErrorCode::StoreRefused),
        ];
        for (store, code) in cases {
            let error: SbError = store.into();
            assert_eq!(error.code, code);
            assert!(error.message.ends_with('.'), "{}", error.message);
            assert!(error.retry_after_ms.is_none());
        }
    }

    struct Dummy;
    impl StorePort for Dummy {
        fn read(&self, _: &str, _: serde_json::Value) -> Result<Vec<serde_json::Value>, StoreError> {
            Ok(vec![])
        }
        fn commit(&self, _: &str, _: serde_json::Value) -> Result<Vec<serde_json::Value>, StoreError> {
            Ok(vec![])
        }
        fn define(&self, _: &[&str]) -> Result<(), StoreError> {
            Ok(())
        }
        fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
            work()
        }
    }

    #[test]
    fn wp0359_store_port_is_object_safe() {
        let port: std::sync::Arc<dyn StorePort> = std::sync::Arc::new(Dummy);
        let mut ran = false;
        port.with_engine_write_lock(&mut || {
            ran = true;
            Ok(())
        })
        .unwrap();
        assert!(ran);
    }
}
