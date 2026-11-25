//! `youtube_queue_identity_reconcile` over the SurrealDB store: the SQLite WP-0283 compaction of
//! the full queued `download_direct_url` set by canonical YouTube identity. A preview never
//! writes. Applying requires the paused queue and no running direct download, writes a verified
//! JSON preimage of the queued set first, and then, under the store writer lock for the whole
//! apply, preserves every queued source context before it cancels the redundant attempts. Job
//! history, library records and media files are never deleted.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::jobs::{
    direct_download_url_from_params_json, YoutubeQueueIdentityBackupReceipt, YoutubeQueueIdentityReconcileCandidate,
    YoutubeQueueIdentityReconcileSummary,
};
use crate::library::{self, canonical_media_source, MediaPathObservation};
use crate::paths::AppPaths;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

use super::association_keys::AssociationKey;
use super::{id_binding, io_failed, projection, refused, rows};

const SCAN_PAGE: usize = 2_000;
const IDENTITY_CHUNK: usize = 2_000;
const WRITE_CHUNK: usize = 250;

/// Queued direct downloads in primary-key order through the `(type, status)` index.
const SCAN_QUEUED: &str = "SELECT id AS cursor, <string> vv_id AS id, created_at_ms, params_json, track
    FROM job WITH INDEX idx_vv_provider_refresh_pending
    WHERE type = 'download_direct_url' AND status = 'queued' AND ($cursor = NULL OR id > $cursor) LIMIT $limit;";

const RUNNING_DIRECT: &str = "RETURN { running: (SELECT count() FROM job WITH INDEX idx_vv_provider_refresh_pending
    WHERE type = 'download_direct_url' AND status = 'running' GROUP ALL)[0].count ?? 0 };";

const IDENTITY_STATES: &str = r#"
SELECT media_id,
    IF active_job_id = NONE OR active_job_id = NULL { NULL } ELSE { <string> active_job_id } AS active_job_id,
    IF library_item_id = NONE OR library_item_id = NULL { NULL } ELSE { <string> library_item_id } AS library_item_id,
    IF library_item_id = NONE OR library_item_id = NULL { NULL }
        ELSE { type::record('library_item', library_item_id).media_path } AS media_path
FROM $media.map(|$bound| type::record('media_source_identity', string::concat('youtube__', string::slice($bound, 1))));
"#;

const SUBSCRIPTION_SOURCES: &str = "SELECT <string> vv_id AS id, source_url, title FROM youtube_subscription;";

/// The SQLite `record_queued_download_source_context_without_library_backfill_conn` for a chunk
/// of distinct `(media, subscription, url)` contexts.
const RECORD_CONTEXTS: &str = r#"
BEGIN TRANSACTION;
LET $text = |$bound| IF $bound = NULL { NULL } ELSE { string::slice($bound, 1) };
LET $id = |$binding| IF $binding = NULL { NULL } ELSE IF $binding.uuid_reference { $binding.bound } ELSE { string::slice($binding.bound, 1) };
FOR $row IN $contexts {
    LET $media_id = string::slice($row.media, 1);
    LET $url = string::slice($row.url, 1);
    LET $canonical = string::slice($row.canonical, 1);
    LET $sub = $id($row.subscription);
    LET $identity = type::record('media_source_identity', string::concat($row.service, '__', $media_id));
    IF $identity.id = NONE {
        CREATE $identity SET service = $row.service, media_id = $media_id, canonical_url = $canonical,
            repair_state = 'ready', created_at_ms = $now, updated_at_ms = $now RETURN NONE;
    } ELSE {
        UPDATE $identity SET canonical_url = $canonical RETURN NONE;
    };
    LET $alias = type::record('media_source_alias', string::concat($row.service, '__', $media_id, '__', $url));
    IF $alias.id = NONE {
        CREATE $alias SET service = $row.service, media_id = $media_id, source_url = $url, created_at_ms = $now RETURN NONE;
    };
    IF $row.new_association {
        LET $association = type::record('media_source_association', crypto::sha256(encoding::json::encode([
            'media_source_association', $row.service, $media_id, $row.origin_kind, IF $sub = NULL { '' } ELSE { <string> $sub }
        ])));
        IF $association.id = NONE {
            CREATE $association SET vv_id = rand::uuid::v4(), service = $row.service, media_id = $media_id,
                origin_kind = $row.origin_kind, source_subscription_id = $sub, source_job_id = $id($row.job),
                created_at_ms = $now RETURN NONE;
        };
    };
    IF $sub != NULL {
        LET $membership = type::record('media_source_membership', string::concat($row.service, '__', $media_id, '__', <string> $sub));
        IF $membership.id = NONE {
            CREATE $membership SET service = $row.service, media_id = $media_id, source_subscription_id = $sub,
                source_kind = $row.source_kind, source_url_snapshot = $text($row.snapshot_url),
                source_title_snapshot = $text($row.snapshot_title), evidence_kind = 'queue_compaction_wp0283',
                created_at_ms = $now, updated_at_ms = $now RETURN NONE;
        };
    };
};
RETURN { recorded: true };
COMMIT TRANSACTION;
"#;

/// Cancels the redundant queued attempts of a chunk of identities and points each identity at its
/// keeper (or clears the claim when the canonical media is present), in one transaction. Sending
/// it again is harmless: only attempts still queued are canceled and the claims are rewritten with
/// the same values.
const COMPACT_IDENTITIES: &str = r#"
BEGIN TRANSACTION;
LET $id = |$binding| IF $binding.uuid_reference { $binding.bound } ELSE { string::slice($binding.bound, 1) };
LET $canceled = UPDATE $cancels.map(|$cancel| type::record('job', $id($cancel.job)))
    SET status = 'canceled', error = $reasons[<string> vv_id], finished_at_ms = $now
    WHERE status = 'queued' RETURN VALUE <string> vv_id;
FOR $entry IN $identities {
    LET $identity = type::record('media_source_identity', string::concat('youtube__', string::slice($entry.media, 1)));
    IF $entry.keeper != NULL {
        UPDATE $identity SET active_job_id = $id($entry.keeper),
            repair_state = IF library_item_id = NONE OR library_item_id = NULL { 'downloading' } ELSE { repair_state },
            updated_at_ms = $now RETURN NONE;
    } ELSE {
        UPDATE $identity SET active_job_id = NULL,
            repair_state = IF library_item_id = NONE OR library_item_id = NULL { repair_state } ELSE { 'ready' },
            updated_at_ms = $now RETURN NONE;
    };
};
RETURN { canceled: $canceled };
COMMIT TRANSACTION;
"#;

/// The planned attempts this operation actually canceled, read back from the store: the cancel
/// reason carries the operation ID, so a chunk that committed before a lost reply still counts.
const CANCELED_BY_OPERATION: &str = r#"
LET $id = |$binding| IF $binding.uuid_reference { $binding.bound } ELSE { string::slice($binding.bound, 1) };
RETURN { canceled: (SELECT VALUE <string> vv_id FROM $jobs.map(|$job| type::record('job', $id($job)))
    WHERE status = 'canceled' AND error = $reasons[<string> vv_id]) };
"#;

#[derive(Deserialize)]
struct ScanRow {
    cursor: String,
    id: String,
    created_at_ms: i64,
    params_json: String,
    track: Option<String>,
}

/// One queued job as the SQLite scan records it, plus its parsed YouTube identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct QueuedRow {
    id: String,
    created_at_ms: i64,
    params_json: String,
    track: Option<String>,
}

#[derive(Clone, Debug)]
struct YoutubeRow {
    id: String,
    created_at_ms: i64,
    source_url: String,
    media_id: String,
    subscription_id: Option<String>,
    source_page_url: Option<String>,
    source_display_name: Option<String>,
}

#[derive(Default)]
struct Scan {
    all_rows: Vec<QueuedRow>,
    youtube_rows: Vec<YoutubeRow>,
    invalid_jobs: usize,
    non_youtube_jobs: usize,
    legacy_track_jobs: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
struct IdentityState {
    media_id: String,
    active_job_id: Option<String>,
    library_item_id: Option<String>,
    media_path: Option<String>,
}

#[derive(Deserialize)]
struct SubscriptionSource {
    id: String,
    source_url: String,
    title: String,
}

#[derive(Serialize, Deserialize)]
struct QueueBackup {
    operation_id: String,
    created_at_ms: i64,
    queue_paused: bool,
    running_direct_jobs: usize,
    queued_direct_jobs: Vec<QueuedRow>,
    identities: Vec<IdentityState>,
}

struct Observation {
    library_item_id: String,
    media_path: String,
    state: MediaPathObservation,
}

/// One canonical identity's compaction: the redundant attempts it cancels, each with its reason,
/// and the keeper its identity row points at.
struct Compaction {
    media_id: String,
    keeper: Option<String>,
    cancels: Vec<(String, String)>,
}

fn compaction_plan(operation_id: &str, scan: &Scan, keepers: &BTreeMap<String, Option<String>>) -> Vec<Compaction> {
    let mut rows_by_media: BTreeMap<&str, Vec<&YoutubeRow>> = BTreeMap::new();
    for row in &scan.youtube_rows {
        rows_by_media.entry(&row.media_id).or_default().push(row);
    }
    keepers.iter().map(|(media_id, keeper)| {
        let label = keeper.as_deref().unwrap_or("present-media");
        let cancels = rows_by_media.get(media_id.as_str()).into_iter().flatten()
            .filter(|row| keeper.as_deref() != Some(row.id.as_str()))
            .map(|row| (row.id.clone(), format!("[{operation_id}] duplicate canonical YouTube identity; keeper={label}")))
            .collect();
        Compaction { media_id: media_id.clone(), keeper: keeper.clone(), cancels }
    }).collect()
}

fn literal(text: &str) -> String {
    format!("~{text}")
}

fn is_playlist_source_url(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.contains("/playlist") || lower.contains("list=")
}

/// The SQLite fresh probe of a canonical media path (active drive alias, bounded probe).
fn observe_fresh(paths: &AppPaths, media_path: &str) -> MediaPathObservation {
    match crate::root_rebind::resolve_active_alias_path(paths, Path::new(media_path), false) {
        Ok(candidate) => library::probe_media_path_read_only(candidate),
        Err(_) => MediaPathObservation::Unreachable,
    }
}

fn classify(page: Vec<ScanRow>, scan: &mut Scan) {
    for row in page {
        if row.track.as_deref().map(str::trim).unwrap_or_default().is_empty() {
            scan.legacy_track_jobs += 1;
        }
        let queued = QueuedRow { id: row.id, created_at_ms: row.created_at_ms, params_json: row.params_json, track: row.track };
        let parsed = direct_download_url_from_params_json(&queued.params_json)
            .and_then(|url| canonical_media_source(&url).map(|source| (url, source)));
        match parsed {
            None => scan.invalid_jobs += 1,
            Some((_, source)) if source.service != "youtube" => scan.non_youtube_jobs += 1,
            Some((source_url, source)) => {
                let params: Value = serde_json::from_str(&queued.params_json).unwrap_or(Value::Null);
                let text = |key: &str| params[key].as_str().map(str::to_owned);
                scan.youtube_rows.push(YoutubeRow {
                    id: queued.id.clone(),
                    created_at_ms: queued.created_at_ms,
                    source_url,
                    media_id: source.media_id,
                    subscription_id: text("subscription_id"),
                    source_page_url: text("source_page_url"),
                    source_display_name: text("source_display_name"),
                });
            }
        }
        scan.all_rows.push(queued);
    }
}

impl SurrealTrial {
    fn archive_admin_scan_queued(&self) -> Result<Scan, String> {
        let mut scan = Scan::default();
        let mut cursor: Option<String> = None;
        loop {
            let page: Vec<ScanRow> = rows(self.query(SCAN_QUEUED, json!({"cursor": cursor, "limit": SCAN_PAGE}))?)?;
            let complete = page.len() < SCAN_PAGE;
            cursor = page.last().map(|row| row.cursor.clone());
            classify(page, &mut scan);
            if complete || cursor.is_none() {
                break;
            }
        }
        scan.all_rows.sort_by(|left, right| left.created_at_ms.cmp(&right.created_at_ms).then_with(|| left.id.cmp(&right.id)));
        scan.youtube_rows.sort_by(|left, right| left.created_at_ms.cmp(&right.created_at_ms).then_with(|| left.id.cmp(&right.id)));
        Ok(scan)
    }

    fn archive_admin_running_direct(&self) -> Result<usize, String> {
        let result: Value = projection(self.query(RUNNING_DIRECT, json!({}))?, "running")?;
        result["running"].as_u64().map(|count| count as usize).ok_or_else(|| "Invalid running download count".into())
    }

    fn archive_admin_identity_states(&self, media_ids: &[&String]) -> Result<HashMap<String, IdentityState>, String> {
        let mut states = HashMap::new();
        for chunk in media_ids.chunks(IDENTITY_CHUNK) {
            let page: Vec<IdentityState> = rows(self.query(IDENTITY_STATES, json!({
                "media": chunk.iter().map(|id| literal(id)).collect::<Vec<_>>(),
            }))?)?;
            states.extend(page.into_iter().map(|state| (state.media_id.clone(), state)));
        }
        Ok(states)
    }

    fn archive_admin_write_queue_backup(
        &self, paths: &AppPaths, operation_id: &str, scan: &Scan, identities: Vec<IdentityState>,
    ) -> Result<YoutubeQueueIdentityBackupReceipt, String> {
        let queue_paused = self.desktop_queue_control()?.paused;
        let running_direct_jobs = self.archive_admin_running_direct()?;
        if !queue_paused || running_direct_jobs != 0 {
            return Err(refused(format!(
                "queue identity backup requires paused queue and zero running direct downloads; paused={queue_paused}, running={running_direct_jobs}"
            )));
        }
        if self.archive_admin_scan_queued()?.all_rows != scan.all_rows {
            return Err(refused("queued direct-download state changed before backup; rerun the preview"));
        }
        let backup = QueueBackup {
            operation_id: operation_id.to_owned(), created_at_ms: now_ms(), queue_paused, running_direct_jobs,
            queued_direct_jobs: scan.all_rows.clone(), identities,
        };
        let backup_dir = paths.queue_identity_backups_dir().join(operation_id);
        std::fs::create_dir_all(&backup_dir).map_err(io_failed)?;
        let backup_path = backup_dir.join("queued_direct_jobs.json");
        let bytes = serde_json::to_vec_pretty(&backup).map_err(|error| error.to_string())?;
        crate::persistence::atomic_write_bytes(&backup_path, &bytes).map_err(io_failed)?;
        let reread = std::fs::read(&backup_path).map_err(io_failed)?;
        let verified: QueueBackup = serde_json::from_slice(&reread)
            .map_err(|_| refused("queue identity backup could not be read back"))?;
        if verified.queued_direct_jobs != scan.all_rows {
            return Err(refused("queue identity backup did not preserve the exact queued preimage"));
        }
        Ok(YoutubeQueueIdentityBackupReceipt {
            path: backup_path.to_string_lossy().to_string(),
            quick_check: "ok".into(),
            sha256: format!("{:x}", Sha256::digest(&reread)),
            file_bytes: reread.len() as u64,
            queued_direct_jobs: verified.queued_direct_jobs.len(),
            running_direct_jobs,
            queue_paused,
        })
    }

    /// `youtube_queue_identity_reconcile`.
    pub fn desktop_youtube_queue_identity_reconcile(
        &self, paths: &AppPaths, dry_run: bool, _after_job_id: Option<&str>, limit: Option<usize>,
    ) -> Result<YoutubeQueueIdentityReconcileSummary, String> {
        let operation_id = format!("youtube-queue-compact-{}", Uuid::new_v4());
        let candidate_limit = limit.unwrap_or(500).clamp(1, 500);
        let queue_paused = self.desktop_queue_control()?.paused;
        let scan = self.archive_admin_scan_queued()?;
        let running_direct_jobs = self.archive_admin_running_direct()?;
        if !dry_run && !queue_paused {
            return Err(refused("queue identity compaction requires the global queue to remain paused"));
        }
        if !dry_run && running_direct_jobs > 0 {
            return Err(refused(format!(
                "queue identity compaction requires zero running direct-download jobs; found {running_direct_jobs}"
            )));
        }
        let mut by_media_id: BTreeMap<String, Vec<&YoutubeRow>> = BTreeMap::new();
        for row in &scan.youtube_rows {
            by_media_id.entry(row.media_id.clone()).or_default().push(row);
        }
        let media_ids: Vec<&String> = by_media_id.keys().collect();
        let identity_states = self.archive_admin_identity_states(&media_ids)?;
        let subscriptions: HashMap<String, SubscriptionSource> = rows::<SubscriptionSource>(
            self.query(SUBSCRIPTION_SOURCES, json!({}))?,
        )?.into_iter().map(|source| (source.id.clone(), source)).collect();
        let mut observations: HashMap<String, Observation> = HashMap::new();
        for media_id in by_media_id.keys() {
            let Some(state) = identity_states.get(media_id) else { continue };
            let (Some(item), Some(path)) = (state.library_item_id.as_ref(), state.media_path.as_ref()) else { continue };
            observations.insert(media_id.clone(), Observation {
                library_item_id: item.clone(), media_path: path.clone(), state: observe_fresh(paths, path),
            });
        }
        let source_url_of = |row: &YoutubeRow| -> String {
            row.subscription_id.as_ref().and_then(|id| subscriptions.get(id)).map(|source| source.source_url.clone())
                .or_else(|| row.source_page_url.clone()).unwrap_or_default()
        };
        let mut keeper_by_media_id: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut summary = YoutubeQueueIdentityReconcileSummary {
            operation_id: operation_id.clone(), dry_run, scanned_queued_jobs: scan.all_rows.len(),
            canonical_youtube_jobs: scan.youtube_rows.len(), canonical_identities: by_media_id.len(),
            duplicate_identities: 0, kept_jobs: 0, would_cancel_jobs: 0, legacy_track_jobs: scan.legacy_track_jobs,
            invalid_jobs: scan.invalid_jobs, non_youtube_jobs: scan.non_youtube_jobs, source_memberships_preserved: 0,
            running_direct_jobs, queue_paused, remaining_duplicate_identities: 0, remaining_present_jobs: 0,
            claim_mismatches: 0, linked_candidate_jobs: 0, present_jobs: 0, missing_jobs: 0, unreachable_jobs: 0,
            slow_jobs: 0, canceled_jobs: 0, has_more: false, next_cursor: None, candidates: Vec::new(), backup: None,
        };
        for (media_id, rows) in &by_media_id {
            if rows.len() > 1 {
                summary.duplicate_identities += 1;
            }
            let observation = observations.get(media_id);
            let keeper = if observation.is_some_and(|value| value.state == MediaPathObservation::Present) {
                None
            } else {
                identity_states.get(media_id).and_then(|state| state.active_job_id.as_ref())
                    .filter(|active| rows.iter().any(|row| row.id == **active)).cloned()
                    .or_else(|| rows.iter().copied().min_by(|left, right| {
                        is_playlist_source_url(&source_url_of(left)).cmp(&is_playlist_source_url(&source_url_of(right)))
                            .then_with(|| right.created_at_ms.cmp(&left.created_at_ms))
                            .then_with(|| left.id.cmp(&right.id))
                    }).map(|row| row.id.clone()))
            };
            summary.would_cancel_jobs += rows.iter().filter(|row| keeper.as_deref() != Some(row.id.as_str())).count();
            keeper_by_media_id.insert(media_id.clone(), keeper);
            for row in rows {
                let Some(observation) = observation else { continue };
                summary.linked_candidate_jobs += 1;
                let storage_state = match observation.state {
                    MediaPathObservation::Present => { summary.present_jobs += 1; "present" }
                    MediaPathObservation::Missing => { summary.missing_jobs += 1; "missing" }
                    MediaPathObservation::Unreachable => { summary.unreachable_jobs += 1; "storage_unreachable" }
                    MediaPathObservation::Slow => { summary.slow_jobs += 1; "storage_slow" }
                };
                if summary.candidates.len() < candidate_limit {
                    summary.candidates.push(YoutubeQueueIdentityReconcileCandidate {
                        job_id: row.id.clone(), source_url: row.source_url.clone(), media_id: row.media_id.clone(),
                        library_item_id: observation.library_item_id.clone(), media_path: observation.media_path.clone(),
                        storage_state: storage_state.to_owned(),
                    });
                }
            }
        }
        summary.kept_jobs = keeper_by_media_id.values().filter(|keeper| keeper.is_some()).count();
        summary.source_memberships_preserved = scan.youtube_rows.iter()
            .filter_map(|row| row.subscription_id.as_ref().map(|sub| (row.media_id.clone(), sub.clone())))
            .collect::<HashSet<_>>().len();
        if dry_run {
            return Ok(summary);
        }

        summary.backup = Some(self.archive_admin_write_queue_backup(
            paths, &operation_id, &scan, identity_states.values().cloned().collect(),
        )?);
        for (media_id, expected) in &observations {
            if observe_fresh(paths, &expected.media_path) != expected.state {
                return Err(refused(format!(
                    "canonical media path state changed after backup for YouTube identity {media_id}; rerun the preview"
                )));
            }
        }
        let mut associations = self.archive_admin_association_keys()?;
        let plan = compaction_plan(&operation_id, &scan, &keeper_by_media_id);
        let compaction = {
            let _writer = self.lock_trial_work()?;
            if !self.desktop_queue_control()?.paused {
                return Err(refused("global queue pause changed during identity compaction"));
            }
            if self.archive_admin_scan_queued()?.all_rows != scan.all_rows {
                return Err(refused("queued direct-download state changed during identity compaction; rerun the preview"));
            }
            if self.archive_admin_running_direct()? > 0 {
                return Err(refused("a direct-download job started during identity compaction"));
            }
            let current = self.archive_admin_identity_states(&media_ids)?;
            for (media_id, observation) in &observations {
                let Some(state) = current.get(media_id) else {
                    return Err(refused(format!("canonical identity disappeared during compaction: {media_id}")));
                };
                if state.library_item_id.as_deref() != Some(observation.library_item_id.as_str())
                    || state.media_path.as_deref() != Some(observation.media_path.as_str())
                {
                    return Err(refused(format!("canonical media path changed during compaction: {media_id}")));
                }
            }
            self.archive_admin_record_queue_contexts(&scan, &subscriptions, &mut associations)?;
            self.archive_admin_compact_identities(&plan)
        };
        // A chunk can fail after earlier chunks committed: the cookie removal, rollup refresh and
        // trace still run for every attempt the store shows this operation canceled, and only then
        // is the compaction error returned.
        let canceled_job_ids = match self.archive_admin_canceled_by(&plan) {
            Ok(ids) => ids,
            Err(error) => return Err(match compaction {
                Err(failed) => format!("{failed}; the attempts it canceled could not be read back: {error}"),
                Ok(()) => error,
            }),
        };
        summary.canceled_jobs = canceled_job_ids.len();
        for job_id in &canceled_job_ids {
            crate::jobs::remove_job_cookie_secret(paths, job_id);
        }
        let touched: HashSet<String> = scan.youtube_rows.iter()
            .filter(|row| canceled_job_ids.contains(&row.id))
            .filter_map(|row| row.subscription_id.clone()).collect();
        let _ = self.archive_admin_refresh_activity_rollups(Some(&touched));
        let level = if compaction.is_err() { "warn" } else { "info" };
        crate::diagnostics::emit_trace_event(paths, "youtube_queue_identity_compacted", level, json!({
            "operation_id": summary.operation_id, "scanned_queued_jobs": summary.scanned_queued_jobs,
            "canonical_youtube_jobs": summary.canonical_youtube_jobs, "canonical_identities": summary.canonical_identities,
            "duplicate_identities": summary.duplicate_identities, "kept_jobs": summary.kept_jobs,
            "canceled_jobs": summary.canceled_jobs, "present_jobs": summary.present_jobs,
            "missing_jobs": summary.missing_jobs, "unreachable_jobs": summary.unreachable_jobs,
            "slow_jobs": summary.slow_jobs, "source_memberships_preserved": summary.source_memberships_preserved,
            "compaction_error": compaction.as_ref().err(),
        }));
        compaction?;
        let audit = self.archive_admin_scan_queued()?;
        let mut groups: BTreeMap<String, Vec<&YoutubeRow>> = BTreeMap::new();
        for row in &audit.youtube_rows {
            groups.entry(row.media_id.clone()).or_default().push(row);
        }
        summary.remaining_duplicate_identities = groups.values().filter(|rows| rows.len() > 1).count();
        let audit_ids: Vec<&String> = groups.keys().collect();
        let audit_states = self.archive_admin_identity_states(&audit_ids)?;
        for (media_id, rows) in &groups {
            let state = audit_states.get(media_id);
            if state.and_then(|value| value.active_job_id.as_deref()) != rows.first().map(|row| row.id.as_str()) {
                summary.claim_mismatches += 1;
            }
            if let Some(path) = state.and_then(|value| value.media_path.as_deref()) {
                if observe_fresh(paths, path) == MediaPathObservation::Present {
                    summary.remaining_present_jobs += rows.len();
                }
            }
        }
        if summary.remaining_duplicate_identities > 0 || summary.remaining_present_jobs > 0 || summary.claim_mismatches > 0 {
            return Err(refused(format!(
                "queue identity post-audit failed: duplicate_identities={}, present_jobs={}, claim_mismatches={}",
                summary.remaining_duplicate_identities, summary.remaining_present_jobs, summary.claim_mismatches
            )));
        }
        Ok(summary)
    }

    fn archive_admin_record_queue_contexts(
        &self, scan: &Scan, subscriptions: &HashMap<String, SubscriptionSource>, associations: &mut HashSet<AssociationKey>,
    ) -> Result<(), String> {
        let mut preserved = HashSet::new();
        let mut contexts = Vec::new();
        for row in &scan.youtube_rows {
            if !preserved.insert((row.media_id.clone(), row.subscription_id.clone(), row.source_url.clone())) {
                continue;
            }
            let Some(source) = canonical_media_source(&row.source_url) else {
                return Err(refused("download URL has no canonical media identity"));
            };
            let subscription = row.subscription_id.as_deref().map(str::trim).filter(|id| !id.is_empty());
            let origin_kind = if row.subscription_id.is_some() { "subscription" } else { "single" };
            let key = (source.service.clone(), source.media_id.clone(), origin_kind.to_owned(),
                row.subscription_id.clone().unwrap_or_default());
            let new_association = associations.insert(key);
            let snapshot = subscription.and_then(|id| subscriptions.get(id));
            let snapshot_url = snapshot.map(|sub| sub.source_url.clone())
                .or_else(|| row.source_page_url.as_deref().map(str::trim).filter(|url| !url.is_empty()).map(str::to_owned))
                .unwrap_or_else(|| row.source_url.clone());
            let snapshot_title = snapshot.map(|sub| sub.title.clone())
                .or_else(|| row.source_display_name.as_deref().map(str::trim).filter(|title| !title.is_empty()).map(str::to_owned))
                .unwrap_or_else(|| subscription.unwrap_or_default().to_owned());
            contexts.push(json!({
                "service": source.service, "media": literal(&source.media_id), "url": literal(row.source_url.trim()),
                "canonical": literal(&source.canonical_url), "origin_kind": origin_kind,
                "subscription": subscription.map(id_binding), "job": id_binding(&row.id),
                "new_association": new_association,
                "source_kind": library::source_membership_kind(&snapshot_url, &source),
                "snapshot_url": literal(&snapshot_url), "snapshot_title": literal(&snapshot_title),
            }));
        }
        for chunk in contexts.chunks(WRITE_CHUNK) {
            let outcome: Value = projection(
                self.archive_admin_query_idempotent(RECORD_CONTEXTS, json!({"contexts": chunk, "now": now_ms()}))?, "recorded",
            )?;
            if outcome["recorded"] != true {
                return Err("SurrealDB did not confirm the queued source contexts".into());
            }
        }
        Ok(())
    }

    fn archive_admin_compact_identities(&self, plan: &[Compaction]) -> Result<(), String> {
        let finished_at_ms = now_ms();
        for chunk in plan.chunks(WRITE_CHUNK) {
            let mut cancels = Vec::new();
            let mut reasons = serde_json::Map::new();
            let mut identities = Vec::new();
            for entry in chunk {
                for (job, reason) in &entry.cancels {
                    cancels.push(json!({"job": id_binding(job)}));
                    reasons.insert(job.clone(), json!(reason));
                }
                identities.push(json!({"media": literal(&entry.media_id), "keeper": entry.keeper.as_deref().map(id_binding)}));
            }
            let outcome: Value = projection(self.archive_admin_query_idempotent(COMPACT_IDENTITIES, json!({
                "cancels": cancels, "reasons": reasons, "identities": identities, "now": finished_at_ms,
            }))?, "canceled")?;
            if !outcome["canceled"].is_array() {
                return Err("SurrealDB did not confirm the canceled attempts".into());
            }
        }
        Ok(())
    }

    /// Every planned attempt the store shows canceled by this operation.
    fn archive_admin_canceled_by(&self, plan: &[Compaction]) -> Result<Vec<String>, String> {
        let cancels: Vec<&(String, String)> = plan.iter().flat_map(|entry| &entry.cancels).collect();
        let mut canceled = Vec::new();
        for chunk in cancels.chunks(IDENTITY_CHUNK) {
            let jobs: Vec<Value> = chunk.iter().map(|(job, _)| id_binding(job)).collect();
            let reasons: serde_json::Map<String, Value> = chunk.iter().map(|(job, reason)| (job.clone(), json!(reason))).collect();
            let outcome: Value = projection(self.archive_admin_query_idempotent(
                CANCELED_BY_OPERATION, json!({"jobs": jobs, "reasons": reasons}),
            )?, "canceled")?;
            let ids: Vec<String> = serde_json::from_value(outcome["canceled"].clone())
                .map_err(|_| "SurrealDB did not return the canceled attempts")?;
            canceled.extend(ids);
        }
        Ok(canceled)
    }
}

/// The statements sent through `archive_admin_query_idempotent` are idempotent, so one cut off by
/// the client timeout (before or while its reply is read; during a storage stall the server may
/// still commit it) or by a write conflict is sent again.
fn retryable(error: &str) -> bool {
    error.contains("timeout") || error.contains("conflicted") || error == "Could not read the SurrealDB response"
}

impl SurrealTrial {
    pub(super) fn archive_admin_query_idempotent(&self, sql: &str, params: Value) -> Result<Vec<Value>, String> {
        let mut attempt = 0;
        loop {
            match self.query(sql, params.clone()) {
                Err(error) if retryable(&error) && attempt < 4 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_secs(2 * attempt));
                }
                result => return result,
            }
        }
    }
}
