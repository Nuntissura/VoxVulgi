//! WP-0354 MT-04: what the `tools_sqlite.rs` provider-lineage functions return in a SurrealDB desktop.
//!
//! Compiled only with feature `surreal_only`, in place of `tools_sqlite.rs`. Before this file the
//! SurrealDB desktop linked the SQLite functions and each one failed at its first database open
//! with the retired-SQLite error (`AppDatabase::retired`). The bodies below are that outcome with
//! the SQLite code removed; nothing here opens, creates or reads a database file.
//! Provider-install lineage has no SurrealDB home yet (plan seam S6); MT-05 decides it and deletes
//! this file together with `tools_sqlite.rs`.
use super::*;
use crate::database_status::retired_sqlite_error;

/// `tools_sqlite::require_exact_committed_provider_identity_lineage`: the unbound-identity refusal
/// comes first and is kept; the lineage read is retired.
pub(super) fn require_exact_committed_provider_identity_lineage(
    _paths: &AppPaths,
    identity: &ProviderInstalledIdentity,
) -> Result<()> {
    if identity.lineage_attempt_id.is_empty() || identity.commit_nonce.is_empty() {
        return Err(EngineError::InstallFailed(
            "provider installed identity is not bound to v48 committed lineage".to_string(),
        ));
    }
    Err(retired_sqlite_error())
}

/// `tools_sqlite::commit_adopted_provider_identity`: it reads the installed identity first.
pub(super) fn commit_adopted_provider_identity(
    _paths: &AppPaths,
    _verified: ProviderInstalledIdentity,
) -> Result<()> {
    Err(retired_sqlite_error())
}

pub(super) fn load_provider_installed_identity(_paths: &AppPaths) -> Result<Option<ProviderInstalledIdentity>> {
    Err(retired_sqlite_error())
}

pub(super) fn load_provider_install_lineage(_paths: &AppPaths) -> Result<Option<ProviderInstallLineage>> {
    Err(retired_sqlite_error())
}

pub(super) fn delete_provider_install_lineage(_paths: &AppPaths, _attempt_id: &str) -> Result<()> {
    Err(retired_sqlite_error())
}

pub(super) fn release_provider_install_owner(_paths: &AppPaths, _attempt_id: &str) -> Result<()> {
    Err(retired_sqlite_error())
}

pub(super) fn abort_prepublication_provider_install(_paths: &AppPaths, _attempt_id: &str) -> Result<()> {
    Err(retired_sqlite_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database_status::APPLICATION_SQLITE_RETIRED_MESSAGE;

    fn is_retired<T: std::fmt::Debug>(result: Result<T>) -> bool {
        matches!(result, Err(EngineError::DatabaseRuntime(message)) if message == APPLICATION_SQLITE_RETIRED_MESSAGE)
    }

    fn identity(attempt: &str, nonce: &str) -> ProviderInstalledIdentity {
        ProviderInstalledIdentity {
            lineage_attempt_id: attempt.into(),
            commit_nonce: nonce.into(),
            install_generation: "generation".into(),
            node_directory_identity: "node".into(),
            provider_directory_identity: "provider".into(),
            node_tree_sha256: "a".repeat(64),
            provider_tree_sha256: "b".repeat(64),
        }
    }

    #[test]
    fn provider_lineage_reports_retired_sqlite_and_creates_no_database_file() {
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().to_path_buf());
        assert!(is_retired(load_provider_installed_identity(&paths)));
        assert!(is_retired(load_provider_install_lineage(&paths)));
        assert!(is_retired(delete_provider_install_lineage(&paths, "attempt")));
        assert!(is_retired(release_provider_install_owner(&paths, "attempt")));
        assert!(is_retired(abort_prepublication_provider_install(&paths, "attempt")));
        assert!(is_retired(commit_adopted_provider_identity(&paths, identity("attempt", "nonce"))));
        assert!(is_retired(require_exact_committed_provider_identity_lineage(&paths, &identity("attempt", "nonce"))));
        // The unbound-identity refusal precedes the database read in the SQLite function too.
        let unbound = require_exact_committed_provider_identity_lineage(&paths, &identity("", "")).unwrap_err();
        assert!(matches!(unbound, EngineError::InstallFailed(message) if message.contains("not bound to v48")));
        assert!(!paths.db_dir().exists(), "a retired seam must not create the SQLite folder");
    }
}
