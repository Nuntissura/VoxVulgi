//! What is left of the SQLite runtime status module: the error the retired seam functions return.

/// WP-0353: message returned for every SQLite open once a SurrealDB desktop owns the profile.
pub const APPLICATION_SQLITE_RETIRED_MESSAGE: &str =
    "This action still depends on the retired SQLite database and is not available in the SurrealDB build yet";

/// WP-0354 MT-04: the error every application-SQLite open returns in a SurrealDB desktop. The
/// `*_retired.rs` files use it so a build without the SQLite modules reports the same failure.
pub(crate) fn retired_sqlite_error() -> crate::EngineError {
    crate::EngineError::DatabaseRuntime(APPLICATION_SQLITE_RETIRED_MESSAGE.into())
}
