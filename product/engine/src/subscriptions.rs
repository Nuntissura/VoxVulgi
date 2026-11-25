use crate::paths::AppPaths;
use crate::{jobs, library, persistence, EngineError, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use url::Url;
use uuid::Uuid;

use crate::fourkvdp_reader::Legacy4kvdpStateDb;

#[cfg(not(feature = "surreal_only"))]
#[path = "subscriptions_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

pub(crate) const EXPORT_SCHEMA_VERSION: u32 = 2;
pub(crate) const MIN_SUPPORTED_EXPORT_SCHEMA_VERSION: u32 = 1;
const DEFAULT_SUBSCRIPTION_MAP: &str = "subscription";
pub const YOUTUBE_SUBSCRIPTION_STATUS_NORMAL: &str = "normal";
pub const YOUTUBE_SUBSCRIPTION_STATUS_UNAVAILABLE: &str = "unavailable";
pub const YOUTUBE_SUBSCRIPTION_STATUS_DELETED: &str = "deleted";
pub const YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_OPERATOR: &str = "operator";
pub const YOUTUBE_SUBSCRIPTION_STATUS_ACTOR_ASSISTANT: &str = "assistant";
// WP-0255: operator does not expect uploads frequently per subscription; default a new
// subscription to a 12-hour refresh (was 60 min). UI edits this in hours. Storage stays
// minutes; existing rows keep their stored value. MIN 5 min / MAX 7 days unchanged.
pub(crate) const DEFAULT_REFRESH_INTERVAL_MINUTES: i64 = 720;
const MIN_REFRESH_INTERVAL_MINUTES: i64 = 5;
const MAX_REFRESH_INTERVAL_MINUTES: i64 = 10080;
pub(crate) const FOURKVDP_SUBSCRIPTIONS_JSON_FILENAME: &str = "subscriptions.json";
pub(crate) const FOURKVDP_SUBSCRIPTION_ENTRIES_CSV_FILENAME: &str = "subscription_entries.csv";
pub(crate) const YT_DLP_ARCHIVE_FILENAME: &str = "voxvulgi_youtube_archive.txt";
const YT_DLP_ARCHIVE_MERGE_JOURNAL_FILENAME: &str = "voxvulgi_youtube_archive.merge-journal";
const YOUTUBE_ARCHIVE_JOURNAL_REPLAY_LIMIT: usize = 128;
const YOUTUBE_ARCHIVE_CARRIER_CLEANUP_RETRY_LIMIT: usize = 16;
const YOUTUBE_ARCHIVE_CARRIER_CLEANUP_ERROR_PREFIX: &str = "archive carrier cleanup:";
static YOUTUBE_ARCHIVE_MUTATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[cfg(test)]
type ArchiveSnapshotTestHook = std::sync::Arc<dyn Fn(&AppPaths) + Send + Sync>;
#[cfg(test)]
static ARCHIVE_SNAPSHOT_TEST_HOOK: OnceLock<Mutex<Option<ArchiveSnapshotTestHook>>> =
    OnceLock::new();

#[cfg(test)]
fn run_archive_snapshot_test_hook(paths: &AppPaths) {
    let hook = ARCHIVE_SNAPSHOT_TEST_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(hook) = hook {
        hook(paths);
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ArchiveCarrierCleanupReport {
    removed: usize,
    failed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct YoutubeArchiveMergeCarrier {
    schema_version: u32,
    intent_id: String,
}

#[derive(Debug, Clone)]
struct YoutubeArchiveMergeIntent {
    intent_id: String,
    subscription_id: String,
    target_archive_path: String,
    source_archive_sha256: String,
    intended_archive_sha256: String,
    intended_video_ids: Vec<String>,
    phase: String,
}

#[derive(Debug, Clone)]
struct YoutubeArchiveMergeIntentRow {
    intent_id: String,
    subscription_id: String,
    target_archive_path: String,
    source_archive_sha256: String,
    intended_archive_sha256: String,
    intended_video_ids_json: String,
    phase: String,
}
const DEFAULT_LEGACY_ANALYSIS_MAX_DEPTH: usize = 4;
const DEFAULT_LEGACY_ANALYSIS_MAX_FILES: usize = 2500;
pub(crate) const DEFAULT_LEGACY_IMPORT_MAX_DEPTH: usize = 8;
pub(crate) const DEFAULT_LEGACY_IMPORT_MAX_FILES: usize = 25000;
pub(crate) const MAX_LEGACY_ANALYSIS_MAX_DEPTH: usize = 16;
pub(crate) const MAX_LEGACY_ANALYSIS_MAX_FILES: usize = 100000;
const LEGACY_CONTAINER_HINT_SCAN_DIR_LIMIT: usize = 120;
const LEGACY_SAMPLE_NAME_LIMIT: usize = 24;
// WP-0259: operator treats 4K Video Downloader-imported and new subscriptions identically and
// wants no "legacy" wording in the app. Neutral display names for the groups an import creates
// (identifiers kept internal). Existing "Legacy 4KVDP*" groups are renamed in place by db v19.
pub(crate) const LEGACY_4KVDP_GROUP_ALL: &str = "Imported";
pub(crate) const LEGACY_4KVDP_GROUP_SUBSCRIPTIONS: &str = "Imported subscriptions";
pub(crate) const LEGACY_4KVDP_GROUP_PLAYLISTS: &str = "Imported playlists";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionRow {
    pub id: String,
    pub title: String,
    pub source_url: String,
    pub folder_map: String,
    pub output_dir_override: Option<String>,
    pub library_id: Option<String>,
    pub use_browser_cookies: bool,
    pub browser_cookie_source: Option<String>,
    pub auth_session_configured: bool,
    pub active: bool,
    #[serde(default = "default_youtube_subscription_source_status")]
    pub source_status: String,
    #[serde(default)]
    pub source_status_changed_at_ms: Option<i64>,
    #[serde(default)]
    pub source_status_change_source: Option<String>,
    pub preset_id: Option<String>,
    pub refresh_interval_minutes: i64,
    pub last_queued_at_ms: Option<i64>,
    pub last_error_at_ms: Option<i64>,
    // WP-0264: failure-state telegraphing. Raw (truncated ~500 chars) error text from the last
    // failed refresh, so the FE `classifyFailure` can derive a state + required action without a
    // per-poll join to the job. Cleared (NULL) on a successful refresh. Additive schema v21.
    #[serde(default)]
    pub last_error_message: Option<String>,
    pub consecutive_failures: i64,
    pub next_allowed_refresh_at_ms: Option<i64>,
    // WP-0322 B3: derived (not stored) next scheduled refresh time, so the UI can show "next
    // automatic try" without recomputing the due/backoff formula itself. See
    // `compute_next_check_at_ms` for the exact formula. `None` means the subscription is due for
    // a refresh as soon as the runner next scans it (already past due and not backed off).
    #[serde(default)]
    pub next_check_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    // WP-0255: honest per-subscription progress (additive schema v18). Written by the
    // refresh job on completion; only `archive` downloaded count comes from the fs side
    // channel (archive_stats), the rest live on the row.
    #[serde(default)]
    pub last_checked_at_ms: Option<i64>,
    #[serde(default)]
    pub upstream_total: Option<i64>,
    #[serde(default)]
    pub last_new_found: Option<i64>,
    #[serde(default)]
    pub last_refresh_queued: Option<i64>,
    #[serde(default)]
    pub group_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YoutubeSubscriptionSubscribeDisposition {
    Created,
    AlreadyKnown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionSubscribeResult {
    pub subscription: YoutubeSubscriptionRow,
    pub disposition: YoutubeSubscriptionSubscribeDisposition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionUpsert {
    pub id: Option<String>,
    pub title: String,
    pub source_url: String,
    pub folder_map: Option<String>,
    pub output_dir_override: Option<String>,
    #[serde(default)]
    pub library_id: Option<String>,
    pub use_browser_cookies: bool,
    #[serde(default)]
    pub browser_cookie_source: Option<String>,
    #[serde(default)]
    pub auth_session_input: Option<String>,
    #[serde(default)]
    pub clear_auth_session: bool,
    pub active: bool,
    pub preset_id: Option<String>,
    #[serde(default)]
    pub group_ids: Vec<String>,
    pub refresh_interval_minutes: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionStatusChangeReceipt {
    pub subscription: YoutubeSubscriptionRow,
    pub canceled_refresh_jobs: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionOutputPreviewRequest {
    pub title: String,
    pub source_url: String,
    pub folder_map: Option<String>,
    pub output_dir_override: Option<String>,
    #[serde(default)]
    pub library_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionOutputPreview {
    pub path: String,
    pub exists: bool,
    pub uses_output_override: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionGroupRow {
    pub id: String,
    pub name: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionGroupUpsert {
    pub id: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionArchiveSeedSummary {
    pub scanned_dir: String,
    pub archive_files_updated: usize,
    pub inferred_ids: usize,
    pub appended_ids: usize,
    pub skipped_existing_ids: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExistingDownloadsImportSummary {
    pub scanned_dir: String,
    pub discovered_media_files: usize,
    pub imported_items: usize,
    pub skipped_existing_items: usize,
    pub failures: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyArchiveContainerHint {
    pub relative_path: String,
    pub media_file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyArchiveManagedContainerHint {
    pub container_kind: String,
    pub relative_path: String,
    pub title: String,
    pub source_url: String,
    pub matched_root_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyArchiveAnalysisSummary {
    pub root_path: String,
    pub install_path: Option<String>,
    pub install_path_exists: bool,
    pub legacy_state_db_path: Option<String>,
    pub legacy_state_db_exists: bool,
    pub media_file_count: usize,
    pub detected_4kvdp_install: bool,
    pub detected_4kvdp_subscriptions_json: bool,
    pub detected_4kvdp_subscription_entries_csv: bool,
    pub detected_channel_dirs: usize,
    pub detected_playlist_dirs: usize,
    pub top_level_dir_count: usize,
    pub top_level_file_count: usize,
    pub managed_container_count: usize,
    pub managed_subscription_count: usize,
    pub managed_playlist_count: usize,
    pub matched_managed_dirs: usize,
    pub unmatched_top_level_dirs: usize,
    pub scan_max_depth: usize,
    pub scan_max_files: usize,
    pub local_report_path: String,
    pub warnings: Vec<String>,
    pub container_hints: Vec<LegacyArchiveContainerHint>,
    pub managed_container_hints: Vec<LegacyArchiveManagedContainerHint>,
    pub sample_unmatched_dirs: Vec<String>,
    pub sample_top_level_files: Vec<String>,
    pub sample_media_paths: Vec<String>,
    pub recommendations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionsExportSummary {
    pub out_path: String,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionsImportSummary {
    pub total_in_file: usize,
    pub inserted: usize,
    pub updated: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionsImport4kvdpSummary {
    pub total_in_subscriptions_json: usize,
    pub imported_subscriptions: usize,
    pub inserted: usize,
    pub updated: usize,
    pub skipped_non_youtube: usize,
    pub archive_seeded_subscriptions: usize,
    pub archive_seeded_entries: usize,
    pub archive_skipped_entries: usize,
    pub archive_seed_failures: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionsImport4kvdpStateSummary {
    pub sqlite_path: String,
    pub total_in_legacy_state: usize,
    pub imported_sources: usize,
    pub imported_subscription_sources: usize,
    pub imported_playlist_sources: usize,
    pub inserted: usize,
    pub updated: usize,
    pub skipped_non_youtube: usize,
    pub mapped_to_selected_root: usize,
    pub retained_existing_legacy_dir: usize,
    pub missing_target_dirs: usize,
    pub archive_seeded_subscriptions: usize,
    pub archive_seeded_entries: usize,
    pub archive_skipped_entries: usize,
    pub archive_seed_failures: usize,
    pub identity_scanned_items: usize,
    pub identity_exact_items: usize,
    pub identity_ambiguous_items: usize,
    pub identity_unresolved_items: usize,
    pub identity_conflict_items: usize,
    pub source_memberships_added: usize,
    pub group_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct YoutubeImportedIdentityEnrichmentSummary {
    pub sqlite_path: String,
    pub dry_run: bool,
    pub source_schema_supported: bool,
    pub source_download_evidence_rows: usize,
    pub complete: bool,
    pub next_cursor: Option<String>,
    pub scanned_items: usize,
    pub exact_items: usize,
    pub ambiguous_items: usize,
    pub unresolved_items: usize,
    pub conflict_items: usize,
    pub already_linked_items: usize,
    pub evidence_rows_written: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct YoutubeSubscriptionsExportFile {
    pub(crate) schema_version: u32,
    pub(crate) exported_at_ms: i64,
    pub(crate) app: String,
    pub(crate) subscriptions: Vec<YoutubeSubscriptionsExportEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct YoutubeSubscriptionsExportEntry {
    pub(crate) title: String,
    pub(crate) source_url: String,
    pub(crate) folder_map: Option<String>,
    pub(crate) output_dir_override: Option<String>,
    pub(crate) use_browser_cookies: bool,
    #[serde(default)]
    pub(crate) browser_cookie_source: Option<String>,
    pub(crate) active: bool,
    #[serde(default = "default_youtube_subscription_source_status")]
    pub(crate) source_status: String,
    #[serde(default)]
    pub(crate) preset_id: Option<String>,
    #[serde(default)]
    pub(crate) group_ids: Vec<String>,
    #[serde(default)]
    pub(crate) refresh_interval_minutes: Option<i64>,
}

fn finish_saved_youtube_subscription(
    paths: &AppPaths,
    normalized: NormalizedSubscriptionInput,
    mut row: YoutubeSubscriptionRow,
) -> Result<YoutubeSubscriptionRow> {
    sync_auth_session_secret(
        paths,
        row.id.as_str(),
        normalized.auth_session_input.as_deref(),
        normalized.clear_auth_session,
    )?;
    row.group_ids = normalized.group_ids;
    row.auth_session_configured = youtube_subscription_has_auth_session(paths, &row.id);
    Ok(row)
}

fn is_subscription_due(sub: &YoutubeSubscriptionRow, now_ms_value: i64) -> bool {
    let Some(last_queued) = sub.last_queued_at_ms else {
        return true;
    };
    let interval_ms = sub
        .refresh_interval_minutes
        .max(1)
        .saturating_mul(60)
        .saturating_mul(1000);
    now_ms_value.saturating_sub(last_queued) >= interval_ms
}

fn is_subscription_backoff_ready(sub: &YoutubeSubscriptionRow, now_ms_value: i64) -> bool {
    match sub.next_allowed_refresh_at_ms {
        Some(next_allowed) => now_ms_value >= next_allowed,
        None => true,
    }
}

/// WP-0322 B3: `next_check_at_ms` formula, mirroring the same two gates `is_subscription_due`/
/// `is_subscription_backoff_ready` apply at dispatch time:
/// - `due_at_ms` = `last_queued_at_ms + refresh_interval_minutes` (minutes clamped to >=1, same
///   as `is_subscription_due`), or `None` when the subscription has never been queued (due
///   immediately).
/// - `backoff_at_ms` = `next_allowed_refresh_at_ms` (the exponential-backoff timestamp written by
///   `record_subscription_refresh_failure_with_error`), or `None` when not backed off.
/// - `next_check_at_ms` = the later of the two present timestamps; `None` (due now) only when
///   both are `None`.
pub(crate) fn compute_next_check_at_ms(
    last_queued_at_ms: Option<i64>,
    refresh_interval_minutes: i64,
    next_allowed_refresh_at_ms: Option<i64>,
) -> Option<i64> {
    let interval_ms = refresh_interval_minutes
        .max(1)
        .saturating_mul(60)
        .saturating_mul(1000);
    let due_at_ms = last_queued_at_ms.map(|last_queued| last_queued.saturating_add(interval_ms));
    match (due_at_ms, next_allowed_refresh_at_ms) {
        (None, None) => None,
        (Some(due), None) => Some(due),
        (None, Some(backoff)) => Some(backoff),
        (Some(due), Some(backoff)) => Some(due.max(backoff)),
    }
}

// WP-0264: max stored length for the raw error text. ~500 chars is enough for the FE
// `classifyFailure` to match the decisive HTTP status / phrase, while bounding the row size
// (yt-dlp tracebacks can be multi-KB). Truncation is on a char boundary, not a byte boundary.
const MAX_LAST_ERROR_MESSAGE_CHARS: usize = 500;

fn truncate_error_message(error_message: Option<&str>) -> Option<String> {
    error_message.map(|raw| {
        if raw.chars().count() > MAX_LAST_ERROR_MESSAGE_CHARS {
            raw.chars().take(MAX_LAST_ERROR_MESSAGE_CHARS).collect()
        } else {
            raw.to_string()
        }
    })
}

fn is_confirmed_http_404_refresh_error(error_message: Option<&str>) -> bool {
    let Some(raw) = error_message else {
        return false;
    };
    let lower = raw.to_ascii_lowercase();
    lower.contains("http error 404")
        || lower.contains("http response error 404")
        || lower.contains("404: not found")
        || lower.contains("status code 404")
        || lower.contains("status=404")
        || lower.contains("status: 404")
}

pub fn analyze_legacy_archive_root(
    paths: &AppPaths,
    scan_dir: &Path,
    install_path: Option<&Path>,
    max_depth: Option<usize>,
    max_files: Option<usize>,
) -> Result<LegacyArchiveAnalysisSummary> {
    let scan_dir = scan_dir
        .canonicalize()
        .unwrap_or_else(|_| scan_dir.to_path_buf());
    if !scan_dir.exists() || !scan_dir.is_dir() {
        return Err(EngineError::InstallFailed(format!(
            "scan folder not found: {}",
            scan_dir.to_string_lossy()
        )));
    }

    let scan_max_depth = normalize_legacy_scan_limit(
        max_depth,
        DEFAULT_LEGACY_ANALYSIS_MAX_DEPTH,
        MAX_LEGACY_ANALYSIS_MAX_DEPTH,
    );
    let scan_max_files = normalize_legacy_scan_limit(
        max_files,
        DEFAULT_LEGACY_ANALYSIS_MAX_FILES,
        MAX_LEGACY_ANALYSIS_MAX_FILES,
    );
    let media_files = collect_media_files(&scan_dir, scan_max_depth, scan_max_files);
    let sample_media_paths = media_files
        .iter()
        .take(8)
        .map(|path| path.to_string_lossy().to_string())
        .collect::<Vec<_>>();

    let mut container_counts: Vec<LegacyArchiveContainerHint> = Vec::new();
    let mut managed_container_hints: Vec<LegacyArchiveManagedContainerHint> = Vec::new();
    let mut detected_channel_dirs = 0_usize;
    let mut detected_playlist_dirs = 0_usize;
    let mut detected_4kvdp_install = false;
    let mut warnings: Vec<String> = Vec::new();
    let normalized_install_path = normalize_optional_existing_path(install_path);
    let install_path_exists = normalized_install_path
        .as_ref()
        .map(|path| path.exists())
        .unwrap_or(false);
    let legacy_state_db_path = detect_legacy_4kvdp_state_db_path();
    let legacy_state_db_exists = legacy_state_db_path
        .as_ref()
        .map(|path| path.is_file())
        .unwrap_or(false);
    let mut legacy_state_rows: Vec<Legacy4kvdpStateRow> = Vec::new();
    if let Some(path) = legacy_state_db_path.as_ref() {
        match Legacy4kvdpStateDb::open(path).and_then(|legacy| legacy.state_rows())
        {
            Ok(rows) => {
                legacy_state_rows = rows;
                if !legacy_state_rows.is_empty() {
                    detected_4kvdp_install = true;
                }
            }
            Err(err) => warnings.push(format!(
                "Detected a 4KVDP app-state database but could not read it cleanly: {err}"
            )),
        }
    }

    let mut top_level_dirs: Vec<(String, PathBuf)> = Vec::new();
    let mut top_level_dir_name_map: HashMap<String, PathBuf> = HashMap::new();
    let mut sample_top_level_files: Vec<String> = Vec::new();
    let mut top_level_file_count = 0_usize;

    let entries = std::fs::read_dir(&scan_dir)?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_file() {
            top_level_file_count = top_level_file_count.saturating_add(1);
            if sample_top_level_files.len() < LEGACY_SAMPLE_NAME_LIMIT {
                sample_top_level_files.push(
                    path.file_name()
                        .and_then(|value| value.to_str())
                        .unwrap_or_default()
                        .to_string(),
                );
            }
            continue;
        }
        if !file_type.is_dir() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_string();
        let lowered = name.to_ascii_lowercase();
        if lowered.contains("4k") && lowered.contains("video") {
            detected_4kvdp_install = true;
        }
        if lowered.contains("playlist")
            || lowered.starts_with("pl")
            || lowered.contains(" watch later")
        {
            detected_playlist_dirs = detected_playlist_dirs.saturating_add(1);
        }
        if lowered.contains("channel")
            || lowered.starts_with('@')
            || lowered.starts_with("uc")
            || lowered.contains("subscription")
        {
            detected_channel_dirs = detected_channel_dirs.saturating_add(1);
        }
        let key = legacy_name_key(&name);
        top_level_dir_name_map
            .entry(key)
            .or_insert_with(|| path.clone());
        top_level_dirs.push((name, path));
    }

    let mut managed_container_count = 0_usize;
    let mut managed_subscription_count = 0_usize;
    let mut managed_playlist_count = 0_usize;
    let mut matched_managed_dirs = 0_usize;
    let mut managed_name_keys: HashSet<String> = HashSet::new();
    let mut matched_name_keys: HashSet<String> = HashSet::new();
    for row in legacy_state_rows.iter() {
        let service = row.service_name.trim().to_ascii_lowercase();
        let url = row.source_url.trim();
        if service != "youtube" || url.is_empty() {
            continue;
        }
        managed_container_count = managed_container_count.saturating_add(1);
        let kind = classify_legacy_4kvdp_kind(row.container_type, url);
        match kind {
            Legacy4kvdpContainerKind::Subscription => {
                managed_subscription_count = managed_subscription_count.saturating_add(1)
            }
            Legacy4kvdpContainerKind::Playlist => {
                managed_playlist_count = managed_playlist_count.saturating_add(1)
            }
        }

        let Some(base_name) = fourkvd_basename(&row.dirname) else {
            continue;
        };
        let key = legacy_name_key(&base_name);
        managed_name_keys.insert(key.clone());
        let matched_root_path = top_level_dir_name_map.get(&key).cloned();
        if matched_root_path.is_some() && matched_name_keys.insert(key) {
            matched_managed_dirs = matched_managed_dirs.saturating_add(1);
        }
        if managed_container_hints.len() < LEGACY_SAMPLE_NAME_LIMIT {
            managed_container_hints.push(LegacyArchiveManagedContainerHint {
                container_kind: kind.as_str().to_string(),
                relative_path: base_name.clone(),
                title: if row.title.trim().is_empty() {
                    base_name
                } else {
                    row.title.trim().to_string()
                },
                source_url: url.to_string(),
                matched_root_path: matched_root_path
                    .map(|value| value.to_string_lossy().to_string()),
            });
        }
    }

    let top_level_dir_count = top_level_dirs.len();
    let unmatched_top_level_dirs = top_level_dirs
        .iter()
        .filter(|(name, _)| !managed_name_keys.contains(&legacy_name_key(name)))
        .count();
    let sample_unmatched_dirs = top_level_dirs
        .iter()
        .filter(|(name, _)| !managed_name_keys.contains(&legacy_name_key(name)))
        .take(LEGACY_SAMPLE_NAME_LIMIT)
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();

    let container_hint_targets =
        bounded_container_hint_targets(&top_level_dirs, &managed_name_keys);
    for (_, path) in container_hint_targets {
        let count = collect_media_files(path.as_path(), 2, 500).len();
        if count == 0 {
            continue;
        }
        let relative_path = path
            .strip_prefix(&scan_dir)
            .ok()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string_lossy().to_string());
        container_counts.push(LegacyArchiveContainerHint {
            relative_path,
            media_file_count: count,
        });
    }

    container_counts.sort_by(|a, b| {
        b.media_file_count
            .cmp(&a.media_file_count)
            .then_with(|| a.relative_path.cmp(&b.relative_path))
    });
    container_counts.truncate(24);

    let detected_4kvdp_subscriptions_json = scan_dir
        .join(FOURKVDP_SUBSCRIPTIONS_JSON_FILENAME)
        .is_file();
    let detected_4kvdp_subscription_entries_csv = scan_dir
        .join(FOURKVDP_SUBSCRIPTION_ENTRIES_CSV_FILENAME)
        .is_file();
    if detected_4kvdp_subscriptions_json || detected_4kvdp_subscription_entries_csv {
        detected_4kvdp_install = true;
    }
    if install_path_exists {
        detected_4kvdp_install = true;
    }
    if scan_dir.to_string_lossy().starts_with("\\\\") {
        warnings.push(
            "UNC/NAS path detected. VoxVulgi stays read-only here; start with bounded analysis and index incrementally if the share is slow."
                .to_string(),
        );
    }
    if media_files.len() >= scan_max_files {
        warnings.push(format!(
            "Sample limit reached at {scan_max_files} media files. This report is intentionally bounded; increase the limit or index per container/subfolder for large archives."
        ));
    }
    if !install_path_exists && install_path.is_some() {
        warnings.push(
            "The supplied 4K Video Downloader install path does not exist on disk. Metadata detection therefore relied on the archive root only."
                .to_string(),
        );
    }
    if !legacy_state_db_exists {
        warnings.push(
            "No 4KVDP app-state SQLite database was auto-detected in Local AppData. JSON/CSV export import remains available, but managed container mapping will be weaker."
                .to_string(),
        );
    }
    if top_level_file_count > 0 {
        warnings.push(format!(
            "The selected legacy root has {top_level_file_count} loose top-level media file(s). Treat these as manual single-item archives and index them in smaller batches after the managed folders are mapped."
        ));
    }
    if top_level_dir_count > LEGACY_CONTAINER_HINT_SCAN_DIR_LIMIT {
        warnings.push(format!(
            "Container hint scanning is intentionally capped to {LEGACY_CONTAINER_HINT_SCAN_DIR_LIMIT} top-level folders per analysis run so large NAS archives stay responsive."
        ));
    }

    let mut summary = LegacyArchiveAnalysisSummary {
        root_path: scan_dir.to_string_lossy().to_string(),
        install_path: normalized_install_path
            .as_ref()
            .map(|path| path.to_string_lossy().to_string()),
        install_path_exists,
        legacy_state_db_path: legacy_state_db_path
            .as_ref()
            .map(|path| path.to_string_lossy().to_string()),
        legacy_state_db_exists,
        media_file_count: media_files.len(),
        detected_4kvdp_install,
        detected_4kvdp_subscriptions_json,
        detected_4kvdp_subscription_entries_csv,
        detected_channel_dirs,
        detected_playlist_dirs,
        top_level_dir_count,
        top_level_file_count,
        managed_container_count,
        managed_subscription_count,
        managed_playlist_count,
        matched_managed_dirs,
        unmatched_top_level_dirs,
        scan_max_depth,
        scan_max_files,
        local_report_path: String::new(),
        warnings,
        container_hints: container_counts,
        managed_container_hints,
        sample_unmatched_dirs,
        sample_top_level_files,
        sample_media_paths,
        recommendations: build_legacy_archive_recommendations(
            legacy_state_db_exists,
            managed_container_count,
            managed_subscription_count,
            managed_playlist_count,
            matched_managed_dirs,
            unmatched_top_level_dirs,
            top_level_file_count,
            scan_max_files,
        ),
    };
    summary.local_report_path =
        write_legacy_archive_report(paths, &summary).unwrap_or_else(|_| String::new());

    Ok(summary)
}

fn legacy_name_key(value: &str) -> String {
    value.trim().to_lowercase()
}

fn bounded_container_hint_targets(
    top_level_dirs: &[(String, PathBuf)],
    managed_name_keys: &HashSet<String>,
) -> Vec<(String, PathBuf)> {
    let mut selected: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for (name, path) in top_level_dirs.iter() {
        let key = legacy_name_key(name);
        if !managed_name_keys.contains(&key) || !seen.insert(key) {
            continue;
        }
        selected.push((name.clone(), path.clone()));
        if selected.len() >= LEGACY_CONTAINER_HINT_SCAN_DIR_LIMIT {
            return selected;
        }
    }

    for (name, path) in top_level_dirs.iter() {
        let key = legacy_name_key(name);
        if !seen.insert(key) {
            continue;
        }
        selected.push((name.clone(), path.clone()));
        if selected.len() >= LEGACY_CONTAINER_HINT_SCAN_DIR_LIMIT {
            break;
        }
    }

    selected
}

fn build_legacy_archive_recommendations(
    legacy_state_db_exists: bool,
    managed_container_count: usize,
    managed_subscription_count: usize,
    managed_playlist_count: usize,
    matched_managed_dirs: usize,
    unmatched_top_level_dirs: usize,
    top_level_file_count: usize,
    scan_max_files: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    if legacy_state_db_exists && managed_container_count > 0 {
        out.push(format!(
            "Import the detected 4KVDP app-state first: {managed_container_count} managed containers were found ({managed_subscription_count} subscription/channel sources and {managed_playlist_count} playlist sources). VoxVulgi can preserve their source URLs, folder mapping, and refresh state from that database."
        ));
        out.push(format!(
            "Map managed containers against the selected root before broad indexing: {matched_managed_dirs} top-level folders already match 4KVDP-managed output directories."
        ));
        out.push(
            "Use the SQLite-based import before any refresh jobs so VoxVulgi can seed yt-dlp archive files from legacy subscription entries and avoid re-downloading known videos."
                .to_string(),
        );
    } else {
        out.push(
            "If the old 4KVDP app-state database is available, import it before indexing the NAS root so VoxVulgi can preserve managed subscription/playlist intent instead of inferring everything from filenames."
                .to_string(),
        );
    }

    if unmatched_top_level_dirs > 0 {
        out.push(format!(
            "Treat the remaining {unmatched_top_level_dirs} top-level folders as manual legacy containers. Index them incrementally by folder/theme/date bucket instead of one giant root pass."
        ));
    }
    if top_level_file_count > 0 {
        out.push(format!(
            "Handle the {top_level_file_count} loose top-level files last. They are best treated as single-item legacy archives rather than subscription or playlist folders."
        ));
    }
    out.push(format!(
        "Keep the analysis bounded on this archive: the current run sampled at most {scan_max_files} media files and the container-hint scan is capped so NAS reads stay deliberate."
    ));
    out
}

pub(crate) fn normalize_legacy_scan_limit(
    value: Option<usize>,
    default_value: usize,
    hard_max: usize,
) -> usize {
    value.unwrap_or(default_value).clamp(1, hard_max)
}

fn normalize_optional_existing_path(path: Option<&Path>) -> Option<PathBuf> {
    let raw = path?;
    let trimmed = raw.as_os_str().to_string_lossy().trim().to_string();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = PathBuf::from(trimmed);
    Some(candidate.canonicalize().unwrap_or(candidate))
}

fn legacy_archive_report_dir(paths: &AppPaths) -> Result<PathBuf> {
    let dir = paths
        .derived_dir()
        .join("reconciliation")
        .join("legacy_archive");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn write_legacy_archive_report(
    paths: &AppPaths,
    summary: &LegacyArchiveAnalysisSummary,
) -> Result<String> {
    let dir = legacy_archive_report_dir(paths)?;
    let out_path = dir.join(format!("legacy_archive_analysis_{}.json", now_ms()));
    let payload = serde_json::to_string_pretty(summary)?;
    std::fs::write(&out_path, format!("{payload}\n"))?;
    Ok(out_path.to_string_lossy().to_string())
}

// WP-0322 A: automatic + on-demand subscription export. Only YouTube has an importable export
// function today (`export_youtube_subscriptions_json`); Instagram/TikTok subscriptions have no
// sibling export function, so this writes YouTube-only files and the receipt/settings surface
// says so (`providers: ["youtube"]` in the caller-facing shape).
const SUBSCRIPTIONS_EXPORT_KEEP: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionsExportReceipt {
    pub path: String,
    pub count: usize,
    pub providers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionsExportSettings {
    pub dir: String,
    pub default_dir: String,
    pub is_default: bool,
    pub keep: usize,
    pub last_export_at_ms: Option<i64>,
    pub last_export_path: Option<String>,
    pub last_export_count: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct SubscriptionsExportState {
    #[serde(default)]
    pub(crate) last_export_at_ms: Option<i64>,
    #[serde(default)]
    pub(crate) last_export_path: Option<String>,
    #[serde(default)]
    pub(crate) last_export_count: Option<i64>,
    #[serde(default)]
    pub(crate) last_error: Option<String>,
}

pub(crate) fn read_subscriptions_export_state(paths: &AppPaths) -> SubscriptionsExportState {
    std::fs::read_to_string(paths.subscriptions_export_state_path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub(crate) fn write_subscriptions_export_state(
    paths: &AppPaths,
    state: &SubscriptionsExportState,
) -> Result<()> {
    let text = serde_json::to_string_pretty(state)?;
    persistence::atomic_write_text(&paths.subscriptions_export_state_path(), &text)?;
    Ok(())
}

/// `subscriptions_<8-digit-date>_<6-digit-time>.json`, exactly what
/// [`export_subscriptions_snapshot`] writes; used both to filter what the automatic prune is
/// allowed to touch and, incidentally, to filter what a directory listing treats as an export.
fn is_subscriptions_export_filename(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("subscriptions_") else {
        return false;
    };
    let Some(digits) = rest.strip_suffix(".json") else {
        return false;
    };
    let bytes = digits.as_bytes();
    bytes.len() == 15
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'_'
        && bytes[9..].iter().all(u8::is_ascii_digit)
}

/// Deletes every file in `dir` matching [`is_subscriptions_export_filename`] beyond the newest
/// [`SUBSCRIPTIONS_EXPORT_KEEP`] (filenames sort lexicographically == chronologically because
/// the timestamp is fixed-width and zero-padded). Any other file in the folder is left alone.
pub(crate) fn prune_subscriptions_export_dir(dir: &Path) -> Result<()> {
    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if is_subscriptions_export_filename(&name) {
            names.push(name);
        }
    }
    names.sort();
    names.reverse();
    for name in names.into_iter().skip(SUBSCRIPTIONS_EXPORT_KEEP) {
        let _ = std::fs::remove_file(dir.join(name));
    }
    Ok(())
}

pub fn get_subscriptions_export_settings(paths: &AppPaths) -> Result<SubscriptionsExportSettings> {
    let dir = paths.effective_subscriptions_export_dir()?;
    let default_dir = paths.default_subscriptions_export_dir();
    let is_default = paths.subscriptions_export_dir_override()?.is_none();
    let state = read_subscriptions_export_state(paths);
    Ok(SubscriptionsExportSettings {
        dir: dir.to_string_lossy().to_string(),
        default_dir: default_dir.to_string_lossy().to_string(),
        is_default,
        keep: SUBSCRIPTIONS_EXPORT_KEEP,
        last_export_at_ms: state.last_export_at_ms,
        last_export_path: state.last_export_path,
        last_export_count: state.last_export_count,
        last_error: state.last_error,
    })
}

/// `dir: None` resets to the default folder. A non-empty override must be an absolute,
/// creatable-or-existing folder (disk-agnostic: relative paths are rejected outright rather than
/// silently resolved against an ambiguous current directory).
pub fn set_subscriptions_export_dir(
    paths: &AppPaths,
    dir: Option<String>,
) -> Result<SubscriptionsExportSettings> {
    match dir.as_deref().map(str::trim) {
        None | Some("") => {
            paths.clear_subscriptions_export_dir_override()?;
        }
        Some(trimmed) => {
            let candidate = PathBuf::from(trimmed);
            if !candidate.is_absolute() {
                return Err(EngineError::InstallFailed(format!(
                    "subscriptions export folder must be an absolute path: {trimmed}"
                )));
            }
            std::fs::create_dir_all(&candidate)?;
            paths.set_subscriptions_export_dir_override(&candidate)?;
        }
    }
    get_subscriptions_export_settings(paths)
}

pub(crate) fn normalize_imported_source_status(value: &str) -> Result<String> {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        YOUTUBE_SUBSCRIPTION_STATUS_NORMAL
        | YOUTUBE_SUBSCRIPTION_STATUS_UNAVAILABLE
        | YOUTUBE_SUBSCRIPTION_STATUS_DELETED => Ok(normalized),
        _ => Err(EngineError::InstallFailed(format!(
            "unsupported subscription source_status in import: {value}"
        ))),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct FourkvdSubscription {
    pub(crate) id: i64,
    #[serde(default)]
    pub(crate) dirname: String,
    #[serde(default)]
    pub(crate) service: String,
    #[serde(default)]
    pub(crate) url: String,
    #[serde(default)]
    handler: String,
    #[serde(default)]
    pub(crate) state: Option<i64>,
    #[serde(default)]
    metadata: Vec<FourkvdSubscriptionMetadata>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct FourkvdSubscriptionMetadata {
    #[serde(default)]
    r#type: i64,
    #[serde(default)]
    value: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct FourkvdSubscriptionEntryRow {
    pub(crate) downloader_subscription_info_id: i64,
    pub(crate) reference: String,
    pub(crate) status: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct Legacy4kvdpStateRow {
    pub(crate) id: i64,
    pub(crate) container_type: i64,
    pub(crate) dirname: String,
    pub(crate) title: String,
    pub(crate) service_name: String,
    pub(crate) source_url: String,
    pub(crate) active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Legacy4kvdpContainerKind {
    Subscription,
    Playlist,
}

impl Legacy4kvdpContainerKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::Playlist => "playlist",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LegacyResolvedOutputDir {
    pub(crate) path: PathBuf,
    pub(crate) matched_root_dir: bool,
    pub(crate) retained_legacy_dir: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct FourkvdDownloadEvidence {
    pub(crate) record_key: String,
    pub(crate) filename: String,
    pub(crate) source_url: String,
    pub(crate) media_id: String,
}

fn detect_legacy_4kvdp_state_db_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)?
        .join("4kdownload.com")
        .join("4K Video Downloader+")
        .join("4K Video Downloader+");
    if !base.is_dir() {
        return None;
    }

    let mut candidates = std::fs::read_dir(&base)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let is_sqlite = path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("sqlite"))
                .unwrap_or(false);
            if !is_sqlite {
                return None;
            }
            let len = entry.metadata().ok()?.len();
            Some((len, path))
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().map(|(_, path)| path).next()
}

pub(crate) fn resolve_legacy_4kvdp_state_db_path(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = normalize_optional_existing_path(explicit) {
        if path.is_file() {
            return Some(path);
        }
    }
    detect_legacy_4kvdp_state_db_path()
}

pub(crate) fn youtube_source_membership_kind(source_url: &str) -> &'static str {
    let lower = source_url.trim().to_ascii_lowercase();
    if lower.contains("/playlist") || lower.contains("list=") {
        "playlist"
    } else if lower.trim_end_matches('/').ends_with("/shorts") {
        "shorts_page"
    } else if lower.trim_end_matches('/').ends_with("/videos") {
        "videos_page"
    } else if youtube_video_id_from_url(source_url).is_some() {
        "direct_video"
    } else {
        "channel_page"
    }
}

/// Channel, `/videos`, and `/shorts` sources are the preferred discovery paths for a refresh
/// cohort. A playlist still records its membership and can recover a video if no canonical item
/// is present or actively claimed; this ranking only avoids its becoming the first owner.
fn subscription_refresh_source_priority(source_url: &str) -> u8 {
    match youtube_source_membership_kind(source_url) {
        "playlist" => 1,
        _ => 0,
    }
}

pub(crate) fn normalize_import_match_path(path: &str) -> String {
    let mut value = path.trim().replace('/', "\\");
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        value = format!(r"\\{rest}");
    } else if let Some(rest) = value.strip_prefix(r"\\?\") {
        value = rest.to_string();
    }
    while value.ends_with('\\') && value.len() > 3 {
        value.pop();
    }
    value.to_ascii_lowercase()
}

pub(crate) fn classify_legacy_4kvdp_kind(container_type: i64, source_url: &str) -> Legacy4kvdpContainerKind {
    if container_type == 3 || is_youtube_playlist_reference(source_url) {
        Legacy4kvdpContainerKind::Playlist
    } else {
        Legacy4kvdpContainerKind::Subscription
    }
}

fn is_youtube_playlist_reference(source_url: &str) -> bool {
    let Ok(parsed) = Url::parse(source_url) else {
        return false;
    };
    let Some(host) = parsed.host_str().map(|value| value.to_ascii_lowercase()) else {
        return false;
    };
    if host != "youtube.com" && host != "www.youtube.com" && !host.ends_with(".youtube.com") {
        return false;
    }
    parsed.query_pairs().any(|(key, _)| key == "list") || parsed.path().starts_with("/playlist")
}

pub(crate) fn resolve_legacy_output_dir(root_dir: &Path, legacy_dirname: &str) -> LegacyResolvedOutputDir {
    let normalized_dir = PathBuf::from(fourkvd_normalize_dirname(legacy_dirname));
    if let Some(base_name) = fourkvd_basename(legacy_dirname) {
        let root_candidate = root_dir.join(base_name);
        if root_candidate.is_dir() {
            return LegacyResolvedOutputDir {
                path: root_candidate,
                matched_root_dir: true,
                retained_legacy_dir: false,
            };
        }
        if normalized_dir.is_dir() {
            return LegacyResolvedOutputDir {
                path: normalized_dir,
                matched_root_dir: false,
                retained_legacy_dir: true,
            };
        }
        return LegacyResolvedOutputDir {
            path: root_candidate,
            matched_root_dir: false,
            retained_legacy_dir: false,
        };
    }

    if normalized_dir.is_dir() {
        return LegacyResolvedOutputDir {
            path: normalized_dir,
            matched_root_dir: false,
            retained_legacy_dir: true,
        };
    }

    LegacyResolvedOutputDir {
        path: root_dir.to_path_buf(),
        matched_root_dir: false,
        retained_legacy_dir: false,
    }
}

fn lock_youtube_archive_mutation() -> Result<MutexGuard<'static, ()>> {
    YOUTUBE_ARCHIVE_MUTATION_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| EngineError::InstallFailed("youtube archive mutation lock is poisoned".into()))
}

fn archive_merge_journal_path(path: &Path) -> PathBuf {
    path.with_file_name(YT_DLP_ARCHIVE_MERGE_JOURNAL_FILENAME)
}

fn archive_subscription_id_from_path(paths: &AppPaths, path: &Path) -> Result<String> {
    let subscription_id = path
        .parent()
        .and_then(Path::file_name)
        .map(|value| value.to_string_lossy().to_string())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::InstallFailed("canonical archive path has no subscription identity".into())
        })?;
    if paths.youtube_subscription_archive_state_path(&subscription_id) != path {
        return Err(EngineError::InstallFailed(
            "youtube archive merge target is not the canonical subscription archive".into(),
        ));
    }
    Ok(subscription_id)
}

fn canonical_archive_body(video_ids: &[String]) -> String {
    video_ids
        .iter()
        .map(|id| format!("youtube {id}\n"))
        .collect::<String>()
}

fn archive_body_sha256(body: &str) -> String {
    use sha2::{Digest as _, Sha256};
    format!("{:X}", Sha256::digest(body.as_bytes()))
}

fn archive_file_sha256(path: &Path) -> Result<String> {
    use sha2::{Digest as _, Sha256};
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    Ok(format!("{:X}", Sha256::digest(bytes)))
}

fn write_archive_merge_journal(path: &Path, intent_id: &str) -> Result<()> {
    let carrier = YoutubeArchiveMergeCarrier {
        schema_version: 2,
        intent_id: intent_id.to_string(),
    };
    persistence::atomic_write_text(path, &serde_json::to_string(&carrier)?)?;
    Ok(())
}

fn read_archive_merge_carrier(path: &Path) -> Result<YoutubeArchiveMergeCarrier> {
    let raw = std::fs::read_to_string(path)?;
    let carrier: YoutubeArchiveMergeCarrier = serde_json::from_str(&raw).map_err(|_| {
        EngineError::InstallFailed(
            "youtube archive merge carrier is legacy, unreadable, or untrusted".to_string(),
        )
    })?;
    if carrier.schema_version != 2
        || Uuid::parse_str(&carrier.intent_id)
            .map(|value| value.to_string() != carrier.intent_id)
            .unwrap_or(true)
    {
        return Err(EngineError::InstallFailed(
            "youtube archive merge carrier identity is invalid".to_string(),
        ));
    }
    Ok(carrier)
}

fn parse_archive_merge_intent_row(
    row: YoutubeArchiveMergeIntentRow,
) -> Result<YoutubeArchiveMergeIntent> {
    let intended_video_ids = serde_json::from_str::<Vec<String>>(&row.intended_video_ids_json)
        .map_err(|error| {
            EngineError::InstallFailed(format!(
                "trusted archive intent members are invalid: {error}"
            ))
        })?;
    Ok(YoutubeArchiveMergeIntent {
        intent_id: row.intent_id,
        subscription_id: row.subscription_id,
        target_archive_path: row.target_archive_path,
        source_archive_sha256: row.source_archive_sha256,
        intended_archive_sha256: row.intended_archive_sha256,
        intended_video_ids,
        phase: row.phase,
    })
}

fn validate_archive_merge_intent(
    paths: &AppPaths,
    intent: &YoutubeArchiveMergeIntent,
) -> Result<PathBuf> {
    if Uuid::parse_str(&intent.intent_id)
        .map(|value| value.to_string() != intent.intent_id)
        .unwrap_or(true)
        || !matches!(intent.phase.as_str(), "prepared" | "published")
        || intent.intended_video_ids.iter().any(|id| {
            id.trim().is_empty() || id.trim() != id || id.chars().any(char::is_whitespace)
        })
    {
        return Err(EngineError::InstallFailed(
            "trusted archive intent binding is invalid".into(),
        ));
    }
    let mut canonical_ids = intent.intended_video_ids.clone();
    canonical_ids.sort();
    canonical_ids.dedup();
    if canonical_ids != intent.intended_video_ids
        || archive_body_sha256(&canonical_archive_body(&canonical_ids))
            != intent.intended_archive_sha256
    {
        return Err(EngineError::InstallFailed(
            "trusted archive intent content is invalid".into(),
        ));
    }
    let expected_path = paths.youtube_subscription_archive_state_path(&intent.subscription_id);
    if expected_path.to_string_lossy() != intent.target_archive_path {
        return Err(EngineError::InstallFailed(
            "trusted archive intent target is invalid".into(),
        ));
    }
    Ok(expected_path)
}

fn remove_archive_merge_carrier_if_owned(path: &Path, intent_id: &str) -> Result<bool> {
    let carrier = match read_archive_merge_carrier(path) {
        Ok(carrier) => carrier,
        Err(_) => return Ok(false),
    };
    if carrier.intent_id != intent_id {
        return Ok(false);
    }
    std::fs::remove_file(path)?;
    Ok(true)
}

fn cleanup_committed_archive_merge_carrier<F>(
    paths: &AppPaths,
    intent_id: &str,
    subscription_id: &str,
    remove_file: &mut F,
) -> Result<bool>
where
    F: FnMut(&Path) -> std::io::Result<()>,
{
    let journal_path = validated_archive_merge_carrier_path(paths, subscription_id)?;
    let Some(journal_path) = journal_path else {
        return Ok(false);
    };
    let carrier = read_archive_merge_carrier(&journal_path)?;
    if carrier.intent_id != intent_id {
        return Err(EngineError::InstallFailed(
            "youtube archive carrier intent binding does not match its committed database row"
                .into(),
        ));
    }
    remove_file(&journal_path)?;
    Ok(true)
}

fn validated_archive_merge_carrier_path(
    paths: &AppPaths,
    subscription_id: &str,
) -> Result<Option<PathBuf>> {
    let mut components = Path::new(subscription_id).components();
    let safe_component = matches!(components.next(), Some(std::path::Component::Normal(_)))
        && components.next().is_none()
        && !subscription_id.trim().is_empty()
        && !subscription_id.contains('/')
        && !subscription_id.contains('\\');
    if !safe_component {
        return Err(EngineError::InstallFailed(
            "youtube archive carrier cleanup refused an unsafe subscription identifier".into(),
        ));
    }

    let state_root = paths.youtube_subscription_state_dir();
    let journal_path =
        archive_merge_journal_path(&paths.youtube_subscription_archive_state_path(subscription_id));
    if !journal_path.starts_with(&state_root) {
        return Err(EngineError::InstallFailed(
            "youtube archive carrier cleanup path escaped the managed state root".into(),
        ));
    }
    if !journal_path.try_exists()? {
        return Ok(None);
    }
    let canonical_root = std::fs::canonicalize(&state_root)?;
    let canonical_journal = std::fs::canonicalize(&journal_path)?;
    if !canonical_journal.starts_with(&canonical_root) {
        return Err(EngineError::InstallFailed(
            "youtube archive carrier cleanup canonical path escaped the managed state root".into(),
        ));
    }
    Ok(Some(canonical_journal))
}

pub(crate) fn read_archive_file_ids(path: &Path) -> std::io::Result<HashSet<String>> {
    let mut out: HashSet<String> = HashSet::new();
    if !path.exists() {
        return Ok(out);
    }

    let file = std::fs::File::open(path)?;
    let reader = BufReader::new(file);
    for line in reader.lines().flatten() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() == 2 {
            out.insert(parts[1].to_string());
        } else {
            out.insert(trimmed.to_string());
        }
    }
    Ok(out)
}

// WP-0257: read-only detail-pane payload for a single subscription. `title` mirrors the queued
// job's `target_title` column (may be null before the job resolves a title); `url` is the source
// URL read from the job's params_json.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingVideo {
    pub title: Option<String>,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSubscriptionVideos {
    pub downloaded: Vec<library::LibraryItem>,
    pub deleted: Vec<library::LibraryItem>,
    pub pending: Vec<PendingVideo>,
}

/// Max rows returned per projection (downloaded / deleted / pending). The caller-supplied `limit` is clamped
/// into `[1, MAX]` so a bad value can never turn this into an unbounded scan.
const MAX_SUBSCRIPTION_VIDEOS_LIMIT: usize = 500;

pub(crate) fn parse_pending_subscription_video_rows(
    rows: Vec<(Option<String>, String)>,
    subscription_id: &str,
) -> Vec<PendingVideo> {
    let mut pending = Vec::with_capacity(rows.len());
    for (target_title, params_json) in rows {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&params_json) else {
            continue;
        };
        // Confirm the match is the actual `subscription_id` field, not an incidental substring
        // elsewhere in params_json.
        if value.get("subscription_id").and_then(|v| v.as_str()) != Some(subscription_id) {
            continue;
        }
        let Some(url) = value
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
        else {
            continue;
        };
        pending.push(PendingVideo {
            title: target_title
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty()),
            url: url.to_string(),
        });
    }
    pending
}

/// Escape SQLite `LIKE` wildcards (`|`, `%`, `_`) using `|` as the ESCAPE character, matching the
/// convention used by the library-side prefix queries.
fn escape_like_pipe(value: &str) -> String {
    value
        .replace('|', "||")
        .replace('%', "|%")
        .replace('_', "|_")
}

pub fn youtube_subscription_archive_path(
    paths: &AppPaths,
    sub: &YoutubeSubscriptionRow,
) -> Result<PathBuf> {
    Ok(paths.youtube_subscription_archive_state_path(&sub.id))
}

pub fn extract_youtube_id_from_filename(filename: &str) -> Option<&str> {
    let stem = if let Some(dot_idx) = filename.rfind('.') {
        &filename[..dot_idx]
    } else {
        filename
    };

    if let Some(start) = stem.rfind('[') {
        if let Some(end) = stem[start + 1..].find(']') {
            let candidate = stem[start + 1..start + 1 + end].trim();
            if candidate.len() == 11
                && candidate
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Some(candidate);
            }
        }
    }

    if let Some(hyphen_idx) = stem.rfind('-') {
        let candidate = stem[hyphen_idx + 1..].trim();
        if candidate.len() == 11
            && candidate
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Some(candidate);
        }
    }

    if let Some(us_idx) = stem.rfind('_') {
        let candidate = stem[us_idx + 1..].trim();
        if candidate.len() == 11
            && candidate
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Some(candidate);
        }
    }

    let candidate = stem.trim();
    if candidate.len() == 11
        && candidate
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Some(candidate);
    }

    None
}

fn youtube_archive_file_generation(paths: &AppPaths) -> Result<Vec<(String, u64, u128, String)>> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;

    let state_dir = paths.youtube_subscription_state_dir();
    let entries = match std::fs::read_dir(&state_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut generation = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let Some(subscription_id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let archive = paths.youtube_subscription_archive_state_path(&subscription_id);
        let Ok(metadata) = std::fs::metadata(&archive) else {
            continue;
        };
        let modified_ns = metadata
            .modified()
            .ok()
            .and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|value| value.as_nanos())
            .unwrap_or(0);
        // Length and timestamp alone miss an adversarial same-size rewrite on coarse or
        // restored mtimes. Canonical archive text is the rebuild authority, so bind the CAS
        // snapshot to its exact bytes.
        let mut file = std::fs::File::open(&archive)?;
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        generation.push((
            subscription_id,
            metadata.len(),
            modified_ns,
            hex::encode(hasher.finalize()),
        ));
    }
    generation.sort();
    Ok(generation)
}

// Kept under the established canonical-stat scanner name because desktop contracts distinguish
// this explicit rebuild-only filesystem path from the routine persisted-rollup reader. The
// returned member sets are the prepared snapshot from which both counts and rows are published.
pub(crate) fn compute_youtube_subscriptions_archive_stats(
    paths: &AppPaths,
) -> Result<HashMap<String, HashSet<String>>> {
    #[cfg(test)]
    run_archive_snapshot_test_hook(paths);
    let state_dir = paths.youtube_subscription_state_dir();
    let entries = match std::fs::read_dir(&state_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(err) => return Err(err.into()),
    };
    let mut snapshot = HashMap::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let id = match entry.file_name().into_string() {
            Ok(value) => value,
            Err(_) => continue,
        };
        let archive_path = entry.path().join(YT_DLP_ARCHIVE_FILENAME);
        let ids = if archive_path.is_file() {
            read_archive_file_ids(&archive_path).unwrap_or_default()
        } else {
            HashSet::new()
        };
        snapshot.insert(id, ids);
    }
    Ok(snapshot)
}

/// WP-0261: live per-subscription activity for the consumer "Processing now" signal.
/// Read-only + lean: derives phase + child-download counts from the job table only (joined by
/// batch_id = the refresh job id), so it stays off the writer path and does NOT call the slow
/// filesystem archive_stats — the UI already has downloaded/total/title from its other polls.
#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionActivityRow {
    pub subscription_id: String,
    pub refresh_job_id: Option<String>,
    pub phase: String, // "checking" | "downloading" | "idle"
    pub queued: i64,
    pub running: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub current_title: Option<String>,
    pub current_progress: Option<f32>,
}

// Materialize the indexed batch before filtering type/status so the planner cannot scan
// every direct-download payload to count one refresh's children (WP-0338).
const REFRESH_ACTIVITY_COUNTS_SQL: &str = "WITH batch AS MATERIALIZED (
    SELECT type,status FROM job WHERE batch_id=?1
) SELECT status,COUNT(*) FROM batch WHERE type='download_direct_url' GROUP BY status";
const REFRESH_ACTIVITY_CURRENT_SQL: &str = "WITH batch AS MATERIALIZED (
    SELECT type,status,target_title,progress,started_at_ms FROM job WHERE batch_id=?1
) SELECT target_title,progress FROM batch WHERE type='download_direct_url' AND status='running'
  ORDER BY started_at_ms DESC LIMIT 1";

/// Parse the `subscription_id` carried in a `youtube_subscription_refresh_v1` job's params.
fn subscription_id_from_refresh_params(params_json: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(params_json)
        .ok()
        .and_then(|v| {
            v.get("subscription_id")
                .and_then(|s| s.as_str())
                .map(String::from)
        })
}

/// WP-0257 pacing follow-up: READ-ONLY per-subscription DOWNLOAD activity.
///
/// `youtube_subscriptions_activity` is keyed off *running refresh* jobs, so it goes blank the
/// moment a channel finishes enumerating — even while that channel's newly-found videos are still
/// downloading. This command reports refresh batches that still contain queued or running
/// `download_direct_url` jobs (including batches whose refresh job already completed), so the UI
/// can keep showing "N waiting / M downloading · <title>" after enumeration ends. Succeeded and
/// failed counts remain included for those active drain batches; fully terminal historical batches
/// are deliberately outside this live-activity projection.
///
/// Child downloads are joined back to their subscription via `batch_id = refresh_job_id` (the
/// refresh job carries `subscription_id` in its params). Non-subscription one-off/playlist
/// downloads have a `batch_id` that does not resolve to a refresh job and are naturally excluded.
///
/// Safety: single read-only connection (`db::open_readonly`, never the writer path); counts are
/// aggregated in SQL so memory is bounded by the subscription count rather than the download
/// backlog; the title lookup is `LIMIT`-capped. It cannot lock the DB or grow unbounded.
#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionDownloadActivityRow {
    pub subscription_id: String,
    pub queued: i64,
    pub running: i64,
    pub succeeded: i64,
    pub failed: i64,
    pub current_title: Option<String>,
    pub current_progress: Option<f32>,
}

pub(crate) fn fourkvd_title(raw: &FourkvdSubscription) -> String {
    if let Some(value) = raw
        .metadata
        .iter()
        .find(|m| m.r#type == 1)
        .map(|m| m.value.trim().to_string())
        .filter(|v| !v.is_empty())
    {
        return value;
    }

    if let Some(last) = fourkvd_basename(&raw.dirname) {
        if !last.is_empty() {
            return last;
        }
    }

    "Imported subscription".to_string()
}

pub(crate) fn fourkvd_basename(dirname: &str) -> Option<String> {
    let trimmed = dirname.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed
        .trim_end_matches('/')
        .trim_end_matches('\\')
        .split(|ch| ch == '/' || ch == '\\')
        .filter(|p| !p.trim().is_empty())
        .collect();
    parts.last().map(|v| v.to_string())
}

pub(crate) fn fourkvd_normalize_dirname(dirname: &str) -> String {
    let trimmed = dirname.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if cfg!(windows) {
        // 4KVDP exports often use `//server/share/...` and `/` separators. Convert to a normal UNC path.
        return trimmed.replace('/', "\\"); // leading `//` becomes `\\\\`.
    }

    trimmed.to_string()
}

pub(crate) fn youtube_video_id_from_url(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "youtu.be" {
        return parsed
            .path_segments()
            .and_then(|mut s| s.next())
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
    }
    if host == "youtube.com" || host == "www.youtube.com" || host.ends_with(".youtube.com") {
        let path = parsed.path();
        if path.starts_with("/watch") {
            for (k, v) in parsed.query_pairs() {
                if k == "v" {
                    let out = v.trim().to_string();
                    if !out.is_empty() {
                        return Some(out);
                    }
                }
            }
        }
        if let Some(id) = path.strip_prefix("/shorts/") {
            let out = id.split('/').next().unwrap_or("").trim().to_string();
            if !out.is_empty() {
                return Some(out);
            }
        }
        if let Some(id) = path.strip_prefix("/live/") {
            let out = id.split('/').next().unwrap_or("").trim().to_string();
            if !out.is_empty() {
                return Some(out);
            }
        }
    }
    None
}

fn ensure_subscription_is_not_deleted(sub: &YoutubeSubscriptionRow) -> Result<()> {
    if sub.source_status == YOUTUBE_SUBSCRIPTION_STATUS_DELETED {
        return Err(EngineError::InstallFailed(format!(
            "subscription is marked deleted and cannot be queued: {}",
            sub.id
        )));
    }
    Ok(())
}

fn hydrate_auth_session_flags(
    paths: &AppPaths,
    mut rows: Vec<YoutubeSubscriptionRow>,
) -> Vec<YoutubeSubscriptionRow> {
    // WP-0252 Item 2b: read the cookie-secrets directory ONCE into a set instead of one
    // filesystem stat per subscription (was 255 syscalls on the subscription-list command
    // path, a measured contributor to list latency).
    let cookie_files: std::collections::HashSet<String> =
        std::fs::read_dir(paths.youtube_subscription_secrets_dir())
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .collect()
            })
            .unwrap_or_default();
    for row in rows.iter_mut() {
        row.auth_session_configured = cookie_files.contains(&format!("{}.cookie.txt", row.id));
    }
    rows
}

fn youtube_subscription_has_auth_session(paths: &AppPaths, subscription_id: &str) -> bool {
    paths
        .youtube_subscription_cookie_secret_path(subscription_id)
        .exists()
}

fn sync_auth_session_secret(
    paths: &AppPaths,
    subscription_id: &str,
    auth_session_input: Option<&str>,
    clear_auth_session: bool,
) -> Result<()> {
    let secret_path = paths.youtube_subscription_cookie_secret_path(subscription_id);
    if let Some(value) = auth_session_input
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        jobs::write_auth_cookie_secret_path(&secret_path, value)?;
    } else if clear_auth_session {
        jobs::remove_auth_cookie_secret_path(&secret_path);
    }
    Ok(())
}

pub(crate) fn infer_youtube_ids_from_dir(scan_dir: &Path) -> HashSet<String> {
    static YT_ID_RE: OnceLock<Regex> = OnceLock::new();
    let regex = YT_ID_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|[^A-Za-z0-9_-])([A-Za-z0-9_-]{11})(?:$|[^A-Za-z0-9_-])").unwrap()
    });
    let mut ids: HashSet<String> = HashSet::new();
    let mut stack = vec![scan_dir.to_path_buf()];
    let max_depth = 6_usize;
    while let Some(dir) = stack.pop() {
        let depth = dir
            .strip_prefix(scan_dir)
            .ok()
            .map(|p| p.components().count())
            .unwrap_or(0);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if depth < max_depth {
                    stack.push(path);
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let candidate = path
                .file_stem()
                .and_then(|v| v.to_str())
                .unwrap_or_default()
                .to_string();
            for caps in regex.captures_iter(&candidate) {
                if let Some(m) = caps.get(1) {
                    let value = m.as_str();
                    if value
                        .chars()
                        .any(|ch| ch.is_ascii_digit() || ch == '-' || ch == '_')
                    {
                        ids.insert(value.to_string());
                    }
                }
            }
        }
    }
    ids
}

pub(crate) fn collect_media_files(scan_dir: &Path, max_depth: usize, max_files: usize) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(scan_dir.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if depth < max_depth {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if !is_media_file_ext(&path) {
                continue;
            }
            files.push(path);
            if files.len() >= max_files {
                return files;
            }
        }
    }
    files
}

fn is_media_file_ext(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mp4"
            | "mkv"
            | "mov"
            | "webm"
            | "m4v"
            | "avi"
            | "mp3"
            | "m4a"
            | "wav"
            | "flac"
            | "aac"
            | "ogg"
            | "opus"
    )
}

fn normalize_upsert(req: YoutubeSubscriptionUpsert) -> Result<NormalizedSubscriptionInput> {
    normalize_subscription_upsert(req, jobs::normalize_auth_cookie)
}

pub(crate) fn normalize_copied_upsert(req: YoutubeSubscriptionUpsert) -> Result<NormalizedSubscriptionInput> {
    normalize_subscription_upsert(req, jobs::normalize_auth_cookie_inline)
}

fn normalize_subscription_upsert(
    req: YoutubeSubscriptionUpsert,
    normalize_session: impl FnOnce(Option<String>) -> Result<Option<String>>,
) -> Result<NormalizedSubscriptionInput> {
    let title = normalize_title(req.title)?;
    let source_url = normalize_youtube_url(req.source_url)?;
    let folder_map = req
        .folder_map
        .as_ref()
        .map(|v| sanitize_folder_map(v))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default_folder_map(&title, &source_url));
    let output_dir_override = normalize_output_dir(req.output_dir_override);
    let library_id = req
        .library_id
        .as_deref()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let browser_cookie_source = normalize_subscription_browser_cookie_source(
        req.use_browser_cookies,
        req.browser_cookie_source.as_deref(),
    )?;
    let preset_id = req
        .preset_id
        .as_deref()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let group_ids = req
        .group_ids
        .into_iter()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>();
    let id = req
        .id
        .as_deref()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    Ok(NormalizedSubscriptionInput {
        id,
        title,
        source_url,
        folder_map,
        output_dir_override,
        library_id,
        use_browser_cookies: req.use_browser_cookies,
        browser_cookie_source,
        auth_session_input: normalize_session(req.auth_session_input)?,
        clear_auth_session: req.clear_auth_session,
        active: req.active,
        preset_id,
        group_ids,
        refresh_interval_minutes: normalize_refresh_interval_minutes(req.refresh_interval_minutes),
    })
}

fn normalize_subscription_browser_cookie_source(
    use_browser_cookies: bool,
    source: Option<&str>,
) -> Result<Option<String>> {
    if !use_browser_cookies {
        return Ok(None);
    }
    jobs::normalize_browser_cookie_source(source)?.map_or_else(
        || {
            Err(EngineError::InstallFailed(
                "browser cookies are enabled, but no browser was selected. Choose Chrome, Firefox, Edge, or Opera.".to_string(),
            ))
        },
        |browser| Ok(Some(browser)),
    )
}

fn normalize_refresh_interval_minutes(value: Option<i64>) -> i64 {
    value
        .unwrap_or(DEFAULT_REFRESH_INTERVAL_MINUTES)
        .clamp(MIN_REFRESH_INTERVAL_MINUTES, MAX_REFRESH_INTERVAL_MINUTES)
}

fn normalize_title(raw: String) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed(
            "subscription title cannot be empty".to_string(),
        ));
    }
    let mut out = trimmed.to_string();
    if out.len() > 200 {
        out.truncate(200);
    }
    Ok(out)
}

pub(crate) fn normalize_youtube_url(raw: String) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed(
            "subscription URL cannot be empty".to_string(),
        ));
    }
    let mut parsed = Url::parse(trimmed)
        .map_err(|_| EngineError::InstallFailed(format!("invalid URL: {trimmed}")))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(EngineError::InstallFailed(
            "subscription URL must use http/https".to_string(),
        ));
    }

    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let is_supported = host == "youtu.be"
        || host == "youtube.com"
        || host.ends_with(".youtube.com")
        || host == "tiktok.com"
        || host.ends_with(".tiktok.com")
        || host == "instagram.com"
        || host.ends_with(".instagram.com")
        || host == "instagr.am";
    if !is_supported {
        return Err(EngineError::InstallFailed(
            "subscription URL must be a supported provider URL (YouTube, Instagram, or TikTok)"
                .to_string(),
        ));
    }

    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

#[derive(PartialEq, Eq)]
pub(crate) enum YoutubeSubscriptionSourceIdentity {
    Playlist(String),
    Channel {
        route: YoutubeChannelRoute,
        section: Option<String>,
        query: Vec<(String, String)>,
    },
}

#[derive(PartialEq, Eq)]
pub(crate) enum YoutubeChannelRoute {
    Handle(String),
    Id(String),
    Custom(String),
    User(String),
}

pub(crate) fn youtube_subscription_source_identity(raw: &str) -> Option<YoutubeSubscriptionSourceIdentity> {
    let url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(
            url.host_str()?,
            "youtube.com" | "www.youtube.com" | "m.youtube.com"
        )
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let path = url.path().strip_prefix('/')?;
    let mut segments = path.strip_suffix('/').unwrap_or(path).split('/');
    let first = segments.next()?;
    if first == "playlist" && segments.next().is_none() {
        let mut lists = url.query_pairs().filter(|(key, _)| key == "list");
        let (_, id) = lists.next()?;
        return (lists.next().is_none() && is_youtube_opaque_id(&id))
            .then(|| YoutubeSubscriptionSourceIdentity::Playlist(id.into_owned()));
    }

    let route = if let Some(handle) = decode_youtube_channel_segment(first)?.strip_prefix('@') {
        if handle.is_empty()
            || !handle
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '·'))
        {
            return None;
        }
        YoutubeChannelRoute::Handle(handle.to_ascii_lowercase())
    } else {
        let id = segments.next()?;
        match first {
            "channel" if is_youtube_opaque_id(id) => YoutubeChannelRoute::Id(id.to_owned()),
            "c" | "user" if !id.is_empty() => {
                let id = decode_youtube_channel_segment(id)?.into_owned();
                if id.is_empty()
                    || id
                        .chars()
                        .any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | '?' | '#'))
                {
                    return None;
                }
                if first == "c" {
                    YoutubeChannelRoute::Custom(id)
                } else {
                    YoutubeChannelRoute::User(id)
                }
            }
            _ => return None,
        }
    };
    let section = segments.next();
    if segments.next().is_some()
        || !matches!(
            section,
            None | Some("videos" | "shorts" | "streams" | "playlists" | "featured")
        )
    {
        return None;
    }
    let query = url
        .query_pairs()
        .filter(|(key, _)| {
            !matches!(key.as_ref(), "si" | "feature" | "app") && !key.starts_with("utm_")
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    Some(YoutubeSubscriptionSourceIdentity::Channel {
        route,
        section: section.map(str::to_owned),
        query,
    })
}

fn is_youtube_opaque_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(crate) fn copied_youtube_refresh_url(raw: &str) -> Option<String> {
    if raw.len() > 2_048 {
        return None;
    }
    let mut url = Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(url.host_str()?, "youtube.com" | "www.youtube.com" | "m.youtube.com")
        || url.port().is_some() || !url.username().is_empty() || url.password().is_some()
    {
        return None;
    }
    if url.path() == "/watch" {
        let mut lists = url.query_pairs().filter(|(key, _)| key == "list");
        let (_, id) = lists.next()?;
        return (lists.next().is_none() && is_youtube_opaque_id(&id))
            .then(|| format!("https://www.youtube.com/playlist?list={id}"));
    }
    if let YoutubeSubscriptionSourceIdentity::Playlist(id) = youtube_subscription_source_identity(raw)? {
        return Some(format!("https://www.youtube.com/playlist?list={id}"));
    }
    url.set_scheme("https").ok()?;
    url.set_host(Some("www.youtube.com")).ok()?;
    url.set_fragment(None);
    Some(url.into())
}

fn decode_youtube_channel_segment(segment: &str) -> Option<std::borrow::Cow<'_, str>> {
    if !segment.contains('%') {
        return Some(segment.into());
    }
    let mut parts = segment.split('%');
    let mut decoded = Vec::with_capacity(segment.len());
    decoded.extend_from_slice(parts.next()?.as_bytes());
    for escaped in parts {
        let escaped = escaped.as_bytes();
        let mut byte = [0];
        hex::decode_to_slice(escaped.get(..2)?, &mut byte).ok()?;
        decoded.push(byte[0]);
        decoded.extend_from_slice(&escaped[2..]);
    }
    String::from_utf8(decoded).ok().map(Into::into)
}

pub(crate) fn sanitize_folder_map(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let mut trimmed = out
        .trim()
        .trim_matches(|ch| ch == '_' || ch == '.')
        .to_string();
    if trimmed.len() > 80 {
        trimmed.truncate(80);
    }
    trimmed
}

pub(crate) fn default_folder_map(title: &str, source_url: &str) -> String {
    let by_title = sanitize_folder_map(title);
    if !by_title.is_empty() {
        return by_title;
    }

    if let Ok(parsed) = Url::parse(source_url) {
        let path = parsed
            .path_segments()
            .and_then(|mut seg| seg.next_back())
            .unwrap_or_default();
        let from_url = sanitize_folder_map(path);
        if !from_url.is_empty() {
            return from_url;
        }
    }

    DEFAULT_SUBSCRIPTION_MAP.to_string()
}

pub(crate) fn normalize_output_dir(value: Option<String>) -> Option<String> {
    let raw = value.unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn default_youtube_subscription_source_status() -> String {
    YOUTUBE_SUBSCRIPTION_STATUS_NORMAL.to_string()
}

fn bool_to_i64(value: bool) -> i64 {
    if value {
        1
    } else {
        0
    }
}

fn i64_to_bool(value: i64) -> bool {
    value != 0
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub(crate) struct NormalizedSubscriptionInput {
    pub(crate) id: Option<String>,
    pub(crate) title: String,
    pub(crate) source_url: String,
    pub(crate) folder_map: String,
    pub(crate) output_dir_override: Option<String>,
    pub(crate) library_id: Option<String>,
    pub(crate) use_browser_cookies: bool,
    pub(crate) browser_cookie_source: Option<String>,
    pub(crate) auth_session_input: Option<String>,
    pub(crate) clear_auth_session: bool,
    pub(crate) active: bool,
    pub(crate) preset_id: Option<String>,
    pub(crate) group_ids: Vec<String>,
    pub(crate) refresh_interval_minutes: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::AppPaths;

    pub(super) struct ArchiveSnapshotHookReset;

    impl Drop for ArchiveSnapshotHookReset {
        fn drop(&mut self) {
            if let Some(slot) = ARCHIVE_SNAPSHOT_TEST_HOOK.get() {
                *slot
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
            }
        }
    }

    #[test]
    fn import_path_normalization_matches_extended_unc_without_changing_structure() {
        assert_eq!(
            normalize_import_match_path(r"\\?\UNC\MediaNas\Videos\Clip.mp4"),
            normalize_import_match_path(r"\\MediaNas\Videos\Clip.mp4")
        );
        assert_eq!(
            normalize_import_match_path(r"\\?\C:\Archive\Clip.mp4"),
            normalize_import_match_path(r"C:\Archive\Clip.mp4")
        );
    }

    #[test]
    fn infer_youtube_ids_from_dir_extracts_ids_from_media_filenames() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).expect("mkdir");

        std::fs::write(root.join("ChannelName - dQw4w9WgXcQ.mp4"), b"x").expect("seed root file");
        std::fs::write(nested.join("download_[5NV6Rdv1a3I].mkv"), b"x").expect("seed nested file");
        std::fs::write(nested.join("ignore_text_only.mp4"), b"x").expect("seed text file");

        let ids = infer_youtube_ids_from_dir(root);
        assert!(ids.contains("dQw4w9WgXcQ"));
        assert!(ids.contains("5NV6Rdv1a3I"));
        assert_eq!(ids.len(), 2);
    }

    #[test]
    fn archive_file_generation_detects_external_mutation_even_without_db_writer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app_state"));
        let archive = paths.youtube_subscription_archive_state_path("sub-file-race");
        std::fs::create_dir_all(archive.parent().unwrap()).expect("archive parent");
        std::fs::write(&archive, b"youtube first\n").expect("first generation");
        let before = youtube_archive_file_generation(&paths).expect("before");
        // Equal-length replacement defeats size-only identities and can also evade timestamp
        // identities on coarse filesystems; the content digest must still change the CAS token.
        std::fs::write(&archive, b"youtube other\n").expect("same-size mutate");
        let after = youtube_archive_file_generation(&paths).expect("after");
        assert_ne!(
            before, after,
            "rebuild CAS must observe canonical file mutation"
        );
    }

    // WP-0322 A tests.

    #[test]
    fn prune_subscriptions_export_dir_keeps_newest_30_and_ignores_unrelated_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        for i in 0..35 {
            let name = format!("subscriptions_2026010{:01}_{:02}0000.json", i / 10, i % 10);
            std::fs::write(dir.path().join(name), "{}").expect("write export file");
        }
        std::fs::write(dir.path().join("unrelated.json"), "{}").expect("write unrelated");
        std::fs::write(dir.path().join("subscriptions_not_a_timestamp.json"), "{}")
            .expect("write malformed");

        prune_subscriptions_export_dir(dir.path()).expect("prune");

        let remaining: Vec<String> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        let export_count = remaining
            .iter()
            .filter(|name| is_subscriptions_export_filename(name))
            .count();
        assert_eq!(export_count, SUBSCRIPTIONS_EXPORT_KEEP);
        assert!(remaining.contains(&"unrelated.json".to_string()));
        assert!(remaining.contains(&"subscriptions_not_a_timestamp.json".to_string()));
    }

}
