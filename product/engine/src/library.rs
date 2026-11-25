use crate::ffmpeg;
use crate::paths::AppPaths;
use crate::root_rebind;
use crate::{provider_metadata, EngineError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;
use uuid::Uuid;

pub(crate) use crate::media_probe::*;
pub use crate::media_probe::MediaProbeCausalEnvelope;
pub(crate) use crate::path_identity::{path_is_under_root, replace_root_prefix};

#[cfg(not(feature = "surreal_only"))]
#[path = "library_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[cfg(not(feature = "surreal_only"))]
#[path = "library_query.rs"]
mod canonical_query;
#[cfg(not(feature = "surreal_only"))]
pub use canonical_query::{query_collection_snapshot, query_item_ids_snapshot, query_items_by_ids, query_items_page_with_options};
#[cfg(not(feature = "surreal_only"))]
pub use canonical_query::query_items_by_ids_with_search;
pub use voxvulgi_library_query::{LibraryQueryOptions, LibrarySelectionSnapshot};
#[cfg(not(feature = "surreal_only"))]
pub(crate) use canonical_query::register_search_functions;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CachedAvailabilityObservation {
    state: String,
    observed_at_ms: i64,
}

#[derive(serde::Serialize)]
pub struct HydratedLibraryItem {
    #[serde(flatten)]
    item: LibraryItem,
    #[serde(skip_serializing_if = "Option::is_none")]
    search_match_reason: Option<voxvulgi_library_query::LibrarySearchMatchReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    availability_observation: Option<CachedAvailabilityObservation>,
}

impl HydratedLibraryItem {
    pub(crate) fn from_context(
        item: LibraryItem,
        search_match_reason: Option<voxvulgi_library_query::LibrarySearchMatchReason>,
        availability: Option<(String, i64)>,
    ) -> Self {
        Self {
            item,
            search_match_reason,
            availability_observation: availability.map(|(state, observed_at_ms)| {
                CachedAvailabilityObservation { state, observed_at_ms }
            }),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct LibraryGroupingItem {
    pub id: String,
    pub media_path: String,
    pub source_uri: Option<String>,
    pub title: String,
    pub source_type: String,
    pub canonical_service: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct LibraryCollectionSnapshot {
    pub item_ids: Vec<String>,
    pub filtered_total: usize,
    pub grouping_items: Vec<LibraryGroupingItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CanonicalMediaSource {
    pub service: String,
    pub media_id: String,
    pub canonical_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadPreflightRow {
    pub input_index: usize,
    pub url: String,
    pub status: String,
    pub service: Option<String>,
    pub media_id: Option<String>,
    pub library_item_id: Option<String>,
    pub library_title: Option<String>,
    pub media_path: Option<String>,
    pub active_job_id: Option<String>,
    pub failed_url: Option<String>,
    pub last_error: Option<String>,
    pub observation_state: Option<String>,
    pub observation_observed_at_ms: Option<i64>,
    pub observation_source: Option<String>,
    pub observation_duration_ms: Option<i64>,
    pub observation_age_ms: Option<i64>,
    pub observation_refresh_in_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadSourceClaim {
    Claimed,
    Active(String),
    Present(String),
    Missing(String),
    OperatorDeleted(String),
}

const MEDIA_PATH_RECONCILE_QUEUE_CAPACITY: usize = 128;
static MEDIA_PATH_RECONCILER: OnceLock<
    mpsc::SyncSender<(AppPaths, String, Option<MediaProbeCausalEnvelope>)>,
> = OnceLock::new();
static MEDIA_PATH_RECONCILE_PENDING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

/// Resolve a historical stored media identity to its verified active filesystem location.
/// The stored DB value remains unchanged so identity/dedupe and rollback stay stable.
pub fn resolve_media_path(paths: &AppPaths, stored_path: &str) -> Result<PathBuf> {
    root_rebind::resolve_active_alias_path(paths, Path::new(stored_path.trim()), false)
}

pub fn canonical_media_source(raw_url: &str) -> Option<CanonicalMediaSource> {
    let trimmed = raw_url.trim();
    if let Some(media_id) = crate::subscriptions::youtube_video_id_from_url(trimmed) {
        return Some(CanonicalMediaSource {
            service: "youtube".to_string(),
            canonical_url: format!("https://www.youtube.com/watch?v={media_id}"),
            media_id,
        });
    }
    let mut parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    parsed.set_fragment(None);
    let host = parsed
        .host_str()?
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    parsed.set_host(Some(&host)).ok()?;
    if host == "instagram.com" || host.ends_with(".instagram.com") {
        let asset_index = parsed
            .query_pairs()
            .find(|(key, _)| key == "vv_asset")
            .and_then(|(_, value)| value.parse::<usize>().ok());
        let segments = parsed
            .path_segments()
            .map(|parts| parts.filter(|part| !part.is_empty()).collect::<Vec<_>>())
            .unwrap_or_default();
        if segments.len() >= 2
            && matches!(
                segments[0].to_ascii_lowercase().as_str(),
                "p" | "reel" | "reels" | "tv"
            )
        {
            let shortcode = segments[1].to_string();
            let media_id = asset_index
                .map(|index| format!("post:{shortcode}:asset:{index}"))
                .unwrap_or_else(|| format!("post:{shortcode}"));
            let canonical_url = asset_index
                .map(|index| format!("https://www.instagram.com/p/{shortcode}/?vv_asset={index}"))
                .unwrap_or_else(|| format!("https://www.instagram.com/p/{shortcode}/"));
            return Some(CanonicalMediaSource {
                service: "instagram".to_string(),
                media_id,
                canonical_url,
            });
        }
        if segments.len() >= 3 && segments[0].eq_ignore_ascii_case("stories") {
            let story_id = segments[2].to_string();
            let media_id = asset_index
                .map(|index| format!("story:{story_id}:asset:{index}"))
                .unwrap_or_else(|| format!("story:{story_id}"));
            let canonical_url = asset_index
                .map(|index| {
                    format!(
                        "https://www.instagram.com/stories/{}/{story_id}/?vv_asset={index}",
                        segments[1]
                    )
                })
                .unwrap_or_else(|| {
                    format!(
                        "https://www.instagram.com/stories/{}/{story_id}/",
                        segments[1]
                    )
                });
            return Some(CanonicalMediaSource {
                service: "instagram".to_string(),
                media_id,
                canonical_url,
            });
        }
        if let Some(profile) = segments.first() {
            let profile = profile.to_ascii_lowercase();
            return Some(CanonicalMediaSource {
                service: "instagram".to_string(),
                media_id: format!("profile:{profile}"),
                canonical_url: format!("https://www.instagram.com/{profile}/"),
            });
        }
    }
    if host == "tiktok.com" || host.ends_with(".tiktok.com") {
        let segments = parsed
            .path_segments()
            .map(|parts| parts.filter(|part| !part.is_empty()).collect::<Vec<_>>())
            .unwrap_or_default();
        if let Some(video_index) = segments
            .iter()
            .position(|segment| segment.eq_ignore_ascii_case("video"))
        {
            if let Some(video_id) = segments.get(video_index + 1) {
                let video_id = video_id.trim();
                if !video_id.is_empty() {
                    let handle = segments
                        .first()
                        .copied()
                        .filter(|segment| segment.starts_with('@'))
                        .unwrap_or("@video");
                    return Some(CanonicalMediaSource {
                        service: "tiktok".to_string(),
                        media_id: format!("video:{video_id}"),
                        canonical_url: format!("https://www.tiktok.com/{handle}/video/{video_id}"),
                    });
                }
            }
        }
        if let Some(handle) = segments
            .first()
            .copied()
            .filter(|segment| segment.starts_with('@') && segment.len() > 1)
        {
            let handle = handle.to_ascii_lowercase();
            return Some(CanonicalMediaSource {
                service: "tiktok".to_string(),
                media_id: format!("profile:{}", handle.trim_start_matches('@')),
                canonical_url: format!("https://www.tiktok.com/{handle}"),
            });
        }
    }
    let canonical_url = parsed.to_string();
    Some(CanonicalMediaSource {
        service: "web".to_string(),
        media_id: canonical_url.clone(),
        canonical_url,
    })
}

const LEGACY_SOURCE_CANDIDATES_SQL: &str = r#"
WITH candidates AS MATERIALIZED (
  SELECT rowid AS source_rowid, source_uri, created_at_ms
  FROM library_item INDEXED BY idx_library_item_source_uri_created
  WHERE source_uri=?1 OR source_uri LIKE ?2 ESCAPE '\'
  ORDER BY created_at_ms DESC, rowid DESC
  LIMIT 50
)
SELECT li.id, c.source_uri
FROM candidates c
JOIN library_item li ON li.rowid=c.source_rowid
ORDER BY c.created_at_ms DESC, c.source_rowid DESC
"#;

pub(crate) fn source_membership_kind(source_url: &str, source: &CanonicalMediaSource) -> &'static str {
    let lower = source_url.trim().to_ascii_lowercase();
    if matches!(source.service.as_str(), "instagram" | "tiktok") {
        "profile_page"
    } else if lower.contains("/playlist") || lower.contains("list=") {
        "playlist"
    } else if lower.trim_end_matches('/').ends_with("/shorts") {
        "shorts_page"
    } else if lower.trim_end_matches('/').ends_with("/videos") {
        "videos_page"
    } else if canonical_media_source(source_url)
        .map(|value| value.service == source.service && value.media_id == source.media_id)
        .unwrap_or(false)
    {
        "direct_video"
    } else {
        "channel_page"
    }
}

// Owned only by one in-process preflight batch; never serialized or constructed by callers.
pub(crate) struct DownloadClaimMissEvidence {
    database: PathBuf,
    sqlite_path: String,
    source: CanonicalMediaSource,
    source_url: String,
    version: (i64, i64),
}

const PREFLIGHT_IDENTITY_CHUNK: usize = 64;
type PreflightIdentityRow = (Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>, bool);
type PreflightIdentitySnapshot = (Option<String>, PreflightIdentityRow);

// Patterns are compiled before admission. Unsupported IDs retain the single-source oracle.
fn preflight_legacy_patterns(sources: &[(usize, CanonicalMediaSource, String)]) -> Option<(Vec<usize>, regex::bytes::RegexSet)> {
    let indices = sources.iter().enumerate().filter_map(|(index, (_, source, _))| {
        (source.service == "youtube" && !source.media_id.is_empty() && source.media_id.len() <= 256
            && source.media_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then_some(index)
    }).collect::<Vec<_>>();
    if indices.is_empty() { return None; }
    let patterns = indices.iter().map(|&index| regex::escape(&sources[index].1.media_id)).collect::<Vec<_>>();
    regex::bytes::RegexSetBuilder::new(patterns).case_insensitive(true).unicode(false).build().ok().map(|set| (indices, set))
}

// Outer None means skipped because already linked; Some(None) is a proven miss in this snapshot.
type PreparedLegacyCandidates = Vec<Option<Option<String>>>;

// One rebuild per canonical source generation, not one disk scan per unseen video.
// This cache is candidate acceleration only: SQLite still applies the exact raw50
// predicate and decodes every selected ID/URI before canonical identity validation.
const LEGACY_LOOKUP_MAX_BYTES: usize = 384 * 1024 * 1024;
struct LegacyLookupIndex {
    rowids: Vec<i64>,
    triples: HashMap<u32, Vec<u32>>,
    exact: HashMap<u64, Vec<u32>>,
}
struct LegacyLookupCache {
    path: String,
    version: (i64, i64),
    index: Option<Arc<LegacyLookupIndex>>,
}
fn legacy_lookup_cache() -> &'static Mutex<Option<LegacyLookupCache>> {
    static CACHE: OnceLock<Mutex<Option<LegacyLookupCache>>> = OnceLock::new();
    CACHE.get_or_init(||Mutex::new(None))
}
fn legacy_lookup_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash=std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hash);hash.finish()
}
fn legacy_lookup_triple(bytes: &[u8]) -> u32 {
    ((bytes[0].to_ascii_lowercase() as u32)<<16)
        | ((bytes[1].to_ascii_lowercase() as u32)<<8) | bytes[2].to_ascii_lowercase() as u32
}
fn legacy_lookup_supported(source: &CanonicalMediaSource) -> bool {
    source.media_id.len()>=3 && source.media_id.len()<=256
        && source.media_id.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'_' || b==b'-')
}

struct PreparedPreflightChunk {
    version:(i64,i64),
    initial_links:Vec<Option<String>>,
    // Retain raw-data errors until snapshot freshness has been validated, too.
    candidates:Result<PreparedLegacyCandidates>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SourceIdentityProjection {
    pub library_item_id: Option<String>,
    pub media_path: Option<String>,
    pub file_status: Option<String>,
    pub file_redownload_authorized_job_id: Option<String>,
}

struct PreparedSourceResolution {
    candidate: Option<Option<String>>,
    projection: Option<SourceIdentityProjection>,
}

// One readonly snapshot only; this authority is never serialized or cached across requests.
pub(crate) struct PreparedSourceIdentity {
    database: PathBuf,
    sqlite_path: String,
    source: CanonicalMediaSource,
    source_url: String,
    version: (i64, i64),
    initial_link: Option<String>,
    resolved: Result<PreparedSourceResolution>,
}
impl PreparedSourceIdentity {
    pub(crate) fn projection(&self) -> Option<&SourceIdentityProjection> {
        self.resolved.as_ref().ok().and_then(|value| value.projection.as_ref())
    }
}

pub const LIBRARY_FILE_STATUS_AVAILABLE: &str = "available";
pub const LIBRARY_FILE_STATUS_DELETE_PENDING: &str = "delete_pending";
pub const LIBRARY_FILE_STATUS_OPERATOR_DELETED: &str = "operator_deleted";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryFileDeleteResult {
    pub item_id: String,
    pub title: Option<String>,
    pub media_path: Option<String>,
    pub outcome: String,
    pub message: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct LibraryRemovalEvent {
    id: i64,
    item_id: String,
    title: String,
    removed_at_ms: Option<i64>,
    delete_method: Option<String>,
    restored_at_ms: Option<i64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct LibraryRemovalPage {
    items: Vec<LibraryRemovalEvent>,
    total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryFileDeleteReceipt {
    pub mode: String,
    pub requested: usize,
    pub deleted: usize,
    pub already_deleted: usize,
    pub failed: usize,
    pub results: Vec<LibraryFileDeleteResult>,
}

#[derive(Debug, Clone)]
pub struct OperatorDeletedRedownloadTarget {
    pub item_id: String,
    pub title: String,
    pub source_url: String,
    pub output_dir: String,
}

const MAX_LIBRARY_FILE_ACTION_ITEMS: usize = 500;

const THUMB_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;
const THUMB_CACHE_MAX_AGE_DAYS: i64 = 45;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryItem {
    pub id: String,
    pub created_at_ms: i64,
    pub source_type: String,
    pub source_uri: String,
    pub title: String,
    #[serde(default)]
    pub title_provenance: Option<provider_metadata::DisplayTitleProvenance>,
    #[serde(default)]
    pub title_problem: Option<String>,
    pub media_path: String,
    pub duration_ms: Option<i64>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub container: Option<String>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub thumbnail_path: Option<String>,
    #[serde(default = "default_library_file_status")]
    pub file_status: String,
    pub file_status_changed_at_ms: Option<i64>,
    pub file_status_change_source: Option<String>,
    pub file_delete_method: Option<String>,
    pub file_redownload_authorized_job_id: Option<String>,
    /// Durable direct-download classification. `None` is intentionally unknown, never inferred
    /// from a media path or source URL by library consumers.
    pub lineage_service: Option<String>,
    pub lineage_origin_kind: Option<String>,
    pub lineage_work_track: Option<String>,
    /// Service used by the canonical Media Library source filter. Download lineage wins, then an
    /// exact linked source identity. `None` means local/unclassified; it is never inferred from a
    /// storage-folder name.
    #[serde(default)]
    pub canonical_service: Option<String>,
}

fn default_library_file_status() -> String {
    "available".to_string()
}

/// Canonical classification captured at the direct-download execution boundary.
///
/// These values are stored with the resulting library item because terminal job rows are cleaned
/// up over time. Consumers must treat a missing lineage row as unknown, not as a single video.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DownloadLineageClassification {
    pub service: String,
    pub origin_kind: String,
    pub work_track: String,
}

#[derive(Debug, Clone)]
pub struct DownloadLineageInput {
    pub item_id: String,
    pub source_job_id: String,
    pub source_batch_id: Option<String>,
    pub source_subscription_id: Option<String>,
    pub classification: DownloadLineageClassification,
    pub item_created_at_ms: i64,
}

/// Source context required when a completed download first enters the library. The item ID and
/// creation timestamp are generated by the import itself, then the library item, ingest
/// provenance, source-job link, and canonical lineage are committed in one SQLite transaction.
#[derive(Debug, Clone)]
pub struct DownloadedFileLineageInput {
    pub source_job_id: String,
    pub source_job_attempt_no: Option<u32>,
    pub source_batch_id: Option<String>,
    pub source_subscription_id: Option<String>,
    pub classification: DownloadLineageClassification,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadLineageBackfillState {
    pub complete: bool,
    pub has_more: bool,
    pub cursor_job_rowid: i64,
    pub remaining_candidates: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeSingleHistoryPage {
    pub canonical_total: usize,
    /// Canonical items after the supplied plain-text search has been applied.
    pub filtered_total: usize,
    /// Loaded independently because proving this diagnostic count requires a full legacy-library
    /// scan. `None` keeps the primary canonical history page bounded and immediately usable.
    pub unclassified_total: Option<usize>,
    pub items: Vec<LibraryItem>,
    pub backfill: DownloadLineageBackfillState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryPage {
    /// Number of canonical rows matching the supplied backend predicates, independent of page size.
    pub filtered_total: usize,
    pub items: Vec<LibraryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryItemTransferSummary {
    pub source_library_id: String,
    pub target_library_id: String,
    pub mode: String,
    pub items_matched: usize,
    pub items_copied: usize,
    pub items_moved: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailCacheStatus {
    pub cache_dir: String,
    pub total_bytes: u64,
    pub total_files: usize,
    pub max_bytes: u64,
    pub max_age_days: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThumbnailCacheClearSummary {
    pub removed_entries: usize,
    pub removed_bytes: u64,
}

pub(crate) fn thumbnail_cache_path(paths: &AppPaths, item_id: &str) -> PathBuf {
    paths
        .thumbnail_cache_dir()
        .join(thumbnail_cache_file_name(item_id))
}

pub(crate) fn thumbnail_timestamp_seconds(duration_ms: Option<i64>) -> f64 {
    match duration_ms {
        Some(ms) if ms > 0 => {
            let dur_s = (ms as f64) / 1000.0;
            (dur_s * 0.10).min(5.0).max(0.0)
        }
        _ => 0.0,
    }
}

#[cfg(not(feature = "surreal_only"))]
pub fn list_items(paths: &AppPaths, limit: usize, offset: usize) -> Result<Vec<LibraryItem>> {
    sqlite::list_items_by_file_status(paths, limit, offset, Some("available"))
}

fn library_list_by_file_status_sql(normalized_status: &str) -> String {
    let (predicate, order_by) = match normalized_status {
        "available" => (
            "library_item.file_status = 'available'",
            "library_item.created_at_ms DESC",
        ),
        "operator_deleted" => (
            "library_item.file_status IN ('operator_deleted', 'delete_pending')",
            "library_item.created_at_ms DESC",
        ),
        "all" => (
            "1 = 1",
            "CASE WHEN library_item.file_status = 'available' THEN 0 ELSE 1 END ASC, \
             library_item.created_at_ms DESC",
        ),
        _ => unreachable!("library status is normalized before SQL selection"),
    };
    format!(
        r#"
SELECT
  library_item.id,
  library_item.created_at_ms,
  library_item.source_type,
  library_item.source_uri,
  library_item.title,
  library_item.media_path,
  library_item.duration_ms,
  library_item.width,
  library_item.height,
  library_item.container,
  library_item.video_codec,
  library_item.audio_codec,
  library_item.thumbnail_path,
  library_download_lineage.service,
  library_download_lineage.origin_kind,
  library_download_lineage.work_track,
  library_item.file_status,
  library_item.file_status_changed_at_ms,
  library_item.file_status_change_source,
  library_item.file_delete_method,
  library_item.file_redownload_authorized_job_id
FROM library_item
LEFT JOIN library_download_lineage ON library_download_lineage.item_id = library_item.id
WHERE {predicate}
ORDER BY {order_by}
LIMIT ?1 OFFSET ?2
"#,
    )
}

/// Build SQLite `LIKE ... ESCAPE '|'` prefix patterns matching every equivalent stored form of
/// `dir` followed by a path separator. See [`list_items_under_dir_bounded`] for why each form is
/// needed. The prefix is escaped for LIKE wildcards; the trailing separator is intentionally NOT
/// escaped (it must match a real separator character in the stored path).
fn like_prefix_patterns(dir: &str) -> Vec<String> {
    let base = dir.trim_end_matches(|c| c == '\\' || c == '/');
    if base.is_empty() {
        return Vec::new();
    }

    let backslash = base.replace('/', "\\");
    let forward = base.replace('\\', "/");

    let mut forms: Vec<String> = vec![backslash.clone(), forward];
    // Windows verbatim (extended-length) forms produced by `std::fs::canonicalize`.
    if !backslash.starts_with("\\\\?\\") {
        if let Some(unc_tail) = backslash.strip_prefix("\\\\") {
            // UNC share `\\server\share\...` canonicalizes to `\\?\UNC\server\share\...`.
            forms.push(format!("\\\\?\\UNC\\{unc_tail}"));
        } else {
            // Drive path `C:\...` canonicalizes to `\\?\C:\...`.
            forms.push(format!("\\\\?\\{backslash}"));
        }
    }

    let mut patterns: Vec<String> = Vec::new();
    for form in &forms {
        for sep in ['\\', '/'] {
            let pattern = format!("{}{}%", escape_like_pipe(form), sep);
            if !patterns.contains(&pattern) {
                patterns.push(pattern);
            }
        }
    }
    patterns
}

const DOWNLOAD_LINEAGE_BACKFILL_CURSOR_KEY: &str =
    "library_download_lineage_backfill_v1_last_job_rowid";
const MAX_DOWNLOAD_LINEAGE_BACKFILL_BATCH: usize = 500;
const MAX_YOUTUBE_SINGLE_HISTORY_PAGE: usize = 500;

#[derive(Debug)]
struct DownloadLineageBackfillCandidate {
    rowid: i64,
    job_id: String,
    item_id: String,
    batch_id: Option<String>,
    params_json: String,
    item_created_at_ms: i64,
}

#[derive(Debug, Deserialize)]
struct StoredDownloadDirectUrlParams {
    url: String,
    #[serde(default)]
    subscription_id: Option<String>,
}

/// Classify a direct-download input from its execution context. This deliberately does not look
/// at destination folders, library titles, or prior UI projections: those are derived state and
/// caused the original single-video history leak.
pub fn classify_direct_download_execution(
    url: &str,
    source_subscription_id: Option<&str>,
) -> Option<DownloadLineageClassification> {
    let parsed = url.trim().parse::<ureq::http::Uri>().ok()?;
    let host = parsed.authority()?.host().to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let path = parsed.path().to_ascii_lowercase();
    let query = parsed.query().unwrap_or_default().to_ascii_lowercase();
    let is_subscription = source_subscription_id.is_some_and(|id| !id.trim().is_empty());
    let is_youtube = host == "youtube.com"
        || host == "www.youtube.com"
        || host == "m.youtube.com"
        || host == "music.youtube.com"
        || host == "youtu.be"
        || host.ends_with(".youtube.com");

    if is_youtube {
        let origin_kind = if is_subscription {
            "subscription"
        } else if host == "youtu.be"
            || path.starts_with("/watch")
            || path.starts_with("/shorts/")
            || path.starts_with("/live/")
        {
            // A watch URL with a `list` parameter remains a submitted individual video. This
            // mirrors the downloader's existing single-file routing rather than silently
            // converting it to a playlist based on display/query heuristics.
            "single"
        } else if path.starts_with("/playlist")
            || query.split('&').any(|part| part.starts_with("list="))
        {
            "playlist"
        } else if path.starts_with("/@")
            || path.starts_with("/channel/")
            || path.starts_with("/c/")
            || path.starts_with("/user/")
        {
            "channel"
        } else {
            "other"
        };
        return Some(DownloadLineageClassification {
            service: "youtube".to_string(),
            origin_kind: origin_kind.to_string(),
            // Foreground playlist/channel submissions are intentionally still part of the
            // YouTube single-download track. Only `origin_kind=single` enters single history.
            work_track: if is_subscription {
                "youtube_recurring"
            } else {
                "youtube_single"
            }
            .to_string(),
        });
    }

    let is_instagram =
        host == "instagram.com" || host == "www.instagram.com" || host.ends_with(".instagram.com");
    if is_instagram {
        let origin_kind = if is_subscription {
            "subscription"
        } else if path.starts_with("/p/")
            || path.starts_with("/reel/")
            || path.starts_with("/reels/")
            || path.starts_with("/tv/")
        {
            "single"
        } else {
            "profile"
        };
        return Some(DownloadLineageClassification {
            service: "instagram".to_string(),
            origin_kind: origin_kind.to_string(),
            work_track: if is_subscription {
                "instagram_recurring"
            } else {
                "instagram_single"
            }
            .to_string(),
        });
    }

    let is_tiktok = host == "tiktok.com"
        || host == "www.tiktok.com"
        || host == "m.tiktok.com"
        || host == "vm.tiktok.com"
        || host == "vt.tiktok.com"
        || host.ends_with(".tiktok.com");
    if is_tiktok {
        let origin_kind = if is_subscription {
            "subscription"
        } else if path.contains("/video/") {
            "single"
        } else {
            "profile"
        };
        return Some(DownloadLineageClassification {
            service: "tiktok".to_string(),
            origin_kind: origin_kind.to_string(),
            work_track: if is_subscription {
                "tiktok_recurring"
            } else {
                "tiktok_single"
            }
            .to_string(),
        });
    }

    Some(DownloadLineageClassification {
        service: "other_video".to_string(),
        origin_kind: if is_subscription {
            "subscription"
        } else {
            "single"
        }
        .to_string(),
        work_track: "other_video".to_string(),
    })
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FallbackResyncReport {
    pub configured_root: String,
    pub configured_reachable: bool,
    pub considered: usize,
    pub moved: usize,
    pub skipped_existing_target: usize,
    pub skipped_missing_source: usize,
    pub errors: usize,
    pub manifest_path: Option<String>,
}

pub(crate) fn sha256_of_file(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Escape a literal string for use in a SQLite `LIKE ... ESCAPE '|'` pattern. `|` is a
/// reserved Windows path char so it can never appear in a real media path.
fn escape_like_pipe(value: &str) -> String {
    value
        .replace('|', "||")
        .replace('%', "|%")
        .replace('_', "|_")
}

/// Import a completed direct download and publish every database-side identity/provenance row as
/// one atomic handoff. A crash or SQLite error cannot leave a visible library item without the
/// canonical lineage required by single-video history and scheduler-track consumers.
pub struct PhysicalOutputGuard {
    key: String,
}

fn physical_output_key(path: &Path) -> Result<String> {
    let path = match path.canonicalize() {
        Ok(canonical) => canonical,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = path.parent().ok_or_else(|| EngineError::InstallFailed("output has no parent".into()))?.canonicalize()?;
            parent.join(path.file_name().ok_or_else(|| EngineError::InstallFailed("output has no filename".into()))?)
        }
        Err(error) => return Err(error.into()),
    };
    let key = path.to_string_lossy().to_string();
    Ok(if cfg!(windows) { key.to_lowercase() } else { key })
}

fn physical_output_owners() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static OWNERS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    OWNERS.get_or_init(Default::default)
}

impl PhysicalOutputGuard {
    pub(crate) fn acquire(path: &Path) -> Result<Self> {
        let key = physical_output_key(path)?;
        let mut owners = physical_output_owners().lock().map_err(|_| EngineError::InstallFailed("output publication lock poisoned".into()))?;
        if !owners.insert(key.clone()) {
            return Err(EngineError::InstallFailed("physical output is being published by another transfer; retry after it settles".into()));
        }
        Ok(Self { key })
    }

    fn verify(&self, path: &Path) -> Result<()> {
        if self.key != physical_output_key(path)? {
            return Err(EngineError::InstallFailed("output publication guard does not match path".into()));
        }
        Ok(())
    }
}

impl Drop for PhysicalOutputGuard {
    fn drop(&mut self) {
        if let Ok(mut owners) = physical_output_owners().lock() { owners.remove(&self.key); }
    }
}

pub(crate) fn prepare_media_item(
    paths: &AppPaths,
    media_path: &Path,
    source_type: &str,
    source_uri: &str,
    title_hint: Option<&str>,
) -> Result<LibraryItem> {
    prepare_media_item_with_import_scope(paths, media_path, source_type, source_uri, title_hint, false)
}

pub(crate) fn prepare_isolated_local_media_item(
    paths: &AppPaths,
    media_path: &Path,
    source_uri: &str,
) -> Result<LibraryItem> {
    prepare_media_item_with_import_scope(paths, media_path, "local_file", source_uri, None, true)
}

fn prepare_media_item_with_import_scope(
    paths: &AppPaths,
    media_path: &Path,
    source_type: &str,
    source_uri: &str,
    title_hint: Option<&str>,
    isolated_import: bool,
) -> Result<LibraryItem> {
    let id = Uuid::new_v4().to_string();
    let created_at_ms = now_ms();
    let title = title_hint
        .and_then(|s| {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
        .or_else(|| {
            media_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "Untitled".to_string());
    let media_path_str = media_path.to_string_lossy().to_string();

    let derived_dir = paths.derived_item_dir(&id);
    std::fs::create_dir_all(&derived_dir)?;

    // Import should remain possible even when ffmpeg/ffprobe is not installed. Metadata and
    // thumbnails are best-effort.
    let probe_result = if isolated_import {
        ffmpeg::probe_isolated_import(paths, media_path)
    } else {
        ffmpeg::probe(paths, media_path)
    };
    let probe = match probe_result {
        Ok(v) => v,
        Err(crate::EngineError::ExternalToolMissing { .. }) => ffmpeg::MediaProbe {
            duration_ms: None,
            container: None,
            video_codec: None,
            audio_codec: None,
            width: None,
            height: None,
            video_stream_count: 0,
            audio_stream_count: 0,
            audio_streams: Vec::new(),
            subtitle_streams: Vec::new(),
        },
        Err(crate::EngineError::ExternalToolFailed { .. }) => ffmpeg::MediaProbe {
            duration_ms: None,
            container: None,
            video_codec: None,
            audio_codec: None,
            width: None,
            height: None,
            video_stream_count: 0,
            audio_stream_count: 0,
            audio_streams: Vec::new(),
            subtitle_streams: Vec::new(),
        },
        Err(e) => return Err(e),
    };

    let thumbnail_path = thumbnail_cache_path(paths, &id);
    let timestamp_seconds = thumbnail_timestamp_seconds(probe.duration_ms);

    let thumbnail_result = if isolated_import {
        ffmpeg::generate_isolated_import_thumbnail(paths, media_path, &thumbnail_path, timestamp_seconds)
    } else {
        ffmpeg::generate_thumbnail(paths, media_path, &thumbnail_path, timestamp_seconds)
    };
    let thumbnail_path_str =
        match thumbnail_result {
            Ok(()) => Some(thumbnail_path.to_string_lossy().to_string()),
            Err(crate::EngineError::ExternalToolMissing { .. }) => None,
            Err(crate::EngineError::ExternalToolFailed { .. }) => None,
            Err(_) => None,
        };
    if !isolated_import {
        request_thumbnail_cache_maintenance(paths);
    }

    Ok(LibraryItem {
        id,
        created_at_ms,
        source_type: source_type.to_string(),
        source_uri: source_uri.to_string(),
        title,
        title_provenance: None,
        title_problem: None,
        media_path: media_path_str,
        duration_ms: probe.duration_ms,
        width: probe.width,
        height: probe.height,
        container: probe.container,
        video_codec: probe.video_codec,
        audio_codec: probe.audio_codec,
        thumbnail_path: thumbnail_path_str,
        file_status: default_library_file_status(),
        file_status_changed_at_ms: None,
        file_status_change_source: None,
        file_delete_method: None,
        file_redownload_authorized_job_id: None,
        lineage_service: None,
        lineage_origin_kind: None,
        lineage_work_track: None,
        canonical_service: None,
    })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub fn derived_dir_for_item(paths: &AppPaths, item_id: &str) -> PathBuf {
    paths.derived_item_dir(item_id)
}

pub fn thumbnail_cache_status(paths: &AppPaths) -> Result<ThumbnailCacheStatus> {
    paths.ensure_dirs()?;
    let cache_dir = paths.thumbnail_cache_dir();
    let mut total_bytes = 0_u64;
    let mut total_files = 0_usize;

    if cache_dir.exists() {
        let entries = std::fs::read_dir(&cache_dir)?;
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            total_files += 1;
            total_bytes = total_bytes.saturating_add(meta.len());
        }
    }

    Ok(ThumbnailCacheStatus {
        cache_dir: cache_dir.to_string_lossy().to_string(),
        total_bytes,
        total_files,
        max_bytes: THUMB_CACHE_MAX_BYTES,
        max_age_days: THUMB_CACHE_MAX_AGE_DAYS,
    })
}

pub fn clear_thumbnail_cache(paths: &AppPaths) -> Result<ThumbnailCacheClearSummary> {
    paths.ensure_dirs()?;
    let cache_dir = paths.thumbnail_cache_dir();
    if !cache_dir.exists() {
        return Ok(ThumbnailCacheClearSummary {
            removed_entries: 0,
            removed_bytes: 0,
        });
    }

    let mut removed_entries = 0_usize;
    let mut removed_bytes = 0_u64;
    let entries = std::fs::read_dir(&cache_dir)?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if std::fs::remove_file(&path).is_ok() {
            removed_entries += 1;
            removed_bytes = removed_bytes.saturating_add(bytes);
        }
    }

    Ok(ThumbnailCacheClearSummary {
        removed_entries,
        removed_bytes,
    })
}

fn thumbnail_cache_file_name(item_id: &str) -> String {
    let mut out = String::with_capacity(item_id.len());
    for ch in item_id.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let mut trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        trimmed = "item".to_string();
    }
    if trimmed.len() > 80 {
        trimmed.truncate(80);
    }
    format!("{trimmed}.jpg")
}

static THUMBNAIL_CACHE_MAINTENANCE: OnceLock<Option<mpsc::SyncSender<AppPaths>>> = OnceLock::new();
const THUMBNAIL_CACHE_MAINTENANCE_INTERVAL: Duration = Duration::from_secs(30);

pub(crate) fn request_thumbnail_cache_maintenance(paths: &AppPaths) {
    let sender = THUMBNAIL_CACHE_MAINTENANCE.get_or_init(|| {
        spawn_thumbnail_cache_maintenance(THUMBNAIL_CACHE_MAINTENANCE_INTERVAL, |paths| {
            prune_thumbnail_cache(&paths, THUMB_CACHE_MAX_BYTES, THUMB_CACHE_MAX_AGE_DAYS);
        })
    });
    if let Some(sender) = sender {
        // A pending sweep already covers new thumbnails. Never wait for filesystem cleanup.
        let _ = sender.try_send(paths.clone());
    }
}

fn spawn_thumbnail_cache_maintenance(
    interval: Duration,
    mut prune: impl FnMut(AppPaths) + Send + 'static,
) -> Option<mpsc::SyncSender<AppPaths>> {
    let (sender, receiver) = mpsc::sync_channel::<AppPaths>(1);
    std::thread::Builder::new()
        .name("thumbnail-cache-maintenance".into())
        .spawn(move || {
            let mut next = receiver.recv().ok();
            while let Some(paths) = next {
                prune(paths);
                let next_sweep = Instant::now() + interval;
                // Coalesce requests while cooling down; the mailbox and worker count stay bounded.
                let mut pending = None;
                loop {
                    let remaining = next_sweep.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    match receiver.recv_timeout(remaining) {
                        Ok(paths) => pending = Some(paths),
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                next = pending.or_else(|| receiver.recv().ok());
            }
        })
        .ok()?;
    Some(sender)
}

fn prune_thumbnail_cache(paths: &AppPaths, max_bytes: u64, max_age_days: i64) {
    let cache_dir = paths.thumbnail_cache_dir();
    if !cache_dir.exists() {
        return;
    }

    let now = SystemTime::now();
    let max_age_secs = (max_age_days.max(1) as u64)
        .saturating_mul(24)
        .saturating_mul(60)
        .saturating_mul(60);

    struct Entry {
        path: PathBuf,
        bytes: u64,
        modified: SystemTime,
    }

    let mut entries: Vec<Entry> = Vec::new();
    let mut total_bytes = 0_u64;

    let Ok(iter) = std::fs::read_dir(&cache_dir) else {
        return;
    };
    for entry in iter.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let age_secs = now
            .duration_since(modified)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if age_secs > max_age_secs {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let bytes = meta.len();
        total_bytes = total_bytes.saturating_add(bytes);
        entries.push(Entry {
            path,
            bytes,
            modified,
        });
    }

    if total_bytes <= max_bytes {
        return;
    }

    entries.sort_by_key(|entry| entry.modified);
    for entry in entries {
        if total_bytes <= max_bytes {
            break;
        }
        if std::fs::remove_file(&entry.path).is_ok() {
            total_bytes = total_bytes.saturating_sub(entry.bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use filetime::{set_file_mtime, FileTime};


    #[test]
    fn direct_download_classification_keeps_foreground_collections_out_of_single_history() {
        let single =
            classify_direct_download_execution("https://www.youtube.com/shorts/short-id", None)
                .expect("shorts classification");
        assert_eq!(single.service, "youtube");
        assert_eq!(single.origin_kind, "single");
        assert_eq!(single.work_track, "youtube_single");

        let playlist =
            classify_direct_download_execution("https://www.youtube.com/playlist?list=PL123", None)
                .expect("playlist classification");
        assert_eq!(playlist.origin_kind, "playlist");
        assert_eq!(playlist.work_track, "youtube_single");

        let channel = classify_direct_download_execution("https://www.youtube.com/@voxvulgi", None)
            .expect("channel classification");
        assert_eq!(channel.origin_kind, "channel");
        assert_eq!(channel.work_track, "youtube_single");

        let subscription = classify_direct_download_execution(
            "https://www.youtube.com/watch?v=sub-id",
            Some("subscription-id"),
        )
        .expect("subscription classification");
        assert_eq!(subscription.origin_kind, "subscription");
        assert_eq!(subscription.work_track, "youtube_recurring");

        let instagram =
            classify_direct_download_execution("https://www.instagram.com/reel/ABC123/", None)
                .expect("instagram classification");
        assert_eq!(instagram.service, "instagram");
        assert_eq!(instagram.work_track, "instagram_single");

        let tiktok = classify_direct_download_execution(
            "https://www.tiktok.com/@creator/video/7481234567890123456",
            Some("tiktok-subscription"),
        )
        .expect("tiktok classification");
        assert_eq!(tiktok.service, "tiktok");
        assert_eq!(tiktok.origin_kind, "subscription");
        assert_eq!(tiktok.work_track, "tiktok_recurring");
    }

    #[test]
    fn canonical_tiktok_identity_uses_stable_video_id_not_mutable_handle() {
        let first = canonical_media_source(
            "https://www.tiktok.com/@old_handle/video/7481234567890123456?lang=en",
        )
        .expect("first identity");
        let renamed =
            canonical_media_source("https://www.tiktok.com/@new_handle/video/7481234567890123456")
                .expect("renamed identity");
        assert_eq!(first.service, "tiktok");
        assert_eq!(first.media_id, "video:7481234567890123456");
        assert_eq!(first.media_id, renamed.media_id);
    }

    #[test]
    fn canonical_instagram_carousel_assets_are_stable_and_distinct() {
        let first = canonical_media_source("https://www.instagram.com/p/ABC123/?vv_asset=0")
            .expect("first asset");
        let second = canonical_media_source(
            "https://instagram.com/reel/ABC123/?vv_asset=1&utm_source=share",
        )
        .expect("second asset");
        assert_eq!(first.service, "instagram");
        assert_eq!(first.media_id, "post:ABC123:asset:0");
        assert_eq!(second.media_id, "post:ABC123:asset:1");
        assert_ne!(first.media_id, second.media_id);
    }

    #[test]
    fn thumbnail_cache_file_name_is_sanitized() {
        let key = thumbnail_cache_file_name("  ab/cd:ef?gh  ");
        assert_eq!(key, "ab_cd_ef_gh.jpg");
    }

    #[test]
    fn thumbnail_cache_maintenance_coalesces_while_cleanup_is_blocked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        let (entered, observed) = mpsc::channel();
        let (release, blocked) = mpsc::channel();
        let sender = spawn_thumbnail_cache_maintenance(Duration::ZERO, move |_| {
            entered.send(()).expect("observe worker");
            let _ = blocked.recv_timeout(Duration::from_secs(5));
        }).expect("start maintenance");

        sender.try_send(paths.clone()).expect("first request");
        observed.recv_timeout(Duration::from_secs(2)).expect("cleanup entered");
        sender.try_send(paths.clone()).expect("one pending sweep");
        for _ in 0..100 {
            assert!(matches!(sender.try_send(paths.clone()), Err(mpsc::TrySendError::Full(_))));
        }
        assert!(observed.try_recv().is_err(), "only one cleanup can run");
        release.send(()).expect("release first cleanup");
        observed.recv_timeout(Duration::from_secs(2)).expect("pending sweep runs");
        drop(sender);
        release.send(()).expect("release pending cleanup");
    }

    #[test]
    fn prune_thumbnail_cache_evicts_oldest_first() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("dirs");
        let cache = paths.thumbnail_cache_dir();

        let old = cache.join("old.jpg");
        let mid = cache.join("mid.jpg");
        let fresh = cache.join("fresh.jpg");
        std::fs::write(&old, vec![1_u8; 60]).expect("old");
        std::fs::write(&mid, vec![2_u8; 60]).expect("mid");
        std::fs::write(&fresh, vec![3_u8; 60]).expect("fresh");

        let now = std::time::SystemTime::now();
        set_file_mtime(
            &old,
            FileTime::from_system_time(
                now.checked_sub(std::time::Duration::from_secs(300))
                    .expect("old ts"),
            ),
        )
        .expect("set old");
        set_file_mtime(
            &mid,
            FileTime::from_system_time(
                now.checked_sub(std::time::Duration::from_secs(200))
                    .expect("mid ts"),
            ),
        )
        .expect("set mid");
        set_file_mtime(
            &fresh,
            FileTime::from_system_time(
                now.checked_sub(std::time::Duration::from_secs(100))
                    .expect("fresh ts"),
            ),
        )
        .expect("set fresh");

        prune_thumbnail_cache(&paths, 120, 3650);

        assert!(
            !old.exists(),
            "oldest file should be evicted first when over cache budget"
        );
        assert!(mid.exists(), "newer file should remain");
        assert!(fresh.exists(), "newest file should remain");
    }

}
