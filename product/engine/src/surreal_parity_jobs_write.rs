//! WP-0353 command parity (jobs_write): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_jobs_write.rs`.
//!
//! Rules shared by every destructive operation here:
//! - a `job` row is deleted only while it is terminal, together with its `job_attempt`,
//!   `trial_worker_ticket`, `job_selected_download`, `media_provider_metadata_repair_change` and
//!   `image_member_retry` rows (the SQLite foreign-key cascades plus the SurrealDB-only worker
//!   ticket);
//! - a terminal job is kept when queued or running jobs still name it as their `batch_id` (SurrealDB
//!   dispatch reads the parent row), when an active Localization run or a published Localization
//!   preview points at it, or when its row holds SurrealDB Localization results (`dub_artifact`,
//!   `native_localization_track_id`): in this store the job row is the registry of those results;
//! - job log files are removed only inside this profile's job-log folder.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::jobs::{
    build_job_attempt_rows, cleanup_output_targets_for_ui, clear_dir_entries,
    clear_dir_entries_detailed, collect_output_dir_targets, count_dir_entries,
    count_job_log_files, format_yyyymmdd_hhmmss_utc, remove_job_cookie_secret,
    remove_job_log_files_detailed, remove_path_recursively, CleanupOutputDirClass,
    CleanupOutputDirTargetInternal, ClearFailedJobsForItemOptions, ClearFailedJobsForItemSummary,
    ClearTerminalJobsSearchSummary, JobAttemptInspectionRow, JobCleanupFailure, JobCleanupOptions,
    JobCleanupPreview, JobCleanupSummary, JobRow, JobStatus, JobTitleBackfillSummary,
    OrphanedRunningJobRecoveryReceipt, OrphanedRunningJobRecoveryRow, PurgeTerminalHistoryCountRow,
    PurgeTerminalHistoryReceipt, RetryBatchFailedSummary, PURGEABLE_TERMINAL_JOB_TYPES,
};
use crate::paths::AppPaths;
use crate::surreal_desktop_jobs::{decode_job, exact_id_binding, JobGroupScope, JOB_COLUMNS};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

const TERMINAL_STATUSES: [&str; 3] = ["succeeded", "failed", "canceled"];
const FAILED_OR_CANCELED: [&str; 2] = ["failed", "canceled"];
const DELETE_CHUNK: usize = 500;
/// SQLite `PURGE_TERMINAL_HISTORY_CHUNK_RETRIES`.
const PURGE_CHUNK_RETRIES: u32 = 30;
const PURGE_CHUNK_YIELD: std::time::Duration = std::time::Duration::from_millis(50);
const CLEANUP_PAGE: usize = 5_000;

const CANCEL_ALL_JOBS: &str = r#"
BEGIN TRANSACTION;
LET $updated = UPDATE job SET status = 'canceled', finished_at_ms = $now, trial_claim_nonce = NULL
    WHERE status IN ['queued', 'running'] RETURN VALUE vv_id;
IF array::len($updated) > 0 {
    UPDATE media_source_identity SET active_job_id = NULL,
        repair_state = IF library_item_id = NONE OR library_item_id = NULL { 'ready' } ELSE { 'missing' },
        updated_at_ms = $now
        WHERE active_job_id != NONE AND active_job_id != NULL
            AND type::record('job', active_job_id).status = 'canceled' RETURN NONE;
};
RETURN array::len($updated);
COMMIT TRANSACTION;
"#;

const DELETE_TERMINAL_JOBS: &str = r#"
BEGIN TRANSACTION;
LET $keys = $ids.map(|$row| IF $row.uuid_reference { $row.bound } ELSE { string::slice($row.bound, 1) });
LET $records = $keys.map(|$key| type::record('job', $key));
LET $terminal = SELECT VALUE vv_id FROM $records WHERE status IN $statuses;
LET $stateful = SELECT VALUE vv_id FROM $records WHERE status IN $statuses
    AND ((dub_artifact != NONE AND dub_artifact != NULL)
        OR (native_localization_track_id != NONE AND native_localization_track_id != NULL));
LET $published = array::flatten([
    (SELECT VALUE source_job_id FROM localization_preview_publication WHERE source_job_id IN $terminal),
    (SELECT VALUE qc_job_id FROM localization_preview_publication WHERE qc_job_id IN $terminal),
    (SELECT VALUE export_job_id FROM localization_preview_publication WHERE export_job_id IN $terminal),
    (SELECT VALUE source_job_id FROM localization_preview_active WHERE source_job_id IN $terminal)
]);
LET $parents = SELECT VALUE batch_id FROM job WITH INDEX idx_vv_job_batch_created
    WHERE batch_id IN $terminal AND (status IN ['queued', 'running']
        OR (status = 'failed' AND (auto_retry_not_before_ms ?? NULL) != NULL));
LET $runs = SELECT VALUE job_id FROM trial_localization_active_run WHERE job_id IN $terminal;
LET $still = SELECT VALUE vv_id FROM $records WHERE status IN $statuses AND type = 'sourcebook_still_analysis_v1';
LET $active_stills = IF array::len($still) = 0 { [] } ELSE {
    SELECT VALUE job_key FROM sb_face_still_run WITH INDEX idx_sb_face_still_run_job
        WHERE job_key IN $still AND phase IN ['running', 'paused']
};
LET $kept = array::distinct(array::flatten([$stateful, $published, $parents, $runs, $active_stills]));
LET $removable = array::complement($terminal, $kept);
LET $deleted = DELETE $removable.map(|$id| type::record('job', $id)) WHERE status IN $statuses RETURN BEFORE;
LET $removed = $deleted.vv_id;
-- YouTube refreshes whose shared sign-in copies may now be unused: deleted refreshes and the
-- refreshes deleted downloads inherited a sign-in from (read before their tickets go).
LET $refresh_parents = array::distinct(array::concat(
    $deleted.filter(|$job| $job.type = 'youtube_subscription_refresh_v1').vv_id,
    (SELECT VALUE copied_recurring.parent_id FROM $removed.map(|$id| type::record('trial_worker_ticket', $id))
        WHERE copied_recurring.inherited_refresh_credential != NONE AND copied_recurring.inherited_refresh_credential != NULL)
));
DELETE job_attempt WHERE job_id IN $removed RETURN NONE;
DELETE $removed.map(|$id| type::record('trial_worker_ticket', $id)) RETURN NONE;
DELETE $removed.map(|$id| type::record('job_selected_download', $id)) RETURN NONE;
DELETE media_provider_metadata_repair_change WHERE job_id IN $removed RETURN NONE;
DELETE image_member_retry WHERE job_id IN $removed RETURN NONE;
UPDATE image_subscription SET last_job_id = NULL WHERE last_job_id IN $removed RETURN NONE;
RETURN { removed: $removed, kept: $kept, refresh_parents: $refresh_parents };
COMMIT TRANSACTION;
"#;

const RECOVER_RUNNING_EXACT: &str = r#"
BEGIN TRANSACTION;
LET $expected = $ids.map(|$row| IF $row.uuid_reference { $row.bound } ELSE { string::slice($row.bound, 1) });
LET $paused = string::lowercase(string::trim(meta:jobs_queue_paused.value ?? '0')) IN ['1', 'true'];
LET $current = SELECT VALUE vv_id FROM job WHERE status = 'running';
LET $matches = array::len($current) = array::len($expected)
    AND array::len(array::complement($current, $expected)) = 0;
LET $proceed = $paused AND $matches;
LET $failed = IF $proceed {
    UPDATE job SET status = 'failed', started_at_ms = NULL, finished_at_ms = $now,
        error = 'interrupted by app shutdown'
        WHERE status = 'running' AND (track = 'localization' OR type IN [
            'asr_local', 'translate_local', 'diarize_local_v1', 'dub_voice_preserving_v1',
            'experimental_voice_backend_render_v1', 'tts_preview_pyttsx3_v1', 'tts_neural_local_v1',
            'mix_dub_preview_v1', 'mux_dub_preview_v1', 'separate_audio_spleeter', 'separate_audio_demucs_v1',
            'clean_vocals_v1', 'qc_report_v1', 'export_pack_v1', 'install_phase2_packs_v1'
        ]) RETURN VALUE vv_id
} ELSE { [] };
LET $requeued = IF $proceed {
    UPDATE job SET status = 'queued', started_at_ms = NULL, finished_at_ms = NULL,
        error = IF string::starts_with(error ?? '', '[media-retry:') { error } ELSE { NULL }
        WHERE status = 'running' RETURN VALUE vv_id
} ELSE { [] };
LET $rows = IF $proceed {
    SELECT vv_id AS id, status FROM $expected.map(|$id| type::record('job', $id))
} ELSE { [] };
RETURN { paused: $paused, found: array::len($current), matches: $matches,
    recovered: array::len($failed) + array::len($requeued), rows: $rows };
COMMIT TRANSACTION;
"#;

const BACKFILL_TITLES: &str = r#"
BEGIN TRANSACTION;
LET $targets = $updates.map(|$update| {
    key: IF $update.uuid_reference { $update.bound } ELSE { string::slice($update.bound, 1) },
    title: string::slice($update.title, 1)
});
LET $empty = SELECT VALUE vv_id FROM $targets.map(|$target| type::record('job', $target.key))
    WHERE target_title = NONE OR target_title = NULL OR string::trim(target_title) = '';
FOR $target IN $targets {
    UPDATE type::record('job', $target.key) SET target_title = $target.title
        WHERE target_title = NONE OR target_title = NULL OR string::trim(target_title) = '' RETURN NONE;
};
RETURN { updated: array::len($empty) };
COMMIT TRANSACTION;
"#;

const RESOLVE_BATCH_EXACT: &str = r#"
LET $batch = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE <string>batch_id FROM job WHERE batch_id = $batch LIMIT 1;
SELECT VALUE <string>batch_id FROM job_attempt WHERE batch_id = $batch LIMIT 1;
"#;

const RESOLVE_BATCH_PREFIX: &str = r#"
LET $prefix = string::lowercase(string::slice($prefix_bound, 1));
RETURN array::distinct(SELECT VALUE <string>batch_id FROM job
    WHERE batch_id != NONE AND batch_id != NULL AND string::trim(<string>batch_id) != ''
        AND string::starts_with(string::lowercase(<string>batch_id), $prefix));
RETURN array::distinct(SELECT VALUE <string>batch_id FROM job_attempt
    WHERE batch_id != NONE AND batch_id != NULL AND string::trim(<string>batch_id) != ''
        AND string::starts_with(string::lowercase(<string>batch_id), $prefix));
"#;

const BATCH_ATTEMPT_HISTORY: &str = r#"
LET $batch = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT job_id AS id, type::record('job', job_id).item_id AS item_id, batch_id,
    type::record('job', job_id).type AS job_type, status, 0.0 AS progress, error, created_at_ms,
    started_at_ms, finished_at_ms, logs_path, type::record('job', job_id).params_json AS params_json,
    type::record('job', job_id).target_title AS target_title, NULL AS retry_of_job_id,
    NULL AS retry_replacement_job_id, track, attempt_no
    FROM job_attempt WHERE batch_id = $batch ORDER BY created_at_ms ASC, attempt_no ASC;
"#;

/// The age-based purge keeps a failed download that is tried again by itself.
const PURGE_SELECTION: &str = r#"
SELECT type AS job_type, status, count() AS count FROM job
    WHERE type IN $types AND status IN $statuses AND created_at_ms < $cutoff
        AND (status != 'failed' OR (auto_retry_not_before_ms ?? NULL) = NULL)
    GROUP BY job_type, status ORDER BY job_type, status;
SELECT vv_id AS id, logs_path FROM job
    WHERE $select_rows AND type IN $types AND status IN $statuses AND created_at_ms < $cutoff
        AND (status != 'failed' OR (auto_retry_not_before_ms ?? NULL) = NULL) ORDER BY id;
"#;

const PURGE_EXPORT: &str = r#"
LET $keys = $ids.map(|$row| IF $row.uuid_reference { $row.bound } ELSE { string::slice($row.bound, 1) });
SELECT * FROM $keys.map(|$key| type::record('job', $key));
SELECT * FROM job_attempt WHERE job_id IN $keys;
SELECT * FROM $keys.map(|$key| type::record('trial_worker_ticket', $key));
SELECT * FROM $keys.map(|$key| type::record('job_selected_download', $key));
SELECT * FROM media_provider_metadata_repair_change WHERE job_id IN $keys;
"#;

#[derive(Deserialize)]
struct DeleteOutcome {
    removed: Vec<String>,
    kept: Vec<String>,
    #[serde(default)]
    refresh_parents: Vec<Value>,
}

/// Result of deleting an exact job-id set: what was removed and what a guard kept.
#[derive(Default)]
struct DeletedJobs {
    removed: Vec<String>,
    kept: Vec<String>,
}

#[derive(Deserialize)]
struct RecoveryOutcome {
    paused: bool,
    found: usize,
    matches: bool,
    recovered: usize,
    rows: Vec<OrphanedRunningJobRecoveryRow>,
}

#[derive(Deserialize)]
struct TerminalJob {
    id: String,
    job_type: String,
    logs_path: Option<String>,
    created_at_ms: i64,
    params_json: Option<String>,
}

#[derive(Deserialize)]
struct LogRow {
    id: String,
    logs_path: Option<String>,
}

struct CleanupPlan {
    terminal_jobs: Vec<TerminalJob>,
    log_file_count: usize,
    artifact_dir_count: usize,
    cache_entry_count: usize,
    managed_output_dirs: Vec<CleanupOutputDirTargetInternal>,
    external_output_dirs: Vec<CleanupOutputDirTargetInternal>,
}

struct BatchAttempts {
    batch_id: String,
    attempts: Vec<JobAttemptInspectionRow>,
}

fn bound_ids<'a>(ids: impl IntoIterator<Item = &'a str>) -> Vec<Value> {
    ids.into_iter()
        .map(|id| {
            let (bound, uuid_reference) = exact_id_binding(id);
            json!({"bound": bound, "uuid_reference": uuid_reference})
        })
        .collect()
}

fn statement<T: serde::de::DeserializeOwned>(
    result: &mut [Value],
    index: usize,
    name: &str,
) -> Result<T, String> {
    let value = result
        .get_mut(index)
        .map(Value::take)
        .ok_or_else(|| format!("SurrealDB did not return {name}"))?;
    serde_json::from_value(value).map_err(|error| format!("Invalid SurrealDB {name}: {error}"))
}

/// The transaction's `RETURN { ... }` object, identified by a field only that statement returns.
fn returned_object<T: serde::de::DeserializeOwned>(
    result: Vec<Value>,
    field: &str,
    name: &str,
) -> Result<T, String> {
    let value = result
        .into_iter()
        .find(|value| value.get(field).is_some())
        .ok_or_else(|| format!("SurrealDB did not return {name}"))?;
    serde_json::from_value(value).map_err(|error| format!("Invalid SurrealDB {name}: {error}"))
}

fn comparable_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text).trim_end_matches('/').to_owned();
    if cfg!(windows) { text.to_lowercase() } else { text }
}

/// Job log file named by a job row, only when it lies directly in this profile's job-log folder.
/// Migrated rows carry the absolute path of the profile they were written in; a copied profile
/// must never remove the original profile's files.
fn profile_job_log_path(paths: &AppPaths, logs_path: &str) -> Option<PathBuf> {
    let raw = logs_path.trim();
    if raw.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(raw);
    let candidate = if candidate.is_absolute() { candidate } else { paths.base_dir.join(candidate) };
    if candidate.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
        return None;
    }
    let parent = candidate.parent()?;
    (comparable_path(parent) == comparable_path(&paths.job_logs_dir())).then_some(candidate)
}

fn remove_job_files(
    paths: &AppPaths,
    job_id: &str,
    logs_path: Option<&str>,
    remove_logs: bool,
    remove_artifacts: bool,
    failures: &mut Vec<JobCleanupFailure>,
) -> (usize, usize) {
    let mut failed_job_ids = HashSet::new();
    let mut removed_logs = 0;
    if remove_logs {
        if let Some(log_path) = logs_path.and_then(|path| profile_job_log_path(paths, path)) {
            removed_logs =
                remove_job_log_files_detailed(&log_path, failures, &mut failed_job_ids, Some(job_id));
        }
    }
    let mut removed_artifacts = 0;
    if remove_artifacts {
        let artifacts_dir = paths.job_artifacts_dir(job_id);
        if artifacts_dir.exists()
            && remove_path_recursively(&artifacts_dir, "job_artifacts", failures).is_ok()
        {
            removed_artifacts = 1;
        }
    }
    (removed_logs, removed_artifacts)
}

fn batch_retry_inflight() -> &'static Mutex<HashSet<String>> {
    static INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    INFLIGHT.get_or_init(Default::default)
}

/// Marks one canonical batch as being retried; a second concurrent request is a no-op.
struct BatchRetryGuard(String);

impl BatchRetryGuard {
    fn acquire(batch_id: &str) -> Option<Self> {
        let mut active = batch_retry_inflight().lock().unwrap_or_else(|error| error.into_inner());
        active.insert(batch_id.to_owned()).then(|| Self(batch_id.to_owned()))
    }
}

impl Drop for BatchRetryGuard {
    fn drop(&mut self) {
        batch_retry_inflight().lock().unwrap_or_else(|error| error.into_inner()).remove(&self.0);
    }
}

fn empty_retry_summary(batch_id: String, dry_run: bool) -> RetryBatchFailedSummary {
    RetryBatchFailedSummary {
        batch_id,
        matched_retryable_jobs: 0,
        queued_jobs: 0,
        reused_active_jobs: 0,
        failed_retries: 0,
        blocked_jobs: 0,
        skipped_succeeded_jobs: 0,
        skipped_active_jobs: 0,
        unresolved_jobs: 0,
        dry_run,
        first_error: None,
    }
}

fn attempts_by_target(
    attempts: &[JobAttemptInspectionRow],
) -> HashMap<&str, Vec<&JobAttemptInspectionRow>> {
    let mut by_key: HashMap<&str, Vec<&JobAttemptInspectionRow>> = HashMap::new();
    for attempt in attempts {
        by_key.entry(attempt.canonical_key.as_str()).or_default().push(attempt);
    }
    by_key
}

fn has_status(group: &[&JobAttemptInspectionRow], wanted: &[JobStatus]) -> bool {
    group.iter().any(|row| wanted.contains(&row.job.status))
}

impl SurrealTrial {
    /// Cancels every queued or running job and releases the source claims of canceled jobs, then
    /// clears the per-job secret files, as the SQLite `cancel_all_jobs` does.
    pub fn desktop_cancel_all_jobs(&self, paths: &AppPaths) -> Result<usize, String> {
        let updated = {
            let _guard = self.writes.lock().map_err(|_| "SurrealDB queue writer is unavailable")?;
            let result = self.query(CANCEL_ALL_JOBS, json!({"now": now_ms()}))?;
            result
                .iter()
                .find_map(Value::as_u64)
                .ok_or("SurrealDB did not return the canceled job count")? as usize
        };
        if updated > 0 {
            if let Err(error) = clear_dir_entries(&paths.job_secrets_dir()) {
                crate::diagnostics::emit_trace_event(
                    paths,
                    "job_secret_cleanup_failed",
                    "warn",
                    json!({"operation": "cancel_all_jobs", "error": error.to_string(), "canceled_jobs": updated}),
                );
            }
        }
        Ok(updated)
    }

    /// Deletes the exact terminal jobs in `ids` whose status is still one of `statuses`.
    fn desktop_delete_terminal_jobs(
        &self,
        paths: &AppPaths,
        ids: &[String],
        statuses: &[&str],
    ) -> Result<DeletedJobs, String> {
        let mut deleted = DeletedJobs::default();
        if ids.is_empty() {
            return Ok(deleted);
        }
        for chunk in ids.chunks(DELETE_CHUNK) {
            let outcome: DeleteOutcome = {
                let _guard = self.writes.lock().map_err(|_| "SurrealDB queue writer is unavailable")?;
                let result = self.query(
                    DELETE_TERMINAL_JOBS,
                    json!({"ids": bound_ids(chunk.iter().map(String::as_str)), "statuses": statuses}),
                )?;
                returned_object(result, "removed", "the job delete receipt")?
            };
            for id in &outcome.removed {
                remove_job_cookie_secret(paths, id);
            }
            crate::surreal_parity_runtime_settings::clear_unused_refresh_cookies(
                self, paths, outcome.refresh_parents.iter().filter_map(Value::as_str),
            );
            deleted.removed.extend(outcome.removed);
            deleted.kept.extend(outcome.kept);
        }
        Ok(deleted)
    }

    pub fn desktop_delete_terminal_job(&self, paths: &AppPaths, job_id: &str) -> Result<bool, String> {
        let job_id = job_id.trim();
        if job_id.is_empty() {
            return Err("job_id is empty".into());
        }
        let Some(job) = self.desktop_jobs_by_exact_ids(std::iter::once(job_id))?.pop() else {
            return Ok(false);
        };
        let status = match job.status {
            JobStatus::Failed | JobStatus::Canceled => None,
            JobStatus::Queued => Some("queued"),
            JobStatus::Running => Some("running"),
            JobStatus::Succeeded => Some("succeeded"),
        };
        if let Some(status) = status {
            return Err(format!(
                "only failed or canceled jobs can be deleted individually; job {job_id} is {status}"
            ));
        }
        let deleted = self.desktop_delete_terminal_jobs(paths, &[job.id], &FAILED_OR_CANCELED)?;
        if !deleted.kept.is_empty() {
            return Err(format!(
                "job {job_id} is still needed: queued or running jobs of its batch, a Localization run or a published Localization preview refer to it"
            ));
        }
        Ok(!deleted.removed.is_empty())
    }

    /// Deletes every failed or canceled job matching a text search, over the whole job set.
    pub fn desktop_delete_terminal_jobs_matching_search(
        &self,
        paths: &AppPaths,
        query: &str,
        limit: usize,
    ) -> Result<ClearTerminalJobsSearchSummary, String> {
        let query = query.trim();
        if query.is_empty() {
            return Err("search query is required before deleting matching failed/canceled jobs".into());
        }
        let limit = limit.clamp(1, 500);
        let mut matched = 0_usize;
        let mut removable = Vec::new();
        self.desktop_scan_group_jobs(
            JobGroupScope {
                query,
                track: None,
                subscription_id: None,
                status: Some("failed_or_canceled"),
                extra_filter: None,
            },
            |job, raw_status, _| {
                matched += 1;
                if matches!(raw_status.as_str(), "failed" | "canceled") {
                    removable.push(job.id);
                }
            },
        )?;
        if matched > limit {
            return Err(format!(
                "search matches {matched} failed/canceled jobs, exceeding this action's {limit}-item limit; review pages and delete explicit selected IDs"
            ));
        }
        let matched_terminal_jobs = removable.len();
        let deleted = self.desktop_delete_terminal_jobs(paths, &removable, &FAILED_OR_CANCELED)?;
        Ok(ClearTerminalJobsSearchSummary {
            query: query.to_owned(),
            matched_terminal_jobs,
            removed_jobs: deleted.removed.len(),
        })
    }

    pub fn desktop_clear_failed_jobs_for_item(
        &self,
        paths: &AppPaths,
        item_id: &str,
        options: Option<ClearFailedJobsForItemOptions>,
    ) -> Result<ClearFailedJobsForItemSummary, String> {
        let item_id = item_id.trim();
        if item_id.is_empty() {
            return Err("item_id is empty".into());
        }
        let options = options.unwrap_or(ClearFailedJobsForItemOptions {
            remove_log_files: true,
            purge_orphan_artifacts: false,
        });
        let (bound, uuid_reference) = exact_id_binding(item_id);
        let mut result = self.query(
            "LET $item = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
             SELECT vv_id AS id, logs_path FROM job WHERE item_id = $item AND status = 'failed';",
            json!({"bound": bound, "uuid_reference": uuid_reference}),
        )?;
        let failed: Vec<LogRow> = statement(&mut result, 1, "the item's failed jobs")?;
        let ids = failed.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        // Rows first, files second: an interrupted run never leaves a row naming a removed log.
        let deleted = self.desktop_delete_terminal_jobs(paths, &ids, &["failed"])?;
        let removed = deleted.removed.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut failed_paths = Vec::new();
        let mut removed_log_files = 0_usize;
        let mut removed_artifact_dirs = 0_usize;
        for row in failed.iter().filter(|row| removed.contains(row.id.as_str())) {
            let (logs, artifacts) = remove_job_files(
                paths,
                &row.id,
                row.logs_path.as_deref(),
                options.remove_log_files,
                options.purge_orphan_artifacts,
                &mut failed_paths,
            );
            removed_log_files += logs;
            removed_artifact_dirs += artifacts;
        }
        Ok(ClearFailedJobsForItemSummary {
            item_id: item_id.to_owned(),
            removed_jobs: deleted.removed.len(),
            removed_log_files,
            removed_artifact_dirs,
            failed_paths,
        })
    }

    /// Every terminal job, read in keyset pages so one response never carries the whole table.
    fn desktop_terminal_jobs_for_cleanup(&self) -> Result<Vec<TerminalJob>, String> {
        let mut jobs: Vec<TerminalJob> = Vec::new();
        loop {
            let (created, after) =
                jobs.last().map_or((i64::MIN, ""), |job| (job.created_at_ms, job.id.as_str()));
            let (after, uuid_reference) = exact_id_binding(after);
            let mut result = self.query(
                "LET $after_id = IF $uuid_reference { $after } ELSE { string::slice($after, 1) };
                 SELECT vv_id AS id, type AS job_type, logs_path, created_at_ms,
                     (IF type = 'download_image_batch' { params_json } ELSE { NONE }) AS params_json
                     FROM job WHERE status IN ['succeeded', 'failed', 'canceled']
                         AND ($first OR created_at_ms > $created
                             OR (created_at_ms = $created AND vv_id > $after_id))
                     ORDER BY created_at_ms ASC, vv_id ASC LIMIT $limit;",
                json!({"after": after, "uuid_reference": uuid_reference, "created": created,
                    "first": jobs.is_empty(), "limit": CLEANUP_PAGE}),
            )?;
            let page: Vec<TerminalJob> = statement(&mut result, 1, "terminal jobs")?;
            let done = page.len() < CLEANUP_PAGE;
            jobs.extend(page);
            if done {
                return Ok(jobs);
            }
        }
    }

    fn desktop_job_cleanup_plan(&self, paths: &AppPaths) -> Result<CleanupPlan, String> {
        let terminal_jobs = self.desktop_terminal_jobs_for_cleanup()?;
        let download_root =
            paths.effective_download_dir().unwrap_or_else(|_| paths.default_download_dir());
        let mut output_dirs = HashMap::new();
        let mut log_file_count = 0_usize;
        let mut artifact_dir_count = 0_usize;
        for job in &terminal_jobs {
            let log_path = job.logs_path.as_deref().and_then(|path| profile_job_log_path(paths, path));
            if let Some(log_path) = log_path {
                log_file_count += count_job_log_files(&log_path);
            }
            if paths.job_artifacts_dir(&job.id).exists() {
                artifact_dir_count += 1;
            }
            if let Some(params_json) = &job.params_json {
                collect_output_dir_targets(&download_root, &job.id, &job.job_type, params_json, &mut output_dirs);
            }
        }
        let mut managed_output_dirs = Vec::new();
        let mut external_output_dirs = Vec::new();
        for target in output_dirs.into_values().filter(|target| target.path.exists()) {
            match target.class_name {
                CleanupOutputDirClass::Managed => managed_output_dirs.push(target),
                CleanupOutputDirClass::External => external_output_dirs.push(target),
            }
        }
        managed_output_dirs.sort_by(|a, b| a.path.cmp(&b.path));
        external_output_dirs.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(CleanupPlan {
            terminal_jobs,
            log_file_count,
            artifact_dir_count,
            cache_entry_count: count_dir_entries(&paths.cache_dir()).map_err(|error| error.to_string())?,
            managed_output_dirs,
            external_output_dirs,
        })
    }

    pub fn desktop_preview_jobs_cleanup(&self, paths: &AppPaths) -> Result<JobCleanupPreview, String> {
        let plan = self.desktop_job_cleanup_plan(paths)?;
        Ok(JobCleanupPreview {
            terminal_job_count: plan.terminal_jobs.len(),
            log_file_count: plan.log_file_count,
            artifact_dir_count: plan.artifact_dir_count,
            cache_entry_count: plan.cache_entry_count,
            managed_output_dirs: cleanup_output_targets_for_ui(&plan.managed_output_dirs),
            external_output_dirs: cleanup_output_targets_for_ui(&plan.external_output_dirs),
        })
    }

    /// Forgets terminal jobs with their logs, job artifact folders and shared cache entries.
    /// Download output folders are never removed here: they hold library media.
    pub fn desktop_flush_jobs_cache(
        &self,
        paths: &AppPaths,
        options: Option<JobCleanupOptions>,
    ) -> Result<JobCleanupSummary, String> {
        let options = options.unwrap_or_default();
        if options.remove_managed_output_dirs || options.remove_external_output_dirs {
            return Err("Deleting download output folders is not available with the SurrealDB library: those folders hold downloaded media. Nothing was removed; run the cleanup again without the output-folder options.".into());
        }
        let plan = self.desktop_job_cleanup_plan(paths)?;
        let ids = plan.terminal_jobs.iter().map(|job| job.id.clone()).collect::<Vec<_>>();
        let deleted = self.desktop_delete_terminal_jobs(paths, &ids, &TERMINAL_STATUSES)?;
        let removed = deleted.removed.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut failed_paths = Vec::new();
        let mut removed_log_files = 0_usize;
        let mut removed_artifact_dirs = 0_usize;
        for job in plan.terminal_jobs.iter().filter(|job| removed.contains(job.id.as_str())) {
            let (logs, artifacts) =
                remove_job_files(paths, &job.id, job.logs_path.as_deref(), true, true, &mut failed_paths);
            removed_log_files += logs;
            removed_artifact_dirs += artifacts;
        }
        let removed_cache_entries =
            clear_dir_entries_detailed(&paths.cache_dir(), "cache_entry", &mut failed_paths)
                .map_err(|error| error.to_string())?;
        Ok(JobCleanupSummary {
            removed_jobs: deleted.removed.len(),
            kept_jobs_due_to_failures: plan.terminal_jobs.len().saturating_sub(deleted.removed.len()),
            removed_log_files,
            removed_artifact_dirs,
            removed_managed_output_dirs: 0,
            removed_external_output_dirs: 0,
            skipped_managed_output_dirs: plan.managed_output_dirs.len(),
            skipped_external_output_dirs: plan.external_output_dirs.len(),
            removed_cache_entries,
            failed_paths,
        })
    }

    /// Exact batch id, or the single batch whose id starts with the given text.
    fn desktop_resolve_job_batch_id(&self, batch_id_or_prefix: &str) -> Result<String, String> {
        let wanted = batch_id_or_prefix.trim();
        let (bound, uuid_reference) = exact_id_binding(wanted);
        let mut exact = self.query(RESOLVE_BATCH_EXACT, json!({"bound": bound, "uuid_reference": uuid_reference}))?;
        for index in [1, 2] {
            let found: Vec<String> = statement(&mut exact, index, "the batch")?;
            if let Some(batch_id) = found.into_iter().next() {
                return Ok(batch_id);
            }
        }
        let mut prefixed = self.query(RESOLVE_BATCH_PREFIX, json!({"prefix_bound": format!("~{wanted}")}))?;
        let mut matches: Vec<String> = statement(&mut prefixed, 1, "matching batches")?;
        matches.extend(statement::<Vec<String>>(&mut prefixed, 2, "matching attempt batches")?);
        matches.sort();
        matches.dedup();
        match matches.as_slice() {
            [batch_id] => Ok(batch_id.clone()),
            [] => Err(format!("no batch found for {wanted}")),
            _ => Err(format!(
                "batch prefix {wanted} matches multiple batches; enter a longer batch id"
            )),
        }
    }

    fn desktop_batch_job_rows(&self, batch_id: &str, limit: Option<usize>) -> Result<Vec<JobRow>, String> {
        let (bound, uuid_reference) = exact_id_binding(batch_id);
        let limit_clause = if limit.is_some() { "LIMIT $limit" } else { "" };
        let mut result = self.query(
            &format!(
                "LET $batch = IF $uuid_reference {{ $bound }} ELSE {{ string::slice($bound, 1) }};
                 SELECT {JOB_COLUMNS} FROM job WHERE batch_id = $batch
                     ORDER BY created_at_ms ASC, id ASC {limit_clause};"
            ),
            json!({"bound": bound, "uuid_reference": uuid_reference, "limit": limit}),
        )?;
        let rows: Vec<Value> = statement(&mut result, 1, "batch jobs")?;
        rows.into_iter().map(decode_job).collect()
    }

    /// Current rows and archived attempts of one batch, grouped the way batch detail groups them.
    fn desktop_batch_attempts(&self, batch_id_or_prefix: &str) -> Result<BatchAttempts, String> {
        let batch_id = self.desktop_resolve_job_batch_id(batch_id_or_prefix)?;
        let mut rows = self.desktop_batch_job_rows(&batch_id, None)?;
        let (bound, uuid_reference) = exact_id_binding(&batch_id);
        let mut result =
            self.query(BATCH_ATTEMPT_HISTORY, json!({"bound": bound, "uuid_reference": uuid_reference}))?;
        let history: Vec<Value> = statement(&mut result, 1, "batch attempt history")?;
        // An archived attempt whose job row is gone has no durable fields left to show.
        let history = history
            .into_iter()
            .filter(|row| row["job_type"].is_string())
            .map(decode_job)
            .collect::<Result<Vec<_>, _>>()?;
        let mut known = rows.iter().map(|row| row.id.clone()).collect::<HashSet<_>>();
        let mut moved = history
            .iter()
            .map(|row| row.id.clone())
            .filter(|id| !known.contains(id))
            .collect::<Vec<_>>();
        moved.sort();
        moved.dedup();
        for chunk in moved.chunks(DELETE_CHUNK) {
            for row in self.desktop_jobs_by_exact_ids(chunk.iter().map(String::as_str))? {
                if known.insert(row.id.clone()) {
                    rows.push(row);
                }
            }
        }
        rows.extend(history);
        let attempts = build_job_attempt_rows(rows, |_| Ok::<_, String>(None))?;
        Ok(BatchAttempts { batch_id, attempts })
    }

    pub fn desktop_retry_failed_jobs_for_batch_dry_run(
        &self,
        batch_id_or_prefix: &str,
    ) -> Result<RetryBatchFailedSummary, String> {
        let batch = self.desktop_batch_attempts(batch_id_or_prefix)?;
        let mut summary = empty_retry_summary(batch.batch_id, true);
        for group in attempts_by_target(&batch.attempts).values() {
            if has_status(group, &[JobStatus::Succeeded]) {
                summary.skipped_succeeded_jobs += 1;
            } else if has_status(group, &[JobStatus::Queued, JobStatus::Running]) {
                summary.skipped_active_jobs += 1;
            } else {
                if group.iter().any(|row| row.blocked_by_youtube_auth) {
                    summary.blocked_jobs += 1;
                }
                if has_status(group, &[JobStatus::Failed, JobStatus::Canceled]) {
                    summary.matched_retryable_jobs += 1;
                } else {
                    summary.unresolved_jobs += 1;
                }
            }
        }
        summary.reused_active_jobs = summary.skipped_active_jobs;
        Ok(summary)
    }

    /// Retries each unresolved target of one batch once, through the single-job retry path.
    pub fn desktop_retry_failed_jobs_for_batch(
        &self,
        paths: &AppPaths,
        batch_id_or_prefix: &str,
    ) -> Result<RetryBatchFailedSummary, String> {
        if batch_id_or_prefix.trim().is_empty() {
            return Err("batch_id is empty".into());
        }
        let batch = self.desktop_batch_attempts(batch_id_or_prefix)?;
        let mut summary = empty_retry_summary(batch.batch_id.clone(), false);
        let Some(_inflight) = BatchRetryGuard::acquire(&batch.batch_id) else {
            summary.first_error = Some(
                "A retry for this batch is already in progress; skipped the duplicate request.".into(),
            );
            return Ok(summary);
        };
        let mut attempt_before: HashMap<&str, u32> = HashMap::new();
        for row in &batch.attempts {
            let attempt = attempt_before.entry(row.job.id.as_str()).or_default();
            *attempt = (*attempt).max(row.job.attempt_no);
        }
        let mut retryable = Vec::new();
        for group in attempts_by_target(&batch.attempts).values() {
            if has_status(group, &[JobStatus::Succeeded]) {
                summary.skipped_succeeded_jobs += 1;
            } else if has_status(group, &[JobStatus::Queued, JobStatus::Running]) {
                summary.skipped_active_jobs += 1;
            } else if let Some(source) = group
                .iter()
                .rev()
                .find(|row| matches!(row.job.status, JobStatus::Failed | JobStatus::Canceled))
            {
                retryable.push(source.job.id.as_str());
            } else {
                summary.unresolved_jobs += 1;
            }
        }
        summary.matched_retryable_jobs = retryable.len();
        for job_id in retryable {
            match self.desktop_retry_job(paths, job_id) {
                // A reopened row keeps its id and gains an attempt; an unchanged attempt means
                // the row was already active when the retry arrived.
                Ok(row) if row.attempt_no > attempt_before.get(job_id).copied().unwrap_or(0) => {
                    summary.queued_jobs += 1;
                }
                Ok(_) => summary.reused_active_jobs += 1,
                Err(error) => {
                    summary.failed_retries += 1;
                    summary.first_error.get_or_insert(error);
                }
            }
        }
        summary.unresolved_jobs += summary.failed_retries;
        Ok(summary)
    }

    pub fn desktop_repair_batch(
        &self,
        paths: &AppPaths,
        batch_id_or_prefix: &str,
    ) -> Result<RetryBatchFailedSummary, String> {
        let dry_run = self.desktop_retry_failed_jobs_for_batch_dry_run(batch_id_or_prefix)?;
        if dry_run.blocked_jobs > 0 {
            return Ok(RetryBatchFailedSummary {
                failed_retries: dry_run.blocked_jobs,
                first_error: Some(
                    "YouTube auth is blocked for one or more unresolved targets; run Options preflight before Repair Batch."
                        .into(),
                ),
                ..dry_run
            });
        }
        self.desktop_retry_failed_jobs_for_batch(paths, &dry_run.batch_id)
    }

    pub fn desktop_backfill_job_titles_for_batch(
        &self,
        batch_id_or_prefix: &str,
        limit: usize,
    ) -> Result<JobTitleBackfillSummary, String> {
        let batch_id = self.desktop_resolve_job_batch_id(batch_id_or_prefix)?;
        let mut rows = self.desktop_batch_job_rows(&batch_id, Some(limit.clamp(1, 500)))?;
        self.desktop_hydrate_job_titles(&mut rows)?;
        let mut updates = Vec::new();
        let mut missing_titles = 0_usize;
        for row in &rows {
            match row.target_title.as_deref().map(str::trim).filter(|title| !title.is_empty()) {
                Some(title) => {
                    let (bound, uuid_reference) = exact_id_binding(&row.id);
                    updates.push(json!({"bound": bound, "uuid_reference": uuid_reference,
                        "title": format!("~{title}")}));
                }
                None => missing_titles += 1,
            }
        }
        let updated_jobs = if updates.is_empty() {
            0
        } else {
            let _guard = self.writes.lock().map_err(|_| "SurrealDB queue writer is unavailable")?;
            let result = self.query(BACKFILL_TITLES, json!({"updates": updates}))?;
            let receipt: Value = returned_object(result, "updated", "the title backfill receipt")?;
            receipt["updated"].as_u64().ok_or("Invalid title backfill receipt")? as usize
        };
        Ok(JobTitleBackfillSummary { scanned_jobs: rows.len(), updated_jobs, missing_titles })
    }

    /// Applies this build's crash-restart recovery to an exact set of `running` rows while the
    /// queue is paused. The caller guarantees that no worker in any process owns those rows.
    pub fn desktop_recover_orphaned_running_jobs_exact(
        &self,
        expected_job_ids: &[String],
    ) -> Result<OrphanedRunningJobRecoveryReceipt, String> {
        let mut expected =
            expected_job_ids.iter().map(|value| value.trim().to_owned()).collect::<Vec<_>>();
        if expected.is_empty() || expected.iter().any(String::is_empty) {
            return Err("orphaned running-job recovery requires a non-empty exact job-id set".into());
        }
        expected.sort();
        let input_count = expected.len();
        expected.dedup();
        if expected.len() != input_count {
            return Err("orphaned running-job recovery refuses duplicate job IDs".into());
        }
        let _guard = self.writes.lock().map_err(|_| "SurrealDB queue writer is unavailable")?;
        let result = self.query(
            RECOVER_RUNNING_EXACT,
            json!({"ids": bound_ids(expected.iter().map(String::as_str)), "now": now_ms()}),
        )?;
        let outcome: RecoveryOutcome = returned_object(result, "matches", "the recovery receipt")?;
        if !outcome.paused {
            return Err("orphaned running-job recovery requires the global queue to be paused".into());
        }
        if !outcome.matches {
            return Err(format!(
                "orphaned running-job recovery exact-set mismatch: expected {} IDs, found {}",
                expected.len(),
                outcome.found
            ));
        }
        if outcome.recovered != expected.len() || outcome.rows.len() != expected.len() {
            return Err(format!(
                "orphaned running-job recovery count mismatch: expected {}, recovered {}",
                expected.len(),
                outcome.recovered
            ));
        }
        if outcome.rows.iter().any(|row| row.status == "running") {
            return Err("orphaned running-job recovery left an expected row running".into());
        }
        Ok(OrphanedRunningJobRecoveryReceipt {
            schema_version: 1,
            queue_paused: true,
            recovered_at_ms: now_ms(),
            rows: outcome.rows,
        })
    }

    /// Writes every record the purge is about to delete to a JSON-lines file and proves the file
    /// by reading it back. Returns the job ids the verified file holds.
    fn desktop_write_pre_purge_export(&self, path: &Path, ids: &[String]) -> Result<HashSet<String>, String> {
        const TABLES: [&str; 5] = [
            "job",
            "job_attempt",
            "trial_worker_ticket",
            "job_selected_download",
            "media_provider_metadata_repair_change",
        ];
        let failed = |error: std::io::Error| format!("Could not write the pre-purge export: {error}");
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(failed)?;
        let mut exported = HashSet::new();
        for chunk in ids.chunks(DELETE_CHUNK) {
            let mut result =
                self.query(PURGE_EXPORT, json!({"ids": bound_ids(chunk.iter().map(String::as_str))}))?;
            let mut lines = String::new();
            for (index, table) in TABLES.iter().enumerate() {
                let records: Vec<Value> = statement(&mut result, index + 1, "records to export")?;
                for record in records {
                    if *table == "job" {
                        let id = record["vv_id"].as_str().ok_or("An exported job has no stable ID")?;
                        exported.insert(id.to_owned());
                    }
                    lines.push_str(&json!({"table": table, "record": record}).to_string());
                    lines.push('\n');
                }
            }
            file.write_all(lines.as_bytes()).map_err(failed)?;
        }
        file.sync_all().map_err(failed)?;
        drop(file);
        let mut verified = HashSet::new();
        for line in BufReader::new(std::fs::File::open(path).map_err(failed)?).lines() {
            let entry: Value = serde_json::from_str(&line.map_err(failed)?)
                .map_err(|_| "The pre-purge export could not be read back")?;
            if entry["table"] == "job" {
                let id = entry["record"]["vv_id"].as_str().ok_or("The pre-purge export lost a job ID")?;
                verified.insert(id.to_owned());
            }
        }
        if verified != exported {
            return Err("The pre-purge export does not match the selected jobs; nothing was deleted".into());
        }
        Ok(verified)
    }

    /// Purges old terminal job history of the purgeable job types. Execute first exports every
    /// record it will delete to `<profile>/db/backups/pre_purge_<utc>.jsonl` and verifies it.
    pub fn desktop_purge_terminal_job_history(
        &self,
        paths: &AppPaths,
        older_than_days: u32,
        include_succeeded: bool,
        dry_run: bool,
    ) -> Result<PurgeTerminalHistoryReceipt, String> {
        self.desktop_purge_terminal_job_history_until(paths, older_than_days, include_succeeded, dry_run, &|| false)
    }

    /// `desktop_purge_terminal_job_history` for the automatic retention run: `stop` is checked
    /// before each delete chunk, so app shutdown never waits for the whole purge. Rows already
    /// deleted stay in the verified export.
    pub fn desktop_purge_terminal_job_history_until(
        &self,
        paths: &AppPaths,
        older_than_days: u32,
        include_succeeded: bool,
        dry_run: bool,
        stop: &dyn Fn() -> bool,
    ) -> Result<PurgeTerminalHistoryReceipt, String> {
        let mut statuses = FAILED_OR_CANCELED.to_vec();
        if include_succeeded {
            statuses.push("succeeded");
        }
        let cutoff_ms = if older_than_days == 0 {
            i64::MAX
        } else {
            now_ms().saturating_sub(i64::from(older_than_days).saturating_mul(86_400_000))
        };
        let types = serde_json::to_value(PURGEABLE_TERMINAL_JOB_TYPES)
            .map_err(|_| "Could not name the purgeable job types")?;
        let mut result = self.query_with_response_limit(
            PURGE_SELECTION,
            json!({"types": types, "statuses": statuses, "cutoff": cutoff_ms, "select_rows": !dry_run}),
            256 * 1024 * 1024,
        )?;
        let counts_by_type_status: Vec<PurgeTerminalHistoryCountRow> =
            statement(&mut result, 0, "purge counts")?;
        let matching: Vec<LogRow> = statement(&mut result, 1, "purge selection")?;
        let total = counts_by_type_status.iter().map(|row| row.count).sum();
        if dry_run || matching.is_empty() {
            return Ok(PurgeTerminalHistoryReceipt {
                dry_run,
                counts_by_type_status,
                total,
                backup_path: None,
                deleted: 0,
            });
        }

        let backups_dir = paths.db_dir().join("backups");
        std::fs::create_dir_all(&backups_dir)
            .map_err(|error| format!("Could not create the backup folder: {error}"))?;
        let backup_path =
            backups_dir.join(format!("pre_purge_{}.jsonl", format_yyyymmdd_hhmmss_utc(now_ms())));
        let ids = matching.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        let exported = self.desktop_write_pre_purge_export(&backup_path, &ids)?;
        crate::surreal_parity_runtime_settings::prune_pre_purge_exports(paths, &backups_dir, &backup_path);
        // Only jobs proven to be in the export may be deleted.
        let ids = ids.into_iter().filter(|id| exported.contains(id)).collect::<Vec<_>>();
        let mut removed_ids = HashSet::new();
        for chunk in ids.chunks(DELETE_CHUNK) {
            if stop() {
                break;
            }
            // As SQLite retries a chunk while the writer lane is briefly busy.
            let mut attempt = 0;
            let deleted = loop {
                match self.desktop_delete_terminal_jobs(paths, chunk, &statuses) {
                    Ok(deleted) => break deleted,
                    Err(error) if attempt < PURGE_CHUNK_RETRIES && error.contains("transaction conflicted") && !stop() => {
                        attempt += 1;
                        std::thread::sleep(std::time::Duration::from_secs(2));
                    }
                    Err(error) => return Err(error),
                }
            };
            removed_ids.extend(deleted.removed);
            // Let queued writers take the store between chunks.
            std::thread::sleep(PURGE_CHUNK_YIELD);
        }
        let removed = removed_ids.iter().map(String::as_str).collect::<HashSet<_>>();
        // Best effort, after the rows are gone: a leftover file is inert.
        let mut ignored = Vec::new();
        for row in matching.iter().filter(|row| removed.contains(row.id.as_str())) {
            remove_job_files(paths, &row.id, row.logs_path.as_deref(), true, true, &mut ignored);
        }
        Ok(PurgeTerminalHistoryReceipt {
            dry_run,
            counts_by_type_status,
            total,
            backup_path: Some(backup_path.to_string_lossy().into_owned()),
            deleted: removed.len() as u64,
        })
    }
}
