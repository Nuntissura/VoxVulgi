//! WP-0353 command parity (diagnostics): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_diagnostics.rs`.
//!
//! Everything here is read-only against the store. The counts scan `job` and `library_item`
//! once per call, so these readers back only the explicitly triggered snapshot and bundle
//! commands, never a polled one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::diagnostics::{
    self, BundleAppInfo, BundleDbInfo, BundleEngineInfo, BundleJobRow, BundleJobsInfo,
    BundleOsInfo, DiagnosticsBundleManifest, DiagnosticsBundleResult,
};
use crate::jobs::{self, JobRow, JobStatus};
use crate::models::{ModelInventory, ModelStore};
use crate::paths::AppPaths;
use crate::surreal_trial::{SurrealTrial, VerifiedMigration};
use crate::surreal_trial_work_store::now_ms;

/// Folder of the SurrealDB store inside the profile.
pub const DIAGNOSTICS_STORE_DIR_NAME: &str = "surrealkv";

/// Profile entries a diagnostics export must never read from or write into: the store, the
/// retained SQLite source, the WebView profile (cookies) and the store credentials.
const DIAGNOSTICS_PROTECTED_PROFILE_ENTRIES: [&str; 4] =
    [DIAGNOSTICS_STORE_DIR_NAME, "sqlite_backup", "webview", "surreal_credentials.json"];

const DIAGNOSTICS_BUNDLE_RECENT_JOBS: usize = 200;
const DIAGNOSTICS_BUNDLE_FAILED_JOBS: usize = 20;
const DIAGNOSTICS_BUNDLE_FAILED_JOB_LOGS: usize = 10;
/// Same window the SQLite bundle searches for the log path of a recent failed job.
const DIAGNOSTICS_BUNDLE_JOB_WINDOW: usize = 500;
const DIAGNOSTICS_BUNDLE_MAX_LOG_BYTES_PER_FILE: u64 = 2 * 1024 * 1024;

// `batch_id` is stored as a uuid for migrated rows, so it is compared as text like SQLite did.
const DIAGNOSTICS_JOB_QUEUE: &str = r#"
SELECT status, count() AS total FROM job GROUP BY status;
RETURN array::len(array::distinct(SELECT VALUE <string> batch_id FROM job WHERE status IN ['queued', 'running'] AND batch_id != NONE AND batch_id != NULL).filter(|$value| string::trim($value) != ''));
SELECT vv_id AS id, type AS job_type, item_id, created_at_ms, error FROM job
    WHERE status = 'failed' ORDER BY created_at_ms DESC LIMIT 10;
"#;

const DIAGNOSTICS_LIBRARY: &str = r#"
SELECT count() AS total FROM library_item GROUP ALL;
SELECT source_type AS key, count() AS total FROM library_item GROUP BY source_type;
SELECT provider AS key, count() AS total FROM ingest_provenance GROUP BY provider;
SELECT count() AS total FROM subtitle_track GROUP ALL;
SELECT count() AS total FROM subtitle_track WHERE kind = 'translated' AND lang = 'en' GROUP ALL;
SELECT count() AS total FROM item_speaker GROUP ALL;
SELECT count() AS total FROM item_voice_plan GROUP ALL;
SELECT count() AS total FROM voice_template GROUP ALL;
SELECT count() AS total FROM voice_cast_pack GROUP ALL;
SELECT count() AS total FROM voice_library_profile GROUP ALL;
SELECT count() AS total FROM youtube_subscription GROUP ALL;
SELECT count() AS total FROM instagram_subscription GROUP ALL;
"#;

/// The four tables the SQLite bundle manifest counts, in the same order.
const DIAGNOSTICS_BUNDLE_COUNT_TABLES: [&str; 4] =
    ["library_item", "subtitle_track", "job", "ingest_provenance"];

const DIAGNOSTICS_BUNDLE_COUNTS: &str = r#"
SELECT count() AS total FROM library_item GROUP ALL;
SELECT count() AS total FROM subtitle_track GROUP ALL;
SELECT count() AS total FROM job GROUP ALL;
SELECT count() AS total FROM ingest_provenance GROUP ALL;
"#;

#[derive(Debug, Clone, Serialize)]
pub struct DesktopDiagnosticsKeyCount {
    pub key: String,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopDiagnosticsJobFailure {
    pub id: String,
    pub job_type: String,
    pub item_id: Option<String>,
    pub created_at_ms: i64,
    #[serde(default, deserialize_with = "diagnostics_text_or_empty")]
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopDiagnosticsJobQueue {
    pub total: u64,
    pub queued: u64,
    pub running: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub canceled: u64,
    pub active_batch_count: u64,
    pub recent_failures: Vec<DesktopDiagnosticsJobFailure>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopDiagnosticsLibrary {
    pub total_items: u64,
    pub by_source_type: Vec<DesktopDiagnosticsKeyCount>,
    pub by_provider: Vec<DesktopDiagnosticsKeyCount>,
    pub subtitle_track_count: u64,
    pub translated_en_track_count: u64,
    pub item_speaker_count: u64,
    pub item_voice_plan_count: u64,
    pub voice_template_count: u64,
    pub voice_cast_pack_count: u64,
    pub voice_library_profile_count: u64,
    pub youtube_subscription_count: u64,
    pub instagram_subscription_count: u64,
}

/// `surreal_store.json` in the diagnostics bundle: what the manifest's SQLite-shaped `db`
/// section cannot express about a SurrealDB profile. It carries no path and no credential.
#[derive(Debug, Serialize)]
struct DiagnosticsBundleStore {
    backend: &'static str,
    store_dir_name: &'static str,
    store_dir_present: bool,
    migration: Option<VerifiedMigration>,
    migration_error: Option<String>,
    queue_paused: Option<bool>,
    recurring_paused: Option<bool>,
    table_counts: BTreeMap<String, u64>,
    recent_jobs_error: Option<String>,
}

#[derive(Deserialize)]
struct DiagnosticsStatusCount {
    status: Option<String>,
    total: u64,
}

#[derive(Deserialize)]
struct DiagnosticsGroupCount {
    key: Option<Value>,
    total: u64,
}

fn diagnostics_text_or_empty<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(deserializer)?.unwrap_or_default())
}

fn diagnostics_rows<T: serde::de::DeserializeOwned>(
    statement: Option<Value>,
    name: &str,
) -> Result<Vec<T>, String> {
    let rows = statement.ok_or_else(|| format!("SurrealDB did not return {name}"))?;
    serde_json::from_value(rows).map_err(|error| format!("Invalid SurrealDB {name}: {error}"))
}

/// Result of `SELECT count() AS total FROM <table> ... GROUP ALL`: one row, or none when the
/// server reports an empty group as an empty list.
fn diagnostics_total(statement: Option<Value>, name: &str) -> Result<u64, String> {
    #[derive(Deserialize)]
    struct Total {
        total: u64,
    }
    let rows: Vec<Total> = diagnostics_rows(statement, name)?;
    Ok(rows.first().map_or(0, |row| row.total))
}

/// SQLite ordered these `GROUP BY` rows by count descending, then by key ascending (NULL first),
/// and only then replaced a blank key by `(unknown)`.
fn diagnostics_key_counts(
    statement: Option<Value>,
    name: &str,
) -> Result<Vec<DesktopDiagnosticsKeyCount>, String> {
    let rows: Vec<DiagnosticsGroupCount> = diagnostics_rows(statement, name)?;
    let mut rows = rows
        .into_iter()
        .map(|row| {
            let key = match row.key {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => Some(text),
                Some(other) => Some(other.to_string()),
            };
            (key, row.total)
        })
        .collect::<Vec<_>>();
    rows.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    Ok(rows
        .into_iter()
        .map(|(key, count)| DesktopDiagnosticsKeyCount {
            key: key
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "(unknown)".to_owned()),
            count,
        })
        .collect())
}

fn diagnostics_comparable_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text
        .strip_prefix("//?/")
        .unwrap_or(&text)
        .trim_end_matches('/')
        .to_owned();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// True when `path` is one of the protected profile entries or lies inside one of them.
fn diagnostics_path_is_protected(paths: &AppPaths, path: &Path) -> bool {
    let resolved = path
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .zip(path.file_name())
        .map(|(parent, name)| parent.join(name))
        .unwrap_or_else(|| path.to_path_buf());
    let profile = paths
        .base_dir
        .canonicalize()
        .unwrap_or_else(|_| paths.base_dir.clone());
    let candidates = [
        diagnostics_comparable_path(path),
        diagnostics_comparable_path(&resolved),
    ];
    let mut protected = vec![diagnostics_comparable_path(&paths.secrets_dir())];
    for root in [&paths.base_dir, &profile] {
        protected.push(diagnostics_comparable_path(&root.join("secrets")));
        for name in DIAGNOSTICS_PROTECTED_PROFILE_ENTRIES {
            protected.push(diagnostics_comparable_path(&root.join(name)));
        }
    }
    candidates.iter().any(|candidate| {
        protected
            .iter()
            .any(|entry| candidate == entry || candidate.starts_with(&format!("{entry}/")))
    })
}

/// Refuses an export destination inside the store, the retained SQLite source, the WebView
/// profile or the credential locations, so a diagnostics export can never overwrite them.
pub fn diagnostics_export_destination_allowed(paths: &AppPaths, out_path: &Path) -> Result<(), String> {
    if diagnostics_path_is_protected(paths, out_path) {
        return Err(
            "Choose a destination outside the SurrealDB store, SQLite backup, browser-profile and credential folders"
                .into(),
        );
    }
    Ok(())
}

/// The job-log file a job row names, always resolved inside this profile's job-log folder.
/// Jobs created by the SurrealDB build store `logs/jobs/<id>.jsonl` relative to the profile;
/// migrated rows carry the absolute path of the profile they were written in. Only the file
/// name is taken from the row, so a bundle never reads outside `<profile>/logs/jobs`.
fn diagnostics_job_log_path(paths: &AppPaths, logs_path: &str) -> Option<PathBuf> {
    let raw = logs_path.trim();
    if raw.is_empty() {
        return None;
    }
    let name = raw.rsplit(['/', '\\']).next()?.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(':') {
        return None;
    }
    Some(paths.job_logs_dir().join(name))
}

fn diagnostics_bundle_job_row(job: &JobRow) -> BundleJobRow {
    BundleJobRow {
        id: job.id.clone(),
        item_id: job.item_id.clone(),
        batch_id: job.batch_id.clone(),
        job_type: job.job_type.clone(),
        status: diagnostics::job_status_as_str(&job.status).to_owned(),
        progress: job.progress,
        error: job.error.as_deref().map(diagnostics::redact_free_text),
        created_at_ms: job.created_at_ms,
        started_at_ms: job.started_at_ms,
        finished_at_ms: job.finished_at_ms,
    }
}

impl SurrealTrial {
    /// Job totals, active batch count and the ten most recent failures for the Diagnostics
    /// app-state snapshot.
    pub fn desktop_diagnostics_job_queue(&self) -> Result<DesktopDiagnosticsJobQueue, String> {
        let mut result = self.query(DIAGNOSTICS_JOB_QUEUE, json!({}))?.into_iter();
        let statuses: Vec<DiagnosticsStatusCount> =
            diagnostics_rows(result.next(), "job status counts")?;
        let active_batch_count = result
            .next()
            .as_ref()
            .and_then(Value::as_u64)
            .ok_or("SurrealDB did not return the active job batch count")?;
        let recent_failures = diagnostics_rows(result.next(), "recent failed jobs")?;
        let mut queue = DesktopDiagnosticsJobQueue {
            total: 0,
            queued: 0,
            running: 0,
            succeeded: 0,
            failed: 0,
            canceled: 0,
            active_batch_count,
            recent_failures,
        };
        for row in statuses {
            match row.status.as_deref() {
                Some("queued") => queue.queued = row.total,
                Some("running") => queue.running = row.total,
                Some("succeeded") => queue.succeeded = row.total,
                Some("failed") => queue.failed = row.total,
                Some("canceled") => queue.canceled = row.total,
                _ => {}
            }
            queue.total = queue.total.saturating_add(row.total);
        }
        Ok(queue)
    }

    /// Library, localization and subscription row counts for the Diagnostics app-state snapshot.
    pub fn desktop_diagnostics_library(&self) -> Result<DesktopDiagnosticsLibrary, String> {
        let mut result = self.query(DIAGNOSTICS_LIBRARY, json!({}))?.into_iter();
        Ok(DesktopDiagnosticsLibrary {
            total_items: diagnostics_total(result.next(), "library item count")?,
            by_source_type: diagnostics_key_counts(result.next(), "library source types")?,
            by_provider: diagnostics_key_counts(result.next(), "ingest providers")?,
            subtitle_track_count: diagnostics_total(result.next(), "subtitle track count")?,
            translated_en_track_count: diagnostics_total(
                result.next(),
                "translated subtitle track count",
            )?,
            item_speaker_count: diagnostics_total(result.next(), "item speaker count")?,
            item_voice_plan_count: diagnostics_total(result.next(), "item voice plan count")?,
            voice_template_count: diagnostics_total(result.next(), "voice template count")?,
            voice_cast_pack_count: diagnostics_total(result.next(), "voice cast pack count")?,
            voice_library_profile_count: diagnostics_total(
                result.next(),
                "voice library profile count",
            )?,
            youtube_subscription_count: diagnostics_total(
                result.next(),
                "YouTube subscription count",
            )?,
            instagram_subscription_count: diagnostics_total(
                result.next(),
                "Instagram subscription count",
            )?,
        })
    }

    fn desktop_diagnostics_bundle_counts(&self) -> Result<BTreeMap<String, u64>, String> {
        let mut result = self.query(DIAGNOSTICS_BUNDLE_COUNTS, json!({}))?.into_iter();
        let mut counts = BTreeMap::new();
        for table in DIAGNOSTICS_BUNDLE_COUNT_TABLES {
            counts.insert(table.to_owned(), diagnostics_total(result.next(), table)?);
        }
        Ok(counts)
    }

    /// Writes the support bundle for a SurrealDB profile: the same manifest, storage summary,
    /// failed-job list and redacted failed-job logs as the SQLite bundle, plus
    /// `surreal_store.json`. Nothing but those redacted job logs is copied from the profile.
    pub fn desktop_export_diagnostics_bundle(
        &self,
        paths: &AppPaths,
        out_path: &Path,
        app_name: &str,
        app_version: &str,
    ) -> Result<DiagnosticsBundleResult, String> {
        diagnostics_export_destination_allowed(paths, out_path)?;
        let retention = jobs::job_log_retention_policy();
        let storage = diagnostics::storage_breakdown(paths).map_err(|error| error.to_string())?;
        let models = diagnostics::export_models_inventory(
            ModelStore::new(paths.clone())
                .inventory()
                .unwrap_or(ModelInventory {
                    models_dir: String::new(),
                    total_installed_bytes: 0,
                    models: Vec::new(),
                }),
        );
        let counts = self.desktop_diagnostics_bundle_counts()?;
        let (migration, migration_error) = match self.verified_migration() {
            Ok(migration) => (Some(migration), None),
            Err(error) => (None, Some(error)),
        };
        // Like the SQLite bundle, an unreadable job list leaves the job sections empty.
        let (window, recent_jobs_error) =
            match self.desktop_list_jobs(DIAGNOSTICS_BUNDLE_JOB_WINDOW, 0) {
                Ok(rows) => (rows, None),
                Err(error) => (Vec::new(), Some(diagnostics::redact_free_text(&error))),
            };
        let recent_jobs = window
            .iter()
            .take(DIAGNOSTICS_BUNDLE_RECENT_JOBS)
            .map(diagnostics_bundle_job_row)
            .collect::<Vec<_>>();
        let recent_failed_jobs = recent_jobs
            .iter()
            .filter(|row| row.status == "failed")
            .take(DIAGNOSTICS_BUNDLE_FAILED_JOBS)
            .cloned()
            .collect::<Vec<_>>();
        let store = DiagnosticsBundleStore {
            backend: "surrealdb",
            store_dir_name: DIAGNOSTICS_STORE_DIR_NAME,
            store_dir_present: paths.base_dir.join(DIAGNOSTICS_STORE_DIR_NAME).is_dir(),
            queue_paused: self.desktop_queue_control().ok().map(|control| control.paused),
            recurring_paused: self.desktop_recurring_paused().ok(),
            table_counts: counts.clone(),
            recent_jobs_error,
            migration_error,
            migration,
        };
        let manifest = DiagnosticsBundleManifest {
            schema_version: 1,
            created_at_ms: now_ms(),
            app: BundleAppInfo {
                name: app_name.to_owned(),
                version: app_version.to_owned(),
            },
            engine: BundleEngineInfo {
                version: diagnostics::engine_version().to_owned(),
            },
            os: BundleOsInfo {
                os: std::env::consts::OS.to_owned(),
                arch: std::env::consts::ARCH.to_owned(),
            },
            storage: storage.clone(),
            models,
            db: BundleDbInfo {
                // The SQLite schema version the verified migration imported.
                schema_version: store
                    .migration
                    .as_ref()
                    .and_then(|migration| u32::try_from(migration.user_version).ok()),
                counts,
            },
            jobs: BundleJobsInfo {
                recent_jobs,
                recent_failed_jobs: recent_failed_jobs.clone(),
            },
            retention: retention.clone(),
            config: diagnostics::export_config_summary(paths),
        };

        let failure = |error: crate::EngineError| error.to_string();
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let file = std::fs::File::create(out_path).map_err(|error| error.to_string())?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::FileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        diagnostics::write_pretty_json_to_zip(&mut zip, "manifest.json", &manifest, options)
            .map_err(failure)?;
        diagnostics::write_pretty_json_to_zip(&mut zip, "storage.json", &storage, options)
            .map_err(failure)?;
        diagnostics::write_pretty_json_to_zip(&mut zip, "surreal_store.json", &store, options)
            .map_err(failure)?;
        diagnostics::write_pretty_json_to_zip(
            &mut zip,
            "jobs_failed.json",
            &recent_failed_jobs,
            options,
        )
        .map_err(failure)?;
        for row in recent_failed_jobs.iter().take(DIAGNOSTICS_BUNDLE_FAILED_JOB_LOGS) {
            let Some(base) = window
                .iter()
                .find(|job| job.id == row.id && matches!(job.status, JobStatus::Failed))
                .and_then(|job| diagnostics_job_log_path(paths, &job.logs_path))
            else {
                continue;
            };
            for path in diagnostics::log_path_candidates(&base, retention.max_backups) {
                if !path.is_file() || diagnostics_path_is_protected(paths, &path) {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                diagnostics::write_redacted_jsonl_file_to_zip(
                    &mut zip,
                    &format!("logs/jobs/{name}"),
                    &path,
                    DIAGNOSTICS_BUNDLE_MAX_LOG_BYTES_PER_FILE,
                    options,
                )
                .map_err(failure)?;
            }
        }
        zip.finish()
            .map_err(|error| diagnostics::zip_err_to_io(error).to_string())?;

        Ok(DiagnosticsBundleResult {
            out_path: out_path.to_string_lossy().into_owned(),
            file_bytes: std::fs::metadata(out_path).map(|meta| meta.len()).unwrap_or(0),
        })
    }
}
