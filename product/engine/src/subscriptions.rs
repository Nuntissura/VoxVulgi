use crate::paths::AppPaths;
use crate::{jobs, library, persistence, EngineError, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
#[cfg(test)]
use std::sync::Mutex;
use url::Url;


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
pub(crate) const YT_DLP_ARCHIVE_FILENAME: &str = "voxvulgi_youtube_archive.txt";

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

pub(crate) const DEFAULT_LEGACY_IMPORT_MAX_DEPTH: usize = 8;
pub(crate) const DEFAULT_LEGACY_IMPORT_MAX_FILES: usize = 25000;
pub(crate) const MAX_LEGACY_ANALYSIS_MAX_DEPTH: usize = 16;
pub(crate) const MAX_LEGACY_ANALYSIS_MAX_FILES: usize = 100000;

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
    /// What the operator could do or should know after a failed refresh. Display only.
    #[serde(default)]
    pub attention_reason: Option<String>,
    /// Set while the operator has stopped the subscription.
    #[serde(default)]
    pub stopped_at_ms: Option<i64>,
    #[serde(default)]
    pub stopped_by: Option<String>,
    #[serde(default)]
    pub last_failure_class: Option<String>,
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
    /// The source was already known and stopped; adding it again restarted that subscription.
    Restarted,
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

/// WP-0322 B3: `next_check_at_ms` formula, mirroring the same two gates `is_subscription_due`/
/// `is_subscription_backoff_ready` apply at dispatch time:
/// - `due_at_ms` = `last_queued_at_ms + refresh_interval_minutes` (minutes clamped to >=1, same
///   as `is_subscription_due`), or `None` when the subscription has never been queued (due
///   immediately).
/// - `backoff_at_ms` = `next_allowed_refresh_at_ms` (the exponential-backoff timestamp written by
///   `record_subscription_refresh_failure_with_error`), or `None` when not backed off.
/// - `next_check_at_ms` = the later of the two present timestamps; `None` (due now) only when
///   both are `None`. A failed source is checked at its own next try.
pub(crate) fn compute_next_check_at_ms(
    last_queued_at_ms: Option<i64>,
    refresh_interval_minutes: i64,
    next_allowed_refresh_at_ms: Option<i64>,
    consecutive_failures: i64,
) -> Option<i64> {
    if consecutive_failures > 0 && next_allowed_refresh_at_ms.is_some() {
        return next_allowed_refresh_at_ms;
    }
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

pub(crate) fn normalize_legacy_scan_limit(
    value: Option<usize>,
    default_value: usize,
    hard_max: usize,
) -> usize {
    value.unwrap_or(default_value).clamp(1, hard_max)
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

/// SQLite `is_confirmed_http_404_refresh_error`: the only refresh failure that may mark a
/// subscription `unavailable`. It names an HTTP 404 answer exactly; "not found", "unavailable" or
/// a missing video in other words is never enough, and nothing automatic ever marks `deleted`.
pub(crate) fn is_confirmed_http_404_refresh_error(error_message: Option<&str>) -> bool {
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

/// SQLite refresh back-off: five minutes, doubled with each further consecutive failure up to
/// 320 minutes, never more than a day.
pub(crate) fn youtube_refresh_backoff_ms(consecutive_failures: i64) -> i64 {
    let delay_minutes = 5_i64.saturating_mul(1_i64 << (consecutive_failures.saturating_sub(1).clamp(0, 6) as u32));
    delay_minutes.saturating_mul(60).saturating_mul(1000).min(24 * 60 * 60 * 1000)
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
