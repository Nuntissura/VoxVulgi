//! WP-0354 MT-04: what `provider_metadata_sqlite.rs` returns to shared callers in a SurrealDB desktop.
//!
//! Compiled only with feature `surreal_only`, in place of `provider_metadata_sqlite.rs`. Before this
//! file the SurrealDB desktop linked the SQLite function, which validated the observation and then
//! failed at its database open with the retired-SQLite error. The body below is that outcome with
//! the SQLite code removed. MT-05 inlines it at the call site and deletes this file.
use super::*;
use crate::database_status::retired_sqlite_error;
use crate::paths::AppPaths;

/// `provider_metadata_sqlite::upsert_provider_metadata`: validation first, then the retired write.
pub fn upsert_provider_metadata(
    _paths: &AppPaths,
    observation: ProviderMetadataObservation,
) -> Result<ProviderMetadataUpsertReceipt> {
    normalize_provider_metadata_observation(observation)?;
    Err(retired_sqlite_error())
}
