use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabaseMode {
    Read,
    Write,
    Maintenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DatabasePriority {
    Foreground,
    Background,
    Maintenance,
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveDatabaseOperation {
    pub operation_id: u64,
    pub lane: String,
    pub operation: String,
    pub request_id: Option<String>,
    pub mode: DatabaseMode,
    pub priority: DatabasePriority,
    pub enqueued_at_ms: u64,
    pub admitted_at_ms: Option<u64>,
    pub queue_wait_ms: Option<u64>,
    pub worker_id: Option<String>,
    pub batch_identity: Option<String>,
    pub transaction_behavior: Option<String>,
    pub phase_ms: BTreeMap<String, u64>,
    pub row_count: Option<u64>,
    /// Bytes SQLite read from the database/WAL/journal files on the operation's thread while its
    /// context was open (read-counting VFS); recorded when the context closes on that thread.
    pub file_bytes_read: Option<u64>,
    pub native_diagnostics: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatabaseOperationReceipt {
    pub operation_id: u64,
    pub lane: String,
    pub operation: String,
    pub request_id: Option<String>,
    pub mode: DatabaseMode,
    pub priority: DatabasePriority,
    pub enqueued_at_ms: u64,
    pub admitted_at_ms: Option<u64>,
    pub finished_at_ms: u64,
    pub queue_wait_ms: Option<u64>,
    pub execution_ms: Option<u64>,
    pub retry_count: u32,
    pub outcome: String,
    pub batch_identity: Option<String>,
    pub transaction_behavior: Option<String>,
    pub phase_ms: BTreeMap<String, u64>,
    pub row_count: Option<u64>,
    pub file_bytes_read: Option<u64>,
    pub native_diagnostics: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DatabaseRuntimeSnapshot {
    pub connection_reuse: Option<ConnectionReuseProof>,
    pub checkpoint_maintenance: CheckpointMaintenanceHealth,
    pub database_path: PathBuf,
    pub sqlite_version: String,
    pub sqlite_version_number: i32,
    pub sqlite_source_id: String,
    pub writer_capacity: usize,
    pub waiting_writers: usize,
    pub writer_active: bool,
    pub read_executor_limit: usize,
    pub read_admission_capacity: usize,
    pub active_readers: usize,
    pub waiting_readers: usize,
    pub shutting_down: bool,
    pub active_operations: Vec<ActiveDatabaseOperation>,
    pub recent_receipts: Vec<DatabaseOperationReceipt>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WalHealth {
    pub connection_reuse: Option<ConnectionReuseProof>,
    pub checkpoint_maintenance: CheckpointMaintenanceHealth,
    pub database_path: PathBuf,
    pub wal_path: PathBuf,
    pub wal_bytes: u64,
    pub shm_bytes: u64,
    pub active_readers: usize,
    pub writer_active: bool,
    pub waiting_writers: usize,
    pub oldest_reader_age_ms: Option<u64>,
    pub long_reader_candidates: Vec<ActiveDatabaseOperation>,
    pub last_checkpoint: Option<WalCheckpointReceipt>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WalCheckpointReceipt {
    pub mode: String,
    pub busy: i64,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckpointMaintenanceHealth {
    pub enabled: bool,
    pub owner_state: String,
    pub last_cycle_at_ms: Option<u64>,
    pub cycle_age_ms: Option<u64>,
    pub consecutive_errors: u32,
    pub last_error: Option<String>,
    pub last_checkpoint: Option<WalCheckpointReceipt>,
    pub backlog_bytes: Option<u64>,
    pub backlog_warning: bool,
    pub writer_backpressure: Option<String>,
    pub physical_wal_bytes: u64,
    pub max_physical_wal_bytes: u64,
    pub cycles: u64,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ConnectionReuseProof {
    pub enabled: bool,
    pub physical_writer_opens: u64,
    pub physical_reader_opens: u64,
    pub max_writer_owners: usize,
    pub max_reader_owners: usize,
    pub lease_returns: u64,
    pub quarantines: u64,
    pub physical_closes: u64,
    pub close_errors: u64,
    pub remaining_owners: usize,
    pub writer_owners: usize,
    pub reader_owners: usize,
    pub shutdown_joined: bool,
    pub physical_close_receipts: Vec<serde_json::Value>,
    pub explicit_shutdown: bool,
    pub guards: usize,
}

/// WP-0353: message returned for every SQLite open once a SurrealDB desktop owns the profile.
pub const APPLICATION_SQLITE_RETIRED_MESSAGE: &str =
    "This action still depends on the retired SQLite database and is not available in the SurrealDB build yet";

/// WP-0354 MT-04: the error every application-SQLite open returns in a SurrealDB desktop. The
/// `*_retired.rs` files use it so a build without the SQLite modules reports the same failure.
#[cfg(feature = "surreal_only")]
pub(crate) fn retired_sqlite_error() -> crate::EngineError {
    crate::EngineError::DatabaseRuntime(APPLICATION_SQLITE_RETIRED_MESSAGE.into())
}
