//! WP-0353 command parity (protection): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_protection.rs`.
//!
//! Scope rule: the SurrealDB workers key the YouTube cooldown by
//! `(provider='youtube', operation=POLICY_STATE_OPERATION, auth_fingerprint, runtime_epoch)`, where the
//! fingerprint is the saved-session cookie digest (or `anonymous`). The Options/Diagnostics
//! projection uses the same global scope as `desktop_youtube_gate`
//! (`surreal_youtube_auth_fingerprint` + the current runtime epoch).
//!
//! String parameters that could be auto-typed by the JSON RPC (`cookie:...` parses as a record id,
//! canonical UUIDs as `uuid`) are sent with a leading `~` and unwrapped with `string::slice(.., 1)`,
//! the convention used by the existing `surreal_*` queries.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    config,
    jobs::{
        surreal_youtube_auth_fingerprint, AntiBotPacingSettings, YoutubeProtectionHistoryExportReceipt,
        YoutubeProtectionSnapshotProjection, YoutubeProtectionStatus, DEFAULT_RECURRING_JITTER_SECS,
        DEFAULT_RECURRING_MIN_INTERVAL_SECS, DEFAULT_UPDATE_ALL_BATCH, MAX_RECURRING_JITTER_SECS,
        MAX_RECURRING_MIN_INTERVAL_SECS, MAX_UPDATE_ALL_BATCH, META_KEY_RECURRING_JITTER_SECS,
        META_KEY_RECURRING_MIN_INTERVAL_SECS, META_KEY_UPDATE_ALL_BATCH,
    },
    paths::AppPaths,
    library::canonical_media_source,
    provider_metadata::{
        classify_repair_title, valid_candidate_title, ProviderTitleRepairClass,
        ProviderTitleRepairPageReceipt, ProviderTitleRepairStatus, RepairCandidate,
    },
    surreal_trial::SurrealTrial,
    surreal_trial_work_store::now_ms,
    youtube_protection::{
        self, DownloaderBaselinePolicy, DownloaderHistoryCursor, DownloaderHistoryResetReceipt,
        DownloaderOutcomeClassTotal, DownloaderOutcomeSummary, DownloaderPolicyHistory,
        DownloaderPolicyMode, DownloaderPolicyReplayReceipt, DownloaderPolicySnapshot,
        DownloaderRuntimeCapabilities, DownloaderTransitionEvidenceSnapshot,
        DownloaderTransitionSummary, YoutubeCooldownSettings, COOLDOWN_META_KEY,
        OPERATION_DOWNLOAD, OPERATION_ENUMERATION, POLICY_STATE_OPERATION,
    },
};

const HISTORY_RESET_BATCH: usize = 1_000;
/// Key of the single provider-title repair checkpoint row (SQLite: `singleton=1`).
const REPAIR_CHECKPOINT_SINGLETON: i64 = 1;
const REPAIR_CANDIDATE_CHUNK: usize = 150;
const REPAIR_JOB_TYPE: &str = "download_direct_url";
/// One repair page (or checkpoint reset) at a time; the SQLite build serialized them on its
/// writer.
static REPAIR_PAGE_LOCK: Mutex<()> = Mutex::new(());
const HISTORY_PAGE: usize = 1_000;
const CONTROLLED_PROBE_REFUSED: &str =
    "A controlled retry requires a download cooldown; other holds are not changed";
const POLICY_CONFLICT: &str = "Conflicting YouTube cooldown state for this scope";

/// Saved pacing and cooldown settings, read by primary key from the same `meta` rows the SQLite
/// build uses.
const SETTINGS: &str = r#"
RETURN {
    settings_interval: type::record('meta', $interval_key).value,
    settings_jitter: type::record('meta', $jitter_key).value,
    settings_batch: type::record('meta', $batch_key).value,
    settings_cooldown: type::record('meta', $cooldown_key).value
};
"#;

/// One read transaction for a protection scope: the policy row, saved settings and (when
/// `$history`) the bounded history page with its totals.
const SCOPE_STATE: &str = r#"
BEGIN TRANSACTION;
LET $scope_fingerprint = string::slice($fingerprint, 1);
LET $scope_epoch = string::slice($epoch, 1);
-- A running cooldown belongs to the scope in every runtime epoch, as in `fn::vv_provider_policy`.
LET $policies = SELECT mode, corroboration_count, success_streak, entered_at_ms, last_evidence_at_ms,
        next_eligible_probe_at_ms, version, cooldown_failed_probe_count, mode = 'cooldown' AS cooling,
        next_eligible_probe_at_ms ?? ((last_evidence_at_ms ?? entered_at_ms ?? 0) + 3600000) AS due
    FROM downloader_policy_state WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND (mode = 'cooldown' OR runtime_epoch = $scope_epoch)
    ORDER BY cooling DESC, due DESC LIMIT 1;
LET $outcomes = IF $history {
    SELECT vv_id, target_fingerprint, occurred_at_ms, outcome_class, error_signature, incident_id,
            duration_ms, baseline_policy_json, effective_policy_json
        FROM downloader_outcome WHERE provider = 'youtube' AND operation = $operation
            AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
        ORDER BY occurred_at_ms DESC, vv_id DESC LIMIT $limit
} ELSE { [] };
LET $transitions = IF $history {
    SELECT vv_id, before_mode, after_mode, reason, evidence_ids_json, evidence_snapshot_json, occurred_at_ms
        FROM downloader_policy_transition WHERE provider = 'youtube' AND operation = $operation
            AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
        ORDER BY occurred_at_ms DESC, vv_id DESC LIMIT $limit
} ELSE { [] };
LET $raw_total = IF $history {
    (SELECT count() AS total FROM downloader_outcome WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch GROUP ALL)[0].total ?? 0
} ELSE { 0 };
LET $transition_total = IF $history {
    (SELECT count() AS total FROM downloader_policy_transition WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch GROUP ALL)[0].total ?? 0
} ELSE { 0 };
LET $rollups = IF $history {
    SELECT outcome_class, math::sum(event_count) AS event_count FROM downloader_outcome_rollup
        WHERE provider = 'youtube' AND operation = $operation
            AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
        GROUP BY outcome_class
} ELSE { [] };
RETURN {
    policies: $policies, outcomes: $outcomes, transitions: $transitions, raw_total: $raw_total,
    transition_total: $transition_total, rollups: $rollups,
    settings_interval: type::record('meta', $interval_key).value,
    settings_jitter: type::record('meta', $jitter_key).value,
    settings_batch: type::record('meta', $batch_key).value,
    settings_cooldown: type::record('meta', $cooldown_key).value
};
COMMIT TRANSACTION;
"#;

/// Saves `meta` values behind the durable mutation-generation claim the SQLite build keeps in
/// `youtube_protection_mutation_generation`. A stale generation changes nothing.
const SETTINGS_WRITE: &str = r#"
BEGIN TRANSACTION;
LET $claim_operation = string::slice($claim, 1);
LET $generations = SELECT VALUE generation FROM youtube_protection_mutation_generation
    WHERE operation = $claim_operation;
LET $latest = math::max(array::concat([0], $generations));
LET $stale = $generation < $latest OR ($generation = $latest AND $allow_equal = false);
IF $stale = false {
    UPSERT type::record('youtube_protection_mutation_generation', $claim_key)
        SET operation = $claim_operation, generation = $generation, updated_at_ms = $now RETURN NONE;
    FOR $entry IN $entries {
        UPSERT type::record('meta', $entry.key)
            SET key = $entry.key, value = string::slice($entry.value, 1) RETURN NONE;
    };
};
RETURN { stale: $stale, latest: $latest };
COMMIT TRANSACTION;
"#;

/// Operator "retry now": same rule as the SQLite build and as the selected-download start in
/// `surreal_desktop_queue.rs`. A live canary claim (`trial_canary_*`) is never removed or renewed.
const CONTROLLED_PROBE: &str = r#"
BEGIN TRANSACTION;
LET $scope_fingerprint = string::slice($fingerprint, 1);
LET $scope_epoch = string::slice($epoch, 1);
LET $rows = SELECT id, mode, corroboration_count, success_streak, entered_at_ms, last_evidence_at_ms,
        next_eligible_probe_at_ms, version, cooldown_failed_probe_count, next_eligible_probe_at_ms ?? ((last_evidence_at_ms ?? entered_at_ms ?? 0) + 3600000) AS due
    FROM downloader_policy_state WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint;
LET $policies = SELECT * FROM $rows WHERE mode = 'cooldown' ORDER BY due DESC LIMIT 1;
LET $policy = $policies[0];
LET $held = array::len($policies) = 1;
LET $earliest = IF $held {
    math::max([$now, ($policy.last_evidence_at_ms ?? $policy.entered_at_ms ?? $now) + 300000])
} ELSE { NONE };
LET $reschedule = $held AND $policy.due > $earliest;
LET $version = math::max(array::concat([1], $rows.map(|$row| $row.version ?? 1))) + 1;
IF $reschedule {
    UPDATE $rows.filter(|$row| $row.mode = 'cooldown' AND $row.due > $earliest).map(|$row| $row.id)
        SET next_eligible_probe_at_ms = $earliest, version = $version RETURN NONE;
    CREATE type::record('downloader_policy_transition', $transition)
        SET vv_id = $transition, provider = 'youtube', operation = $operation,
            auth_fingerprint = $scope_fingerprint, runtime_epoch = $scope_epoch, before_mode = 'cooldown',
            after_mode = 'cooldown', reason = 'operator_controlled_probe', evidence_ids_json = '[]',
            occurred_at_ms = $now RETURN NONE;
};
RETURN {
    probe_scope_rows: array::len($policies), held: $held, rescheduled: $reschedule,
    earliest: $earliest, version: $version, policy: $policy
};
COMMIT TRANSACTION;
"#;

/// Operator "return to baseline". Also clears the SurrealDB-only canary claim so a canary that is
/// still running cannot re-enter or extend the cooldown that was just lifted.
const RETURN_TO_BASELINE: &str = r#"
BEGIN TRANSACTION;
LET $scope_fingerprint = string::slice($fingerprint, 1);
LET $scope_epoch = string::slice($epoch, 1);
LET $rows = SELECT id, mode, version, runtime_epoch FROM downloader_policy_state
    WHERE provider = 'youtube' AND operation = $operation AND auth_fingerprint = $scope_fingerprint;
LET $current = $rows.filter(|$row| $row.runtime_epoch = $scope_epoch);
LET $cooling = $rows.filter(|$row| $row.mode = 'cooldown');
LET $conflict = array::len($current) > 1;
LET $previous_mode = IF array::len($cooling) > 0 { 'cooldown' } ELSE { 'normal' };
LET $version = math::max(array::concat([1], $rows.map(|$row| $row.version ?? 1))) + 1;
LET $record = $current[0].id ?? type::record('downloader_policy_state',
    string::concat('youtube__', $operation, '__', $scope_fingerprint, '__', $scope_epoch));
IF $conflict = false {
    CREATE type::record('downloader_policy_transition', $transition)
        SET vv_id = $transition, provider = 'youtube', operation = $operation,
            auth_fingerprint = $scope_fingerprint, runtime_epoch = $scope_epoch,
            before_mode = $previous_mode,
            after_mode = 'normal', reason = 'operator_return_to_baseline', evidence_ids_json = '[]',
            occurred_at_ms = $now RETURN NONE;
    UPSERT $record SET provider = 'youtube', operation = $operation, auth_fingerprint = $scope_fingerprint,
        runtime_epoch = $scope_epoch, mode = 'normal', corroboration_count = 0, success_streak = 0,
        entered_at_ms = $now, last_evidence_at_ms = $now, next_eligible_probe_at_ms = NULL,
        version = $version, cooldown_failed_probe_count = 0, trial_canary_job_id = NONE,
        trial_canary_attempt = NONE, trial_canary_nonce = NONE RETURN NONE;
    -- The wait of an earlier runtime epoch is the same wait; it ends here too.
    UPDATE $cooling.map(|$row| $row.id) SET mode = 'normal', entered_at_ms = $now, last_evidence_at_ms = $now,
        next_eligible_probe_at_ms = NULL, version = $version, cooldown_failed_probe_count = 0,
        trial_canary_job_id = NONE, trial_canary_attempt = NONE, trial_canary_nonce = NONE RETURN NONE;
};
RETURN { baseline_conflict: $conflict, previous_mode: $previous_mode, version: $version };
COMMIT TRANSACTION;
"#;

const OUTCOMES_PAGE: &str = r#"
LET $cursor_id = IF $cursor_uuid { $cursor_bound } ELSE { string::slice($cursor_bound, 1) };
SELECT vv_id, target_fingerprint, occurred_at_ms, outcome_class, error_signature, incident_id,
        duration_ms, baseline_policy_json, effective_policy_json
    FROM downloader_outcome WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = string::slice($fingerprint, 1) AND runtime_epoch = string::slice($epoch, 1)
        AND ($has_cursor = false OR occurred_at_ms < $cursor_ms
            OR (occurred_at_ms = $cursor_ms AND vv_id < $cursor_id))
    ORDER BY occurred_at_ms DESC, vv_id DESC LIMIT $limit;
"#;

const TRANSITIONS_PAGE: &str = r#"
LET $cursor_id = IF $cursor_uuid { $cursor_bound } ELSE { string::slice($cursor_bound, 1) };
SELECT vv_id, before_mode, after_mode, reason, evidence_ids_json, evidence_snapshot_json, occurred_at_ms
    FROM downloader_policy_transition WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = string::slice($fingerprint, 1) AND runtime_epoch = string::slice($epoch, 1)
        AND ($has_cursor = false OR occurred_at_ms < $cursor_ms
            OR (occurred_at_ms = $cursor_ms AND vv_id < $cursor_id))
    ORDER BY occurred_at_ms DESC, vv_id DESC LIMIT $limit;
"#;

const REPLAY_PAGE: &str = r#"
LET $cursor_id = IF $cursor_uuid { $cursor_bound } ELSE { string::slice($cursor_bound, 1) };
SELECT vv_id, after_mode, reason, evidence_snapshot_json, occurred_at_ms
    FROM downloader_policy_transition WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = string::slice($fingerprint, 1) AND runtime_epoch = string::slice($epoch, 1)
        AND ($has_cursor = false OR occurred_at_ms > $cursor_ms
            OR (occurred_at_ms = $cursor_ms AND vv_id > $cursor_id))
    ORDER BY occurred_at_ms ASC, vv_id ASC LIMIT $limit;
"#;

/// One bounded reset batch. The first batch removes the scope's rollups, policy row and legacy
/// canary lease and records a continuation; every batch removes at most `$batch` outcomes and
/// `$batch` transitions. Rows are bounded by the continuation's start time (`surreal_cutoff_ms`),
/// or by the SQLite row ids of a continuation that was migrated mid-reset, so history written
/// after the reset started is kept, as in the SQLite build.
const HISTORY_RESET: &str = r#"
BEGIN TRANSACTION;
LET $scope_fingerprint = string::slice($fingerprint, 1);
LET $scope_epoch = string::slice($epoch, 1);
LET $claim_operation = string::slice($claim, 1);
LET $resets = SELECT * FROM downloader_history_reset WHERE provider = 'youtube' AND operation = $operation
    AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch LIMIT 1;
LET $existing = $resets[0];
LET $active = array::len($resets) > 0;
LET $generations = SELECT VALUE generation FROM youtube_protection_mutation_generation
    WHERE operation = $claim_operation;
LET $latest = math::max(array::concat([0], $generations));
LET $stale = $generation < $latest OR ($generation = $latest AND $active = false);
LET $proceed = $stale = false;
LET $fresh = $proceed AND $active = false;
IF $proceed {
    UPSERT type::record('youtube_protection_mutation_generation', $claim_key)
        SET operation = $claim_operation, generation = $generation, updated_at_ms = $now RETURN NONE;
};
LET $rollup_ids = IF $fresh {
    SELECT VALUE id FROM downloader_outcome_rollup WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
} ELSE { [] };
LET $state_ids = IF $fresh {
    SELECT VALUE id FROM downloader_policy_state WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
} ELSE { [] };
LET $lease_ids = IF $fresh {
    SELECT VALUE id FROM downloader_canary_lease WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
} ELSE { [] };
IF $fresh {
    DELETE $rollup_ids RETURN NONE;
    DELETE $state_ids RETURN NONE;
    DELETE $lease_ids RETURN NONE;
};
LET $reset_id = IF $active { $existing.reset_id } ELSE { $new_reset_id };
LET $record = IF $active { $existing.id } ELSE { type::record('downloader_history_reset', $new_reset_id) };
LET $cutoff = IF $active { $existing.surreal_cutoff_ms ?? -1 } ELSE { $now };
LET $outcome_max = IF $active { $existing.outcome_max_rowid ?? 0 } ELSE { 0 };
LET $transition_max = IF $active { $existing.transition_max_rowid ?? 0 } ELSE { 0 };
LET $outcome_ids = IF $proceed {
    SELECT VALUE id FROM downloader_outcome WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
        AND (occurred_at_ms <= $cutoff OR (vv_sqlite_rowid ?? 9223372036854775807) <= $outcome_max)
        LIMIT $batch
} ELSE { [] };
LET $transition_ids = IF $proceed {
    SELECT VALUE id FROM downloader_policy_transition WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
        AND (occurred_at_ms <= $cutoff OR (vv_sqlite_rowid ?? 9223372036854775807) <= $transition_max)
        LIMIT $batch
} ELSE { [] };
IF $proceed {
    DELETE $outcome_ids RETURN NONE;
    DELETE $transition_ids RETURN NONE;
};
LET $outcomes_more = IF $proceed {
    array::len(SELECT VALUE id FROM downloader_outcome WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
        AND (occurred_at_ms <= $cutoff OR (vv_sqlite_rowid ?? 9223372036854775807) <= $outcome_max)
        LIMIT 1) > 0
} ELSE { false };
LET $transitions_more = IF $proceed {
    array::len(SELECT VALUE id FROM downloader_policy_transition WHERE provider = 'youtube' AND operation = $operation
        AND auth_fingerprint = $scope_fingerprint AND runtime_epoch = $scope_epoch
        AND (occurred_at_ms <= $cutoff OR (vv_sqlite_rowid ?? 9223372036854775807) <= $transition_max)
        LIMIT 1) > 0
} ELSE { false };
LET $has_more = $outcomes_more OR $transitions_more;
LET $outcomes_deleted = (IF $active { $existing.outcomes_deleted ?? 0 } ELSE { 0 }) + array::len($outcome_ids);
LET $transitions_deleted = (IF $active { $existing.transitions_deleted ?? 0 } ELSE { 0 }) + array::len($transition_ids);
LET $rollups_deleted = IF $active { $existing.rollups_deleted ?? 0 } ELSE { array::len($rollup_ids) };
LET $states_deleted = IF $active { $existing.states_deleted ?? 0 } ELSE { array::len($state_ids) };
LET $leases_deleted = IF $active { $existing.leases_deleted ?? 0 } ELSE { array::len($lease_ids) };
IF $proceed AND $has_more {
    UPSERT $record SET reset_id = $reset_id, provider = 'youtube', operation = $operation,
        auth_fingerprint = $scope_fingerprint, runtime_epoch = $scope_epoch,
        outcome_max_rowid = $outcome_max, transition_max_rowid = $transition_max,
        surreal_cutoff_ms = IF $cutoff < 0 { NONE } ELSE { $cutoff },
        outcomes_deleted = $outcomes_deleted, transitions_deleted = $transitions_deleted,
        rollups_deleted = $rollups_deleted, states_deleted = $states_deleted,
        leases_deleted = $leases_deleted RETURN NONE;
};
IF $proceed AND $has_more = false AND $active {
    DELETE $record RETURN NONE;
};
RETURN {
    reset_stale: $stale, latest: $latest, reset_id: $reset_id, has_more: $has_more,
    outcomes_deleted: $outcomes_deleted, transitions_deleted: $transitions_deleted,
    rollups_deleted: $rollups_deleted, states_deleted: $states_deleted, leases_deleted: $leases_deleted
};
COMMIT TRANSACTION;
"#;

/// Provider-title repair checkpoint plus the same candidate and receipt counts the SQLite status
/// reports. Read-only.
const REPAIR_STATUS: &str = r#"
BEGIN TRANSACTION;
LET $checkpoint = (SELECT state, after_job_created_at_ms, after_job_id, scanned_count, repaired_count,
        conflict_count, unavailable_count
    FROM media_provider_metadata_repair_checkpoint WHERE singleton = $singleton LIMIT 1)[0];
LET $after_ms = $checkpoint.after_job_created_at_ms;
LET $after_id = $checkpoint.after_job_id;
LET $total = (SELECT count() AS total FROM job WITH INDEX idx_vv_provider_refresh_pending
    WHERE type = 'download_direct_url' GROUP ALL)[0].total ?? 0;
LET $remaining = IF $after_ms = NONE OR $after_ms = NULL { $total } ELSE {
    (SELECT count() AS total FROM job WITH INDEX idx_vv_job_created
        WHERE type = 'download_direct_url' AND (created_at_ms > $after_ms
            OR (created_at_ms = $after_ms AND ($after_id = NONE OR $after_id = NULL OR vv_id > $after_id)))
        GROUP ALL)[0].total ?? 0
};
RETURN {
    checkpoint: $checkpoint, total_candidates: $total, remaining_candidates: $remaining,
    canonical_identities: (SELECT count() AS total FROM media_provider_metadata GROUP ALL)[0].total ?? 0,
    canonical_titles: (SELECT count() AS total FROM media_provider_metadata
        WHERE raw_title != NONE AND raw_title != NULL GROUP ALL)[0].total ?? 0,
    observation_receipts: (SELECT count() AS total FROM media_provider_metadata_observation GROUP ALL)[0].total ?? 0,
    repair_change_receipts: (SELECT count() AS total FROM media_provider_metadata_repair_change GROUP ALL)[0].total ?? 0
};
COMMIT TRANSACTION;
"#;

/// The checkpoint and the next page of download jobs after it, oldest first (the SQLite keyset
/// `ORDER BY created_at_ms,id`). A completed checkpoint reads no jobs.
const REPAIR_PAGE_READ: &str = r#"
BEGIN TRANSACTION;
LET $checkpoint = (SELECT state, after_job_created_at_ms, after_job_id, scanned_count, repaired_count,
        conflict_count, unavailable_count
    FROM media_provider_metadata_repair_checkpoint WHERE singleton = $singleton LIMIT 1)[0];
LET $after_ms = $checkpoint.after_job_created_at_ms;
LET $after_id = $checkpoint.after_job_id;
LET $jobs = IF $checkpoint = NONE OR $checkpoint.state = 'completed' { [] } ELSE {
    SELECT vv_id, created_at_ms, target_title, params_json FROM job WITH INDEX idx_vv_job_created
        WHERE type = $job_type AND ($after_ms = NONE OR $after_ms = NULL
            OR created_at_ms > $after_ms
            OR (created_at_ms = $after_ms AND ($after_id = NONE OR $after_id = NULL OR vv_id > $after_id)))
        ORDER BY created_at_ms ASC, vv_id ASC LIMIT $limit
};
RETURN { repair_checkpoint: $checkpoint, jobs: $jobs };
COMMIT TRANSACTION;
"#;

/// Applies one prepared repair page. Nothing is written unless the checkpoint is still the one the
/// page was prepared from. A title is replaced only while the job still holds the title that was
/// classified (SQLite: `WHERE target_title IS ?`); each replacement leaves one change receipt,
/// keyed by job and new title (SQLite: `UNIQUE(job_id,after_title)`).
const REPAIR_PAGE_WRITE: &str = r#"
BEGIN TRANSACTION;
LET $checkpoint = (SELECT id, state, after_job_created_at_ms, scanned_count, repaired_count
    FROM media_provider_metadata_repair_checkpoint WHERE singleton = $singleton LIMIT 1)[0];
LET $unchanged = $checkpoint != NONE AND $checkpoint.state = $expected.state
    AND ($checkpoint.scanned_count ?? 0) = $expected.scanned
    AND ($checkpoint.after_job_created_at_ms ?? NULL) = $expected.after_ms;
LET $eligible = IF $unchanged {
    $repairs.filter(|$repair| {
        LET $job = type::record('job',
            IF $repair.uuid_reference { $repair.bound } ELSE { string::slice($repair.bound, 1) });
        LET $current = $job.target_title;
        LET $same_title = IF $repair.before = NULL { ($current = NONE OR $current = NULL) }
            ELSE { ($current = string::slice($repair.before, 1)) };
        RETURN $job.type = $job_type AND $same_title;
    })
} ELSE { [] };
FOR $repair IN $eligible {
    LET $job_id = IF $repair.uuid_reference { $repair.bound } ELSE { string::slice($repair.bound, 1) };
    LET $next_title = string::slice($repair.after, 1);
    UPDATE type::record('job', $job_id) SET target_title = $next_title RETURN NONE;
    INSERT IGNORE INTO media_provider_metadata_repair_change {
        id: $repair.receipt_key, change_id: $repair.change_id, job_id: $job_id, service: $repair.service,
        media_id: string::slice($repair.media_id, 1), classification: $repair.classification,
        before_title: IF $repair.before = NULL { NULL } ELSE { string::slice($repair.before, 1) },
        after_title: $next_title, title_provenance: $repair.provenance, changed_at_ms: $now
    } RETURN NONE;
};
LET $page_repaired = array::len($eligible);
IF $unchanged {
    UPDATE $checkpoint.id SET state = $state, scanned_count = $scanned,
        repaired_count = ($checkpoint.repaired_count ?? 0) + $page_repaired,
        conflict_count = $conflicts, unavailable_count = $unavailable, updated_at_ms = $now,
        last_error = NULL RETURN NONE;
};
IF $unchanged AND $advance {
    UPDATE $checkpoint.id SET after_job_created_at_ms = $after_ms,
        after_job_id = IF $after_uuid { $after_bound } ELSE { string::slice($after_bound, 1) } RETURN NONE;
};
RETURN { repair_applied: $unchanged, page_repaired: $page_repaired };
COMMIT TRANSACTION;
"#;

/// Title candidates for one chunk of repair requests, in request order: operator override,
/// provider title, then the linked library item or the newest library item saved from the job URL
/// or the identity's canonical URL (SQLite: `repair_candidates_batch`). The same sources as
/// `TITLE_CANDIDATES` in `surreal_desktop_jobs.rs`; the library lookups here are bound equality
/// probes on `idx_vv_library_uri` because the page reads up to 500 jobs at a time.
const REPAIR_TITLE_CANDIDATES: &str = r#"
RETURN $sources.map(|$source| {
    LET $media_id = string::slice($source.media_id, 1);
    LET $source_url = string::slice($source.url, 1);
    LET $overrides = SELECT VALUE title FROM media_title_override
        WHERE service = $source.service AND media_id = $media_id LIMIT 1;
    LET $remote = SELECT VALUE raw_title FROM media_provider_metadata
        WHERE service = $source.service AND media_id = $media_id LIMIT 1;
    LET $identity = SELECT library_item_id, canonical_url FROM ONLY
        type::record('media_source_identity', string::concat($source.service, '__', $media_id));
    LET $linked = IF $identity.library_item_id != NONE AND $identity.library_item_id != NULL {
        SELECT VALUE title FROM ONLY type::record('library_item', $identity.library_item_id)
    } ELSE { NONE };
    LET $canonical_url = $identity.canonical_url;
    LET $by_url = IF $linked != NONE AND $linked != NULL { [] } ELSE {
        SELECT title, created_at_ms, vv_id FROM library_item WITH INDEX idx_vv_library_uri
            WHERE source_uri = $source_url ORDER BY created_at_ms DESC, vv_id DESC LIMIT 1
    };
    LET $by_canonical = IF ($linked != NONE AND $linked != NULL) OR $canonical_url = NONE
        OR $canonical_url = NULL OR $canonical_url = $source_url { [] } ELSE {
        SELECT title, created_at_ms, vv_id FROM library_item WITH INDEX idx_vv_library_uri
            WHERE source_uri = $canonical_url ORDER BY created_at_ms DESC, vv_id DESC LIMIT 1
    };
    LET $direct = SELECT title, created_at_ms, vv_id FROM array::concat($by_url, $by_canonical)
        ORDER BY created_at_ms DESC, vv_id DESC LIMIT 1;
    RETURN { override_title: $overrides[0], remote_title: $remote[0], library_title: $linked ?? $direct[0].title };
});
"#;

const REPAIR_RESET: &str = r#"
UPDATE media_provider_metadata_repair_checkpoint SET state = 'idle', after_job_created_at_ms = NULL,
    after_job_id = NULL, scanned_count = 0, repaired_count = 0, conflict_count = 0,
    unavailable_count = 0, updated_at_ms = $now, last_error = NULL
    WHERE singleton = $singleton RETURN NONE;
"#;

#[derive(Deserialize)]
struct PolicyRow {
    mode: Option<String>,
    corroboration_count: Option<i64>,
    success_streak: Option<i64>,
    entered_at_ms: Option<i64>,
    last_evidence_at_ms: Option<i64>,
    next_eligible_probe_at_ms: Option<i64>,
    version: Option<i64>,
    cooldown_failed_probe_count: Option<i64>,
}

#[derive(Deserialize)]
struct OutcomeRow {
    #[serde(default)]
    vv_id: String,
    #[serde(default)]
    target_fingerprint: String,
    occurred_at_ms: i64,
    outcome_class: String,
    error_signature: Option<String>,
    incident_id: Option<String>,
    duration_ms: Option<i64>,
    baseline_policy_json: String,
    effective_policy_json: String,
}

#[derive(Deserialize)]
struct TransitionRow {
    #[serde(default)]
    vv_id: String,
    #[serde(default)]
    before_mode: String,
    after_mode: String,
    reason: String,
    evidence_ids_json: Option<String>,
    evidence_snapshot_json: Option<String>,
    occurred_at_ms: i64,
}

#[derive(Deserialize)]
struct RollupRow {
    outcome_class: String,
    event_count: Value,
}

#[derive(Deserialize)]
struct SavedSettings {
    settings_interval: Option<Value>,
    settings_jitter: Option<Value>,
    settings_batch: Option<Value>,
    settings_cooldown: Option<Value>,
}

#[derive(Deserialize)]
struct ScopeState {
    policies: Vec<PolicyRow>,
    #[serde(default)]
    outcomes: Vec<OutcomeRow>,
    #[serde(default)]
    transitions: Vec<TransitionRow>,
    #[serde(default)]
    raw_total: u64,
    #[serde(default)]
    transition_total: u64,
    #[serde(default)]
    rollups: Vec<RollupRow>,
    #[serde(flatten)]
    settings: SavedSettings,
}

#[derive(Deserialize)]
struct ClaimReceipt {
    stale: bool,
    #[serde(default)]
    latest: i64,
}

#[derive(Deserialize)]
struct ProbeReceipt {
    probe_scope_rows: usize,
    held: bool,
    rescheduled: bool,
    earliest: Option<i64>,
    version: i64,
    policy: Option<PolicyRow>,
}

#[derive(Deserialize)]
struct BaselineReceipt {
    baseline_conflict: bool,
}

#[derive(Deserialize)]
struct ResetReceipt {
    reset_stale: bool,
    #[serde(default)]
    latest: i64,
    reset_id: Option<String>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    outcomes_deleted: i64,
    #[serde(default)]
    transitions_deleted: i64,
    #[serde(default)]
    rollups_deleted: i64,
    #[serde(default)]
    states_deleted: i64,
    #[serde(default)]
    leases_deleted: i64,
}

#[derive(Deserialize)]
struct ReplayRow {
    #[serde(default)]
    vv_id: String,
    after_mode: String,
    reason: String,
    evidence_snapshot_json: Option<String>,
    occurred_at_ms: i64,
}

#[derive(Deserialize)]
struct RepairCheckpoint {
    state: String,
    after_job_created_at_ms: Option<i64>,
    after_job_id: Option<String>,
    #[serde(default)]
    scanned_count: i64,
    #[serde(default)]
    repaired_count: i64,
    #[serde(default)]
    conflict_count: i64,
    #[serde(default)]
    unavailable_count: i64,
}

#[derive(Deserialize)]
struct RepairStatusRow {
    checkpoint: Option<RepairCheckpoint>,
    total_candidates: i64,
    remaining_candidates: i64,
    canonical_identities: i64,
    canonical_titles: i64,
    observation_receipts: i64,
    repair_change_receipts: i64,
}

#[derive(Deserialize)]
struct RepairJobRow {
    vv_id: String,
    created_at_ms: i64,
    target_title: Option<String>,
    #[serde(default)]
    params_json: String,
}

#[derive(Deserialize)]
struct RepairPageRead {
    repair_checkpoint: Option<RepairCheckpoint>,
    jobs: Vec<RepairJobRow>,
}

#[derive(Deserialize)]
struct RepairTitleRow {
    override_title: Option<String>,
    remote_title: Option<String>,
    library_title: Option<String>,
}

#[derive(Deserialize)]
struct RepairWriteReceipt {
    repair_applied: bool,
    #[serde(default)]
    page_repaired: usize,
}

/// One download job of a repair page whose URL resolves to a canonical media identity.
struct RepairRequest<'a> {
    job: &'a RepairJobRow,
    service: String,
    media_id: String,
    source_url: String,
}

/// The protection scope the Options and Diagnostics pages describe.
struct ProtectionScope {
    fingerprint: String,
    epoch: String,
}

impl ProtectionScope {
    fn params(&self) -> serde_json::Map<String, Value> {
        let mut params = serde_json::Map::new();
        params.insert("operation".into(), json!(POLICY_STATE_OPERATION));
        params.insert("fingerprint".into(), json!(format!("~{}", self.fingerprint)));
        params.insert("epoch".into(), json!(format!("~{}", self.epoch)));
        params
    }

    fn default_snapshot(&self) -> DownloaderPolicySnapshot {
        DownloaderPolicySnapshot {
            provider: youtube_protection::PROVIDER_YOUTUBE.to_string(),
            operation: POLICY_STATE_OPERATION.to_string(),
            auth_fingerprint: self.fingerprint.clone(),
            runtime_epoch: self.epoch.clone(),
            mode: DownloaderPolicyMode::Normal,
            corroboration_count: 0,
            success_streak: 0,
            entered_at_ms: now_ms(),
            last_evidence_at_ms: None,
            next_eligible_probe_at_ms: None,
            cooldown_failed_probe_count: 0,
            version: 1,
        }
    }

    fn snapshot(&self, row: PolicyRow) -> DownloaderPolicySnapshot {
        DownloaderPolicySnapshot {
            mode: if row.mode.as_deref() == Some("cooldown") {
                DownloaderPolicyMode::Cooldown
            } else {
                DownloaderPolicyMode::Normal
            },
            corroboration_count: clamp_u32(row.corroboration_count),
            success_streak: clamp_u32(row.success_streak),
            entered_at_ms: row.entered_at_ms.unwrap_or_else(now_ms),
            last_evidence_at_ms: row.last_evidence_at_ms,
            next_eligible_probe_at_ms: row.next_eligible_probe_at_ms,
            cooldown_failed_probe_count: clamp_u32(row.cooldown_failed_probe_count),
            version: row.version.unwrap_or(1).max(1) as u64,
            ..self.default_snapshot()
        }
    }

    fn policy(&self, mut rows: Vec<PolicyRow>) -> Result<DownloaderPolicySnapshot, String> {
        if rows.len() > 1 {
            return Err(POLICY_CONFLICT.into());
        }
        Ok(rows.pop().map_or_else(|| self.default_snapshot(), |row| self.snapshot(row)))
    }
}

fn clamp_u32(value: Option<i64>) -> u32 {
    value.unwrap_or(0).clamp(0, i64::from(u32::MAX)) as u32
}

fn settings_keys(params: &mut serde_json::Map<String, Value>) {
    params.insert("interval_key".into(), json!(META_KEY_RECURRING_MIN_INTERVAL_SECS));
    params.insert("jitter_key".into(), json!(META_KEY_RECURRING_JITTER_SECS));
    params.insert("batch_key".into(), json!(META_KEY_UPDATE_ALL_BATCH));
    params.insert("cooldown_key".into(), json!(COOLDOWN_META_KEY));
}

fn saved_u64(value: Option<&Value>, default: u64) -> u64 {
    match value {
        Some(Value::String(text)) => text.trim().parse().unwrap_or(default),
        Some(Value::Number(number)) => number.as_u64().unwrap_or(default),
        _ => default,
    }
}

impl SavedSettings {
    /// Same defaults and clamps as `jobs::antibot_pacing_from_conn`.
    fn pacing(&self) -> AntiBotPacingSettings {
        AntiBotPacingSettings {
            recurring_min_interval_secs: saved_u64(
                self.settings_interval.as_ref(),
                DEFAULT_RECURRING_MIN_INTERVAL_SECS,
            )
            .min(MAX_RECURRING_MIN_INTERVAL_SECS),
            recurring_jitter_secs: saved_u64(self.settings_jitter.as_ref(), DEFAULT_RECURRING_JITTER_SECS)
                .min(MAX_RECURRING_JITTER_SECS),
            update_all_batch_size: (saved_u64(self.settings_batch.as_ref(), DEFAULT_UPDATE_ALL_BATCH as u64)
                as usize)
                .clamp(1, MAX_UPDATE_ALL_BATCH),
        }
    }

    /// Same parse the SurrealDB worker applies before it enters or escalates a cooldown
    /// (`surreal_trial_work_store.rs`, `provider_policy_outcome`).
    fn cooldown(&self) -> YoutubeCooldownSettings {
        self.settings_cooldown
            .as_ref()
            .and_then(Value::as_str)
            .and_then(|raw| serde_json::from_str::<YoutubeCooldownSettings>(raw).ok())
            .unwrap_or_default()
            .normalized()
    }
}

/// Mirrors `jobs::youtube_protection_baseline`, with the pacing read from SurrealDB.
pub(crate) fn protection_baseline(
    paths: &AppPaths,
    track: &str,
    pacing: &AntiBotPacingSettings,
) -> Result<DownloaderBaselinePolicy, String> {
    let presets = config::load_download_presets_config(paths).map_err(|error| error.to_string())?;
    let preset = presets
        .default_preset_id
        .as_deref()
        .and_then(|id| presets.presets.iter().find(|preset| preset.id == id))
        .or_else(|| presets.presets.first())
        .cloned()
        .or_else(|| config::DownloadPresetsConfig::default().presets.into_iter().next())
        .ok_or("No download preset is available")?;
    let lane = config::load_provider_transfer_settings(paths)
        .ok()
        .and_then(|settings| settings.policy_for_track(track).cloned());
    let update_tranche_size = pacing.update_all_batch_size.clamp(1, u32::MAX as usize) as u32;
    Ok(match lane {
        Some(lane) => DownloaderBaselinePolicy {
            concurrent_fragments: lane.concurrent_fragments.max(1),
            sleep_interval_secs: lane.sleep_interval_secs,
            sleep_jitter_secs: lane.sleep_jitter_secs,
            sleep_requests_secs: lane.sleep_requests_secs,
            update_tranche_size,
            limit_rate: lane.limit_rate,
            throttled_rate: preset.yt_dlp_throttled_rate,
        },
        None => DownloaderBaselinePolicy {
            concurrent_fragments: preset.yt_dlp_concurrent_fragments.max(1),
            sleep_interval_secs: preset.yt_dlp_sleep_interval,
            sleep_jitter_secs: 0,
            sleep_requests_secs: preset.yt_dlp_sleep_requests,
            update_tranche_size,
            limit_rate: preset.yt_dlp_limit_rate,
            throttled_rate: preset.yt_dlp_throttled_rate,
        },
    })
}

fn protection_status(
    runtime_capabilities: DownloaderRuntimeCapabilities,
    state: DownloaderPolicySnapshot,
    baseline: DownloaderBaselinePolicy,
) -> YoutubeProtectionStatus {
    let effective = youtube_protection::effective_policy(&baseline, &state, now_ms());
    YoutubeProtectionStatus {
        // The SurrealDB workers always consult the cooldown row when they claim YouTube work.
        automatic_protection_enabled: true,
        runtime_capabilities,
        state,
        baseline,
        effective,
    }
}

fn display_operation(operation: Option<&str>) -> &'static str {
    match operation.map(str::trim) {
        Some(OPERATION_ENUMERATION) => OPERATION_ENUMERATION,
        _ => OPERATION_DOWNLOAD,
    }
}

fn track_for(operation: &str) -> &'static str {
    if operation == OPERATION_ENUMERATION {
        "youtube_recurring"
    } else {
        "youtube_single"
    }
}

fn outcome_summary(row: OutcomeRow) -> Result<DownloaderOutcomeSummary, String> {
    let invalid = |error: serde_json::Error| format!("Invalid stored YouTube protection outcome: {error}");
    Ok(DownloaderOutcomeSummary {
        baseline_policy: serde_json::from_str(&row.baseline_policy_json).map_err(invalid)?,
        effective_policy: serde_json::from_str(&row.effective_policy_json).map_err(invalid)?,
        id: row.vv_id,
        target_fingerprint: row.target_fingerprint,
        occurred_at_ms: row.occurred_at_ms,
        outcome_class: row.outcome_class,
        error_signature: row.error_signature,
        incident_id: row.incident_id,
        duration_ms: row.duration_ms,
    })
}

fn transition_summary(row: TransitionRow) -> DownloaderTransitionSummary {
    DownloaderTransitionSummary {
        id: row.vv_id,
        before_mode: row.before_mode,
        after_mode: row.after_mode,
        reason: row.reason,
        evidence_ids: row
            .evidence_ids_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default(),
        // The SurrealDB workers do not record outcome evidence, so their transitions carry none.
        evidence_snapshot: row
            .evidence_snapshot_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default(),
        occurred_at_ms: row.occurred_at_ms,
    }
}

fn history_from(state: ScopeState) -> Result<DownloaderPolicyHistory, String> {
    let mut class_totals = state
        .rollups
        .into_iter()
        .map(|row| DownloaderOutcomeClassTotal {
            outcome_class: row.outcome_class,
            event_count: row
                .event_count
                .as_u64()
                .or_else(|| row.event_count.as_f64().map(|count| count.max(0.0) as u64))
                .unwrap_or(0),
        })
        .collect::<Vec<_>>();
    class_totals.sort_by(|left, right| left.outcome_class.cmp(&right.outcome_class));
    let rollup_event_total = class_totals.iter().map(|total| total.event_count).sum();
    let unknown_total = class_totals
        .iter()
        .filter(|total| total.outcome_class == "unknown")
        .map(|total| total.event_count)
        .sum();
    Ok(DownloaderPolicyHistory {
        outcomes: state.outcomes.into_iter().map(outcome_summary).collect::<Result<_, _>>()?,
        transitions: state.transitions.into_iter().map(transition_summary).collect(),
        raw_total: state.raw_total,
        transition_total: state.transition_total,
        rollup_event_total,
        unknown_total,
        class_totals,
    })
}

/// Stored ids are `uuid` values when canonical and strings otherwise; an id parameter has to be
/// bound with the matching type.
fn id_binding(id: &str) -> (String, bool) {
    if Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id) {
        (id.to_owned(), true)
    } else {
        (format!("~{id}"), false)
    }
}

fn cursor_params(params: &mut serde_json::Map<String, Value>, cursor: Option<&DownloaderHistoryCursor>, limit: usize) {
    let (bound, uuid_reference) = cursor.map_or(("~".to_string(), false), |cursor| id_binding(&cursor.id));
    params.insert("has_cursor".into(), json!(cursor.is_some()));
    params.insert("cursor_ms".into(), json!(cursor.map_or(0, |cursor| cursor.occurred_at_ms)));
    params.insert("cursor_bound".into(), json!(bound));
    params.insert("cursor_uuid".into(), json!(uuid_reference));
    params.insert("limit".into(), json!(limit));
}

fn count_repair_class(classifications: &mut BTreeMap<String, usize>, class: ProviderTitleRepairClass) {
    *classifications.entry(class.as_str().to_string()).or_insert(0) += 1;
}

fn last_rows<T: serde::de::DeserializeOwned>(result: Vec<Value>, name: &str) -> Result<Vec<T>, String> {
    let rows = result.into_iter().last().ok_or_else(|| format!("SurrealDB did not return {name}"))?;
    serde_json::from_value(rows).map_err(|error| format!("Invalid SurrealDB {name}: {error}"))
}

fn receipt<T: serde::de::DeserializeOwned>(result: Vec<Value>, marker: &str, name: &str) -> Result<T, String> {
    let row = result
        .into_iter()
        .find(|value| value.get(marker).is_some())
        .ok_or_else(|| format!("SurrealDB did not return {name}"))?;
    serde_json::from_value(row).map_err(|error| format!("Invalid SurrealDB {name}: {error}"))
}

/// Record key the migration gives a `youtube_protection_mutation_generation` row (its SQLite
/// primary key is the `operation` text), so a migrated claim and a new one are the same record.
fn claim_key(operation: &str) -> String {
    let key = format!("[[\"str\",{}]]", Value::String(operation.to_string()));
    hex::encode(Sha256::digest(key.as_bytes()))
}

fn durable_generation(generation: u64) -> Result<i64, String> {
    if generation == 0 || generation > i64::MAX as u64 {
        return Err("YouTube protection mutation generation is outside the durable range".into());
    }
    Ok(generation as i64)
}

fn stale_generation(generation: i64, latest: i64) -> String {
    format!("stale YouTube protection mutation generation {generation}; durable latest is {latest}")
}

/// Same global scope as `desktop_youtube_gate`: the saved-session fingerprint (or `anonymous`).
fn protection_scope(paths: &AppPaths, epoch: String) -> Result<ProtectionScope, String> {
    Ok(ProtectionScope {
        fingerprint: surreal_youtube_auth_fingerprint(paths).map_err(|error| error.to_string())?,
        epoch,
    })
}

impl SurrealTrial {
    fn protection_saved_settings(&self) -> Result<SavedSettings, String> {
        let mut params = serde_json::Map::new();
        settings_keys(&mut params);
        let row = self
            .query(SETTINGS, Value::Object(params))?
            .into_iter()
            .next()
            .ok_or("SurrealDB did not return protection settings")?;
        serde_json::from_value(row).map_err(|error| format!("Invalid SurrealDB protection settings: {error}"))
    }

    fn protection_scope_state(
        &self,
        scope: &ProtectionScope,
        history_limit: Option<usize>,
    ) -> Result<ScopeState, String> {
        let mut params = scope.params();
        settings_keys(&mut params);
        params.insert("history".into(), json!(history_limit.is_some()));
        params.insert("limit".into(), json!(history_limit.unwrap_or(1).clamp(1, 500)));
        receipt(self.query(SCOPE_STATE, Value::Object(params))?, "policies", "YouTube protection state")
    }

    fn protection_write_settings(
        &self,
        claim_operation: &str,
        generation: u64,
        entries: Vec<(&str, String)>,
    ) -> Result<(), String> {
        let generation = durable_generation(generation)?;
        let entries = entries
            .into_iter()
            .map(|(key, value)| json!({"key": key, "value": format!("~{value}")}))
            .collect::<Vec<_>>();
        let _guard = self.lock_trial_work()?;
        let result = self.query(
            SETTINGS_WRITE,
            json!({
                "claim": format!("~{claim_operation}"), "claim_key": claim_key(claim_operation),
                "generation": generation, "allow_equal": false, "now": now_ms(), "entries": entries,
            }),
        )?;
        let claim: ClaimReceipt = receipt(result, "stale", "protection settings receipt")?;
        if claim.stale {
            return Err(stale_generation(generation, claim.latest));
        }
        Ok(())
    }

    /// Options -> Anti-bot pacing. Only `update_all_batch_size` is consumed by the SurrealDB
    /// subscription scheduler; the recurring interval and jitter are stored for parity.
    pub fn desktop_antibot_pacing(&self) -> Result<AntiBotPacingSettings, String> {
        Ok(self.protection_saved_settings()?.pacing())
    }

    pub fn desktop_set_antibot_pacing(
        &self,
        settings: AntiBotPacingSettings,
        mutation_generation: u64,
    ) -> Result<AntiBotPacingSettings, String> {
        let clamped = AntiBotPacingSettings {
            recurring_min_interval_secs: settings.recurring_min_interval_secs.min(MAX_RECURRING_MIN_INTERVAL_SECS),
            recurring_jitter_secs: settings.recurring_jitter_secs.min(MAX_RECURRING_JITTER_SECS),
            update_all_batch_size: settings.update_all_batch_size.clamp(1, MAX_UPDATE_ALL_BATCH),
        };
        self.protection_write_settings(
            "pacing",
            mutation_generation,
            vec![
                (META_KEY_RECURRING_MIN_INTERVAL_SECS, clamped.recurring_min_interval_secs.to_string()),
                (META_KEY_RECURRING_JITTER_SECS, clamped.recurring_jitter_secs.to_string()),
                (META_KEY_UPDATE_ALL_BATCH, clamped.update_all_batch_size.to_string()),
            ],
        )?;
        Ok(clamped)
    }

    /// The cooldown base/cap pair the SurrealDB workers read from `meta:youtube_cooldown_v1`.
    pub fn desktop_youtube_cooldown_settings(&self) -> Result<YoutubeCooldownSettings, String> {
        Ok(self.protection_saved_settings()?.cooldown())
    }

    pub fn desktop_set_youtube_cooldown_settings(
        &self,
        settings: YoutubeCooldownSettings,
        mutation_generation: u64,
    ) -> Result<YoutubeCooldownSettings, String> {
        let settings = settings.normalized();
        let value = serde_json::to_string(&settings).map_err(|error| error.to_string())?;
        self.protection_write_settings("cooldown_settings", mutation_generation, vec![(COOLDOWN_META_KEY, value)])?;
        Ok(settings)
    }

    pub fn desktop_youtube_protection_status(
        &self,
        paths: &AppPaths,
        operation: Option<&str>,
    ) -> Result<YoutubeProtectionStatus, String> {
        let runtime_capabilities = youtube_protection::runtime_capabilities(paths);
        let scope = protection_scope(paths, runtime_capabilities.epoch.clone())?;
        let state = self.protection_scope_state(&scope, None)?;
        let baseline = protection_baseline(paths, track_for(display_operation(operation)), &state.settings.pacing())?;
        Ok(protection_status(runtime_capabilities, scope.policy(state.policies)?, baseline))
    }

    /// Both lanes and the shared bounded history page from one read transaction.
    pub fn desktop_youtube_protection_snapshot(
        &self,
        paths: &AppPaths,
        history_limit: usize,
    ) -> Result<YoutubeProtectionSnapshotProjection, String> {
        let runtime_capabilities = youtube_protection::runtime_capabilities(paths);
        let scope = protection_scope(paths, runtime_capabilities.epoch.clone())?;
        let mut state = self.protection_scope_state(&scope, Some(history_limit))?;
        let pacing = state.settings.pacing();
        let policy = scope.policy(std::mem::take(&mut state.policies))?;
        let download = protection_status(
            runtime_capabilities.clone(),
            policy.clone(),
            protection_baseline(paths, "youtube_single", &pacing)?,
        );
        let enumeration = protection_status(
            runtime_capabilities,
            policy,
            protection_baseline(paths, "youtube_recurring", &pacing)?,
        );
        let download_history = history_from(state)?;
        Ok(YoutubeProtectionSnapshotProjection {
            download,
            enumeration,
            enumeration_history: download_history.clone(),
            download_history,
            verified_at_ms: now_ms(),
        })
    }

    pub fn desktop_youtube_protection_history(
        &self,
        paths: &AppPaths,
        limit: usize,
    ) -> Result<DownloaderPolicyHistory, String> {
        let scope = protection_scope(paths, youtube_protection::runtime_epoch_for_paths(paths))?;
        history_from(self.protection_scope_state(&scope, Some(limit))?)
    }

    /// Mirrors `youtube_protection::replay_policy_history_from_store`: walks every stored transition
    /// oldest first and compares the retained evidence with the durable rollups.
    pub fn desktop_youtube_protection_history_replay(
        &self,
        paths: &AppPaths,
    ) -> Result<DownloaderPolicyReplayReceipt, String> {
        let scope = protection_scope(paths, youtube_protection::runtime_epoch_for_paths(paths))?;
        let history = history_from(self.protection_scope_state(&scope, Some(1))?)?;
        let mut mode = DownloaderPolicyMode::Normal;
        let mut mode_path = vec![mode];
        let mut mode_path_truncated = false;
        let mut transitions_replayed = 0_u64;
        let mut evidence_complete = true;
        let mut cursor: Option<DownloaderHistoryCursor> = None;
        loop {
            let mut params = scope.params();
            cursor_params(&mut params, cursor.as_ref(), HISTORY_PAGE);
            let rows: Vec<ReplayRow> =
                last_rows(self.query(REPLAY_PAGE, Value::Object(params))?, "YouTube protection transitions")?;
            let page_len = rows.len();
            for row in rows {
                let snapshots: Vec<DownloaderTransitionEvidenceSnapshot> = row
                    .evidence_snapshot_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default();
                let evidence_optional =
                    matches!(row.reason.as_str(), "operator_return_to_baseline" | "wp0321_simplified_modes");
                if !evidence_optional
                    && (snapshots.is_empty()
                        || snapshots.iter().any(|snapshot| {
                            snapshot.auth_fingerprint != scope.fingerprint || snapshot.runtime_epoch != scope.epoch
                        }))
                {
                    evidence_complete = false;
                }
                mode = if row.after_mode == "cooldown" {
                    DownloaderPolicyMode::Cooldown
                } else {
                    DownloaderPolicyMode::Normal
                };
                transitions_replayed = transitions_replayed.saturating_add(1);
                if mode_path.len() == 256 {
                    mode_path.remove(0);
                    mode_path_truncated = true;
                }
                mode_path.push(mode);
                cursor = Some(DownloaderHistoryCursor { occurred_at_ms: row.occurred_at_ms, id: row.vv_id });
            }
            if page_len < HISTORY_PAGE {
                break;
            }
        }
        Ok(DownloaderPolicyReplayReceipt {
            events_replayed: history.rollup_event_total.min(usize::MAX as u64) as usize,
            unknown_events: history.unknown_total.min(usize::MAX as u64) as usize,
            final_mode: mode,
            mode_path,
            mode_path_truncated,
            transitions_replayed,
            complete: evidence_complete && history.rollup_event_total >= history.raw_total,
            truncated: !evidence_complete,
            retained_raw_total: history.raw_total,
            durable_rollup_total: history.rollup_event_total,
        })
    }

    fn protection_outcomes_page(
        &self,
        scope: &ProtectionScope,
        cursor: Option<&DownloaderHistoryCursor>,
    ) -> Result<(Vec<DownloaderOutcomeSummary>, Option<DownloaderHistoryCursor>), String> {
        let mut params = scope.params();
        cursor_params(&mut params, cursor, HISTORY_PAGE + 1);
        let mut rows: Vec<OutcomeRow> =
            last_rows(self.query(OUTCOMES_PAGE, Value::Object(params))?, "YouTube protection outcomes")?;
        let has_more = rows.len() > HISTORY_PAGE;
        rows.truncate(HISTORY_PAGE);
        let next = has_more
            .then(|| rows.last())
            .flatten()
            .map(|row| DownloaderHistoryCursor { occurred_at_ms: row.occurred_at_ms, id: row.vv_id.clone() });
        Ok((rows.into_iter().map(outcome_summary).collect::<Result<_, _>>()?, next))
    }

    fn protection_transitions_page(
        &self,
        scope: &ProtectionScope,
        cursor: Option<&DownloaderHistoryCursor>,
    ) -> Result<(Vec<DownloaderTransitionSummary>, Option<DownloaderHistoryCursor>), String> {
        let mut params = scope.params();
        cursor_params(&mut params, cursor, HISTORY_PAGE + 1);
        let mut rows: Vec<TransitionRow> =
            last_rows(self.query(TRANSITIONS_PAGE, Value::Object(params))?, "YouTube protection transitions")?;
        let has_more = rows.len() > HISTORY_PAGE;
        rows.truncate(HISTORY_PAGE);
        let next = has_more
            .then(|| rows.last())
            .flatten()
            .map(|row| DownloaderHistoryCursor { occurred_at_ms: row.occurred_at_ms, id: row.vv_id.clone() });
        Ok((rows.into_iter().map(transition_summary).collect(), next))
    }

    /// Streams the same JSON document as `jobs::export_youtube_protection_history` into
    /// `logs/youtube_protection_exports`, staged and renamed so a failed export leaves no file.
    pub fn desktop_youtube_protection_history_export(
        &self,
        paths: &AppPaths,
        operation: Option<&str>,
    ) -> Result<YoutubeProtectionHistoryExportReceipt, String> {
        let operation = match operation {
            Some(OPERATION_ENUMERATION) => OPERATION_ENUMERATION,
            _ => OPERATION_DOWNLOAD,
        };
        let io = |error: std::io::Error| error.to_string();
        let encode = |error: serde_json::Error| error.to_string();
        let status = self.desktop_youtube_protection_status(paths, Some(operation))?;
        let scope = protection_scope(paths, status.state.runtime_epoch.clone())?;
        let state = self.protection_scope_state(&scope, Some(1))?;
        let tuning = state.settings.cooldown();
        let summary = history_from(state)?;
        let export_dir = paths.logs_dir().join("youtube_protection_exports");
        std::fs::create_dir_all(&export_dir).map_err(io)?;
        let export_path = export_dir.join(format!(
            "youtube_protection_{}_{}_{}.json",
            operation,
            now_ms(),
            Uuid::new_v4().simple()
        ));
        let staged_path = export_path.with_extension("json.staged");
        let file = std::fs::OpenOptions::new().create_new(true).write(true).open(&staged_path).map_err(io)?;
        let mut file = std::io::BufWriter::new(file);
        let streamed: Result<(usize, usize), String> = (|| {
            file.write_all(b"{\"schema_version\":1,\"generated_at_ms\":").map_err(io)?;
            serde_json::to_writer(&mut file, &now_ms()).map_err(encode)?;
            file.write_all(b",\"status\":").map_err(io)?;
            serde_json::to_writer(&mut file, &status).map_err(encode)?;
            file.write_all(b",\"tuning\":").map_err(io)?;
            serde_json::to_writer(&mut file, &tuning).map_err(encode)?;
            file.write_all(b",\"history\":{\"outcomes\":[").map_err(io)?;
            let mut outcomes_exported = 0_usize;
            let mut cursor = None;
            loop {
                let (page, next) = self.protection_outcomes_page(&scope, cursor.as_ref())?;
                for outcome in &page {
                    if outcomes_exported > 0 {
                        file.write_all(b",").map_err(io)?;
                    }
                    serde_json::to_writer(&mut file, outcome).map_err(encode)?;
                    outcomes_exported += 1;
                }
                if next.is_none() {
                    break;
                }
                cursor = next;
            }
            file.write_all(b"],\"transitions\":[").map_err(io)?;
            let mut transitions_exported = 0_usize;
            let mut cursor = None;
            loop {
                let (page, next) = self.protection_transitions_page(&scope, cursor.as_ref())?;
                for transition in &page {
                    if transitions_exported > 0 {
                        file.write_all(b",").map_err(io)?;
                    }
                    serde_json::to_writer(&mut file, transition).map_err(encode)?;
                    transitions_exported += 1;
                }
                if next.is_none() {
                    break;
                }
                cursor = next;
            }
            file.write_all(b"],\"raw_total\":").map_err(io)?;
            serde_json::to_writer(&mut file, &summary.raw_total).map_err(encode)?;
            file.write_all(b",\"transition_total\":").map_err(io)?;
            serde_json::to_writer(&mut file, &summary.transition_total).map_err(encode)?;
            file.write_all(b",\"rollup_event_total\":").map_err(io)?;
            serde_json::to_writer(&mut file, &summary.rollup_event_total).map_err(encode)?;
            file.write_all(b",\"unknown_total\":").map_err(io)?;
            serde_json::to_writer(&mut file, &summary.unknown_total).map_err(encode)?;
            file.write_all(b",\"class_totals\":").map_err(io)?;
            serde_json::to_writer(&mut file, &summary.class_totals).map_err(encode)?;
            file.write_all(b"}}\n").map_err(io)?;
            file.flush().map_err(io)?;
            file.get_ref().sync_all().map_err(io)?;
            Ok((outcomes_exported, transitions_exported))
        })();
        drop(file);
        let (outcomes_exported, transitions_exported) = match streamed {
            Ok(counts) => counts,
            Err(error) => {
                let _ = std::fs::remove_file(&staged_path);
                return Err(error);
            }
        };
        if let Err(error) = std::fs::rename(&staged_path, &export_path) {
            let _ = std::fs::remove_file(&staged_path);
            return Err(error.to_string());
        }
        Ok(YoutubeProtectionHistoryExportReceipt {
            path: export_path.to_string_lossy().to_string(),
            operation: operation.to_string(),
            outcomes_exported,
            transitions_exported,
            raw_total: summary.raw_total,
            transition_total: summary.transition_total,
            full_export: outcomes_exported as u64 == summary.raw_total
                && transitions_exported as u64 == summary.transition_total,
        })
    }

    /// One bounded batch of the operator history reset for the current scope. Download and
    /// enumeration share one policy scope; each requested lane keeps its own generation claim so
    /// the Options page can finish both passes of one reset intent.
    pub fn desktop_youtube_protection_history_reset(
        &self,
        paths: &AppPaths,
        operation: Option<&str>,
        mutation_generation: u64,
    ) -> Result<DownloaderHistoryResetReceipt, String> {
        let generation = durable_generation(mutation_generation)?;
        let claim_operation = format!("history_reset:{}", display_operation(operation));
        let scope = protection_scope(paths, youtube_protection::runtime_epoch_for_paths(paths))?;
        let mut params = scope.params();
        params.insert("claim".into(), json!(format!("~{claim_operation}")));
        params.insert("claim_key".into(), json!(claim_key(&claim_operation)));
        params.insert("generation".into(), json!(generation));
        params.insert("now".into(), json!(now_ms()));
        params.insert("new_reset_id".into(), json!(Uuid::new_v4().to_string()));
        params.insert("batch".into(), json!(HISTORY_RESET_BATCH));
        let _guard = self.lock_trial_work()?;
        let reset: ResetReceipt =
            receipt(self.query(HISTORY_RESET, Value::Object(params))?, "reset_stale", "protection history reset")?;
        if reset.reset_stale {
            return Err(stale_generation(generation, reset.latest));
        }
        Ok(DownloaderHistoryResetReceipt {
            reset_id: reset.reset_id.ok_or("SurrealDB did not return the history reset id")?,
            complete: !reset.has_more,
            has_more: reset.has_more,
            outcomes_deleted: reset.outcomes_deleted.max(0) as u64,
            transitions_deleted: reset.transitions_deleted.max(0) as u64,
            rollups_deleted: reset.rollups_deleted.max(0) as u64,
            states_deleted: reset.states_deleted.max(0) as u64,
            leases_deleted: reset.leases_deleted.max(0) as u64,
        })
    }

    pub fn desktop_youtube_protection_return_to_baseline(
        &self,
        paths: &AppPaths,
        operation: Option<&str>,
    ) -> Result<YoutubeProtectionStatus, String> {
        let display = display_operation(operation);
        let scope = protection_scope(paths, youtube_protection::runtime_epoch_for_paths(paths))?;
        let mut params = scope.params();
        params.insert("transition".into(), json!(Uuid::new_v4().to_string()));
        params.insert("now".into(), json!(now_ms()));
        {
            let _guard = self.lock_trial_work()?;
            let baseline: BaselineReceipt = receipt(
                self.query(RETURN_TO_BASELINE, Value::Object(params))?,
                "baseline_conflict",
                "return-to-baseline receipt",
            )?;
            if baseline.baseline_conflict {
                return Err(POLICY_CONFLICT.into());
            }
        }
        self.desktop_youtube_protection_status(paths, Some(display))
    }

    pub fn desktop_youtube_controlled_probe(&self, paths: &AppPaths) -> Result<DownloaderPolicySnapshot, String> {
        let scope = protection_scope(paths, youtube_protection::runtime_epoch_for_paths(paths))?;
        let mut params = scope.params();
        params.insert("transition".into(), json!(Uuid::new_v4().to_string()));
        params.insert("now".into(), json!(now_ms()));
        let _guard = self.lock_trial_work()?;
        let probe: ProbeReceipt = receipt(
            self.query(CONTROLLED_PROBE, Value::Object(params))?,
            "probe_scope_rows",
            "controlled probe receipt",
        )?;
        if probe.probe_scope_rows > 1 {
            return Err(POLICY_CONFLICT.into());
        }
        let Some(policy) = probe.policy.filter(|_| probe.held) else {
            return Err(CONTROLLED_PROBE_REFUSED.into());
        };
        let mut state = scope.snapshot(policy);
        if probe.rescheduled {
            state.next_eligible_probe_at_ms = probe.earliest;
            state.version = probe.version.max(1) as u64;
        }
        Ok(state)
    }

    /// Diagnostics -> provider title repair status. Counts are read from the SurrealDB store; a
    /// store without a checkpoint row reports the SQLite schema's seeded `idle` checkpoint.
    pub fn desktop_provider_title_repair_status(&self) -> Result<ProviderTitleRepairStatus, String> {
        let row: RepairStatusRow = receipt(
            self.query(REPAIR_STATUS, json!({"singleton": REPAIR_CHECKPOINT_SINGLETON}))?,
            "total_candidates",
            "provider title repair status",
        )?;
        let checkpoint = row.checkpoint.unwrap_or(RepairCheckpoint {
            state: "idle".into(),
            after_job_created_at_ms: None,
            after_job_id: None,
            scanned_count: 0,
            repaired_count: 0,
            conflict_count: 0,
            unavailable_count: 0,
        });
        Ok(ProviderTitleRepairStatus {
            state: checkpoint.state,
            scanned: checkpoint.scanned_count,
            repaired: checkpoint.repaired_count,
            conflicts: checkpoint.conflict_count,
            unavailable: checkpoint.unavailable_count,
            total_candidates: row.total_candidates,
            remaining_candidates: row.remaining_candidates,
            canonical_identities: row.canonical_identities,
            canonical_titles: row.canonical_titles,
            observation_receipts: row.observation_receipts,
            repair_change_receipts: row.repair_change_receipts,
        })
    }

    /// Diagnostics -> provider title repair: one bounded page with the classification and title
    /// selection of `provider_metadata::repair_provider_titles_page`.
    pub fn desktop_provider_title_repair_page(
        &self,
        requested_limit: usize,
    ) -> Result<ProviderTitleRepairPageReceipt, String> {
        let limit = requested_limit.clamp(1, 500);
        let _page = REPAIR_PAGE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let read: RepairPageRead = receipt(
            self.query(
                REPAIR_PAGE_READ,
                json!({
                    "singleton": REPAIR_CHECKPOINT_SINGLETON, "job_type": REPAIR_JOB_TYPE, "limit": limit + 1,
                }),
            )?,
            "jobs",
            "provider title repair page",
        )?;
        let checkpoint = read
            .repair_checkpoint
            .ok_or("The provider title repair checkpoint is missing from this store")?;
        if checkpoint.state == "completed" {
            return Ok(ProviderTitleRepairPageReceipt {
                state: checkpoint.state,
                page_scanned: 0,
                page_repaired: 0,
                cumulative_scanned: checkpoint.scanned_count,
                cumulative_repaired: checkpoint.repaired_count,
                cumulative_conflicts: checkpoint.conflict_count,
                cumulative_unavailable: checkpoint.unavailable_count,
                classifications: BTreeMap::new(),
                after_job_created_at_ms: checkpoint.after_job_created_at_ms,
                after_job_id: checkpoint.after_job_id,
                completed: true,
            });
        }
        let has_more = read.jobs.len() > limit;
        let page = &read.jobs[..read.jobs.len().min(limit)];
        let mut classifications = BTreeMap::new();
        let mut page_conflicts = 0_i64;
        let mut page_unavailable = 0_i64;
        let mut requests = Vec::new();
        for job in page {
            let source = serde_json::from_str::<Value>(&job.params_json)
                .ok()
                .and_then(|params| params.get("url").and_then(Value::as_str).map(str::to_string))
                .and_then(|url| canonical_media_source(&url).map(|source| (url, source)));
            let Some((source_url, source)) = source else {
                count_repair_class(&mut classifications, ProviderTitleRepairClass::IdentityMissing);
                page_unavailable += 1;
                continue;
            };
            requests.push(RepairRequest { job, service: source.service, media_id: source.media_id, source_url });
        }

        let mut repairs = Vec::new();
        for chunk in requests.chunks(REPAIR_CANDIDATE_CHUNK) {
            let sources = chunk
                .iter()
                .map(|request| {
                    json!({
                        "service": request.service, "media_id": format!("~{}", request.media_id),
                        "url": format!("~{}", request.source_url),
                    })
                })
                .collect::<Vec<_>>();
            let titles: Vec<RepairTitleRow> = last_rows(
                self.query(REPAIR_TITLE_CANDIDATES, json!({"sources": sources}))?,
                "provider title candidates",
            )?;
            if titles.len() != chunk.len() {
                return Err("SurrealDB returned an incomplete provider title candidate page".into());
            }
            for (request, titles) in chunk.iter().zip(titles) {
                let valid = |title| valid_candidate_title(title, &request.service, &request.media_id);
                let candidate = RepairCandidate {
                    override_title: valid(titles.override_title),
                    remote_title: valid(titles.remote_title),
                    imported_title: valid(titles.library_title),
                };
                let class = classify_repair_title(
                    &request.service,
                    &request.media_id,
                    request.job.target_title.as_deref(),
                    &candidate,
                );
                count_repair_class(&mut classifications, class);
                if class == ProviderTitleRepairClass::Conflict {
                    page_conflicts += 1;
                }
                if !matches!(
                    class,
                    ProviderTitleRepairClass::Missing
                        | ProviderTitleRepairClass::Placeholder
                        | ProviderTitleRepairClass::Damaged
                ) {
                    continue;
                }
                let selected = candidate
                    .override_title
                    .map(|title| (title, "operator_override"))
                    .or_else(|| candidate.remote_title.map(|title| (title, "canonical_remote")))
                    .or_else(|| candidate.imported_title.map(|title| (title, "imported_file")));
                let Some((after_title, provenance)) = selected else {
                    page_unavailable += 1;
                    count_repair_class(&mut classifications, ProviderTitleRepairClass::Unavailable);
                    continue;
                };
                let (bound, uuid_reference) = id_binding(&request.job.vv_id);
                let receipt_key = format!("{}\n{after_title}", request.job.vv_id);
                repairs.push(json!({
                    "bound": bound, "uuid_reference": uuid_reference,
                    "before": request.job.target_title.as_ref().map(|title| format!("~{title}")),
                    "after": format!("~{after_title}"),
                    "receipt_key": hex::encode(Sha256::digest(receipt_key.as_bytes())),
                    "change_id": Uuid::new_v4().to_string(),
                    "service": request.service, "media_id": format!("~{}", request.media_id),
                    "classification": class.as_str(), "provenance": provenance,
                }));
            }
        }

        let after = page.last();
        let state = if has_more { "running" } else { "completed" };
        let cumulative_scanned = checkpoint.scanned_count + page.len() as i64;
        let cumulative_conflicts = checkpoint.conflict_count + page_conflicts;
        let cumulative_unavailable = checkpoint.unavailable_count + page_unavailable;
        let (after_bound, after_uuid) =
            after.map_or(("~".to_string(), false), |job| id_binding(&job.vv_id));
        let written: RepairWriteReceipt = {
            let _guard = self.lock_trial_work()?;
            receipt(
                self.query(
                    REPAIR_PAGE_WRITE,
                    json!({
                        "singleton": REPAIR_CHECKPOINT_SINGLETON, "job_type": REPAIR_JOB_TYPE,
                        "expected": {
                            "state": checkpoint.state, "scanned": checkpoint.scanned_count,
                            "after_ms": checkpoint.after_job_created_at_ms,
                        },
                        "repairs": repairs, "state": state, "scanned": cumulative_scanned,
                        "conflicts": cumulative_conflicts, "unavailable": cumulative_unavailable,
                        "now": now_ms(), "advance": after.is_some(),
                        "after_ms": after.map_or(0, |job| job.created_at_ms),
                        "after_bound": after_bound, "after_uuid": after_uuid,
                    }),
                )?,
                "repair_applied",
                "provider title repair receipt",
            )?
        };
        if !written.repair_applied {
            return Err(
                "The provider title repair checkpoint changed while this page was prepared; run the page again"
                    .into(),
            );
        }
        Ok(ProviderTitleRepairPageReceipt {
            state: state.to_string(),
            page_scanned: page.len(),
            page_repaired: written.page_repaired,
            cumulative_scanned,
            cumulative_repaired: checkpoint.repaired_count + written.page_repaired as i64,
            cumulative_conflicts,
            cumulative_unavailable,
            classifications,
            after_job_created_at_ms: after.map(|job| job.created_at_ms).or(checkpoint.after_job_created_at_ms),
            after_job_id: after.map(|job| job.vv_id.clone()).or(checkpoint.after_job_id),
            completed: !has_more,
        })
    }

    /// Returns the provider-title repair checkpoint to `idle` with zeroed counters; jobs, titles and
    /// change receipts are untouched.
    pub fn desktop_reset_provider_title_repair_checkpoint(&self) -> Result<(), String> {
        let _page = REPAIR_PAGE_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _guard = self.lock_trial_work()?;
        self.query(REPAIR_RESET, json!({"singleton": REPAIR_CHECKPOINT_SINGLETON, "now": now_ms()}))?;
        Ok(())
    }
}
