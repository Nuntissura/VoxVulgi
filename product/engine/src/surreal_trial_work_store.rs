use std::{
    path::Path,
    sync::MutexGuard,
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};
use uuid::Uuid;

use crate::{
    image_batch::ImageBatchRequest,
    jobs::{redact_auth_credential_locators, surreal_youtube_saved_auth, youtube_auth_material_key_from_cookie,
        CopiedRefreshCredential, SurrealYoutubeJobCookies, SurrealYoutubeSavedAuth},
    library::{canonical_media_source, classify_direct_download_execution, prepare_media_item, MediaPathObservation},
    paths::AppPaths,
    provider_retry_rules::{classify_failure, spread_ms, ProviderFailure, RetryKind},
    surreal_copy_destination::CopiedDestination,
    surreal_desktop_jobs::CopiedRecurring,
    surreal_desktop_legacy_refresh::LegacyYoutubeRefresh,
    surreal_trial::SurrealTrial,
    surreal_trial_providers::Provider,
};

const VIDEO: &str = "download_direct_url";
const IMAGES: &str = "download_image_batch";

pub(crate) struct TrialWork {
    pub id: String,
    pub attempt: i64,
    pub kind: String,
    pub track: String,
    pub params: Value,
    pub copied_destination: Option<CopiedDestination>,
    pub youtube_session: Option<String>,
    /// Installed profiles only: the browser a refresh without a saved session reads.
    pub youtube_browser: Option<String>,
    pub policy_scope: Option<ProviderPolicyScope>,
    pub legacy_youtube_refresh: Option<LegacyYoutubeRefresh>,
    pub(crate) claim_nonce: String,
    policy_canary: bool,
    policy_version: i64,
    batch_id: Value,
}

/// The scope a provider wait is keyed by. `epoch` is recorded with the wait as evidence; the wait
/// itself belongs to the provider, operation and credential.
#[derive(Clone, Debug)]
pub(crate) struct ProviderPolicyScope {
    pub provider: Provider,
    pub operation: &'static str,
    pub fingerprint: String,
    pub epoch: String,
}

/// Instagram and TikTok waits belong to the whole provider.
pub(crate) const PROVIDER_GATE_OPERATION: &str = "provider_gate";
pub(crate) const PROVIDER_GATE_SCOPE: &str = "provider";

impl ProviderPolicyScope {
    fn whole_provider(provider: Provider) -> Self {
        Self {
            provider, operation: PROVIDER_GATE_OPERATION,
            fingerprint: PROVIDER_GATE_SCOPE.into(), epoch: PROVIDER_GATE_SCOPE.into(),
        }
    }
}

/// What an attempt proved about its provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProviderOutcome {
    Success,
    Failure,
    Refused(RetryKind),
}

impl ProviderOutcome {
    pub(crate) fn of(failure: &ProviderFailure) -> Self {
        if failure.refused { Self::Refused(failure.kind) } else { Self::Failure }
    }
}

/// Instagram and TikTok requests start at least this far apart, plus up to the spread.
const PROVIDER_START_INTERVAL_MS: i64 = 30_000;
const PROVIDER_START_SPREAD_MS: i64 = 30_001;
/// After a provider wait a queued refresh has this long to become the canary before a download may.
const CANARY_REFRESH_GRACE_MS: i64 = 120_000;

/// When the next Instagram or TikTok request may start after the recorded one.
fn next_provider_start_ms(last: &str, now: i64) -> i64 {
    match last.parse::<i64>() {
        Ok(started) if started <= now => started
            .saturating_add(PROVIDER_START_INTERVAL_MS)
            .saturating_add(spread_ms(last, PROVIDER_START_SPREAD_MS)),
        _ => 0,
    }
}

const CANDIDATE: &str = r#"
SELECT job_id, attempt_no, enrolled_at_ms, target.type AS kind, target.track AS track, target.params_json AS params_json,
    target.batch_id AS batch_id, copied_destination_sha256, target.created_at_ms AS created_at_ms,
    IF priority.attempt_no = attempt_no { priority.ordinal ?? 2147483647 } ELSE { 2147483647 } AS priority_order,
    target.trial_source_ordinal ?? 0 AS source_order, target.missing_repair_item_id AS missing_repair_item_id,
    IF $canary_kind != NULL AND target.type = $canary_kind { 0 } ELSE { 1 } AS canary_order
FROM (
    SELECT job_id, attempt_no, enrolled_at_ms, copied_destination_sha256, type::record('job', job_id).* AS target,
        type::record('job_selected_download', job_id).* AS priority
    FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue WHERE dispatch_queue = 'standard'
)
WHERE target.type IN $kinds AND target.track IN $tracks AND target.status = 'queued' AND target.attempt_no = attempt_no
    AND (target.type != 'download_direct_url' OR target.lane != 'recurring'
        OR target.batch_id = NONE OR target.batch_id = NULL
        OR type::record('job', target.batch_id).type NOT IN ['youtube_subscription_refresh_v1', 'instagram_subscription_refresh_v1', 'tiktok_subscription_refresh_v1']
        OR type::record('job', target.batch_id).status = 'succeeded'
        -- An installed profile runs a download whatever became of the check that queued it, once
        -- that has ended, and migrated downloads in any case.
        OR ($installed AND (target.vv_sqlite_rowid != NONE
            OR type::record('job', target.batch_id).status NOT IN ['queued', 'running'])))
    AND (target.media_retry_not_before_ms ?? 0) <= $now
    AND (target.trial_wait_until_ms ?? 0) <= $now
    AND ($desktop = false OR (
        meta:surreal_desktop_dispatch_allowed.value = '1'
        AND (meta:jobs_queue_paused.value != '1'
            OR (target.lane = 'single' AND priority.attempt_no = attempt_no
                AND target.track IN ['youtube_single', 'other_video']))
        AND (target.lane != 'recurring' OR meta:jobs_recurring_paused.value != '1')
    ))
ORDER BY canary_order, priority_order, enrolled_at_ms, source_order, job_id LIMIT 1;
"#;

const COPIED_RECURRING_CANDIDATE: &str = r#"
SELECT job_id, attempt_no, enrolled_at_ms, target.type AS kind, target.track AS track,
    target.params_json AS params_json, target.batch_id AS batch_id, copied_destination_sha256,
    copied_recurring, 2147483647 AS priority_order, copied_recurring.cohort_ms AS cohort_ms,
    copied_recurring.ordinal AS source_order, copied_recurring.created_at_ms AS created_at_ms
FROM (
    SELECT job_id, attempt_no, enrolled_at_ms, copied_destination_sha256, copied_recurring,
        dispatch_queue, type::record('job',job_id).* AS target
    FROM trial_worker_ticket WITH INDEX idx_vv_worker_recurring_order
    WHERE dispatch_queue=($dispatch_queue ?? 'copied_recurring') AND copied_recurring.requires_session=$session_required AND {
        LET $target = type::record('job',$this.job_id).*;
        LET $refresh = type::record('job',$this.copied_recurring.parent_id);
        RETURN $target.type='download_direct_url' AND $target.track='youtube_recurring' AND $target.lane='recurring'
            AND $target.status='queued' AND $target.attempt_no=$this.attempt_no
            AND $target.batch_id=$this.copied_recurring.parent_id
            AND ($refresh.status='succeeded' OR (($installed ?? false) AND ($target.vv_sqlite_rowid != NONE
                OR ($refresh.status ?? '') NOT IN ['queued', 'running'])))
            AND (($this.copied_recurring.inherited_refresh_credential ?? NULL) = NULL
                OR $refresh.attempt_no=$this.copied_recurring.inherited_refresh_credential.parent_attempt)
            AND ($target.media_retry_not_before_ms ?? 0) <= $now AND ($target.trial_wait_until_ms ?? 0) <= $now;
    }
    ORDER BY dispatch_queue,copied_recurring.requires_session,copied_recurring.cohort_ms,
        copied_recurring.ordinal,copied_recurring.created_at_ms,job_id LIMIT 1
);
"#;

const COPIED_INHERITED_CHILD_CANDIDATES: &str = r#"
LET $eligible = $credentials.map(|$scope| {
    LET $refresh_record = type::record('job', $scope.parent_id);
    IF $refresh_record.status != 'succeeded'
        OR $refresh_record.attempt_no != $scope.credential.parent_attempt { RETURN NONE; };
    LET $children = SELECT vv_id, attempt_no, type, track, params_json, batch_id, trial_source_ordinal, created_at_ms,
        type::record('trial_worker_ticket',vv_id).* AS ticket
        FROM job WITH INDEX idx_vv_job_batch_created
        WHERE batch_id=$scope.parent_id AND type='download_direct_url' AND track='youtube_recurring'
            AND lane='recurring' AND status='queued'
            AND (media_retry_not_before_ms ?? 0) <= $now AND (trial_wait_until_ms ?? 0) <= $now AND {
                LET $ticket = type::record('trial_worker_ticket',$this.vv_id);
                RETURN $ticket.dispatch_queue='copied_recurring_inherited' AND $ticket.attempt_no=$this.attempt_no
                    AND $ticket.copied_recurring.inherited_refresh_credential=$scope.credential;
            }
        ORDER BY trial_source_ordinal, created_at_ms, vv_id LIMIT 1;
    RETURN $children[0];
});
SELECT vv_id AS job_id, attempt_no, ticket.enrolled_at_ms AS enrolled_at_ms, type AS kind, track,
    params_json, batch_id, ticket.copied_destination_sha256 AS copied_destination_sha256,
    ticket.copied_recurring AS copied_recurring, 2147483647 AS priority_order,
    ticket.copied_recurring.cohort_ms AS cohort_ms, ticket.copied_recurring.ordinal AS source_order,
    ticket.copied_recurring.created_at_ms AS created_at_ms
FROM $eligible WHERE vv_id != NONE ORDER BY cohort_ms, source_order, created_at_ms, job_id;
"#;

pub(crate) const COPIED_REFRESH_CANDIDATE: &str = r#"
LET $streak = <int>(meta:surreal_legacy_youtube_manual_streak.value ?? '0');
SELECT job_id, attempt_no, enrolled_at_ms, target.type AS kind, target.track AS track,
    target.params_json AS params_json, target.batch_id AS batch_id, legacy_youtube_refresh,
    IF legacy_youtube_refresh.manual_order = NULL OR legacy_youtube_refresh.manual_order = NONE { 1 }
    ELSE IF $streak < 3 { 0 } ELSE { 2 } AS priority_order,
    legacy_youtube_refresh.manual_order ?? legacy_youtube_refresh.cohort_ms AS cohort_ms,
    legacy_youtube_refresh.source_order AS source_order, legacy_youtube_refresh.created_at_ms AS created_at_ms
FROM (
    SELECT job_id, attempt_no, enrolled_at_ms, legacy_youtube_refresh, type::record('job', job_id).* AS target
    FROM trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue WHERE dispatch_queue = 'copied_refresh'
)
WHERE target.type = 'youtube_subscription_refresh_v1' AND target.track = 'youtube_recurring'
    AND target.status = 'queued' AND target.attempt_no = attempt_no
    AND (target.media_retry_not_before_ms ?? 0) <= $now AND (target.trial_wait_until_ms ?? 0) <= $now
    AND ($allow_guest OR legacy_youtube_refresh.requires_session)
    AND fn::vv_legacy_youtube_refresh_ready(legacy_youtube_refresh, $now,
        IF legacy_youtube_refresh.use_subscription_session = true {
            string::concat('~', <string>legacy_youtube_refresh.source_id) IN $subscription_sessions
        } ELSE { $has_session OR (
        string::trim(legacy_youtube_refresh.secret_marker_json ?? '') = 'true'
        AND job_id IN $sidecar_jobs) })
ORDER BY priority_order, cohort_ms, source_order, created_at_ms, job_id LIMIT $candidate_limit;
"#;

fn prefer_candidate(candidate: &mut Option<Value>, incoming: Option<&Value>) -> bool {
    fn order(row: &Value) -> (i64, i64, i64, i64, &str) {
        let enrolled = row["enrolled_at_ms"].as_i64().unwrap_or(i64::MAX);
        (
            row["priority_order"].as_i64().unwrap_or(i64::MAX),
            row["cohort_ms"].as_i64().unwrap_or(enrolled),
            row["source_order"].as_i64().unwrap_or_default(),
            row["created_at_ms"].as_i64().unwrap_or(enrolled),
            row["job_id"].as_str().unwrap_or_default(),
        )
    }
    if let Some(incoming) = incoming {
        if candidate.as_ref().is_none_or(|current| order(incoming) < order(current)) {
            *candidate = Some(incoming.clone());
            return true;
        }
    }
    false
}

/// How long an approved repair waits when its storage was unreachable or slow at claim time.
const REPAIR_STORAGE_RETRY_MS: i64 = 30_000;

/// Parked jobs one claim passes over before the next pass of the lane.
const PARKED_PER_CLAIM: usize = 100;

enum Claim {
    Work(Box<TrialWork>),
    Nothing,
    /// The candidate waits for its subscription now.
    Parked,
}

enum RepairGate {
    /// Not a repair this claim can admit; the claim's existing guards cancel the job.
    Unauthorized,
    /// Storage could not be observed; the job stays queued for a later pass, as in SQLite.
    Deferred,
    /// The probe of the approved record's unchanged path, for the claim to check and act on.
    Probed(Value),
}

/// SQLite execution gate (`claim_job_for_track_controlled`) for an approved missing-file repair:
/// only the record the source identity links to is probed. A present file cancels the job, a
/// missing one admits the redownload, and unreachable or slow storage defers it.
fn repair_gate(
    item_id: &str,
    linked_item_id: Option<&str>,
    item: &Value,
    observe: impl FnOnce(&str) -> MediaPathObservation,
) -> RepairGate {
    let Some(path) = item["media_path"].as_str() else { return RepairGate::Unauthorized };
    if linked_item_id != Some(item_id) || item["vv_id"].as_str() != Some(item_id)
        || matches!(item["file_status"].as_str(), Some("operator_deleted" | "delete_pending"))
    {
        return RepairGate::Unauthorized;
    }
    let observation = match observe(path) {
        MediaPathObservation::Present => "present",
        MediaPathObservation::Missing => "missing",
        MediaPathObservation::Unreachable | MediaPathObservation::Slow => return RepairGate::Deferred,
    };
    RepairGate::Probed(json!({"item_id":item_id, "media_path":format!("~{path}"), "observation":observation}))
}

#[cfg(test)]
mod repair_gate_tests {
    use super::*;

    const ITEM: &str = "00000000-0000-4000-8000-0000000000aa";

    fn item(status: &str) -> Value {
        json!({"vv_id": ITEM, "media_path": "library/video.mkv", "file_status": status})
    }

    #[test]
    fn approved_repair_follows_the_sqlite_execution_gate() {
        let probed = |observation| match repair_gate(ITEM, Some(ITEM), &item("available"), |path| {
            assert_eq!(path, "library/video.mkv");
            observation
        }) {
            RepairGate::Probed(probe) => probe,
            _ => panic!("expected a probe"),
        };
        let missing = probed(MediaPathObservation::Missing);
        assert_eq!(missing, json!({"item_id": ITEM, "media_path": "~library/video.mkv", "observation": "missing"}));
        assert_eq!(probed(MediaPathObservation::Present)["observation"], "present");
        for storage in [MediaPathObservation::Unreachable, MediaPathObservation::Slow] {
            assert!(matches!(repair_gate(ITEM, Some(ITEM), &item("available"), |_| storage), RepairGate::Deferred));
        }
    }

    #[test]
    fn repair_for_another_record_is_never_probed() {
        let never = |_: &str| -> MediaPathObservation { panic!("must not probe") };
        let other = "00000000-0000-4000-8000-0000000000bb";
        assert!(matches!(repair_gate(ITEM, Some(other), &item("available"), never), RepairGate::Unauthorized));
        assert!(matches!(repair_gate(ITEM, None, &item("available"), never), RepairGate::Unauthorized));
        assert!(matches!(repair_gate(ITEM, Some(ITEM), &item("operator_deleted"), never), RepairGate::Unauthorized));
        assert!(matches!(repair_gate(ITEM, Some(ITEM), &Value::Null, never), RepairGate::Unauthorized));
    }
}

const CLAIM: &str = r#"
BEGIN TRANSACTION;
LET $record = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
LET $recurring_projection = $copied_recurring ?? NULL;
LET $refresh_projection = $legacy_youtube_refresh ?? NULL;
LET $inherited = $recurring_projection.inherited_refresh_credential ?? NULL;
LET $refresh_job = IF $record.lane = 'recurring' AND $kind = 'download_direct_url'
    AND $record.batch_id != NONE AND $record.batch_id != NULL {
    type::record('job', $record.batch_id)
} ELSE { NONE };
LET $source = type::record('media_source_identity', string::slice($identity_id, 1));
LET $replacement = IF $replacement_id != NULL { type::record('library_item', $replacement_id) } ELSE { NONE };
LET $authorized_replacement = $replacement_id != NULL AND $source.library_item_id = $replacement_id
    AND $record.item_id = $replacement_id AND $replacement.file_redownload_authorized_job_id = $id
    AND $replacement.file_status IN ['operator_deleted','delete_pending'];
-- Installed missing-file repair: the job was approved for exactly the record the identity links
-- to, and the fresh probe of that record's unchanged path found the file missing or present.
LET $repair_probe = $repair ?? NULL;
LET $repair_item = IF $repair_probe != NULL { type::record('library_item', $repair_probe.item_id) } ELSE { NONE };
LET $authorized_repair = $repair_probe != NULL AND $kind = 'download_direct_url' AND $replacement_id = NULL
    AND $record.missing_repair_item_id = $repair_probe.item_id AND $source.library_item_id = $repair_probe.item_id
    AND $repair_item.vv_id = $repair_probe.item_id
    AND $repair_item.media_path = string::slice($repair_probe.media_path, 1)
    AND $repair_item.file_status NOT IN ['operator_deleted','delete_pending'];
LET $repair_missing = $authorized_repair AND $repair_probe.observation = 'missing';
LET $excluded = IF $media_id != NULL {
    SELECT vv_id, restore_job_id, restore_attempt_no FROM playlist_exclusion WHERE service=$media_service
        AND media_id=string::slice($media_id, 1) AND (restored_at_ms = NULL OR restored_at_ms = NONE) LIMIT 2
} ELSE { [] };
LET $allowed_restore = array::len($excluded) = 1 AND $restore_event != NULL
    AND $excluded[0].vv_id = $restore_event AND $excluded[0].restore_job_id = $id
    AND $excluded[0].restore_attempt_no = $attempt;
-- An installed profile runs a download whatever became of the check that queued it: it may be
-- purged, and a migrated one may never have ended.
LET $migrated_download = ($installed ?? false) AND $kind = 'download_direct_url'
    AND ($record.vv_sqlite_rowid != NONE OR ($refresh_job.status ?? '') NOT IN ['queued', 'running']);
LET $policy = IF $policy_provider != NULL {
    fn::vv_provider_policy($policy_provider, $operation, string::slice($fingerprint, 1), string::slice($epoch, 1))
} ELSE { NONE };
LET $canary = $policy.mode = 'cooldown';
LET $policy_hold = IF $canary {
    $policy.due > $now OR fn::vv_youtube_canary_active($policy)
} ELSE { false };
-- A stopped, paused or deleted subscription holds its queued work; a manual check of a paused
-- YouTube subscription runs.
LET $waits = IF $desktop = false OR $subscription = NULL { NONE }
    ELSE IF $kind = 'download_direct_url' {
        fn::vv_download_waits($subscription.provider, $subscription.id, string::slice($subscription.media, 1))
    } ELSE {
        LET $state = fn::vv_subscription_state($subscription.table, $subscription.id);
        IF $state IN ['runs', 'unknown'] OR ($state = 'paused' AND $refresh_projection != NULL
            AND $refresh_projection.manual_order != NULL AND $refresh_projection.manual_order != NONE) { NONE } ELSE { $state }
    };
LET $parked = $waits != NONE AND $waits != NULL AND $ticket.job_id = $id AND $ticket.attempt_no = $attempt
    AND $record.status = 'queued' AND $record.attempt_no = $attempt AND $record.params_json = $params_json;
IF $parked {
    fn::vv_park_job($id, $subscription.provider, <string>$subscription.id, $waits);
} ELSE IF meta:trial_worker_paused.value != '1'
    AND ($pace_key = NULL OR (type::record('meta', $pace_key).value ?? '') = $pace_seen)
    AND $ticket.job_id = $id AND $ticket.attempt_no = $attempt
    AND ($ticket.copied_destination_sha256 ?? NULL) = $copied_destination_sha256
    AND ($ticket.copied_recurring ?? NULL) = $recurring_projection
    AND ($ticket.legacy_youtube_refresh ?? NULL) = $refresh_projection
    AND ($refresh_job.type NOT IN ['youtube_subscription_refresh_v1', 'instagram_subscription_refresh_v1', 'tiktok_subscription_refresh_v1']
        OR $refresh_job.status = 'succeeded' OR $migrated_download)
    AND ($recurring_projection = NULL OR ($desktop AND $record.batch_id = $recurring_projection.parent_id
        AND (($refresh_job.type = 'youtube_subscription_refresh_v1' AND $refresh_job.status = 'succeeded')
            OR $migrated_download)
        AND ($recurring_projection.requires_session = false OR $has_session = true)
        AND ($inherited = NULL OR ($refresh_job.attempt_no=$inherited.parent_attempt
            AND (($using_global_youtube_session ?? false) OR
                string::slice($fingerprint,1)=string::concat('cookie:', $inherited.digest))))))
    AND ($refresh_projection = NULL OR ($desktop AND crypto::sha256($record.params_json) = $refresh_projection.params_sha256
        AND fn::vv_legacy_youtube_refresh_ready($refresh_projection, $now, $has_session)))
    AND $record.status = 'queued' AND $record.attempt_no = $attempt
    AND $record.type = $kind AND $record.params_json = $params_json
    AND ($record.media_retry_not_before_ms ?? 0) <= $now
    AND ($record.trial_wait_until_ms ?? 0) <= $now AND $policy_hold = false
    AND ($desktop = false OR (
        meta:surreal_desktop_dispatch_allowed.value = '1'
        AND (meta:jobs_queue_paused.value != '1' OR (
            $record.lane = 'single' AND $record.track IN ['youtube_single', 'other_video']
            AND type::record('job_selected_download', $id).attempt_no = $attempt
        ))
        AND ($record.lane != 'recurring' OR meta:jobs_recurring_paused.value != '1')
    )) {
    IF $kind = 'download_direct_url' AND (
        $source.active_job_id != $id
        OR (($source.library_item_id ?? '') != '' AND $authorized_replacement = false AND $repair_missing = false)
        OR ($replacement_id != NULL AND $authorized_replacement = false)
        OR (array::len($excluded) > 0 AND $allowed_restore = false)
        OR ($restore_event != NULL AND $allowed_restore = false)
    ) {
        UPDATE $record SET status = 'canceled', finished_at_ms = $now,
            error = IF $authorized_repair AND $repair_probe.observation = 'present' {
                '[execution-gate-wp0283] canonical media is already present'
            } ELSE { 'The canonical media is already saved or is owned by another job' } RETURN NONE;
        UPDATE $source SET active_job_id = NULL, repair_state = 'ready', updated_at_ms = $now
            WHERE active_job_id = $id RETURN NONE;
        IF $replacement_id != NULL {
            UPDATE $replacement SET file_redownload_authorized_job_id = NULL
                WHERE file_redownload_authorized_job_id = $id RETURN NONE;
        };
        DELETE type::record('job_selected_download', $id) WHERE attempt_no = $attempt RETURN NONE;
    } ELSE {
        UPDATE $record SET status = 'running', started_at_ms = $now, finished_at_ms = NULL,
            trial_wait_until_ms = NULL, trial_claim_nonce = $claim_nonce RETURN NONE;
        IF $pace_key != NULL {
            UPSERT type::record('meta', $pace_key) SET key = $pace_key, value = <string>$now RETURN NONE;
        };
        IF $repair_missing {
            UPDATE $source SET repair_state = 'redownloading', updated_at_ms = $now
                WHERE active_job_id = $id RETURN NONE;
        };
        IF $canary {
            UPDATE $policy.id SET trial_canary_job_id=$id, trial_canary_attempt=$attempt,
                trial_canary_nonce=$claim_nonce RETURN NONE;
        };
        IF $refresh_projection != NULL {
            LET $streak = <int>(meta:surreal_legacy_youtube_manual_streak.value ?? '0');
            LET $next = IF $refresh_projection.manual_order = NONE OR $refresh_projection.manual_order = NULL { 0 }
                ELSE { math::min([$streak + 1, 3]) };
            UPSERT meta:surreal_legacy_youtube_manual_streak SET key = 'surreal_legacy_youtube_manual_streak',
                value = <string>$next RETURN NONE;
            UPSERT meta:youtube_last_refresh_start SET key = 'youtube_last_refresh_start',
                value = string::concat(<string>$now, ':', <string>$id) RETURN NONE;
        };
    };
};
COMMIT TRANSACTION;
RETURN $parked;
SELECT vv_id, $canary AS canary, $policy.version ?? 0 AS policy_version
    FROM $record WHERE status = 'running' AND attempt_no = $attempt
    AND trial_claim_nonce = $claim_nonce;
"#;

const FINISH: &str = r#"
BEGIN TRANSACTION;
LET $record = type::record('job', $id);
LET $ticket = type::record('trial_worker_ticket', $id);
LET $source = type::record('media_source_identity', string::slice($identity_id, 1));
LET $replacement = IF $replacement_id != NULL { type::record('library_item', $replacement_id) } ELSE { NONE };
IF $ticket.attempt_no = $attempt AND $record.attempt_no = $attempt
    AND $record.status = 'running' AND $record.type = $kind AND $record.trial_claim_nonce = $claim_nonce {
    LET $policy_due = IF $policy_outcome != NONE AND $policy_outcome != NULL {
        fn::vv_provider_policy_finish($policy_outcome,$id,$attempt,$claim_nonce,$now)
    } ELSE { NULL };
    LET $excluded = IF $media_id != NULL {
        SELECT id, vv_id, restore_job_id, restore_attempt_no FROM playlist_exclusion WHERE service=$media_service
            AND media_id=string::slice($media_id, 1) AND (restored_at_ms = NULL OR restored_at_ms = NONE) LIMIT 2
    } ELSE { [] };
    LET $allowed_restore = array::len($excluded) = 1 AND $restore_event != NULL
        AND $excluded[0].vv_id = $restore_event AND $excluded[0].restore_job_id = $id
        AND $excluded[0].restore_attempt_no = $attempt;
    LET $authorized_replacement = $replacement_id != NULL AND $source.library_item_id = $replacement_id
        AND $record.item_id = $replacement_id AND $replacement.file_redownload_authorized_job_id = $id
        AND $replacement.file_status IN ['operator_deleted','delete_pending'];
    -- Installed missing-file repair, admitted by the claim: the approved record the identity
    -- still links to receives the new file, as the SQLite import reuses the linked item.
    LET $repair_id = $record.missing_repair_item_id ?? NULL;
    LET $repair_item = IF $repair_id != NULL { type::record('library_item', $repair_id) } ELSE { NONE };
    LET $authorized_repair = $repair_id != NULL AND $replacement_id = NULL AND $kind = 'download_direct_url'
        AND $source.library_item_id = $repair_id AND $repair_item.vv_id = $repair_id
        AND $repair_item.file_status NOT IN ['operator_deleted','delete_pending'];
    LET $retry_count = $record.media_retry_count ?? 0;
    LET $can_retry = $verified_transient AND $kind = 'download_direct_url'
        AND $restore_event = NULL AND $replacement_id = NULL AND array::len($excluded) = 0
        AND $source.active_job_id = $id AND ($source.library_item_id ?? '') = '';
    IF $can_retry AND $retry_count < 2 AND $attempt < 4294967295 {
        LET $delay = IF $retry_count = 0 { 30000 } ELSE { 120000 };
        LET $next = $now + $delay;
        LET $next_count = $retry_count + 1;
        LET $history = type::record('job_attempt', $history_id);
        CREATE $history SET job_id = $id, attempt_no = $attempt, legacy_job_id = NULL,
            batch_id = $record.batch_id, track = $record.track, status = 'failed',
            error = $error, created_at_ms = $record.created_at_ms,
            started_at_ms = $record.started_at_ms, finished_at_ms = $now,
            logs_path = $record.logs_path RETURN NONE;
        LET $old = SELECT id, attempt_no FROM job_attempt WHERE job_id = $id
            ORDER BY attempt_no DESC START $history_limit;
        DELETE $old.id RETURN NONE;
        UPDATE $record SET status = 'queued', progress = 0.0, started_at_ms = NULL,
            finished_at_ms = NULL, attempt_no = $attempt + 1, media_retry_count = $next_count,
            media_retry_not_before_ms = $next, retry_of_job_id = NULL, retry_replacement_job_id = NULL,
            trial_claim_nonce = NULL,
            error = string::concat('[media-retry:', <string>$next, ':', <string>$next_count, ':2] ', $error)
            RETURN NONE;
        UPDATE $ticket SET attempt_no = $attempt + 1 RETURN NONE;
    } ELSE {
        IF $item != NULL {
            IF $kind != 'download_direct_url' OR $source.active_job_id != $id
                OR (($source.library_item_id ?? '') != '' AND $authorized_replacement = false
                    AND $authorized_repair = false)
                OR ($replacement_id != NULL AND $authorized_replacement = false)
                OR (array::len($excluded) > 0 AND $allowed_restore = false)
                OR ($restore_event != NULL AND $allowed_restore = false) {
                THROW 'Download identity changed before publication';
            };
            LET $item_id = IF $authorized_replacement { $replacement_id }
                ELSE IF $authorized_repair { $repair_id } ELSE { $item.vv_id };
            IF $authorized_repair {
                -- SQLite import of a canonical item: the same columns move to the new file; the
                -- record's status, history and first lineage row stay.
                LET $old_path = $repair_item.media_path;
                LET $old_created_at_ms = $repair_item.created_at_ms;
                UPDATE $repair_item SET source_type=$item.source_type, source_uri=$item.source_uri, title=$item.title,
                    media_path=$item.media_path, duration_ms=$item.duration_ms, width=$item.width, height=$item.height,
                    container=$item.container, video_codec=$item.video_codec, audio_codec=$item.audio_codec,
                    thumbnail_path=$item.thumbnail_path ?? thumbnail_path RETURN NONE;
                IF type::record('library_download_lineage', $item_id).id = NONE {
                    CREATE type::record('library_download_lineage', $item_id) CONTENT object::extend(
                        $lineage, {item_id:$item_id, item_created_at_ms:$old_created_at_ms}) RETURN NONE;
                };
                UPSERT type::record('ingest_provenance', $item_id)
                    MERGE object::extend($provenance, {item_id:$item_id}) RETURN NONE;
                UPDATE media_availability_observation SET invalidated_at_ms=$now
                    WHERE path IN [$old_path, $item.media_path] RETURN NONE;
            } ELSE IF $authorized_replacement {
                LET $old_path = $replacement.media_path;
                LET $old_created_at_ms = $replacement.created_at_ms;
                UPDATE $replacement SET source_type=$item.source_type, source_uri=$item.source_uri, title=$item.title,
                    media_path=$item.media_path, duration_ms=$item.duration_ms, width=$item.width, height=$item.height,
                    container=$item.container, video_codec=$item.video_codec, audio_codec=$item.audio_codec,
                    thumbnail_path=$item.thumbnail_path ?? thumbnail_path,
                    file_status='available', file_status_changed_at_ms=$now,
                    file_status_change_source='authorized_redownload_completed', file_delete_method=NULL,
                    file_redownload_authorized_job_id=NULL RETURN NONE;
                UPSERT type::record('library_download_lineage', $item_id) MERGE object::extend(
                    $lineage, {item_id:$item_id, item_created_at_ms:$old_created_at_ms}) RETURN NONE;
                UPSERT type::record('ingest_provenance', $item_id)
                    MERGE object::extend($provenance, {item_id:$item_id}) RETURN NONE;
                LET $latest = SELECT id, vv_id FROM library_removal_history WHERE item_id=$item_id
                    AND (restored_at_ms = NONE OR restored_at_ms = NULL) ORDER BY vv_id DESC LIMIT 1;
                UPDATE $latest.id SET restored_at_ms=$now RETURN NONE;
                UPDATE media_availability_observation SET invalidated_at_ms=$now
                    WHERE path IN [$old_path, $item.media_path] RETURN NONE;
            } ELSE {
                CREATE type::record('library_item', $item_id) CONTENT $item RETURN NONE;
                CREATE type::record('library_download_lineage', $item_id) CONTENT $lineage RETURN NONE;
                CREATE type::record('ingest_provenance', $item_id) CONTENT $provenance RETURN NONE;
            };
            UPDATE $source SET library_item_id = $item_id, active_job_id = NULL,
                repair_state = 'ready', updated_at_ms = $now RETURN NONE;
            UPDATE provider_subscription_item SET state='materialized', library_item_id=$item_id,
                materialized_at_ms=$now, updated_at_ms=$now WHERE job_id=$id RETURN NONE;
            IF $archive_key != NULL {
                UPSERT type::record('youtube_subscription_archive_member',$archive_key)
                    SET subscription_id=$provider_subscription, video_id=$video_id,
                        discovered_at_ms=discovered_at_ms ?? $now RETURN NONE;
            };
            IF $allowed_restore {
                LET $exclusion_record = $excluded[0].id;
                UPDATE $exclusion_record SET restored_at_ms = $now RETURN NONE;
            };
        } ELSE IF $kind = 'download_direct_url' {
            UPDATE $source SET active_job_id = NULL, updated_at_ms = $now,
                repair_state = IF (library_item_id ?? '') = '' { 'ready' } ELSE { 'source_failed' }
                WHERE active_job_id = $id RETURN NONE;
            UPDATE provider_subscription_item SET state='failed', updated_at_ms=$now
                WHERE job_id=$id AND library_item_id = NULL RETURN NONE;
            IF $authorized_replacement {
                UPDATE $replacement SET file_redownload_authorized_job_id=NULL RETURN NONE;
            };
        };
        -- A failed download gets its next try: the end of the provider wait after a refusal, else
        -- the wait for the number of tries made.
        LET $next_try = IF $auto_retry = NULL { NONE }
            ELSE IF $auto_retry.counted { $now + $auto_retry.spread
                + $auto_retry.waits[math::min([$record.auto_retry_count ?? 0, array::len($auto_retry.waits) - 1])] }
            ELSE { $auto_retry.spread + ($policy_due ?? ($now + $auto_retry.waits[0])) };
        UPDATE $record SET status = $status, finished_at_ms = $now, trial_claim_nonce = NULL,
            auto_retry_provider = $auto_retry.provider,
            auto_retry_class = $auto_retry.kind ?? IF $status = 'failed' AND $kind = 'download_image_batch'
                AND $image_source_id != NULL { 'ended:source_check' } ELSE { NONE },
            auto_retry_not_before_ms = $next_try,
            auto_retry_count = IF $auto_retry = NULL { NONE } ELSE { auto_retry_count ?? 0 },
            progress = IF $status = 'succeeded' { 1.0 } ELSE { progress },
            trial_failure_class = IF $policy_outcome.result = 'rate_limited' {
                $policy_outcome.failure_class
            } ELSE { trial_failure_class },
            item_id = IF $authorized_repair AND $item != NULL { $repair_id }
                ELSE { $replacement_id ?? $item.vv_id ?? item_id },
            error = IF $can_retry AND $retry_count >= 2 {
                string::concat('[media-retry-stopped:exhausted] ', $error)
            } ELSE { $error }
            RETURN NONE;
        IF $kind = 'download_image_batch' AND $image_source_id != NULL {
            LET $subscription = type::record('image_subscription', $image_source_id);
            LET $image_failures = ($subscription.consecutive_failures ?? 0) + 1;
            IF $image_error != NULL {
                UPDATE $subscription SET last_error_at_ms = $now, last_error = $image_error,
                    consecutive_failures = $image_failures,
                    -- A check that failed as a whole is tried again by its failure; a check with
                    -- some failed images waits its interval.
                    next_allowed_refresh_at_ms = $now + IF $image_failure = NULL { refresh_interval_minutes * 60000 }
                        ELSE { $image_failure.waits[math::min([$image_failures, array::len($image_failure.waits)]) - 1] },
                    last_failure_class = $image_failure.class ?? NULL, retry_kind = $image_failure.kind ?? NULL,
                    attention_reason = $image_failure.attention ?? NULL, updated_at_ms = $now
                    WHERE last_job_id = $id RETURN NONE;
            } ELSE {
                UPDATE $subscription SET last_success_at_ms = $now, last_error_at_ms = NULL, last_error = NULL,
                    consecutive_failures = 0, next_allowed_refresh_at_ms = $now + refresh_interval_minutes * 60000,
                    last_failure_class = NULL, retry_kind = NULL, attention_reason = NULL, updated_at_ms = $now WHERE last_job_id = $id RETURN NONE;
            };
        };
    };
    DELETE type::record('job_selected_download', $id) WHERE attempt_no = $attempt RETURN NONE;
};
COMMIT TRANSACTION;
"#;

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

pub(crate) fn result_rows(result: &[Value], index: usize) -> Result<&[Value], String> {
    result
        .get(index)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| {
            format!(
                "SurrealDB statement {} did not return worker rows",
                index + 1
            )
        })
}

/// Longest failure text a job row keeps.
pub(crate) const BOUNDED_REASON_CHARS: usize = 2000;
/// Characters kept from the start of an over-long failure text; the rest of the limit is its end.
const BOUNDED_REASON_HEAD_CHARS: usize = 500;

/// Redacted failure text of at most `BOUNDED_REASON_CHARS` characters. A longer text keeps its
/// start (what failed, and any leading `[code]` the classifiers read) and its end (a tool's
/// actual error comes after its banner and progress output), with the omitted count between.
pub(crate) fn bounded_reason(reason: &str) -> String {
    let reason = redact_auth_credential_locators(reason);
    let total = reason.chars().count();
    if total <= BOUNDED_REASON_CHARS {
        return reason;
    }
    let marker = |omitted: usize| format!(" ... [{omitted} characters omitted] ... ");
    // The marker's own length depends on the count by at most a few digits; reserve the longest.
    let tail = BOUNDED_REASON_CHARS - BOUNDED_REASON_HEAD_CHARS - marker(total).chars().count();
    let omitted = total - BOUNDED_REASON_HEAD_CHARS - tail;
    reason.chars().take(BOUNDED_REASON_HEAD_CHARS)
        .chain(marker(omitted).chars())
        .chain(reason.chars().skip(total - tail))
        .collect()
}

#[cfg(test)]
mod bounded_reason_tests {
    use super::*;

    #[test]
    fn wp0354_a_long_failure_text_keeps_its_start_and_its_end() {
        let short = "failed: disk full";
        assert_eq!(bounded_reason(short), short);
        let exact = "x".repeat(BOUNDED_REASON_CHARS);
        assert_eq!(bounded_reason(&exact), exact);

        let banner = "ffmpeg version 8.1.1 configuration: --enable-everything ".repeat(70);
        let cause = "[matroska @ 0x1] Only audio, video, and subtitles are supported for Matroska.";
        let text = format!("failed to remux direct download to MKV for https://host/file.mp4: {banner}{cause}");
        assert!(text.chars().count() > 3_500);
        let bounded = bounded_reason(&text);
        assert!(bounded.chars().count() <= BOUNDED_REASON_CHARS, "{}", bounded.chars().count());
        assert!(bounded.starts_with("failed to remux direct download to MKV for https://host/file.mp4"));
        assert!(bounded.ends_with(cause), "the tool's own error is at the end and must survive");
        assert!(bounded.contains(" characters omitted] ... "));
        // Multi-byte text is cut on character boundaries.
        let wide = "é".repeat(5_000);
        assert!(bounded_reason(&wide).chars().count() <= BOUNDED_REASON_CHARS);
    }
}

/// The stored paths of the records a download publication may move to its new file: the
/// authorized replacement and the missing-file repair target of the job. Two keyed reads.
pub(crate) const PUBLICATION_PREVIOUS_PATHS: &str = r#"
LET $job = type::record('job', $id);
LET $repair_id = $job.missing_repair_item_id ?? NULL;
RETURN [
    IF $replacement_id != NULL { type::record('library_item', $replacement_id).media_path } ELSE { NONE },
    IF $repair_id != NULL { type::record('library_item', $repair_id).media_path } ELSE { NONE }
].filter(|$path| type::is_string($path));
"#;

/// The Instagram or TikTok request start a claim may take.
struct ProviderGate {
    provider: Provider,
    /// The provider wait has ended, so the claimed job is its one canary.
    canary_due: bool,
    pace_key: String,
    pace_seen: String,
}

#[cfg(test)]
mod provider_pacing_tests {
    use super::*;

    #[test]
    fn k2_provider_starts_are_thirty_to_sixty_seconds_apart() {
        let now = 1_800_000_000_000;
        for started in (0..200).map(|step| now - step) {
            let next = next_provider_start_ms(&started.to_string(), now);
            assert!((started + 30_000..=started + 60_000).contains(&next));
        }
        // No recorded start, an unreadable one and one from a changed clock hold nothing.
        for last in ["", "x", "1900000000000"] {
            assert_eq!(next_provider_start_ms(last, now), 0);
        }
    }
}

impl TrialWork {
    /// The provider this attempt sends requests to; `None` for direct links and images.
    pub(crate) fn provider(&self) -> Option<Provider> {
        Provider::ALL.into_iter().find(|provider| {
            self.track.starts_with(&format!("{}_", provider.name())) || self.kind == provider.refresh_kind()
        })
    }

    /// A claimed attempt for a store test: attempt 1 of `id` with this claim nonce.
    #[cfg(test)]
    pub(crate) fn for_test(id: &str, kind: &str, params: Value, claim_nonce: &str) -> Self {
        Self {
            id: id.into(), attempt: 1, kind: kind.into(), track: String::new(), params,
            copied_destination: None, youtube_session: None, youtube_browser: None, policy_scope: None,
            legacy_youtube_refresh: None, claim_nonce: claim_nonce.into(), policy_canary: false,
            policy_version: 0, batch_id: Value::Null,
        }
    }
    /// The subscription this work belongs to, for the claim; `None` for single downloads.
    fn subscription_scope(&self) -> Option<Value> {
        let (provider, id) = match (self.provider(), self.kind.as_str()) {
            (Some(provider), _) if self.track.ends_with("_recurring") => (
                provider.name(),
                self.legacy_youtube_refresh.as_ref().map(|plan| plan.source_id.as_str())
                    .or_else(|| self.params["subscription_id"].as_str())?,
            ),
            (None, IMAGES) => ("image", self.params["source_subscription_id"].as_str()?),
            _ => return None,
        };
        let media = canonical_media_source(self.source_url()).map(|source| source.media_id).unwrap_or_default();
        Some(json!({"provider":provider,"table":format!("{provider}_subscription"),"id":id,"media":format!("~{media}")}))
    }

    /// An image job of a subscription is the only recurring work whose track does not say so.
    fn lane(&self) -> &'static str {
        if self.track.ends_with("_recurring") || self.params["source_subscription_id"].is_string() { "recurring" } else { "single" }
    }

    fn source_url(&self) -> &str {
        self.params["canonical_source_url"]
            .as_str()
            .or_else(|| self.params["url"].as_str())
            .unwrap_or_default()
    }

    fn identity_id(&self) -> String {
        canonical_media_source(self.source_url())
            .map(|source| format!("{}__{}", source.service, source.media_id))
            .unwrap_or_else(|| "no_trial_source".into())
    }

    /// The media a download is about, as removals name it; `None` for any other work.
    fn media_identity(&self) -> (Option<String>, Option<String>) {
        match canonical_media_source(self.source_url()).filter(|_| self.kind == VIDEO) {
            Some(source) => (Some(source.service), Some(format!("~{}", source.media_id))),
            None => (None, None),
        }
    }

    fn restore_event(&self) -> Option<i64> {
        self.params["playlist_restore_event_id"].as_i64()
    }

    fn replacement_id(&self) -> Option<&str> {
        self.params["operator_deleted_replacement_item_id"].as_str()
    }
}

impl SurrealTrial {
    pub fn prepare_desktop_worker_queue(&self) -> Result<(), String> {
        {
            let _guard = self.lock_trial_work()?;
            self.query(
                "BEGIN TRANSACTION;
                 IF meta:surreal_desktop_queue_initialized.value != '1' {
                     UPSERT meta:jobs_queue_paused SET key='jobs_queue_paused', value='1' RETURN NONE;
                     UPSERT meta:surreal_desktop_dispatch_allowed
                         SET key='surreal_desktop_dispatch_allowed', value='0' RETURN NONE;
                     UPSERT meta:surreal_desktop_queue_initialized
                         SET key='surreal_desktop_queue_initialized', value='1' RETURN NONE;
                 };
                 COMMIT TRANSACTION;",
                json!({}),
            )?;
        }
        self.recover()?;
        Ok(())
    }

    /// Records the YouTube download that just started and the pause after it.
    pub(crate) fn save_youtube_start(&self, interval_secs: u64) -> Result<(), String> {
        let _guard = self.lock_trial_work()?;
        self.query(
            "UPSERT meta:youtube_last_download_start SET key='youtube_last_download_start', value=$value RETURN NONE;",
            json!({"value":format!("{}:{interval_secs}", now_ms())}),
        ).map(|_| ())
    }

    /// What is left of the pause after the last recorded YouTube download start. A start recorded
    /// in the future (a changed clock) leaves nothing.
    pub(crate) fn saved_youtube_start_remaining(&self) -> Result<std::time::Duration, String> {
        let saved = self.query("SELECT VALUE value FROM ONLY meta:youtube_last_download_start;", json!({}))?;
        let remaining = saved.first().and_then(Value::as_str).and_then(|value| value.split_once(':'))
            .and_then(|(started, interval)| Some((started.parse::<i64>().ok()?, interval.parse::<i64>().ok()?)))
            .map_or(0, |(started, interval)| {
                let elapsed = now_ms().saturating_sub(started);
                if elapsed < 0 { 0 } else { interval.saturating_mul(1000).saturating_sub(elapsed).max(0) }
            });
        Ok(std::time::Duration::from_millis(remaining.unsigned_abs()))
    }

    pub(crate) fn lock_trial_work(&self) -> Result<MutexGuard<'_, ()>, String> {
        self.writes
            .lock()
            .map_err(|_| "SurrealDB worker writer lock poisoned".into())
    }

    pub(crate) fn prepare_trial_worker_queue(&self) -> Result<(), String> {
        let _guard = self.lock_trial_work()?;
        self.query(include_str!("surreal_trial_youtube_policy.surql"), json!({}))?;
        self.query(crate::surreal_desktop_auto_retry::SUBSCRIPTION_FUNCTIONS, json!({}))?;
        self.query(crate::surreal_desktop_subscription_stop::PARK_FUNCTION, json!({}))?;
        self.query(
            "DEFINE TABLE IF NOT EXISTS trial_worker_ticket SCHEMALESS;
             DEFINE FIELD IF NOT EXISTS dispatch_queue ON trial_worker_ticket TYPE string DEFAULT 'standard';
             DEFINE INDEX IF NOT EXISTS idx_vv_worker_ticket_dispatch_queue ON trial_worker_ticket FIELDS dispatch_queue;
             DEFINE INDEX IF NOT EXISTS idx_vv_refresh_session_scope ON trial_worker_ticket
                FIELDS dispatch_queue,legacy_youtube_refresh.use_subscription_session;
             DEFINE INDEX IF NOT EXISTS idx_vv_worker_recurring_order ON trial_worker_ticket
                FIELDS dispatch_queue,copied_recurring.requires_session,copied_recurring.cohort_ms,
                    copied_recurring.ordinal,copied_recurring.created_at_ms,job_id;
             UPDATE trial_worker_ticket WITH INDEX idx_vv_worker_ticket_dispatch_queue
                SET dispatch_queue='standard' WHERE dispatch_queue=NONE RETURN NONE;",
            json!({}),
        )?;
        Ok(())
    }

    pub(crate) fn enqueue_trial_image(&self, request: &ImageBatchRequest) -> Result<Value, String> {
        if request.auth_cookie.is_some() {
            return Err("Image trial requests cannot contain credentials".into());
        }
        let id = Uuid::new_v4().to_string();
        let now = now_ms();
        let job = json!({
            "vv_id":id, "type":IMAGES, "track":"image_archive", "lane":"single", "status":"queued",
            "progress":0.0, "attempt_no":1, "created_at_ms":now,
            "params_json":serde_json::to_string(request).map_err(|e| e.to_string())?,
            "logs_path":format!("logs/jobs/{id}.jsonl"),
            "app_busy_attempts":0, "media_retry_count":0, "media_retry_not_before_ms":null
        });
        let _guard = self.lock_trial_work()?;
        self.query(
            r#"
            BEGIN TRANSACTION;
            CREATE type::record('job', $id) CONTENT $job RETURN NONE;
            CREATE type::record('trial_worker_ticket', $id)
                SET job_id = $id, attempt_no = 1, enrolled_at_ms = $now RETURN NONE;
            COMMIT TRANSACTION;
        "#,
            json!({"id":id, "job":job, "now":now}),
        )?;
        let mut response = job;
        response["id"] = json!(id);
        response["job_type"] = json!(IMAGES);
        Ok(response)
    }

    pub(crate) fn desktop_copied_recurring_candidate_available(&self, paths: &AppPaths) -> Result<bool, String> {
        let auth = surreal_youtube_saved_auth(paths)
            .map_err(|error| redact_auth_credential_locators(&error.to_string()))?;
        Ok(self.copied_recurring_candidate(paths, now_ms(), &auth)?.0.is_some())
    }

    fn copied_recurring_candidate(
        &self, paths: &AppPaths, now: i64, auth: &SurrealYoutubeSavedAuth,
    ) -> Result<(Option<(Value, Option<String>)>, bool), String> {
        let global = auth.cookie.as_deref();
        let directory = if global.is_none() && !auth.browser_required {
            SurrealYoutubeJobCookies::open(paths).ok().flatten()
        } else {
            None
        };
        let credentials = directory.as_ref().and_then(|directory| directory.refresh_credentials().ok())
            .unwrap_or_default();
        let held_scopes = if !credentials.is_empty() || auth.browser_required && global.is_some() {
            self.copied_youtube_policy_holds(now)?
        } else {
            std::collections::HashSet::new()
        };
        let anonymous_held = held_scopes.contains(crate::youtube_protection::ANONYMOUS_AUTH_FINGERPRINT);
        let mut candidate = None;
        let mut cookie = None;
        // An installed profile without an imported cookie runs session downloads on browser
        // cookies, like the SQLite desktop; an isolated copy waits for a saved session.
        let installed = crate::jobs::surreal_installed_profile(paths);
        let requirements: &[bool] = if (global.is_some() && !auth.browser_required) || auth.browser_fallback {
            &[false, true]
        } else if anonymous_held {
            &[]
        } else {
            &[false]
        };
        for &session_required in requirements {
            let rows = self.query(COPIED_RECURRING_CANDIDATE, json!({
                "now":now,"session_required":session_required,"dispatch_queue":"copied_recurring",
                "installed":installed,
            }))?;
            prefer_candidate(&mut candidate, result_rows(&rows, 0)?.first());
        }
        if let Some(global) = global.filter(|cookie| !held_scopes.contains(&youtube_auth_material_key_from_cookie(cookie))) {
            let rows = self.query(COPIED_RECURRING_CANDIDATE, json!({
                "now":now,"session_required":true,"dispatch_queue":"copied_recurring_inherited",
                "installed":installed,
            }))?;
            if prefer_candidate(&mut candidate, result_rows(&rows, 0)?.first()) {
                cookie = Some(global.to_owned());
            }
        } else if let Some(directory) = directory {
            let scopes: Vec<_> = credentials.into_iter().filter_map(|(parent_id, credential)| {
                (!held_scopes.contains(&format!("cookie:{}", credential.digest)))
                    .then(|| json!({"parent_id":parent_id,"credential":credential}))
            }).collect();
            if !scopes.is_empty() {
                let rows = self.query(COPIED_INHERITED_CHILD_CANDIDATES, json!({"now":now,"credentials":scopes}))?;
                for row in result_rows(&rows, 1)? {
                    let binding = &row["copied_recurring"];
                    let parent_id = binding["parent_id"].as_str().ok_or("Inherited download has no refresh parent")?;
                    let credential: CopiedRefreshCredential = serde_json::from_value(binding["inherited_refresh_credential"].clone())
                        .map_err(|_| "Inherited download has an invalid sign-in binding")?;
                    if let Some(inherited) = directory.read_refresh(parent_id, &credential).ok().flatten() {
                        if prefer_candidate(&mut candidate, Some(row)) {
                            cookie = Some(inherited);
                        }
                        break;
                    }
                }
            }
        }
        Ok((candidate.map(|row| (row, cookie)), anonymous_held))
    }

    /// Claims the next job. Work that waits for its subscription is parked on the way, so it never
    /// stands in front of work that may run.
    pub(crate) fn claim_trial_work(
        &self, kinds: &[&str], tracks: &[&str], desktop: Option<&AppPaths>,
    ) -> Result<Option<TrialWork>, String> {
        for _ in 0..PARKED_PER_CLAIM {
            match self.claim_next_work(kinds, tracks, desktop)? {
                Claim::Work(work) => return Ok(Some(*work)),
                Claim::Nothing => return Ok(None),
                Claim::Parked => {}
            }
        }
        Ok(None)
    }

    fn claim_next_work(
        &self, kinds: &[&str], tracks: &[&str], desktop: Option<&AppPaths>,
    ) -> Result<Claim, String> {
        let state = self.query(r#"RETURN {
            trial_paused: meta:trial_worker_paused.value = '1',
            desktop_held: meta:surreal_desktop_dispatch_allowed.value != '1',
            queue_paused: meta:jobs_queue_paused.value = '1',
            recurring_paused: meta:jobs_recurring_paused.value = '1'
        };"#, json!({}))?;
        let state = state.first().ok_or("Missing copied queue state")?;
        let gate_provider = [Provider::Instagram, Provider::Tiktok].into_iter().find(|provider| {
            desktop.is_some() && tracks.iter().any(|track| track.starts_with(provider.name()))
        });
        if state["trial_paused"] == true || desktop.is_some() && state["desktop_held"] == true {
            return Ok(Claim::Nothing);
        }
        if Provider::ALL.into_iter().any(|provider| tracks.iter().any(|track| track.starts_with(provider.name()))
            && desktop.is_some_and(|paths| crate::provider_start_gate::provider_startup_pending(paths, provider)))
        {
            return Ok(Claim::Nothing);
        }
        let now = now_ms();
        let gate = match gate_provider {
            Some(provider) => match self.provider_gate(provider, kinds, tracks, now)? {
                Some(gate) => Some(gate),
                None => return Ok(Claim::Nothing),
            },
            None => None,
        };
        let youtube_paths = desktop.filter(|_| tracks.iter().any(|track| track.starts_with("youtube_")));
        let youtube_auth = youtube_paths.map(surreal_youtube_saved_auth).transpose()
            .map_err(|error| redact_auth_credential_locators(&error.to_string()))?;
        let youtube_refresh = Provider::Youtube.refresh_kind();
        let refresh_cache_ready = !kinds.contains(&youtube_refresh)
            || self.trial_youtube_publication_cache_ready().unwrap_or_else(|error| {
                eprintln!("Could not verify the YouTube refresh publication-date index: {error}");
                false
            });
        let eligible_kinds;
        let kinds = if !refresh_cache_ready {
            eligible_kinds = kinds.iter().copied().filter(|kind| *kind != youtube_refresh).collect::<Vec<_>>();
            eligible_kinds.as_slice()
        } else {
            kinds
        };
        let candidates = self.query(
            CANDIDATE, json!({"now":now, "kinds":kinds,"tracks":tracks,"desktop":desktop.is_some(),
                "installed":desktop.is_some_and(crate::jobs::surreal_installed_profile),
                "canary_kind":gate.as_ref().filter(|gate| gate.canary_due).map(|gate| gate.provider.refresh_kind())}),
        )?;
        let mut candidate = result_rows(&candidates, 0)?.first().cloned();
        let copied_recurring_allowed = desktop.is_some() && tracks.contains(&"youtube_recurring")
            && state["queue_paused"] != true && state["recurring_paused"] != true;
        let mut job_cookie = None;
        let mut allow_ambient_guest = true;
        if copied_recurring_allowed && kinds.contains(&VIDEO) {
            if let Some((paths, auth)) = youtube_paths.zip(youtube_auth.as_ref()) {
                let (recurring, anonymous_held) = self.copied_recurring_candidate(paths, now, auth)?;
                if anonymous_held {
                    candidate = None;
                    allow_ambient_guest = false;
                }
                if let Some((recurring, cookie)) = recurring {
                    if prefer_candidate(&mut candidate, Some(&recurring)) {
                        job_cookie = cookie;
                    }
                }
            }
        }
        if copied_recurring_allowed && kinds.contains(&youtube_refresh) {
            if let Some((paths, auth)) = youtube_paths.zip(youtube_auth.as_ref()) {
                if let Some((refresh, cookie)) = self.copied_refresh_candidate(paths, now, auth, allow_ambient_guest)? {
                    if prefer_candidate(&mut candidate, Some(&refresh)) {
                        job_cookie = cookie;
                    }
                }
            }
        }
        let Some(row) = candidate else {
            return Ok(Claim::Nothing);
        };
        let id = row["job_id"]
            .as_str()
            .ok_or("Worker candidate has no job ID")?
            .to_string();
        let attempt = row["attempt_no"]
            .as_i64()
            .ok_or("Worker candidate has no attempt")?;
        let params_json = row["params_json"]
            .as_str()
            .ok_or("Worker candidate has no parameters")?;
        let mut params: Value = serde_json::from_str(params_json).map_err(|_| "Invalid worker parameters")?;
        let kind = row["kind"].as_str().ok_or("Missing worker kind")?;
        let track = row["track"].as_str().ok_or("Missing worker track")?;
        let copied_recurring: Option<CopiedRecurring> = serde_json::from_value(row["copied_recurring"].clone())
            .map_err(|_| "Invalid copied recurring download ticket")?;
        let legacy_youtube_refresh: Option<LegacyYoutubeRefresh> = serde_json::from_value(row["legacy_youtube_refresh"].clone())
            .map_err(|_| "Invalid copied refresh ticket")?;
        let copied_destination = match &row["copied_destination_sha256"] {
            Value::Null => None,
            Value::String(digest) if desktop.is_some() && kind == VIDEO
                && (track == "youtube_single" || track == "youtube_recurring"
                    // A copied recurring download, or the restore of a removed video, which saves
                    // into its subscription's folder as the SQLite restore did.
                    && (copied_recurring.is_some() || params["playlist_restore_event_id"].is_i64())) => {
                Some(CopiedDestination::bind(&id, attempt, params_json, digest)?)
            }
            _ => return Err("Copied destination is not valid for this worker".into()),
        };
        if copied_recurring.is_some() && copied_destination.is_none() {
            return Err("Copied recurring download has no isolated destination binding".into());
        }
        let global = youtube_auth.as_ref().and_then(|auth| auth.cookie.as_ref());
        let youtube_session = job_cookie.or_else(|| youtube_auth.as_ref()
            .filter(|auth| legacy_youtube_refresh.is_some() || !auth.browser_required)
            .and_then(|auth| auth.cookie.clone()));
        let installed = desktop.is_some_and(crate::jobs::surreal_installed_profile);
        let youtube_download = kind == VIDEO && track.starts_with("youtube_");
        // Installed profiles, SQLite order for a YouTube download: the saved global cookie, then
        // the saved browser, then the job's own cookie file, then the cookie in its parameters.
        // It is bound here, so the cooldown scope, canary and session checks below use it.
        let youtube_session = match (youtube_paths, youtube_auth.as_ref()) {
            (Some(paths), Some(auth)) if installed && youtube_download && youtube_session.is_none()
                && auth.cookie.is_none() && auth.browser_source.is_none() && !auth.browser_required =>
            {
                crate::surreal_parity_runtime_settings::installed_job_sign_in(paths, &id, &params)
            }
            _ => youtube_session,
        };
        if installed && youtube_download {
            // The worker hands the job's sign-in over as its session, never in the parameters.
            if let Some(object) = params.as_object_mut() {
                object.remove("auth_cookie");
            }
        }
        let using_global_youtube_session = youtube_session.as_ref().is_some_and(|cookie| global == Some(cookie));
        // Installed profiles only: a download with no saved session reads the browser saved in
        // Options or the browser the job names. `browser_for` is always `None` for a copy.
        let job: &Value = &params;
        let youtube_browser = match youtube_auth.as_ref() {
            // A refresh reads the browser saved in Options, else the one its subscription names.
            Some(auth) if installed && legacy_youtube_refresh.is_some() && youtube_session.is_none() =>
                legacy_youtube_refresh.as_ref().and_then(|plan| plan.browser(auth)),
            Some(auth) if youtube_download && youtube_session.is_none() => auth.browser_for(
                job["use_browser_cookies"] == true, job["browser_cookie_source"].as_str(),
            ).unwrap_or(None),
            _ => None,
        };
        // A download that needs a sign-in while the saved one needs reconnecting is still claimed
        // and fails with an actionable message, so it never stalls the lane behind it. Recurring
        // session downloads are not offered by the candidate query in that state.
        let has_session = youtube_session.is_some() || youtube_browser.is_some();
        let policy_scope = youtube_paths.map(|paths| ProviderPolicyScope {
            provider: Provider::Youtube,
            operation: crate::youtube_protection::POLICY_STATE_OPERATION,
            fingerprint: youtube_session.as_deref().map(youtube_auth_material_key_from_cookie)
                .or_else(|| youtube_browser.as_deref().map(|source| format!("browser:{source}")))
                .unwrap_or_else(|| crate::youtube_protection::ANONYMOUS_AUTH_FINGERPRINT.to_owned()),
            epoch: crate::youtube_protection::runtime_epoch_for_paths(paths),
        }).or_else(|| gate.as_ref().map(|gate| ProviderPolicyScope::whole_provider(gate.provider)));
        let mut work = TrialWork {
            id,
            attempt,
            kind: kind.into(),
            track: track.into(),
            params,
            copied_destination,
            youtube_session,
            youtube_browser,
            policy_scope,
            legacy_youtube_refresh,
            claim_nonce: Uuid::new_v4().simple().to_string(),
            policy_canary: false,
            policy_version: 0,
            batch_id: row["batch_id"].clone(),
        };
        // Installed missing-file repair (SQLite execution gate): the approved record's file is
        // probed fresh before the claim. A deferral keeps the job queued for a later pass.
        let repair = match (row["missing_repair_item_id"].as_str(), desktop) {
            (Some(item_id), Some(paths)) if kind == VIDEO
                && !crate::surreal_desktop_localization::self_contained_profile(paths) =>
            {
                match self.installed_repair_gate(paths, &work, item_id, now)? {
                    RepairGate::Probed(probe) => probe,
                    RepairGate::Unauthorized => Value::Null,
                    RepairGate::Deferred => return Ok(Claim::Nothing),
                }
            }
            _ => Value::Null,
        };
        let (fingerprint, epoch) = work.policy_scope.as_ref()
            .map_or(("", ""), |scope| (scope.fingerprint.as_str(), scope.epoch.as_str()));
        let _guard = self.lock_trial_work()?;
        let result = self.query(
            CLAIM,
            json!({
                "id":work.id, "attempt":work.attempt, "kind":work.kind, "now":now,
                "identity_id":format!("~{}", work.identity_id()), "params_json":params_json,
                "claim_nonce":work.claim_nonce, "desktop":desktop.is_some(),
                "copied_destination_sha256":row["copied_destination_sha256"],
                "copied_recurring":copied_recurring, "legacy_youtube_refresh":row["legacy_youtube_refresh"],
                "has_session":has_session,"using_global_youtube_session":using_global_youtube_session,
                "installed":installed,
                "media_service":work.media_identity().0,"media_id":work.media_identity().1, "restore_event":work.restore_event(),
                "replacement_id":work.replacement_id(), "repair":repair,
                "policy_provider":work.policy_scope.as_ref().map(|scope| scope.provider.name()),
                "fingerprint":format!("~{fingerprint}"), "epoch":format!("~{epoch}"),
                "operation":work.policy_scope.as_ref().map(|scope| scope.operation),
                "subscription":work.subscription_scope(),
                "pace_key":gate.as_ref().map(|gate| gate.pace_key.as_str()),
                "pace_seen":gate.as_ref().map(|gate| gate.pace_seen.as_str())
            }),
        )?;
        let claimed = result.last().and_then(Value::as_array).ok_or("Missing worker claim result")?;
        if let [claim] = claimed.as_slice() {
            work.policy_canary = claim["canary"] == true;
            work.policy_version = claim["policy_version"].as_i64().unwrap_or_default();
            // A claimed subscription refresh starts its `subscription_index.json` receipt, as the
            // SQLite refresh does; the claim stored `now` as the job's start.
            if let Some(paths) = desktop {
                self.begin_subscription_index_receipt(paths, &work, now);
            }
            Ok(Claim::Work(Box::new(work)))
        } else if result.iter().rev().nth(1) == Some(&Value::Bool(true)) {
            Ok(Claim::Parked)
        } else {
            Ok(Claim::Nothing)
        }
    }

    /// Whether the next Instagram or TikTok request may start: `None` while the provider wait or
    /// the pause after the last start runs, while its canary runs, or while a queued refresh
    /// should be the canary instead.
    fn provider_gate(
        &self, provider: Provider, kinds: &[&str], tracks: &[&str], now: i64,
    ) -> Result<Option<ProviderGate>, String> {
        let pace_key = format!("provider_last_start_{}", provider.name());
        let rows = self.query(
            "RETURN {
                policy: fn::vv_provider_policy($provider, $operation, $scope, $scope),
                last_start: type::record('meta', $pace_key).value ?? ''
            };",
            json!({"provider":provider.name(),"operation":PROVIDER_GATE_OPERATION,"scope":PROVIDER_GATE_SCOPE,
                "pace_key":pace_key}),
        )?;
        let state = rows.first().ok_or("Missing provider wait state")?;
        let pace_seen = state["last_start"].as_str().unwrap_or_default().to_owned();
        let due = (state["policy"]["mode"] == "cooldown").then(|| state["policy"]["due"].as_i64().unwrap_or(i64::MAX));
        if due.is_some_and(|due| due > now) || next_provider_start_ms(&pace_seen, now) > now {
            return Ok(None);
        }
        let canary_due = due.is_some();
        let offers_refresh = kinds.contains(&provider.refresh_kind())
            && tracks.iter().any(|track| track.ends_with("_recurring"));
        if canary_due && !offers_refresh && due.is_some_and(|due| now < due.saturating_add(CANARY_REFRESH_GRACE_MS)) {
            let waiting = self.query(
                "RETURN meta:jobs_recurring_paused.value != '1' AND array::len(
                    SELECT VALUE vv_id FROM job WITH INDEX idx_vv_provider_refresh_pending
                        WHERE type=$kind AND status='queued' LIMIT 1) > 0;",
                json!({"kind":provider.refresh_kind()}),
            )?;
            if waiting.first().and_then(Value::as_bool) == Some(true) {
                return Ok(None);
            }
        }
        Ok(Some(ProviderGate { provider, canary_due, pace_key, pace_seen }))
    }

    /// The running provider-wide waits of Instagram and TikTok.
    pub(crate) fn provider_waits(&self, now: i64) -> Result<Vec<(Provider, i64)>, String> {
        let mut waits = Vec::new();
        let rows = self.query(
            "SELECT provider, math::max(next_eligible_probe_at_ms) AS due FROM downloader_policy_state
                WHERE operation=$operation AND mode='cooldown' GROUP BY provider;",
            json!({"operation":PROVIDER_GATE_OPERATION}),
        )?;
        for row in result_rows(&rows, 0)? {
            let due = row["due"].as_i64().unwrap_or_default();
            if let Some(provider) = row["provider"].as_str().and_then(|name| Provider::parse(name).ok()).filter(|_| due > now) {
                waits.push((provider, due));
            }
        }
        Ok(waits)
    }

    /// Reads the approved record and the source identity's link, probes the record's file
    /// outside every lock, and defers the job when storage cannot be observed.
    fn installed_repair_gate(
        &self, paths: &AppPaths, work: &TrialWork, item_id: &str, now: i64,
    ) -> Result<RepairGate, String> {
        let state = self.query(
            "SELECT VALUE library_item_id FROM ONLY type::record('media_source_identity', string::slice($identity, 1));
             SELECT vv_id, media_path, file_status FROM ONLY type::record('library_item', $item);",
            json!({"identity":format!("~{}", work.identity_id()), "item":item_id}),
        )?;
        let linked = state.first().and_then(Value::as_str);
        let item = state.get(1).cloned().unwrap_or(Value::Null);
        let gate = repair_gate(item_id, linked, &item, |path| self.observe_media_path_fresh(paths, path));
        if matches!(gate, RepairGate::Deferred) {
            let _guard = self.lock_trial_work()?;
            self.query(
                "UPDATE type::record('job', $id) SET trial_wait_until_ms = $until
                    WHERE status = 'queued' AND attempt_no = $attempt RETURN NONE;",
                json!({"id":work.id, "attempt":work.attempt, "until":now.saturating_add(REPAIR_STORAGE_RETRY_MS)}),
            )?;
        }
        Ok(gate)
    }

    pub(crate) fn trial_attempt_running(&self, work: &TrialWork) -> Result<bool, String> {
        let result = self.query(r#"
            SELECT vv_id FROM type::record('job', $id) WHERE status = 'running'
                AND attempt_no = $attempt AND type = $kind AND trial_claim_nonce = $claim_nonce
                AND type::record('trial_worker_ticket', $id).attempt_no = $attempt;
        "#, json!({"id":work.id, "attempt":work.attempt, "kind":work.kind, "claim_nonce":work.claim_nonce}))?;
        Ok(result_rows(&result, 0)?.len() == 1)
    }

    pub fn trial_worker_jobs(&self) -> Result<Value, String> {
        let result = self.query(r#"
            SELECT job_id AS id, target.type AS job_type, target.status AS status, target.track AS track,
                target.target_title AS title, target.error AS error, target.progress AS progress,
                target.attempt_no AS attempt_no, target.media_retry_not_before_ms AS retry_at,
                target.item_id AS item_id, target.trial_discovered AS discovered,
                target.trial_held AS held, target.trial_failure_class AS failure_class,
                target.trial_wait_until_ms AS provider_retry_at, enrolled_at_ms
            FROM (
                SELECT job_id, enrolled_at_ms, type::record('job', job_id).* AS target
                FROM trial_worker_ticket
            )
            ORDER BY enrolled_at_ms DESC, id;
        "#, json!({}))?;
        Ok(json!({"paused":self.trial_worker_is_paused()?, "jobs":result_rows(&result, 0)?}))
    }

    pub(crate) fn trial_worker_is_paused(&self) -> Result<bool, String> {
        let result = self.query(
            "SELECT VALUE value FROM ONLY meta:trial_worker_paused;",
            json!({}),
        )?;
        Ok(result.first().and_then(Value::as_str) == Some("1"))
    }

    pub(crate) fn set_trial_worker_paused(&self, paused: bool) -> Result<(), String> {
        let _guard = self.lock_trial_work()?;
        self.query("UPSERT meta:trial_worker_paused SET key='trial_worker_paused', value=$value RETURN NONE;",
            json!({"value":if paused {"1"} else {"0"}}))?;
        Ok(())
    }

    pub fn cancel_trial_work(&self, id: &str) -> Result<bool, String> {
        let _guard = self.lock_trial_work()?;
        let result = self.query(
            "SELECT vv_id, attempt_no, type, track, params_json FROM type::record('job',$id) WHERE status IN ['queued','running'];",
            json!({"id":id}),
        )?;
        let Some(row) = result_rows(&result, 0)?.first() else {
            return Ok(false);
        };
        let work = TrialWork {
            id: id.into(),
            attempt: row["attempt_no"].as_i64().ok_or("Invalid attempt")?,
            kind: row["type"].as_str().ok_or("Invalid kind")?.into(),
            track: row["track"].as_str().unwrap_or_default().into(),
            params: serde_json::from_str(row["params_json"].as_str().ok_or("Missing parameters")?)
                .map_err(|_| "Invalid worker parameters")?,
            copied_destination: None,
            youtube_session: None,
            youtube_browser: None,
            policy_scope: None,
            legacy_youtube_refresh: None,
            claim_nonce: String::new(),
            policy_canary: false,
            policy_version: 0,
            batch_id: Value::Null,
        };
        let canceled = self.query(r#"
            BEGIN TRANSACTION;
            LET $ticket = type::record('trial_worker_ticket', $id);
            IF $ticket.attempt_no = $attempt {
                LET $changed = UPDATE type::record('job',$id)
                    SET status = 'canceled', finished_at_ms = $now, error = 'Canceled by operator',
                        trial_claim_nonce = NULL
                    WHERE status IN ['queued','running'] AND attempt_no = $attempt RETURN AFTER;
                IF array::len($changed) = 1 {
                    DELETE type::record('job_selected_download',$id) WHERE attempt_no = $attempt RETURN NONE;
                    UPDATE type::record('media_source_identity',string::slice($identity_id, 1))
                        SET active_job_id = NULL, repair_state = 'ready', updated_at_ms = $now
                        WHERE active_job_id = $id RETURN NONE;
                };
            };
            COMMIT TRANSACTION;
            SELECT vv_id FROM type::record('job',$id)
                WHERE status = 'canceled' AND attempt_no = $attempt AND finished_at_ms = $now;
        "#, json!({"id":id,"attempt":work.attempt,"now":now_ms(),"identity_id":format!("~{}", work.identity_id())}))?;
        Ok(result_rows(&canceled, 4)?.len() == 1)
    }

    pub(crate) fn finish_trial_failure(
        &self,
        work: &TrialWork,
        error: &str,
        verified_transient: bool,
    ) -> Result<(), String> {
        let failure = classify_failure(work.provider(), error);
        let policy_outcome = self.provider_policy_outcome(work, ProviderOutcome::of(&failure))?;
        let error = bounded_reason(error);
        let _guard = self.lock_trial_work()?;
        self.query(FINISH, json!({
            "id":work.id, "attempt":work.attempt, "kind":work.kind, "status":"failed",
            "claim_nonce":work.claim_nonce,
            "identity_id":format!("~{}", work.identity_id()), "history_id":format!("{}__{}",work.id,work.attempt),
            "media_service":work.media_identity().0,"media_id":work.media_identity().1, "restore_event":work.restore_event(),
            "replacement_id":work.replacement_id(),
            "history_limit":crate::jobs::JOB_ATTEMPT_HISTORY_LIMIT, "now":now_ms(),
            "verified_transient":verified_transient, "error":error, "item":null,
            "lineage":null, "provenance":null, "image_error":error,
            "archive_key":null, "provider_subscription":null,"video_id":null,
            "image_source_id":work.params["source_subscription_id"],"policy_outcome":policy_outcome,
            "auto_retry":crate::surreal_desktop_auto_retry::stored_retry(work, &failure, work.lane()),
            "image_failure":json!({"class":failure.class,"kind":failure.kind.name(),"attention":failure.attention,
                "waits":failure.kind.refresh_waits_ms()}),
        }))?;
        Ok(())
    }

    pub(crate) fn prepare_trial_success(
        &self,
        work: &TrialWork,
        paths: &AppPaths,
        isolated_base: Option<&Path>,
        path: Option<&Path>,
        note: Option<&str>,
    ) -> Result<Value, String> {
        let now = now_ms();
        let (item, lineage, provenance) = match (work.kind.as_str(), path) {
            (VIDEO, Some(path)) => {
                let canonical = path.canonicalize().map_err(|e| e.to_string())?;
                let instagram = work.track.starts_with("instagram_");
                let valid_extension = path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("mkv")
                        || (instagram && ["jpg", "png", "gif", "webp", "avif"].iter().any(|image| ext.eq_ignore_ascii_case(image)))
                });
                // A rehearsal profile confines publication to the job's isolated folder. The
                // installed desktop (`None`) publishes to saved library folders.
                if isolated_base.is_some_and(|base| !canonical.starts_with(base))
                    || !canonical.is_file()
                    || !valid_extension
                {
                    return Err(
                        "Verified trial output must be an MKV or an Instagram image inside its assigned job folder"
                            .into(),
                    );
                }
                let source_url = work.source_url();
                let subscription = work.params["subscription_id"].as_str();
                let classification = classify_direct_download_execution(source_url, subscription)
                    .ok_or("Completed trial video has no source classification")?;
                let mut item = prepare_media_item(paths, path, "url_direct", source_url, work.params["title"].as_str())
                    .map_err(|e| e.to_string())?;
                item.canonical_service = Some(classification.service.clone());
                item.lineage_service = Some(classification.service.clone());
                item.lineage_origin_kind = Some(classification.origin_kind.clone());
                item.lineage_work_track = Some(classification.work_track.clone());
                let lineage = json!({
                    "item_id":item.id,"source_job_id":work.id,"source_job_attempt_no":work.attempt,
                    "source_batch_id":work.batch_id,
                    "source_subscription_id":subscription,"service":classification.service,
                    "origin_kind":classification.origin_kind,"work_track":classification.work_track,
                    "item_created_at_ms":item.created_at_ms,"recorded_at_ms":now
                });
                let provenance = json!({
                    "item_id":item.id,"provider":work.params["provider"].as_str().unwrap_or("direct_http_v1"),
                    "source_url":source_url,"rights_note":"not_collected","attested_at_ms":now,
                    "created_at_ms":item.created_at_ms
                });
                let id = item.id.clone();
                let mut row = serde_json::to_value(item).map_err(|e| e.to_string())?;
                row.as_object_mut()
                    .ok_or("Invalid prepared library row")?
                    .remove("id");
                row["vv_id"] = json!(id);
                row["origin"] = json!("voxvulgi_download");
                (row, lineage, provenance)
            }
            (IMAGES, None) => (Value::Null, Value::Null, Value::Null),
            _ => return Err("Unexpected trial output for worker kind".into()),
        };
        let subscription = work.params["subscription_id"].as_str();
        let video_id = canonical_media_source(work.source_url())
            .filter(|source| source.service == "youtube").map(|source| source.media_id);
        let archive_key = subscription.zip(video_id.as_deref()).map(|(id, video)| format!("{id}__{video}"));
        Ok(json!({
            "id":work.id,"attempt":work.attempt,"kind":work.kind,"status":"succeeded",
            "claim_nonce":work.claim_nonce,
            "identity_id":format!("~{}", work.identity_id()),"history_id":null,"history_limit":0,"now":now,
            "media_service":work.media_identity().0,"media_id":work.media_identity().1,"restore_event":work.restore_event(),
            "replacement_id":work.replacement_id(),
            "verified_transient":false,"error":note.map(bounded_reason),"item":item,
            "lineage":lineage,"provenance":provenance,
            "archive_key":archive_key,"provider_subscription":subscription,"video_id":video_id,
            "image_source_id":work.params["source_subscription_id"], "image_failure":null, "auto_retry":null,
            "image_error":note.and_then(|note|note.split_once(']').map(|(_, reason)|bounded_reason(reason.trim()))),
            "policy_outcome":self.provider_policy_outcome(work, ProviderOutcome::Success)?,
        }))
    }

    pub(crate) fn provider_policy_outcome(
        &self, work: &TrialWork, outcome: ProviderOutcome,
    ) -> Result<Option<Value>, String> {
        let Some(scope) = &work.policy_scope else { return Ok(None) };
        let refused = match outcome {
            ProviderOutcome::Refused(kind) => Some(kind),
            ProviderOutcome::Success | ProviderOutcome::Failure if !work.policy_canary => return Ok(None),
            ProviderOutcome::Success | ProviderOutcome::Failure => None,
        };
        let result = match outcome {
            ProviderOutcome::Success => "success",
            ProviderOutcome::Failure => "failure",
            ProviderOutcome::Refused(_) => "rate_limited",
        };
        let (base_wait_ms, max_wait_ms) = if scope.provider == Provider::Youtube {
            use crate::youtube_protection::YoutubeCooldownSettings;
            let settings = if outcome == ProviderOutcome::Success {
                YoutubeCooldownSettings::default()
            } else {
                let raw = self.query("SELECT VALUE value FROM ONLY meta:youtube_cooldown_v1;", json!({}))?;
                raw.first().and_then(Value::as_str)
                    .and_then(|value| serde_json::from_str(value).ok()).unwrap_or_default()
            }.normalized();
            (settings.base_wait_ms(), settings.max_wait_ms())
        } else {
            refused.unwrap_or(RetryKind::Blocked).wait_bounds_ms()
        };
        Ok(Some(json!({
            "provider":scope.provider.name(), "fingerprint":format!("~{}", scope.fingerprint),
            "epoch":format!("~{}", scope.epoch), "operation":scope.operation, "result":result,
            "canary":work.policy_canary, "version":work.policy_version, "base_wait_ms":base_wait_ms, "max_wait_ms":max_wait_ms,
            "reason_class":refused.map(RetryKind::name),
            "failure_class":refused.map(|kind| match scope.provider {
                Provider::Youtube => "adaptive_youtube_cooldown",
                _ => kind.name(),
            }), "transition":Uuid::new_v4().to_string(),
        })))
    }

    pub(crate) fn finish_trial_success(&self, prepared: &Value) -> Result<(), String> {
        let new_path = prepared["item"]["media_path"].as_str();
        let _guard = self.lock_trial_work()?;
        // A repair or an authorized redownload moves an existing library record to the new
        // file. Its old path is read before the publication replaces it, so that the cached
        // availability of both paths can be dropped afterwards.
        let previous_paths = match new_path {
            Some(_) => self.query(PUBLICATION_PREVIOUS_PATHS, json!({
                "id": prepared["id"], "replacement_id": prepared["replacement_id"],
            })).ok().and_then(|mut result| result.pop()).unwrap_or(Value::Null),
            None => Value::Null,
        };
        self.query(FINISH, prepared.clone())?;
        // SQLite `import_downloaded_file_with_lineage` did the same after its commit: a preflight
        // result cached in this process for the old or the new path must not outlive the
        // publication. The stored observations are invalidated by the publication itself.
        if let Some(new_path) = new_path {
            crate::library::invalidate_media_path_observation_memory(new_path);
            for old_path in previous_paths.as_array().into_iter().flatten().filter_map(Value::as_str) {
                crate::library::invalidate_media_path_observation_rewrite_memory(old_path, new_path);
            }
        }
        Ok(())
    }
}
