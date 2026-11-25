//! WP-0354 MT-04: what the `jobs_sqlite.rs` seam functions return in a SurrealDB desktop.
//!
//! Compiled only with feature `surreal_only`, in place of `jobs_sqlite.rs`. Before this file the
//! SurrealDB desktop linked the SQLite functions and each one failed at its first database open
//! with the retired-SQLite error (`AppDatabase::retired`). The bodies below are that outcome with
//! the SQLite code removed; nothing here opens, creates or reads a database file.
//! MT-05 inlines these at their call sites and deletes this file together with `jobs_sqlite.rs`.
use super::*;
use crate::database_status::retired_sqlite_error;

/// `jobs_sqlite::is_canceled`: the shutdown flag is still honoured; the job-row read is retired.
/// SurrealDB workers pass their own cancel probe, so they do not depend on this answer.
pub(super) fn is_canceled(_paths: &AppPaths, _job_id: &str) -> Result<bool> {
    if JOB_RUNNER_SHUTDOWN_REQUESTED.load(Ordering::SeqCst) {
        return Ok(true);
    }
    Err(retired_sqlite_error())
}

/// `jobs_sqlite::set_progress`: the SQLite progress write is retired. The only caller ignores the
/// result; SurrealDB workers report progress through their own store.
pub(super) fn set_progress(_paths: &AppPaths, _job_id: &str, _progress: f32) -> Result<()> {
    Err(retired_sqlite_error())
}

/// `jobs_sqlite::source_subscription_id_for_job`: a failed database open maps to `None`.
pub(super) fn source_subscription_id_for_job(_paths: &AppPaths, _job_id: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database_status::APPLICATION_SQLITE_RETIRED_MESSAGE;

    fn is_retired(error: &EngineError) -> bool {
        matches!(error, EngineError::DatabaseRuntime(message) if message == APPLICATION_SQLITE_RETIRED_MESSAGE)
    }

    #[test]
    fn seam_functions_report_retired_sqlite_and_create_no_database_file() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().to_path_buf());
        // The shutdown flag is process-wide and other tests set it, so both documented answers
        // are accepted; a job-row answer of `Ok(false)` is not, because nothing can be read.
        match is_canceled(&paths, "job-1") {
            Ok(canceled) => assert!(canceled, "only a requested shutdown may answer without a database"),
            Err(error) => assert!(is_retired(&error), "{error}"),
        }
        assert!(is_retired(&set_progress(&paths, "job-1", 0.5).unwrap_err()));
        assert_eq!(source_subscription_id_for_job(&paths, "job-1"), None);
        assert!(!paths.db_dir().join("app.sqlite").exists());
        assert!(!paths.db_dir().exists(), "a retired seam must not create the SQLite folder");
    }
}
