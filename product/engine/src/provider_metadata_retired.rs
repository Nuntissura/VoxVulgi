//! WP-0354: what the shared yt-dlp ingest gets where it used to write provider metadata to SQLite.
//!
//! Until MT-04 a SurrealDB desktop linked the SQLite function, which validated the observation and
//! then failed at its database open with the retired-SQLite error. The body below is that outcome.
use super::*;
use crate::database_status::retired_sqlite_error;
use crate::paths::AppPaths;

/// `upsert_provider_metadata`: validation first, then the retired write.
pub fn upsert_provider_metadata(
    _paths: &AppPaths,
    observation: ProviderMetadataObservation,
) -> Result<ProviderMetadataUpsertReceipt> {
    normalize_provider_metadata_observation(observation)?;
    Err(retired_sqlite_error())
}
