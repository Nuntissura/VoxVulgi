use crate::paths::AppPaths;
use crate::{
    cmd, config, ffmpeg, job_target_migration, library, persistence, provider_metadata,
    root_rebind, speakers, subscriptions, subtitle_tracks, subtitles, tools, translate,
    voice_backend_adapters, voice_backends, voice_cast_packs, voice_plans,
    voice_reference_candidates, voice_templates, youtube_protection, EngineError, Result,
};
use regex::Regex;
// rusqlite names stay imported here only for the SQLite child modules that glob-import this
// module (refresh_requests, image_recurring, subscription_publication, playlist_index, ...).
#[cfg(not(feature = "surreal_only"))]
use crate::db;
#[cfg(not(feature = "surreal_only"))]
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::OpenOptions;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;
use uuid::Uuid;

#[cfg(not(feature = "surreal_only"))]
#[path = "jobs_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;
// WP-0354 MT-04: a SurrealDB desktop gets the retired outcomes of the shared seam functions instead.
#[cfg(feature = "surreal_only")]
#[path = "jobs_retired.rs"]
mod sqlite;

/// `download_direct_url` job-target identity key: `"download_direct_url:<service>:<media_id>"`,
/// 1:1 with `media_source_identity(service, media_id)`. Prefers `canonical_source_url` (the
/// stable provider page/asset identity) over `url` (which may be an expiring signed CDN URL);
/// falls back to `url` when no canonical URL is recorded. Returns `None` when neither string
/// resolves to a canonical media identity (e.g. an unrecognized host or unparseable URL) — such
/// rows keep a `NULL` target_key and are left out of the one-row-per-video collapse.
pub fn download_target_key(url: &str, canonical_source_url: Option<&str>) -> Option<String> {
    let source = canonical_source_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(url);
    let canonical = crate::library::canonical_media_source(source)?;
    Some(format!(
        "download_direct_url:{}:{}",
        canonical.service, canonical.media_id
    ))
}

#[path = "download_destination.rs"]
mod download_destination;
pub use download_destination::DownloadDestination;
#[cfg(not(feature = "surreal_only"))]
#[path = "image_recurring.rs"]
mod image_recurring;
#[cfg(not(feature = "surreal_only"))]
pub use image_recurring::enqueue_image_subscription_refresh;

#[cfg(not(feature = "surreal_only"))]
#[path = "refresh_requests.rs"]
mod refresh_requests;
#[path = "job_shutdown_diagnostics.rs"]
mod job_shutdown_diagnostics;
#[cfg(not(feature = "surreal_only"))]
#[path = "jobs_search.rs"]
mod canonical_search;
#[cfg(not(feature = "surreal_only"))]
pub use canonical_search::{search_jobs_page, search_jobs_page_with_status, search_jobs_page_with_filters};
#[path = "jobs_search_groups.rs"]
mod search_groups;
#[cfg(not(feature = "surreal_only"))]
pub use search_groups::{search_job_groups_page, search_job_group_members};
pub use search_groups::{JobGroupMember, JobSearchPage, JobGroupPage};
pub(crate) use search_groups::{job_group_key, BlankJobGroups};
#[path = "playlist_index.rs"]
pub(crate) mod playlist_index;
#[path = "provider_index.rs"]
mod provider_index;
pub(crate) mod surreal_tiktok;
pub use surreal_tiktok::TiktokAuthStatus;
pub(crate) use surreal_tiktok::{trial_tiktok_download, trial_tiktok_refresh};
pub(crate) mod surreal_instagram;
#[path = "jobs_dub_render.rs"]
pub(crate) mod dub_render;
#[path = "jobs_dub_media.rs"]
pub(crate) mod dub_media;
pub(crate) use surreal_instagram::{
    trial_instagram_download, trial_instagram_refresh_capabilities, trial_instagram_single_sources,
};
#[cfg(all(test, not(feature = "surreal_only")))]
#[path = "direct_http_progress_tests.rs"]
mod direct_http_progress_tests;
#[cfg(not(feature = "surreal_only"))]
#[path = "subscription_publication.rs"]
mod subscription_publication;
#[cfg(not(feature = "surreal_only"))]
pub use playlist_index::{latest_subscription_index_status, subscription_index_status};
pub use playlist_index::{HeldIndexItem, SubscriptionIndexReceipt};
pub(crate) use playlist_index::TrialIndexProgress;

#[cfg(all(test, not(feature = "surreal_only")))]
#[path = "jobs_search_tests.rs"]
mod jobs_search_tests;
#[cfg(all(test, not(feature = "surreal_only")))]
#[path = "subscription_scheduler_tests.rs"]
mod subscription_scheduler_tests;

static JOB_RUNNER_SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static JOB_RUNNER_SAFE_MODE: AtomicBool = AtomicBool::new(false);
static SELECTED_DOWNLOAD_PUBLICATION: Mutex<()> = Mutex::new(());

/// Publish this absolute barrier before desktop queue changes.
pub fn set_runner_safe_mode(enabled: bool) {
    let _publication = SELECTED_DOWNLOAD_PUBLICATION.lock().unwrap_or_else(|e| e.into_inner());
    JOB_RUNNER_SAFE_MODE.store(enabled, Ordering::SeqCst);
}

struct CurrentJobExecutionContext {
    paths: AppPaths,
    job_id: String,
    last_checked: Instant,
    canceled: bool,
    /// WP-0353: SurrealDB worker attempts poll their own job store instead of the SQLite row.
    probe: Option<Box<dyn Fn() -> bool>>,
}

thread_local! {
    static CURRENT_JOB_EXECUTION: std::cell::RefCell<Option<CurrentJobExecutionContext>> = const { std::cell::RefCell::new(None) };
}

pub(crate) struct CurrentJobExecutionGuard;

impl CurrentJobExecutionGuard {
    fn enter(paths: AppPaths, job_id: String) -> Self {
        CURRENT_JOB_EXECUTION.with(|slot| {
            *slot.borrow_mut() = Some(CurrentJobExecutionContext {
                paths,
                job_id,
                last_checked: Instant::now() - Duration::from_secs(1),
                canceled: false,
                probe: None,
            });
        });
        Self
    }

    /// WP-0353: the SurrealDB worker's attempt scope. External commands started on this thread
    /// through `external_command_cancel_requested` stop when `probe` reports the attempt canceled.
    pub(crate) fn enter_with_cancel_probe(paths: AppPaths, job_id: String, probe: Box<dyn Fn() -> bool>) -> Self {
        CURRENT_JOB_EXECUTION.with(|slot| {
            *slot.borrow_mut() = Some(CurrentJobExecutionContext {
                paths,
                job_id,
                last_checked: Instant::now() - Duration::from_secs(1),
                canceled: false,
                probe: Some(probe),
            });
        });
        Self
    }
}

impl Drop for CurrentJobExecutionGuard {
    fn drop(&mut self) {
        CURRENT_JOB_EXECUTION.with(|slot| *slot.borrow_mut() = None);
    }
}

pub(crate) fn job_runner_shutdown_requested() -> bool {
    JOB_RUNNER_SHUTDOWN_REQUESTED.load(Ordering::SeqCst)
}

/// Publish cancellation intent before terminating lifecycle-owned children.
pub fn request_job_runner_shutdown() {
    JOB_RUNNER_SHUTDOWN_REQUESTED.store(true, Ordering::SeqCst);
}

pub(crate) fn external_command_cancel_requested() -> bool {
    if job_runner_shutdown_requested() {
        return true;
    }
    CURRENT_JOB_EXECUTION.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(context) = slot.as_mut() else {
            return false;
        };
        if context.last_checked.elapsed() >= Duration::from_millis(250) {
            context.canceled = match &context.probe {
                Some(probe) => probe(),
                None => sqlite::is_canceled(&context.paths, &context.job_id).unwrap_or(false),
            };
            context.last_checked = Instant::now();
        }
        context.canceled
    })
}
pub const JOB_RUNNER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(120);

const DEFAULT_MAX_CONCURRENT_JOBS: usize = 4;
const MAX_MAX_CONCURRENT_JOBS: usize = 16;
const JOB_LOG_ROTATE_BYTES: u64 = 50 * 1024 * 1024;
const JOB_LOG_MAX_BACKUPS: usize = 3;
const JOB_LOG_MAX_AGE_DAYS: u64 = 30;
const JOB_LOG_TOTAL_CAP_BYTES: u64 = 1 * 1024 * 1024 * 1024;
const MAX_DOWNLOAD_BATCH_URLS: usize = 1500;
const DOWNLOAD_PROVIDER_DIRECT_HTTP: &str = "direct_http_v1";
const DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP: &str = "youtube_yt_dlp_v1";
const DOWNLOAD_RIGHTS_NOTE_UNSPECIFIED: &str = "not_collected";
const DEFAULT_VIDEO_OUTPUT_SUBDIR: &str = "video";
const DEFAULT_INSTAGRAM_OUTPUT_SUBDIR: &str = "instagram";
const DEFAULT_IMAGES_OUTPUT_SUBDIR: &str = "images";
const DEFAULT_LOCALIZATION_OUTPUT_SUBDIR: &str = "localization";
const MANAGED_VIDEO_CONTAINER: &str = "mkv";
const MANAGED_VIDEO_EXTENSION: &str = "mkv";
const EMBED_CRAWL_MAX_PAGES: usize = 8;
const EMBED_CRAWL_MAX_CANDIDATES: usize = 40;
const EMBED_FETCH_MAX_BODY_BYTES: u64 = 2 * 1024 * 1024;
const DIRECT_DOWNLOAD_SNIFF_BYTES: usize = 8192;
const INSTAGRAM_API_APP_ID: &str = "936619743392459";
const DEFAULT_HTTP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";
const META_KEY_JOBS_QUEUE_PAUSED: &str = "jobs_queue_paused";
// WP-0254: recurring-lane "Stop" flag. Independent of the global pause so the operator
// can stop playlist/channel/subscription syncing without halting single one-off
// downloads or localization. Transient — cleared at startup so a restart resumes the
// re-queued recurring work (see `requeue_orphaned_running_jobs` + `start_runner`).
const META_KEY_JOBS_RECURRING_PAUSED: &str = "jobs_recurring_paused";
pub(crate) const META_KEY_JOBS_MAX_CONCURRENCY: &str = "jobs_max_concurrency";
/// WP-0321 S6: bounded archived-attempt history kept in `job_attempt` per surviving `job` row
/// once it is superseded by a later attempt for the same video (`job.target_key`). Older
/// superseded rows beyond this count are still deduped and deleted during the v58 migration, but
/// do not get a `job_attempt` record. Shared with `jobs.rs`'s reopen/archive path.
pub const JOB_ATTEMPT_HISTORY_LIMIT: u32 = 5;

// WP-0258 (2d): batch retry is a write-path op that was observed blocking the UI ~197 s while
// it re-enqueued thousands of failed children (each `retry_job` opens its own short write conn).
// To stop it starving the read-only `jobs_list` / `jobs_batch_detail` queries, we process the
// canonical retryable set in bounded chunks and yield the DB briefly between chunks so a WAL
// writer never hogs the lock for minutes. This does NOT change WHICH jobs are retried, the
// canonical batch scope, retry lineage, or the returned summary counts (WP-0248 / VV-SOT) — it
// only paces the identical work. A chunk of 25 keeps each burst small; the yield lets a pending
// read grab the lock between bursts.
const BATCH_RETRY_CHUNK_SIZE: usize = 25;
const BATCH_RETRY_CHUNK_YIELD_MS: u64 = 15;
// WP-0269: canonical product tracks. Keep the legacy lane values above readable for existing
// installations, but scheduling now uses these provider/workflow-specific budgets.
const META_KEY_TRACK_LIMIT_YOUTUBE_SINGLE: &str = "jobs_track_limit_youtube_single";
const META_KEY_TRACK_LIMIT_YOUTUBE_RECURRING: &str = "jobs_track_limit_youtube_recurring";
const META_KEY_TRACK_LIMIT_INSTAGRAM_SINGLE: &str = "jobs_track_limit_instagram_single";
const META_KEY_TRACK_LIMIT_INSTAGRAM_RECURRING: &str = "jobs_track_limit_instagram_recurring";
const META_KEY_TRACK_LIMIT_TIKTOK_SINGLE: &str = "jobs_track_limit_tiktok_single";
const META_KEY_TRACK_LIMIT_TIKTOK_RECURRING: &str = "jobs_track_limit_tiktok_recurring";
const META_KEY_TRACK_LIMIT_OTHER_VIDEO: &str = "jobs_track_limit_other_video";
const META_KEY_TRACK_LIMIT_IMAGE_ARCHIVE: &str = "jobs_track_limit_image_archive";
const META_KEY_TRACK_LIMIT_LOCALIZATION: &str = "jobs_track_limit_localization";
const DEFAULT_TRACK_LIMIT_YOUTUBE_SINGLE: usize = 1;
const DEFAULT_TRACK_LIMIT_YOUTUBE_RECURRING: usize = 1;
const DEFAULT_TRACK_LIMIT_INSTAGRAM_SINGLE: usize = 1;
const DEFAULT_TRACK_LIMIT_INSTAGRAM_RECURRING: usize = 1;
const DEFAULT_TRACK_LIMIT_TIKTOK_SINGLE: usize = 1;
const DEFAULT_TRACK_LIMIT_TIKTOK_RECURRING: usize = 1;
const DEFAULT_TRACK_LIMIT_OTHER_VIDEO: usize = 2;
const DEFAULT_TRACK_LIMIT_IMAGE_ARCHIVE: usize = 1;
const DEFAULT_TRACK_LIMIT_LOCALIZATION: usize = 1;
// Keep legacy normalization bounded, but make it finish in minutes rather than hours on the
// operator's 60k-plus active recurring backlog. Each batch is committed in one transaction.
const LEGACY_TRACK_BACKFILL_BATCH: usize = 500;
const LEGACY_TRACK_BACKFILL_INTERVAL_SECS: u64 = 2;
const DOWNLOAD_LINEAGE_BACKFILL_BATCH: usize = 200;
const DOWNLOAD_LINEAGE_BACKFILL_INTERVAL_SECS: u64 = 2;
const LEGACY_TRACK_FETCH_SCAN_MULTIPLIER: usize = 16;
const LEGACY_TRACK_CURSOR_SCAN_BATCH: usize = 4_096;
const UNCLASSIFIED_JOB_TRACK: &str = "unclassified";
// WP-0320: job-history retention purge. Localization job types are excluded by construction (an
// explicit allow-list of purgeable types, not a deny-list) because `ON DELETE RESTRICT` foreign
// keys reference them; when a job type is not obviously safe to purge, it stays off this list.
pub(crate) const PURGEABLE_TERMINAL_JOB_TYPES: [JobType; 5] = [
    JobType::DownloadDirectUrl,
    JobType::YoutubeSubscriptionRefreshV1,
    JobType::InstagramSubscriptionRefreshV1,
    JobType::TiktokSubscriptionRefreshV1,
    JobType::ImportLocal,
];
// Small chunks keep each delete's hold on the single writer lane short (WP-0321 S2).
const PURGE_TERMINAL_HISTORY_CHUNK_SIZE: usize = 1_000;
const PURGE_TERMINAL_HISTORY_CHUNK_RETRIES: u32 = 30;
const TERMINAL_HISTORY_RETENTION_INTERVAL_SECS: u64 = 24 * 60 * 60;
/// True while a runner-scheduled retention purge is still running on its own thread.
static TERMINAL_HISTORY_RETENTION_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
// WP-0322 A: daily automatic subscription export. First run no earlier than one hour after the
// runner starts (never at startup), then once every 24h.
const SUBSCRIPTIONS_EXPORT_FIRST_DELAY_SECS: u64 = 60 * 60;
const SUBSCRIPTIONS_EXPORT_INTERVAL_SECS: u64 = 24 * 60 * 60;
/// True while a runner-scheduled subscription export is still running on its own thread.
static SUBSCRIPTIONS_EXPORT_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
pub(crate) const META_KEY_TERMINAL_JOB_RETENTION_DAYS: &str = "terminal_job_retention_days";
// Off by default: automatic history deletion is opt-in through Options (WP-0320); the manual
// backup-first purge remains available for an immediate, previewed cleanup.
pub(crate) const DEFAULT_TERMINAL_JOB_RETENTION_DAYS: u32 = 0;
pub(crate) const MAX_TERMINAL_JOB_RETENTION_DAYS: u32 = 3_650;

// WP-0257 (#3/#4): operator-tunable anti-bot pacing. Bursting channel/subscription
// enumerations is what trips YouTube anti-bot in the first place; these knobs space the
// recurring lane out and trickle "Update all" instead of firing every subscription at once.
pub(crate) const META_KEY_RECURRING_MIN_INTERVAL_SECS: &str = "antibot_recurring_min_interval_secs";
pub(crate) const META_KEY_RECURRING_JITTER_SECS: &str = "antibot_recurring_jitter_secs";
pub(crate) const META_KEY_UPDATE_ALL_BATCH: &str = "antibot_update_all_batch_size";
static ANTIBOT_PACING_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
// Subtitle artifact publication is a two-resource operation: select the next database version,
// publish three filesystem artifacts, then insert the track row. The database writer permit must
// never span filesystem I/O, so a process-local publication lock preserves version selection
// across parallel localization workers while each DB admission remains short and non-nested.
static SUBTITLE_TRACK_PUBLICATION_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
pub(crate) const DEFAULT_RECURRING_MIN_INTERVAL_SECS: u64 = 60;
pub(crate) const MAX_RECURRING_MIN_INTERVAL_SECS: u64 = 3600;
pub(crate) const DEFAULT_RECURRING_JITTER_SECS: u64 = 60;
pub(crate) const MAX_RECURRING_JITTER_SECS: u64 = 3600;
// WP-0263: Instagram/Meta anti-bot is materially stricter than YouTube. Instagram
// subscription ENUMERATION (profile feed expansion) gets its own, far more conservative
// recurring inter-dispatch cooldown so a profile refresh never bursts. Default 900s (15 min)
// vs. YouTube's 45s; operator-tunable via the meta key. 0 = no extra cooldown (not advised).
const META_KEY_INSTAGRAM_RECURRING_MIN_INTERVAL_SECS: &str =
    "antibot_instagram_recurring_min_interval_secs";
const DEFAULT_INSTAGRAM_RECURRING_MIN_INTERVAL_SECS: u64 = 900;
const MAX_INSTAGRAM_RECURRING_MIN_INTERVAL_SECS: u64 = 86_400;
pub(crate) const DEFAULT_UPDATE_ALL_BATCH: usize = 25;
pub(crate) const MAX_UPDATE_ALL_BATCH: usize = 5000;
pub(crate) const YT_DLP_EXPAND_TIMEOUT_SECS: u64 = 900;
const YT_DLP_DOWNLOAD_TIMEOUT_SECS: u64 = 7200;
const YT_DLP_RETRIES: u32 = 3;
const YT_DLP_FRAGMENT_RETRIES: u32 = 3;
const YT_DLP_ARCHIVE_THROTTLED_RATE: &str = "100K";
const YT_DLP_ARCHIVE_CONCURRENT_FRAGMENTS_U32: u32 = 4;
const YT_DLP_ARCHIVE_FILE_ACCESS_RETRIES_U32: u32 = 10;
const YT_DLP_ARCHIVE_SUB_LANGS: &str = "en.*,.*-orig";
const DEFAULT_YOUTUBE_AUTH_PREFLIGHT_URL: &str = "https://youtu.be/wbpLhh3M6L4?si=8QuFih5T__tP1W8b";
pub const DEFAULT_BROWSER_COOKIE_SOURCE: &str = "firefox";
pub const SUPPORTED_BROWSER_COOKIE_SOURCES: &[&str] = &["firefox", "chrome", "edge", "opera"];
const YT_DLP_RATE_LIMIT_RETRIES: u32 = 2;
const YT_DLP_RATE_LIMIT_MIN_DELAY_SECS: u64 = 20;
const YT_DLP_RATE_LIMIT_MAX_DELAY_SECS: u64 = 60;
const EXTERNAL_CMD_POLL_INTERVAL_MS: u64 = 200;
pub(crate) const EXPERIMENTAL_VOICE_BACKEND_TIMEOUT_SECS: u64 = 7200;
// Spleeter loads only up to 600s of audio (separate_to_file duration default)
// and, with multiprocess disabled, runs single-process TF inference. 30 min is
// a generous ceiling that still guarantees the job cannot hang indefinitely.
const SPLEETER_SEPARATE_TIMEOUT_SECS: u64 = 1800;
// Safety ceiling for Python model jobs (diarization, neural/voice-preserving
// TTS, demucs). These spawn heavy Python processes that on first run may also
// pull model weights; 1h is generous for our clip lengths while still
// guaranteeing the job cannot hang forever and stays cancellable.
pub(crate) const PYTHON_MODEL_JOB_TIMEOUT_SECS: u64 = 3600;
// ffmpeg filter/transcode passes (e.g. vocal cleanup). Short single-pass work;
// 30 min is purely a deadlock/stall ceiling.
pub(crate) const FFMPEG_FILTER_TIMEOUT_SECS: u64 = 1800;
// Stuck-job watchdog. A job is "stalled" when it stays Running with no change
// to its progress value. WARN only logs (observability); FAIL auto-fails the
// job as a last-resort backstop. FAIL must stay ABOVE the longest single
// command timeout (PYTHON_MODEL_JOB_TIMEOUT_SECS = 3600) so a legitimately
// long command's own timeout always fires first and the watchdog never kills
// a healthy job — it only catches stalls that occur OUTSIDE a timed command
// (Rust-side deadlock, DB-lock starvation, a child that escaped its timeout).
const JOB_WATCHDOG_SCAN_INTERVAL_SECS: u64 = 30;
const JOB_STALL_WARN_SECS: u64 = 600;
const JOB_STALL_FAIL_SECS: u64 = 7200;
const DIARIZATION_SPEAKER_COUNT_MAX: u32 = 16;
// WP-0270: the runner owns the live shared-YouTube-gate state, while UI/bridge/diagnostics
// readers need the same state without touching the scheduler thread. Key this small in-process
// registry by the app data root so tests and multiple app roots cannot leak gate state between
// one another. Canonical queue totals remain in SQLite; only inherently process-local gate truth
// belongs here.
static JOB_TRACK_RUNTIME_STATES: OnceLock<
    Mutex<HashMap<PathBuf, Arc<Mutex<JobTrackRunnerRuntimeState>>>>,
> = OnceLock::new();

#[derive(Debug, Clone, Serialize)]
pub struct JobLogRetentionPolicy {
    pub rotate_bytes: u64,
    pub max_backups: usize,
    pub max_age_days: u64,
    pub total_cap_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeAuthPreflightResult {
    pub ok: bool,
    pub url: String,
    pub title: Option<String>,
    pub message: String,
    pub checked_at_ms: i64,
}

// WP-0263: mirror of `YoutubeAuthPreflightResult` for the "Test saved Instagram cookies"
// Options control. Same shape so the frontend can reuse the YouTube preflight UI pattern.
#[derive(Debug, Clone, Serialize)]
pub struct InstagramAuthPreflightResult {
    pub ok: bool,
    pub url: String,
    pub title: Option<String>,
    pub message: String,
    pub checked_at_ms: i64,
    pub credential_generation: u64,
    pub credential_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct YoutubeAuthBlockState {
    auth_key: String,
    source: String,
    blocked_at_ms: i64,
    reason: String,
    url: Option<String>,
    job_id: Option<String>,
    // WP-0257: a transient YouTube anti-bot rejection must self-heal instead of becoming a
    // permanent outage. `expires_at_ms` is when the block auto-clears; `backoff_count`
    // escalates the TTL on repeated rejections. serde(default) keeps pre-WP-0257 block files
    // loadable — those have expires_at_ms==0, which is treated as already-expired (so an old
    // sticky block clears on the first check after upgrade).
    #[serde(default)]
    expires_at_ms: i64,
    #[serde(default)]
    backoff_count: u32,
}

// WP-0257: corroboration tracker so ONE channel's cookie rejection can't block the whole
// fleet. A rejection only arms the global block once several DISTINCT subscriptions reject
// under the same cookie key within a window (proving the cookie is broadly dead, not one bad
// channel). A single rejection just backs off that one subscription.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct YoutubeAuthSuspectState {
    auth_key: String,
    targets: Vec<String>,
    first_ms: i64,
}

const YOUTUBE_AUTH_SUSPECT_THRESHOLD: usize = 3;
const YOUTUBE_AUTH_SUSPECT_WINDOW_MS: i64 = 15 * 60_000;
// WP-0321 S4: one fixed auto-clear wait for a recorded auth block (was an escalating ladder).
const YOUTUBE_AUTH_BLOCK_WAIT_MS: i64 = 60 * 60_000;

#[derive(Debug, Clone, Serialize)]
pub struct ClearTerminalJobsSearchSummary {
    pub query: String,
    pub matched_terminal_jobs: usize,
    pub removed_jobs: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RetryBatchFailedSummary {
    pub batch_id: String,
    pub matched_retryable_jobs: usize,
    pub queued_jobs: usize,
    pub reused_active_jobs: usize,
    pub failed_retries: usize,
    pub blocked_jobs: usize,
    pub skipped_succeeded_jobs: usize,
    pub skipped_active_jobs: usize,
    pub unresolved_jobs: usize,
    pub dry_run: bool,
    pub first_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeQueueIdentityReconcileCandidate {
    pub job_id: String,
    pub source_url: String,
    pub media_id: String,
    pub library_item_id: String,
    pub media_path: String,
    pub storage_state: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeQueueIdentityBackupReceipt {
    pub path: String,
    pub quick_check: String,
    pub sha256: String,
    pub file_bytes: u64,
    pub queued_direct_jobs: usize,
    pub running_direct_jobs: usize,
    pub queue_paused: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeQueueIdentityReconcileSummary {
    pub operation_id: String,
    pub dry_run: bool,
    pub scanned_queued_jobs: usize,
    pub canonical_youtube_jobs: usize,
    pub canonical_identities: usize,
    pub duplicate_identities: usize,
    pub kept_jobs: usize,
    pub would_cancel_jobs: usize,
    pub legacy_track_jobs: usize,
    pub invalid_jobs: usize,
    pub non_youtube_jobs: usize,
    pub source_memberships_preserved: usize,
    pub running_direct_jobs: usize,
    pub queue_paused: bool,
    pub remaining_duplicate_identities: usize,
    pub remaining_present_jobs: usize,
    pub claim_mismatches: usize,
    pub linked_candidate_jobs: usize,
    pub present_jobs: usize,
    pub missing_jobs: usize,
    pub unreachable_jobs: usize,
    pub slow_jobs: usize,
    pub canceled_jobs: usize,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub candidates: Vec<YoutubeQueueIdentityReconcileCandidate>,
    pub backup: Option<YoutubeQueueIdentityBackupReceipt>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobBatchHealthSummary {
    pub batch_id: String,
    pub total_jobs: usize,
    pub canonical_targets: usize,
    pub queued_jobs: usize,
    pub running_jobs: usize,
    pub succeeded_jobs: usize,
    pub failed_jobs: usize,
    pub canceled_jobs: usize,
    pub blocked_jobs: usize,
    pub unknown_jobs: usize,
    pub retryable_targets: usize,
    pub active_targets: usize,
    pub succeeded_targets: usize,
    pub unresolved_targets: usize,
    pub missing_title_jobs: usize,
    pub no_output_jobs: usize,
    pub retried_jobs: usize,
    pub unretried_failed_jobs: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobAttemptInspectionRow {
    pub job: JobRow,
    pub canonical_key: String,
    pub source_title: Option<String>,
    pub source_url: Option<String>,
    pub video_id: Option<String>,
    pub source_path: Option<String>,
    pub filename: Option<String>,
    pub output_path: Option<String>,
    pub output_dir: Option<String>,
    pub bundle_membership: Option<String>,
    pub is_current_attempt: bool,
    pub current_attempt_job_id: String,
    pub lineage_kind: String,
    pub status_label: String,
    pub can_delete: bool,
    pub can_retry: bool,
    pub blocked_by_youtube_auth: bool,
    pub has_output: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobBatchDetail {
    pub health: JobBatchHealthSummary,
    pub attempts: Vec<JobAttemptInspectionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobDetail {
    pub selected_job_id: String,
    pub batch_id: Option<String>,
    pub current_attempt_job_id: String,
    pub attempts: Vec<JobAttemptInspectionRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobTitleBackfillSummary {
    pub scanned_jobs: usize,
    pub updated_jobs: usize,
    pub missing_titles: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobExportPayload {
    pub format: String,
    pub item_count: usize,
    pub content: String,
}

pub fn job_log_retention_policy() -> JobLogRetentionPolicy {
    JobLogRetentionPolicy {
        rotate_bytes: JOB_LOG_ROTATE_BYTES,
        max_backups: JOB_LOG_MAX_BACKUPS,
        max_age_days: JOB_LOG_MAX_AGE_DAYS,
        total_cap_bytes: JOB_LOG_TOTAL_CAP_BYTES,
    }
}

pub fn prune_job_logs_now(paths: &AppPaths) -> Result<()> {
    prune_job_logs(paths)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Canceled,
}

impl JobStatus {
    fn as_str(&self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::Running => "running",
            JobStatus::Succeeded => "succeeded",
            JobStatus::Failed => "failed",
            JobStatus::Canceled => "canceled",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(JobStatus::Queued),
            "running" => Some(JobStatus::Running),
            "succeeded" => Some(JobStatus::Succeeded),
            "failed" => Some(JobStatus::Failed),
            "canceled" => Some(JobStatus::Canceled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobType {
    ImportLocal,
    DownloadDirectUrl,
    YoutubeSubscriptionRefreshV1,
    InstagramSubscriptionRefreshV1,
    TiktokSubscriptionRefreshV1,
    DownloadImageBatch,
    AsrLocal,
    TranslateLocal,
    DiarizeLocalV1,
    DubVoicePreservingV1,
    ExperimentalVoiceBackendRenderV1,
    TtsPreviewPyttsx3V1,
    TtsNeuralLocalV1,
    MixDubPreviewV1,
    MuxDubPreviewV1,
    SeparateAudioSpleeter,
    SeparateAudioDemucsV1,
    CleanVocalsV1,
    QcReportV1,
    ExportPackV1,
    InstallPhase2PacksV1,
    DummySleep,
}

/// WP-0254: scheduling lanes, each with an independent concurrency budget so one-off
/// downloads, conservative recurring (playlist/channel/subscription) syncing, and heavy
/// localization never starve each other in one global FIFO pool. Keep the string values
/// in sync with `db.rs` `apply_schema_v17` backfill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum JobLane {
    Single,
    Recurring,
    Localization,
}

impl JobLane {
    fn as_str(self) -> &'static str {
        match self {
            JobLane::Single => "single",
            JobLane::Recurring => "recurring",
            JobLane::Localization => "localization",
        }
    }
}

/// Canonical WP-0269 scheduling vocabulary. Tracks express the product workflow and provider
/// boundary; the older `lane` column remains a compatibility projection only. The serialized
/// values intentionally match durable library-download lineage work tracks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobTrack {
    YoutubeSingle,
    YoutubeRecurring,
    InstagramSingle,
    InstagramRecurring,
    TiktokSingle,
    TiktokRecurring,
    OtherVideo,
    ImageArchive,
    Localization,
}

impl JobTrack {
    pub(crate) const ALL: [JobTrack; 9] = [
        JobTrack::YoutubeSingle,
        JobTrack::YoutubeRecurring,
        JobTrack::InstagramSingle,
        JobTrack::InstagramRecurring,
        JobTrack::TiktokSingle,
        JobTrack::TiktokRecurring,
        JobTrack::OtherVideo,
        JobTrack::ImageArchive,
        JobTrack::Localization,
    ];

    fn as_str(self) -> &'static str {
        match self {
            JobTrack::YoutubeSingle => "youtube_single",
            JobTrack::YoutubeRecurring => "youtube_recurring",
            JobTrack::InstagramSingle => "instagram_single",
            JobTrack::InstagramRecurring => "instagram_recurring",
            JobTrack::TiktokSingle => "tiktok_single",
            JobTrack::TiktokRecurring => "tiktok_recurring",
            JobTrack::OtherVideo => "other_video",
            JobTrack::ImageArchive => "image_archive",
            JobTrack::Localization => "localization",
        }
    }

    pub(crate) fn from_str(value: &str) -> Option<Self> {
        match value.trim() {
            "youtube_single" => Some(JobTrack::YoutubeSingle),
            "youtube_recurring" => Some(JobTrack::YoutubeRecurring),
            // Pre-v53 Instagram rows were one combined lane. Treat them as foreground until
            // the v53 migration can classify subscription-backed rows durably.
            "instagram" => Some(JobTrack::InstagramSingle),
            "instagram_single" => Some(JobTrack::InstagramSingle),
            "instagram_recurring" => Some(JobTrack::InstagramRecurring),
            "tiktok_single" => Some(JobTrack::TiktokSingle),
            "tiktok_recurring" => Some(JobTrack::TiktokRecurring),
            "other_video" => Some(JobTrack::OtherVideo),
            "image_archive" => Some(JobTrack::ImageArchive),
            "localization" => Some(JobTrack::Localization),
            _ => None,
        }
    }

    fn default_limit(self) -> usize {
        match self {
            JobTrack::YoutubeSingle => DEFAULT_TRACK_LIMIT_YOUTUBE_SINGLE,
            JobTrack::YoutubeRecurring => DEFAULT_TRACK_LIMIT_YOUTUBE_RECURRING,
            JobTrack::InstagramSingle => DEFAULT_TRACK_LIMIT_INSTAGRAM_SINGLE,
            JobTrack::InstagramRecurring => DEFAULT_TRACK_LIMIT_INSTAGRAM_RECURRING,
            JobTrack::TiktokSingle => DEFAULT_TRACK_LIMIT_TIKTOK_SINGLE,
            JobTrack::TiktokRecurring => DEFAULT_TRACK_LIMIT_TIKTOK_RECURRING,
            JobTrack::OtherVideo => DEFAULT_TRACK_LIMIT_OTHER_VIDEO,
            JobTrack::ImageArchive => DEFAULT_TRACK_LIMIT_IMAGE_ARCHIVE,
            JobTrack::Localization => DEFAULT_TRACK_LIMIT_LOCALIZATION,
        }
    }

    pub(crate) fn meta_key(self) -> &'static str {
        match self {
            JobTrack::YoutubeSingle => META_KEY_TRACK_LIMIT_YOUTUBE_SINGLE,
            JobTrack::YoutubeRecurring => META_KEY_TRACK_LIMIT_YOUTUBE_RECURRING,
            JobTrack::InstagramSingle => META_KEY_TRACK_LIMIT_INSTAGRAM_SINGLE,
            JobTrack::InstagramRecurring => META_KEY_TRACK_LIMIT_INSTAGRAM_RECURRING,
            JobTrack::TiktokSingle => META_KEY_TRACK_LIMIT_TIKTOK_SINGLE,
            JobTrack::TiktokRecurring => META_KEY_TRACK_LIMIT_TIKTOK_RECURRING,
            JobTrack::OtherVideo => META_KEY_TRACK_LIMIT_OTHER_VIDEO,
            JobTrack::ImageArchive => META_KEY_TRACK_LIMIT_IMAGE_ARCHIVE,
            JobTrack::Localization => META_KEY_TRACK_LIMIT_LOCALIZATION,
        }
    }

    fn legacy_lane(self) -> JobLane {
        match self {
            JobTrack::YoutubeRecurring
            | JobTrack::InstagramRecurring
            | JobTrack::TiktokRecurring => JobLane::Recurring,
            JobTrack::Localization => JobLane::Localization,
            JobTrack::YoutubeSingle
            | JobTrack::InstagramSingle
            | JobTrack::TiktokSingle
            | JobTrack::OtherVideo
            | JobTrack::ImageArchive => JobLane::Single,
        }
    }

    fn for_type(job_type: &JobType) -> Self {
        match job_type {
            JobType::YoutubeSubscriptionRefreshV1 => JobTrack::YoutubeRecurring,
            JobType::InstagramSubscriptionRefreshV1 => JobTrack::InstagramRecurring,
            JobType::TiktokSubscriptionRefreshV1 => JobTrack::TiktokRecurring,
            JobType::DownloadImageBatch => JobTrack::ImageArchive,
            JobType::AsrLocal
            | JobType::TranslateLocal
            | JobType::DiarizeLocalV1
            | JobType::DubVoicePreservingV1
            | JobType::ExperimentalVoiceBackendRenderV1
            | JobType::TtsPreviewPyttsx3V1
            | JobType::TtsNeuralLocalV1
            | JobType::MixDubPreviewV1
            | JobType::MuxDubPreviewV1
            | JobType::SeparateAudioSpleeter
            | JobType::SeparateAudioDemucsV1
            | JobType::CleanVocalsV1
            | JobType::QcReportV1
            | JobType::ExportPackV1
            | JobType::InstallPhase2PacksV1 => JobTrack::Localization,
            JobType::ImportLocal | JobType::DummySleep | JobType::DownloadDirectUrl => {
                JobTrack::OtherVideo
            }
        }
    }

    fn for_direct_download(url: &str, subscription_id: Option<&str>) -> Self {
        library::classify_direct_download_execution(url, subscription_id)
            .and_then(|classification| JobTrack::from_str(&classification.work_track))
            .unwrap_or(JobTrack::OtherVideo)
    }
}

/// Durable public track truth for every JobRow projection. Scheduler-only legacy classification
/// must never leak into UI, bridge, diagnostics, or localization-specific manual queries.
pub fn durable_job_track_label(persisted_track: Option<&str>) -> String {
    persisted_track
        .and_then(JobTrack::from_str)
        .map(JobTrack::as_str)
        .unwrap_or(UNCLASSIFIED_JOB_TRACK)
        .to_string()
}

/// Compatibility classifier for rows written before WP-0269 added `job.track`. It never uses an
/// output path, UI grouping, or media-library projection. Well-formed direct-download params are
/// classified by the same canonical execution classifier used at enqueue; malformed historical
/// params keep a conservative type/legacy-lane fallback instead of disappearing from scheduling.
fn legacy_job_track(job_type: &str, params_json: &str, legacy_lane: Option<&str>) -> JobTrack {
    let Some(job_type) = JobType::from_str(job_type) else {
        return JobTrack::OtherVideo;
    };
    match job_type {
        JobType::ImportLocal => serde_json::from_str::<ImportLocalParams>(params_json)
            .ok()
            .map(|params| {
                if params.add_to_localization_workspace {
                    JobTrack::Localization
                } else {
                    JobTrack::OtherVideo
                }
            })
            .unwrap_or(JobTrack::OtherVideo),
        JobType::DownloadDirectUrl => serde_json::from_str::<DownloadDirectUrlParams>(params_json)
            .ok()
            .map(|params| {
                JobTrack::for_direct_download(
                    params
                        .canonical_source_url
                        .as_deref()
                        .unwrap_or(&params.url),
                    params.subscription_id.as_deref(),
                )
            })
            .unwrap_or_else(|| match legacy_lane {
                Some("recurring") => JobTrack::YoutubeRecurring,
                _ => JobTrack::OtherVideo,
            }),
        _ => JobTrack::for_type(&job_type),
    }
}

impl JobType {
    fn as_str(&self) -> &'static str {
        match self {
            JobType::ImportLocal => "import_local",
            JobType::DownloadDirectUrl => "download_direct_url",
            JobType::YoutubeSubscriptionRefreshV1 => "youtube_subscription_refresh_v1",
            JobType::InstagramSubscriptionRefreshV1 => "instagram_subscription_refresh_v1",
            JobType::TiktokSubscriptionRefreshV1 => "tiktok_subscription_refresh_v1",
            JobType::DownloadImageBatch => "download_image_batch",
            JobType::AsrLocal => "asr_local",
            JobType::TranslateLocal => "translate_local",
            JobType::DiarizeLocalV1 => "diarize_local_v1",
            JobType::DubVoicePreservingV1 => "dub_voice_preserving_v1",
            JobType::ExperimentalVoiceBackendRenderV1 => "experimental_voice_backend_render_v1",
            JobType::TtsPreviewPyttsx3V1 => "tts_preview_pyttsx3_v1",
            JobType::TtsNeuralLocalV1 => "tts_neural_local_v1",
            JobType::MixDubPreviewV1 => "mix_dub_preview_v1",
            JobType::MuxDubPreviewV1 => "mux_dub_preview_v1",
            JobType::SeparateAudioSpleeter => "separate_audio_spleeter",
            JobType::SeparateAudioDemucsV1 => "separate_audio_demucs_v1",
            JobType::CleanVocalsV1 => "clean_vocals_v1",
            JobType::QcReportV1 => "qc_report_v1",
            JobType::ExportPackV1 => "export_pack_v1",
            JobType::InstallPhase2PacksV1 => "install_phase2_packs_v1",
            JobType::DummySleep => "dummy_sleep",
        }
    }

    fn from_str(value: &str) -> Option<Self> {
        match value {
            "import_local" => Some(JobType::ImportLocal),
            "download_direct_url" => Some(JobType::DownloadDirectUrl),
            "youtube_subscription_refresh_v1" => Some(JobType::YoutubeSubscriptionRefreshV1),
            "instagram_subscription_refresh_v1" => Some(JobType::InstagramSubscriptionRefreshV1),
            "tiktok_subscription_refresh_v1" => Some(JobType::TiktokSubscriptionRefreshV1),
            "download_image_batch" => Some(JobType::DownloadImageBatch),
            "asr_local" => Some(JobType::AsrLocal),
            "translate_local" => Some(JobType::TranslateLocal),
            "diarize_local_v1" => Some(JobType::DiarizeLocalV1),
            "dub_voice_preserving_v1" => Some(JobType::DubVoicePreservingV1),
            "experimental_voice_backend_render_v1" => {
                Some(JobType::ExperimentalVoiceBackendRenderV1)
            }
            "tts_preview_pyttsx3_v1" => Some(JobType::TtsPreviewPyttsx3V1),
            "tts_neural_local_v1" => Some(JobType::TtsNeuralLocalV1),
            "mix_dub_preview_v1" => Some(JobType::MixDubPreviewV1),
            "mux_dub_preview_v1" => Some(JobType::MuxDubPreviewV1),
            "separate_audio_spleeter" => Some(JobType::SeparateAudioSpleeter),
            "separate_audio_demucs_v1" => Some(JobType::SeparateAudioDemucsV1),
            "clean_vocals_v1" => Some(JobType::CleanVocalsV1),
            "qc_report_v1" => Some(JobType::QcReportV1),
            "export_pack_v1" => Some(JobType::ExportPackV1),
            "install_phase2_packs_v1" => Some(JobType::InstallPhase2PacksV1),
            "dummy_sleep" => Some(JobType::DummySleep),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRow {
    pub id: String,
    pub item_id: Option<String>,
    pub batch_id: Option<String>,
    pub job_type: String,
    pub status: JobStatus,
    pub progress: f32,
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub logs_path: String,
    pub params_json: String,
    pub target_title: Option<String>,
    #[serde(default)]
    pub target_title_provenance: Option<String>,
    #[serde(default)]
    pub target_title_problem: Option<String>,
    pub retry_of_job_id: Option<String>,
    pub retry_replacement_job_id: Option<String>,
    /// Persisted canonical product scheduling track, or `unclassified` until bounded legacy
    /// backfill has stamped a pre-v24 row. This public field never reports an inferred value.
    pub track: String,
    /// WP-0321 S6: attempt counter for the durable one-row-per-video download job model.
    /// Defaults to 1 for job types and pre-v56 rows that do not carry this column.
    #[serde(default = "default_job_attempt_no")]
    pub attempt_no: u32,
}

fn default_job_attempt_no() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JobsOverviewCounts {
    pub queued: usize,
    pub running: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub canceled: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobsOverviewSnapshot {
    pub jobs: Vec<JobRow>,
    pub counts: JobsOverviewCounts,
    pub selected_counts: JobsOverviewCounts,
    pub generated_at_ms: i64,
    pub preview_view: String,
    pub selected_track: Option<String>,
    pub running_preview_limit: usize,
    pub queued_preview_limit: usize,
    pub attention_preview_limit: usize,
    pub history_preview_limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobsTrackActivityPage {
    pub jobs: Vec<JobRow>,
    pub queued: usize,
    pub running: usize,
    pub active_total: usize,
    pub limit: usize,
    pub offset: usize,
    pub has_more: bool,
    pub generated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobQueueControlState {
    pub paused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrphanedRunningJobRecoveryRow {
    pub id: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrphanedRunningJobRecoveryReceipt {
    pub schema_version: u32,
    pub queue_paused: bool,
    pub recovered_at_ms: i64,
    pub rows: Vec<OrphanedRunningJobRecoveryRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobCleanupPreview {
    pub terminal_job_count: usize,
    pub log_file_count: usize,
    pub artifact_dir_count: usize,
    pub cache_entry_count: usize,
    pub managed_output_dirs: Vec<JobCleanupOutputTarget>,
    pub external_output_dirs: Vec<JobCleanupOutputTarget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct JobCleanupOptions {
    #[serde(default)]
    pub remove_managed_output_dirs: bool,
    #[serde(default)]
    pub remove_external_output_dirs: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobCleanupOutputTarget {
    pub path: String,
    pub source_job_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobCleanupFailure {
    pub scope: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobCleanupSummary {
    pub removed_jobs: usize,
    pub kept_jobs_due_to_failures: usize,
    pub removed_log_files: usize,
    pub removed_artifact_dirs: usize,
    pub removed_managed_output_dirs: usize,
    pub removed_external_output_dirs: usize,
    pub skipped_managed_output_dirs: usize,
    pub skipped_external_output_dirs: usize,
    pub removed_cache_entries: usize,
    pub failed_paths: Vec<JobCleanupFailure>,
}

/// WP-0320: one `(job_type, status)` count in a terminal-history purge selection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurgeTerminalHistoryCountRow {
    pub job_type: String,
    pub status: String,
    pub count: u64,
}

/// WP-0320: backup-first job-history retention purge receipt. A dry run always has
/// `backup_path: None` and `deleted: 0`; an execute run reports the backup written before the
/// first delete and the actual number of rows removed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PurgeTerminalHistoryReceipt {
    pub dry_run: bool,
    pub counts_by_type_status: Vec<PurgeTerminalHistoryCountRow>,
    pub total: u64,
    pub backup_path: Option<String>,
    pub deleted: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ClearFailedJobsForItemOptions {
    /// Remove the job log files (`<job_id>.jsonl`) for the cleared rows.
    /// Default true; set false to keep post-mortem logs around.
    #[serde(default = "default_true")]
    pub remove_log_files: bool,
    /// Remove per-job artifact directories under the app's job-artifacts root for the cleared rows.
    /// Default false to honor the user-data-preservation rule (non-destructive by default).
    #[serde(default)]
    pub purge_orphan_artifacts: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClearFailedJobsForItemSummary {
    pub item_id: String,
    pub removed_jobs: usize,
    pub removed_log_files: usize,
    pub removed_artifact_dirs: usize,
    pub failed_paths: Vec<JobCleanupFailure>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemArtifactRetentionClass {
    pub id: String,
    pub title: String,
    pub default_behavior: String,
    pub description: String,
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemArtifactRetentionPolicy {
    pub summary: Vec<String>,
    pub classes: Vec<ItemArtifactRetentionClass>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ImportLocalParams {
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) add_to_localization_workspace: bool,
    #[serde(default = "default_true")]
    pub(crate) apply_batch_on_import: bool,
    #[serde(default)]
    pub(crate) reuse_existing_item: bool,
    #[serde(default)]
    pub(crate) duplicate_of_item_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct InstallPhase2PacksV1Params {
    #[serde(default)]
    resume_localization_run: Option<LocalizationRunRequest>,
    /// WP-0229: bypass installed-status and prior-done short-circuits only for
    /// an explicit operator repair request. Old queued rows deserialize false.
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AsrLocalParams {
    pub(crate) item_id: String,
    pub(crate) lang: Option<String>,
    pub(crate) model_id: String,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

impl AsrLocalParams {
    pub(crate) fn standalone(item_id: String, lang: Option<String>, model_id: String) -> Self {
        Self {
            item_id,
            lang: lang.map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty() && value != "auto"),
            model_id,
            batch_on_import: false,
            pipeline: None,
        }
    }

    pub(crate) fn is_standalone(&self) -> bool {
        !self.batch_on_import && self.pipeline.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TranslateLocalParams {
    pub(crate) item_id: String,
    pub(crate) source_track_id: String,
    pub(crate) model_id: String,
    #[serde(default)]
    pub(crate) glossary_entries: Option<Vec<translate::GlossaryEntry>>,
    #[serde(default)]
    pub(crate) translation_style: Option<translate::TranslationStyleSettings>,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

impl TranslateLocalParams {
    pub(crate) fn standalone(
        item_id: String,
        source_track_id: String,
        model_id: String,
        glossary_entries: Vec<translate::GlossaryEntry>,
        translation_style: translate::TranslationStyleSettings,
    ) -> Self {
        Self {
            item_id,
            source_track_id,
            model_id,
            glossary_entries: Some(glossary_entries),
            translation_style: Some(translation_style),
            batch_on_import: false,
            pipeline: None,
        }
    }

    pub(crate) fn is_standalone(&self) -> bool {
        !self.batch_on_import && self.pipeline.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DiarizeLocalV1Params {
    pub(crate) item_id: String,
    pub(crate) source_track_id: String,
    #[serde(default)]
    pub(crate) backend: Option<String>,
    #[serde(default)]
    pub(crate) speaker_count: DiarizationSpeakerCountRequest,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

impl DiarizeLocalV1Params {
    pub(crate) fn standalone(
        item_id: String, source_track_id: String, speaker_count: DiarizationSpeakerCountRequest,
    ) -> Self {
        Self {
            item_id, source_track_id, backend: Some("baseline".into()), speaker_count,
            batch_on_import: false, pipeline: None,
        }
    }

    pub(crate) fn is_standalone(&self) -> bool {
        !self.batch_on_import && self.pipeline.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TtsPreviewPyttsx3V1Params {
    item_id: String,
    source_track_id: String,
    #[serde(default)]
    batch_on_import: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TtsNeuralLocalV1Params {
    item_id: String,
    source_track_id: String,
    #[serde(default)]
    batch_on_import: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DubVoicePreservingV1Params {
    item_id: String,
    source_track_id: String,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExperimentalVoiceBackendRenderV1Params {
    item_id: String,
    source_track_id: String,
    backend_id: String,
    #[serde(default)]
    variant_label: Option<String>,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MixDubPreviewV1Params {
    item_id: String,
    #[serde(default)]
    ducking_strength: Option<f32>,
    #[serde(default)]
    loudness_target_lufs: Option<f32>,
    #[serde(default)]
    timing_fit_enabled: Option<bool>,
    #[serde(default)]
    timing_fit_min_factor: Option<f32>,
    #[serde(default)]
    timing_fit_max_factor: Option<f32>,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MuxDubPreviewV1Params {
    item_id: String,
    #[serde(default)]
    output_container: Option<String>,
    #[serde(default)]
    keep_original_audio: Option<bool>,
    #[serde(default)]
    dubbed_audio_lang: Option<String>,
    #[serde(default)]
    original_audio_lang: Option<String>,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SeparateAudioSpleeterParams {
    item_id: String,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SeparateAudioDemucsV1Params {
    item_id: String,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CleanVocalsV1Params {
    item_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QcReportV1Params {
    item_id: String,
    track_id: String,
    #[serde(default)]
    variant_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExportPackV1Params {
    item_id: String,
    #[serde(default)]
    include_alternates: bool,
    #[serde(default)]
    variant_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SpeakerRenderOverride {
    pub speaker_key: String,
    pub tts_voice_id: Option<String>,
    pub tts_voice_profile_path: Option<String>,
    #[serde(default)]
    pub tts_voice_profile_paths: Vec<String>,
    pub style_preset: Option<String>,
    pub prosody_preset: Option<String>,
    pub pronunciation_overrides: Option<String>,
    pub render_mode: Option<String>,
    pub subtitle_prosody_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DiarizationSpeakerCountRequest {
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default, alias = "exactSpeakers")]
    pub exact_speakers: Option<u32>,
    #[serde(default, alias = "minSpeakers")]
    pub min_speakers: Option<u32>,
    #[serde(default, alias = "maxSpeakers")]
    pub max_speakers: Option<u32>,
}

impl DiarizationSpeakerCountRequest {
    fn has_operator_value(&self) -> bool {
        self.mode
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_some()
            || self.exact_speakers.is_some()
            || self.min_speakers.is_some()
            || self.max_speakers.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct NormalizedDiarizationSpeakerCount {
    pub(crate) mode: String,
    pub(crate) exact_speakers: Option<u32>,
    pub(crate) min_speakers: Option<u32>,
    pub(crate) max_speakers: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LocalizationPipelineOptions {
    #[serde(default)]
    pub auto_pipeline: bool,
    #[serde(default)]
    pub output_mode: Option<String>,
    #[serde(default)]
    pub source_track_id: Option<String>,
    #[serde(default)]
    pub separation_backend: Option<String>,
    #[serde(default)]
    pub queue_export_pack: bool,
    #[serde(default)]
    pub queue_qc: bool,
    #[serde(default)]
    pub variant_label: Option<String>,
    #[serde(default)]
    pub tts_backend_id: Option<String>,
    #[serde(default)]
    pub speaker_overrides: Vec<SpeakerRenderOverride>,
    #[serde(default, alias = "speakerCount")]
    pub speaker_count: DiarizationSpeakerCountRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizationBatchRequest {
    pub item_ids: Vec<String>,
    pub template_id: Option<String>,
    pub cast_pack_id: Option<String>,
    pub separation_backend: Option<String>,
    #[serde(default)]
    pub queue_export_pack: bool,
    #[serde(default)]
    pub queue_qc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizationBatchItemResult {
    pub item_id: String,
    pub title: String,
    pub track_id: Option<String>,
    pub applied_mapping_count: usize,
    pub warnings: Vec<String>,
    pub queued_jobs: Vec<JobRow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizationBatchQueueSummary {
    pub batch_id: String,
    pub queued_jobs_total: usize,
    pub items: Vec<LocalizationBatchItemResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizationRunRequest {
    pub item_id: String,
    pub asr_lang: Option<String>,
    pub separation_backend: Option<String>,
    #[serde(default)]
    pub output_mode: Option<String>,
    #[serde(default)]
    pub queue_export_pack: bool,
    #[serde(default)]
    pub queue_qc: bool,
    #[serde(default, alias = "speakerCount")]
    pub speaker_count: DiarizationSpeakerCountRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizationRunQueueSummary {
    pub batch_id: String,
    pub item_id: String,
    pub title: String,
    pub stage: String,
    pub source_track_id: Option<String>,
    pub translated_track_id: Option<String>,
    pub queued_jobs: Vec<JobRow>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct LocalizationContinuationOutcome {
    stage: String,
    source_track_id: Option<String>,
    translated_track_id: Option<String>,
    queued_jobs: Vec<JobRow>,
    notes: Vec<String>,
    // WP-0262: set true only for the terminal case where the localization pipeline could not
    // build a per-speaker voice reference for multi-speaker audio and therefore queued nothing.
    // Consumers turn this into a VISIBLE terminal job/item state instead of a silent stall.
    voice_reference_blocked: bool,
}

#[derive(Debug, Clone)]
enum LocalizationNextStageDecision {
    Translate,
    Diarize,
    VoicePlanBlocked { missing_speakers: Vec<String> },
    Dub,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExperimentalBackendBatchRequest {
    pub item_ids: Vec<String>,
    pub backend_ids: Vec<String>,
    pub variant_label: Option<String>,
    #[serde(default)]
    pub auto_pipeline: bool,
    pub separation_backend: Option<String>,
    #[serde(default)]
    pub queue_export_pack: bool,
    #[serde(default)]
    pub queue_qc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExperimentalBackendBatchItemResult {
    pub item_id: String,
    pub title: String,
    pub track_id: Option<String>,
    pub queued_jobs: Vec<JobRow>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExperimentalBackendBatchQueueSummary {
    pub batch_id: String,
    pub backend_ids: Vec<String>,
    pub queued_jobs_total: usize,
    pub warnings: Vec<String>,
    pub items: Vec<ExperimentalBackendBatchItemResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceAbPreviewRequest {
    pub item_id: String,
    pub source_track_id: String,
    pub speaker_key: String,
    pub separation_backend: Option<String>,
    #[serde(default)]
    pub queue_qc: bool,
    #[serde(default)]
    pub queue_export_pack: bool,
    #[serde(default)]
    pub variant_a_label: Option<String>,
    #[serde(default)]
    pub variant_b_label: Option<String>,
    #[serde(default)]
    pub variant_a_override: SpeakerRenderOverride,
    #[serde(default)]
    pub variant_b_override: SpeakerRenderOverride,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceAbPreviewQueueSummary {
    pub batch_id: String,
    pub variant_a_label: String,
    pub variant_b_label: String,
    pub queued_jobs: Vec<JobRow>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DiarizeLocalV1Output {
    pub(crate) schema_version: Option<u32>,
    #[serde(default)]
    pub(crate) algorithm: Option<String>,
    #[serde(default)]
    pub(crate) speaker_count: Option<serde_json::Value>,
    #[serde(default)]
    pub(crate) observed_speakers: Vec<String>,
    pub(crate) segments: Vec<DiarizeLocalV1Segment>,
    #[serde(default)]
    exclusive_segments: Vec<DiarizeLocalV1Segment>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DiarizeLocalV1Segment {
    start_ms: i64,
    end_ms: i64,
    speaker: String,
}

#[derive(Debug, Clone, Deserialize)]
struct TtsPreviewManifest {
    segments: Vec<TtsPreviewManifestSegment>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCloneIntent {
    Clone,
    StandardTts,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCloneSegmentOutcome {
    Converted,
    StandardTts,
    FallbackTts,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCloneRunOutcome {
    ClonePreserved,
    PartialFallback,
    FallbackOnly,
    StandardTtsOnly,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct VoiceCloneOutcomeSummary {
    pub(crate) clone_requested_segments: usize,
    pub(crate) clone_converted_segments: usize,
    pub(crate) clone_fallback_segments: usize,
    pub(crate) standard_tts_segments: usize,
    pub(crate) outcome: Option<VoiceCloneRunOutcome>,
}

#[derive(Debug, Clone, Deserialize)]
struct VoiceCloneReport {
    #[serde(default)]
    segments_total: usize,
    #[serde(default)]
    segments_base_ok: usize,
    #[serde(default)]
    segments_converted_ok: usize,
    #[serde(default)]
    voice_clone_outcome: Option<VoiceCloneRunOutcome>,
    #[serde(default)]
    voice_clone_requested_segments: usize,
    #[serde(default)]
    voice_clone_converted_segments: usize,
    #[serde(default)]
    voice_clone_fallback_segments: usize,
    #[serde(default)]
    voice_clone_standard_tts_segments: usize,
    #[serde(default)]
    segments: Vec<VoiceCloneReportSegment>,
}

#[derive(Debug, Clone, Deserialize)]
struct VoiceCloneReportSegment {
    index: u32,
    #[serde(default)]
    voice_clone_intent: Option<VoiceCloneIntent>,
    #[serde(default)]
    voice_clone_outcome: Option<VoiceCloneSegmentOutcome>,
    #[serde(default)]
    error: Option<String>,
}

fn cosyvoice_failed_segment_diagnostics(
    report: &VoiceCloneReport,
    stderr: &[u8],
) -> Option<serde_json::Value> {
    let failed: Vec<u32> = report
        .segments
        .iter()
        .filter(|segment| segment.voice_clone_outcome == Some(VoiceCloneSegmentOutcome::Failed))
        .map(|segment| segment.index)
        .collect();
    if failed.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(stderr);
    let start = text
        .char_indices()
        .rev()
        .nth(16_383)
        .map_or(0, |(index, _)| index);
    Some(serde_json::json!({
        "failed_segment_indices": failed,
        "stderr_tail": &text[start..],
        "stderr_truncated": start > 0,
    }))
}

fn voice_clone_intent_for_render_mode(render_mode: Option<&str>) -> VoiceCloneIntent {
    if render_mode.is_some_and(|value| value.trim() == "standard_tts") {
        VoiceCloneIntent::StandardTts
    } else {
        VoiceCloneIntent::Clone
    }
}

fn classify_voice_clone_run_outcome(
    clone_requested_segments: usize,
    clone_converted_segments: usize,
    clone_fallback_segments: usize,
    standard_tts_segments: usize,
) -> Option<VoiceCloneRunOutcome> {
    if clone_requested_segments == 0 {
        if standard_tts_segments > 0 {
            Some(VoiceCloneRunOutcome::StandardTtsOnly)
        } else {
            None
        }
    } else if clone_converted_segments >= clone_requested_segments && clone_fallback_segments == 0 {
        Some(VoiceCloneRunOutcome::ClonePreserved)
    } else if clone_converted_segments > 0 {
        Some(VoiceCloneRunOutcome::PartialFallback)
    } else {
        Some(VoiceCloneRunOutcome::FallbackOnly)
    }
}

fn summarize_voice_clone_outcome_segments(
    segments: &[VoiceCloneReportSegment],
) -> VoiceCloneOutcomeSummary {
    let mut summary = VoiceCloneOutcomeSummary::default();
    for segment in segments {
        match segment.voice_clone_intent {
            Some(VoiceCloneIntent::Clone) => summary.clone_requested_segments += 1,
            Some(VoiceCloneIntent::StandardTts) => summary.standard_tts_segments += 1,
            None => {}
        }
        match segment.voice_clone_outcome {
            Some(VoiceCloneSegmentOutcome::Converted) => summary.clone_converted_segments += 1,
            Some(VoiceCloneSegmentOutcome::FallbackTts) => summary.clone_fallback_segments += 1,
            Some(VoiceCloneSegmentOutcome::StandardTts) if segment.voice_clone_intent.is_none() => {
                summary.standard_tts_segments += 1;
            }
            _ => {}
        }
    }
    summary.outcome = classify_voice_clone_run_outcome(
        summary.clone_requested_segments,
        summary.clone_converted_segments,
        summary.clone_fallback_segments,
        summary.standard_tts_segments,
    );
    summary
}

fn summarize_voice_clone_report(report: &VoiceCloneReport) -> VoiceCloneOutcomeSummary {
    let mut summary = VoiceCloneOutcomeSummary {
        clone_requested_segments: report.voice_clone_requested_segments,
        clone_converted_segments: report.voice_clone_converted_segments,
        clone_fallback_segments: report.voice_clone_fallback_segments,
        standard_tts_segments: report.voice_clone_standard_tts_segments,
        outcome: report.voice_clone_outcome.clone(),
    };
    if summary.clone_requested_segments == 0
        && summary.clone_converted_segments == 0
        && summary.clone_fallback_segments == 0
        && summary.standard_tts_segments == 0
        && !report.segments.is_empty()
    {
        summary = summarize_voice_clone_outcome_segments(&report.segments);
    } else if summary.outcome.is_none() {
        summary.outcome = classify_voice_clone_run_outcome(
            summary.clone_requested_segments,
            summary.clone_converted_segments,
            summary.clone_fallback_segments,
            summary.standard_tts_segments,
        );
    }
    summary
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TtsManifestMeta {
    #[serde(default)]
    backend: Option<String>,
    #[serde(default)]
    item_id: Option<String>,
    #[serde(default)]
    track_id: Option<String>,
    #[serde(default)]
    voice_clone_outcome: Option<VoiceCloneRunOutcome>,
    #[serde(default)]
    voice_clone_requested_segments: usize,
    #[serde(default)]
    voice_clone_converted_segments: usize,
    #[serde(default)]
    voice_clone_fallback_segments: usize,
    #[serde(default)]
    voice_clone_standard_tts_segments: usize,
    #[serde(default)]
    segments: Vec<TtsPreviewManifestSegment>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TtsPreviewManifestSegment {
    pub(crate) index: u32,
    pub(crate) start_ms: i64,
    pub(crate) end_ms: i64,
    #[serde(default)]
    pub(crate) speaker: Option<String>,
    #[serde(default)]
    pub(crate) audio_path: Option<String>,
    #[serde(default)]
    pub(crate) audio_exists: bool,
    #[serde(default)]
    pub(crate) voice_clone_intent: Option<VoiceCloneIntent>,
    #[serde(default)]
    pub(crate) voice_clone_outcome: Option<VoiceCloneSegmentOutcome>,
    #[serde(default)]
    pub(crate) voice_clone_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct QcThresholds {
    pub(crate) cps_warn: f32,
    pub(crate) cps_fail: f32,
    pub(crate) line_chars_warn: usize,
    pub(crate) line_chars_fail: usize,
    pub(crate) overlap_warn_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct QcSummary {
    pub(crate) total_segments: usize,
    pub(crate) issues_total: usize,
    pub(crate) issues_by_kind: std::collections::BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct QcIssueRecord {
    pub(crate) kind: String,
    pub(crate) severity: String,
    pub(crate) segment_index: u32,
    pub(crate) start_ms: i64,
    pub(crate) end_ms: i64,
    pub(crate) message: String,
    pub(crate) value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) speaker_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) artifact_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct VoiceAudioStats {
    pub(crate) duration_ms: i64,
    pub(crate) sample_rate: u32,
    pub(crate) peak_abs: f32,
    pub(crate) rms: f32,
    pub(crate) clipped_ratio: f32,
    pub(crate) silence_ratio: f32,
    pub(crate) zero_cross_ratio: f32,
    pub(crate) pitch_hz: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct VoiceReferenceQcRecord {
    pub(crate) speaker_key: String,
    pub(crate) path: String,
    pub(crate) label: Option<String>,
    pub(crate) stats: VoiceAudioStats,
    pub(crate) warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct VoiceOutputQcRecord {
    pub(crate) speaker_key: Option<String>,
    pub(crate) segment_index: u32,
    pub(crate) path: String,
    pub(crate) stats: VoiceAudioStats,
    pub(crate) warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct VoiceQcReportSection {
    pub(crate) references: Vec<VoiceReferenceQcRecord>,
    pub(crate) outputs: Vec<VoiceOutputQcRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct QcReportV1 {
    pub(crate) schema_version: u32,
    pub(crate) generated_at_ms: i64,
    pub(crate) item_id: String,
    pub(crate) track_id: String,
    pub(crate) lang: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) variant_label: Option<String>,
    pub(crate) thresholds: QcThresholds,
    pub(crate) tts_backend: Option<String>,
    pub(crate) tts_manifest_path: Option<String>,
    pub(crate) issues: Vec<QcIssueRecord>,
    pub(crate) voice: VoiceQcReportSection,
    pub(crate) summary: QcSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DummySleepParams {
    seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DownloadDirectUrlParams {
    url: String,
    /// Stable provider page/asset identity when `url` is an expiring direct media URL.
    #[serde(default)]
    canonical_source_url: Option<String>,
    /// Resolution time for expiring provider CDN URLs. Old queued/retried work re-resolves from
    /// `canonical_source_url` before transfer instead of replaying a dead signed URL.
    #[serde(default)]
    provider_url_resolved_at_ms: Option<i64>,
    #[serde(default)]
    provider: String,
    #[serde(default, skip_serializing)]
    auth_cookie: Option<String>,
    #[serde(default)]
    output_subdir: Option<String>,
    #[serde(default)]
    output_dir: Option<String>,
    #[serde(default)]
    use_browser_cookies: bool,
    #[serde(default)]
    browser_cookie_source: Option<String>,
    #[serde(default)]
    subscription_id: Option<String>,
    #[serde(default)]
    subscription_order: Option<u64>,
    #[serde(default)]
    subscription_batch_created_at_ms: Option<i64>,
    /// Enqueue-time source snapshot retained when the subscription lookup is unavailable later.
    #[serde(default)]
    source_display_name: Option<String>,
    #[serde(default)]
    source_page_url: Option<String>,
    #[serde(default)]
    preset_id: Option<String>,
    #[serde(default)]
    output_path_template: Option<String>,
    #[serde(default)]
    filename_template: Option<String>,
    #[serde(default)]
    format_preference: Option<String>,
    #[serde(default)]
    quality_preference: Option<String>,
    #[serde(default)]
    yt_dlp_retries: u32,
    #[serde(default)]
    yt_dlp_fragment_retries: u32,
    #[serde(default)]
    yt_dlp_concurrent_fragments: u32,
    #[serde(default)]
    yt_dlp_limit_rate: Option<String>,
    #[serde(default)]
    yt_dlp_throttled_rate: Option<String>,
    #[serde(default)]
    yt_dlp_file_access_retries: u32,
    #[serde(default)]
    yt_dlp_sleep_interval: u32,
    #[serde(default)]
    yt_dlp_sleep_requests: u32,
    #[serde(default)]
    subtitle_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct YoutubeSubscriptionRefreshV1Params {
    subscription_id: String,
    #[serde(default)]
    source_display_name: Option<String>,
    #[serde(default)]
    source_page_url: Option<String>,
    #[serde(default)]
    max_items: Option<usize>,
    #[serde(default)]
    output_dir: Option<String>,
    #[serde(default)]
    preset_id: Option<String>,
}

pub(crate) fn youtube_refresh_subscription_id(params_json: &str) -> Option<String> {
    serde_json::from_str::<YoutubeSubscriptionRefreshV1Params>(params_json)
        .ok().map(|params| params.subscription_id)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DownloadImageBatchParams {
    start_urls: Vec<String>,
    max_pages: usize,
    delay_ms: u64,
    allow_cross_domain: bool,
    follow_content_links: bool,
    skip_url_keywords: Vec<String>,
    output_subdir: String,
    #[serde(default)]
    output_dir: Option<String>,
    #[serde(default, skip_serializing)]
    auth_cookie: Option<String>,
    #[serde(default)]
    source_subscription_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct DownloadTarget {
    pub(crate) url: String,
    provider: &'static str,
    canonical_source_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRuntimeSettings {
    pub max_concurrency: usize,
}

/// Independently bounded scheduler budgets exposed to the desktop Options surface. These are
/// deliberately provider/workflow tracks rather than a global worker count: a busy YouTube
/// backlog must never consume the Instagram, general-video, image, or localization capacity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobTrackRuntimeSettings {
    pub youtube_single: usize,
    pub youtube_recurring: usize,
    pub instagram_single: usize,
    pub instagram_recurring: usize,
    pub tiktok_single: usize,
    pub tiktok_recurring: usize,
    pub other_video: usize,
    pub image_archive: usize,
    pub localization: usize,
}

impl JobTrackRuntimeSettings {
    pub(crate) fn for_track(&self, track: JobTrack) -> usize {
        match track {
            JobTrack::YoutubeSingle => self.youtube_single,
            JobTrack::YoutubeRecurring => self.youtube_recurring,
            JobTrack::InstagramSingle => self.instagram_single,
            JobTrack::InstagramRecurring => self.instagram_recurring,
            JobTrack::TiktokSingle => self.tiktok_single,
            JobTrack::TiktokRecurring => self.tiktok_recurring,
            JobTrack::OtherVideo => self.other_video,
            JobTrack::ImageArchive => self.image_archive,
            JobTrack::Localization => self.localization,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        for (name, value) in [
            ("youtube_single", self.youtube_single),
            ("youtube_recurring", self.youtube_recurring),
            ("instagram_single", self.instagram_single),
            ("instagram_recurring", self.instagram_recurring),
            ("tiktok_single", self.tiktok_single),
            ("tiktok_recurring", self.tiktok_recurring),
            ("other_video", self.other_video),
            ("image_archive", self.image_archive),
            ("localization", self.localization),
        ] {
            if !(1..=MAX_MAX_CONCURRENT_JOBS).contains(&value) {
                return Err(EngineError::InstallFailed(format!(
                    "job track limit {name} must be between 1 and {MAX_MAX_CONCURRENT_JOBS}"
                )));
            }
        }
        Ok(())
    }
}

/// Canonical status totals for one persisted job-track value. These numbers are derived from one
/// read-only `GROUP BY track, status` query over the durable job table; they are never inferred
/// from a preview, filter, page, URL, or legacy scheduler fallback.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JobTrackStatusTotals {
    pub queued: u64,
    pub running: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub canceled: u64,
    pub total: u64,
}

/// One of the six independently scheduled product tracks in the canonical runtime snapshot.
/// `configured_budget` is the persisted setting the runner reads; `effective_budget` is zero
/// only when this track is paused/held by a scheduler control, never because a bounded UI
/// preview happens not to contain rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobTrackRuntimeRow {
    pub track: JobTrack,
    pub configured_budget: usize,
    pub effective_budget: usize,
    pub paused: bool,
    pub hold_reason: Option<String>,
    pub queued: u64,
    pub running: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub canceled: u64,
    pub total: u64,
}

/// Live state for the single safe start/pacing gate shared by both YouTube tracks. This is a
/// runner-owned observation rather than a second pacing calculation in UI, bridge, or tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct YoutubeSharedGateSnapshot {
    /// `ready`, `waiting`, or `held`.
    pub state: String,
    pub next_eligible_at_ms: Option<i64>,
    pub hold_reason: Option<String>,
    /// WP-0320: the durable download-operation protection mode (`normal`, `cautious`,
    /// `conservative`, `cooldown`, `hold`) for the current auth fingerprint/runtime epoch, or
    /// `None` when adaptive protection is disabled or the policy state could not be read.
    pub mode: Option<String>,
    /// `cooldown_failed_probe_count + 1` while `mode == "cooldown"`, else `0`. This is the
    /// operator-facing "attempt N" number, not the zero-based internal escalation counter.
    pub cooldown_attempt: u32,
    pub entered_at_ms: Option<i64>,
}

/// The sole public producer contract for Jobs controls, the agent bridge, and diagnostics.
/// `tracks` is always emitted in `JobTrack::ALL` order; invalid, empty, and NULL persisted track
/// values are reported only in `unclassified`, never guessed into a product track.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobTracksRuntimeSnapshot {
    pub tracks: Vec<JobTrackRuntimeRow>,
    pub unclassified: JobTrackStatusTotals,
    pub youtube_gate: YoutubeSharedGateSnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_file_identity_diagnostics: Option<tools::ProviderFileIdentityDiagnostics>,
}

fn canonical_import_path(path: &str) -> Result<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed(
            "import path is required".to_string(),
        ));
    }
    Ok(Path::new(trimmed)
        .canonicalize()?
        .to_string_lossy()
        .to_string())
}

pub(crate) fn import_path_match_key(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(not(feature = "surreal_only"))]
pub fn enqueue_import_local(
    paths: &AppPaths,
    path: String,
    add_to_localization_workspace: bool,
    apply_batch_on_import: bool,
) -> Result<JobRow> {
    let canonical_path = canonical_import_path(&path)?;

    if add_to_localization_workspace {
        if let Some(existing_job) = sqlite::active_localization_import_for_path(paths, &canonical_path)? {
            return Ok(existing_job);
        }

        if let Some(item) =
            library::get_item_by_canonical_media_path(paths, Path::new(&canonical_path))?
        {
            library::add_item_to_localization_workspace(
                paths,
                &item.id,
                "localization_import_reuse",
                Some(&item.media_path),
            )?;
            return sqlite::enqueue_completed_import_reuse_job(
                paths,
                canonical_path,
                item,
                add_to_localization_workspace,
                apply_batch_on_import,
            );
        }
    }

    let params_json = serde_json::to_string(&ImportLocalParams {
        path: canonical_path.clone(),
        add_to_localization_workspace,
        apply_batch_on_import,
        reuse_existing_item: false,
        duplicate_of_item_id: None,
    })?;
    let batch_id = if apply_batch_on_import {
        Some(Uuid::new_v4().to_string())
    } else {
        None
    };
    let track = if add_to_localization_workspace {
        JobTrack::Localization
    } else {
        JobTrack::OtherVideo
    };
    sqlite::enqueue_new_localization_import_atomically(paths, &canonical_path, params_json, batch_id, track)
}

#[cfg(not(feature = "surreal_only"))]
fn track_speaker_keys(paths: &AppPaths, track_id: &str) -> Result<Vec<String>> {
    let doc = subtitle_tracks::load_document(paths, track_id)?;
    let mut speakers = doc
        .segments
        .iter()
        .filter_map(|segment| segment.speaker.as_ref())
        .map(|speaker| speaker.trim().to_string())
        .filter(|speaker| !speaker.is_empty())
        .collect::<Vec<_>>();
    speakers.sort();
    speakers.dedup();
    Ok(speakers)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SubtitleDocumentSegmentStats {
    raw_segment_count: usize,
    usable_segment_count: usize,
}

fn subtitle_document_segment_stats(
    doc: &subtitles::SubtitleDocument,
) -> SubtitleDocumentSegmentStats {
    SubtitleDocumentSegmentStats {
        raw_segment_count: doc.segments.len(),
        usable_segment_count: subtitles::usable_segment_count(doc),
    }
}

pub(crate) fn empty_transcript_reason(raw_segment_count: usize, usable_segment_count: usize) -> &'static str {
    if raw_segment_count == 0 {
        "no_speech_detected"
    } else if usable_segment_count == 0 {
        "all_segments_empty_after_filtering"
    } else {
        "usable_segments_present"
    }
}

pub(crate) fn empty_transcript_error_message(
    stage_label: &str,
    raw_segment_count: usize,
    usable_segment_count: usize,
    media_path: &str,
) -> String {
    let reason = empty_transcript_reason(raw_segment_count, usable_segment_count);
    format!(
        "{stage_label} produced no usable subtitle segments ({reason}; raw segments: {raw_segment_count}; usable segments: {usable_segment_count}; media: {media_path}). No downstream localization stages were queued."
    )
}

// WP-0262: plain operator-facing message used when the multi-speaker localization pipeline could
// not build a per-speaker voice reference and therefore queued nothing. Surfaced as a VISIBLE
// terminal job failure so the operator is not left staring at a silently stalled item.
const VOICE_REFERENCE_BLOCKED_MESSAGE: &str =
    "Couldn't build a voice reference for one or more speakers - try single-speaker or add a reference";

// WP-0262: build the operator-facing message for a voice-reference-blocked continuation outcome,
// appending the pipeline notes (which name the affected speakers) when available.
fn voice_reference_blocked_message(notes: &[String]) -> String {
    let mut message = VOICE_REFERENCE_BLOCKED_MESSAGE.to_string();
    let detail = notes
        .iter()
        .map(|note| note.trim())
        .filter(|note| !note.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !detail.is_empty() {
        message.push_str(" (");
        message.push_str(&detail);
        message.push(')');
    }
    message
}

fn empty_track_stage(track: &subtitle_tracks::SubtitleTrackRow) -> String {
    match track.kind.as_str() {
        "source" => "empty_source_track".to_string(),
        "translated" => "empty_translation_track".to_string(),
        other => format!("empty_{other}_track"),
    }
}

fn empty_track_continuation_outcome(
    track: &subtitle_tracks::SubtitleTrackRow,
    stats: SubtitleDocumentSegmentStats,
) -> LocalizationContinuationOutcome {
    let stage = empty_track_stage(track);
    LocalizationContinuationOutcome {
        stage,
        source_track_id: if track.kind == "source" {
            Some(track.id.clone())
        } else {
            None
        },
        translated_track_id: if track.kind == "translated" {
            Some(track.id.clone())
        } else {
            None
        },
        queued_jobs: Vec::new(),
        notes: vec![format!(
            "The {} track contains no usable subtitle segments ({}; raw segments: {}; usable segments: {}). Re-run the failed prerequisite stage before continuing localization.",
            track.kind,
            empty_transcript_reason(stats.raw_segment_count, stats.usable_segment_count),
            stats.raw_segment_count,
            stats.usable_segment_count
        )],
        ..Default::default()
    }
}

#[cfg(not(feature = "surreal_only"))]
fn missing_voice_plan_speakers(
    paths: &AppPaths,
    item_id: &str,
    track_id: &str,
) -> Result<Vec<String>> {
    let speakers = track_speaker_keys(paths, track_id)?;
    if speakers.is_empty() {
        return Ok(Vec::new());
    }

    let settings = speaker_render_settings_by_key(paths, item_id)?;
    let mut missing = Vec::new();
    for speaker_key in speakers {
        let setting = settings.get(&speaker_key).cloned().unwrap_or_default();
        if setting.render_mode.as_deref() == Some("standard_tts") {
            continue;
        }
        let has_profile = !setting.profile_paths.is_empty()
            || setting
                .primary_profile_path
                .as_deref()
                .map(str::trim)
                .is_some_and(|value| !value.is_empty());
        if !has_profile {
            missing.push(speaker_key);
        }
    }
    Ok(missing)
}

#[cfg(not(feature = "surreal_only"))]
fn decide_localization_next_stage(
    paths: &AppPaths,
    item_id: &str,
    track: &subtitle_tracks::SubtitleTrackRow,
) -> Result<LocalizationNextStageDecision> {
    if track.kind == "source" {
        return Ok(LocalizationNextStageDecision::Translate);
    }

    if track.kind == "translated" && normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng")
    {
        let speakers = track_speaker_keys(paths, &track.id)?;
        if speakers.is_empty() {
            return Ok(LocalizationNextStageDecision::Diarize);
        }
        let missing = missing_voice_plan_speakers(paths, item_id, &track.id)?;
        if !missing.is_empty() {
            return Ok(LocalizationNextStageDecision::VoicePlanBlocked {
                missing_speakers: missing,
            });
        }
        return Ok(LocalizationNextStageDecision::Dub);
    }

    Ok(LocalizationNextStageDecision::Translate)
}

pub(crate) fn localization_output_mode(raw: Option<&str>) -> Result<String> {
    let value = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("dub")
        .to_lowercase();
    match value.as_str() {
        "dub" | "subtitles" => Ok(value),
        _ => Err(EngineError::InstallFailed(format!(
            "unsupported localization output mode: {value}"
        ))),
    }
}

fn clamp_diarization_speaker_count(raw: Option<u32>) -> Option<u32> {
    raw.filter(|value| *value > 0)
        .map(|value| value.min(DIARIZATION_SPEAKER_COUNT_MAX))
}

pub(crate) fn normalize_diarization_speaker_count(
    request: &DiarizationSpeakerCountRequest,
) -> Result<NormalizedDiarizationSpeakerCount> {
    let mode = request
        .mode
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("auto")
        .to_lowercase();

    match mode.as_str() {
        "auto" => Ok(NormalizedDiarizationSpeakerCount {
            mode,
            exact_speakers: None,
            min_speakers: None,
            max_speakers: None,
        }),
        "exact" => Ok(NormalizedDiarizationSpeakerCount {
            mode,
            exact_speakers: Some(
                clamp_diarization_speaker_count(request.exact_speakers).unwrap_or(2),
            ),
            min_speakers: None,
            max_speakers: None,
        }),
        "range" => {
            let mut min_speakers =
                clamp_diarization_speaker_count(request.min_speakers).unwrap_or(2);
            let mut max_speakers =
                clamp_diarization_speaker_count(request.max_speakers).unwrap_or(4);
            if min_speakers > max_speakers {
                std::mem::swap(&mut min_speakers, &mut max_speakers);
            }
            Ok(NormalizedDiarizationSpeakerCount {
                mode,
                exact_speakers: None,
                min_speakers: Some(min_speakers),
                max_speakers: Some(max_speakers),
            })
        }
        other => Err(EngineError::InstallFailed(format!(
            "unsupported diarization speaker count mode: {other}"
        ))),
    }
}

pub(crate) fn assign_diarization_speakers(
    source: &subtitles::SubtitleDocument, assignment_segments: &[DiarizeLocalV1Segment],
) -> subtitles::SubtitleDocument {
    let mut labeled = source.clone();
    for seg in &mut labeled.segments {
        let mut best_speaker = None;
        let mut best_overlap = 0;
        for diarized in assignment_segments {
            let overlap = seg.end_ms.min(diarized.end_ms) - seg.start_ms.max(diarized.start_ms);
            if overlap > best_overlap {
                best_overlap = overlap;
                best_speaker = Some(diarized.speaker.as_str());
            }
        }
        seg.speaker = best_speaker.map(str::to_owned);
    }
    labeled
}

fn diarization_speaker_count_filename_suffix(
    speaker_count: &NormalizedDiarizationSpeakerCount,
) -> String {
    match speaker_count.mode.as_str() {
        "exact" => speaker_count
            .exact_speakers
            .map(|value| format!(".exact-{value}"))
            .unwrap_or_default(),
        "range" => match (speaker_count.min_speakers, speaker_count.max_speakers) {
            (Some(min_speakers), Some(max_speakers)) => {
                format!(".range-{min_speakers}-{max_speakers}")
            }
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn effective_diarization_speaker_count_request(
    params: &DiarizeLocalV1Params,
) -> DiarizationSpeakerCountRequest {
    if params.speaker_count.has_operator_value() {
        return params.speaker_count.clone();
    }
    params
        .pipeline
        .as_ref()
        .map(|pipeline| pipeline.speaker_count.clone())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Default)]
struct AutoVoiceReferenceOutcome {
    applied_speakers: Vec<String>,
    failed_speakers: Vec<String>,
    notes: Vec<String>,
}

#[cfg(not(feature = "surreal_only"))]
fn auto_apply_source_voice_references_for_missing_speakers(
    paths: &AppPaths,
    item_id: &str,
    track_id: &str,
    missing_speakers: &[String],
) -> AutoVoiceReferenceOutcome {
    let mut outcome = AutoVoiceReferenceOutcome::default();
    for speaker_key in missing_speakers {
        let speaker_key = speaker_key.trim();
        if speaker_key.is_empty() {
            continue;
        }
        match voice_reference_candidates::generate_reference_candidates(
            paths,
            voice_reference_candidates::VoiceReferenceCandidateGenerationRequest {
                item_id: item_id.to_string(),
                track_id: Some(track_id.to_string()),
                speaker_key: Some(speaker_key.to_string()),
                missing_only: true,
            },
        ) {
            Ok(report) => {
                let bundle = report
                    .bundles
                    .iter()
                    .find(|bundle| bundle.speaker_key == speaker_key);
                if !bundle
                    .map(|bundle| bundle.candidate_exists)
                    .unwrap_or(false)
                {
                    outcome.failed_speakers.push(speaker_key.to_string());
                    outcome.notes.push(format!(
                        "Source voice-reference generation did not produce a usable sample for {speaker_key}."
                    ));
                    continue;
                }
                match voice_reference_candidates::apply_reference_candidate(
                    paths,
                    item_id,
                    speaker_key,
                    "append",
                ) {
                    Ok(_) => {
                        outcome.applied_speakers.push(speaker_key.to_string());
                        if let Some(bundle) = bundle {
                            outcome.notes.push(format!(
                                "Generated and attached a source voice sample for {speaker_key} ({} clip(s), {} ms).",
                                bundle.clip_count, bundle.total_duration_ms
                            ));
                        } else {
                            outcome.notes.push(format!(
                                "Generated and attached a source voice sample for {speaker_key}."
                            ));
                        }
                    }
                    Err(err) => {
                        outcome.failed_speakers.push(speaker_key.to_string());
                        outcome.notes.push(format!(
                            "Generated a source voice sample for {speaker_key}, but applying it failed: {err}."
                        ));
                    }
                }
            }
            Err(err) => {
                outcome.failed_speakers.push(speaker_key.to_string());
                outcome.notes.push(format!(
                    "Source voice-reference generation failed for {speaker_key}: {err}."
                ));
            }
        }
    }
    outcome
}

fn localization_resume_request_for_dub(
    item_id: &str,
    pipeline: &LocalizationPipelineOptions,
) -> LocalizationRunRequest {
    LocalizationRunRequest {
        item_id: item_id.to_string(),
        asr_lang: None,
        separation_backend: pipeline.separation_backend.clone(),
        output_mode: Some("dub".to_string()),
        queue_export_pack: pipeline.queue_export_pack,
        queue_qc: pipeline.queue_qc,
        speaker_count: pipeline.speaker_count.clone(),
    }
}

#[cfg(not(feature = "surreal_only"))]
fn queue_voice_setup_for_localization(
    paths: &AppPaths,
    item: &library::LibraryItem,
    track: &subtitle_tracks::SubtitleTrackRow,
    pipeline: &LocalizationPipelineOptions,
    batch_id: Option<String>,
    source_track_id: Option<String>,
    translated_track_id: Option<String>,
    mut notes: Vec<String>,
) -> Result<LocalizationContinuationOutcome> {
    let params_json = serde_json::to_string(&InstallPhase2PacksV1Params {
        resume_localization_run: Some(localization_resume_request_for_dub(&item.id, pipeline)),
        force: false,
    })?;
    let queued_job = enqueue_with_type_item_and_batch_id(
        paths,
        JobType::InstallPhase2PacksV1,
        params_json,
        Some(item.id.clone()),
        batch_id,
    )?;
    notes.push(
        "Voice cloning needs a one-time setup. VoxVulgi queued it and will continue this localization run automatically when setup finishes."
            .to_string(),
    );
    Ok(LocalizationContinuationOutcome {
        stage: "voice_setup".to_string(),
        source_track_id,
        translated_track_id: translated_track_id.or_else(|| Some(track.id.clone())),
        queued_jobs: vec![queued_job],
        notes,
        ..Default::default()
    })
}

#[cfg(not(feature = "surreal_only"))]
fn queue_dub_or_voice_setup_for_localization(
    paths: &AppPaths,
    item: &library::LibraryItem,
    track: &subtitle_tracks::SubtitleTrackRow,
    mut pipeline: LocalizationPipelineOptions,
    batch_id: Option<String>,
    source_track_id: Option<String>,
    translated_track_id: Option<String>,
    mut notes: Vec<String>,
) -> Result<LocalizationContinuationOutcome> {
    let dub_backend_id = resolve_managed_dub_backend_id(paths, &item.id, Some(&pipeline))?;
    pipeline.tts_backend_id = Some(dub_backend_id.clone());
    let backend_ready = if dub_backend_id == "cosyvoice" {
        tools::cosyvoice_pack_status(paths).installed
    } else {
        tools::tts_voice_preserving_local_v1_pack_status(paths).installed
            && tools::tts_neural_local_v1_pack_status(paths).installed
    };
    if !backend_ready {
        return queue_voice_setup_for_localization(
            paths,
            item,
            track,
            &pipeline,
            batch_id,
            source_track_id,
            translated_track_id,
            notes,
        );
    }

    let params_json = serde_json::to_string(&DubVoicePreservingV1Params {
        item_id: item.id.clone(),
        source_track_id: track.id.clone(),
        batch_on_import: false,
        pipeline: Some(LocalizationPipelineOptions {
            source_track_id: Some(track.id.clone()),
            ..pipeline
        }),
    })?;
    let queued_job = enqueue_with_type_item_and_batch_id(
        paths,
        JobType::DubVoicePreservingV1,
        params_json,
        Some(item.id.clone()),
        batch_id,
    )?;
    notes.push(format!(
        "VoxVulgi queued the dubbing pipeline with {dub_backend_id}."
    ));
    Ok(LocalizationContinuationOutcome {
        stage: "dub".to_string(),
        source_track_id,
        translated_track_id: translated_track_id.or_else(|| Some(track.id.clone())),
        queued_jobs: vec![queued_job],
        notes,
        ..Default::default()
    })
}

#[cfg(not(feature = "surreal_only"))]
fn queue_localization_continuation_from_track(
    paths: &AppPaths,
    item: &library::LibraryItem,
    track: &subtitle_tracks::SubtitleTrackRow,
    pipeline: LocalizationPipelineOptions,
    batch_id: Option<String>,
) -> Result<LocalizationContinuationOutcome> {
    let source_track_id = if track.kind == "source" {
        Some(track.id.clone())
    } else {
        latest_source_track(paths, &item.id)?.map(|value| value.id)
    };
    let translated_track_id = if track.kind == "translated"
        && normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng")
    {
        Some(track.id.clone())
    } else {
        latest_translated_english_track(paths, &item.id)?.map(|value| value.id)
    };
    let track_doc = subtitle_tracks::load_document(paths, &track.id)?;
    let track_stats = subtitle_document_segment_stats(&track_doc);
    if track_stats.usable_segment_count == 0 {
        return Ok(empty_track_continuation_outcome(track, track_stats));
    }

    let output_mode = localization_output_mode(pipeline.output_mode.as_deref())?;
    if output_mode == "subtitles"
        && track.kind == "translated"
        && normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng")
    {
        return Ok(LocalizationContinuationOutcome {
            stage: "subtitles".to_string(),
            source_track_id,
            translated_track_id: Some(track.id.clone()),
            queued_jobs: Vec::new(),
            notes: vec![
                "English subtitles are ready; no dubbing stages were requested.".to_string(),
            ],
            ..Default::default()
        });
    }

    let preset_voice_notes = if output_mode == "dub"
        && track.kind == "translated"
        && normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng")
    {
        apply_item_pipeline_preset_voice_defaults(paths, &item.id, &track_doc)?
    } else {
        Vec::new()
    };

    match decide_localization_next_stage(paths, &item.id, track)? {
        LocalizationNextStageDecision::Translate => {
            let params_json = serde_json::to_string(&TranslateLocalParams {
                item_id: item.id.clone(),
                source_track_id: track.id.clone(),
                model_id: paths.effective_asr_model_id(),
                glossary_entries: Some(
                    translate::glossary_bundle(paths, Some(&item.id))?.effective_entries,
                ),
                translation_style: Some(
                    translate::translation_style_load(paths, &item.id)?.unwrap_or_default(),
                ),
                batch_on_import: false,
                pipeline: Some(LocalizationPipelineOptions {
                    source_track_id: Some(track.id.clone()),
                    ..pipeline
                }),
            })?;
            let queued_job = enqueue_with_type_item_and_batch_id(
                paths,
                JobType::TranslateLocal,
                params_json,
                Some(item.id.clone()),
                batch_id,
            )?;
            Ok(LocalizationContinuationOutcome {
                stage: "translate".to_string(),
                source_track_id: Some(track.id.clone()),
                translated_track_id,
                queued_jobs: vec![queued_job],
                notes: vec![
                    "No translated English track was available, so VoxVulgi queued translation first."
                        .to_string(),
                ],
                ..Default::default()
            })
        }
        LocalizationNextStageDecision::Diarize => {
            let params_json = serde_json::to_string(&DiarizeLocalV1Params {
                item_id: item.id.clone(),
                source_track_id: track.id.clone(),
                backend: None,
                speaker_count: pipeline.speaker_count.clone(),
                batch_on_import: false,
                pipeline: Some(LocalizationPipelineOptions {
                    source_track_id: Some(track.id.clone()),
                    ..pipeline
                }),
            })?;
            let queued_job = enqueue_with_type_item_and_batch_id(
                paths,
                JobType::DiarizeLocalV1,
                params_json,
                Some(item.id.clone()),
                batch_id,
            )?;
            Ok(LocalizationContinuationOutcome {
                stage: "diarize".to_string(),
                source_track_id,
                translated_track_id: Some(track.id.clone()),
                queued_jobs: vec![queued_job],
                notes: vec![
                    "The translated English track has no speaker labels yet, so VoxVulgi queued diarization before voice planning."
                        .to_string(),
                ],
                ..Default::default()
            })
        }
        LocalizationNextStageDecision::VoicePlanBlocked { missing_speakers } => {
            let mut notes = preset_voice_notes;
            // WP-0262: when the auto dubbing pipeline exhausts its automatic attempt to build a
            // per-speaker voice reference and still cannot proceed, this is a terminal blocked
            // state (nothing was queued). Flag it so the job consumers surface a VISIBLE terminal
            // job/item state instead of silently doing nothing.
            let mut voice_reference_blocked = false;
            if pipeline.auto_pipeline && output_mode == "dub" {
                let auto_refs = auto_apply_source_voice_references_for_missing_speakers(
                    paths,
                    &item.id,
                    &track.id,
                    &missing_speakers,
                );
                notes.extend(auto_refs.notes);
                let still_missing = missing_voice_plan_speakers(paths, &item.id, &track.id)?;
                if still_missing.is_empty() {
                    if auto_refs.applied_speakers.is_empty() {
                        notes.push(
                            "Voice references are ready, so VoxVulgi can start the dubbing pipeline."
                                .to_string(),
                        );
                    } else {
                        notes.push(format!(
                            "Source voice samples are ready for {}; VoxVulgi can start the dubbing pipeline.",
                            auto_refs.applied_speakers.join(", ")
                        ));
                    }
                    return queue_dub_or_voice_setup_for_localization(
                        paths,
                        item,
                        track,
                        pipeline,
                        batch_id,
                        source_track_id,
                        Some(track.id.clone()),
                        notes,
                    );
                }
                // Auto attempt could not build usable per-speaker references -> terminal blocked.
                voice_reference_blocked = true;
                notes.push(format!(
                    "Voice-preserving dubbing still needs usable source voice samples for: {}.",
                    still_missing.join(", ")
                ));
                if !auto_refs.failed_speakers.is_empty() {
                    notes.push(format!(
                        "Automatic source-reference generation failed for: {}.",
                        auto_refs.failed_speakers.join(", ")
                    ));
                }
            } else {
                notes.push(format!(
                    "Voice-preserving dubbing is waiting for speaker references or Standard TTS routing for: {}.",
                    missing_speakers.join(", ")
                ));
            }
            Ok(LocalizationContinuationOutcome {
                stage: "voice_plan".to_string(),
                source_track_id,
                translated_track_id: Some(track.id.clone()),
                queued_jobs: Vec::new(),
                notes,
                voice_reference_blocked,
            })
        }
        LocalizationNextStageDecision::Dub => {
            let mut notes = preset_voice_notes;
            notes.extend([
                "Translated English track and speaker voice plan are ready for dubbing."
                    .to_string(),
                "Mix will use a separated background when available, otherwise it will fall back to the source-audio review path."
                    .to_string(),
            ]);
            queue_dub_or_voice_setup_for_localization(
                paths,
                item,
                track,
                pipeline,
                batch_id,
                source_track_id,
                Some(track.id.clone()),
                notes,
            )
        }
    }
}

#[cfg(not(feature = "surreal_only"))]
pub fn enqueue_localization_run_v1(
    paths: &AppPaths,
    request: LocalizationRunRequest,
) -> Result<LocalizationRunQueueSummary> {
    let item_id = request.item_id.trim().to_string();
    if item_id.is_empty() {
        return Err(EngineError::InstallFailed(
            "item_id is required".to_string(),
        ));
    }
    let item = library::get_item_by_id(paths, &item_id)?;
    let batch_id = Uuid::new_v4().to_string();
    let source_track = latest_source_track(paths, &item_id)?;
    let translated_track = latest_translated_english_track(paths, &item_id)?;
    let lang = request
        .asr_lang
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "auto")
        .map(|value| value.to_string());
    let pipeline = LocalizationPipelineOptions {
        auto_pipeline: true,
        output_mode: Some(localization_output_mode(request.output_mode.as_deref())?),
        source_track_id: translated_track
            .as_ref()
            .map(|track| track.id.clone())
            .or_else(|| source_track.as_ref().map(|track| track.id.clone())),
        separation_backend: normalize_separation_backend(request.separation_backend.as_deref()),
        queue_export_pack: request.queue_export_pack,
        queue_qc: request.queue_qc,
        variant_label: None,
        tts_backend_id: None,
        speaker_overrides: Vec::new(),
        speaker_count: request.speaker_count.clone(),
    };

    if let Some(track) = translated_track.clone() {
        let outcome = queue_localization_continuation_from_track(
            paths,
            &item,
            &track,
            pipeline.clone(),
            Some(batch_id.clone()),
        )?;
        return Ok(LocalizationRunQueueSummary {
            batch_id,
            item_id,
            title: item.title,
            stage: outcome.stage,
            source_track_id: outcome.source_track_id,
            translated_track_id: outcome.translated_track_id,
            queued_jobs: outcome.queued_jobs,
            notes: outcome.notes,
        });
    }

    if let Some(track) = source_track.clone() {
        let outcome = queue_localization_continuation_from_track(
            paths,
            &item,
            &track,
            pipeline.clone(),
            Some(batch_id.clone()),
        )?;
        return Ok(LocalizationRunQueueSummary {
            batch_id,
            item_id,
            title: item.title,
            stage: outcome.stage,
            source_track_id: outcome.source_track_id,
            translated_track_id: outcome.translated_track_id,
            queued_jobs: outcome.queued_jobs,
            notes: outcome.notes,
        });
    }

    let params_json = serde_json::to_string(&AsrLocalParams {
        item_id: item_id.clone(),
        lang,
        model_id: paths.effective_asr_model_id(),
        batch_on_import: false,
        pipeline: Some(pipeline),
    })?;
    let queued_job = enqueue_with_type_item_and_batch_id(
        paths,
        JobType::AsrLocal,
        params_json,
        Some(item_id.clone()),
        Some(batch_id.clone()),
    )?;
    Ok(LocalizationRunQueueSummary {
        batch_id,
        item_id,
        title: item.title,
        stage: "asr".to_string(),
        source_track_id: None,
        translated_track_id: None,
        queued_jobs: vec![queued_job],
        notes: vec!["No subtitle track was available, so VoxVulgi queued ASR first.".to_string()],
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualDeletedRedownloadResult {
    pub item_id: String,
    pub title: Option<String>,
    pub job_id: Option<String>,
    pub outcome: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualDeletedRedownloadReceipt {
    pub requested: usize,
    pub queued: usize,
    pub failed: usize,
    pub batch_id: String,
    pub results: Vec<ManualDeletedRedownloadResult>,
}

pub fn surreal_youtube_auth_preflight(
    paths: &AppPaths,
    url: Option<String>,
    store: &crate::surreal_trial::SurrealTrial,
) -> Result<YoutubeAuthPreflightResult> {
    youtube_auth_preflight_with_store(paths, url, Some(store))
}

fn youtube_auth_preflight_with_store(
    paths: &AppPaths,
    url: Option<String>,
    store: Option<&crate::surreal_trial::SurrealTrial>,
) -> Result<YoutubeAuthPreflightResult> {
    let url = normalize_direct_url(url.as_deref().unwrap_or(DEFAULT_YOUTUBE_AUTH_PREFLIGHT_URL))?;
    if !is_youtube_url(&url) {
        return Err(EngineError::InstallFailed(
            "YouTube auth preflight requires a youtube.com or youtu.be URL".to_string(),
        ));
    }

    let auth_cookie = resolve_global_youtube_auth_cookie(paths);
    // An isolated SurrealDB copy never reads a live browser. An installed profile tests the
    // browser saved in Options when no imported cookie is saved, as the SQLite desktop does.
    let browser_source = if auth_cookie.is_none() && (store.is_none() || surreal_installed_profile(paths)) {
        resolve_global_youtube_browser_source(paths)
    } else {
        None
    };
    if auth_cookie.is_none() && browser_source.is_none() {
        return Ok(YoutubeAuthPreflightResult {
            ok: false,
            url,
            title: None,
            message: "No YouTube session is configured. Choose a browser and connect, or import a YouTube-only cookie file.".to_string(),
            checked_at_ms: now_ms(),
        });
    }

    let mut cookie_file: Option<PathBuf> = None;
    let (auth_key, mut args, using_browser_cookies, auth_cookie_present) =
        if let Some(auth_cookie) = auth_cookie.as_deref() {
            let path = write_auth_cookie_as_netscape_temp_file(paths, &url, auth_cookie)?;
            let args = build_youtube_auth_preflight_args(&url, path.to_string_lossy().as_ref());
            cookie_file = Some(path);
            (
                youtube_auth_material_key_from_cookie(auth_cookie),
                args,
                false,
                true,
            )
        } else {
            let source = browser_source.expect("browser source checked");
            (
                format!("browser:{}", source.to_ascii_lowercase()),
                build_youtube_browser_auth_preflight_args(&url, &source),
                true,
                false,
            )
        };
    let js_runtime_available =
        match append_yt_dlp_runtime_args_with(paths, &mut args, &url, auth_cookie_present, store) {
            Ok(value) => value,
            Err(error) => {
                if let Some(cookie_file) = cookie_file.as_ref() {
                    let _ = std::fs::remove_file(cookie_file);
                }
                return Err(error);
            }
        };
    // Deliberately do not use run_yt_dlp_with_browser_cookie_retry here. A public URL could
    // succeed on its guest retry and falsely declare the selected browser session connected.
    let output_res = run_yt_dlp_output_mode(paths, &args, None, 90, None, false, None, store);
    if let Some(cookie_file) = cookie_file {
        let _ = std::fs::remove_file(cookie_file);
    }

    match output_res {
        Ok(output) => {
            clear_youtube_auth_block_for_key(paths, &auth_key)?;
            let title = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_string);
            let checked_at_ms = now_ms();
            config::mark_youtube_auth_verified(paths, checked_at_ms)?;
            Ok(YoutubeAuthPreflightResult {
                ok: true,
                url,
                title: title.clone(),
                message: title
                    .map(|value| format!("YouTube accepted the connected session for: {value}"))
                    .unwrap_or_else(|| "YouTube accepted the connected session.".to_string()),
                checked_at_ms,
            })
        }
        Err(err) => {
            let err = augment_yt_dlp_error(
                &url,
                err,
                using_browser_cookies,
                auth_cookie_present,
                js_runtime_available,
            );
            let raw_error = err.to_string();
            let checked_at_ms = now_ms();
            config::mark_youtube_auth_reconnect_required(paths, checked_at_ms)?;
            if is_youtube_saved_cookie_rejection(&url, &raw_error) {
                record_youtube_auth_block(
                    paths,
                    auth_key,
                    "the configured YouTube session was rejected during auth preflight".to_string(),
                    Some(url.clone()),
                    None,
                )?;
            }
            Ok(YoutubeAuthPreflightResult {
                ok: false,
                url,
                title: None,
                message: redact_auth_credential_locators(&raw_error),
                checked_at_ms,
            })
        }
    }
}

// WP-0263: "Test saved Instagram cookies" preflight. Mirrors `youtube_auth_preflight` but
// probes Instagram's web_profile_info API with the resolved global cookie. A default stable
// public profile is used when the operator does not pass a URL. This is a single metadata-only
// request (no media download), so it is cheap and Meta-safe.
pub(crate) const DEFAULT_INSTAGRAM_AUTH_PREFLIGHT_URL: &str = "https://www.instagram.com/instagram/";

fn youtube_auth_block_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join("youtube_auth_block.json")
}

fn youtube_auth_suspect_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join("youtube_auth_suspect.json")
}

fn clear_youtube_auth_suspect(paths: &AppPaths) {
    let path = youtube_auth_suspect_path(paths);
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
}

// WP-0257: record one cookie-rejection "suspicion" for a distinct target and report whether
// enough DISTINCT targets have now rejected under this cookie key within the window to justify
// arming a global block. Best-effort: any read/write error returns false, so a single rejection
// only backs off its own subscription instead of poisoning the whole fleet.
fn register_youtube_auth_suspicion(paths: &AppPaths, auth_key: &str, target: &str) -> bool {
    let now = now_ms();
    let mut state = std::fs::read(youtube_auth_suspect_path(paths))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<YoutubeAuthSuspectState>(&bytes).ok())
        .unwrap_or_default();
    if state.auth_key != auth_key
        || now.saturating_sub(state.first_ms) > YOUTUBE_AUTH_SUSPECT_WINDOW_MS
    {
        state = YoutubeAuthSuspectState {
            auth_key: auth_key.to_string(),
            targets: Vec::new(),
            first_ms: now,
        };
    }
    if !state.targets.iter().any(|t| t == target) {
        state.targets.push(target.to_string());
    }
    let armed = state.targets.len() >= YOUTUBE_AUTH_SUSPECT_THRESHOLD;
    if let Some(parent) = youtube_auth_suspect_path(paths).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&state) {
        let _ = persistence::atomic_write_text(&youtube_auth_suspect_path(paths), &text);
    }
    armed
}

pub(crate) fn youtube_auth_material_key_from_cookie(cookie: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(cookie.as_bytes());
    format!("cookie:{}", hex::encode(hasher.finalize()))
}

pub(crate) fn surreal_youtube_auth_fingerprint(paths: &AppPaths) -> Result<String> {
    let auth = surreal_youtube_saved_auth(paths)?;
    if let Some(cookie) = auth.cookie.as_deref().filter(|_| !auth.browser_required) {
        return Ok(youtube_auth_material_key_from_cookie(cookie));
    }
    Ok(match auth.browser_source.as_deref() {
        Some(source) => format!("browser:{source}"),
        None => youtube_protection::ANONYMOUS_AUTH_FINGERPRINT.to_owned(),
    })
}

pub(crate) fn surreal_youtube_saved_session(paths: &AppPaths) -> Result<Option<String>> {
    let auth = surreal_youtube_saved_auth(paths)?;
    Ok(if auth.browser_required { None } else { auth.cookie })
}

/// True when the SurrealDB profile is the installed application data rather than an isolated
/// copy. An installed profile may use the operator's live browser and saved folders, as the
/// SQLite desktop does; an isolated copy never does.
pub(crate) fn surreal_installed_profile(paths: &AppPaths) -> bool {
    paths.runtime_mode() != crate::paths::RuntimeMode::Isolated
}

#[derive(Default)]
pub(crate) struct SurrealYoutubeSavedAuth {
    pub cookie: Option<String>,
    pub browser_required: bool,
    /// Installed profiles only: jobs may read browser cookies because no imported cookie is
    /// saved. Always false for an isolated copy and while the saved session needs reconnecting.
    pub browser_fallback: bool,
    /// Installed profiles only: the browser saved in Options. With `browser_fallback` it is
    /// used for every YouTube download, like the SQLite desktop.
    pub browser_source: Option<String>,
}

impl SurrealYoutubeSavedAuth {
    /// Browser cookie source for one download, with the SQLite precedence: an imported cookie
    /// wins, then the browser saved in Options, then the browser the job itself names.
    pub(crate) fn browser_for(
        &self, requested: bool, requested_source: Option<&str>,
    ) -> Result<Option<String>> {
        if !self.browser_fallback || self.cookie.is_some() {
            return Ok(None);
        }
        if let Some(source) = &self.browser_source {
            return Ok(Some(source.clone()));
        }
        browser_cookie_source_for_request(requested, requested_source)
    }
}

pub(crate) fn surreal_youtube_saved_auth(paths: &AppPaths) -> Result<SurrealYoutubeSavedAuth> {
    let installed = surreal_installed_profile(paths);
    let config_path = paths.youtube_auth_config_path();
    // As in the SQLite build, the profile and `config` folders may be junctions or links and are
    // followed; the saved config file itself must be a regular, non-redirected file.
    for path in [&paths.base_dir, &paths.config_dir(), &config_path] {
        let file = path == &config_path;
        let metadata = match if file { std::fs::symlink_metadata(path) } else { std::fs::metadata(path) } {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(SurrealYoutubeSavedAuth { browser_fallback: installed, ..Default::default() });
            }
            Err(error) => return Err(error.into()),
        };
        let expected_kind = if file {
            metadata.is_file() && !surreal_cookie_path_redirected(&metadata)
        } else {
            metadata.is_dir()
        };
        if !expected_kind {
            return Err(EngineError::InstallFailed("Copied YouTube session config is not a regular local file".into()));
        }
    }
    let auth = config::load_youtube_auth_config(paths)?;
    if auth.reconnect_required_at_ms.is_some() {
        return Ok(SurrealYoutubeSavedAuth { cookie: None, browser_required: true, ..Default::default() });
    }
    // The Options import stores inline Netscape material. Never resolve saved strings as file paths.
    let records = auth.netscape_cookie_json.as_deref().and_then(cookie_records_from_structured_input);
    let cookie = records.and_then(|records| format_netscape_cookie_records(&filter_youtube_cookie_records(records)));
    if installed {
        // SQLite precedence: the imported cookie supersedes a browser saved next to it. Without
        // a cookie, downloads fall back to the saved browser or the browser each job names.
        let browser_source = if cookie.is_some() {
            None
        } else {
            normalize_browser_cookie_source(auth.browser_cookie_source.as_deref()).ok().flatten()
        };
        return Ok(SurrealYoutubeSavedAuth {
            browser_required: cookie.is_none() && browser_source.is_some(),
            browser_fallback: cookie.is_none(),
            browser_source,
            cookie,
        });
    }
    Ok(SurrealYoutubeSavedAuth {
        browser_required: auth.browser_cookie_source.is_some(),
        cookie,
        ..Default::default()
    })
}

pub(crate) fn surreal_cookie_path_redirected(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub(crate) struct SurrealYoutubeJobCookies(PathBuf);

pub(crate) fn surreal_subscription_cookie(paths: &AppPaths, provider: &str, id: &str) -> Result<Option<String>> {
    let invalid = || EngineError::InstallFailed("Invalid isolated subscription session location".into());
    if !matches!(provider, "youtube" | "instagram") || id.is_empty()
        || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        || !paths.base_dir.is_absolute() || paths.db_dir().join("app.sqlite").exists()
    {
        return Err(invalid());
    }
    let mut directory = paths.base_dir.canonicalize()?;
    for component in ["secrets", "subscriptions", provider] {
        directory.push(component);
        match std::fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() && !surreal_cookie_path_redirected(&metadata) => (),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            _ => return Err(invalid()),
        }
    }
    let reader = SurrealYoutubeJobCookies(directory);
    let path = reader.0.join(format!("{id}.cookie.txt"));
    let raw = reader.read_bound(&path)?;
    let Some(cookie) = normalize_auth_cookie_inline(raw)? else { return Ok(None); };
    if provider == "youtube" {
        if let Some(records) = cookie_records_from_structured_input(&cookie) {
            return Ok(format_netscape_cookie_records(&filter_youtube_cookie_records(records)));
        }
        return Ok(Some(cookie));
    }
    Ok(netscape_cookie_text_to_header(&cookie).or(Some(cookie)))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CopiedRefreshCredential {
    pub parent_attempt: i64,
    pub digest: String,
}

impl CopiedRefreshCredential {
    fn filename(&self, parent_id: &str) -> Option<String> {
        (SurrealYoutubeJobCookies::canonical_id(parent_id)
            && self.parent_attempt > 0
            && self.digest.len() == 64
            && self.digest.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')))
            .then(|| format!("{parent_id}.{}.{}.refresh-cookie.txt", self.parent_attempt, self.digest))
    }
}

impl SurrealYoutubeJobCookies {
    pub(crate) fn open(paths: &AppPaths) -> Result<Option<Self>> {
        if !paths.base_dir.is_absolute() || paths.db_dir().join("app.sqlite").exists() {
            return Err(EngineError::InstallFailed("Expected an isolated SurrealDB profile for copied job sign-ins".into()));
        }
        // As in the SQLite build, the profile and its `secrets` folder may be junctions or links:
        // they are followed, and the resolved folder is used. `secrets/jobs` itself must be a
        // regular folder inside the resolved `secrets`, and every cookie file read through it
        // must still be a regular, unlinked file (`read_exact_saved_cookie_file`).
        let directory = paths.job_secrets_dir();
        let metadata = match std::fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if surreal_cookie_path_redirected(&metadata) || !metadata.is_dir() {
            return Err(EngineError::InstallFailed("Copied YouTube job sign-in directory is not a regular local directory".into()));
        }
        let canonical = directory.canonicalize()?;
        if canonical != paths.secrets_dir().canonicalize()?.join("jobs") {
            return Err(EngineError::InstallFailed("Copied YouTube job sign-in directory escaped its profile".into()));
        }
        Ok(Some(Self(canonical)))
    }

    pub(crate) fn job_ids(&self) -> Result<Vec<String>> {
        let mut ids = Vec::new();
        for entry in self.0.read_dir()? {
            let entry = entry?;
            let filename = entry.file_name();
            if let Some(id) = filename.to_str().and_then(|name| name.strip_suffix(".cookie.txt")) {
                if Self::canonical_id(id) && entry.file_type()?.is_file() {
                    ids.push(id.to_owned());
                }
            }
        }
        Ok(ids)
    }

    pub(crate) fn refresh_credentials(&self) -> Result<Vec<(String, CopiedRefreshCredential)>> {
        let mut credentials = Vec::new();
        for entry in self.0.read_dir()? {
            let entry = entry?;
            let filename = entry.file_name();
            let Some(name) = filename.to_str() else { continue; };
            let Some(stem) = name.strip_suffix(".refresh-cookie.txt") else { continue; };
            let mut parts = stem.split('.');
            let (Some(parent_id), Some(attempt), Some(digest), None) =
                (parts.next(), parts.next(), parts.next(), parts.next()) else { continue; };
            let Ok(parent_attempt) = attempt.parse() else { continue; };
            let credential = CopiedRefreshCredential { parent_attempt, digest: digest.to_owned() };
            if credential.filename(parent_id).as_deref() == Some(name) && entry.file_type()?.is_file() {
                credentials.push((parent_id.to_owned(), credential));
            }
        }
        Ok(credentials)
    }

    pub(crate) fn read_refresh(
        &self, parent_id: &str, credential: &CopiedRefreshCredential,
    ) -> Result<Option<String>> {
        let Some(filename) = credential.filename(parent_id) else { return Ok(None); };
        Ok(self.read_bound(&self.0.join(filename))?
            .filter(|cookie| hex::encode(Sha256::digest(cookie.as_bytes())) == credential.digest))
    }

    pub(crate) fn retain_refresh(
        paths: &AppPaths, parent_id: &str, parent_attempt: i64, cookie: &str,
    ) -> Result<CopiedRefreshCredential> {
        if cookie.is_empty() || cookie.len() as u64 > Self::MAX_BYTES {
            return Err(EngineError::InstallFailed("Copied refresh sign-in is outside the local size limit".into()));
        }
        let credential = CopiedRefreshCredential {
            parent_attempt, digest: hex::encode(Sha256::digest(cookie.as_bytes())),
        };
        let filename = credential.filename(parent_id)
            .ok_or_else(|| EngineError::InstallFailed("Invalid copied refresh sign-in identity".into()))?;
        let directory = match Self::open(paths)? {
            Some(directory) => directory,
            None => {
                // `secrets` may be a junction or link, as in SQLite; `secrets/jobs` must not be.
                for (path, followed) in [(paths.secrets_dir(), true), (paths.job_secrets_dir(), false)] {
                    match std::fs::create_dir(&path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(error) => return Err(error.into()),
                    }
                    let metadata = if followed { std::fs::metadata(&path)? } else { std::fs::symlink_metadata(&path)? };
                    if !metadata.is_dir() || (!followed && surreal_cookie_path_redirected(&metadata)) {
                        return Err(EngineError::InstallFailed("Invalid copied refresh sign-in directory".into()));
                    }
                }
                Self::open(paths)?.ok_or_else(|| EngineError::InstallFailed("Missing copied refresh sign-in directory".into()))?
            }
        };
        if directory.read_refresh(parent_id, &credential)?.is_some() {
            return Ok(credential);
        }
        let target = directory.0.join(filename);
        let temporary = directory.0.join(format!(".{}.refresh-cookie.tmp", Uuid::new_v4()));
        let result = (|| -> Result<()> {
            let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)?;
            #[cfg(windows)]
            if !surreal_job_cookie_handle_matches(&file, &temporary) {
                return Err(EngineError::InstallFailed("Copied refresh sign-in file escaped its profile".into()));
            }
            #[cfg(unix)]
            if temporary.canonicalize()? != temporary {
                return Err(EngineError::InstallFailed("Copied refresh sign-in file escaped its profile".into()));
            }
            file.write_all(cookie.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temporary, &target)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        if directory.read_refresh(parent_id, &credential)?.is_none() {
            result?;
            return Err(EngineError::InstallFailed("Copied refresh sign-in could not be verified after saving".into()));
        }
        Ok(credential)
    }

    fn canonical_id(id: &str) -> bool {
        Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id)
    }

    pub(crate) fn read(&self, id: &str) -> Result<Option<String>> {
        if !Self::canonical_id(id) {
            return Ok(None);
        }
        let path = self.0.join(format!("{id}.cookie.txt"));
        let Some(raw) = self.read_bound(&path)? else { return Ok(None); };
        let raw = raw.trim();
        if let Some(records) = cookie_records_from_structured_input(raw) {
            return Ok(format_netscape_cookie_records(&filter_youtube_cookie_records(records))
                .map(|cookie| cookie.trim().to_owned()));
        }
        Ok((!raw.chars().any(char::is_control) && !parse_cookie_header_pairs(raw).is_empty())
            .then(|| raw.to_owned()))
    }

    fn read_bound(&self, path: &Path) -> Result<Option<String>> {
        read_exact_saved_cookie_file(path)
    }

    const MAX_BYTES: u64 = SAVED_COOKIE_FILE_LIMIT;
}

const SAVED_COOKIE_FILE_LIMIT: u64 = 1024 * 1024;

pub(crate) fn read_exact_saved_cookie_file(path: &Path) -> Result<Option<String>> {
    let before = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if !before.is_file() || surreal_cookie_path_redirected(&before) || before.len() > SAVED_COOKIE_FILE_LIMIT {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).share_mode(FILE_SHARE_READ);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let opened = file.metadata()?;
    if !opened.is_file() || surreal_cookie_path_redirected(&opened) || opened.len() > SAVED_COOKIE_FILE_LIMIT {
        return Ok(None);
    }
    #[cfg(windows)]
    if !surreal_job_cookie_handle_matches(&file, path) {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.nlink() != 1 || before.dev() != opened.dev() || before.ino() != opened.ino()
            || path.canonicalize()? != path
        {
            return Ok(None);
        }
    }
    let mut raw = String::new();
    file.take(SAVED_COOKIE_FILE_LIMIT + 1).read_to_string(&mut raw)?;
    Ok((raw.len() as u64 <= SAVED_COOKIE_FILE_LIMIT).then_some(raw))
}

#[cfg(windows)]
fn surreal_job_cookie_handle_matches(file: &std::fs::File, expected: &Path) -> bool {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, GetFinalPathNameByHandleW, BY_HANDLE_FILE_INFORMATION,
    };

    let handle = file.as_raw_handle() as _;
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    if unsafe { GetFileInformationByHandle(handle, info.as_mut_ptr()) } == 0
        || unsafe { info.assume_init() }.nNumberOfLinks != 1
    {
        return false;
    }
    let mut name = vec![0_u16; 32768];
    let length = unsafe { GetFinalPathNameByHandleW(handle, name.as_mut_ptr(), name.len() as u32, 0) } as usize;
    length > 0 && length < name.len() && Path::new(&std::ffi::OsString::from_wide(&name[..length])) == expected
}

fn youtube_auth_material_key(
    paths: &AppPaths,
    auth_cookie: Option<&str>,
    use_browser_cookies: bool,
    browser_cookie_source: Option<&str>,
) -> Result<Option<String>> {
    if let Some(global) = resolve_global_youtube_auth_cookie(paths) {
        return Ok(Some(youtube_auth_material_key_from_cookie(&global)));
    }
    if let Some(source) = resolve_global_youtube_browser_source(paths) {
        return Ok(Some(format!("browser:{}", source.to_ascii_lowercase())));
    }
    if let Some(cookie) = normalize_non_empty(auth_cookie) {
        return Ok(Some(youtube_auth_material_key_from_cookie(&cookie)));
    }
    if use_browser_cookies {
        let source = browser_cookie_source_for_request(true, browser_cookie_source)?
            .unwrap_or_else(|| "browser".to_string());
        return Ok(Some(format!("browser:{}", source.to_ascii_lowercase())));
    }
    Ok(None)
}

fn load_youtube_auth_block(paths: &AppPaths) -> Result<Option<YoutubeAuthBlockState>> {
    let path = youtube_auth_block_path(paths);
    if !path.exists() {
        return Ok(None);
    }
    let bytes = std::fs::read(path)?;
    let state: YoutubeAuthBlockState = serde_json::from_slice(&bytes).map_err(|e| {
        EngineError::InstallFailed(format!("failed to parse YouTube auth block state: {e}"))
    })?;
    Ok(Some(state))
}

fn save_youtube_auth_block(paths: &AppPaths, state: &YoutubeAuthBlockState) -> Result<()> {
    if let Some(parent) = youtube_auth_block_path(paths).parent() {
        std::fs::create_dir_all(parent)?;
    }
    persistence::atomic_write_text(
        &youtube_auth_block_path(paths),
        &serde_json::to_string_pretty(state)?,
    )?;
    Ok(())
}

pub fn clear_youtube_auth_block(paths: &AppPaths) -> Result<()> {
    let path = youtube_auth_block_path(paths);
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn clear_youtube_auth_block_for_key(paths: &AppPaths, auth_key: &str) -> Result<()> {
    if load_youtube_auth_block(paths)?
        .as_ref()
        .map(|state| state.auth_key.as_str() == auth_key)
        .unwrap_or(false)
    {
        clear_youtube_auth_block(paths)?;
    }
    Ok(())
}

/// Replace the canonical global YouTube credential before reconciling the runtime block that
/// belonged to the previously saved credential. The replacement CAS is the commit gate: a stale
/// writer returns before touching the block, and a concurrent block for the new credential is not
/// removed because cleanup is qualified by the exact previous material key.
#[derive(Debug, Clone)]
pub struct YoutubeAuthReplaceReceipt {
    pub config: config::YoutubeAuthConfig,
    pub cleanup_warning: Option<String>,
}

pub fn replace_youtube_auth_config_and_clear_previous_block(
    paths: &AppPaths,
    next: config::YoutubeAuthConfig,
    expected_generation: Option<u64>,
    expected_fingerprint: Option<&str>,
) -> Result<YoutubeAuthReplaceReceipt> {
    replace_youtube_auth_config_with_cleanup(
        paths,
        next,
        expected_generation,
        expected_fingerprint,
        clear_youtube_auth_block_for_key,
    )
}

fn replace_youtube_auth_config_with_cleanup<F>(
    paths: &AppPaths,
    next: config::YoutubeAuthConfig,
    expected_generation: Option<u64>,
    expected_fingerprint: Option<&str>,
    cleanup: F,
) -> Result<YoutubeAuthReplaceReceipt>
where
    F: FnOnce(&AppPaths, &str) -> Result<()>,
{
    let previous_auth_key = youtube_auth_material_key(paths, None, false, None)?;
    let saved = config::replace_youtube_auth_config(
        paths,
        next,
        expected_generation,
        expected_fingerprint,
    )?;
    let cleanup_warning = previous_auth_key.and_then(|previous_auth_key| {
        cleanup(paths, &previous_auth_key).err().map(|error| {
            format!(
                "credentials were committed, but previous auth-block cleanup needs retry: {}",
                redact_auth_credential_locators(&error.to_string())
            )
        })
    });
    Ok(YoutubeAuthReplaceReceipt {
        config: saved,
        cleanup_warning,
    })
}

fn active_youtube_auth_block(
    paths: &AppPaths,
    auth_key: Option<&str>,
) -> Result<Option<YoutubeAuthBlockState>> {
    let Some(auth_key) = auth_key else {
        return Ok(None);
    };
    let Some(state) = load_youtube_auth_block(paths)? else {
        return Ok(None);
    };
    if state.auth_key != auth_key {
        return Ok(None);
    }
    // WP-0257: TTL auto-clear. A transient anti-bot rejection self-heals once the backoff
    // window elapses. Pre-WP-0257 blocks have expires_at_ms == 0 and are treated as already
    // expired, so an old sticky block clears on the first check after upgrade.
    if now_ms() >= state.expires_at_ms {
        let _ = clear_youtube_auth_block(paths);
        return Ok(None);
    }
    Ok(Some(state))
}

fn youtube_auth_circuit_open(paths: &AppPaths) -> bool {
    let Ok(Some(state)) = load_youtube_auth_block(paths) else {
        return false;
    };
    if now_ms() >= state.expires_at_ms {
        let _ = clear_youtube_auth_block(paths);
        return false;
    }
    true
}

/// WP-0321 S4: expiry of the currently open YouTube auth circuit, for the gate snapshot's
/// `next_eligible_at_ms` projection. `None` when the circuit is not open.
fn youtube_auth_circuit_expires_at_ms(paths: &AppPaths) -> Option<i64> {
    let state = load_youtube_auth_block(paths).ok().flatten()?;
    (now_ms() < state.expires_at_ms).then_some(state.expires_at_ms)
}

fn youtube_auth_block_message(state: &YoutubeAuthBlockState) -> String {
    format!(
        "YouTube auth is blocked for the current saved/browser session because YouTube rejected it at {}. {} Open Options > YouTube sign-in, run Connect and test (or import fresh YouTube-only cookies), then retry.",
        state.blocked_at_ms, state.reason
    )
}

fn ensure_youtube_auth_not_blocked(paths: &AppPaths, auth_key: Option<&str>) -> Result<()> {
    if let Some(state) = active_youtube_auth_block(paths, auth_key)? {
        return Err(EngineError::InstallFailed(youtube_auth_block_message(
            &state,
        )));
    }
    Ok(())
}

fn record_youtube_auth_block(
    paths: &AppPaths,
    auth_key: String,
    reason: String,
    url: Option<String>,
    job_id: Option<String>,
) -> Result<()> {
    // WP-0321 S4: one fixed auto-clear wait; backoff_count is kept for deserialization only.
    let prev_backoff = load_youtube_auth_block(paths)?
        .filter(|s| s.auth_key == auth_key)
        .map(|s| s.backoff_count)
        .unwrap_or(0);
    let backoff_count = prev_backoff.saturating_add(1);
    let now = now_ms();
    let state = YoutubeAuthBlockState {
        auth_key,
        source: "youtube".to_string(),
        blocked_at_ms: now,
        reason,
        url,
        job_id,
        expires_at_ms: now + YOUTUBE_AUTH_BLOCK_WAIT_MS,
        backoff_count,
    };
    save_youtube_auth_block(paths, &state)?;
    config::mark_youtube_auth_reconnect_required(paths, now)?;
    Ok(())
}

fn is_youtube_saved_cookie_rejection(url: &str, message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    is_youtube_url(url)
        && lower.contains("sign in to confirm")
        && (lower.contains("saved youtube cookies were supplied")
            || lower.contains("--cookies")
            || lower.contains("cookies were supplied")
            || lower.contains("browser cookies")
            || lower.contains("cookies-from-browser"))
}

#[derive(Clone, Copy)]
struct SubscriptionOrder {
    first_ordinal: u64,
    batch_created_at_ms: i64,
}

#[derive(Deserialize)]
pub struct PlaylistRestoreSelection {
    pub(crate) media_id: String,
    pub(crate) event_id: i64,
}

#[derive(Serialize)]
pub struct PlaylistRestoreResult {
    pub(crate) media_id: String,
    pub(crate) outcome: &'static str,
    pub(crate) message: String,
}

#[derive(Serialize)]
pub struct PlaylistRestoreReceipt {
    pub(crate) results: Vec<PlaylistRestoreResult>,
}

const FRESH_SINGLES_PUBLICATION_CHUNK: usize = 32;

struct FreshYoutubeSingle<'a> {
    url: &'a str,
    media: library::CanonicalMediaSource,
    target_key: String,
    params_json: String,
    evidence: &'a library::DownloadClaimMissEvidence,
}

fn collect_direct_url_labels_for_single_jobs(
    targets: &[DownloadTarget],
) -> HashMap<String, String> {
    let mut title_by_url = HashMap::new();
    let mut seen_urls = HashSet::new();

    for target in targets {
        if !seen_urls.insert(target.url.clone()) {
            continue;
        }
        // Queueing must remain immediate. A prior implementation ran yt-dlp metadata extraction
        // synchronously here to obtain the title, so a slow YouTube response made the button look
        // dead before the durable job row existed. Persist a deterministic tracking label from the
        // URL instead; the real title replaces it after the worker imports the downloaded item.
        if let Some(video_id) = subscriptions::youtube_video_id_from_url(&target.url) {
            title_by_url.insert(target.url.clone(), format!("YouTube video {video_id}"));
        }
    }

    title_by_url
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstagramSubscriptionRefreshV1Params {
    subscription_id: String,
    source_display_name: String,
    source_page_url: String,
    output_dir: String,
    max_items: usize,
    include_posts: bool,
    include_reels: bool,
    include_stories: bool,
    #[serde(default)]
    browser_cookie_source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TiktokSubscriptionRefreshV1Params {
    subscription_id: String,
    source_display_name: String,
    source_page_url: String,
    output_dir: String,
    max_items: usize,
    #[serde(default)]
    browser_cookie_source: Option<String>,
}

// Each disjoint status contributes at most offset + limit ordered candidates.
// A row outside its status prefix cannot occur in the global requested prefix.
fn operator_activity_candidate_page_sql(tracks: &str, statuses: &str, branches: &[&str]) -> String {
    let candidates = branches.iter().map(|status| format!(
        "SELECT * FROM (SELECT rowid AS selected_rowid,status,created_at_ms,id FROM job WHERE {tracks} AND {statuses} AND status='{status}' ORDER BY created_at_ms DESC,id DESC LIMIT (?1+?2))"
    )).collect::<Vec<_>>().join(" UNION ALL ");
    format!("SELECT selected_rowid AS rowid FROM ({candidates}) ORDER BY CASE status WHEN 'running' THEN 0 ELSE 1 END,created_at_ms DESC,id DESC LIMIT ?1 OFFSET ?2")
}

pub(crate) fn direct_download_url_from_params_json(params_json: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(params_json).ok()?;
    if let Some(url) = parsed
        .get("url")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(url.to_string());
    }
    parsed
        .get("urls")
        .and_then(|value| value.as_array())
        .and_then(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::trim))
                .find(|value| !value.is_empty())
        })
        .map(str::to_string)
}

const YOUTUBE_QUEUE_RECONCILE_SCAN_PAGE: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueuedYoutubeIdentityJob {
    id: String,
    created_at_ms: i64,
    params_json: String,
    track: Option<String>,
    source_url: String,
    media_id: String,
    subscription_id: Option<String>,
    source_page_url: Option<String>,
    source_display_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueuedDirectScan {
    all_rows: Vec<(String, i64, String, Option<String>)>,
    youtube_rows: Vec<QueuedYoutubeIdentityJob>,
    invalid_jobs: usize,
    non_youtube_jobs: usize,
    legacy_track_jobs: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueueIdentityDbState {
    active_job_id: Option<String>,
    library_item_id: Option<String>,
    media_path: Option<String>,
    file_status: Option<String>,
    file_redownload_authorized_job_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QueueIdentityObservation {
    library_item_id: String,
    media_path: String,
    state: library::MediaPathObservation,
}

fn is_playlist_source_url(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.contains("/playlist") || lower.contains("list=")
}

pub(crate) type JobTitleCandidate = (Option<String>, Option<String>, Option<String>);

pub(crate) fn job_title_identities(rows: &[JobRow]) -> Vec<(String, String, String)> {
    let mut identities = Vec::new();
    let mut seen = HashSet::new();
    for row in rows.iter() {
        if row.job_type != JobType::DownloadDirectUrl.as_str() {
            continue;
        }
        if let Some(url) = direct_download_url_from_params_json(&row.params_json) {
            if let Some(source) = library::canonical_media_source(&url) {
                let key = (source.service, source.media_id);
                if seen.insert(key.clone()) {
                    identities.push((key.0, key.1, url));
                }
            }
        }
    }
    identities
}

pub(crate) fn apply_job_target_titles(
    rows: &mut [JobRow],
    by_identity: &HashMap<(String, String), JobTitleCandidate>,
) {
    for row in rows {
        if row.job_type != JobType::DownloadDirectUrl.as_str() {
            continue;
        }
        if let Some(url) = direct_download_url_from_params_json(&row.params_json) {
            let Some(source) = library::canonical_media_source(&url) else {
                continue;
            };
            let current = row
                .target_title
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty());
            let current_problem = current.and_then(|title| {
                if provider_metadata::title_contains_encoding_damage(title) {
                    Some("encoding_damage")
                } else if provider_metadata::title_is_provider_placeholder(
                    &source.service,
                    &source.media_id,
                    title,
                ) {
                    Some("provider_placeholder")
                } else {
                    None
                }
            });
            let candidate = by_identity.get(&(source.service.clone(), source.media_id.clone()));
            if let Some(title) = candidate
                .and_then(|(title, _, _)| title.as_deref())
                .map(str::trim)
                .filter(|title| !title.is_empty())
            {
                row.target_title = Some(title.to_string());
                row.target_title_provenance = Some("operator_override".to_string());
                row.target_title_problem = None;
                continue;
            }
            if let Some(title) = candidate
                .and_then(|(_, title, _)| title.as_deref())
                .map(str::trim)
                .filter(|title| {
                    !title.is_empty()
                        && !provider_metadata::title_contains_encoding_damage(title)
                        && !provider_metadata::title_is_provider_placeholder(
                            &source.service,
                            &source.media_id,
                            title,
                        )
                })
            {
                row.target_title = Some(title.to_string());
                row.target_title_provenance = Some("canonical_remote".to_string());
                row.target_title_problem = None;
                continue;
            }
            if current.is_some() && current_problem.is_none() {
                row.target_title_provenance = Some("job_snapshot".to_string());
                row.target_title_problem = None;
                continue;
            }
            if let Some(title) = candidate
                .and_then(|(_, _, title)| title.as_deref())
                .map(str::trim)
                .filter(|title| !title.is_empty())
            {
                row.target_title = Some(title.to_string());
                row.target_title_provenance = Some("imported_file".to_string());
                row.target_title_problem = None;
                continue;
            }
            row.target_title_problem = current_problem.map(str::to_string);
            if row.target_title.is_none() {
                row.target_title = Some(format!(
                    "{} {}",
                    source
                        .service
                        .chars()
                        .next()
                        .map(|first| first.to_uppercase().collect::<String>()
                            + &source.service[first.len_utf8()..])
                        .unwrap_or_else(|| "Provider".to_string()),
                    source.media_id
                ));
                row.target_title_provenance = Some("stable_provider_id".to_string());
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectedDownloadSubmissionReceipt {
    pub jobs: Vec<JobRow>,
    pub start: Option<SelectedDownloadStartReceipt>,
    pub submission_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectedDownloadStartReceipt {
    pub mode: String,
    pub job_ids: Vec<String>,
    pub paused: bool,
    pub rest_paused: bool,
    pub held: bool,
    pub hold_reason: Option<String>,
    pub next_eligible_at_ms: Option<i64>,
}

#[derive(Debug, Clone)]
struct TerminalJobCleanupRecord {
    job_id: String,
    job_type: String,
    params_json: String,
    logs_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CleanupOutputDirClass {
    Managed,
    External,
}

#[derive(Debug, Clone)]
pub(crate) struct CleanupOutputDirTargetInternal {
    pub(crate) path: PathBuf,
    pub(crate) class_name: CleanupOutputDirClass,
    source_job_ids: HashSet<String>,
}

#[derive(Debug, Clone)]
struct JobCleanupPlan {
    terminal_jobs: Vec<TerminalJobCleanupRecord>,
    log_file_count: usize,
    artifact_dir_count: usize,
    cache_entry_count: usize,
    managed_output_dirs: Vec<CleanupOutputDirTargetInternal>,
    external_output_dirs: Vec<CleanupOutputDirTargetInternal>,
}

pub fn item_artifact_retention_policy() -> ItemArtifactRetentionPolicy {
    ItemArtifactRetentionPolicy {
        summary: vec![
            "Generic job-history cleanup only removes terminal job rows, job logs, job-scoped artifacts, and shared cache entries.".to_string(),
            "Item-scoped derived outputs are split into working files, durable reports, and deliverables so operator-visible exports are not silently swept by cache/history cleanup.".to_string(),
            "Custom or external output folders require a separate explicit opt-in before deletion.".to_string(),
        ],
        classes: vec![
            ItemArtifactRetentionClass {
                id: "working".to_string(),
                title: "Working files".to_string(),
                default_behavior: "Kept for reproducibility; never removed by generic cache/history cleanup.".to_string(),
                description: "Intermediate item-scoped outputs that help resume or debug localization and dubbing flows.".to_string(),
                examples: vec![
                    "derived/items/<item>/asr/".to_string(),
                    "derived/items/<item>/translate/".to_string(),
                    "derived/items/<item>/diarize/".to_string(),
                    "derived/items/<item>/cleanup/".to_string(),
                    "derived/items/<item>/voice/cleanup/".to_string(),
                ],
            },
            ItemArtifactRetentionClass {
                id: "durable_report".to_string(),
                title: "Durable reports".to_string(),
                default_behavior: "Retained until an explicit operator cleanup flow removes them.".to_string(),
                description: "Review and benchmark artifacts that document how a result was produced and evaluated.".to_string(),
                examples: vec![
                    "derived/items/<item>/qc/".to_string(),
                    "derived/items/<item>/voice_benchmark/".to_string(),
                    "derived/items/<item>/voice_reference_curation/".to_string(),
                    "derived/items/<item>/tts_preview/<backend>/report.json".to_string(),
                ],
            },
            ItemArtifactRetentionClass {
                id: "deliverable".to_string(),
                title: "Deliverables".to_string(),
                default_behavior: "Durable by default; never removed by cache/history cleanup.".to_string(),
                description: "Operator-facing outputs intended for reuse, export, review, or handoff.".to_string(),
                examples: vec![
                    "derived/items/<item>/dub_preview/".to_string(),
                    "derived/items/<item>/localization/".to_string(),
                    "downloads/localization/<lang>/<media-stem>/".to_string(),
                    "export packs, stems, and alternate dubbed variants".to_string(),
                ],
            },
        ],
    }
}

/// WP-0321 S5: full-database backups accumulate forever otherwise (11 observed live). After a
/// successful new backup, keep only the newest [`PRE_PURGE_BACKUP_RETENTION`] files that match
/// this function's own naming pattern (`pre_purge_<yyyymmdd_hhmmss>.sqlite`) in `backups_dir`,
/// deleting older ones. Anything that does not match the exact app-created pattern is left alone
/// untouched, and the file just written is never a deletion candidate. Best-effort: a pruning
/// failure must never fail the backup that already succeeded.
const PRE_PURGE_BACKUP_RETENTION: usize = 3;

fn is_pre_purge_backup_filename(file_name: &str) -> bool {
    let Some(stamp) = file_name
        .strip_prefix("pre_purge_")
        .and_then(|rest| rest.strip_suffix(".sqlite"))
    else {
        return false;
    };
    // yyyymmdd_hhmmss: 8 digits, underscore, 6 digits.
    let bytes = stamp.as_bytes();
    bytes.len() == 15
        && bytes[8] == b'_'
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[9..].iter().all(u8::is_ascii_digit)
}

fn prune_pre_purge_backups(paths: &AppPaths, backups_dir: &Path, just_written: &Path) {
    let entries = match std::fs::read_dir(backups_dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == just_written {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_pre_purge_backup_filename(file_name) {
            continue;
        }
        candidates.push((file_name.to_string(), path));
    }
    // File names sort lexicographically in timestamp order (yyyymmdd_hhmmss), so a plain string
    // sort orders oldest-first without touching the filesystem again.
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    let retained_slots = PRE_PURGE_BACKUP_RETENTION.saturating_sub(1); // the just-written file fills one slot
    if candidates.len() <= retained_slots {
        return;
    }
    let prune_count = candidates.len() - retained_slots;
    let mut pruned: Vec<String> = Vec::new();
    for (file_name, path) in candidates.into_iter().take(prune_count) {
        if std::fs::remove_file(&path).is_ok() {
            pruned.push(file_name);
        }
    }
    if !pruned.is_empty() {
        append_engine_diagnostics_trace_row_best_effort(
            paths,
            "pre_purge_backup_rotation_pruned",
            "info",
            serde_json::json!({
                "retained": PRE_PURGE_BACKUP_RETENTION,
                "pruned_count": pruned.len(),
                "pruned_files": pruned,
            }),
        );
    }
}

/// Self-contained UTC `yyyymmdd_hhmmss` formatter (no new date/time dependency, matching the
/// existing `chrono_yyyymmdd_hhmmss` helper in `bin/voxvulgi_offline_bundle_prep.rs`).
pub(crate) fn format_yyyymmdd_hhmmss_utc(now_ms: i64) -> String {
    let secs = now_ms.max(0) / 1_000;
    let days = secs / 86_400;
    let seconds_of_day = secs % 86_400;
    let (year, month, day) = civil_date_from_days_since_epoch(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}{month:02}{day:02}_{hour:02}{minute:02}{second:02}")
}

// Howard Hinnant's civil-from-days (public domain), day 0 = 1970-01-01.
fn civil_date_from_days_since_epoch(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day)
}


static ACTIVE_DOWNLOAD_EXECUTIONS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static DOWNLOAD_RESTART_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct DownloadExecutionGuard(String);
impl Drop for DownloadExecutionGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE_DOWNLOAD_EXECUTIONS.get_or_init(Default::default).lock() {
            active.remove(&self.0);
        }
    }
}
fn download_execution_key(paths: &AppPaths, job_id: &str) -> String {
    format!("{}:{job_id}", paths.base_dir.display())
}

fn merge_download_pacing(value: &mut serde_json::Value, preset: &config::DownloadPreset) {
    value["format_preference"] = "bv*+ba/b".into();
    value["quality_preference"] = "best".into();
    value["subtitle_mode"] = "auto".into();
    value["yt_dlp_sleep_requests"] = preset.yt_dlp_sleep_requests.into();
    value["yt_dlp_sleep_interval"] = preset.yt_dlp_sleep_interval.into();
    value["yt_dlp_concurrent_fragments"] = preset.yt_dlp_concurrent_fragments.into();
    value["yt_dlp_retries"] = preset.yt_dlp_retries.into();
    value["yt_dlp_fragment_retries"] = preset.yt_dlp_fragment_retries.into();
    value["yt_dlp_file_access_retries"] = preset.yt_dlp_file_access_retries.into();
    value["yt_dlp_limit_rate"] = serde_json::json!(preset.yt_dlp_limit_rate);
    value["yt_dlp_throttled_rate"] = serde_json::json!(preset.yt_dlp_throttled_rate);
}

pub fn current_download_pacing_params(paths: &AppPaths, params: &str) -> Result<String> {
    let mut value: serde_json::Value = serde_json::from_str(params)?;
    if !value.is_object() { return Err(EngineError::InstallFailed("download parameters must be an object".into())); }
    let preset = resolve_download_preset(paths, value.get("preset_id").and_then(|v| v.as_str()))?;
    merge_download_pacing(&mut value, &preset);
    Ok(serde_json::to_string(&value)?)
}

// WP-0258 (2d): idempotency guard for batch retry/repair. A double-click (the operator or a
// slow UI firing `jobs_retry_batch_failed` twice) must not double-enqueue the same canonical
// batch. This process-global set holds the canonical `batch_id`s that currently have a retry in
// flight; the second concurrent caller for the same batch returns a fast no-op summary instead of
// re-running the whole re-enqueue. This is a coordination marker only — it does NOT change retry
// lineage or canonical scope (VV-SOT / WP-0248); it just prevents a redundant second pass.
static BATCH_RETRY_INFLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn batch_retry_inflight() -> &'static Mutex<HashSet<String>> {
    BATCH_RETRY_INFLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

/// RAII marker: inserts `batch_id` into the in-flight set on `acquire` (returning `None` if it was
/// already present) and removes it on drop, so a panic or early return never leaks a stuck marker.
struct BatchRetryInflightGuard {
    batch_id: String,
}

impl BatchRetryInflightGuard {
    fn acquire(batch_id: &str) -> Option<Self> {
        let mut set = batch_retry_inflight()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if set.contains(batch_id) {
            return None;
        }
        set.insert(batch_id.to_string());
        Some(Self {
            batch_id: batch_id.to_string(),
        })
    }
}

impl Drop for BatchRetryInflightGuard {
    fn drop(&mut self) {
        // Recover from a poisoned lock so a panic elsewhere never permanently wedges this batch's
        // retry marker.
        let mut set = batch_retry_inflight()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set.remove(&self.batch_id);
    }
}

fn direct_download_retry_key_from_params(params_json: &str) -> Option<String> {
    let params = serde_json::from_str::<DownloadDirectUrlParams>(params_json).ok()?;
    let url = normalize_direct_url(&params.url).ok()?;
    if let Some(video_id) = subscriptions::youtube_video_id_from_url(&url) {
        return Some(format!("youtube:{video_id}"));
    }
    Some(format!("url:{}", url.trim().to_ascii_lowercase()))
}

fn youtube_auth_key_from_download_params_json(
    paths: &AppPaths,
    params_json: &str,
) -> Result<Option<String>> {
    let params = serde_json::from_str::<DownloadDirectUrlParams>(params_json)?;
    let url = normalize_direct_url(&params.url)?;
    if !is_youtube_url(&url) {
        return Ok(None);
    }
    youtube_auth_material_key(
        paths,
        params.auth_cookie.as_deref(),
        params.use_browser_cookies,
        params.browser_cookie_source.as_deref(),
    )
}

pub(crate) fn authorize_desktop_download_retry(paths: &AppPaths, params: &str) -> Result<String> {
    if let Some(key) = youtube_auth_key_from_download_params_json(paths, params)? {
        ensure_youtube_auth_not_blocked(paths, Some(&key))?;
    }
    current_download_pacing_params(paths, params)
}

/// The auth circuit is shared across every YouTube direct download, independent of whether the
/// source was a foreground paste, playlist/channel expansion, or a saved subscription. A
/// rejected browser/cookie session is not a recurring-only condition.
fn youtube_direct_download_is_held(paths: &AppPaths, params_json: &str) -> bool {
    if !youtube_auth_circuit_open(paths) {
        return false;
    }
    serde_json::from_str::<DownloadDirectUrlParams>(params_json)
        .ok()
        .and_then(|params| normalize_direct_url(&params.url).ok())
        .map(|url| is_youtube_url(&url))
        .unwrap_or(false)
}

pub(crate) fn job_canonical_key(job: &JobRow) -> String {
    // WP-0321 S6: `download_direct_url` now has a durable per-video identity key. Prefer it over
    // the older ad hoc `youtube:<id>` / `url:<url>` grouping key so canonical-key lookups line up
    // with the same partial-unique-index identity the row itself is claimed under.
    if job.job_type == JobType::DownloadDirectUrl.as_str() {
        if let Ok(parsed) = serde_json::from_str::<DownloadDirectUrlParams>(&job.params_json) {
            if let Some(key) = job_target_migration::download_target_key(
                &parsed.url,
                parsed.canonical_source_url.as_deref(),
            ) {
                return key;
            }
        }
    }
    if let Some(key) = direct_download_retry_key_from_params(&job.params_json) {
        return key;
    }
    if let Some(item_id) = job
        .item_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return format!("item:{item_id}");
    }
    format!("job:{}", job.id)
}

fn job_source_url(job: &JobRow) -> Option<String> {
    if job.job_type == JobType::DownloadDirectUrl.as_str() {
        return direct_download_url_from_params_json(&job.params_json);
    }
    let parsed: serde_json::Value = serde_json::from_str(&job.params_json).ok()?;
    parsed
        .get("source_url")
        .or_else(|| parsed.get("url"))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn job_output_dir(job: &JobRow) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(&job.params_json).ok()?;
    parsed
        .get("output_dir")
        .or_else(|| parsed.get("output_root"))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn filename_from_path(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn is_youtube_auth_blocked_error(error: Option<&str>) -> bool {
    let Some(error) = error else {
        return false;
    };
    let lower = error.to_ascii_lowercase();
    lower.contains("youtube auth is blocked")
        || lower.contains("sign in to confirm")
        || lower.contains("not a bot")
        || lower.contains("youtube rejected")
        || lower.contains("saved youtube cookies")
}

fn has_job_output(job: &JobRow, output_path: Option<&str>) -> bool {
    matches!(job.status, JobStatus::Succeeded)
        && output_path
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_some()
}

fn current_attempt_id_for_group(rows: &[JobRow]) -> String {
    if let Some(row) = rows
        .iter()
        .find(|row| matches!(row.status, JobStatus::Running))
    {
        return row.id.clone();
    }
    if let Some(row) = rows
        .iter()
        .find(|row| matches!(row.status, JobStatus::Queued))
    {
        return row.id.clone();
    }
    if let Some(row) = rows
        .iter()
        .rev()
        .find(|row| matches!(row.status, JobStatus::Succeeded))
    {
        return row.id.clone();
    }
    rows.iter()
        .max_by_key(|row| row.created_at_ms)
        .map(|row| row.id.clone())
        .unwrap_or_default()
}

fn job_status_label(job: &JobRow, is_current_attempt: bool) -> String {
    if !is_current_attempt && matches!(job.status, JobStatus::Failed | JobStatus::Canceled) {
        return "Historical failure".to_string();
    }
    // WP-0321 S6: a download's retry is a same-row reopen (attempt_no > 1), not a linked
    // replacement row (retry_of_job_id). Treat either as "this is a retry" for labeling.
    let is_retry = job.retry_of_job_id.is_some() || job.attempt_no > 1;
    match (
        &job.status,
        is_retry,
        is_youtube_auth_blocked_error(job.error.as_deref()),
    ) {
        (JobStatus::Queued, true, _) => "Current retry queued".to_string(),
        (JobStatus::Running, true, _) => "Retry running".to_string(),
        (JobStatus::Succeeded, true, _) => "Retry succeeded".to_string(),
        (JobStatus::Failed, true, true) | (JobStatus::Canceled, true, true) => {
            "Retry blocked".to_string()
        }
        (JobStatus::Failed, true, _) | (JobStatus::Canceled, true, _) => "Retry failed".to_string(),
        (JobStatus::Failed, false, true) | (JobStatus::Canceled, false, true) => {
            "Retry blocked".to_string()
        }
        _ => job.status.as_str().to_string(),
    }
}

pub(crate) fn build_job_attempt_rows<E>(
    mut rows: Vec<JobRow>,
    mut item_context: impl FnMut(Option<&str>) -> std::result::Result<Option<(String, String, String)>, E>,
) -> std::result::Result<Vec<JobAttemptInspectionRow>, E> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    rows.sort_by_key(|row| row.created_at_ms);
    let mut by_key: HashMap<String, Vec<JobRow>> = HashMap::new();
    for row in rows.clone() {
        by_key.entry(job_canonical_key(&row)).or_default().push(row);
    }
    let mut current_by_key: HashMap<String, String> = HashMap::new();
    // WP-0321 S6: within one canonical key, every attempt of a `download_direct_url` job now
    // shares the same row id (it is the same row across attempts). `current_attempt_id_for_group`
    // still correctly picks *which id* is current (trivial when the group is one id), but among
    // rows sharing that id, the highest `attempt_no` is the live one — every lower attempt_no is
    // a `job_attempt` history snapshot. For every pre-S6 job type each row still has its own
    // unique id and attempt_no is always 1, so this reduces to the old id-only comparison.
    let mut max_attempt_no_by_key: HashMap<String, u32> = HashMap::new();
    for (key, group_rows) in &by_key {
        current_by_key.insert(key.clone(), current_attempt_id_for_group(group_rows));
        max_attempt_no_by_key.insert(
            key.clone(),
            group_rows.iter().map(|row| row.attempt_no).max().unwrap_or(1),
        );
    }

    let mut out = Vec::new();
    for row in rows {
        let canonical_key = job_canonical_key(&row);
        let current_attempt_job_id = current_by_key
            .get(&canonical_key)
            .cloned()
            .unwrap_or_else(|| row.id.clone());
        let is_current_attempt = row.id == current_attempt_job_id
            && row.attempt_no
                == max_attempt_no_by_key
                    .get(&canonical_key)
                    .copied()
                    .unwrap_or(1);
        let item_ctx = item_context(row.item_id.as_deref())?;
        let (item_title, item_source_uri, item_media_path) = item_ctx
            .clone()
            .unwrap_or_else(|| ("".to_string(), "".to_string(), "".to_string()));
        let source_url = job_source_url(&row)
            .or_else(|| (!item_source_uri.trim().is_empty()).then_some(item_source_uri.clone()));
        let output_path = (!item_media_path.trim().is_empty()).then_some(item_media_path.clone());
        let source_title = row
            .target_title
            .clone()
            .or_else(|| (!item_title.trim().is_empty()).then_some(item_title.clone()));
        let video_id = source_url
            .as_deref()
            .and_then(subscriptions::youtube_video_id_from_url);
        let output_dir = job_output_dir(&row);
        let source_path = if row.job_type == JobType::ImportLocal.as_str() {
            serde_json::from_str::<ImportLocalParams>(&row.params_json)
                .ok()
                .map(|params| params.path)
        } else {
            None
        };
        let filename = output_path
            .as_deref()
            .and_then(filename_from_path)
            .or_else(|| source_path.as_deref().and_then(filename_from_path));
        let has_output = has_job_output(&row, output_path.as_deref());
        // WP-0321 S6: a historical download attempt shares its id with the live row, so acting on
        // that id always acts on the current attempt. Only the current-attempt entry may be
        // deleted/retried; every pre-S6 job type keeps distinct ids per attempt and is unaffected.
        let actionable = is_current_attempt || row.job_type != JobType::DownloadDirectUrl.as_str();
        out.push(JobAttemptInspectionRow {
            can_delete: actionable && matches!(row.status, JobStatus::Failed | JobStatus::Canceled),
            can_retry: actionable && matches!(row.status, JobStatus::Failed | JobStatus::Canceled),
            blocked_by_youtube_auth: is_youtube_auth_blocked_error(row.error.as_deref()),
            has_output,
            source_title,
            source_url,
            video_id,
            source_path,
            filename,
            output_path,
            output_dir,
            bundle_membership: row.batch_id.clone(),
            status_label: job_status_label(&row, is_current_attempt),
            lineage_kind: if row.retry_of_job_id.is_some() || row.retry_replacement_job_id.is_some()
            {
                "explicit".to_string()
            } else if by_key
                .get(&canonical_key)
                .map(|items| items.len())
                .unwrap_or(0)
                > 1
            {
                "inferred".to_string()
            } else {
                "single".to_string()
            },
            is_current_attempt,
            current_attempt_job_id,
            canonical_key,
            job: row,
        });
    }
    Ok(out)
}

pub(crate) fn build_batch_health(
    batch_id: &str,
    attempts: &[JobAttemptInspectionRow],
) -> JobBatchHealthSummary {
    let mut by_key: HashMap<&str, Vec<&JobAttemptInspectionRow>> = HashMap::new();
    for attempt in attempts {
        by_key
            .entry(attempt.canonical_key.as_str())
            .or_default()
            .push(attempt);
    }

    let mut retryable_targets = 0_usize;
    let mut active_targets = 0_usize;
    let mut succeeded_targets = 0_usize;
    let mut unresolved_targets = 0_usize;
    for group in by_key.values() {
        let has_succeeded = group
            .iter()
            .any(|row| matches!(row.job.status, JobStatus::Succeeded));
        let has_active = group
            .iter()
            .any(|row| matches!(row.job.status, JobStatus::Queued | JobStatus::Running));
        let has_retryable = group
            .iter()
            .any(|row| matches!(row.job.status, JobStatus::Failed | JobStatus::Canceled));
        if has_succeeded {
            succeeded_targets += 1;
        }
        if has_active {
            active_targets += 1;
        }
        if has_retryable && !has_succeeded && !has_active {
            retryable_targets += 1;
        }
        if !has_succeeded && !has_active {
            unresolved_targets += 1;
        }
    }

    JobBatchHealthSummary {
        batch_id: batch_id.to_string(),
        total_jobs: attempts.len(),
        canonical_targets: by_key.len(),
        queued_jobs: attempts
            .iter()
            .filter(|row| matches!(row.job.status, JobStatus::Queued))
            .count(),
        running_jobs: attempts
            .iter()
            .filter(|row| matches!(row.job.status, JobStatus::Running))
            .count(),
        succeeded_jobs: attempts
            .iter()
            .filter(|row| matches!(row.job.status, JobStatus::Succeeded))
            .count(),
        failed_jobs: attempts
            .iter()
            .filter(|row| matches!(row.job.status, JobStatus::Failed))
            .count(),
        canceled_jobs: attempts
            .iter()
            .filter(|row| matches!(row.job.status, JobStatus::Canceled))
            .count(),
        blocked_jobs: attempts
            .iter()
            .filter(|row| row.blocked_by_youtube_auth)
            .count(),
        unknown_jobs: 0,
        retryable_targets,
        active_targets,
        succeeded_targets,
        unresolved_targets,
        missing_title_jobs: attempts
            .iter()
            .filter(|row| row.source_title.as_deref().unwrap_or("").trim().is_empty())
            .count(),
        no_output_jobs: attempts.iter().filter(|row| !row.has_output).count(),
        // WP-0321 S6: a download's retry bumps attempt_no on the same row instead of setting
        // retry_of_job_id on a new one; count either signal as "this attempt was a retry".
        retried_jobs: attempts
            .iter()
            .filter(|row| row.job.retry_of_job_id.is_some() || row.job.attempt_no > 1)
            .count(),
        // WP-0321 S6: downloads never set retry_replacement_job_id anymore (there is no
        // replacement row). "Unretried failed" is simply the current attempt sitting in a
        // terminal failure state; a historical attempt already has a successor by definition.
        unretried_failed_jobs: attempts
            .iter()
            .filter(|row| {
                row.is_current_attempt
                    && matches!(row.job.status, JobStatus::Failed | JobStatus::Canceled)
            })
            .count(),
    }
}

pub(crate) fn csv_escape(value: &str) -> String {
    let needs_quotes =
        value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r');
    if !needs_quotes {
        return value.to_string();
    }
    format!("\"{}\"", value.replace('"', "\"\""))
}

#[derive(Debug, Clone)]
pub struct JobRunnerHandle {
    stop: Arc<AtomicBool>,
    runtime_state: Arc<Mutex<JobTrackRunnerRuntimeState>>,
    runner_joins: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    worker_joins: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobRunnerShutdownReport {
    pub scheduler_panics: usize,
    pub worker_panics: usize,
}

impl JobRunnerShutdownReport {
    pub fn panic_count(&self) -> usize {
        self.scheduler_panics + self.worker_panics
    }
}

impl JobRunnerHandle {
    pub fn stop(&self) {
        request_job_runner_shutdown();
        self.stop.store(true, Ordering::SeqCst);
        update_youtube_gate_runtime(&self.runtime_state, "ready", None, None);
    }

    pub fn stop_and_join(&self, timeout: Duration) -> Result<JobRunnerShutdownReport> {
        self.stop();
        let deadline = Instant::now() + timeout;
        let wait_until_finished = |joins: &Arc<Mutex<Vec<thread::JoinHandle<()>>>>, registry: &str| -> Result<()> {
            loop {
                let all_finished = joins
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .iter()
                    .all(thread::JoinHandle::is_finished);
                if all_finished {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    let unfinished = job_shutdown_diagnostics::unfinished_threads(
                        &joins.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
                    return Err(EngineError::InstallFailed(format!(
                        "job runner shutdown timed out before every owned worker joined; {}",
                        serde_json::json!({"waiting_registry":registry,"unfinished_threads":unfinished,"workers":job_shutdown_diagnostics::snapshot()})
                    )));
                }
                thread::sleep(Duration::from_millis(20));
            }
        };
        // The scheduler must join first so it cannot publish another worker after the worker
        // set has been observed. Every claimed job worker is owned by the second registry.
        wait_until_finished(&self.runner_joins, "scheduler_and_prune")?;
        let runner_handles = std::mem::take(
            &mut *self
                .runner_joins
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let mut scheduler_panics = 0_usize;
        for handle in runner_handles {
            if handle.join().is_err() {
                scheduler_panics += 1;
            }
        }
        wait_until_finished(&self.worker_joins, "job_workers")?;
        let worker_handles = std::mem::take(
            &mut *self
                .worker_joins
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let mut worker_panics = 0_usize;
        for handle in worker_handles {
            if handle.join().is_err() {
                worker_panics += 1;
            }
        }
        Ok(JobRunnerShutdownReport {
            scheduler_panics,
            worker_panics,
        })
    }
}

fn reap_finished_worker_handles(
    paths: &AppPaths,
    worker_joins: &Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
) -> usize {
    let (finished, unfinished_count) = {
        let mut registry = worker_joins
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let handles = std::mem::take(&mut *registry);
        let (finished, unfinished): (Vec<_>, Vec<_>) = handles
            .into_iter()
            .partition(thread::JoinHandle::is_finished);
        let unfinished_count = unfinished.len();
        *registry = unfinished;
        (finished, unfinished_count)
    };
    let mut panics = 0_usize;
    for handle in finished {
        if handle.join().is_err() {
            panics += 1;
        }
    }
    if panics > 0 {
        append_engine_diagnostics_trace_row_best_effort(
            paths,
            "job_worker_reap",
            "error",
            serde_json::json!({
                "outcome": "completed_worker_panicked",
                "panics": panics,
                "unfinished_workers": unfinished_count,
            }),
        );
    }
    unfinished_count
}

#[derive(Clone)]
pub struct InstallProofDispatchGuard {
    pub check: Arc<dyn Fn(&AppPaths, &str) -> Result<()> + Send + Sync>,
    pub targets: Arc<dyn Fn(&AppPaths, &[PathBuf]) -> Result<()> + Send + Sync>,
    pub enter: Arc<dyn Fn(&AppPaths, &str) -> Result<Box<dyn Send + Sync>> + Send + Sync>,
}

// WP-0227: added Deserialize so we can load the previous
// latest.json on this new install run and preserve any steps that
// already finished. Without this, every install starts from
// scratch even after the previous attempt got 5 of 7 steps done.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
struct Phase2InstallStep {
    id: String,
    title: String,
    status: String,
    started_at_ms: Option<i64>,
    finished_at_ms: Option<i64>,
    estimated_bytes: Option<u64>,
    delta_bytes: Option<i64>,
    error: Option<String>,
    log_path: String,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
struct Phase2InstallState {
    schema_version: u32,
    job_id: String,
    started_at_ms: i64,
    updated_at_ms: i64,
    steps: Vec<Phase2InstallStep>,
}

fn write_phase2_install_state(paths: &AppPaths, guard: Option<&InstallProofDispatchGuard>, path: &Path, latest: &Path, state: &Phase2InstallState) -> Result<()> {
    if let Some(guard)=guard { (guard.targets)(paths,&[path.to_path_buf(),latest.to_path_buf()])?; }
    let json = serde_json::to_string_pretty(state)?;
    std::fs::write(path, format!("{json}\n"))?;
    // Best-effort copy to a stable "latest" location.
    let _ = std::fs::write(latest, format!("{json}\n"));
    Ok(())
}


pub(crate) fn run_phase2_logged_install(sink: cmd::PipOutputSink, installer: impl FnOnce() -> Result<()>) -> Result<()> {
    let scope = cmd::ScopedPipOutputSink::enter(sink)?;
    let result = installer();
    // Original installer errors retain precedence, including cancellation/timeouts.
    // A handler catching a capture error cannot promote that step to success.
    if result.is_ok() {
        if let Some(error) = scope.failure() { return Err(error.into()); }
    }
    result
}

fn fail_phase2_install_journal(paths: &AppPaths, guard: Option<&InstallProofDispatchGuard>, path: &Path,
    latest: &Path, state: &mut Phase2InstallState, index: usize, delta: i64, finished: i64, error: &EngineError) -> Result<()> {
    let step = &mut state.steps[index];
    step.status = "failed".to_string();
    step.delta_bytes = Some(delta);
    step.finished_at_ms = Some(finished);
    step.error = Some(error.to_string());
    state.updated_at_ms = now_ms();
    write_phase2_install_state(paths, guard, path, latest, state)
}

pub(crate) fn phase2_pip_output_sink(paths: AppPaths, guard: Option<InstallProofDispatchGuard>, log_path: PathBuf) -> cmd::PipOutputSink {
    Arc::new(move |channel, bytes| {
        let check_target = || -> std::io::Result<()> {
            if let Some(guard) = &guard {
                (guard.targets)(&paths, &[log_path.clone()])
                    .map_err(|error| std::io::Error::other(error.to_string()))?;
            }
            Ok(())
        };
        check_target()?;
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(windows)] {
            use std::os::windows::fs::OpenOptionsExt;
            // Refuse pathname replacement while this owned target is written.
            options.share_mode(0x1 | 0x2);
        }
        let mut file = options.open(&log_path)?;
        let channel_header: &[u8] = match channel {
            cmd::PipOutputChannel::Stdout => b"\n[pip stdout]\n",
            cmd::PipOutputChannel::Stderr => b"\n[pip stderr]\n",
        };
        // Full authentic bytes per channel; these labels claim no chronology.
        for part in [channel_header, bytes, b"\n".as_slice()] {
            check_target()?;
            file.write_all(part)?;
        }
        Ok(())
    })
}

/// Optional HF evidence stays separate from mandatory pip logs and never decides install success.
pub(crate) fn phase2_hf_archive_sink(paths:AppPaths,guard:Option<InstallProofDispatchGuard>,log_path:PathBuf)->crate::phase2_transfer_live::HfArchiveSink {
    Arc::new(move|record| {
        let stem=format!("hf_attempt_{}_{}",record.attempt_no,record.command_id);
        let parent=log_path.parent().ok_or_else(||std::io::Error::other("HF archive parent missing"))?;
        let stdout=parent.join(format!("{stem}.stdout.log"));let stderr=parent.join(format!("{stem}.stderr.log"));let receipt=parent.join(format!("{stem}.receipt.json"));
        let targets=[stdout.clone(),stderr.clone(),receipt.clone()];
        let check=||->std::io::Result<()> {if let Some(guard)=&guard {(guard.targets)(&paths,&targets).map_err(|e|std::io::Error::other(e.to_string()))?;}Ok(())};
        check()?;
        for (path,bytes) in [(&stdout,record.stdout.as_slice()),(&stderr,record.stderr.as_slice())] {
            check()?;let mut options=OpenOptions::new();options.write(true).create_new(true);
            #[cfg(windows)] {use std::os::windows::fs::OpenOptionsExt;options.share_mode(0x1|0x2);}
            let mut file=options.open(path)?;check()?;file.write_all(bytes)?;file.flush()?;
        }
        let metadata=serde_json::json!({"schema":"vv.phase2.hf_raw_archive.v1","job_id":record.job_id,"attempt_no":record.attempt_no,"step_id":record.step_id,"command_id":record.command_id,"child_pid":record.child_pid,"outcome":record.outcome,"complete":record.complete,"omitted_frames":record.omitted_frames,"stdout_bytes":record.stdout.len(),"stderr_bytes":record.stderr.len(),"stdout_sha256":hex::encode(Sha256::digest(&record.stdout)),"stderr_sha256":hex::encode(Sha256::digest(&record.stderr)),"scope":"source-emitted raw numeric producer lines only; other output excluded for privacy; not installer-success authority"});
        check()?;let mut file=OpenOptions::new().write(true).create_new(true).open(receipt)?;check()?;file.write_all(serde_json::to_string_pretty(&metadata)?.as_bytes())?;file.flush()?;Ok(())
    })
}

#[cfg(not(feature = "surreal_only"))]
pub fn start_runner(paths: AppPaths) -> Result<JobRunnerHandle> {
    sqlite::start_runner_inner(paths, None)
}

#[cfg(not(feature = "surreal_only"))]
fn enqueue_with_type_item_and_batch_id(
    paths: &AppPaths,
    job_type: JobType,
    params_json: String,
    item_id: Option<String>,
    batch_id: Option<String>,
) -> Result<JobRow> {
    let track = JobTrack::for_type(&job_type);
    enqueue_with_type_item_batch_and_track(paths, job_type, params_json, item_id, batch_id, track)
}

#[cfg(not(feature = "surreal_only"))]
// WP-0269: track-aware enqueue. The old `lane` is still written as a compatibility projection,
// while `track` is the canonical scheduler/UI/diagnostic vocabulary. Direct-download callers
// supply an explicit source-derived track; all other job types use the centralized map above.
fn enqueue_with_type_item_batch_and_track(
    paths: &AppPaths,
    job_type: JobType,
    params_json: String,
    item_id: Option<String>,
    batch_id: Option<String>,
    track: JobTrack,
) -> Result<JobRow> {
    sqlite::enqueue_with_type_item_batch_track_and_id(
        paths,
        job_type,
        params_json,
        item_id,
        batch_id,
        track,
        Uuid::new_v4().to_string(),
    )
}

fn separation_background_path_best_effort(paths: &AppPaths, item_id: &str) -> Option<PathBuf> {
    let item_dir = paths.derived_item_dir(item_id);
    let demucs = item_dir
        .join("separation")
        .join("demucs_two_stems_v1")
        .join("background.wav");
    if demucs.exists() {
        return Some(demucs);
    }

    let spleeter = item_dir
        .join("separation")
        .join("spleeter_2stems")
        .join("background.wav");
    if spleeter.exists() {
        return Some(spleeter);
    }

    None
}

fn separation_vocals_path_best_effort(paths: &AppPaths, item_id: &str) -> Option<PathBuf> {
    let item_dir = paths.derived_item_dir(item_id);
    let demucs = item_dir
        .join("separation")
        .join("demucs_two_stems_v1")
        .join("vocals.wav");
    if demucs.exists() {
        return Some(demucs);
    }

    let spleeter = item_dir
        .join("separation")
        .join("spleeter_2stems")
        .join("vocals.wav");
    if spleeter.exists() {
        return Some(spleeter);
    }

    None
}

fn separation_background_exists(paths: &AppPaths, item_id: &str) -> bool {
    separation_background_path_best_effort(paths, item_id).is_some()
}

fn mix_background_audio_source(
    paths: &AppPaths,
    item: &library::LibraryItem,
) -> Option<(PathBuf, bool)> {
    if let Some(background) = separation_background_path_best_effort(paths, &item.id) {
        return Some((background, false));
    }
    let media_path = library::resolve_media_path(paths, &item.media_path).ok()?;
    if media_path.exists() {
        return Some((media_path, true));
    }
    None
}

fn tts_manifest_exists(paths: &AppPaths, item_id: &str) -> bool {
    let item_dir = paths.derived_item_dir(item_id);
    list_tts_manifest_candidate_refs(&item_dir)
        .into_iter()
        .any(|candidate| candidate.manifest_path.exists())
}

fn mix_output_exists(paths: &AppPaths, item_id: &str) -> bool {
    paths
        .derived_item_dir(item_id)
        .join("dub_preview")
        .join("mix_dub_preview_v1.wav")
        .exists()
}

fn localization_pipeline_wants_clean_dub(pipeline: &LocalizationPipelineOptions) -> bool {
    pipeline.auto_pipeline
        && localization_output_mode(pipeline.output_mode.as_deref())
            .map(|mode| mode == "dub")
            .unwrap_or(true)
}

fn preferred_clean_dub_separation_backend(pipeline: &LocalizationPipelineOptions) -> String {
    normalize_separation_backend(pipeline.separation_backend.as_deref())
        .unwrap_or_else(|| "spleeter".to_string())
}

fn remove_generated_file_if_exists(path: &Path) -> Result<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

fn clear_generated_dub_preview_outputs_for_remix(
    paths: &AppPaths,
    item_id: &str,
    variant_label: Option<&str>,
) -> Result<()> {
    let dub_dir = dub_variant_dir(
        &paths.derived_item_dir(item_id),
        normalize_variant_label(variant_label).as_deref(),
    );
    remove_generated_file_if_exists(&dub_dir.join("mix_dub_preview_v1.wav"))?;
    remove_generated_file_if_exists(&dub_dir.join("speech_dub_preview_v1.wav"))?;
    // Published MKV generations and historical fixed-path MKV/MP4 previews are immutable
    // media. A remix creates a new fingerprint-named generation and advances the DB pointer;
    // it must never delete an earlier final artifact.
    Ok(())
}

/// Tracks, per Running job, the last observed progress value and the instant it
/// last changed. Used by the stuck-job watchdog to distinguish a job that is
/// making (coarse) progress from one that is wedged.
struct JobProgressMark {
    progress: f32,
    changed_at: std::time::Instant,
    warned: bool,
}

#[derive(Debug, Clone)]
struct YoutubeGateRuntimeState {
    state: &'static str,
    next_eligible_at_ms: Option<i64>,
    hold_reason: Option<&'static str>,
}

impl Default for YoutubeGateRuntimeState {
    fn default() -> Self {
        Self {
            state: "ready",
            next_eligible_at_ms: None,
            hold_reason: None,
        }
    }
}

#[derive(Debug, Default)]
struct JobTrackRunnerRuntimeState {
    youtube_gate: YoutubeGateRuntimeState,
}

fn job_track_runtime_state(paths: &AppPaths) -> Arc<Mutex<JobTrackRunnerRuntimeState>> {
    let states = JOB_TRACK_RUNTIME_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    let key = paths.base_dir.clone();
    let mut states = states
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    states
        .entry(key)
        .or_insert_with(|| Arc::new(Mutex::new(JobTrackRunnerRuntimeState::default())))
        .clone()
}

fn update_youtube_gate_runtime(
    runtime_state: &Arc<Mutex<JobTrackRunnerRuntimeState>>,
    state: &'static str,
    next_eligible_at_ms: Option<i64>,
    hold_reason: Option<&'static str>,
) {
    let mut runtime = runtime_state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    runtime.youtube_gate = YoutubeGateRuntimeState {
        state,
        next_eligible_at_ms,
        hold_reason,
    };
}

/// Read-only projection of the durable download-operation policy state for the Jobs/bridge gate
/// snapshot (WP-0320). Loads the same state the scheduler and worker consult through the
/// existing `load_policy_state` helper; it never writes and never guesses a mode the runtime has
/// not actually observed, so adaptive protection disabled or a lookup failure both surface as
/// `mode: None` rather than a fabricated value.
/// Durable download-policy facts the gate snapshot needs: mode, cooldown attempt, entry time,
/// and the next probe time (so a cooldown is visible even when the runner has not tried to
/// dispatch anything yet).
#[derive(Clone)]
struct YoutubePolicyGateFields {
    mode: Option<String>,
    cooldown_attempt: u32,
    entered_at_ms: Option<i64>,
    next_eligible_probe_at_ms: Option<i64>,
}

/// Several surfaces poll the gate snapshot; the policy epoch hashes runtime files, so the
/// projected fields are reused for a short window. Protection transitions still surface within
/// this window plus the UI poll interval.
const YOUTUBE_POLICY_GATE_FIELDS_TTL: Duration = Duration::from_secs(15);

type YoutubePolicyGateFieldsCache =
    Mutex<HashMap<PathBuf, (std::time::Instant, YoutubePolicyGateFields)>>;

fn youtube_policy_gate_fields_cache() -> &'static YoutubePolicyGateFieldsCache {
    static CACHE: OnceLock<YoutubePolicyGateFieldsCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Operator actions that change protection state must be visible on the very next poll.
fn invalidate_youtube_policy_gate_fields(paths: &AppPaths) {
    youtube_policy_gate_fields_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&paths.base_dir);
}

/// A start gate, not a worker permit: it only spaces the moment a direct YouTube command is
/// launched. Once a job has started, its worker runs independently and never monopolizes a
/// scheduler-wide lock. The preferred track flips after each start, yielding foreground-first
/// service with bounded recurring fairness whenever both tracks have queued work.
#[derive(Debug)]
struct YoutubeStartGate {
    last_start: Option<std::time::Instant>,
    next_after_secs: u64,
    next_eligible_at_ms: Option<i64>,
    preferred_track: JobTrack,
}

impl YoutubeStartGate {
    fn new() -> Self {
        Self {
            last_start: None,
            next_after_secs: 0,
            next_eligible_at_ms: None,
            preferred_track: JobTrack::YoutubeSingle,
        }
    }

    fn ready(&self) -> bool {
        self.next_after_secs == 0
            || self.last_start.map_or(true, |last| {
                last.elapsed() >= Duration::from_secs(self.next_after_secs)
            })
    }

    fn candidate_order(&self) -> [JobTrack; 2] {
        match self.preferred_track {
            JobTrack::YoutubeRecurring => [JobTrack::YoutubeRecurring, JobTrack::YoutubeSingle],
            _ => [JobTrack::YoutubeSingle, JobTrack::YoutubeRecurring],
        }
    }

    fn record_start(&mut self, paths: &AppPaths, job_id: &str, track: JobTrack) -> u64 {
        let interval = youtube_lane_start_interval_secs(paths, track, job_id);
        self.record_interval(interval, track)
    }

    fn record_interval(&mut self, interval: u64, track: JobTrack) -> u64 {
        self.last_start = Some(std::time::Instant::now());
        self.next_after_secs = interval;
        self.next_eligible_at_ms = Some(
            now_ms().saturating_add(
                self.next_after_secs
                    .saturating_mul(1_000)
                    .min(i64::MAX as u64) as i64,
            ),
        );
        self.preferred_track = match track {
            JobTrack::YoutubeSingle => JobTrack::YoutubeRecurring,
            JobTrack::YoutubeRecurring => JobTrack::YoutubeSingle,
            _ => JobTrack::YoutubeSingle,
        };
        self.next_after_secs
    }
}

/// Deduplicates gate-state traces. The runner observes its pacing state every short scheduler
/// tick, but an operator needs state changes plus a bounded heartbeat, not hundreds of identical
/// diagnostics rows. Details intentionally contain no URLs, cookie material, params, or paths.
#[derive(Debug, Default)]
struct YoutubeGateTraceGate {
    last_state: Option<(&'static str, Option<&'static str>)>,
    last_trace: Option<std::time::Instant>,
}

impl YoutubeGateTraceGate {
    fn should_emit(&mut self, state: &'static str, hold_reason: Option<&'static str>) -> bool {
        const TRACE_INTERVAL_SECS: u64 = 30;
        let now = std::time::Instant::now();
        let changed = self.last_state != Some((state, hold_reason));
        let interval_elapsed = self.last_trace.map_or(true, |last| {
            now.duration_since(last) >= Duration::from_secs(TRACE_INTERVAL_SECS)
        });
        if changed || interval_elapsed {
            self.last_state = Some((state, hold_reason));
            self.last_trace = Some(now);
            true
        } else {
            false
        }
    }
}

fn observe_youtube_gate(
    paths: &AppPaths,
    runtime_state: &Arc<Mutex<JobTrackRunnerRuntimeState>>,
    trace_gate: &mut YoutubeGateTraceGate,
    state: &'static str,
    next_eligible_at_ms: Option<i64>,
    hold_reason: Option<&'static str>,
) {
    update_youtube_gate_runtime(runtime_state, state, next_eligible_at_ms, hold_reason);
    if trace_gate.should_emit(state, hold_reason) {
        let event = match state {
            "ready" => "youtube_shared_gate_open",
            "waiting" => "youtube_shared_gate_wait",
            "held" => "youtube_shared_gate_held",
            _ => return,
        };
        append_engine_diagnostics_trace_row_best_effort(
            paths,
            event,
            if state == "held" { "warn" } else { "info" },
            serde_json::json!({
                "state": state,
                "next_eligible_at_ms": next_eligible_at_ms,
                "hold_reason": hold_reason,
                "dedupe_interval_secs": 30,
            }),
        );
    }
}

/// A per-track/type keyset cursor for bounded discovery of rows that predate persisted `track`.
/// Every scheduler track advances independently through its own legacy slice, so a large prefix
/// classified to another service cannot indefinitely hide a later eligible target. These cursors
/// are process-local scheduling hints only: they never alter public job truth or database rows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LegacyTrackFetchKey {
    track: JobTrack,
    job_type: Option<String>,
}

#[derive(Debug, Clone)]
struct LegacyTrackCursor {
    created_at_ms: i64,
    id: String,
}

#[derive(Default)]
struct LegacyTrackFallbackCursors {
    by_key: HashMap<LegacyTrackFetchKey, LegacyTrackCursor>,
}

impl LegacyTrackFallbackCursors {
    fn key(track: JobTrack, job_type: Option<&str>) -> LegacyTrackFetchKey {
        LegacyTrackFetchKey {
            track,
            job_type: job_type.map(str::to_string),
        }
    }

    fn cursor(&self, track: JobTrack, job_type: Option<&str>) -> Option<&LegacyTrackCursor> {
        self.by_key.get(&Self::key(track, job_type))
    }

    fn advance(&mut self, track: JobTrack, job_type: Option<&str>, cursor: LegacyTrackCursor) {
        self.by_key.insert(Self::key(track, job_type), cursor);
    }

    fn reset(&mut self, track: JobTrack, job_type: Option<&str>) {
        self.by_key.remove(&Self::key(track, job_type));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunnerService {
    Maintenance,
    YoutubeRefresh,
    Track(JobTrack),
}

impl RunnerService {
    const ALL: [Self; 11] = [
        Self::Maintenance, Self::YoutubeRefresh,
        Self::Track(JobTrack::YoutubeSingle), Self::Track(JobTrack::YoutubeRecurring),
        Self::Track(JobTrack::InstagramSingle), Self::Track(JobTrack::InstagramRecurring),
        Self::Track(JobTrack::TiktokSingle), Self::Track(JobTrack::TiktokRecurring),
        Self::Track(JobTrack::OtherVideo), Self::Track(JobTrack::ImageArchive),
        Self::Track(JobTrack::Localization),
    ];
}

fn spawn_runner_service(
    service: RunnerService,
    run: impl FnOnce() + Send + 'static,
) -> std::io::Result<thread::JoinHandle<()>> {
    thread::Builder::new().name(format!("vv-scheduler-{service:?}")).spawn(run)
}

#[derive(Debug)]
struct YoutubeWorkerStartGate {
    pacing: YoutubeStartGate,
    pending: [usize; 2],
}

impl Default for YoutubeWorkerStartGate {
    fn default() -> Self {
        Self { pacing: YoutubeStartGate::new(), pending: [0, 0] }
    }
}

struct YoutubeStartWaiter {
    gate: Arc<Mutex<YoutubeWorkerStartGate>>,
    track: JobTrack,
}

impl YoutubeStartWaiter {
    fn new(gate: Arc<Mutex<YoutubeWorkerStartGate>>, track: JobTrack) -> Self {
        gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pending[Self::index(track)] += 1;
        Self { gate, track }
    }

    fn index(track: JobTrack) -> usize { usize::from(track == JobTrack::YoutubeRecurring) }

    fn try_start(&self, interval: u64) -> bool {
        let mut gate = self.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let preferred = gate.pacing.candidate_order()[0];
        if !gate.pacing.ready()
            || (self.track != preferred && gate.pending[Self::index(preferred)] > 0) {
            return false;
        }
        gate.pacing.record_interval(interval, self.track);
        true
    }

    fn wait(&self, paths: &AppPaths, job_id: &str) -> bool {
        // Config and cancellation reads never run under the pacing lock or writer admission.
        let interval = youtube_lane_start_interval_secs(paths, self.track, job_id);
        let runtime = job_track_runtime_state(paths);
        loop {
            if job_runner_shutdown_requested() || external_command_cancel_requested() {
                return false;
            }
            if self.try_start(interval) {
                let next = self.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pacing.next_eligible_at_ms;
                update_youtube_gate_runtime(&runtime, "waiting", next, Some("paced_after_youtube_start"));
                return true;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for YoutubeStartWaiter {
    fn drop(&mut self) {
        let mut gate = self.gate.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        gate.pending[Self::index(self.track)] = gate.pending[Self::index(self.track)].saturating_sub(1);
    }
}

// Select sparse attempt-bound grants and the ordered IDs before retrieving payloads.
const PAUSED_SELECTED_QUEUE_SQL: &str = "SELECT j.id,j.type,j.params_json FROM (
    SELECT j.rowid,s.ordinal,j.created_at_ms,j.id FROM job_selected_download s CROSS JOIN job j
      ON j.id=s.job_id AND j.attempt_no=s.attempt_no
    WHERE j.status='queued' AND j.track=?1 AND (?2 IS NULL OR j.type=?2)
      AND COALESCE(j.media_retry_not_before_ms,0)<=CAST(strftime('%s','now') AS INTEGER)*1000
    ORDER BY s.ordinal,j.created_at_ms,j.id LIMIT ?3
  ) AS selected CROSS JOIN job j ON j.rowid=selected.rowid
  ORDER BY selected.ordinal,selected.created_at_ms,selected.id";

const BACKGROUND_REFRESH_QUEUE_SQL: &str = "SELECT j.id,j.type,j.params_json FROM (SELECT * FROM (\
             SELECT j.rowid AS selected_rowid,j.id,j.created_at_ms, \
                    MIN(j.created_at_ms) OVER (\
                      PARTITION BY COALESCE(NULLIF(j.batch_id, ''), j.id)\
                    ) AS cohort_created_at_ms, \
                    CASE WHEN INSTR(LOWER(COALESCE(s.source_url, '')), '/playlist') > 0 \
                           OR INSTR(LOWER(COALESCE(s.source_url, '')), 'list=') > 0 \
                         THEN 1 ELSE 0 END AS source_priority \
             FROM job j \
             LEFT JOIN youtube_subscription s \
               ON s.id = CASE WHEN json_valid(j.params_json) THEN json_extract(j.params_json, '$.subscription_id') END \
             WHERE j.status=?1 AND j.track=?2 AND j.type=?3 \
               AND COALESCE(s.source_status, 'normal') <> 'deleted'\
             ) queued_refreshes \
             WHERE NOT EXISTS(SELECT 1 FROM meta mi WHERE mi.key='youtube_refresh_v1:intent:'||queued_refreshes.id AND CASE WHEN json_valid(mi.value) THEN json_extract(mi.value,'$.manual') ELSE 1 END=1) \
             ORDER BY cohort_created_at_ms ASC, source_priority ASC, created_at_ms ASC, id ASC \
             LIMIT ?4 OFFSET ?5\
             ) AS selected CROSS JOIN job j ON j.rowid=selected.selected_rowid \
             ORDER BY selected.cohort_created_at_ms ASC,selected.source_priority ASC,selected.created_at_ms ASC,selected.id ASC";

const ORDERED_SUBSCRIPTION_DOWNLOAD_SQL: &str = "SELECT j.id,j.type,j.params_json,selected.cohort,selected.ordinal,selected.created_at_ms FROM (
    SELECT candidate.rowid AS selected_rowid,
      COALESCE(CASE WHEN json_valid(candidate.params_json) THEN CAST(json_extract(candidate.params_json,'$.subscription_batch_created_at_ms') AS INTEGER) END,candidate.created_at_ms) AS cohort,
      COALESCE(CASE WHEN json_valid(candidate.params_json) THEN CAST(json_extract(candidate.params_json,'$.subscription_order') AS INTEGER) END,0) AS ordinal,
      candidate.created_at_ms,candidate.id
    FROM job candidate INDEXED BY idx_job_subscription_publication_order
    WHERE candidate.track IN ('youtube_recurring','instagram_recurring','tiktok_recurring') AND candidate.track=?2 AND candidate.status='queued' AND candidate.type='download_direct_url'
      AND COALESCE(candidate.media_retry_not_before_ms,0)<=CAST(strftime('%s','now') AS INTEGER)*1000
      AND (COALESCE(candidate.error,'') NOT LIKE '[destination-wait:%' OR CAST(substr(candidate.error,19,instr(candidate.error,']')-19) AS INTEGER)<=CAST(strftime('%s','now') AS INTEGER)*1000)
      AND NOT EXISTS (SELECT 1 FROM job parent WHERE parent.id=candidate.batch_id
        AND parent.type IN ('youtube_subscription_refresh_v1','instagram_subscription_refresh_v1','tiktok_subscription_refresh_v1') AND parent.status<>'succeeded')
    ORDER BY cohort,ordinal,candidate.created_at_ms,candidate.id LIMIT ?1
  ) selected CROSS JOIN job j ON j.rowid=selected.selected_rowid
  ORDER BY selected.cohort,selected.ordinal,selected.created_at_ms,selected.id";

#[derive(Debug, Clone, PartialEq, Eq)]
enum DispatchClaimOutcome {
    Claimed {
        job_type: String,
        params_json: String,
        attempt_no: u32,
    },
    SkippedPresent,
    SkippedActive,
    SkippedOperatorDeleted,
    DeferredStorage,
    DeferredRetry,
    DeferredChanged,
    NotQueued,
}

#[derive(Debug, Clone)]
struct JobCausalEnvelope {
    incident_id: Option<String>,
    span_id: String,
    claimed_attempt_no: Option<u32>,
}

impl JobCausalEnvelope {
    fn for_job_start(paths: &AppPaths) -> Self {
        let now = now_ms();
        let incident_id = paths
            .effective_diagnostics_trace_dir()
            .ok()
            .map(|dir| dir.join("capture_state.json"))
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|state| {
                let eligible = state.get("mode").and_then(|value| value.as_str())
                    == Some("incident")
                    || state.get("armed_trigger").and_then(|value| value.as_str())
                        == Some("job_start");
                let unexpired = state
                    .get("expires_at_ms")
                    .and_then(|value| value.as_i64())
                    .is_none_or(|expires| expires > now);
                (eligible && unexpired)
                    .then(|| {
                        state
                            .get("incident_id")
                            .and_then(|value| value.as_str())
                            .map(str::to_string)
                    })
                    .flatten()
            });
        Self {
            incident_id,
            span_id: format!("job-span-{}", Uuid::new_v4().simple()),
            claimed_attempt_no: None,
        }
    }

    fn details(&self) -> serde_json::Value {
        serde_json::json!({
            "incident_id": self.incident_id,
            "span_id": self.span_id,
        })
    }
}

static JOB_CAUSAL_ENVELOPES: OnceLock<Mutex<HashMap<String, JobCausalEnvelope>>> = OnceLock::new();

fn job_causal_envelopes() -> &'static Mutex<HashMap<String, JobCausalEnvelope>> {
    JOB_CAUSAL_ENVELOPES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn job_incident_id(job_id: &str) -> Option<String> {
    job_causal_envelopes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(job_id)
        .and_then(|envelope| envelope.incident_id.clone())
}

struct JobCausalEnvelopeGuard {
    job_id: String,
}

impl JobCausalEnvelopeGuard {
    fn new(job_id: String) -> Self {
        Self { job_id }
    }
}

impl Drop for JobCausalEnvelopeGuard {
    fn drop(&mut self) {
        job_causal_envelopes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.job_id);
    }
}

fn instagram_profile_username(source_url: &str) -> Result<String> {
    let parsed = Url::parse(source_url)
        .map_err(|_| EngineError::InstallFailed("invalid Instagram profile URL".to_string()))?;
    parsed
        .path_segments()
        .and_then(|segments| segments.filter(|segment| !segment.is_empty()).next())
        .filter(|segment| !matches!(*segment, "p" | "reel" | "reels" | "stories" | "tv"))
        .map(str::to_string)
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "Instagram recurring refresh requires a profile URL".to_string(),
            )
        })
}

fn direct_download_identity_url_from_params_json(params_json: &str) -> Option<String> {
    let parsed: serde_json::Value = serde_json::from_str(params_json).ok()?;
    parsed
        .get("canonical_source_url")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| direct_download_url_from_params_json(params_json))
}

fn instagram_asset_source_url(
    source_url: &str,
    asset_index: usize,
    asset_count: usize,
) -> Result<String> {
    if asset_count <= 1 {
        return normalize_direct_url(source_url);
    }
    let mut parsed = Url::parse(source_url).map_err(|_| {
        EngineError::InstallFailed("invalid Instagram asset source URL".to_string())
    })?;
    parsed
        .query_pairs_mut()
        .append_pair("vv_asset", &asset_index.to_string());
    Ok(parsed.to_string())
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct InstagramProfileEnumeration {
    provider_version: String,
    pub(crate) profile: InstagramEnumeratedProfile,
    pub(crate) items: Vec<InstagramEnumeratedItem>,
    #[serde(default)]
    capability_errors: HashMap<String, String>,
    #[serde(default)]
    source_complete: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct InstagramEnumeratedProfile {
    id: String,
    pub(crate) username: String,
    full_name: Option<String>,
    source_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct InstagramEnumeratedItem {
    media_id: String,
    kind: String,
    pub(crate) source_url: String,
    title: Option<String>,
    description: Option<String>,
    creator_id: String,
    creator_name: String,
    published_at_ms: Option<i64>,
    thumbnail_url: Option<String>,
    #[serde(default)]
    assets: Vec<InstagramEnumeratedAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct InstagramEnumeratedAsset {
    asset_index: usize,
    media_kind: String,
    download_url: String,
}

#[derive(Debug, Clone)]
struct InstagramRefreshOutcome {
    enumerated: usize,
    queued: usize,
    canonical_profile_id: String,
    cursor_json: String,
    capability_warning: Option<String>,
}

#[derive(Debug, Clone)]
struct ProviderFailureDisposition {
    class: &'static str,
    hold_reason: Option<&'static str>,
    retry_delay_ms: Option<i64>,
}

fn classify_provider_failure(
    service: &str,
    error: &str,
    consecutive_failures: i64,
) -> ProviderFailureDisposition {
    let text = error.to_ascii_lowercase();
    let contains_any = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    let instagram_login_required = service == "instagram"
        && contains_any(&["loginrequiredexception", "login required", "login_required"]);
    if !instagram_login_required
        && (error.contains("Source incomplete") || error.contains("Publication dates unresolved"))
    {
        return ProviderFailureDisposition { class: "index_incomplete", hold_reason: Some("Source indexing is incomplete or publication dates are unresolved; inspect indexing details before retrying"), retry_delay_ms: None };
    }
    if service == "instagram" {
        if contains_any(&["challenge", "checkpoint", "consent_required"]) {
            return ProviderFailureDisposition {
                class: "challenge_checkpoint",
                hold_reason: Some(
                    "Instagram requires challenge/checkpoint recovery in the configured session",
                ),
                retry_delay_ms: None,
            };
        }
        if instagram_login_required || contains_any(&[
            "session expired",
            "cookie",
            "http 401",
            "unauthorized",
        ]) {
            return ProviderFailureDisposition {
                class: "authentication",
                hold_reason: Some("Instagram authentication must be reconnected in Options"),
                retry_delay_ms: None,
            };
        }
        if contains_any(&[
            "429",
            "please wait",
            "rate limit",
            "too many requests",
            "temporarily blocked",
        ]) {
            return ProviderFailureDisposition {
                class: "rate_limit",
                hold_reason: None,
                retry_delay_ms: Some(60 * 60_000),
            };
        }
    } else if service == "tiktok" {
        if contains_any(&[
            "private account",
            "private profile",
            "this account is private",
        ]) {
            return ProviderFailureDisposition {
                class: "private_content",
                hold_reason: Some(
                    "TikTok profile is private; configure an accepted browser session",
                ),
                retry_delay_ms: None,
            };
        }
        if contains_any(&[
            "login required",
            "is requiring login",
            "log in for access",
            "log into an account that has access",
            "session expired",
            "cookie",
            "sign in",
            "http 401",
            "unauthorized",
        ]) {
            return ProviderFailureDisposition {
                class: "session",
                hold_reason: Some("TikTok session must be reconnected on the subscription"),
                retry_delay_ms: None,
            };
        }
        if contains_any(&[
            "device_id",
            "app_info",
            "api_hostname",
            "api host",
            "device/app",
            "invalid api",
        ]) {
            return ProviderFailureDisposition {
                class: "device_app_api",
                hold_reason: Some("TikTok provider API/device configuration requires remediation"),
                retry_delay_ms: None,
            };
        }
        if contains_any(&[
            "429",
            "rate limit",
            "too many requests",
            "ip block",
            "blocked your ip",
        ]) {
            return ProviderFailureDisposition {
                class: "ip_rate_block",
                hold_reason: None,
                retry_delay_ms: Some(60 * 60_000),
            };
        }
    }
    if contains_any(&[
        "no space",
        "disk full",
        "access denied",
        "permission denied",
        "failed writing",
        "storage",
    ]) {
        return ProviderFailureDisposition {
            class: "storage",
            hold_reason: Some("Archive storage requires operator remediation"),
            retry_delay_ms: None,
        };
    }
    if contains_any(&[
        "timed out",
        "timeout",
        "dns",
        "connection reset",
        "connection refused",
        "network",
        "http 500",
        "http 502",
        "http 503",
        "http 504",
    ]) {
        return ProviderFailureDisposition {
            class: "network",
            hold_reason: None,
            retry_delay_ms: Some(15 * 60_000),
        };
    }
    if contains_any(&[
        "not found",
        "unavailable",
        "deleted",
        "does not exist",
        "unsupported url",
    ]) {
        return ProviderFailureDisposition {
            class: "content_unavailable",
            hold_reason: Some("Provider content/profile is unavailable or deleted"),
            retry_delay_ms: None,
        };
    }
    if contains_any(&[
        "external tool missing",
        "provider is not installed",
        "python",
        "yt-dlp executable",
        "version drift",
    ]) {
        return ProviderFailureDisposition {
            class: "local_tool",
            hold_reason: Some("Bundled provider runtime requires repair"),
            retry_delay_ms: None,
        };
    }
    if contains_any(&[
        "unable to extract",
        "extractor",
        "graphql",
        "invalid structured output",
        "no structured output",
    ]) {
        return ProviderFailureDisposition {
            class: "extractor_regression",
            hold_reason: (consecutive_failures >= 3).then_some(
                "Provider extractor failed repeatedly; update or repair the provider runtime",
            ),
            retry_delay_ms: (consecutive_failures < 3).then_some(30 * 60_000),
        };
    }
    ProviderFailureDisposition {
        class: "unknown",
        hold_reason: (consecutive_failures >= 3)
            .then_some("Provider refresh failed repeatedly; inspect Diagnostics before retrying"),
        retry_delay_ms: (consecutive_failures < 3).then_some(15 * 60_000),
    }
}

pub(crate) fn trial_provider_failure(
    service: &str,
    error: &str,
    failures: i64,
) -> (&'static str, Option<i64>, Option<&'static str>) {
    let disposition = classify_provider_failure(service, error, failures);
    (disposition.class, disposition.retry_delay_ms, disposition.hold_reason)
}

fn provider_failure_message_hash(error: &str) -> String {
    hex::encode(Sha256::digest(error.trim().as_bytes()))
}

#[derive(Debug, Clone)]
pub(crate) struct TiktokEmbedVideoTarget {
    pub(crate) target: DownloadTarget,
    media_id: String,
    title: Option<String>,
    uploader_id: Option<String>,
    uploader_name: Option<String>,
    thumbnail_url: Option<String>,
    published_at_ms: Option<i64>,
}

impl TiktokEmbedVideoTarget {
    fn metadata_observation(
        &self,
        source_job_id: Option<&str>,
        source_subscription_id: Option<&str>,
        source_operation: &str,
    ) -> provider_metadata::ProviderMetadataObservation {
        provider_metadata::ProviderMetadataObservation {
            service: "tiktok".to_string(),
            media_id: format!("video:{}", self.media_id),
            raw_title: self.title.clone(),
            uploader_id: self.uploader_id.clone(),
            uploader_name: self.uploader_name.clone(),
            canonical_url: self.target.canonical_source_url.clone(),
            source_url: self.target.canonical_source_url.clone(),
            published_at_ms: self.published_at_ms,
            thumbnail_url: self.thumbnail_url.clone(),
            provider_name: "tiktok-embed".to_string(),
            provider_version: Some("v2".to_string()),
            capability_epoch: 1,
            quality: provider_metadata::ProviderMetadataQuality::RemoteCanonical,
            source_operation: source_operation.to_string(),
            source_job_id: source_job_id.map(str::to_string),
            source_subscription_id: source_subscription_id.map(str::to_string),
            observed_at_ms: now_ms(),
        }
    }
}

fn tiktok_video_id_from_url(source_url: &str) -> Option<String> {
    let parsed = Url::parse(source_url).ok()?;
    let segments = parsed.path_segments()?.collect::<Vec<_>>();
    let index = segments.iter().position(|segment| *segment == "video")?;
    let id = segments.get(index + 1)?.trim();
    (!id.is_empty() && id.chars().all(|character| character.is_ascii_digit()))
        .then(|| id.to_string())
}

pub(crate) fn resolve_tiktok_embed_video_target(
    source_url: &str,
    auth_cookie: Option<&str>,
) -> Result<TiktokEmbedVideoTarget> {
    let canonical_source_url = normalize_direct_url(source_url)?;
    let media_id = tiktok_video_id_from_url(&canonical_source_url)
        .ok_or_else(|| EngineError::InstallFailed("invalid TikTok video URL".to_string()))?;
    let embed_url = format!("https://www.tiktok.com/embed/v2/{media_id}");
    let agent = build_http_agent(45);
    let mut response = call_get_with_cookie(&agent, &embed_url, auth_cookie).map_err(|error| {
        EngineError::InstallFailed(format!("TikTok embed request failed: {error}"))
    })?;
    let status = response.status().as_u16();
    if status >= 400 {
        return Err(EngineError::InstallFailed(format!(
            "TikTok embed request returned HTTP {status}"
        )));
    }
    let mut html = String::new();
    response
        .body_mut()
        .as_reader()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut html)?;
    let marker = "<script id=\"__FRONTITY_CONNECT_STATE__\" type=\"application/json\">";
    let start = html
        .find(marker)
        .map(|index| index + marker.len())
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "TikTok embed response omitted its structured state".to_string(),
            )
        })?;
    let end = html[start..]
        .find("</script>")
        .map(|index| start + index)
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "TikTok embed response returned incomplete structured state".to_string(),
            )
        })?;
    let state: serde_json::Value = serde_json::from_str(&html[start..end]).map_err(|error| {
        EngineError::InstallFailed(format!("TikTok embed state was invalid JSON: {error}"))
    })?;
    let route = state
        .pointer("/source/data")
        .and_then(serde_json::Value::as_object)
        .and_then(|routes| {
            routes.values().find(|value| {
                value
                    .pointer("/videoData/itemInfos/id")
                    .and_then(serde_json::Value::as_str)
                    == Some(media_id.as_str())
            })
        })
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "TikTok embed response did not contain the requested video".to_string(),
            )
        })?;
    let item = route.pointer("/videoData/itemInfos").ok_or_else(|| {
        EngineError::InstallFailed("TikTok embed video metadata was missing".to_string())
    })?;
    let direct_url = item
        .pointer("/video/urls/0")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "TikTok embed video returned no downloadable media URL".to_string(),
            )
        })?
        .to_string();
    let author = route.pointer("/videoData/authorInfos");
    Ok(TiktokEmbedVideoTarget {
        target: DownloadTarget {
            url: direct_url,
            provider: DOWNLOAD_PROVIDER_DIRECT_HTTP,
            canonical_source_url: Some(canonical_source_url),
        },
        media_id,
        title: item
            .get("text")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        uploader_id: author
            .and_then(|value| value.get("uniqueId").or_else(|| value.get("id")))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        uploader_name: author
            .and_then(|value| value.get("nickName").or_else(|| value.get("uniqueId")))
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        thumbnail_url: item
            .pointer("/covers/0")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        published_at_ms: item
            .get("createTime")
            .and_then(|value| {
                value
                    .as_str()
                    .and_then(|raw| raw.parse::<i64>().ok())
                    .or_else(|| value.as_i64())
            })
            .map(|seconds| seconds.saturating_mul(1000)),
    })
}

#[derive(Debug)]
struct PublishedSubtitleTrack {
    track_id: String,
    version: i64,
    json_path: PathBuf,
}

pub(crate) fn write_localization_export_archive(
    item: &library::LibraryItem,
    files: &[(PathBuf, String)],
    jobs_json: Vec<serde_json::Value>,
    archive: &Path,
    canceled: &impl Fn() -> bool,
) -> Result<()> {
    #[derive(Debug, Clone, Serialize)]
    struct ExportEntry {
        zip_path: String,
        src_path: String,
        bytes: u64,
    }

    #[derive(Debug, Clone, Serialize)]
    struct ExportProvenance {
        schema_version: u32,
        generated_at_ms: i64,
        engine_version: String,
        item_id: String,
        item_title: String,
        source_type: String,
        source_uri: String,
        media_path: String,
        included: Vec<ExportEntry>,
        jobs: Vec<serde_json::Value>,
    }

    let file = std::fs::File::create(archive)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);

    let mut included = Vec::new();
    let mut buffer = vec![0; 64 * 1024];
    for (src, zip_path) in files {
        crate::surreal_desktop_asr::check_canceled(canceled)?;
        if !src.exists() {
            continue;
        }
        let bytes = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
        let zip_path = zip_path.replace('\\', "/");
        zip.start_file(&zip_path, options).map_err(|e| {
            EngineError::InstallFailed(format!("zip start file failed ({zip_path}): {e}"))
        })?;
        let mut f = std::fs::File::open(src)?;
        loop {
            crate::surreal_desktop_asr::check_canceled(canceled)?;
            let read = std::io::Read::read(&mut f, &mut buffer)?;
            if read == 0 {
                break;
            }
            zip.write_all(&buffer[..read])?;
        }
        included.push(ExportEntry {
            zip_path,
            src_path: src.to_string_lossy().to_string(),
            bytes,
        });
    }

    let provenance = ExportProvenance {
        schema_version: 1,
        generated_at_ms: now_ms(),
        engine_version: crate::diagnostics::engine_version().to_string(),
        item_id: item.id.clone(),
        item_title: item.title.clone(),
        source_type: item.source_type.clone(),
        source_uri: item.source_uri.clone(),
        media_path: item.media_path.clone(),
        included,
        jobs: jobs_json,
    };
    let prov_json = serde_json::to_string_pretty(&provenance)?;
    zip.start_file("provenance/manifest.json", options)
        .map_err(|e| {
            EngineError::InstallFailed(format!(
                "zip start file failed (provenance/manifest.json): {e}"
            ))
        })?;
    zip.write_all(prov_json.as_bytes())?;
    zip.write_all(b"\n")?;

    zip.finish()
        .map_err(|e| EngineError::InstallFailed(format!("zip finish failed: {e}")))?;
    Ok(())
}

/// WP-0322 B1: true when `message` is a transient app-busy/database-contention error rather
/// than a real job failure. Matched substrings mirror the ones the database runtime actually
/// produces (`DatabaseRuntime` errors surface as `writer_admission_timeout`/
/// `read_admission_timeout`; SQLite itself can also report `database is locked`).
pub(crate) fn is_app_busy_error(message: &str) -> bool {
    message.contains("writer_admission_timeout")
        || message.contains("read_admission_timeout")
        || message.contains("maintenance_unavailable")
        || message.contains("maintenance_backlog_limit")
        || message.contains("database is locked")
}

/// WP-0325: true when a download's destination folder did not answer within the bounded write
/// probe (`root_rebind::DESTINATION_NOT_RESPONDING`); transient storage unavailability, not a
/// real job failure.
pub(crate) fn is_destination_unreachable_error(message: &str) -> bool {
    message.strip_prefix("model/tool install failed: ")
        .and_then(|reason| reason.strip_prefix(root_rebind::DESTINATION_NOT_RESPONDING))
        .is_some_and(|reason| reason.starts_with(':'))
}

fn resolve_download_target_alias(paths: &AppPaths, input: &Path) -> Result<PathBuf> {
    match root_rebind::resolve_active_alias_path(paths, input, true) {
        Err(error) if error.to_string().contains("verified root alias target is currently unavailable") => {
            let aliases = root_rebind::load_root_aliases(paths)?;
            let mapped = root_rebind::resolve_alias_path(&aliases.aliases, &input.to_string_lossy())?
                .map(PathBuf::from).unwrap_or_else(|| input.to_path_buf());
            if matches!(crate::paths::probe_path_bounded(&mapped, Duration::from_secs(3)),
                crate::paths::BoundedPathKind::Missing | crate::paths::BoundedPathKind::Unreachable) {
                Err(EngineError::InstallFailed(format!("{}: {}", root_rebind::DESTINATION_NOT_RESPONDING, mapped.display())))
            } else { Err(error) }
        }
        result => result,
    }
}

pub(crate) fn destination_wait_pending(error: Option<&str>, now: i64) -> bool {
    error.and_then(|error| error.strip_prefix("[destination-wait:"))
        .and_then(|error| error.split_once(']'))
        .and_then(|(timestamp, _)| timestamp.parse::<i64>().ok())
        .is_some_and(|timestamp| timestamp > now)
}

/// WP-0322 B1: bounded number of silent app-busy requeues before the job is recorded as a real
/// (`app busy: ...`) failure.
const APP_BUSY_MAX_ATTEMPTS: i64 = 5;
/// WP-0322 B1: short delay before an app-busy-requeued job becomes eligible for dispatch again,
/// so it does not immediately re-contend with whatever is currently holding the writer/reader
/// lane. Sleeping happens on this job's own dedicated worker thread, never the runner loop.
const APP_BUSY_REQUEUE_DELAY_SECS: u64 = 15;

const MEDIA_RETRY_DELAYS_MS: [i64; 2] = [30_000, 120_000];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MediaRetryDisposition {
    Requeued,
    Exhausted,
    Ineligible,
    Stale,
}

fn handle_subscription_refresh_error(
    paths: &AppPaths,
    job_id: &str,
    error: EngineError,
    bookkeeping: impl FnOnce(EngineError) -> Result<()>,
) -> Result<()> {
    if preserve_shutdown_interrupted_download(paths, job_id, &error) { return Ok(()); }
    bookkeeping(error)
}

fn preserve_shutdown_interrupted_download(paths: &AppPaths, job_id: &str, error: &EngineError) -> bool {
    if !matches!(error, EngineError::JobInterruptedByShutdown) {
        return false;
    }
    // Keep the original running row for the existing canonical startup recovery. Do not
    // publish a provider failure or manufacture a replacement attempt during shutdown.
    let _ = log_line(paths, job_id, "info", "job_shutdown_interrupted", serde_json::json!({
        "recovery": "original_running_job_on_startup"
    }));
    append_engine_diagnostics_trace_row_best_effort(paths, "job_shutdown_interrupted", "info",
        serde_json::json!({"job_id":job_id,"recovery":"original_running_job_on_startup"}));
    true
}

fn direct_download_cancellation_error(shutdown_requested: bool) -> EngineError {
    if shutdown_requested {
        EngineError::JobInterruptedByShutdown
    } else {
        EngineError::InstallFailed("job canceled".to_string())
    }
}

pub(crate) fn direct_download_fallback_error(url: &str, direct_error: EngineError, fallback_error: EngineError) -> EngineError {
    if matches!(fallback_error, EngineError::JobInterruptedByShutdown) {
        return fallback_error;
    }
    EngineError::InstallFailed(format!(
        "direct download failed for {} ({direct_error}); yt-dlp fallback failed ({fallback_error})",
        redact_url_for_log(url)
    ))
}

fn direct_download_child_error(error: EngineError, shutdown_requested: bool) -> EngineError {
    if shutdown_requested && matches!(&error, EngineError::ExternalToolFailed { tool, code: None, stderr }
        if matches!(tool.as_str(), "ffmpeg" | "ffprobe") && stderr == &format!("{tool} canceled")) {
        EngineError::JobInterruptedByShutdown
    } else {
        error
    }
}

pub(crate) fn configured_global_job_limit(value: Option<&str>) -> usize {
    value.and_then(|value| value.trim().parse::<usize>().ok())
        .map(|limit| limit.clamp(1, MAX_MAX_CONCURRENT_JOBS))
        .unwrap_or(DEFAULT_MAX_CONCURRENT_JOBS)
}

pub(crate) fn configured_job_track_limit(track: JobTrack, value: Option<&str>) -> usize {
    value.and_then(|value| value.trim().parse::<usize>().ok())
        .map(|value| value.clamp(1, MAX_MAX_CONCURRENT_JOBS))
        .unwrap_or_else(|| track.default_limit())
}

pub(crate) fn add_job_track_status_total(totals: &mut JobTrackStatusTotals, status: &str, count: u64) {
    totals.total = totals.total.saturating_add(count);
    match status {
        "queued" => totals.queued = totals.queued.saturating_add(count),
        "running" => totals.running = totals.running.saturating_add(count),
        "succeeded" => totals.succeeded = totals.succeeded.saturating_add(count),
        "failed" => totals.failed = totals.failed.saturating_add(count),
        "canceled" => totals.canceled = totals.canceled.saturating_add(count),
        // Preserve total truth even if an old/corrupt row contains a status outside the current
        // enum. There is no rendered-row inference or silent data loss in this aggregate.
        _ => {}
    }
}

// WP-0257 (#3/#4), simplified WP-0321 S4: operator-tunable recurring/enumeration pacing
// (Options -> Anti-bot pacing). YouTube download pacing now lives entirely in the per-lane
// `ProviderTransferSettings` (config.rs); this struct only covers subscription enumeration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AntiBotPacingSettings {
    pub recurring_min_interval_secs: u64,
    pub recurring_jitter_secs: u64,
    pub update_all_batch_size: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeProtectionStatus {
    pub automatic_protection_enabled: bool,
    pub runtime_capabilities: youtube_protection::DownloaderRuntimeCapabilities,
    pub state: youtube_protection::DownloaderPolicySnapshot,
    pub baseline: youtube_protection::DownloaderBaselinePolicy,
    pub effective: youtube_protection::DownloaderEffectivePolicy,
}

#[derive(Debug, Clone, Serialize)]
pub struct YoutubeProtectionSnapshotProjection {
    pub download: YoutubeProtectionStatus,
    pub enumeration: YoutubeProtectionStatus,
    pub download_history: youtube_protection::DownloaderPolicyHistory,
    pub enumeration_history: youtube_protection::DownloaderPolicyHistory,
    pub verified_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YoutubeProtectionHistoryExportReceipt {
    pub path: String,
    pub operation: String,
    pub outcomes_exported: usize,
    pub transitions_exported: usize,
    pub raw_total: u64,
    pub transition_total: u64,
    pub full_export: bool,
}

fn current_youtube_protection_auth_fingerprint(paths: &AppPaths) -> Result<String> {
    Ok(youtube_auth_material_key(paths, None, false, None)?
        .unwrap_or_else(|| youtube_protection::ANONYMOUS_AUTH_FINGERPRINT.to_string()))
}

fn bounded_runtime_jitter(max_inclusive: u64, salt: &str) -> u64 {
    if max_inclusive == 0 {
        return 0;
    }
    let mut hasher = Sha256::new();
    hasher.update(now_ms().to_le_bytes());
    hasher.update(salt.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(bytes) % max_inclusive.saturating_add(1)
}

/// WP-0321 S4: spaces the next YouTube start by a random value in `base..=base+jitter` of the
/// lane that just started (replaces the old aggregate-mode start interval).
pub(crate) fn youtube_lane_start_interval_secs(paths: &AppPaths, track: JobTrack, salt: &str) -> u64 {
    let lane = config::load_provider_transfer_settings(paths)
        .ok()
        .and_then(|settings| settings.policy_for_track(track.as_str()).cloned());
    let (base, jitter) = lane
        .map(|policy| (policy.sleep_interval_secs as u64, policy.sleep_jitter_secs as u64))
        .unwrap_or((0, 0));
    base.saturating_add(bounded_runtime_jitter(jitter, salt))
}

/// Per-lane transfer profile for one direct-download execution.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DirectDownloadProfile {
    sleep_interval_secs: u32,
    sleep_jitter_secs: u32,
    concurrent_fragments: u32,
    sleep_requests_secs: u32,
    limit_rate: Option<String>,
}

/// WP-0321 S4: the operator's saved `youtube_single` / `youtube_recurring` lane policy for this
/// job's track is authoritative for every YouTube download (no floor merge with the download
/// preset's pacing fields). Non-YouTube sites keep using their requested preset values verbatim.
fn effective_direct_download_profile(
    paths: &AppPaths,
    url: &str,
    track: JobTrack,
    requested_sleep_interval: u32,
    requested_concurrent_fragments: u32,
    requested_sleep_requests: u32,
    requested_limit_rate: Option<String>,
) -> DirectDownloadProfile {
    if !is_youtube_url(url) {
        return DirectDownloadProfile {
            sleep_interval_secs: requested_sleep_interval,
            sleep_jitter_secs: 0,
            concurrent_fragments: requested_concurrent_fragments,
            sleep_requests_secs: requested_sleep_requests,
            limit_rate: requested_limit_rate,
        };
    }
    let lane_policy = config::load_provider_transfer_settings(paths)
        .ok()
        .and_then(|settings| settings.policy_for_track(track.as_str()).cloned());
    match lane_policy {
        Some(policy) => DirectDownloadProfile {
            sleep_interval_secs: policy.sleep_interval_secs,
            sleep_jitter_secs: policy.sleep_jitter_secs,
            concurrent_fragments: policy.concurrent_fragments.max(1),
            sleep_requests_secs: policy.sleep_requests_secs,
            limit_rate: policy.limit_rate,
        },
        // No configured lane for this track (should not happen for a YouTube URL): keep the
        // historical single-fragment safety floor rather than trusting an unfloored preset.
        None => DirectDownloadProfile {
            sleep_interval_secs: requested_sleep_interval,
            sleep_jitter_secs: 0,
            concurrent_fragments: 1,
            sleep_requests_secs: requested_sleep_requests,
            limit_rate: requested_limit_rate,
        },
    }
}

/// Resolve the adaptive shared-start floor from the same canonical auth identity and saved
/// downloader baseline that the worker will use. This runs before spawning the worker so the
/// existing cross-track gate closes for the effective interval instead of allowing a burst while
/// each worker independently sleeps. Failures deliberately fall back to the saved gate interval;
/// the worker remains authoritative and will surface the underlying configuration/auth error.
#[derive(Debug, Clone)]
struct YoutubeSchedulerPolicy {
    effective: youtube_protection::DownloaderEffectivePolicy,
    next_eligible_probe_at_ms: Option<i64>,
    operation: &'static str,
    auth_fingerprint: String,
    runtime_epoch: String,
}

fn youtube_scheduler_auth_fingerprint(
    paths: &AppPaths,
    job_id: &str,
    params: &DownloadDirectUrlParams,
) -> Result<String> {
    let cookie = resolve_youtube_auth_cookie_for_job(paths, job_id, params.auth_cookie.clone())?;
    let browser = effective_youtube_browser_source(
        paths,
        cookie.is_some(),
        params.use_browser_cookies,
        params.browser_cookie_source.as_deref(),
    )?;
    Ok(youtube_auth_material_key(
        paths,
        cookie.as_deref(),
        browser.is_some() && cookie.is_none(),
        browser.as_deref(),
    )?
    .unwrap_or_else(|| youtube_protection::ANONYMOUS_AUTH_FINGERPRINT.to_string()))
}

pub(crate) fn youtube_selected_auth_fingerprint(
    paths: &AppPaths,
    job_id: &str,
    params_json: &str,
) -> Result<Option<String>> {
    let params: DownloadDirectUrlParams = serde_json::from_str(params_json)?;
    let url = normalize_direct_url(&params.url)?;
    is_youtube_url(&url)
        .then(|| youtube_scheduler_auth_fingerprint(paths, job_id, &params))
        .transpose()
}

fn record_youtube_effective_command_receipt(
    paths: &AppPaths,
    job_id: &str,
    operation: &str,
    runtime_epoch: &str,
    effective: &youtube_protection::DownloaderEffectivePolicy,
) -> Result<()> {
    let details = serde_json::json!({
        "job_id": job_id,
        "operation": operation,
        "runtime_epoch": runtime_epoch,
        "mode": effective.mode.as_str(),
        "concurrent_fragments": effective.concurrent_fragments,
        "sleep_interval_secs": effective.sleep_interval_secs,
        "max_sleep_interval_secs": effective.max_sleep_interval_secs,
        "sleep_requests_secs": effective.sleep_requests_secs,
        "aggregate_start_interval_secs": effective.aggregate_start_interval_secs,
        "update_tranche_size": effective.update_tranche_size,
        "limit_rate": effective.limit_rate,
        "throttled_rate": effective.throttled_rate,
        "eligible": effective.eligible,
        "canary_only": effective.canary_only,
    });
    log_line(
        paths,
        job_id,
        "info",
        "youtube_effective_command_receipt",
        details.clone(),
    )?;
    append_engine_diagnostics_trace_row_best_effort(
        paths,
        "youtube_effective_command_receipt",
        "info",
        details,
    );
    Ok(())
}

// WP-0263: last-Instagram-enumeration-dispatch timestamp (ms). Gates how often a new Instagram
// profile enumeration is enqueued so Meta's stricter anti-bot never sees a burst — at most one
// profile refresh per `instagram_recurring_min_interval_secs`, one profile at a time.
const META_KEY_INSTAGRAM_LAST_ENUM_DISPATCH_MS: &str = "antibot_instagram_last_enum_dispatch_ms";

pub(crate) fn cleanup_output_targets_for_ui(
    targets: &[CleanupOutputDirTargetInternal],
) -> Vec<JobCleanupOutputTarget> {
    targets
        .iter()
        .map(|target| {
            let mut source_job_ids: Vec<String> = target.source_job_ids.iter().cloned().collect();
            source_job_ids.sort();
            JobCleanupOutputTarget {
                path: target.path.to_string_lossy().to_string(),
                source_job_ids,
            }
        })
        .collect()
}

pub(crate) fn remove_job_log_files_detailed(
    base_path: &Path,
    failures: &mut Vec<JobCleanupFailure>,
    failed_job_ids: &mut HashSet<String>,
    job_id: Option<&str>,
) -> usize {
    let mut removed = 0_usize;
    for path in std::iter::once(base_path.to_path_buf())
        .chain((1..=JOB_LOG_MAX_BACKUPS).map(|i| path_with_suffix(base_path, &format!(".{i}"))))
    {
        if !path.exists() {
            continue;
        }
        match std::fs::remove_file(&path) {
            Ok(_) => removed += 1,
            Err(err) => {
                failures.push(JobCleanupFailure {
                    scope: "job_log".to_string(),
                    path: path.to_string_lossy().to_string(),
                    message: err.to_string(),
                });
                if let Some(job_id) = job_id {
                    failed_job_ids.insert(job_id.to_string());
                }
            }
        }
    }
    removed
}

pub(crate) fn clear_dir_entries(dir: &Path) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }

    let mut removed = 0_usize;
    for entry in std::fs::read_dir(dir)? {
        let entry = match entry {
            Ok(v) => v,
            Err(_) => continue,
        };
        let path = entry.path();
        let outcome = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if outcome.is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

pub(crate) fn clear_dir_entries_detailed(
    dir: &Path,
    scope: &str,
    failures: &mut Vec<JobCleanupFailure>,
) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }

    let mut removed = 0_usize;
    for entry in std::fs::read_dir(dir)? {
        let entry = match entry {
            Ok(v) => v,
            Err(err) => {
                failures.push(JobCleanupFailure {
                    scope: scope.to_string(),
                    path: dir.to_string_lossy().to_string(),
                    message: err.to_string(),
                });
                continue;
            }
        };
        let path = entry.path();
        if remove_path_recursively(&path, scope, failures).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

fn remove_output_dir_targets(
    targets: &[CleanupOutputDirTargetInternal],
    scope: &str,
    failures: &mut Vec<JobCleanupFailure>,
    failed_job_ids: &mut HashSet<String>,
) -> usize {
    let mut removed = 0_usize;
    for target in targets {
        if !target.path.exists() {
            continue;
        }
        let meta = match std::fs::symlink_metadata(&target.path) {
            Ok(value) => value,
            Err(err) => {
                failures.push(JobCleanupFailure {
                    scope: scope.to_string(),
                    path: target.path.to_string_lossy().to_string(),
                    message: err.to_string(),
                });
                failed_job_ids.extend(target.source_job_ids.iter().cloned());
                continue;
            }
        };
        if !meta.is_dir() {
            failures.push(JobCleanupFailure {
                scope: scope.to_string(),
                path: target.path.to_string_lossy().to_string(),
                message: "expected an output directory but found a file".to_string(),
            });
            failed_job_ids.extend(target.source_job_ids.iter().cloned());
            continue;
        }
        if remove_path_recursively(&target.path, scope, failures).is_ok() {
            removed += 1;
        } else {
            failed_job_ids.extend(target.source_job_ids.iter().cloned());
        }
    }
    removed
}

pub(crate) fn remove_path_recursively(
    path: &Path,
    scope: &str,
    failures: &mut Vec<JobCleanupFailure>,
) -> std::io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(value) => value,
        Err(err) => {
            failures.push(JobCleanupFailure {
                scope: scope.to_string(),
                path: path.to_string_lossy().to_string(),
                message: err.to_string(),
            });
            return Err(err);
        }
    };

    let outcome = if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    if let Err(err) = outcome {
        failures.push(JobCleanupFailure {
            scope: scope.to_string(),
            path: path.to_string_lossy().to_string(),
            message: err.to_string(),
        });
        return Err(err);
    }
    Ok(())
}

pub(crate) fn count_job_log_files(base_path: &Path) -> usize {
    let mut count = 0_usize;
    if base_path.exists() {
        count += 1;
    }
    for i in 1..=JOB_LOG_MAX_BACKUPS {
        if path_with_suffix(base_path, &format!(".{i}")).exists() {
            count += 1;
        }
    }
    count
}

pub(crate) fn count_dir_entries(dir: &Path) -> Result<usize> {
    if !dir.exists() {
        return Ok(0);
    }

    let mut count = 0_usize;
    for entry in std::fs::read_dir(dir)? {
        if entry.is_ok() {
            count += 1;
        }
    }
    Ok(count)
}

pub(crate) fn collect_output_dir_targets(
    download_root: &Path,
    job_id: &str,
    job_type: &str,
    params_json: &str,
    out: &mut HashMap<PathBuf, CleanupOutputDirTargetInternal>,
) {
    if job_type != JobType::DownloadImageBatch.as_str() {
        return;
    }

    let Ok(params) = serde_json::from_str::<DownloadImageBatchParams>(params_json) else {
        return;
    };

    if let Some(raw_dir) = normalize_output_dir(params.output_dir) {
        let mut custom_dir = PathBuf::from(raw_dir);
        if !custom_dir.is_absolute() {
            if let Ok(cwd) = std::env::current_dir() {
                custom_dir = cwd.join(custom_dir);
            }
        }
        upsert_cleanup_output_target(out, custom_dir, CleanupOutputDirClass::External, job_id);
        return;
    }

    let subdir = params.output_subdir.trim();
    if subdir.is_empty() {
        return;
    }

    upsert_cleanup_output_target(
        out,
        download_root
            .join(DEFAULT_IMAGES_OUTPUT_SUBDIR)
            .join(subdir),
        CleanupOutputDirClass::Managed,
        job_id,
    );
    upsert_cleanup_output_target(
        out,
        download_root.join(subdir),
        CleanupOutputDirClass::Managed,
        job_id,
    );
}

fn upsert_cleanup_output_target(
    out: &mut HashMap<PathBuf, CleanupOutputDirTargetInternal>,
    path: PathBuf,
    class_name: CleanupOutputDirClass,
    job_id: &str,
) {
    use std::collections::hash_map::Entry;

    match out.entry(path.clone()) {
        Entry::Occupied(mut existing) => {
            existing.get_mut().source_job_ids.insert(job_id.to_string());
            if class_name == CleanupOutputDirClass::External {
                existing.get_mut().class_name = CleanupOutputDirClass::External;
            }
        }
        Entry::Vacant(vacant) => {
            let mut source_job_ids = HashSet::new();
            source_job_ids.insert(job_id.to_string());
            vacant.insert(CleanupOutputDirTargetInternal {
                path,
                class_name,
                source_job_ids,
            });
        }
    }
}

pub(crate) fn log_line(
    paths: &AppPaths,
    job_id: &str,
    level: &str,
    event: &str,
    data: serde_json::Value,
) -> Result<()> {
    crate::job_activity::note(paths, job_id, &event.replace('_', " "));
    let line = serde_json::json!({
        "ts_ms": now_ms(),
        "job_id": job_id,
        "level": level,
        "event": event,
        "data": data
    })
    .to_string();

    let path = paths.job_logs_dir().join(format!("{job_id}.jsonl"));
    std::fs::create_dir_all(paths.job_logs_dir())?;
    rotate_job_log_if_needed(&path)?;
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(format!("{line}\n").as_bytes())?;
    Ok(())
}

fn rotate_job_log_if_needed(path: &Path) -> Result<()> {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(_) => return Ok(()),
    };

    if len < JOB_LOG_ROTATE_BYTES {
        return Ok(());
    }

    rotate_file_backups(path, JOB_LOG_MAX_BACKUPS)?;
    Ok(())
}

fn rotate_file_backups(path: &Path, max_backups: usize) -> std::io::Result<()> {
    if max_backups == 0 {
        let _ = std::fs::remove_file(path);
        return Ok(());
    }

    for i in (1..=max_backups).rev() {
        let dst = path_with_suffix(path, &format!(".{i}"));
        let src = if i == 1 {
            path.to_path_buf()
        } else {
            path_with_suffix(path, &format!(".{}", i - 1))
        };

        if !src.exists() {
            continue;
        }

        if dst.exists() {
            let _ = std::fs::remove_file(&dst);
        }
        std::fs::rename(src, dst)?;
    }
    Ok(())
}

fn path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let file_name = match path.file_name() {
        Some(n) => n.to_string_lossy().to_string(),
        None => suffix.to_string(),
    };
    path.with_file_name(format!("{file_name}{suffix}"))
}

fn prune_job_logs(paths: &AppPaths) -> Result<()> {
    let dir = paths.job_logs_dir();
    if !dir.exists() {
        return Ok(());
    }

    let now = SystemTime::now();
    let cutoff = now
        .checked_sub(Duration::from_secs(JOB_LOG_MAX_AGE_DAYS * 24 * 60 * 60))
        .unwrap_or(SystemTime::UNIX_EPOCH);

    let mut candidates: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = match entry {
            Ok(v) => v,
            Err(_) => continue,
        };
        let meta = match entry.metadata() {
            Ok(v) => v,
            Err(_) => continue,
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let path = entry.path();
        let size = meta.len();

        if modified < cutoff {
            let _ = std::fs::remove_file(&path);
            continue;
        }

        candidates.push((path, modified, size));
    }

    candidates.sort_by_key(|(_, modified, _)| *modified);
    let mut total: u64 = candidates.iter().map(|(_, _, size)| *size).sum();
    for (path, _modified, size) in candidates {
        if total <= JOB_LOG_TOTAL_CAP_BYTES {
            break;
        }
        let _ = std::fs::remove_file(&path);
        total = total.saturating_sub(size);
    }

    Ok(())
}

fn normalize_direct_urls(inputs: Vec<String>) -> Result<Vec<String>> {
    let mut output: Vec<String> = Vec::new();
    for input in inputs {
        for part in input.split(|ch| matches!(ch, '\n' | '\r' | '\t' | ',' | ';' | ' ')) {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let normalized = normalize_direct_url(trimmed)?;
            if !output.iter().any(|existing| existing == &normalized) {
                output.push(normalized);
            }
        }
    }
    Ok(output)
}

pub(crate) fn normalize_auth_cookie(value: Option<String>) -> Result<Option<String>> {
    normalize_auth_cookie_input(value, true)
}

pub(crate) fn normalize_auth_cookie_inline(value: Option<String>) -> Result<Option<String>> {
    normalize_auth_cookie_input(value, false)
}

fn normalize_auth_cookie_input(value: Option<String>, allow_file: bool) -> Result<Option<String>> {
    let raw = value.unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    if let Some(from_json) = cookie_json_to_netscape(trimmed) {
        return Ok(Some(from_json));
    }

    if let Some(from_json) = cookie_json_to_header(trimmed) {
        return Ok(Some(from_json));
    }

    if let Some(from_netscape) = normalize_netscape_cookie_text(trimmed) {
        return Ok(Some(from_netscape));
    }

    let path = Path::new(trimmed);
    if allow_file && path.is_file() {
        let contents = std::fs::read_to_string(path)?;
        let normalized = normalize_auth_cookie(Some(contents))?;
        let normalized = normalized
            .ok_or_else(|| EngineError::InstallFailed("cookie file was empty".to_string()))?;
        return Ok(Some(normalized));
    }

    if looks_like_cookie_file_path(trimmed) {
        return Err(EngineError::InstallFailed(
            if allow_file { "cookie file path does not exist" }
            else { "session contents must be pasted or loaded from the isolated profile" }.to_string(),
        ));
    }

    if parse_cookie_header_pairs(trimmed).is_empty() {
        return Err(EngineError::InstallFailed(
            "session input must be a cookie header, browser-export JSON, Netscape cookie text, or an existing cookie-file path".to_string(),
        ));
    }

    Ok(Some(trimmed.to_string()))
}

pub fn normalize_youtube_auth_cookie_for_storage(value: Option<String>) -> Result<Option<String>> {
    normalize_youtube_auth_cookie_input(value, true)
}

pub fn normalize_copied_youtube_auth_cookie(paths: &AppPaths, value: Option<String>) -> Result<Option<String>> {
    let Some(input) = value else { return Ok(None); };
    let trimmed = input.trim();
    if !looks_like_cookie_file_path(trimmed) {
        return normalize_youtube_auth_cookie_input(Some(input), false);
    }
    let file = crate::surreal_desktop_localization::localization_profile_file(paths, trimmed)
        .map_err(|_| EngineError::InstallFailed("Choose a session file inside the isolated profile".into()))?;
    let contents = read_exact_saved_cookie_file(&file)?
        .ok_or_else(|| EngineError::InstallFailed("Choose a regular unlinked session file under 1 MiB".into()))?;
    normalize_youtube_auth_cookie_input(Some(contents), false)?
        .map(Some).ok_or_else(|| EngineError::InstallFailed("Cookie file was empty".into()))
}

#[cfg(test)]
#[test]
fn copied_youtube_session_reads_only_a_bounded_unlinked_file_from_its_profile() {
    let isolated = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let profile = isolated.path().canonicalize().unwrap();
    let paths = AppPaths::new(profile.clone());
    let session = profile.join("session.txt");
    let external = outside.path().join("session.txt");
    std::fs::write(&session, "SID=isolated_fixture").unwrap();
    std::fs::write(&external, "SID=external_fixture").unwrap();
    let input = |path: &Path| Some(path.to_string_lossy().into_owned());
    let copied = normalize_copied_youtube_auth_cookie(&paths, input(&session)).unwrap().unwrap();
    assert!(copied.contains("isolated_fixture"));
    assert!(normalize_copied_youtube_auth_cookie(&paths, input(&external)).is_err());
    let linked = profile.join("linked.txt");
    std::fs::hard_link(&external, &linked).unwrap();
    assert!(normalize_copied_youtube_auth_cookie(&paths, input(&linked)).is_err());
    std::fs::write(&session, external.to_string_lossy().as_bytes()).unwrap();
    assert!(normalize_copied_youtube_auth_cookie(&paths, input(&session)).is_err());
    std::fs::File::create(&session).unwrap().set_len(SAVED_COOKIE_FILE_LIMIT + 1).unwrap();
    assert!(normalize_copied_youtube_auth_cookie(&paths, input(&session)).is_err());
}

fn normalize_youtube_auth_cookie_input(value: Option<String>, allow_file: bool) -> Result<Option<String>> {
    let raw = value.unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }

    let path = Path::new(trimmed);
    if allow_file && path.is_file() {
        let contents = std::fs::read_to_string(path)?;
        let normalized = normalize_youtube_auth_cookie_for_storage(Some(contents))?;
        let normalized = normalized
            .ok_or_else(|| EngineError::InstallFailed("cookie file was empty".to_string()))?;
        return Ok(Some(normalized));
    }
    if looks_like_cookie_file_path(trimmed) {
        return Err(EngineError::InstallFailed(
            "cookie file path does not exist".to_string(),
        ));
    }

    if let Some(records) = cookie_records_from_structured_input(trimmed) {
        let filtered = filter_youtube_cookie_records(records);
        if filtered.is_empty() {
            return Err(EngineError::InstallFailed(
                "cookie export did not contain non-expired youtube.com cookies. Export a YouTube-only cookies.txt/JSON from a logged-in youtube.com browser session.".to_string(),
            ));
        }
        return Ok(format_netscape_cookie_records(&filtered));
    }

    let pairs = parse_cookie_header_pairs(trimmed);
    if pairs.is_empty() {
        return Err(EngineError::InstallFailed(
            "session input must be a cookie header, browser-export JSON, Netscape cookie text, or an existing cookie-file path".to_string(),
        ));
    }
    Ok(Some(cookie_pairs_to_netscape_text_for_url(
        "https://www.youtube.com/robots.txt",
        &pairs,
    )?))
}

/// Auth command errors are operator-visible and copied into capability receipts. Remove local
/// credential-file locators while retaining the surrounding failure reason. This is deliberately
/// narrower than diagnostics redaction: auth targets remain visible, credential filesystem paths
/// do not.
pub fn redact_auth_credential_locators(message: &str) -> String {
    static QUOTED_WINDOWS_PATH: OnceLock<Regex> = OnceLock::new();
    static BARE_WINDOWS_PATH: OnceLock<Regex> = OnceLock::new();
    static QUOTED_PRIVATE_UNIX_PATH: OnceLock<Regex> = OnceLock::new();
    static BARE_PRIVATE_UNIX_PATH: OnceLock<Regex> = OnceLock::new();

    let quoted_windows = QUOTED_WINDOWS_PATH.get_or_init(|| {
        Regex::new(r#"(?i)(?:\"(?:[a-z]:\\|\\\\)[^\"]+\"|'(?:[a-z]:\\|\\\\)[^']+')"#)
            .expect("quoted auth path regex")
    });
    let bare_windows = BARE_WINDOWS_PATH.get_or_init(|| {
        Regex::new(r#"(?i)(?:[a-z]:\\|\\\\)[^\s\"'<>]+"#).expect("bare auth path regex")
    });
    let quoted_unix = QUOTED_PRIVATE_UNIX_PATH.get_or_init(|| {
        Regex::new(r#"(?:\"/(?:Users|home|tmp|var|private|run)/[^\"]+\"|'/(?:Users|home|tmp|var|private|run)/[^']+')"#)
            .expect("quoted private auth path regex")
    });
    let bare_unix = BARE_PRIVATE_UNIX_PATH.get_or_init(|| {
        Regex::new(r#"/(?:Users|home|tmp|var|private|run)/[^\s\"'<>]+"#)
            .expect("bare private auth path regex")
    });

    let redacted = quoted_windows.replace_all(message, "<credential_locator_redacted>");
    let redacted = bare_windows.replace_all(&redacted, "<credential_locator_redacted>");
    let redacted = quoted_unix.replace_all(&redacted, "<credential_locator_redacted>");
    bare_unix
        .replace_all(&redacted, "<credential_locator_redacted>")
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NetscapeCookieRecord {
    domain: String,
    include_subdomains: bool,
    path: String,
    secure: bool,
    expires: i64,
    name: String,
    value: String,
    http_only: bool,
}

fn normalize_cookie_name(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.contains(' ')
        || trimmed.contains('\t')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || trimmed.contains(';')
        || trimmed.contains('=')
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn normalize_cookie_value(value: &str) -> Option<String> {
    if value.contains('\t') || value.contains('\r') || value.contains('\n') {
        return None;
    }
    Some(value.trim().to_string())
}

fn normalize_cookie_domain(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.contains('\t')
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || trimmed.contains(' ')
    {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn normalize_cookie_path_value(value: Option<&str>) -> String {
    let trimmed = value.unwrap_or("/").trim();
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn cookie_json_expiration(value: Option<&serde_json::Value>, session: bool) -> i64 {
    if session {
        return 0;
    }
    value
        .and_then(|raw| {
            raw.as_i64()
                .or_else(|| raw.as_u64().and_then(|v| i64::try_from(v).ok()))
                .or_else(|| raw.as_f64().map(|v| v.floor() as i64))
        })
        .unwrap_or(2_147_483_647)
        .max(0)
}

fn cookie_json_record_from_object(
    map: &serde_json::Map<String, serde_json::Value>,
) -> Option<NetscapeCookieRecord> {
    let name = normalize_cookie_name(map.get("name")?.as_str()?)?;
    let value = normalize_cookie_value(map.get("value")?.as_str()?)?;
    let mut domain = normalize_cookie_domain(map.get("domain")?.as_str()?)?;
    let host_only = map
        .get("hostOnly")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if host_only {
        domain = domain.trim_start_matches('.').to_string();
    } else if !domain.starts_with('.') {
        domain = format!(".{domain}");
    }
    let path = normalize_cookie_path_value(map.get("path").and_then(serde_json::Value::as_str));
    let secure = map
        .get("secure")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let session = map
        .get("session")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let http_only = map
        .get("httpOnly")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let expires = cookie_json_expiration(map.get("expirationDate"), session);
    Some(NetscapeCookieRecord {
        domain,
        include_subdomains: !host_only,
        path,
        secure,
        expires,
        name,
        value,
        http_only,
    })
}

fn format_netscape_cookie_records(records: &[NetscapeCookieRecord]) -> Option<String> {
    if records.is_empty() {
        return None;
    }

    let mut dedup_seen: HashSet<String> = HashSet::new();
    let mut dedup_records: Vec<NetscapeCookieRecord> = Vec::new();
    for record in records.iter().rev() {
        let key = format!("{}\t{}\t{}", record.domain, record.path, record.name);
        if dedup_seen.insert(key) {
            dedup_records.push(record.clone());
        }
    }
    dedup_records.reverse();

    let mut contents = String::from("# Netscape HTTP Cookie File\n");
    for record in dedup_records {
        let line_domain = if record.http_only {
            format!("#HttpOnly_{}", record.domain)
        } else {
            record.domain.clone()
        };
        contents.push_str(&format!(
            "{line_domain}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            if record.include_subdomains {
                "TRUE"
            } else {
                "FALSE"
            },
            record.path,
            if record.secure { "TRUE" } else { "FALSE" },
            record.expires.max(0),
            record.name,
            record.value
        ));
    }
    Some(contents)
}

fn cookie_records_from_structured_input(raw: &str) -> Option<Vec<NetscapeCookieRecord>> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(raw) {
        let mut records = Vec::new();
        collect_cookie_json_records(&value, &mut records);
        return Some(records);
    }
    let records = netscape_cookie_text_to_records(raw);
    if records.is_empty() {
        None
    } else {
        Some(records)
    }
}

fn collect_cookie_json_records(value: &serde_json::Value, records: &mut Vec<NetscapeCookieRecord>) {
    match value {
        serde_json::Value::Array(values) => {
            for item in values {
                collect_cookie_json_records(item, records);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(record) = cookie_json_record_from_object(map) {
                records.push(record);
                return;
            }
            if let Some(cookies) = map.get("cookies") {
                collect_cookie_json_records(cookies, records);
                return;
            }
            for nested in map.values() {
                if matches!(
                    nested,
                    serde_json::Value::Array(_) | serde_json::Value::Object(_)
                ) {
                    collect_cookie_json_records(nested, records);
                }
            }
        }
        _ => {}
    }
}

fn is_youtube_cookie_domain(domain: &str) -> bool {
    let normalized = domain
        .trim()
        .trim_start_matches("#HttpOnly_")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    normalized == "youtube.com"
        || normalized.ends_with(".youtube.com")
        || normalized == "youtu.be"
        || normalized.ends_with(".youtu.be")
}

fn filter_youtube_cookie_records(records: Vec<NetscapeCookieRecord>) -> Vec<NetscapeCookieRecord> {
    let now_secs = (now_ms() / 1000).max(0);
    records
        .into_iter()
        .filter(|record| is_youtube_cookie_domain(&record.domain))
        .filter(|record| record.expires == 0 || record.expires >= now_secs)
        .collect()
}

fn netscape_cookie_text_to_records(raw_text: &str) -> Vec<NetscapeCookieRecord> {
    let mut records: Vec<NetscapeCookieRecord> = Vec::new();
    for line in raw_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (http_only, payload) = if let Some(rest) = trimmed.strip_prefix("#HttpOnly_") {
            (true, rest)
        } else if trimmed.starts_with('#') {
            continue;
        } else {
            (false, trimmed)
        };
        let parts: Vec<&str> = payload.split('\t').collect();
        if parts.len() < 7 {
            continue;
        }
        let Some(domain) = normalize_cookie_domain(parts[0]) else {
            continue;
        };
        let Some(name) = normalize_cookie_name(parts[5]) else {
            continue;
        };
        let Some(value) = normalize_cookie_value(parts[6]) else {
            continue;
        };
        let include_subdomains = parts[1].trim().eq_ignore_ascii_case("true");
        let path = normalize_cookie_path_value(Some(parts[2]));
        let secure = parts[3].trim().eq_ignore_ascii_case("true");
        let expires = parts[4].trim().parse::<i64>().unwrap_or(0).max(0);
        records.push(NetscapeCookieRecord {
            domain,
            include_subdomains,
            path,
            secure,
            expires,
            name,
            value,
            http_only,
        });
    }
    records
}

fn normalize_netscape_cookie_text(raw_text: &str) -> Option<String> {
    let records = netscape_cookie_text_to_records(raw_text);
    format_netscape_cookie_records(&records)
}

fn looks_like_cookie_file_path(value: &str) -> bool {
    if value.contains('\n') || value.contains('\r') {
        return false;
    }

    let bytes = value.as_bytes();
    if value.starts_with("\\\\") || value.starts_with('/') {
        return true;
    }
    if bytes.len() >= 3
        && bytes[1] == b':'
        && bytes[0].is_ascii_alphabetic()
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }

    let lower = value.to_ascii_lowercase();
    [".json", ".txt", ".js", ".cookie", ".cookies"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

fn cookie_pairs_to_header(pairs: &[(String, String)]) -> Option<String> {
    if pairs.is_empty() {
        return None;
    }
    Some(
        pairs
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; "),
    )
}

fn netscape_cookie_text_to_header(raw_text: &str) -> Option<String> {
    let pairs: Vec<(String, String)> = netscape_cookie_text_to_records(raw_text)
        .into_iter()
        .map(|record| (record.name, record.value))
        .collect();
    cookie_pairs_to_header(&pairs)
}

fn normalize_output_subdir(value: Option<String>) -> Option<String> {
    let raw = value.unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let safe = sanitize_filename_component(trimmed);
    if safe.is_empty() {
        None
    } else {
        Some(safe)
    }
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

fn parse_cookie_header_pairs(cookie_header: &str) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for part in cookie_header.split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((name, value)) = trimmed.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(' ') || name.contains('\t') {
            continue;
        }
        pairs.push((name.to_string(), value.trim().to_string()));
    }
    pairs
}

fn cookie_file_domain_for_url(url: &str) -> Result<String> {
    let parsed = Url::parse(url).map_err(|_| {
        EngineError::InstallFailed(format!(
            "invalid URL for cookies: {}",
            redact_url_for_log(url)
        ))
    })?;
    let host = parsed
        .host_str()
        .ok_or_else(|| EngineError::InstallFailed("cookie URL missing host".to_string()))?
        .to_ascii_lowercase();
    if host == "youtube.com" || host.ends_with(".youtube.com") || host == "youtu.be" {
        Ok(".youtube.com".to_string())
    } else if host.ends_with("instagram.com") {
        Ok(".instagram.com".to_string())
    } else {
        Ok(host)
    }
}

fn cookie_pairs_to_netscape_text_for_url(url: &str, pairs: &[(String, String)]) -> Result<String> {
    let domain = cookie_file_domain_for_url(url)?;
    let include_subdomains = domain.starts_with('.');
    let secure = url.to_ascii_lowercase().starts_with("https://");
    let records = pairs
        .iter()
        .map(|(name, value)| NetscapeCookieRecord {
            domain: domain.clone(),
            include_subdomains,
            path: "/".to_string(),
            secure,
            expires: 2_147_483_647,
            name: name.clone(),
            value: value.clone(),
            http_only: false,
        })
        .collect::<Vec<_>>();
    format_netscape_cookie_records(&records).ok_or_else(|| {
        EngineError::InstallFailed("cookie value did not contain valid key=value pairs".to_string())
    })
}

fn auth_cookie_to_netscape_text(url: &str, auth_cookie: &str) -> Result<String> {
    if let Some(netscape) = normalize_netscape_cookie_text(auth_cookie) {
        return Ok(netscape);
    }
    let pairs = parse_cookie_header_pairs(auth_cookie);
    if pairs.is_empty() {
        return Err(EngineError::InstallFailed(
            "cookie value did not contain valid key=value pairs".to_string(),
        ));
    }
    cookie_pairs_to_netscape_text_for_url(url, &pairs)
}

fn write_auth_cookie_as_netscape_file(
    paths: &AppPaths,
    job_id: &str,
    url: &str,
    auth_cookie: &str,
) -> Result<PathBuf> {
    let artifacts_dir = paths.job_artifacts_dir(job_id);
    std::fs::create_dir_all(&artifacts_dir)?;
    let cookie_path = artifacts_dir.join("yt_dlp_cookies.txt");
    let contents = auth_cookie_to_netscape_text(url, auth_cookie)?;
    persistence::atomic_write_text(&cookie_path, &contents)?;
    Ok(cookie_path)
}

fn write_auth_cookie_as_netscape_temp_file(
    paths: &AppPaths,
    url: &str,
    auth_cookie: &str,
) -> Result<PathBuf> {
    let dir = paths.cache_dir().join("yt_dlp_cookie_files");
    std::fs::create_dir_all(&dir)?;
    let cookie_path = dir.join(format!("cookie_{}.txt", Uuid::new_v4()));
    let contents = auth_cookie_to_netscape_text(url, auth_cookie)?;
    persistence::atomic_write_text(&cookie_path, &contents)?;
    Ok(cookie_path)
}

fn strip_browser_cookie_args(args: &mut Vec<String>) -> bool {
    let mut i = 0_usize;
    while i < args.len() {
        if args[i] == "--cookies-from-browser" {
            args.remove(i);
            if i < args.len() {
                args.remove(i);
            }
            return true;
        }
        i += 1;
    }
    false
}

fn strip_yt_dlp_option_with_value(args: &mut Vec<String>, option: &str) -> bool {
    let mut i = 0_usize;
    while i < args.len() {
        if args[i] == option {
            args.remove(i);
            if i < args.len() {
                args.remove(i);
            }
            return true;
        }
        i += 1;
    }
    false
}

fn strip_all_yt_dlp_options_with_value(args: &mut Vec<String>, option: &str) -> usize {
    let mut removed = 0_usize;
    while strip_yt_dlp_option_with_value(args, option) {
        removed += 1;
    }
    removed
}

/// The final managed-video container is an engine policy, not a saved-preset choice. Remove
/// any stale/conflicting finalizer before appending the canonical options last, so old queued
/// jobs and custom presets cannot create a new MP4 artifact.
fn enforce_managed_video_yt_dlp_options(args: &mut Vec<String>) {
    strip_all_yt_dlp_options_with_value(args, "--merge-output-format");
    strip_all_yt_dlp_options_with_value(args, "--remux-video");
    args.retain(|arg| arg != "--keep-video" && arg != "--no-keep-video");
    args.push("--merge-output-format".to_string());
    args.push(MANAGED_VIDEO_CONTAINER.to_string());
    args.push("--remux-video".to_string());
    args.push(MANAGED_VIDEO_CONTAINER.to_string());
    // Successful post-processing must not leave the original MP4/WebM as a second deliverable.
    args.push("--no-keep-video".to_string());
}

/// Saved presets choose source quality, never the final managed container. Historical and
/// custom selectors commonly pin `bv` to MP4 and `ba` to M4A; remove only those container
/// constraints while preserving the selector's ordering, fallbacks, codec and quality terms.
fn neutralize_managed_video_format_selector(selector: &str) -> String {
    fn contains_bare_format_id(selector: &str) -> bool {
        let chars = selector.chars().collect::<Vec<_>>();
        let mut bracket_depth = 0_u32;
        let mut index = 0_usize;
        while index < chars.len() {
            match chars[index] {
                '[' => {
                    bracket_depth += 1;
                    index += 1;
                }
                ']' => {
                    bracket_depth = bracket_depth.saturating_sub(1);
                    index += 1;
                }
                character if bracket_depth == 0 && character.is_ascii_digit() => {
                    let start = index;
                    while index < chars.len() && chars[index].is_ascii_digit() {
                        index += 1;
                    }
                    let before = start
                        .checked_sub(1)
                        .and_then(|value| chars.get(value))
                        .copied();
                    let after = chars.get(index).copied();
                    let boundary_before = before.is_none_or(|value| {
                        value.is_whitespace() || matches!(value, '+' | '/' | ',' | '(')
                    });
                    let boundary_after = after.is_none_or(|value| {
                        value.is_whitespace() || matches!(value, '+' | '/' | ',' | ')' | '[')
                    });
                    if boundary_before && boundary_after {
                        return true;
                    }
                }
                _ => index += 1,
            }
        }
        false
    }

    // Numeric yt-dlp format IDs encode a provider-specific container/codec choice (for example
    // YouTube 137+140 pins MP4 video plus M4A audio). Their meaning is not stable enough to
    // rewrite component-by-component, so map the whole saved selector back to neutral source
    // intent. Final resolution still honors the separate quality preference through `-S`.
    if contains_bare_format_id(selector) {
        return "bv*+ba/b".to_string();
    }

    fn pins_forbidden_container(expression: &str) -> bool {
        let lower = expression.to_ascii_lowercase();
        for field in ["ext", "container", "vcodec", "acodec", "codec", "format"] {
            let mut remainder = lower.as_str();
            while let Some(index) = remainder.find(field) {
                let after = remainder[index + field.len()..].trim_start();
                if after.starts_with("!=") || after.starts_with("!~") {
                    remainder = &after[2..];
                    continue;
                }
                let value = ["~=", "^=", "$=", "*=", "="]
                    .iter()
                    .find_map(|operator| after.strip_prefix(operator))
                    .map(|value| {
                        value
                            .split(['|', '&', ',', '/'])
                            .next()
                            .unwrap_or(value)
                            .trim()
                            .trim_matches(['\'', '"'])
                    });
                if value.is_some_and(|value| value.contains("mp4") || value.contains("m4a")) {
                    return true;
                }
                remainder = &after[1.min(after.len())..];
            }
        }
        false
    }

    let mut output = String::with_capacity(selector.len());
    let mut cursor = 0;
    while let Some(open_rel) = selector[cursor..].find('[') {
        let open = cursor + open_rel;
        output.push_str(&selector[cursor..open]);
        let Some(close_rel) = selector[open + 1..].find(']') else {
            output.push_str(&selector[open..]);
            return output;
        };
        let close = open + 1 + close_rel;
        let expression = &selector[open + 1..close];
        if !pins_forbidden_container(expression) {
            output.push_str(&selector[open..=close]);
        }
        cursor = close + 1;
    }
    output.push_str(&selector[cursor..]);
    output
}

fn yt_dlp_should_retry_without_format(url: &str, err: &EngineError) -> bool {
    let lower = err.to_string().to_ascii_lowercase();
    lower.contains("requested format is not available")
        || lower.contains("yt-dlp downloaded an empty file")
        || (is_youtube_url(url)
            && (lower.contains("http error 403") || lower.contains("fragment 1 not found")))
}

fn yt_dlp_is_rate_limit_error(message: &str) -> bool {
    youtube_protection::classify_youtube_outcome(Some(message))
        == youtube_protection::DownloaderOutcomeClass::RateLimited
}

fn yt_dlp_rate_limit_retry_delay_secs(attempt: u32) -> u64 {
    let delay = YT_DLP_RATE_LIMIT_MIN_DELAY_SECS << attempt;
    delay.min(YT_DLP_RATE_LIMIT_MAX_DELAY_SECS)
}

fn run_yt_dlp_with_rate_limit_retry(
    paths: &AppPaths,
    args: &[String],
    job_id: Option<&str>,
    timeout_secs: u64,
    using_browser_cookies: bool,
    expected_path_root: Option<&Path>,
    url: &str,
    output_res: Result<std::process::Output>,
) -> Result<std::process::Output> {
    let mut output_res = output_res;
    let mut retries = 0u32;
    loop {
        match output_res {
            Ok(output) => return Ok(output),
            Err(err) => {
                if retries >= YT_DLP_RATE_LIMIT_RETRIES
                    || !is_youtube_url(url)
                    || !yt_dlp_is_rate_limit_error(&err.to_string())
                {
                    return Err(err);
                }
            }
        };

        retries += 1;
        let delay = yt_dlp_rate_limit_retry_delay_secs(retries - 1);
        std::thread::sleep(Duration::from_secs(delay));
        output_res = run_yt_dlp_with_browser_cookie_retry(
            paths,
            args,
            job_id,
            timeout_secs,
            using_browser_cookies,
            expected_path_root,
        );
    }
}

fn yt_dlp_is_http_403_error(message: &str) -> bool {
    message.to_ascii_lowercase().contains("http error 403")
}

fn run_yt_dlp_with_dependency_refresh_retry(
    _paths: &AppPaths,
    _args: &[String],
    _job_id: Option<&str>,
    _timeout_secs: u64,
    url: &str,
    output_res: Result<std::process::Output>,
) -> Result<std::process::Output> {
    let first_err = match output_res {
        Ok(output) => return Ok(output),
        Err(err) => err,
    };

    let _was_youtube_403 = is_youtube_url(url) && yt_dlp_is_http_403_error(&first_err.to_string());
    // A healthy, hash-verified pinned runtime is never mutated in response to remote HTTP
    // evidence. The 403 must reach the adaptive classifier unchanged; readiness repair occurs
    // before launch when the bundled runtime is actually absent or invalid.
    Err(first_err)
}

fn run_yt_dlp_with_browser_cookie_retry(
    paths: &AppPaths,
    args: &[String],
    job_id: Option<&str>,
    timeout_secs: u64,
    _using_browser_cookies: bool,
    expected_path_root: Option<&Path>,
) -> Result<std::process::Output> {
    // Keep the selected session and its original error. An unrelated subtitle or
    // local-tool failure is not permission to retry anonymously, and combining the
    // anonymous login error would falsely poison the authenticated policy state.
    run_yt_dlp(paths, args, job_id, timeout_secs, expected_path_root)
}

fn cookie_json_to_netscape(raw_json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(raw_json).ok()?;
    let mut records: Vec<NetscapeCookieRecord> = Vec::new();

    fn collect(value: &serde_json::Value, records: &mut Vec<NetscapeCookieRecord>) {
        match value {
            serde_json::Value::Array(values) => {
                for item in values {
                    collect(item, records);
                }
            }
            serde_json::Value::Object(map) => {
                if let Some(record) = cookie_json_record_from_object(map) {
                    records.push(record);
                    return;
                }
                if let Some(cookies) = map.get("cookies") {
                    collect(cookies, records);
                    return;
                }
                for nested in map.values() {
                    if matches!(
                        nested,
                        serde_json::Value::Array(_) | serde_json::Value::Object(_)
                    ) {
                        collect(nested, records);
                    }
                }
            }
            _ => {}
        }
    }

    collect(&value, &mut records);
    format_netscape_cookie_records(&records)
}

fn cookie_json_to_header(raw_json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(raw_json).ok()?;
    let mut pairs: Vec<(String, String)> = Vec::new();

    fn push_pair(pairs: &mut Vec<(String, String)>, name: &str, value: &str) {
        let name = name.trim();
        if name.is_empty() || name.contains(';') || name.contains('=') {
            return;
        }
        pairs.push((name.to_string(), value.trim().to_string()));
    }

    fn collect(value: &serde_json::Value, pairs: &mut Vec<(String, String)>) {
        match value {
            serde_json::Value::Array(values) => {
                for item in values {
                    collect(item, pairs);
                }
            }
            serde_json::Value::Object(map) => {
                if let (Some(name), Some(value)) = (map.get("name"), map.get("value")) {
                    if let (Some(name), Some(value)) = (name.as_str(), value.as_str()) {
                        push_pair(pairs, name, value);
                    }
                    return;
                }
                if let Some(cookies) = map.get("cookies") {
                    collect(cookies, pairs);
                    return;
                }
                for (key, value) in map {
                    if let Some(value) = value.as_str() {
                        push_pair(pairs, key, value);
                    }
                }
            }
            serde_json::Value::String(value) => {
                if let Some((name, v)) = value.trim().split_once('=') {
                    push_pair(pairs, name, v);
                }
            }
            _ => {}
        }
    }

    collect(&value, &mut pairs);
    if pairs.is_empty() {
        return None;
    }

    let mut dedup_seen: HashSet<String> = HashSet::new();
    let mut dedup_pairs: Vec<(String, String)> = Vec::new();
    for (name, value) in pairs.into_iter().rev() {
        if dedup_seen.insert(name.clone()) {
            dedup_pairs.push((name, value));
        }
    }
    dedup_pairs.reverse();

    cookie_pairs_to_header(&dedup_pairs)
}

fn strip_range_query_params(raw_url: &str) -> String {
    let mut parsed = match Url::parse(raw_url) {
        Ok(v) => v,
        Err(_) => return raw_url.to_string(),
    };
    let pairs: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
    if pairs.is_empty() {
        return raw_url.to_string();
    }

    let mut kept: Vec<(String, String)> = Vec::new();
    for (k, v) in pairs {
        let key = k.to_ascii_lowercase();
        if key == "range"
            || key == "bytestart"
            || key == "byteend"
            || key == "start"
            || key == "end"
        {
            continue;
        }
        kept.push((k, v));
    }
    if kept.is_empty() {
        parsed.set_query(None);
        return parsed.to_string();
    }

    parsed.set_query(None);
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in kept {
        serializer.append_pair(&k, &v);
    }
    let query = serializer.finish();
    parsed.set_query(Some(&query));
    parsed.to_string()
}

pub(crate) fn normalize_direct_url(value: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed("empty URL provided".to_string()));
    }
    let redacted = redact_url_for_log(trimmed);

    let uri: ureq::http::Uri = trimmed
        .parse()
        .map_err(|_| EngineError::InstallFailed("invalid URL format".to_string()))?;

    let scheme = uri.scheme_str().unwrap_or_default();
    if scheme != "http" && scheme != "https" {
        return Err(EngineError::InstallFailed(format!(
            "unsupported URL scheme for {redacted}; only http/https are allowed"
        )));
    }
    if uri.authority().is_none() {
        return Err(EngineError::InstallFailed(format!(
            "URL is missing host: {redacted}"
        )));
    }

    Ok(trimmed.to_string())
}

fn redact_url_for_log(value: &str) -> String {
    match value.parse::<ureq::http::Uri>() {
        Ok(uri) => {
            let scheme = uri.scheme_str().unwrap_or("http");
            let authority = uri
                .authority()
                .map(|a| a.as_str().to_string())
                .unwrap_or_else(|| "unknown-host".to_string());
            format!("{scheme}://{authority}/...")
        }
        Err(_) => "[invalid-url]".to_string(),
    }
}

// Engine diagnostics have one producer/consumer boundary: the desktop-installed
// bounded sink. The desktop is the sole writer for trace rotation, capture state,
// incident traces and manifests.
fn append_engine_diagnostics_trace_row_best_effort(
    paths: &AppPaths,
    event: &str,
    level: &str,
    details: serde_json::Value,
) {
    crate::diagnostics::emit_trace_event(paths, event, level, details);
}

fn host_from_url(url: &str) -> Option<String> {
    url.parse::<ureq::http::Uri>()
        .ok()?
        .authority()
        .map(|a| a.as_str().to_ascii_lowercase())
}

fn is_youtube_url(url: &str) -> bool {
    let host = match host_from_url(url) {
        Some(v) => v,
        None => return false,
    };

    host == "youtube.com"
        || host == "www.youtube.com"
        || host == "m.youtube.com"
        || host == "music.youtube.com"
        || host == "youtu.be"
        || host.ends_with(".youtube.com")
}

pub(crate) fn is_instagram_url(url: &str) -> bool {
    let host = match host_from_url(url) {
        Some(v) => v,
        None => return false,
    };
    host == "instagram.com" || host == "www.instagram.com" || host.ends_with(".instagram.com")
}

fn is_instagram_media_asset_url(url: &str) -> bool {
    let parsed = match url.parse::<ureq::http::Uri>() {
        Ok(value) => value,
        Err(_) => return false,
    };
    let host = parsed
        .authority()
        .map(|authority| authority.host().to_ascii_lowercase())
        .unwrap_or_default();
    if host.contains("instagram") {
        return true;
    }
    if !host.ends_with("fbcdn.net") {
        return false;
    }
    parsed.path().to_ascii_lowercase().contains("instagram")
}

pub(crate) fn instagram_username_from_url(url: &str) -> Option<String> {
    if !is_instagram_url(url) {
        return None;
    }
    let parsed = url.parse::<ureq::http::Uri>().ok()?;
    let segments: Vec<&str> = parsed
        .path()
        .split('/')
        .filter(|part| !part.trim().is_empty())
        .collect();
    if segments.is_empty() {
        return None;
    }

    let first = segments[0].to_ascii_lowercase();
    let reserved = [
        "p", "reel", "reels", "tv", "stories", "explore", "accounts", "direct", "api", "graphql",
        "about",
    ];
    if reserved.iter().any(|value| *value == first) {
        return None;
    }
    if !first
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '_')
    {
        return None;
    }
    Some(first)
}

fn is_instagram_user_profile_url(url: &str) -> bool {
    instagram_username_from_url(url).is_some()
}

fn is_instagram_post_like_url(url: &str) -> bool {
    if !is_instagram_url(url) {
        return false;
    }
    let parsed = match url.parse::<ureq::http::Uri>() {
        Ok(v) => v,
        Err(_) => return false,
    };
    let path = parsed.path().to_ascii_lowercase();
    path.starts_with("/p/")
        || path.starts_with("/reel/")
        || path.starts_with("/reels/")
        || path.starts_with("/tv/")
}

fn instagram_shortcode_from_url(url: &str) -> Option<String> {
    if !is_instagram_post_like_url(url) {
        return None;
    }
    let parsed = url.parse::<ureq::http::Uri>().ok()?;
    let segments: Vec<&str> = parsed
        .path()
        .split('/')
        .filter(|part| !part.trim().is_empty())
        .collect();
    if segments.len() < 2 {
        return None;
    }
    let shortcode = segments[1].trim();
    if shortcode.is_empty() {
        None
    } else {
        Some(shortcode.to_string())
    }
}

fn instagram_shortcode_to_media_id(shortcode: &str) -> Option<String> {
    if shortcode.trim().is_empty() {
        return None;
    }
    const ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut value: u128 = 0;
    for ch in shortcode.chars() {
        let index = ALPHABET.find(ch)? as u128;
        value = value.checked_mul(64)?;
        value = value.checked_add(index)?;
    }
    Some(value.to_string())
}

fn is_likely_youtube_video_url(url: &str) -> bool {
    let uri = match url.parse::<ureq::http::Uri>() {
        Ok(v) => v,
        Err(_) => return false,
    };

    let host = uri
        .authority()
        .map(|a| a.as_str().to_ascii_lowercase())
        .unwrap_or_default();
    let path = uri.path();
    if host == "youtu.be" {
        return true;
    }
    if path.starts_with("/shorts/") || path.starts_with("/live/") {
        return true;
    }
    path.starts_with("/watch")
}

fn effective_download_provider(provider: &str, url: &str) -> &'static str {
    let normalized = provider.trim();
    if is_instagram_url(url) && is_likely_direct_media_url(url) {
        return DOWNLOAD_PROVIDER_DIRECT_HTTP;
    }
    if normalized == DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP
        || is_youtube_url(url)
        || is_instagram_url(url)
    {
        DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP
    } else {
        DOWNLOAD_PROVIDER_DIRECT_HTTP
    }
}

fn is_playlist_candidate_url(url: &str) -> bool {
    if is_youtube_url(url) {
        let path = url
            .parse::<ureq::http::Uri>()
            .ok()
            .map(|u| u.path().to_string())
            .unwrap_or_default();
        // Single youtube videos are expanded earlier and should stay single-file at download step.
        return !(path.starts_with("/watch")
            || path.starts_with("/shorts/")
            || path.starts_with("/live/")
            || url.contains("youtu.be/"));
    }
    if is_instagram_url(url) {
        let path = url
            .parse::<ureq::http::Uri>()
            .ok()
            .map(|u| u.path().to_ascii_lowercase())
            .unwrap_or_default();
        // /p/, /reel/, /tv/ are usually single posts; profiles should expand.
        return !(path.starts_with("/p/")
            || path.starts_with("/reel/")
            || path.starts_with("/tv/")
            || path.starts_with("/stories/"));
    }
    false
}

fn use_browser_cookies_for_url(url: &str, requested: bool) -> bool {
    let _ = url;
    requested
}

pub fn normalize_browser_cookie_source(value: Option<&str>) -> Result<Option<String>> {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let normalized = raw.to_ascii_lowercase();
    if SUPPORTED_BROWSER_COOKIE_SOURCES.contains(&normalized.as_str()) {
        Ok(Some(normalized))
    } else {
        Err(EngineError::InstallFailed(format!(
            "unsupported browser cookie source: {raw}. Choose firefox, chrome, edge, or opera."
        )))
    }
}

pub(crate) fn browser_cookie_source_for_request(
    use_browser_cookies: bool,
    source: Option<&str>,
) -> Result<Option<String>> {
    if !use_browser_cookies {
        return Ok(None);
    }
    Ok(Some(
        normalize_browser_cookie_source(source)?
            .unwrap_or_else(|| DEFAULT_BROWSER_COOKIE_SOURCE.to_string()),
    ))
}

fn yt_dlp_youtube_player_clients(
    auth_cookie_present: bool,
    js_runtime_available: bool,
) -> Option<&'static str> {
    if js_runtime_available {
        // When a JavaScript runtime is available, let yt-dlp use its documented defaults.
        return None;
    }
    if auth_cookie_present {
        Some("tv_downgraded,web_safari,web")
    } else {
        Some("android_sdkless,web_safari,web")
    }
}

// A flat browse request does not fetch player formats, GVS streams or subtitles.
// Unknown URL shapes retain the original provider gate.
fn is_youtube_flat_metadata_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else { return false; };
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(url.host_str(), Some("youtube.com" | "www.youtube.com" | "m.youtube.com"))
        || !url.username().is_empty() || url.password().is_some()
        || url.port().is_some() || url.fragment().is_some()
        || url.path().contains('%') || url.path().contains("//")
    { return false; }
    let path = url.path().trim_end_matches('/');
    if path == "/playlist" {
        let query: Vec<_> = url.query_pairs().collect();
        return query.len() == 1 && query[0].0 == "list" && !query[0].1.trim().is_empty();
    }
    if url.query().is_some() { return false; }
    let parts: Vec<_> = path.trim_start_matches('/').split('/').collect();
    let root_len = if parts.first().is_some_and(|value| value.starts_with('@') && value.len() > 1) {
        1
    } else if parts.len() >= 2 && matches!(parts[0], "channel" | "c" | "user") && !parts[1].is_empty() {
        2
    } else { return false; };
    parts.len() == root_len || (parts.len() == root_len + 1
        && matches!(parts[root_len], "videos" | "shorts" | "streams"))
}

fn append_flat_playlist_runtime_args(
    args: &mut Vec<String>,
    url: &str,
    append_player_runtime: impl FnOnce(&mut Vec<String>) -> Result<bool>,
) -> Result<bool> {
    if is_youtube_flat_metadata_url(url) {
        args.push("--no-plugin-dirs".to_string());
        Ok(false)
    } else {
        append_player_runtime(args)
    }
}

fn append_yt_dlp_runtime_args_with(
    paths: &AppPaths,
    args: &mut Vec<String>,
    url: &str,
    auth_cookie_present: bool,
    trial_youtube: Option<&crate::surreal_trial::SurrealTrial>,
) -> Result<bool> {
    if is_tiktok_url(url) {
        let settings = config::load_provider_transfer_settings(paths)?;
        let mut extractor_args = Vec::new();
        if let Some(value) = settings.tiktok_api_hostname.as_deref() {
            extractor_args.push(format!("tiktok:api_hostname={value}"));
        }
        if let Some(value) = settings.tiktok_app_info.as_deref() {
            extractor_args.push(format!("tiktok:app_info={value}"));
        }
        if let Some(value) = settings.tiktok_device_id.as_deref() {
            extractor_args.push(format!("tiktok:device_id={value}"));
        }
        if !extractor_args.is_empty() {
            args.push("--extractor-args".to_string());
            args.push(extractor_args.join(";"));
        }
        return Ok(false);
    }
    if !is_youtube_url(url) {
        return Ok(false);
    }
    let provider = match trial_youtube {
        Some(store) => tools::ensure_trial_youtube_po_provider(paths, store)?,
        None => tools::ensure_youtube_po_provider(paths)?,
    };
    let provider_port = provider.port.ok_or_else(|| {
        EngineError::InstallFailed(
            "localhost PO provider did not report its bound port".to_string(),
        )
    })?;
    args.push("--plugin-dirs".to_string());
    args.push(
        paths
            .youtube_po_provider_plugin_dir()
            .parent().expect("provider plugin has a parent")
            .to_string_lossy()
            .to_string(),
    );
    let js_runtime = tools::preferred_ytdlp_js_runtime_arg(paths);
    if let Some(spec) = js_runtime.as_ref() {
        args.push("--js-runtimes".to_string());
        args.push(spec.clone());
    }
    let mut extractor_args = vec![format!(
        "youtubepot-bgutilhttp:base_url=http://127.0.0.1:{provider_port}"
    )];
    if let Some(clients) = yt_dlp_youtube_player_clients(auth_cookie_present, js_runtime.is_some())
    {
        extractor_args.push(format!("youtube:player_client={clients}"));
    }
    args.push("--extractor-args".to_string());
    args.push(extractor_args.join(";"));
    Ok(js_runtime.is_some())
}

fn yt_dlp_failure_hint(
    url: &str,
    error_text: &str,
    using_browser_cookies: bool,
    auth_cookie_present: bool,
    js_runtime_available: bool,
) -> Option<String> {
    let lower = error_text.to_ascii_lowercase();
    if lower.contains("could not copy chrome cookie database") {
        return Some(
            "Browser-cookie access failed because Chrome's cookie database was locked. Turn off browser cookies for this run or close Chrome and retry.".to_string(),
        );
    }
    if lower.contains("failed to decrypt with dpapi") {
        return Some(
            "Browser-cookie access failed because Windows would not let yt-dlp decrypt the Chromium cookie store. Use a fresh exported YouTube cookies.txt/Netscape cookie file, or use a browser/profile that yt-dlp can read.".to_string(),
        );
    }
    if is_youtube_url(url) && lower.contains("sign in to confirm") {
        if auth_cookie_present {
            return Some(
                "VoxVulgi saved YouTube cookies were supplied, but YouTube rejected them. Re-export a fresh YouTube-only Netscape cookies.txt from the logged-in browser session and run the auth preflight before queueing another subscription batch.".to_string(),
            );
        }
        if using_browser_cookies {
            return Some(
                "VoxVulgi asked yt-dlp to read browser cookies, but YouTube still rejected the request. Export a fresh YouTube-only Netscape cookies.txt instead of relying on live browser cookie access.".to_string(),
            );
        }
        return Some(
            "YouTube requested sign-in and this run did not have usable cookies. Add a fresh YouTube cookie export or enable a working browser-cookie source before retrying.".to_string(),
        );
    }
    if is_youtube_url(url) && lower.contains("the page needs to be reloaded") {
        let runtime_hint = if js_runtime_available {
            " VoxVulgi already supplied a JavaScript runtime for this run, so retrying after a bundled yt-dlp refresh is the next safe step."
        } else {
            " Install the bundled Deno JavaScript runtime in Diagnostics and retry so yt-dlp can evaluate YouTube's current extraction scripts."
        };
        return Some(format!(
            "YouTube's extractor asked for a page reload instead of returning playable media.{runtime_hint}"
        ));
    }
    if is_youtube_url(url) && yt_dlp_is_rate_limit_error(&lower) {
        return Some(
            "YouTube is rate-limiting this session (HTTP 429 / too many requests). Wait before retrying, then run with slower pacing (increase sleep interval/request settings) so requests are spaced out."
                .to_string(),
        );
    }
    if is_youtube_url(url) && lower.contains("http error 403") {
        let auth_hint = if auth_cookie_present {
            " VoxVulgi already preferred auth-safe YouTube clients for this run."
        } else {
            " VoxVulgi already preferred conservative public YouTube clients for this run."
        };
        let runtime_hint = if js_runtime_available {
            " VoxVulgi also supplied a JavaScript runtime."
        } else {
            " If this is a public video, install the bundled Deno JavaScript runtime and retry before adding session material."
        };
        return Some(format!(
            "YouTube rejected the selected client/format with HTTP 403.{auth_hint}{runtime_hint} If this persists for the same URL, refresh the bundled yt-dlp runtime. Only add an explicit session if the video truly requires sign-in."
        ));
    }
    if is_instagram_url(url) && lower.contains("unable to extract data") {
        let auth_note = if auth_cookie_present || using_browser_cookies {
            " Explicit session input is still the preferred path for profile/post expansion."
        } else {
            " Many Instagram profile/post URLs require an explicit exported session."
        };
        return Some(format!(
            "Instagram's extractor returned no usable media data for this URL.{auth_note}"
        ));
    }
    None
}

fn append_yt_dlp_archive_download_options(
    args: &mut Vec<String>,
    subtitle_mode: Option<&str>,
    concurrent_fragments: u32,
    throttled_rate: &str,
    file_access_retries: u32,
    sleep_interval: u32,
    max_sleep_interval: u32,
    sleep_requests: u32,
) {
    let concurrent_fragments = normalize_positive_u32(
        concurrent_fragments,
        YT_DLP_ARCHIVE_CONCURRENT_FRAGMENTS_U32,
    )
    .to_string();
    let file_access_retries =
        normalize_positive_u32(file_access_retries, YT_DLP_ARCHIVE_FILE_ACCESS_RETRIES_U32)
            .to_string();

    args.push("-N".to_string());
    args.push(concurrent_fragments);
    args.push("--throttled-rate".to_string());
    args.push(
        normalize_non_empty(Some(throttled_rate))
            .unwrap_or_else(|| YT_DLP_ARCHIVE_THROTTLED_RATE.to_string()),
    );
    args.push("--file-access-retries".to_string());
    args.push(file_access_retries);

    if sleep_interval > 0 {
        args.push("--sleep-interval".to_string());
        args.push(sleep_interval.to_string());
        if max_sleep_interval >= sleep_interval {
            args.push("--max-sleep-interval".to_string());
            args.push(max_sleep_interval.to_string());
        }
    }
    if sleep_requests > 0 {
        args.push("--sleep-requests".to_string());
        args.push(sleep_requests.to_string());
    }

    match normalize_non_empty(subtitle_mode)
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("auto") | Some("embed") | Some("auto_srt") | Some("auto-srt") => {
            // Auto means every selected subtitle source: prefer authored subtitles and also
            // allow automatic captions. --embed-subs removes yt-dlp's temporary subtitle file
            // after the postprocessor succeeds; the later exact-content check is the final
            // guard before any surviving sidecar is removed.
            args.push("--embed-subs".to_string());
            args.push("--write-subs".to_string());
            args.push("--write-auto-subs".to_string());
            args.push("--sub-langs".to_string());
            args.push(YT_DLP_ARCHIVE_SUB_LANGS.to_string());
            args.push("--convert-subs".to_string());
            args.push("srt".to_string());
        }
        Some("manual") | Some("subs") | Some("srt") | Some("sidecar") => {
            args.push("--embed-subs".to_string());
            args.push("--write-subs".to_string());
            args.push("--sub-langs".to_string());
            args.push(YT_DLP_ARCHIVE_SUB_LANGS.to_string());
            args.push("--convert-subs".to_string());
            args.push("srt".to_string());
        }
        _ => {}
    }
}

fn append_yt_dlp_limit_rate_option(args: &mut Vec<String>, limit_rate: Option<&str>) {
    if let Some(limit_rate) = normalize_non_empty(limit_rate) {
        args.push("--limit-rate".to_string());
        args.push(limit_rate);
    }
}

fn build_youtube_auth_preflight_args(url: &str, cookie_file: &str) -> Vec<String> {
    vec![
        "--socket-timeout".to_string(),
        "30".to_string(),
        "--skip-download".to_string(),
        "--no-warnings".to_string(),
        "--cookies".to_string(),
        cookie_file.to_string(),
        "--print".to_string(),
        "title".to_string(),
        url.to_string(),
    ]
}

pub(crate) fn build_youtube_browser_auth_preflight_args(url: &str, browser_source: &str) -> Vec<String> {
    vec![
        "--socket-timeout".to_string(),
        "30".to_string(),
        "--skip-download".to_string(),
        "--no-warnings".to_string(),
        "--cookies-from-browser".to_string(),
        browser_source.to_string(),
        "--print".to_string(),
        "title".to_string(),
        url.to_string(),
    ]
}

fn yt_dlp_failure_program_detail(line: &str) -> &str {
    line.split_once(": ")
        .map(|(_, detail)| detail)
        .unwrap_or(line)
}

fn yt_dlp_failure_priority(line: &str) -> u8 {
    if line.contains("\\yt-dlp.exe failed") || line.contains("/yt-dlp failed") {
        0
    } else if line.starts_with("yt-dlp failed") {
        1
    } else if line.starts_with("python failed") {
        2
    } else if line.starts_with("python3 failed") {
        3
    } else {
        4
    }
}

fn summarize_yt_dlp_failures(failures: &[String]) -> String {
    let mut ordered = failures.to_vec();
    ordered.sort_by(|left, right| {
        yt_dlp_failure_priority(left)
            .cmp(&yt_dlp_failure_priority(right))
            .then_with(|| left.cmp(right))
    });

    let bundled_detail = ordered
        .iter()
        .find(|line| {
            line.contains("\\yt-dlp.exe failed")
                || line.contains("/yt-dlp failed")
                || line.starts_with("yt-dlp failed")
        })
        .map(|line| yt_dlp_failure_program_detail(line).trim().to_string());

    let mut filtered: Vec<String> = Vec::new();
    let mut seen_details: HashSet<String> = HashSet::new();

    for line in ordered {
        if line.starts_with("python3 failed")
            && line.contains(
                "Python was not found; run without arguments to install from the Microsoft Store",
            )
        {
            continue;
        }
        let detail = yt_dlp_failure_program_detail(&line).trim().to_string();
        if let Some(bundled_detail) = bundled_detail.as_deref() {
            if (line.starts_with("python failed") || line.starts_with("python3 failed"))
                && detail == bundled_detail
            {
                continue;
            }
        }
        if !seen_details.insert(detail) {
            continue;
        }
        filtered.push(line);
    }

    if filtered.is_empty() {
        failures.join(" | ")
    } else {
        filtered.join(" | ")
    }
}

fn augment_yt_dlp_error(
    url: &str,
    err: EngineError,
    using_browser_cookies: bool,
    auth_cookie_present: bool,
    js_runtime_available: bool,
) -> EngineError {
    if matches!(err, EngineError::RetryableVerifiedMedia(_)) {
        return err;
    }
    let base = err.to_string();
    if let Some(hint) = yt_dlp_failure_hint(
        url,
        &base,
        using_browser_cookies,
        auth_cookie_present,
        js_runtime_available,
    ) {
        EngineError::InstallFailed(format!("{base} Hint: {hint}"))
    } else {
        err
    }
}

#[derive(Debug)]
pub(crate) enum CommandRunError {
    Spawn(std::io::Error),
    Wait(std::io::Error),
    Canceled,
    TimedOut(u64),
}

enum JobCommandOutput {
    Completed(std::process::Output),
    Canceled,
}

fn run_job_command_output(
    paths: &AppPaths,
    cmd: &mut std::process::Command,
    job_id: &str,
    tool: &str,
    operation: &str,
) -> Result<JobCommandOutput> {
    match run_command_output_with_control(paths, cmd, Some(job_id), FFMPEG_FILTER_TIMEOUT_SECS) {
        Ok(output) => Ok(JobCommandOutput::Completed(output)),
        Err(CommandRunError::Spawn(error)) => {
            if error.kind() == std::io::ErrorKind::NotFound {
                Err(EngineError::ExternalToolMissing {
                    tool: tool.to_string(),
                })
            } else {
                Err(EngineError::Io(error))
            }
        }
        Err(CommandRunError::Wait(error)) => Err(EngineError::Io(error)),
        Err(CommandRunError::Canceled) => {
            log_line(
                paths,
                job_id,
                "info",
                "job_canceled",
                serde_json::json!({ "operation": operation }),
            )?;
            Ok(JobCommandOutput::Canceled)
        }
        Err(CommandRunError::TimedOut(limit)) => Err(EngineError::ExternalToolFailed {
            tool: tool.to_string(),
            code: None,
            stderr: format!("{operation} timed out after {limit}s"),
        }),
    }
}

fn kill_child_process_tree(child: &mut std::process::Child) {
    cmd::terminate_child_process_tree(child);
}

fn yt_dlp_progress_fraction(line: &str) -> Option<f32> {
    if let Some(raw) = line.trim().strip_prefix("VV_ACTIVITY:") {
        let value: serde_json::Value = serde_json::from_str(raw).ok()?;
        let p = &value["progress"];
        let total = p["total_bytes"].as_f64().or_else(|| p["total_bytes_estimate"].as_f64())?;
        let received = p["downloaded_bytes"].as_f64()?;
        return (total > 0.0 && received >= 0.0).then(|| (received / total).clamp(0.0, 1.0) as f32);
    }
    let marker = "VV_PROGRESS:";
    let raw = line
        .split_once(marker)?
        .1
        .trim()
        .trim_end_matches('%')
        .trim();
    raw.parse::<f32>()
        .ok()
        .map(|value| (value / 100.0).clamp(0.0, 1.0))
}

fn read_command_pipe_with_progress<R: Read>(
    reader: R,
    paths: AppPaths,
    job_id: Option<String>,
) -> Vec<u8> {
    use std::time::Instant;

    let mut reader = std::io::BufReader::new(reader);
    let mut output = Vec::new();
    let mut line = Vec::new();
    let mut last_written = -1.0_f32;
    let mut last_write_at = Instant::now() - Duration::from_secs(1);
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).unwrap_or(0);
        if read == 0 {
            break;
        }
        output.extend_from_slice(&line);
        let Some(id) = job_id.as_deref() else {
            continue;
        };
        let text = String::from_utf8_lossy(&line);
        playlist_index::observe_index_line(&paths, id, &line);
        crate::job_activity::provider_line(&paths, id, &text);
        if text.starts_with("VV_MEDIA_PRE:") {
            // Publish authoritative metadata before transfer, including failed/partial attempts.
            let _ = ingest_ytdlp_download_metadata(&paths, &line, id, "");
            if let Ok(info) = serde_json::from_slice::<serde_json::Value>(&line[b"VV_MEDIA_PRE:".len()..]) {
                if let Ok(receipt) = crate::archive_quality::selection(&info) {
                    let _ = crate::archive_quality::save(&paths, id, &receipt);
                }
            }
        }
        if text.starts_with("WARNING:") || text.starts_with("ERROR:") {
            if let Some(activity) = crate::job_activity::get(&paths, id) {
                if let Some(message) = activity.lines.back() {
                    let _ = log_line(&paths, id, "warn", "downloader_message", serde_json::json!({"message":message}));
                }
            }
        }
        let Some(fraction) = yt_dlp_progress_fraction(&text) else {
            continue;
        };
        // Keep the DB write rate bounded while still giving the UI several truthful updates per
        // second. The direct-download job reserves 5–70% for yt-dlp transfer/merge work.
        let mapped = 0.05 + (fraction * 0.65);
        let enough_change = (mapped - last_written).abs() >= 0.005 || fraction >= 1.0;
        let enough_time = last_write_at.elapsed() >= Duration::from_millis(350);
        if enough_change && enough_time {
            let _ = sqlite::set_progress(&paths, id, mapped);
            last_written = mapped;
            last_write_at = Instant::now();
        }
    }
    output
}

fn run_command_output_with_control(
    paths: &AppPaths,
    cmd: &mut std::process::Command,
    job_id: Option<&str>,
    timeout_secs: u64,
) -> std::result::Result<std::process::Output, CommandRunError> {
    run_command_output_with_control_inner(paths, cmd, job_id, timeout_secs, false, None)
}

fn is_tiktok_url(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    host == "tiktok.com" || host.ends_with(".tiktok.com")
}

fn run_yt_dlp_output_with_control(
    paths: &AppPaths,
    cmd: &mut std::process::Command,
    job_id: Option<&str>,
    timeout_secs: u64,
) -> std::result::Result<std::process::Output, CommandRunError> {
    run_command_output_with_control_inner(paths, cmd, job_id, timeout_secs, true, None)
}

fn run_trial_provider_command(
    paths: &AppPaths,
    cmd: &mut std::process::Command,
    timeout_secs: u64,
    canceled: &dyn Fn() -> bool,
) -> std::result::Result<std::process::Output, CommandRunError> {
    let cache = paths.cache_dir();
    let temp = cache.join("provider_tmp");
    std::fs::create_dir_all(&temp).map_err(CommandRunError::Spawn)?;
    cmd.env("DENO_DIR", cache.join("deno"))
        .env("TMPDIR", &temp)
        .env("TEMP", &temp)
        .env("TMP", &temp);
    run_command_output_with_control_inner(paths, cmd, None, timeout_secs, true, Some(canceled))
}

pub(crate) fn run_command_output_with_control_inner(
    paths: &AppPaths,
    cmd: &mut std::process::Command,
    job_id: Option<&str>,
    timeout_secs: u64,
    bind_yt_dlp_lifecycle: bool,
    trial_canceled: Option<&dyn Fn() -> bool>,
) -> std::result::Result<std::process::Output, CommandRunError> {
    use std::io::ErrorKind;
    use std::process::Stdio;
    use std::time::Instant;

    if (bind_yt_dlp_lifecycle && job_runner_shutdown_requested())
        || trial_canceled.is_some_and(|canceled| canceled())
    {
        return Err(CommandRunError::Canceled);
    }
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());

    let mut child = if bind_yt_dlp_lifecycle {
        cmd::spawn_yt_dlp_child_to_app_lifecycle(cmd)
    } else {
        cmd.spawn()
    }
    .map_err(CommandRunError::Spawn)?;

    let stdout = child.stdout.take().ok_or_else(|| {
        CommandRunError::Wait(std::io::Error::new(ErrorKind::Other, "stdout pipe missing"))
    })?;
    let stderr = child.stderr.take().ok_or_else(|| {
        CommandRunError::Wait(std::io::Error::new(ErrorKind::Other, "stderr pipe missing"))
    })?;

    let diagnostic = job_shutdown_diagnostics::Child::enter(paths, job_id, child.id());
    let stdout_diagnostic = diagnostic.clone();
    let stderr_diagnostic = diagnostic.clone();
    let stdout_paths = paths.clone();
    let stderr_paths = paths.clone();
    let stdout_job_id = job_id.map(str::to_string);
    let stderr_job_id = stdout_job_id.clone();
    let stdout_handle = thread::Builder::new().name("vv-job-stdout".into()).spawn(move || {
        stdout_diagnostic.reader_started(true);
        let output = read_command_pipe_with_progress(stdout, stdout_paths, stdout_job_id);
        stdout_diagnostic.reader_done(true, output.len());
        output
    }).expect("spawn owned stdout reader");
    let stderr_handle = thread::Builder::new().name("vv-job-stderr".into()).spawn(move || {
        stderr_diagnostic.reader_started(false);
        let output = read_command_pipe_with_progress(stderr, stderr_paths, stderr_job_id);
        stderr_diagnostic.reader_done(false, output.len());
        output
    }).expect("spawn owned stderr reader");

    let started = Instant::now();
    let mut abort_reason: Option<CommandRunError> = None;

    loop {
        if abort_reason.is_none() && trial_canceled.map_or_else(
            || job_id.is_some_and(|id| sqlite::is_canceled(paths, id).unwrap_or(false)),
            |canceled| canceled(),
        ) {
            diagnostic.phase("terminate_or_reap");
            kill_child_process_tree(&mut child);
            abort_reason = Some(CommandRunError::Canceled);
        }
        if abort_reason.is_none()
            && timeout_secs > 0
            && started.elapsed() >= Duration::from_secs(timeout_secs)
        {
            diagnostic.phase("terminate_or_reap");
            kill_child_process_tree(&mut child);
            abort_reason = Some(CommandRunError::TimedOut(timeout_secs));
        }

        match child.try_wait() {
            Ok(Some(status)) => {
                let shutdown_at_exit = job_runner_shutdown_requested();
                diagnostic.phase("stdout_join");
                let stdout = stdout_handle.join().unwrap_or_default();
                diagnostic.phase("stderr_join");
                let stderr = stderr_handle.join().unwrap_or_default();
                diagnostic.phase("pipes_drained");
                if let Some(reason) = abort_reason {
                    return Err(reason);
                }
                // Capture intent when exit is observed: a genuine failure observed before
                // shutdown must stay a failure even if shutdown starts during pipe draining.
                if lifecycle_exit_is_shutdown_interruption(
                    bind_yt_dlp_lifecycle, shutdown_at_exit, status.success(),
                ) {
                    return Err(CommandRunError::Canceled);
                }
                return Ok(std::process::Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            Ok(None) => {
                thread::sleep(Duration::from_millis(EXTERNAL_CMD_POLL_INTERVAL_MS));
            }
            Err(err) => {
                diagnostic.phase("terminate_or_reap");
                kill_child_process_tree(&mut child);
                diagnostic.phase("stdout_join");
                let _ = stdout_handle.join();
                diagnostic.phase("stderr_join");
                let _ = stderr_handle.join();
                diagnostic.phase("pipes_drained");
                return Err(CommandRunError::Wait(err));
            }
        }
    }
}

fn lifecycle_exit_is_shutdown_interruption(lifecycle_owned: bool, shutdown_requested: bool, success: bool) -> bool {
    lifecycle_owned && shutdown_requested && !success
}

fn yt_dlp_cancellation_error(shutdown_requested: bool) -> EngineError {
    if shutdown_requested {
        EngineError::JobInterruptedByShutdown
    } else {
        EngineError::InstallFailed("job canceled while running yt-dlp".to_string())
    }
}

fn verify_protected_youtube_runtime(
    paths: &AppPaths,
    provider_required: bool,
    trial_youtube: Option<&crate::surreal_trial::SurrealTrial>,
) -> Result<crate::download_engines::ResolvedDownloadEngine> {
    let engine = crate::download_engines::resolve_selected_engine(paths).map_err(|error| {
        EngineError::InstallFailed(format!(
            "the selected download engine failed integrity validation; protected YouTube work is held: {error}"
        ))
    })?;
    if provider_required {
        if let Some(store) = trial_youtube {
            tools::verify_trial_youtube_po_provider(paths, store)?;
        } else {
            let provider = crate::tools::youtube_po_provider_execution_status(paths);
            if !provider.installed {
                return Err(EngineError::InstallFailed(
                    provider.readiness_error.unwrap_or_else(|| {
                        "the exact pinned YouTube PO provider failed integrity validation; protected work is held"
                            .to_string()
                    }),
                ));
            }
        }
    }
    Ok(engine)
}

fn emit_downloader_causal_event(
    paths: &AppPaths,
    job_id: Option<&str>,
    event: &str,
    candidate_index: usize,
    outcome: Option<&str>,
    exit_code: Option<i32>,
    duration_ms: Option<i64>,
) {
    let Some(mut details) = downloader_causal_details(job_id, candidate_index, outcome, exit_code)
    else {
        return;
    };
    if let Some(object) = details.as_object_mut() {
        object.insert("duration_ms".to_string(), serde_json::json!(duration_ms));
    }
    append_engine_diagnostics_trace_row_best_effort(
        paths,
        event,
        if outcome.is_some_and(|value| value != "success") {
            "warn"
        } else {
            "info"
        },
        details,
    );
}

fn downloader_causal_details(
    job_id: Option<&str>,
    candidate_index: usize,
    outcome: Option<&str>,
    exit_code: Option<i32>,
) -> Option<serde_json::Value> {
    let job_id = job_id?;
    let envelope = job_causal_envelopes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(job_id)
        .cloned();
    let envelope = envelope?;
    Some(serde_json::json!({
        "job_id": job_id,
        "candidate_index": candidate_index,
        "outcome": outcome,
        "exit_code": exit_code,
        "incident_id": envelope.incident_id,
        "span_id": envelope.span_id,
    }))
}

#[derive(Clone)]
struct YoutubeLaunchPolicyContext {
    operation: String,
    auth_fingerprint: String,
    runtime_epoch: String,
    baseline: youtube_protection::DownloaderBaselinePolicy,
    effective: youtube_protection::DownloaderEffectivePolicy,
}

fn youtube_launch_policy_contexts() -> &'static Mutex<HashMap<String, YoutubeLaunchPolicyContext>> {
    static CONTEXTS: OnceLock<Mutex<HashMap<String, YoutubeLaunchPolicyContext>>> = OnceLock::new();
    CONTEXTS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct YoutubeLaunchPolicyContextGuard {
    job_id: String,
}

impl YoutubeLaunchPolicyContextGuard {
    fn install(job_id: &str, context: YoutubeLaunchPolicyContext) -> Self {
        youtube_launch_policy_contexts()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(job_id.to_string(), context);
        Self {
            job_id: job_id.to_string(),
        }
    }
}

impl Drop for YoutubeLaunchPolicyContextGuard {
    fn drop(&mut self) {
        youtube_launch_policy_contexts()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.job_id);
    }
}

fn redacted_ytdlp_argv(args: &[String]) -> Vec<String> {
    fn replacement(flag: &str) -> Option<&'static str> {
        match flag {
            "--cookies" | "--cookies-from-browser" => Some("<credential-source>"),
            "--proxy"
            | "--username"
            | "--password"
            | "--video-password"
            | "--add-header"
            | "--add-headers"
            | "--http-header"
            | "--http-headers"
            | "--referer"
            | "--client-certificate"
            | "--client-certificate-key"
            | "--client-certificate-password" => Some("<credential>"),
            "--paths" | "-P" | "-o" | "--output" | "--download-archive" | "--ffmpeg-location"
            | "--plugin-dirs" | "--config-locations" | "--batch-file" | "-a" => {
                Some("<local-path>")
            }
            "--extractor-args" | "--postprocessor-args" | "--exec" => Some("<redacted-arguments>"),
            _ => None,
        }
    }
    let mut redacted = Vec::with_capacity(args.len());
    let mut redact_next: Option<&'static str> = None;
    for arg in args {
        if let Some(replacement) = redact_next.take() {
            redacted.push(replacement.to_string());
            continue;
        }
        if let Some((flag, _value)) = arg.split_once('=') {
            if let Some(value_replacement) = replacement(flag) {
                redacted.push(format!("{flag}={value_replacement}"));
                continue;
            }
        }
        let replacement = replacement(arg);
        redacted.push(arg.clone());
        if let Some(replacement) = replacement {
            redact_next = Some(replacement);
            continue;
        }
        if arg.starts_with("http://") || arg.starts_with("https://") {
            let digest = hex::encode(Sha256::digest(arg.as_bytes()));
            *redacted.last_mut().expect("just pushed") = format!("<source-url:{}>", &digest[..16]);
        }
    }
    redacted
}

fn reject_forbidden_ytdlp_output_flags(args: &[String]) -> Result<()> {
    const FORBIDDEN: [&str; 3] = ["--write-link", "--write-url-link", "--write-desktop-link"];
    if let Some(flag) = args.iter().find(|arg| {
        FORBIDDEN.iter().any(|forbidden| {
            arg.as_str() == *forbidden || arg.starts_with(&format!("{forbidden}="))
        })
    }) {
        return Err(EngineError::InstallFailed(format!(
            "yt-dlp link-output option {flag} is forbidden by the managed download command policy"
        )));
    }
    Ok(())
}

fn validate_managed_ytdlp_output_basename(value: &str) -> Result<()> {
    let value = value.trim();
    let bytes = value.as_bytes();
    let lower = value.to_ascii_lowercase();
    let has_windows_prefix =
        (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
            || lower.starts_with(r"\\?\")
            || lower.starts_with(r"\\.\")
            || lower.starts_with("//?/")
            || lower.starts_with("//./");
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains('\0')
        || value.contains('/')
        || value.contains('\\')
        || value.contains(':')
        || value.starts_with('.')
        || has_windows_prefix
        || Path::new(value).is_absolute()
        || Path::new(value).components().any(|component| {
            matches!(
                component,
                std::path::Component::Prefix(_)
                    | std::path::Component::RootDir
                    | std::path::Component::ParentDir
                    | std::path::Component::CurDir
            )
        })
    {
        return Err(EngineError::InstallFailed(format!(
            "yt-dlp output template must be an engine-owned attempt basename (rejected {} bytes)",
            value.len()
        )));
    }
    Ok(())
}

fn validate_managed_ytdlp_path_root(value: &str, expected_root: &Path) -> Result<()> {
    let value = value.trim();
    if value.is_empty() || value.contains('\0') {
        return Err(EngineError::InstallFailed(
            "yt-dlp path root is empty or invalid".to_string(),
        ));
    }
    let actual = std::fs::canonicalize(value).map_err(|_| {
        EngineError::InstallFailed(
            "yt-dlp path root must be the existing engine-owned attempt directory".to_string(),
        )
    })?;
    let expected = std::fs::canonicalize(expected_root).map_err(|_| {
        EngineError::InstallFailed(
            "engine-owned yt-dlp attempt directory is unavailable".to_string(),
        )
    })?;
    if actual != expected {
        return Err(EngineError::InstallFailed(
            "yt-dlp path root escaped the engine-owned attempt directory".to_string(),
        ));
    }
    Ok(())
}

fn validate_managed_ytdlp_output_arguments(
    args: &[String],
    expected_path_root: Option<&Path>,
) -> Result<()> {
    let mut index = 0usize;
    let mut path_root_count = 0usize;
    while index < args.len() {
        let argument = &args[index];
        if argument == "--" {
            break;
        }
        if ["--alias", "--config-locations", "--config-location"]
            .iter()
            .any(|flag| argument == flag || argument.starts_with(&format!("{flag}=")))
        {
            return Err(EngineError::InstallFailed(format!(
                "yt-dlp argument expansion option {argument} is forbidden by the managed output policy"
            )));
        }
        let abbreviated_long_paths = ["--pat", "--path", "--paths"];
        let path_root: Option<&str> =
            if argument == "-P" || abbreviated_long_paths.contains(&argument.as_str()) {
                index += 1;
                Some(
                    args.get(index)
                        .ok_or_else(|| {
                            EngineError::InstallFailed(format!(
                    "yt-dlp path option {argument} is missing its engine-owned attempt root"
                ))
                        })?
                        .as_str(),
                )
            } else if let Some(value) = abbreviated_long_paths
                .iter()
                .find_map(|flag| argument.strip_prefix(&format!("{flag}=")))
            {
                Some(value)
            } else if let Some(value) = argument.strip_prefix("-P=") {
                Some(value)
            } else if argument.starts_with("-P") && argument.len() > 2 {
                Some(&argument[2..])
            } else if argument.starts_with('-')
                && !argument.starts_with("--")
                && argument.len() > 2
                && argument[2..].contains('P')
            {
                return Err(EngineError::InstallFailed(
                    "yt-dlp path root hidden in a short-option cluster is forbidden".to_string(),
                ));
            } else {
                None
            };
        if let Some(path_root) = path_root {
            path_root_count += 1;
            if path_root_count != 1 {
                return Err(EngineError::InstallFailed(
                    "repeated or conflicting yt-dlp path roots are forbidden".to_string(),
                ));
            }
            let expected = expected_path_root.ok_or_else(|| {
                EngineError::InstallFailed(
                    "caller-supplied yt-dlp path routing is forbidden for this operation"
                        .to_string(),
                )
            })?;
            validate_managed_ytdlp_path_root(path_root, expected)?;
        }

        let value: Option<&str> = if path_root.is_some() {
            None
        } else if argument == "-o" || argument == "--output" {
            index += 1;
            let value = args.get(index).ok_or_else(|| {
                EngineError::InstallFailed(format!(
                    "yt-dlp output option {argument} is missing its managed attempt basename"
                ))
            })?;
            Some(value.as_str())
        } else if let Some(value) = argument.strip_prefix("--output=") {
            Some(value)
        } else if let Some(value) = argument.strip_prefix("-o=") {
            Some(value)
        } else if argument.starts_with("-o") && argument.len() > 2 {
            // yt-dlp/OptionParser accepts a compact short-option argument (`-oname`).
            Some(&argument[2..])
        } else if argument.starts_with('-')
            && !argument.starts_with("--")
            && argument.len() > 2
            && argument[2..].contains('o')
        {
            // Python optparse accepts clusters such as `-qoNAME`, where `o` consumes the
            // remainder. Engine commands never need ambiguous clusters, so fail closed.
            return Err(EngineError::InstallFailed(
                "yt-dlp output template must be an engine-owned attempt basename; output option hidden in a short-option cluster"
                    .to_string(),
            ));
        } else {
            None
        };
        if let Some(value) = value {
            validate_managed_ytdlp_output_basename(value)?;
        }
        index += 1;
    }
    if expected_path_root.is_some() && path_root_count != 1 {
        return Err(EngineError::InstallFailed(
            "managed yt-dlp download requires exactly one engine-owned path root".to_string(),
        ));
    }
    Ok(())
}

fn record_youtube_launch_command_receipt(
    paths: &AppPaths,
    job_id: Option<&str>,
    candidate_index: usize,
    prefix: &[String],
    args: &[String],
) {
    let Some(job_id) = job_id else {
        return;
    };
    if !args.iter().any(|arg| is_youtube_url(arg))
        && !args.iter().any(|arg| arg.contains("youtubepot-bgutilhttp"))
    {
        return;
    }
    let identity = youtube_protection::runtime_identity_for_paths(paths);
    let selected_engine = crate::download_engines::resolve_selected_engine(paths).ok();
    let policy = youtube_launch_policy_contexts()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(job_id)
        .cloned();
    let mut argv = prefix.to_vec();
    argv.extend(redacted_ytdlp_argv(args));
    let argv_digest = serde_json::to_vec(&argv)
        .ok()
        .map(|bytes| hex::encode_upper(Sha256::digest(bytes)));
    let mut details = downloader_causal_details(Some(job_id), candidate_index, None, None)
        .unwrap_or_else(|| serde_json::json!({"job_id": job_id}));
    if let Some(object) = details.as_object_mut() {
        object.insert("event_schema".to_string(), serde_json::json!(1));
        object.insert(
            "candidate_provenance".to_string(),
            serde_json::json!(selected_engine
                .as_ref()
                .map(|engine| match engine.kind {
                    crate::download_engines::DownloadEngineKind::PackagedYtDlp => "packaged_pinned",
                    crate::download_engines::DownloadEngineKind::ManagedYtDlp =>
                        "managed_generation",
                    crate::download_engines::DownloadEngineKind::CustomExecutable =>
                        "custom_generation",
                })
                .unwrap_or("unresolved")),
        );
        object.insert(
            "attempt_index".to_string(),
            serde_json::json!(candidate_index),
        );
        object.insert(
            "runtime_epoch".to_string(),
            serde_json::json!(identity.epoch),
        );
        object.insert(
            "yt_dlp_version".to_string(),
            serde_json::json!(selected_engine
                .as_ref()
                .map(|engine| engine.version.as_str())
                .or(identity.yt_dlp_version.as_deref())),
        );
        object.insert(
            "yt_dlp_sha256_hex".to_string(),
            serde_json::json!(selected_engine
                .as_ref()
                .map(|engine| engine.sha256_hex.as_str())
                .or(identity.yt_dlp_sha256_hex.as_deref())),
        );
        object.insert(
            "provider_version".to_string(),
            serde_json::json!(identity.provider_version),
        );
        object.insert(
            "node_exe_sha256_hex".to_string(),
            serde_json::json!(identity.node_exe_sha256_hex),
        );
        object.insert(
            "npm_cmd_sha256_hex".to_string(),
            serde_json::json!(identity.npm_cmd_sha256_hex),
        );
        object.insert(
            "provider_plugin_sha256_hex".to_string(),
            serde_json::json!(identity.provider_plugin_sha256_hex),
        );
        object.insert(
            "provider_server_sha256_hex".to_string(),
            serde_json::json!(identity.provider_server_sha256_hex),
        );
        object.insert(
            "provider_lock_sha256_hex".to_string(),
            serde_json::json!(identity.provider_lock_sha256_hex),
        );
        if let Some(policy) = policy {
            let baseline_json = serde_json::to_value(&policy.baseline).unwrap_or_default();
            let effective_json = serde_json::to_value(&policy.effective).unwrap_or_default();
            object.insert("operation".to_string(), serde_json::json!(policy.operation));
            object.insert(
                "auth_fingerprint".to_string(),
                serde_json::json!(policy.auth_fingerprint),
            );
            object.insert(
                "policy_runtime_epoch".to_string(),
                serde_json::json!(policy.runtime_epoch),
            );
            object.insert(
                "baseline_policy_id".to_string(),
                serde_json::json!(hex::encode_upper(Sha256::digest(
                    baseline_json.to_string().as_bytes()
                ))),
            );
            object.insert(
                "effective_policy_id".to_string(),
                serde_json::json!(hex::encode_upper(Sha256::digest(
                    effective_json.to_string().as_bytes()
                ))),
            );
            object.insert("baseline_policy".to_string(), baseline_json);
            object.insert("effective_policy".to_string(), effective_json);
        }
        object.insert("argument_count".to_string(), serde_json::json!(argv.len()));
        object.insert("redacted_argv".to_string(), serde_json::json!(argv));
        object.insert(
            "redacted_argv_sha256".to_string(),
            serde_json::json!(argv_digest),
        );
    }
    let _ = log_line(
        paths,
        job_id,
        "info",
        "youtube_ytdlp_command_launch_receipt",
        details.clone(),
    );
    append_engine_diagnostics_trace_row_best_effort(
        paths,
        "youtube_ytdlp_command_launch_receipt",
        "info",
        details,
    );
}

pub(crate) fn run_yt_dlp(
    paths: &AppPaths,
    args: &[String],
    job_id: Option<&str>,
    timeout_secs: u64,
    expected_path_root: Option<&Path>,
) -> Result<std::process::Output> {
    run_yt_dlp_output_mode(paths,args,job_id,timeout_secs,expected_path_root,false,None,None)
}

pub(crate) fn run_trial_yt_dlp(
    paths: &AppPaths,
    args: &[String],
    job_id: Option<&str>,
    timeout_secs: u64,
    expected_path_root: Option<&Path>,
    canceled: &dyn Fn() -> bool,
) -> Result<std::process::Output> {
    run_yt_dlp_output_mode(paths, args, job_id, timeout_secs, expected_path_root, false, Some(canceled), None)
}

fn run_yt_dlp_metadata_batch_with(
    paths: &AppPaths,
    args: &[String],
    job_id: Option<&str>,
    timeout_secs: u64,
    trial_canceled: Option<&dyn Fn() -> bool>,
    trial_youtube: Option<&crate::surreal_trial::SurrealTrial>,
) -> Result<std::process::Output> {
    if !args.iter().any(|arg| arg=="--skip-download") || args.iter().any(|arg| arg=="--no-simulate") {
        return Err(EngineError::InstallFailed("metadata batch must prohibit media transfer".into()));
    }
    run_yt_dlp_output_mode(paths,args,job_id,timeout_secs,None,true,trial_canceled,trial_youtube)
}

fn run_yt_dlp_output_mode(
    paths: &AppPaths,
    args: &[String],
    job_id: Option<&str>,
    timeout_secs: u64,
    expected_path_root: Option<&Path>,
    retain_metadata_failure_output: bool,
    trial_canceled: Option<&dyn Fn() -> bool>,
    trial_youtube: Option<&crate::surreal_trial::SurrealTrial>,
) -> Result<std::process::Output> {
    reject_forbidden_ytdlp_output_flags(args)?;
    // This check is deliberately before runtime bootstrap, receipts, or process creation.
    // Saved presets and retry arguments are untrusted at this final execution boundary.
    validate_managed_ytdlp_output_arguments(args, expected_path_root)?;
    // yt-dlp otherwise reads portable, user, and system configuration files before launch.
    // Those files can define another -o/-P or an alias that expands to one, bypassing validation
    // of the engine-owned argv. The managed execution boundary is intentionally config-isolated.
    let mut launch_args = Vec::with_capacity(args.len() + 2);
    launch_args.push("--ignore-config".to_string());
    if trial_canceled.is_some() {
        launch_args.push("--no-cache-dir".to_string());
    }
    let authenticated_trial_tiktok = trial_canceled.is_some()
        && args.iter().any(|arg| arg == "--cookies")
        && args.iter().any(|arg| is_tiktok_url(arg));
    if authenticated_trial_tiktok {
        launch_args.push("--no-plugin-dirs".to_string());
    }
    launch_args.extend(args.iter().cloned());
    let mut failures: Vec<String> = Vec::new();
    let mut candidates: Vec<(crate::download_engines::ResolvedDownloadEngine, Vec<String>)> =
        Vec::new();
    let protected_youtube = args.iter().any(|arg| is_youtube_url(arg))
        || args.iter().any(|arg| arg.contains("youtubepot-bgutilhttp"));
    let provider_required = args.iter().any(|arg| arg.contains("youtubepot-bgutilhttp"));
    let selected_result = if protected_youtube {
        verify_protected_youtube_runtime(paths, provider_required, trial_youtube)
    } else {
        crate::download_engines::resolve_selected_engine(paths)
    };
    match selected_result {
        Ok(engine) => {
            if authenticated_trial_tiktok
                && engine.kind == crate::download_engines::DownloadEngineKind::CustomExecutable
            {
                return Err(EngineError::InstallFailed(
                    "TikTok trial session requires packaged or managed yt-dlp".into(),
                ));
            }
            candidates.push((engine, Vec::new()));
        }
        Err(err) => {
            failures.push(format!("selected download engine is unavailable: {err}"));
        }
    }

    for (candidate_index, (engine, prefix)) in candidates.into_iter().enumerate() {
        let program_label = match engine.kind {
            crate::download_engines::DownloadEngineKind::PackagedYtDlp => "packaged_yt_dlp",
            crate::download_engines::DownloadEngineKind::ManagedYtDlp => "managed_yt_dlp",
            crate::download_engines::DownloadEngineKind::CustomExecutable => {
                "custom_download_engine"
            }
        };
        let mut cmd = cmd::command(&engine.program);
        cmd.args(&prefix);
        cmd.args(&launch_args);
        if protected_youtube {
            record_youtube_launch_command_receipt(
                paths,
                job_id,
                candidate_index,
                &prefix,
                &launch_args,
            );
        }
        emit_downloader_causal_event(
            paths,
            job_id,
            "downloader_launch",
            candidate_index,
            None,
            None,
            None,
        );
        let launch_started = std::time::Instant::now();
        let output = match trial_canceled {
            Some(canceled) => run_trial_provider_command(paths, &mut cmd, timeout_secs, canceled),
            None => run_yt_dlp_output_with_control(paths, &mut cmd, job_id, timeout_secs),
        };
        match output {
            Ok(output) => {
                if output.status.success() {
                    emit_downloader_causal_event(
                        paths,
                        job_id,
                        "downloader_outcome",
                        candidate_index,
                        Some("success"),
                        output.status.code(),
                        Some(launch_started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                    );
                    return Ok(output);
                }

                emit_downloader_causal_event(
                    paths,
                    job_id,
                    "downloader_outcome",
                    candidate_index,
                    Some("nonzero_exit"),
                    output.status.code(),
                    Some(launch_started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                );

                if retain_metadata_failure_output {
                    return Ok(output);
                }

                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let failure = format!(
                    "{program_label} failed (code={:?}): {}",
                    output.status.code(),
                    if stderr.is_empty() {
                        "unknown error"
                    } else {
                        stderr.as_str()
                    }
                );
                if expected_path_root.is_some() && job_id.is_some() && program_label != "custom_download_engine" {
                    let mut urls = args.iter().filter(|arg| {
                        arg.starts_with("https://") || arg.starts_with("http://")
                    });
                    if let (Some(url), None) = (urls.next(), urls.next()) {
                        if crate::media_retry_evidence::ytdlp_failure_verified(url, &output.stdout, &stderr) {
                            return Err(EngineError::RetryableVerifiedMedia(failure));
                        }
                    }
                }
                if yt_dlp_failure_should_stop(&failure) {
                    return Err(EngineError::InstallFailed(failure));
                }
                failures.push(failure);
                continue;
            }
            Err(CommandRunError::Spawn(e))
                if e.kind() == std::io::ErrorKind::Interrupted && job_runner_shutdown_requested() => {
                return Err(EngineError::JobInterruptedByShutdown);
            }
            Err(CommandRunError::Spawn(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                emit_downloader_causal_event(
                    paths,
                    job_id,
                    "downloader_outcome",
                    candidate_index,
                    Some("not_found"),
                    None,
                    Some(launch_started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                );
                continue;
            }
            Err(CommandRunError::Spawn(e)) => {
                emit_downloader_causal_event(
                    paths,
                    job_id,
                    "downloader_outcome",
                    candidate_index,
                    Some("spawn_failed"),
                    None,
                    Some(launch_started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                );
                failures.push(format!("{program_label} could not start: {e}"));
                continue;
            }
            Err(CommandRunError::Wait(e)) => {
                emit_downloader_causal_event(
                    paths,
                    job_id,
                    "downloader_outcome",
                    candidate_index,
                    Some("wait_failed"),
                    None,
                    Some(launch_started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                );
                failures.push(format!("{program_label} failed while running: {e}"));
                continue;
            }
            Err(CommandRunError::Canceled) => {
                let shutdown_requested = job_runner_shutdown_requested();
                emit_downloader_causal_event(
                    paths,
                    job_id,
                    "downloader_outcome",
                    candidate_index,
                    Some(if shutdown_requested { "shutdown_interrupted" } else { "canceled" }),
                    None,
                    Some(launch_started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                );
                return Err(yt_dlp_cancellation_error(shutdown_requested));
            }
            Err(CommandRunError::TimedOut(limit)) => {
                emit_downloader_causal_event(
                    paths,
                    job_id,
                    "downloader_outcome",
                    candidate_index,
                    Some("timed_out"),
                    None,
                    Some(launch_started.elapsed().as_millis().min(i64::MAX as u128) as i64),
                );
                failures.push(format!("{program_label} timed out after {limit}s"));
                continue;
            }
        }
    }

    if !failures.is_empty() {
        return Err(EngineError::InstallFailed(format!(
            "yt-dlp failed with all available executables: {}",
            summarize_yt_dlp_failures(&failures)
        )));
    }

    Err(EngineError::InstallFailed(if protected_youtube {
        "a verified selected download engine is required for protected YouTube work; unverified PATH/Python fallbacks are disabled"
            .to_string()
    } else {
        "a verified selected download engine is required for this webpage video link".to_string()
    }))
}

fn yt_dlp_failure_should_stop(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    if yt_dlp_is_rate_limit_error(&lower) {
        return false;
    }
    lower.contains(" error:")
        || lower.contains("unable to extract")
        || lower.contains("requested format is not available")
        || lower.contains("sign in to confirm")
        || lower.contains("unsupported url")
        || lower.contains("private video")
        || lower.contains("this video is unavailable")
}

#[derive(Debug, Clone)]
struct FlatPlaylistExpansion {
    entries: Vec<(String, Option<String>)>,
    items: Vec<FlatPlaylistItem>,
    source_title: Option<String>,
    source_complete: bool,
    unreadable_entries: usize,
    coverage_error: Option<String>,
}

#[derive(Debug, Clone)]
struct FlatPlaylistItem {
    source_url: String,
    media_id: Option<String>,
    title: Option<String>,
    uploader_id: Option<String>,
    uploader_name: Option<String>,
    published_at_ms: Option<i64>,
    thumbnail_url: Option<String>,
}

pub(crate) fn trial_youtube_refresh(
    paths: &AppPaths,
    store: &crate::surreal_trial::SurrealTrial,
    url: &str,
    desktop_cookie: Option<Option<&str>>,
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(playlist_index::TrialIndexProgress),
) -> Result<Vec<(String, Option<String>, Option<i64>)>> {
    if !is_youtube_flat_metadata_url(url) {
        return Err(EngineError::InstallFailed("Invalid YouTube channel or playlist URL".into()));
    }
    let standalone_cookie = desktop_cookie.is_none().then(|| resolve_global_youtube_auth_cookie(paths)).flatten();
    let cookie = desktop_cookie.unwrap_or(standalone_cookie.as_deref());
    trial_youtube_refresh_with_settings(paths, store, url, None, cookie, canceled, progress)
}

pub(crate) fn trial_legacy_youtube_refresh(
    paths: &AppPaths,
    store: &crate::surreal_trial::SurrealTrial,
    plan: &crate::surreal_desktop_legacy_refresh::LegacyYoutubeRefresh,
    cookie: Option<&str>,
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(playlist_index::TrialIndexProgress),
) -> Result<Vec<(String, Option<String>, Option<i64>)>> {
    if subscriptions::copied_youtube_refresh_url(&plan.url).as_deref() != Some(plan.url.as_str()) {
        return Err(EngineError::InstallFailed("The copied YouTube refresh source is invalid".into()));
    }
    if plan.requires_session && cookie.is_none() {
        return Err(EngineError::InstallFailed("This copied refresh requires an isolated YouTube session".into()));
    }
    trial_youtube_refresh_with_settings(paths, store, &plan.url, plan.max_items, cookie, canceled, progress)
}

fn trial_youtube_refresh_with_settings(
    paths: &AppPaths,
    store: &crate::surreal_trial::SurrealTrial,
    url: &str,
    max_items: Option<usize>,
    cookie: Option<&str>,
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(playlist_index::TrialIndexProgress),
) -> Result<Vec<(String, Option<String>, Option<i64>)>> {
    let settings = config::load_provider_transfer_settings(paths)?;
    let sleep_requests = settings.policy_for_track("youtube_recurring")
        .map(|policy| policy.sleep_requests_secs).unwrap_or(2);
    let mut args = playlist_index::flat_metadata_args(url, max_items);
    if sleep_requests > 0 {
        args.extend(["--sleep-requests".into(), sleep_requests.to_string()]);
    }
    append_flat_playlist_runtime_args(&mut args, url, |args| {
        append_yt_dlp_runtime_args_with(paths, args, url, cookie.is_some(), Some(store))
    })?;
    let cookie_file = cookie.map(|cookie| write_auth_cookie_as_netscape_temp_file(paths, url, cookie))
        .transpose()?;
    if let Some(path) = &cookie_file {
        args.extend(["--cookies".into(), path.to_string_lossy().into_owned()]);
    }
    let result = (|| {
        let output = run_trial_yt_dlp(paths, &args, None, YT_DLP_EXPAND_TIMEOUT_SECS, None, canceled)?;
        if let Some(error) = playlist_index::check_source_index_output(&output.stdout, &output.stderr)? {
            return Err(EngineError::InstallFailed(format!("YouTube source index is incomplete: {error}")));
        }
        playlist_index::resolve_trial_youtube_dates(
            paths, store, parse_flat_playlist_items(&output.stdout), cookie_file.as_deref(), sleep_requests, canceled,
            playlist_index::observed_source_title(url, &output.stdout), progress,
        )
    })();
    if let Some(path) = cookie_file {
        let _ = std::fs::remove_file(path);
    }
    result
}

pub(crate) fn copied_youtube_refresh_preset(
    paths: &AppPaths,
    plan: &crate::surreal_desktop_legacy_refresh::LegacyYoutubeRefresh,
) -> Result<config::DownloadPreset> {
    let preset = resolve_download_preset(paths, plan.preset_id.as_deref())?;
    if plan.preset_id.as_ref().is_some_and(|id| *id != preset.id) {
        return Err(EngineError::InstallFailed("The saved YouTube refresh preset is unavailable on the copy".into()));
    }
    Ok(preset)
}

pub(crate) fn copied_youtube_refresh_child_params(
    plan: &crate::surreal_desktop_legacy_refresh::LegacyYoutubeRefresh,
    preset: &config::DownloadPreset,
    url: &str,
    ordinal: u64,
    cohort_ms: i64,
) -> Result<String> {
    let browser = &plan.source_snapshot["use_browser_cookies"];
    Ok(serde_json::to_string(&DownloadDirectUrlParams {
        url: url.to_owned(),
        canonical_source_url: Some(url.to_owned()),
        provider_url_resolved_at_ms: None,
        provider: DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP.to_owned(),
        auth_cookie: None,
        output_subdir: None,
        output_dir: plan.output_dir.clone(),
        use_browser_cookies: browser.as_bool() == Some(true)
            || browser.as_i64().is_some_and(|value| value != 0),
        browser_cookie_source: plan.source_snapshot["browser_cookie_source"].as_str().map(str::to_owned),
        subscription_id: Some(plan.source_id.clone()),
        subscription_order: Some(ordinal),
        subscription_batch_created_at_ms: Some(cohort_ms),
        source_display_name: Some(plan.title.clone()),
        source_page_url: plan.source_snapshot["source_url"].as_str().map(str::to_owned),
        preset_id: Some(preset.id.clone()),
        output_path_template: Some(preset.path_template.clone()),
        filename_template: Some(preset.filename_template.clone()),
        format_preference: preset.format_preference.clone(),
        quality_preference: preset.quality_preference.clone(),
        yt_dlp_retries: preset.yt_dlp_retries,
        yt_dlp_fragment_retries: preset.yt_dlp_fragment_retries,
        yt_dlp_concurrent_fragments: preset.yt_dlp_concurrent_fragments,
        yt_dlp_limit_rate: preset.yt_dlp_limit_rate.clone(),
        yt_dlp_throttled_rate: preset.yt_dlp_throttled_rate.clone(),
        yt_dlp_file_access_retries: preset.yt_dlp_file_access_retries,
        yt_dlp_sleep_interval: preset.yt_dlp_sleep_interval,
        yt_dlp_sleep_requests: preset.yt_dlp_sleep_requests,
        subtitle_mode: preset.subtitle_mode.clone(),
    })?)
}

fn parse_flat_playlist_items(stdout: &[u8]) -> Vec<FlatPlaylistItem> {
    stdout
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
        .filter_map(|value| {
            let source_url = json_non_empty(&value, "webpage_url")
                .or_else(|| json_non_empty(&value, "original_url"))
                .or_else(|| {
                    json_non_empty(&value, "url").filter(|candidate| {
                        candidate.starts_with("https://") || candidate.starts_with("http://")
                    })
                })?;
            Some(FlatPlaylistItem {
                source_url,
                media_id: json_non_empty(&value, "id"),
                title: json_raw_non_empty(&value, "title"),
                uploader_id: json_non_empty(&value, "channel_id")
                    .or_else(|| json_non_empty(&value, "uploader_id")),
                uploader_name: json_raw_non_empty(&value, "channel")
                    .or_else(|| json_raw_non_empty(&value, "uploader")),
                published_at_ms: value
                    .get("timestamp")
                    .and_then(serde_json::Value::as_f64)
                    .map(|seconds| (seconds * 1000.0).round() as i64),
                thumbnail_url: json_non_empty(&value, "thumbnail"),
            })
        })
        .collect()
}

fn json_non_empty(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "NA")
        .map(str::to_string)
}

fn json_raw_non_empty(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.trim() != "NA")
        .map(str::to_string)
}

fn provider_service_for_flat_entry(value: &serde_json::Value, entry_url: &str) -> String {
    let extractor = json_non_empty(value, "extractor_key")
        .or_else(|| json_non_empty(value, "extractor"))
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extractor.contains("youtube")
        || entry_url.contains("youtu.be/")
        || entry_url.contains("youtube.com/")
    {
        "youtube".to_string()
    } else if extractor.contains("instagram") || entry_url.contains("instagram.com/") {
        "instagram".to_string()
    } else if extractor.contains("tiktok") || entry_url.contains("tiktok.com/") {
        "tiktok".to_string()
    } else {
        "other".to_string()
    }
}

fn ytdlp_provider_metadata_observation(
    value: &serde_json::Value,
    entry_url: &str,
    job_id: Option<&str>,
    source_subscription_id: Option<&str>,
    source_operation: &str,
) -> Option<provider_metadata::ProviderMetadataObservation> {
    let provider_media_id = json_non_empty(value, "id")?;
    let title = json_raw_non_empty(value, "title");
    let service = provider_service_for_flat_entry(value, entry_url);
    let media_id = library::canonical_media_source(entry_url)
        .filter(|source| source.service == service)
        .map(|source| source.media_id)
        .unwrap_or(provider_media_id);
    let provider_name = json_non_empty(value, "extractor")
        .or_else(|| json_non_empty(value, "extractor_key"))
        .unwrap_or_else(|| "yt-dlp".to_string());
    let published_at_ms = value
        .get("timestamp")
        .and_then(serde_json::Value::as_f64)
        .map(|seconds| (seconds * 1000.0).round() as i64);
    Some(provider_metadata::ProviderMetadataObservation {
        service,
        media_id,
        raw_title: title.clone(),
        uploader_id: json_non_empty(value, "uploader_id")
            .or_else(|| json_non_empty(value, "channel_id")),
        uploader_name: json_raw_non_empty(value, "uploader")
            .or_else(|| json_raw_non_empty(value, "channel")),
        canonical_url: json_non_empty(value, "webpage_url").or_else(|| Some(entry_url.to_string())),
        source_url: json_non_empty(value, "original_url").or_else(|| Some(entry_url.to_string())),
        published_at_ms,
        thumbnail_url: json_non_empty(value, "thumbnail"),
        provider_name,
        provider_version: Some(
            crate::pinned_dependency_manifest::manifest()
                .yt_dlp_windows
                .version
                .clone(),
        ),
        capability_epoch: 1,
        quality: if title.is_some() {
            provider_metadata::ProviderMetadataQuality::RemoteCanonical
        } else {
            provider_metadata::ProviderMetadataQuality::RemotePartial
        },
        source_operation: source_operation.to_string(),
        source_job_id: job_id.map(str::to_string),
        source_subscription_id: source_subscription_id.map(str::to_string),
        observed_at_ms: now_ms(),
    })
}

fn record_provider_metadata_item_rejection(
    paths: &AppPaths,
    job_id: Option<&str>,
    line_number: usize,
    error: &str,
    raw_bytes: usize,
) {
    let payload = serde_json::json!({
        "line_number": line_number,
        "error": error,
        "raw_bytes": raw_bytes,
    });
    if let Some(job_id) = job_id {
        let _ = log_line(
            paths,
            job_id,
            "error",
            "provider_metadata_json_item_rejected",
            payload,
        );
    } else {
        append_engine_diagnostics_trace_row_best_effort(
            paths,
            "provider_metadata_json_item_rejected",
            "error",
            payload,
        );
    }
}

fn ingest_ytdlp_download_metadata(
    paths: &AppPaths,
    stdout: &[u8],
    job_id: &str,
    requested_url: &str,
) -> Result<bool> {
    const POST_PREFIX: &[u8] = b"VV_MEDIA_POST:";
    const PRE_PREFIX: &[u8] = b"VV_MEDIA_PRE:";
    let mut pre_value = None;
    let mut post_value = None;
    let mut malformed_count = 0_usize;
    for (line_index, raw_line) in stdout.split(|byte| *byte == b'\n').enumerate() {
        let raw_line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        let (payload, is_post) = if let Some(payload) = raw_line.strip_prefix(POST_PREFIX) {
            (payload, true)
        } else if let Some(payload) = raw_line.strip_prefix(PRE_PREFIX) {
            (payload, false)
        } else {
            continue;
        };
        match serde_json::from_slice::<serde_json::Value>(payload) {
            Ok(value) if is_post => post_value = Some(value),
            Ok(value) => pre_value = Some(value),
            Err(error) => {
                malformed_count += 1;
                let _ = log_line(
                    paths,
                    job_id,
                    "error",
                    "provider_download_metadata_json_rejected",
                    serde_json::json!({
                        "line_number": line_index + 1,
                        "error": error.to_string(),
                        "raw_bytes": payload.len(),
                    }),
                );
            }
        }
    }
    let Some(value) = post_value.or(pre_value) else {
        if malformed_count > 0 {
            let _ = log_line(
                paths,
                job_id,
                "error",
                "provider_download_metadata_unavailable",
                serde_json::json!({"malformed_items": malformed_count}),
            );
        }
        return Ok(false);
    };
    let entry_url = json_non_empty(&value, "webpage_url")
        .or_else(|| json_non_empty(&value, "original_url"))
        .unwrap_or_else(|| requested_url.to_string());
    let source_subscription_id = sqlite::source_subscription_id_for_job(paths, job_id);
    let Some(observation) = ytdlp_provider_metadata_observation(
        &value,
        &entry_url,
        Some(job_id),
        source_subscription_id.as_deref(),
        "single_download",
    ) else {
        let _ = log_line(
            paths,
            job_id,
            "warning",
            "provider_download_metadata_identity_missing",
            serde_json::json!({"url": redact_url_for_log(requested_url)}),
        );
        return Ok(false);
    };
    provider_metadata::upsert_provider_metadata(paths, observation)?;
    Ok(true)
}

// WP-0256: stamp the enumerated video title onto each freshly-queued child download job so
// Jobs shows the real title immediately (not only after a successful download). Best-effort:
// only fills an empty target_title, matched by the job's download URL.
const JOB_TARGET_TITLE_CHUNK_SIZE: usize = 32;

fn prepare_job_target_titles<'a>(
    jobs: impl Iterator<Item = (&'a str, &'a str)>,
    title_by_url: &std::collections::HashMap<String, String>,
) -> Vec<(String, String)> {
    jobs.filter_map(|(id, raw)| {
        let params = serde_json::from_str::<DownloadDirectUrlParams>(raw).ok()?;
        let title = title_by_url.get(params.canonical_source_url.as_deref().unwrap_or(&params.url))?;
        Some((id.to_owned(), title.clone()))
    }).collect()
}

fn stamp_job_target_title_chunks(
    titles: &[(String, String)],
    mut apply: impl FnMut(&[(String, String)]) -> bool,
) {
    for chunk in titles.chunks(JOB_TARGET_TITLE_CHUNK_SIZE) {
        if !apply(chunk) { break; }
    }
}

fn expand_instagram_profile_media_targets(
    profile_url: &str,
    limit: usize,
    auth_cookie: Option<&str>,
) -> Result<Vec<DownloadTarget>> {
    let username = instagram_username_from_url(profile_url).ok_or_else(|| {
        EngineError::InstallFailed(format!(
            "invalid instagram profile URL: {}",
            redact_url_for_log(profile_url)
        ))
    })?;
    let profile_page_url = format!("https://www.instagram.com/{username}/");
    let profile_info_url =
        format!("https://i.instagram.com/api/v1/users/web_profile_info/?username={username}");

    let profile_info =
        download_instagram_json(&profile_info_url, auth_cookie, Some(&profile_page_url))?;
    let user_id = profile_info
        .get("data")
        .and_then(|v| v.get("user"))
        .and_then(|v| v.get("id"))
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| {
            EngineError::InstallFailed(format!(
                "instagram profile metadata missing user id for {}",
                redact_url_for_log(profile_url)
            ))
        })?;

    let target_limit = limit.max(1).min(MAX_DOWNLOAD_BATCH_URLS);
    let mut out: Vec<DownloadTarget> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut next_max_id: Option<String> = None;

    while out.len() < target_limit {
        let mut feed_url = format!("https://i.instagram.com/api/v1/feed/user/{user_id}/?count=12");
        if let Some(cursor) = next_max_id.as_deref() {
            if !cursor.trim().is_empty() {
                feed_url.push_str("&max_id=");
                feed_url.push_str(cursor.trim());
            }
        }

        let feed_json = download_instagram_json(&feed_url, auth_cookie, Some(&profile_page_url))?;
        let items = feed_json
            .get("items")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if items.is_empty() {
            break;
        }

        for item in items {
            for media_url in extract_instagram_item_media_urls(&item) {
                let normalized = normalize_direct_url(&media_url)?;
                if seen.insert(normalized.clone()) {
                    out.push(DownloadTarget {
                        url: normalized,
                        provider: DOWNLOAD_PROVIDER_DIRECT_HTTP,
                        canonical_source_url: None,
                    });
                    if out.len() >= target_limit {
                        break;
                    }
                }
            }
            if out.len() >= target_limit {
                break;
            }
        }

        if out.len() >= target_limit {
            break;
        }

        let more_available = feed_json
            .get("more_available")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        next_max_id = feed_json
            .get("next_max_id")
            .and_then(|v| v.as_str())
            .map(|v| v.to_string());
        if !more_available || next_max_id.as_deref().unwrap_or("").trim().is_empty() {
            break;
        }
    }

    Ok(out)
}

fn expand_instagram_post_media_targets(
    post_url: &str,
    auth_cookie: Option<&str>,
) -> Result<Vec<DownloadTarget>> {
    let shortcode = instagram_shortcode_from_url(post_url).ok_or_else(|| {
        EngineError::InstallFailed(format!(
            "invalid instagram post URL: {}",
            redact_url_for_log(post_url)
        ))
    })?;
    let media_id = instagram_shortcode_to_media_id(&shortcode).ok_or_else(|| {
        EngineError::InstallFailed(format!(
            "unable to decode instagram shortcode for {}",
            redact_url_for_log(post_url)
        ))
    })?;
    let info_url = format!("https://i.instagram.com/api/v1/media/{media_id}/info/");
    let payload = download_instagram_json(&info_url, auth_cookie, Some(post_url))?;

    let items = payload
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return Ok(Vec::new());
    }

    let mut out: Vec<DownloadTarget> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item in items {
        for media_url in extract_instagram_item_media_urls(&item) {
            let normalized = normalize_direct_url(&media_url)?;
            if seen.insert(normalized.clone()) {
                out.push(DownloadTarget {
                    url: normalized,
                    provider: DOWNLOAD_PROVIDER_DIRECT_HTTP,
                    canonical_source_url: None,
                });
            }
        }
    }

    Ok(out)
}

fn extract_instagram_item_media_urls(item: &serde_json::Value) -> Vec<String> {
    let media_type = item.get("media_type").and_then(|v| v.as_i64());
    if media_type == Some(8) {
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        if let Some(nodes) = item.get("carousel_media").and_then(|v| v.as_array()) {
            for node in nodes {
                if let Some(url) = extract_instagram_primary_media_url(node) {
                    if seen.insert(url.clone()) {
                        out.push(url);
                    }
                }
            }
        }
        return out;
    }

    extract_instagram_primary_media_url(item)
        .map(|value| vec![value])
        .unwrap_or_default()
}

fn extract_instagram_primary_media_url(item: &serde_json::Value) -> Option<String> {
    extract_best_instagram_candidate_url(item.get("video_versions").and_then(|v| v.as_array()))
        .or_else(|| {
            extract_best_instagram_candidate_url(
                item.get("image_versions2")
                    .and_then(|v| v.get("candidates"))
                    .and_then(|v| v.as_array()),
            )
        })
}

fn extract_best_instagram_candidate_url(
    candidates: Option<&Vec<serde_json::Value>>,
) -> Option<String> {
    let candidates = candidates?;
    let mut best_url: Option<String> = None;
    let mut best_score: i64 = -1;

    for candidate in candidates {
        let url = candidate.get("url").and_then(|v| v.as_str())?.trim();
        if url.is_empty() {
            continue;
        }
        let score = instagram_candidate_score(candidate);
        if score > best_score {
            best_score = score;
            best_url = Some(url.to_string());
        }
    }

    best_url
}

fn instagram_candidate_score(candidate: &serde_json::Value) -> i64 {
    let width = candidate.get("width").and_then(|v| v.as_i64()).unwrap_or(0);
    let height = candidate
        .get("height")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let width = width.max(0);
    let height = height.max(0);
    width.saturating_mul(height)
}

fn download_instagram_json(
    url: &str,
    auth_cookie: Option<&str>,
    referer: Option<&str>,
) -> Result<serde_json::Value> {
    let agent = build_http_agent(25);
    let mut request = agent
        .get(url)
        .header("X-IG-App-ID", INSTAGRAM_API_APP_ID)
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Accept", "application/json");
    if let Some(ref_url) = referer {
        let trimmed = ref_url.trim();
        if !trimmed.is_empty() {
            request = request.header("Referer", trimmed);
        }
    }
    if let Some(cookie) = auth_cookie {
        let trimmed = cookie.trim();
        if !trimmed.is_empty() {
            request = request.header("Cookie", trimmed);
        }
    }

    let mut response = request.call().map_err(|err| {
        EngineError::InstallFailed(format!(
            "instagram api request failed for {}: {err}",
            redact_url_for_log(url)
        ))
    })?;
    let status = response.status().as_u16();
    if status >= 400 {
        return Err(EngineError::InstallFailed(format!(
            "instagram api http {status} for {}",
            redact_url_for_log(url)
        )));
    }

    let mut body = String::new();
    response
        .body_mut()
        .as_reader()
        .take(4 * 1024 * 1024)
        .read_to_string(&mut body)?;
    if body.trim().is_empty() {
        return Err(EngineError::InstallFailed(format!(
            "instagram api returned empty body for {}",
            redact_url_for_log(url)
        )));
    }

    serde_json::from_str(&body).map_err(|err| {
        EngineError::InstallFailed(format!(
            "instagram api returned invalid json for {}: {err}",
            redact_url_for_log(url)
        ))
    })
}

#[cfg(not(feature = "surreal_only"))]
fn resolve_downloads_dir_for_job(
    paths: &AppPaths,
    job_id: &str,
    output_dir: Option<&str>,
    output_subdir: Option<&str>,
) -> Result<PathBuf> {
    download_destination::resolve(paths, Some(job_id), output_dir, output_subdir)
}

fn ensure_download_destination(dir: &Path) -> Result<()> {
    match crate::paths::probe_path_bounded(dir, Duration::from_secs(3)) {
        crate::paths::BoundedPathKind::Directory => return Ok(()),
        crate::paths::BoundedPathKind::File => return Err(EngineError::InstallFailed(format!(
            "download output path is not a folder: {}", dir.display()
        ))),
        crate::paths::BoundedPathKind::Unreachable => return Err(EngineError::InstallFailed(format!(
            "{}: {}", root_rebind::DESTINATION_NOT_RESPONDING, dir.display()
        ))),
        crate::paths::BoundedPathKind::Missing => {}
    }
    crate::paths::ensure_directory_bounded(dir, Duration::from_secs(3)).map_err(|error| {
        EngineError::InstallFailed(format!("{}: {} ({error})",
            root_rebind::DESTINATION_NOT_RESPONDING, dir.display()))
    })
}

fn ensure_default_download_subdirs(base_dir: &Path) -> Result<()> {
    for subdir in [
        DEFAULT_VIDEO_OUTPUT_SUBDIR,
        DEFAULT_INSTAGRAM_OUTPUT_SUBDIR,
        DEFAULT_IMAGES_OUTPUT_SUBDIR,
        DEFAULT_LOCALIZATION_OUTPUT_SUBDIR,
    ] {
        std::fs::create_dir_all(base_dir.join(subdir))?;
    }
    Ok(())
}

fn default_job_folder_name(job_id: &str) -> String {
    let suffix = &job_id[..job_id.len().min(12)];
    format!("job_{}_{}", now_ms(), suffix)
}

fn normalize_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn normalize_positive_u32(value: u32, fallback: u32) -> u32 {
    if value == 0 {
        fallback
    } else {
        value
    }
}

fn parse_quality_limit(value: &str) -> Option<u32> {
    let lowered = value.to_ascii_lowercase();
    let parsed = if let Some(rest) = lowered.strip_suffix('p') {
        rest.trim().parse::<u32>().ok()
    } else {
        lowered.trim().parse::<u32>().ok()
    }?;
    if parsed < 144 || parsed > 4320 {
        return None;
    }
    Some(parsed)
}

fn replace_template_var(template: &str, var: &str, replacement: &str) -> String {
    template.replace(var, replacement)
}

fn sanitize_template_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric()
            || matches!(ch, '-' | '_' | '.' | '/' | '\\' | '%' | '(' | ')')
        {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out
}

fn convert_download_template_to_ytdlp(value: &str) -> String {
    let mut out = value.to_string();
    out = replace_template_var(&out, "{provider}", "%(extractor)s");
    out = replace_template_var(&out, "{channel}", "%(channel)s");
    out = replace_template_var(&out, "{playlist}", "%(playlist)s");
    out = replace_template_var(&out, "{upload_date}", "%(upload_date)s");
    out = replace_template_var(&out, "{title}", "%(title).80B");
    out = replace_template_var(&out, "{id}", "%(id)s");
    sanitize_template_literal(&out)
}

fn managed_ytdlp_template_basename_fragment(value: &str, label: &str) -> Result<String> {
    let value = value.trim();
    let bytes = value.as_bytes();
    let normalized = value.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let rooted_or_prefixed = normalized.starts_with('/')
        || lower.starts_with("//?/")
        || lower.starts_with("//./")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || value.contains(':');
    if value.is_empty()
        || value.contains('\0')
        || rooted_or_prefixed
        || normalized
            .split('/')
            .any(|component| component == "." || component == "..")
    {
        return Err(EngineError::InstallFailed(format!(
            "{label} cannot contain a rooted path, device/drive prefix, or dot traversal"
        )));
    }
    // Ordinary grouping separators from legacy presets are flattened. yt-dlp receives only a
    // basename inside the engine-owned attempt directory; stable publication decides the final
    // destination after validation.
    let flattened = normalized
        .split('/')
        .filter(|component| !component.is_empty())
        .map(convert_download_template_to_ytdlp)
        .collect::<Vec<_>>()
        .join("_");
    validate_managed_ytdlp_output_basename(&flattened)?;
    Ok(flattened)
}

fn build_yt_dlp_output_template(
    job_id: &str,
    output_path_template: Option<&str>,
    filename_template: Option<&str>,
) -> Result<String> {
    build_yt_dlp_output_template_for_attempt(job_id, output_path_template, filename_template, None)
}

fn build_yt_dlp_output_template_for_attempt(
    job_id: &str,
    output_path_template: Option<&str>,
    filename_template: Option<&str>,
    attempt_marker: Option<&str>,
) -> Result<String> {
    // Keep the legacy channel/uploader naming signal, but only as part of the single staging
    // basename. No saved path template is allowed to choose directories inside or outside the
    // engine-owned attempt root.
    // Exactly "." means use the resolved subscription destination, not a path component.
    let path_template = normalize_non_empty(output_path_template)
        .map(|value| if value == "." { Ok(String::new()) } else {
            managed_ytdlp_template_basename_fragment(&value, "output path template")
        })
        .transpose()?
        .unwrap_or_else(|| "%(channel,uploader|misc)s".to_string());

    let mut file_template = normalize_non_empty(filename_template)
        .map(|value| managed_ytdlp_template_basename_fragment(&value, "filename template"))
        .transpose()?
        .unwrap_or_else(|| "%(title).80B_%(id)s".to_string());
    if !file_template.contains("%(id)") {
        file_template.push_str("_%(id)s");
    }

    let suffix = &job_id[..job_id.len().min(8)];
    let attempt_suffix = attempt_marker
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("_vvattempt-{value}"))
        .unwrap_or_default();
    let prefix = if path_template.is_empty() { String::new() } else { format!("{path_template}_") };
    let template = format!("{prefix}{file_template}_{suffix}{attempt_suffix}.%(ext)s");
    validate_managed_ytdlp_output_basename(&template)?;
    Ok(template)
}

fn stable_yt_dlp_relative_output(
    relative_output: &Path,
    job_id: &str,
    attempt_marker: &str,
) -> Result<PathBuf> {
    if relative_output.is_absolute()
        || relative_output
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(EngineError::InstallFailed(
            "yt-dlp output identity escaped its owned attempt staging root".to_string(),
        ));
    }
    let file_name = relative_output
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "yt-dlp output did not have a UTF-8 filename for stable publication".to_string(),
            )
        })?;
    let extension = relative_output
        .extension()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "yt-dlp output did not have an extension for stable publication".to_string(),
            )
        })?;
    let stem = relative_output
        .file_stem()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            EngineError::InstallFailed(
                "yt-dlp output did not have a filename stem for stable publication".to_string(),
            )
        })?;
    let job_suffix = &job_id[..job_id.len().min(8)];
    let ownership_suffix = format!("_{job_suffix}_vvattempt-{attempt_marker}");
    let stable_stem = stem.strip_suffix(&ownership_suffix).ok_or_else(|| {
        EngineError::InstallFailed(format!(
            "yt-dlp output filename did not carry the current attempt identity: {file_name}"
        ))
    })?;
    let mut stable = relative_output
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    stable.push(format!("{stable_stem}.{extension}"));
    Ok(stable)
}

const MANAGED_PUBLICATION_RECEIPT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManagedPublicationReceipt {
    schema_version: u32,
    identity: String,
    provider: String,
    source_fingerprint: String,
    source_job_id: String,
    path: String,
    state: String,
    expectations: ManagedMkvExpectations,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn managed_publication_identity(provider: &str, url: &str) -> (String, String) {
    let mut hasher = Sha256::new();
    hasher.update(provider.trim().as_bytes());
    hasher.update([0]);
    hasher.update(url.trim().as_bytes());
    let fingerprint = hex::encode(hasher.finalize());
    (format!("managed-publication-{fingerprint}"), fingerprint)
}

fn managed_publication_receipt_path(paths: &AppPaths, identity: &str) -> Result<PathBuf> {
    let fingerprint = identity
        .strip_prefix("managed-publication-")
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| {
            EngineError::InstallFailed("managed publication identity was invalid".to_string())
        })?;
    let dir = paths.config_dir().join("managed_output_publications");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(format!("managed-publication-{fingerprint}.json")))
}

fn write_managed_publication_receipt(
    paths: &AppPaths,
    receipt: &ManagedPublicationReceipt,
) -> Result<()> {
    let path = managed_publication_receipt_path(paths, &receipt.identity)?;
    persistence::atomic_write_text(
        &path,
        &format!("{}\n", serde_json::to_string_pretty(receipt)?),
    )?;
    Ok(())
}

fn load_managed_publication_receipt(
    paths: &AppPaths,
    provider: &str,
    url: &str,
) -> Result<Option<ManagedPublicationReceipt>> {
    let (identity, source_fingerprint) = managed_publication_identity(provider, url);
    let path = managed_publication_receipt_path(paths, &identity)?;
    if !path.is_file() {
        return Ok(None);
    }
    let receipt: ManagedPublicationReceipt = serde_json::from_slice(&std::fs::read(&path)?)?;
    if receipt.schema_version != MANAGED_PUBLICATION_RECEIPT_SCHEMA_VERSION
        || receipt.identity != identity
        || receipt.source_fingerprint != source_fingerprint
        || receipt.provider != provider
    {
        return Err(EngineError::InstallFailed(format!(
            "managed publication receipt identity mismatch: {}",
            path.to_string_lossy()
        )));
    }
    Ok(Some(receipt))
}

fn recover_managed_publication(
    paths: &AppPaths,
    provider: &str,
    url: &str,
    trial: Option<(Option<&Path>, &dyn Fn() -> bool)>,
) -> Result<Option<PathBuf>> {
    let Some(receipt) = load_managed_publication_receipt(paths, provider, url)? else {
        return Ok(None);
    };
    if !matches!(
        receipt.state.as_str(),
        "publishing" | "published" | "imported"
    ) {
        return Err(EngineError::InstallFailed(format!(
            "managed publication receipt has unsupported state: {}",
            receipt.state
        )));
    }
    let stored = PathBuf::from(&receipt.path);
    if let Some((None, canceled)) = trial {
        // Installed SurrealDB worker: the receipt may predate the migration and name any saved
        // library folder, so resolve it exactly as the SQLite path does. Existing bytes are
        // only validated here, never deleted.
        let resolved = root_rebind::resolve_active_alias_path(paths, &stored, false)?;
        if !resolved.is_file() {
            return Ok(None);
        }
        validate_managed_mkv_output_with_cancel(paths, &resolved, &receipt.expectations, canceled, false)?;
        return Ok(Some(resolved));
    }
    if let Some((Some(root), canceled)) = trial {
        if !stored.starts_with(root) {
            return Err(EngineError::InstallFailed(
                "Trial publication receipt points outside its isolated output directory".into(),
            ));
        }
        let resolved = match stored.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if !resolved.starts_with(root) {
            return Err(EngineError::InstallFailed(
                "Trial publication receipt points outside its isolated output directory".into(),
            ));
        }
        validate_managed_mkv_output_with_cancel(paths, &resolved, &receipt.expectations, canceled, false)?;
        return Ok(Some(resolved));
    }
    let resolved = root_rebind::resolve_active_alias_path(paths, &stored, false)?;
    if !resolved.is_file() {
        // The durable receipt is recovery evidence, not a tombstone. If the operator later
        // removes or relocates the artifact, a deliberate redownload must be able to replace
        // this stale projection. Existing bytes are never deleted here.
        return Ok(None);
    }
    validate_managed_mkv_output(paths, &resolved, &receipt.expectations)?;
    Ok(Some(resolved))
}

fn mark_managed_publication_imported(
    paths: &AppPaths,
    provider: &str,
    url: &str,
    imported_path: &Path,
) -> Result<()> {
    let Some(mut receipt) = load_managed_publication_receipt(paths, provider, url)? else {
        return Ok(());
    };
    let expected_path =
        root_rebind::resolve_active_alias_path(paths, Path::new(&receipt.path), false)?;
    if expected_path != imported_path {
        return Err(EngineError::InstallFailed(
            "managed publication import path did not match its durable receipt".to_string(),
        ));
    }
    receipt.state = "imported".to_string();
    receipt.updated_at_ms = now_ms();
    write_managed_publication_receipt(paths, &receipt)
}

pub(crate) fn resolve_download_preset(
    paths: &AppPaths,
    requested_preset_id: Option<&str>,
) -> Result<config::DownloadPreset> {
    let presets = config::load_download_presets_config(paths)?;
    let mut presets_list = presets.presets;
    let target_id = requested_preset_id
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| presets.default_preset_id.clone());

    if let Some(id) = target_id {
        if let Some(index) = presets_list.iter().position(|preset| preset.id == id) {
            return Ok(presets_list.remove(index));
        }
    }

    presets_list
        .into_iter()
        .next()
        .ok_or_else(|| EngineError::InstallFailed("no download presets configured".to_string()))
}

fn build_http_agent(timeout_secs: u64) -> ureq::Agent {
    build_media_http_agent(timeout_secs, false)
}

fn build_media_http_agent(timeout_secs: u64, exact_only: bool) -> ureq::Agent {
    let mut config = ureq::Agent::config_builder();
    config = config
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(timeout_secs.max(1))))
        .user_agent(DEFAULT_HTTP_USER_AGENT);
    if exact_only {
        config = config.proxy(None).max_redirects(0);
    }
    config.build().into()
}

fn call_get_with_cookie(
    agent: &ureq::Agent,
    url: &str,
    auth_cookie: Option<&str>,
) -> std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut request = agent.get(url);
    if let Some(cookie) = auth_cookie {
        let trimmed = cookie.trim();
        if !trimmed.is_empty() {
            request = request.header("Cookie", trimmed);
        }
    }
    request.call()
}

fn verify_partial_http_media(
    paths: &AppPaths,
    temp_path: &Path,
    content_type: &str,
    prefix: &[u8],
    should_cancel: impl Fn() -> bool,
) -> bool {
    if is_non_media_response(content_type, prefix) || looks_like_stream_manifest(content_type, prefix) {
        return false;
    }
    let demuxer = detected_image_extension(content_type, prefix)
        .and_then(image_demuxer)
        .or_else(|| (!content_type.starts_with("image/"))
            .then(|| crate::media_retry_evidence::partial_video_demuxer(prefix))
            .flatten());
    let Some(demuxer) = demuxer else { return false; };
    let mut probe = cmd::command(paths.ffprobe_cmd());
    probe.args([
        "-v", "error", "-protocol_whitelist", "file", "-f", demuxer,
        "-probesize", "65536", "-analyzeduration", "2000000",
        "-show_entries", "stream=codec_type,codec_name,width,height:stream_disposition=attached_pic",
        "-of", "json",
    ]).arg(temp_path);
    cmd::run_owned_output(&mut probe, Duration::from_secs(5), should_cancel)
        .is_ok_and(|output| output.status.success() && crate::media_retry_evidence::probed_video(&output.stdout))
}

fn image_demuxer(extension: &str) -> Option<&'static str> {
    match extension {
        "jpg" => Some("jpeg_pipe"),
        "png" => Some("png_pipe"),
        "gif" => Some("gif"),
        "webp" => Some("webp_pipe"),
        "avif" => Some("mov"),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum TrialAssetKind {
    Video,
    Image,
}

enum DirectMediaControl<'a> {
    Job,
    Trial(&'a dyn Fn() -> bool, TrialAssetKind),
}

impl DirectMediaControl<'_> {
    fn trial(&self) -> bool {
        matches!(self, Self::Trial(..))
    }

    fn accepts_media_kind(&self, is_image: bool) -> bool {
        match self {
            Self::Job => true,
            Self::Trial(_, kind) => is_image == matches!(kind, TrialAssetKind::Image),
        }
    }

    fn canceled(&self, paths: &AppPaths, job_id: &str) -> Result<bool> {
        match self {
            Self::Job => sqlite::is_canceled(paths, job_id),
            Self::Trial(cancel, _) => Ok(cancel()),
        }
    }

    fn interrupted(&self) -> bool {
        match self {
            Self::Job => job_runner_shutdown_requested(),
            Self::Trial(cancel, _) => cancel(),
        }
    }

    fn probe_canceled(&self) -> bool {
        match self {
            Self::Job => external_command_cancel_requested(),
            Self::Trial(cancel, _) => cancel(),
        }
    }
}

pub(crate) fn transfer_trial_video(
    paths: &AppPaths,
    url: &str,
    job_id: &str,
    output_dir: &Path,
    cancel: impl Fn() -> bool,
) -> Result<PathBuf> {
    transfer_trial_provider_asset(paths, url, job_id, output_dir, &cancel, TrialAssetKind::Video)
}

pub(crate) fn transfer_trial_direct_video(
    paths: &AppPaths,
    url: &str,
    job_id: &str,
    output_dir: &Path,
    cancel: impl Fn() -> bool,
    allowed: impl Fn(&str) -> bool,
) -> Result<PathBuf> {
    let direct_error = match transfer_trial_video(paths, url, job_id, output_dir, &cancel) {
        Ok(path) => return Ok(path),
        Err(error @ (EngineError::JobInterruptedByShutdown | EngineError::RetryableVerifiedMedia(_))) => return Err(error),
        Err(error) => error,
    };
    let control = DirectMediaControl::Trial(&cancel, TrialAssetKind::Video);
    let mut last_error = direct_error;
    for candidate in discover_embedded_media_urls(paths, job_id, url, None, &control, allowed)? {
        if candidate == url { continue; }
        match transfer_trial_video(paths, &candidate, job_id, output_dir, &cancel) {
            Ok(path) => return Ok(path),
            Err(error @ (EngineError::JobInterruptedByShutdown | EngineError::RetryableVerifiedMedia(_))) => return Err(error),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

pub(crate) fn transfer_trial_provider_asset(
    paths: &AppPaths,
    url: &str,
    job_id: &str,
    output_dir: &Path,
    cancel: &dyn Fn() -> bool,
    kind: TrialAssetKind,
) -> Result<PathBuf> {
    let parsed = Url::parse(url)
        .map_err(|_| EngineError::InstallFailed("invalid direct media URL".into()))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || job_id.is_empty()
        || !job_id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(EngineError::InstallFailed("invalid direct media target or job ID".into()));
    }
    transfer_direct_media_asset(
        paths,
        url,
        true,
        job_id,
        None,
        || Ok(output_dir.to_path_buf()),
        DirectMediaControl::Trial(cancel, kind),
    )
}

fn validate_trial_image(
    paths: &AppPaths,
    path: &Path,
    extension: &str,
    control: &DirectMediaControl<'_>,
) -> Result<()> {
    let demuxer = image_demuxer(extension)
        .ok_or_else(|| EngineError::InstallFailed("unsupported image format".into()))?;
    let mut command = cmd::command(paths.ffmpeg_cmd());
    command.args(["-nostdin", "-v", "error", "-xerror", "-protocol_whitelist", "file", "-f", demuxer, "-i"])
        .arg(path).args(["-map", "0:v:0", "-frames:v", "1", "-f", "null", "-"]);
    let output = cmd::run_owned_output(&mut command, Duration::from_secs(20), || control.probe_canceled())
        .map_err(|error| if control.interrupted() {
            EngineError::JobInterruptedByShutdown
        } else {
            error.into()
        })?;
    if !output.status.success() {
        return Err(EngineError::InstallFailed("downloaded image did not decode".into()));
    }
    Ok(())
}

fn transfer_direct_media_asset(
    paths: &AppPaths,
    url: &str,
    exact_http_target: bool,
    job_id: &str,
    auth_cookie: Option<&str>,
    destination: impl FnOnce() -> Result<PathBuf>,
    control: DirectMediaControl<'_>,
) -> Result<PathBuf> {
    if control.canceled(paths, job_id)? {
        return Err(direct_download_cancellation_error(control.interrupted()));
    }

    let request_url = strip_range_query_params(url);
    let downloads_dir = destination()?;
    std::fs::create_dir_all(&downloads_dir)?;

    let agent = build_media_http_agent(60, control.trial());
    let mut response = call_get_with_cookie(&agent, &request_url, auth_cookie).map_err(|err| {
        if control.interrupted() {
            return EngineError::JobInterruptedByShutdown;
        }
        EngineError::InstallFailed(format!(
            "request failed for {}: {err}",
            redact_url_for_log(url)
        ))
    })?;

    let status = response.status().as_u16();
    if status >= 400 || (control.trial() && status != 200) {
        return Err(EngineError::InstallFailed(format!(
            "http {status} for {}",
            redact_url_for_log(url)
        )));
    }
    let exact_response = exact_http_target && (200..300).contains(&status) &&
        crate::media_retry_evidence::exact_response_uri(
            &request_url, &ureq::ResponseExt::get_uri(&response).to_string(),
        );

    let total_bytes = header_string(&response, "content-length").parse::<u64>().ok().filter(|bytes| *bytes > 0);
    let content_type = header_string(&response, "content-type");
    let attempt_id = Uuid::new_v4();
    let temp_name = format!(
        ".download_{}.{}.part",
        &job_id[..job_id.len().min(8)],
        attempt_id,
    );
    let temp_path = downloads_dir.join(temp_name);

    let mut output = std::fs::File::create(&temp_path)?;
    let mut body_reader = response.body_mut().as_reader();
    let mut buf = [0_u8; 64 * 1024];
    let mut sniff_prefix = Vec::with_capacity(DIRECT_DOWNLOAD_SNIFF_BYTES);
    let mut bytes_written: u64 = 0;
    let transfer_started = Instant::now();
    let mut last_activity = None::<Instant>;
    if !control.trial() {
        crate::job_activity::observe(paths,job_id,"downloading","Receiving media bytes",Some(&serde_json::json!({"downloaded_bytes":0,"total_bytes":total_bytes})),None);
    }

    loop {
        if control.canceled(paths, job_id)? {
            drop(output);
            let _ = std::fs::remove_file(&temp_path);
            return Err(direct_download_cancellation_error(control.interrupted()));
        }

        let read = match body_reader.read(&mut buf) {
            Ok(read) => read,
            Err(error) => {
                drop(output);
                let verified = exact_response
                    && !control.interrupted()
                    && control.accepts_media_kind(detected_image_extension(&content_type, &sniff_prefix).is_some())
                    && crate::media_retry_evidence::transient_body_error(&error)
                    && verify_partial_http_media(paths, &temp_path, &content_type, &sniff_prefix,
                        || control.canceled(paths, job_id).unwrap_or(true));
                let _ = std::fs::remove_file(&temp_path);
                if control.interrupted() {
                    return Err(EngineError::JobInterruptedByShutdown);
                }
                let message = format!("failed reading response body for {}: {error}", redact_url_for_log(url));
                return Err(if verified {
                    EngineError::RetryableVerifiedMedia(message)
                } else {
                    EngineError::InstallFailed(message)
                });
            }
        };
        if control.interrupted() {
            drop(output);
            let _ = std::fs::remove_file(&temp_path);
            return Err(EngineError::JobInterruptedByShutdown);
        }
        if read == 0 {
            break;
        }

        if sniff_prefix.len() < DIRECT_DOWNLOAD_SNIFF_BYTES {
            let take = (DIRECT_DOWNLOAD_SNIFF_BYTES - sniff_prefix.len()).min(read);
            sniff_prefix.extend_from_slice(&buf[..take]);
        }

        output.write_all(&buf[..read]).map_err(|err| {
            let _ = std::fs::remove_file(&temp_path);
            EngineError::InstallFailed(format!(
                "failed writing media file for {}: {err}",
                redact_url_for_log(url)
            ))
        })?;
        bytes_written = bytes_written.saturating_add(read as u64);
        let now = Instant::now();
        if !control.trial()
            && last_activity.is_none_or(|last| now.duration_since(last) >= Duration::from_millis(200))
        {
            let elapsed = transfer_started.elapsed().as_secs_f64();
            let speed = (elapsed > 0.0).then(|| bytes_written as f64 / elapsed);
            let remaining = total_bytes.filter(|total| *total >= bytes_written).map(|total| total - bytes_written);
            let eta = remaining.zip(speed).filter(|(_,speed)| *speed > 0.0).map(|(remaining,speed)| remaining as f64 / speed);
            crate::job_activity::observe(paths,job_id,"downloading","Receiving media bytes",Some(&serde_json::json!({
                "downloaded_bytes":bytes_written,"total_bytes":total_bytes,"speed":speed,"eta":eta
            })),None);
            last_activity = Some(now);
        }

    }
    if !control.trial() {
        crate::job_activity::observe(paths,job_id,"processing","Transfer finished; validating and preparing saved media",None,None);
    }
    output.flush()?;
    drop(output);

    if bytes_written == 0 {
        let _ = std::fs::remove_file(&temp_path);
        return Err(EngineError::InstallFailed(format!(
            "downloaded file is empty for {}",
            redact_url_for_log(url)
        )));
    }

    if is_non_media_response(&content_type, &sniff_prefix)
        || looks_like_stream_manifest(&content_type, &sniff_prefix)
    {
        let _ = std::fs::remove_file(&temp_path);
        return Err(EngineError::InstallFailed(format!(
            "URL did not resolve to a direct media file: {}",
            redact_url_for_log(url)
        )));
    }

    let image_extension = detected_image_extension(&content_type, &sniff_prefix);
    if !control.accepts_media_kind(image_extension.is_some()) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(EngineError::InstallFailed(if image_extension.is_some() {
            "direct video URL returned an image".into()
        } else {
            "direct image URL did not return a recognized image".into()
        }));
    }
    if let Some(extension) = image_extension {
        if control.trial() {
            if let Err(error) = validate_trial_image(paths, &temp_path, extension, &control) {
                let _ = std::fs::remove_file(&temp_path);
                return Err(error);
            }
        }
        let final_path = downloads_dir.join(suggested_image_download_filename(
            &request_url,
            job_id,
            extension,
        ));
        let output_guard = ManagedOutputGuard::acquire_for_profile(&final_path, control.trial())?;
        if final_path.exists() {
            if control.trial() {
                let result = validate_trial_image(paths, &final_path, extension, &control);
                let _ = std::fs::remove_file(&temp_path);
                return result.map(|_| final_path);
            }
            let existing = std::fs::read(&final_path)?;
            if detected_image_extension("", &existing).is_some() {
                let _ = std::fs::remove_file(&temp_path);
                return Ok(final_path);
            }
            return Err(EngineError::InstallFailed(format!(
                "managed image destination already exists but is not a recognized image: {}; staging retained at {}",
                final_path.to_string_lossy(),
                temp_path.to_string_lossy()
            )));
        }
        output_guard.publish(&temp_path)?;
        if !control.trial() {
            let _ = log_line(
                paths,
                job_id,
                "info",
                "direct_http_image_validated",
                serde_json::json!({
                    "path": &final_path,
                    "content_type": content_type,
                    "bytes": bytes_written,
                }),
            );
        }
        return Ok(final_path);
    }

    let filename = suggested_download_filename(&request_url, job_id);
    let final_path = downloads_dir.join(filename);
    let output_guard = ManagedOutputGuard::acquire_for_profile(&final_path, control.trial())?;

    let source_probe = ffmpeg::probe_with_cancel(paths, &temp_path, || control.probe_canceled()).map_err(|err| {
        let err = direct_download_child_error(err, control.interrupted());
        if matches!(err, EngineError::JobInterruptedByShutdown) {
            return err;
        }
        EngineError::InstallFailed(format!(
            "downloaded file from {} is not valid playable media: {err}; staging retained at {}",
            redact_url_for_log(url),
            temp_path.to_string_lossy()
        ))
    })?;
    if source_probe.video_stream_count == 0 {
        return Err(EngineError::InstallFailed(format!(
            "downloaded media from {} has no video stream; staging retained at {}",
            redact_url_for_log(url),
            temp_path.to_string_lossy()
        )));
    }

    if final_path.exists() {
        let validation = validate_managed_mkv_output_with_cancel(
            paths,
            &final_path,
            &expectations_from_probe(&source_probe),
            || control.probe_canceled(),
            !control.trial(),
        )
        .map_err(|err| direct_download_child_error(err, control.interrupted()));
        if let Err(err @ EngineError::JobInterruptedByShutdown) = validation {
            return Err(err);
        }
        if validation.is_ok() {
            // A retry of the same job may encounter its previously validated final artifact.
            // Reuse it without overwriting managed media.
            let _ = std::fs::remove_file(&temp_path);
            return Ok(final_path);
        }
        return Err(EngineError::InstallFailed(format!(
            "managed MKV destination already exists but failed validation: {}; staging retained at {}",
            final_path.to_string_lossy(),
            temp_path.to_string_lossy()
        )));
    }

    // Keep the staging name independent from the provider-derived destination name. Repeating a
    // long signed CDN basename plus a UUID crossed the legacy Windows path boundary even when the
    // final managed path itself was valid.
    let muxing_path = final_path.with_file_name(format!(
        ".mux_{}_{}.mkv",
        &job_id[..job_id.len().min(8)],
        &attempt_id.to_string()[..8],
    ));
    let mut ff = cmd::command(paths.ffmpeg_cmd());
    ff.args(["-nostdin", "-y"])
        .arg("-i")
        .arg(&temp_path)
        // Preserve every source video/audio/subtitle stream plus metadata/chapters. Matroska is
        // the final managed container; stream copy avoids needless quality loss.
        .args([
            "-map",
            "0",
            "-map_metadata",
            "0",
            "-map_chapters",
            "0",
            "-c",
            "copy",
        ])
        .arg(&muxing_path);
    let output = if control.trial() {
        ffmpeg::run_output_with_cancel(&mut ff, "ffmpeg", || control.probe_canceled())
            .map_err(|err| direct_download_child_error(err, control.interrupted()))?
    } else {
        match run_job_command_output(paths, &mut ff, job_id, "ffmpeg", "direct-download MKV remux")? {
            JobCommandOutput::Completed(output) => output,
            JobCommandOutput::Canceled => {
                return Err(direct_download_cancellation_error(control.interrupted()));
            }
        }
    };
    if !output.status.success() {
        return Err(EngineError::InstallFailed(format!(
            "failed to remux direct download to MKV for {}: {}; source staging retained at {}",
            redact_url_for_log(url),
            String::from_utf8_lossy(&output.stderr).trim(),
            temp_path.to_string_lossy()
        )));
    }
    let probe = validate_managed_mkv_output_with_cancel(
        paths,
        &muxing_path,
        &expectations_from_probe(&source_probe),
        || control.probe_canceled(),
        true,
    )
    .map_err(|err| direct_download_child_error(err, control.interrupted()))?;
    if control.interrupted() {
        return Err(EngineError::JobInterruptedByShutdown);
    }
    std::fs::remove_file(&temp_path)?;
    output_guard.publish(&muxing_path)?;
    // Publication is the irreversible success boundary. A diagnostic sink failure after the
    // atomic move must not report the download as failed and cause a retry/collision against the
    // already-valid artifact.
    if !control.trial() {
        let _ = log_line(
            paths,
            job_id,
            "info",
            "direct_http_mkv_remux_validated",
            serde_json::json!({
                "path": &final_path,
                "container": probe.container,
                "video_stream_count": probe.video_stream_count,
                "audio_stream_count": probe.audio_stream_count,
                "subtitle_stream_count": probe.subtitle_streams.len(),
                "subtitle_tracks": probe.subtitle_streams,
            }),
        );
    }

    Ok(final_path)
}

const MANAGED_OUTPUT_LOCK_STALE_AFTER: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Serialize, Deserialize)]
struct ManagedOutputLockReceipt {
    pid: u32,
    created_at_ms: i64,
    destination: String,
}

#[derive(Debug)]
pub(crate) struct ManagedOutputGuard {
    destination: PathBuf,
    lock_path: Option<PathBuf>,
    _file_lease: Option<std::fs::File>,
}

fn process_id_is_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let mut exit_code = 0_u32;
        let alive = unsafe { GetExitCodeProcess(handle, &mut exit_code) } != 0
            && exit_code == STILL_ACTIVE as u32;
        unsafe { CloseHandle(handle) };
        return alive;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return Path::new("/proc").join(pid.to_string()).exists();
    }
    #[cfg(target_os = "macos")]
    {
        return std::process::Command::new("ps")
            .args(["-p", &pid.to_string()])
            .status()
            .is_ok_and(|status| status.success());
    }
    #[allow(unreachable_code)]
    false
}

fn atomic_publish_no_replace(staging: &Path, destination: &Path) -> Result<()> {
    let staged = OpenOptions::new().write(true).open(staging)?;
    staged.sync_all()?;
    drop(staged);
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
        // canonicalize supplies extended-length Windows paths, including UNC roots.
        // The final destination need not exist; resolve only its existing parent.
        let source = std::fs::canonicalize(staging)?;
        let parent = destination.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = destination.file_name().ok_or_else(|| EngineError::InstallFailed("managed output destination has no filename".into()))?;
        let target = std::fs::canonicalize(parent)?.join(name);
        let source_wide = source
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let destination_wide = target
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let moved = unsafe {
            MoveFileExW(
                source_wide.as_ptr(),
                destination_wide.as_ptr(),
                MOVEFILE_WRITE_THROUGH,
            )
        };
        if moved == 0 {
            return Err(EngineError::Io(std::io::Error::last_os_error()));
        }
    }
    #[cfg(not(windows))]
    {
        std::fs::hard_link(staging, destination)?;
        std::fs::remove_file(staging)?;
    }
    Ok(())
}

impl ManagedOutputGuard {
    fn lock_path(destination: &Path) -> PathBuf {
        let file_name = destination
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("managed_output");
        destination.with_file_name(format!(".{file_name}.voxvulgi.lock"))
    }

    pub(crate) fn acquire(destination: &Path) -> Result<Self> {
        Self::acquire_at(destination, now_ms(), MANAGED_OUTPUT_LOCK_STALE_AFTER)
    }

    fn acquire_for_profile(destination: &Path, trial: bool) -> Result<Self> {
        if !trial {
            return Self::acquire(destination);
        }
        let lock_path = Self::lock_path(destination).with_extension("trial_lock");
        if std::fs::symlink_metadata(&lock_path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(EngineError::InstallFailed("Trial output lock is redirected".into()));
        }
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path)?;
        file.try_lock().map_err(|error| {
            EngineError::InstallFailed(format!("Could not lock trial output for publication: {error}"))
        })?;
        // The operating system releases the handle even if the worker process crashes. On Windows
        // the guard deletes the file when it drops, after the publication it guards, so no lock
        // file is left beside the published media. Windows frees the name at once, so a later
        // holder may lock a fresh file while this handle is still closing; the publication itself
        // never replaces an existing file. Elsewhere the file stays so concurrent processes always
        // lock the same file.
        #[cfg(windows)]
        let lock_path = Some(lock_path);
        #[cfg(not(windows))]
        let lock_path = None;
        Ok(Self { destination: destination.to_path_buf(), lock_path, _file_lease: Some(file) })
    }

    fn acquire_at(destination: &Path, now_ms_value: i64, stale_after: Duration) -> Result<Self> {
        let lock_path = Self::lock_path(destination);
        let recovery_path = lock_path.with_extension("lock.recovering");
        let receipt = ManagedOutputLockReceipt {
            pid: std::process::id(),
            created_at_ms: now_ms_value,
            destination: destination.to_string_lossy().to_string(),
        };
        let encoded = format!("{}\n", serde_json::to_string(&receipt)?);
        let create = |recovery_owner: bool| -> std::io::Result<()> {
            if !recovery_owner && recovery_path.exists() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "stale-lock recovery is in progress",
                ));
            }
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&lock_path)?;
            let written = file
                .write_all(encoded.as_bytes())
                .and_then(|_| file.sync_all());
            if let Err(error) = written {
                drop(file);
                let _ = std::fs::remove_file(&lock_path);
                return Err(error);
            }
            Ok(())
        };
        if let Err(first_error) = create(false) {
            let recovery_file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&recovery_path)
                .map_err(|error| {
                    EngineError::InstallFailed(format!(
                        "managed output is already being finalized or recovered ({}): {error}",
                        lock_path.to_string_lossy()
                    ))
                })?;
            let parsed_stale_dead_owner = std::fs::read_to_string(&lock_path)
                .ok()
                .and_then(|text| serde_json::from_str::<ManagedOutputLockReceipt>(&text).ok())
                .is_some_and(|existing| {
                    let age_ms = now_ms_value.saturating_sub(existing.created_at_ms);
                    age_ms >= stale_after.as_millis().min(i64::MAX as u128) as i64
                        && !process_id_is_alive(existing.pid)
                        && Path::new(&existing.destination) == destination
                });
            // A hard crash can occur after create_new but before the small JSON receipt reaches
            // disk. Such a lock has no PID to inspect; reclaim it only after the same conservative
            // age threshold. Fresh malformed locks still fail closed.
            let stale_unreadable_crash_lock = std::fs::read_to_string(&lock_path)
                .ok()
                .and_then(|text| serde_json::from_str::<ManagedOutputLockReceipt>(&text).ok())
                .is_none()
                && std::fs::metadata(&lock_path)
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age >= stale_after);
            let stale_dead_owner = parsed_stale_dead_owner || stale_unreadable_crash_lock;
            if !stale_dead_owner {
                drop(recovery_file);
                let _ = std::fs::remove_file(&recovery_path);
                return Err(EngineError::InstallFailed(format!(
                    "managed output is already being finalized ({}): {first_error}",
                    lock_path.to_string_lossy()
                )));
            }
            std::fs::remove_file(&lock_path)?;
            let recovered = create(true).map_err(|error| {
                EngineError::InstallFailed(format!(
                    "managed output stale-lock recovery lost a concurrent race ({}): {error}",
                    lock_path.to_string_lossy()
                ))
            });
            drop(recovery_file);
            let _ = std::fs::remove_file(&recovery_path);
            recovered?;
        }
        Ok(Self {
            destination: destination.to_path_buf(),
            lock_path: Some(lock_path),
            _file_lease: None,
        })
    }

    pub(crate) fn publish(&self, staging: &Path) -> Result<()> {
        atomic_publish_no_replace(staging, &self.destination).map_err(|error| {
            EngineError::InstallFailed(format!(
                "managed output publication failed; existing destinations are never replaced ({}): {error}",
                self.destination.to_string_lossy()
            ))
        })
    }
}

impl Drop for ManagedOutputGuard {
    fn drop(&mut self) {
        if let Some(path) = &self.lock_path {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Debug)]
pub(crate) struct AttemptDirectoryGuard {
    path: PathBuf,
    retained_failure: Option<AttemptRetentionContext>,
    cleanup_on_drop: bool,
}

#[derive(Debug)]
struct AttemptRetentionContext {
    paths: AppPaths,
    job_id: String,
    marker: String,
    job_attempt_root: PathBuf,
    created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AttemptRetentionReceipt {
    schema_version: u32,
    job_id: String,
    marker: String,
    state: String,
    created_at_ms: i64,
    retained_at_ms: Option<i64>,
    cleanup_after_ms: i64,
    reason: String,
}

impl AttemptDirectoryGuard {
    pub(crate) fn acquire(parent: &Path, marker: &str) -> Result<Self> {
        let path = parent.join(format!(".vv-attempt-{marker}"));
        std::fs::create_dir(&path)?;
        Ok(Self {
            path,
            retained_failure: None,
            cleanup_on_drop: true,
        })
    }

    fn acquire_for_yt_dlp(
        parent: &Path,
        marker: &str,
        paths: &AppPaths,
        job_id: &str,
    ) -> Result<Self> {
        const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
        let safe_job_id = job_id
            .chars()
            .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
            .take(96)
            .collect::<String>();
        if safe_job_id.is_empty() {
            return Err(EngineError::InstallFailed(
                "yt-dlp attempt staging requires a safe job id".to_string(),
            ));
        }
        let job_attempt_root = parent.join(".vv-attempts").join(safe_job_id);
        std::fs::create_dir_all(&job_attempt_root)?;
        prune_yt_dlp_attempt_staging(&job_attempt_root, now_ms())?;
        let path = job_attempt_root.join(marker);
        std::fs::create_dir(&path)?;
        let created_at_ms = now_ms();
        let receipt = AttemptRetentionReceipt {
            schema_version: 1,
            job_id: job_id.to_string(),
            marker: marker.to_string(),
            state: "active".to_string(),
            created_at_ms,
            retained_at_ms: None,
            cleanup_after_ms: created_at_ms.saturating_add(RETENTION_MS),
            reason: "yt_dlp_attempt_in_progress".to_string(),
        };
        if let Err(error) = write_attempt_retention_receipt(&path, &receipt) {
            let _ = std::fs::remove_dir_all(&path);
            return Err(error);
        }
        Ok(Self {
            path,
            retained_failure: Some(AttemptRetentionContext {
                paths: paths.clone(),
                job_id: job_id.to_string(),
                marker: marker.to_string(),
                job_attempt_root,
                created_at_ms,
            }),
            cleanup_on_drop: false,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn cleanup_after_success(&mut self) {
        self.cleanup_on_drop = true;
        let _ = std::fs::remove_dir_all(&self.path);
    }

    fn preserve_for_publication_reconciliation(&mut self) {
        self.cleanup_on_drop = false;
    }
}

impl Drop for AttemptDirectoryGuard {
    fn drop(&mut self) {
        let canceled = self
            .retained_failure
            .as_ref()
            .is_some_and(|context| sqlite::is_canceled(&context.paths, &context.job_id).unwrap_or(false));
        if self.cleanup_on_drop || canceled {
            let _ = std::fs::remove_dir_all(&self.path);
            return;
        }
        let Some(context) = self.retained_failure.as_ref() else {
            return;
        };
        const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
        let retained_at_ms = now_ms();
        let receipt = AttemptRetentionReceipt {
            schema_version: 1,
            job_id: context.job_id.clone(),
            marker: context.marker.clone(),
            state: "retained_failure".to_string(),
            created_at_ms: context.created_at_ms,
            retained_at_ms: Some(retained_at_ms),
            cleanup_after_ms: retained_at_ms.saturating_add(RETENTION_MS),
            reason: "yt_dlp_validation_embed_or_publication_failed".to_string(),
        };
        let receipt_path = self.path.join("retention_receipt.json");
        let receipt_written = write_attempt_retention_receipt(&self.path, &receipt).is_ok();
        let _ = log_line(
            &context.paths,
            &context.job_id,
            "warn",
            "yt_dlp_attempt_staging_retained",
            serde_json::json!({
                "attempt_dir": self.path,
                "receipt_path": receipt_path,
                "receipt_written": receipt_written,
                "cleanup_after_ms": receipt.cleanup_after_ms,
                "retained_limit_per_job": 3,
            }),
        );
        let _ = prune_yt_dlp_attempt_staging(&context.job_attempt_root, retained_at_ms);
    }
}

fn write_attempt_retention_receipt(
    attempt_dir: &Path,
    receipt: &AttemptRetentionReceipt,
) -> Result<()> {
    let path = attempt_dir.join("retention_receipt.json");
    persistence::atomic_write_text(
        &path,
        &format!("{}\n", serde_json::to_string_pretty(receipt)?),
    )?;
    Ok(())
}

fn prune_yt_dlp_attempt_staging(job_attempt_root: &Path, now_ms: i64) -> Result<()> {
    const MAX_RETAINED_ATTEMPTS_PER_JOB: usize = 3;
    if !job_attempt_root.is_dir() {
        return Ok(());
    }
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(job_attempt_root)? {
        let path = entry?.path();
        if !path.is_dir() {
            continue;
        }
        let receipt_path = path.join("retention_receipt.json");
        let Ok(bytes) = std::fs::read(&receipt_path) else {
            continue;
        };
        let Ok(receipt) = serde_json::from_slice::<AttemptRetentionReceipt>(&bytes) else {
            continue;
        };
        if receipt.cleanup_after_ms <= now_ms {
            let _ = std::fs::remove_dir_all(&path);
            continue;
        }
        candidates.push((
            receipt.retained_at_ms.unwrap_or(receipt.created_at_ms),
            path,
        ));
    }
    candidates.sort_by(|left, right| right.0.cmp(&left.0));
    for (_, path) in candidates.into_iter().skip(MAX_RETAINED_ATTEMPTS_PER_JOB) {
        let _ = std::fs::remove_dir_all(path);
    }
    Ok(())
}

fn discover_embedded_media_urls(
    paths: &AppPaths,
    job_id: &str,
    start_url: &str,
    auth_cookie: Option<&str>,
    control: &DirectMediaControl<'_>,
    allowed: impl Fn(&str) -> bool,
) -> Result<Vec<String>> {
    let start_url = normalize_direct_url(start_url)?;
    let agent = build_media_http_agent(25, control.trial());

    let mut queue: VecDeque<String> = VecDeque::new();
    queue.push_back(start_url.clone());

    let mut queued: HashSet<String> = HashSet::new();
    queued.insert(start_url.clone());

    let mut visited: HashSet<String> = HashSet::new();
    let mut found: Vec<String> = Vec::new();
    let mut found_set: HashSet<String> = HashSet::new();

    while let Some(page_url) = queue.pop_front() {
        if control.canceled(paths, job_id)? {
            return Err(direct_download_cancellation_error(control.interrupted()));
        }
        if visited.len() >= EMBED_CRAWL_MAX_PAGES || found.len() >= EMBED_CRAWL_MAX_CANDIDATES {
            break;
        }
        if !allowed(&page_url) || !visited.insert(page_url.clone()) {
            continue;
        }

        if is_likely_direct_media_url(&page_url) {
            push_unique_url(
                &mut found,
                &mut found_set,
                page_url.clone(),
                EMBED_CRAWL_MAX_CANDIDATES,
            );
            continue;
        }

        let mut response = match call_get_with_cookie(&agent, &page_url, auth_cookie) {
            Ok(resp) => resp,
            Err(_) => continue,
        };

        if response.status().as_u16() >= 400 || (control.trial() && response.status().as_u16() != 200) {
            continue;
        }

        let content_type = header_string(&response, "content-type");
        if is_probable_media_content_type(&content_type) {
            push_unique_url(
                &mut found,
                &mut found_set,
                page_url.clone(),
                EMBED_CRAWL_MAX_CANDIDATES,
            );
            continue;
        }

        if !is_embedded_discovery_content_type(&content_type) {
            continue;
        }

        let mut body = Vec::new();
        if response
            .body_mut()
            .as_reader()
            .take(EMBED_FETCH_MAX_BODY_BYTES)
            .read_to_end(&mut body)
            .is_err()
        {
            continue;
        }
        if body.is_empty() {
            continue;
        }

        let html = String::from_utf8_lossy(&body).into_owned();
        let document = Html::parse_document(&html);
        let Ok(base_url) = Url::parse(&page_url) else {
            continue;
        };
        let (media_urls, frame_urls) = extract_embedded_urls(&document, &html, &base_url);

        for media_url in media_urls.into_iter().filter(|url| allowed(url)) {
            push_unique_url(
                &mut found,
                &mut found_set,
                media_url,
                EMBED_CRAWL_MAX_CANDIDATES,
            );
        }

        for frame_url in frame_urls.into_iter().filter(|url| allowed(url)) {
            if found.len() >= EMBED_CRAWL_MAX_CANDIDATES {
                break;
            }
            if visited.contains(&frame_url) || queued.contains(&frame_url) {
                continue;
            }
            if visited.len() + queue.len() >= EMBED_CRAWL_MAX_PAGES {
                break;
            }
            queue.push_back(frame_url.clone());
            queued.insert(frame_url);
        }
    }

    Ok(found)
}

fn extract_embedded_urls(
    document: &Html,
    html: &str,
    base_url: &Url,
) -> (Vec<String>, Vec<String>) {
    let selector_media = Selector::parse("video[src], audio[src], source[src], a[href]")
        .expect("valid media selector");
    let selector_meta = Selector::parse("meta[content]").expect("valid meta selector");
    let selector_frames = Selector::parse("iframe[src], frame[src], embed[src], object[data]")
        .expect("valid iframe selector");

    let mut media_urls: Vec<String> = Vec::new();
    let mut media_set: HashSet<String> = HashSet::new();
    let mut frame_urls: Vec<String> = Vec::new();
    let mut frame_set: HashSet<String> = HashSet::new();

    for tag in document.select(&selector_media) {
        let attr = if tag.value().name() == "a" {
            "href"
        } else {
            "src"
        };
        let Some(raw) = tag.value().attr(attr) else {
            continue;
        };
        let Some(normalized) = normalize_url_with_base(raw, base_url) else {
            continue;
        };
        if is_likely_direct_media_url(&normalized) {
            push_unique_url(
                &mut media_urls,
                &mut media_set,
                normalized,
                EMBED_CRAWL_MAX_CANDIDATES,
            );
        }
    }

    for meta in document.select(&selector_meta) {
        let marker = meta
            .value()
            .attr("property")
            .or_else(|| meta.value().attr("name"))
            .unwrap_or("")
            .to_ascii_lowercase();
        if !marker.contains("video") && !marker.contains("stream") {
            continue;
        }
        let Some(raw) = meta.value().attr("content") else {
            continue;
        };
        let Some(normalized) = normalize_url_with_base(raw, base_url) else {
            continue;
        };
        if is_likely_direct_media_url(&normalized) {
            push_unique_url(
                &mut media_urls,
                &mut media_set,
                normalized,
                EMBED_CRAWL_MAX_CANDIDATES,
            );
        } else if is_likely_embed_page_url(&normalized) {
            push_unique_url(
                &mut frame_urls,
                &mut frame_set,
                normalized,
                EMBED_CRAWL_MAX_PAGES,
            );
        }
    }

    for frame in document.select(&selector_frames) {
        let attr = if frame.value().name() == "object" {
            "data"
        } else {
            "src"
        };
        let Some(raw) = frame.value().attr(attr) else {
            continue;
        };
        let Some(normalized) = normalize_url_with_base(raw, base_url) else {
            continue;
        };
        if is_likely_direct_media_url(&normalized) {
            push_unique_url(
                &mut media_urls,
                &mut media_set,
                normalized,
                EMBED_CRAWL_MAX_CANDIDATES,
            );
        } else {
            push_unique_url(
                &mut frame_urls,
                &mut frame_set,
                normalized,
                EMBED_CRAWL_MAX_PAGES,
            );
        }
    }

    let html_unescaped = html.replace("\\/", "/");
    let absolute_media = Regex::new(
        r#"(?i)https?://[^"'<>\s]+?\.(?:mp4|m4v|mov|webm|mkv|flv|avi|wmv|mpg|mpeg|ts|m2ts|mp3|m4a|aac|wav|flac|ogg|opus|m3u8|mpd|m4s)(?:\?[^"'<>\s]*)?"#,
    )
    .expect("valid absolute media regex");
    for m in absolute_media.find_iter(&html_unescaped) {
        let Some(normalized) = normalize_url_with_base(m.as_str(), base_url) else {
            continue;
        };
        if is_likely_direct_media_url(&normalized) {
            push_unique_url(
                &mut media_urls,
                &mut media_set,
                normalized,
                EMBED_CRAWL_MAX_CANDIDATES,
            );
        }
    }

    let kv_url = Regex::new(r#"(?i)(?:file|src|source|url)\s*[:=]\s*["']([^"']+)["']"#)
        .expect("valid kv url regex");
    for caps in kv_url.captures_iter(&html_unescaped) {
        let Some(raw) = caps.get(1).map(|m| m.as_str()) else {
            continue;
        };
        let Some(normalized) = normalize_url_with_base(raw, base_url) else {
            continue;
        };
        if is_likely_direct_media_url(&normalized) {
            push_unique_url(
                &mut media_urls,
                &mut media_set,
                normalized,
                EMBED_CRAWL_MAX_CANDIDATES,
            );
        } else if is_likely_embed_page_url(&normalized) {
            push_unique_url(
                &mut frame_urls,
                &mut frame_set,
                normalized,
                EMBED_CRAWL_MAX_PAGES,
            );
        }
    }

    (media_urls, frame_urls)
}

fn push_unique_url(out: &mut Vec<String>, seen: &mut HashSet<String>, value: String, limit: usize) {
    if out.len() >= limit {
        return;
    }
    if seen.insert(value.clone()) {
        out.push(value);
    }
}

fn normalize_url_with_base(raw_url: &str, base_url: &Url) -> Option<String> {
    let cleaned = raw_url
        .trim()
        .trim_matches(|ch| matches!(ch, '"' | '\'' | '(' | ')' | '[' | ']'))
        .replace("&amp;", "&")
        .replace("\\u0026", "&")
        .replace("\\/", "/");

    if cleaned.is_empty()
        || cleaned.starts_with("data:")
        || cleaned.starts_with("blob:")
        || cleaned.starts_with("javascript:")
        || cleaned.starts_with('#')
    {
        return None;
    }

    let mut parsed = if cleaned.starts_with("//") {
        Url::parse(&format!("{}:{}", base_url.scheme(), cleaned)).ok()?
    } else if let Ok(url) = Url::parse(&cleaned) {
        url
    } else {
        base_url.join(&cleaned).ok()?
    };

    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return None;
    }
    parsed.set_fragment(None);
    Some(parsed.to_string())
}

fn is_likely_direct_media_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if lower.contains("googlevideo.com/videoplayback")
        || lower.contains("mime=video")
        || lower.contains("mime=audio")
    {
        return true;
    }

    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let path = parsed.path().to_ascii_lowercase();
    path.ends_with(".mp4")
        || path.ends_with(".m4v")
        || path.ends_with(".mov")
        || path.ends_with(".webm")
        || path.ends_with(".mkv")
        || path.ends_with(".flv")
        || path.ends_with(".avi")
        || path.ends_with(".wmv")
        || path.ends_with(".mpg")
        || path.ends_with(".mpeg")
        || path.ends_with(".ts")
        || path.ends_with(".m2ts")
        || path.ends_with(".mp3")
        || path.ends_with(".m4a")
        || path.ends_with(".aac")
        || path.ends_with(".wav")
        || path.ends_with(".flac")
        || path.ends_with(".ogg")
        || path.ends_with(".opus")
        || path.ends_with(".m3u8")
        || path.ends_with(".mpd")
        || path.ends_with(".m4s")
}

fn is_likely_embed_page_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("/embed/")
        || lower.contains("player")
        || lower.contains("/iframe/")
        || lower.contains("/video/")
        || lower.contains("/watch")
        || lower.contains("/media/")
        || lower.contains("youtube.com/embed/")
        || lower.contains("player.vimeo.com/video/")
        || lower.contains("dailymotion.com/embed/")
}

fn should_try_yt_dlp_candidate(url: &str) -> bool {
    is_likely_embed_page_url(url) || is_stream_manifest_url(url) || !is_likely_direct_media_url(url)
}

fn is_stream_manifest_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains(".m3u8") || lower.contains(".mpd") || lower.contains(".m4s")
}

fn looks_like_stream_manifest(content_type: &str, sniff_prefix: &[u8]) -> bool {
    let ctype = content_type.to_ascii_lowercase();
    if ctype.contains("x-mpegurl")
        || ctype.contains("vnd.apple.mpegurl")
        || ctype.contains("dash+xml")
    {
        return true;
    }

    if sniff_prefix.is_empty() {
        return false;
    }

    let head = String::from_utf8_lossy(sniff_prefix).to_ascii_lowercase();
    head.trim_start().starts_with("#extm3u") || head.contains("<mpd")
}

fn is_embedded_discovery_content_type(content_type: &str) -> bool {
    if content_type.is_empty() {
        return true;
    }
    content_type.contains("text/html")
        || content_type.contains("application/xhtml+xml")
        || content_type.contains("application/json")
        || content_type.contains("text/javascript")
        || content_type.contains("application/javascript")
        || content_type.starts_with("text/")
}

fn header_string(response: &ureq::http::Response<ureq::Body>, key: &str) -> String {
    response
        .headers()
        .get(key)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub(crate) enum YtDlpDestination<'a> {
    // WP-0354 MT-04: only the SQLite runner builds this variant; a SurrealDB desktop has none.
    #[cfg(not(feature = "surreal_only"))]
    Sqlite {
        output_dir: Option<&'a str>,
        output_subdir: Option<&'a str>,
    },
    Trial {
        output_dir: &'a Path,
        canceled: &'a dyn Fn() -> bool,
        youtube: Option<&'a crate::surreal_trial::SurrealTrial>,
        cookie_file: Option<&'a Path>,
        /// False for an installed SurrealDB worker writing to the operator's saved destination:
        /// that folder is shared with existing library media, so publication recovery follows
        /// root aliases and output locks are removed after use, as in the SQLite path.
        isolated: bool,
    },
}

enum TrialYtDlpProvider<'a> {
    Youtube {
        store: &'a crate::surreal_trial::SurrealTrial,
        saved: Option<(&'a DownloadDirectUrlParams, &'a str)>,
        session: Option<&'a str>,
        /// Installed profiles only: browser whose cookies yt-dlp reads when no session is saved.
        browser: Option<&'a str>,
        isolated: bool,
    },
    Tiktok(Option<&'a Path>),
}

/// WP-0353: saved destination for an installed SurrealDB download. Same request, alias,
/// reachability and Host Downloads fallback rules as SQLite downloads.
pub(crate) fn surreal_installed_destination(
    paths: &AppPaths,
    job_id: &str,
    output_dir: &Path,
    attempt: i64,
) -> Result<PathBuf> {
    let attempt = u32::try_from(attempt)
        .map_err(|_| EngineError::InstallFailed("download attempt is out of range".into()))?;
    let selected = download_destination::resolve_native(
        paths, Some(&output_dir.to_string_lossy()), None, attempt,
    )?;
    if let Some(reason) = &selected.fallback_reason {
        eprintln!(
            "Job {job_id}: configured destination unavailable ({reason}). Saving to Host Downloads at {}.",
            selected.actual_dir
        );
    }
    Ok(PathBuf::from(selected.actual_dir))
}

pub(crate) fn trial_youtube_download(
    paths: &AppPaths,
    store: &crate::surreal_trial::SurrealTrial,
    url: &str,
    id: &str,
    output: &Path,
    canceled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let session = resolve_global_youtube_auth_cookie(paths);
    trial_ytdlp_video_download(paths, url, id, output,
        TrialYtDlpProvider::Youtube { store, saved: None, session: session.as_deref(), browser: None, isolated: true }, canceled)
}

pub(crate) fn surreal_desktop_youtube_download(
    paths: &AppPaths, store: &crate::surreal_trial::SurrealTrial, url: &str, id: &str,
    output: &Path, params: &serde_json::Value, track: &str,
    has_copied_destination: bool, session: Option<&str>, isolated: bool, canceled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let is_replacement = params["operator_deleted_replacement_item_id"].is_string();
    let copied_recurring = track == "youtube_recurring" && has_copied_destination;
    let requires_session = params["auth_required"] == true || params["use_browser_cookies"] == true;
    // An installed profile authenticates like the SQLite desktop: the session the claim bound
    // (the imported cookie) when there is one, otherwise the browser saved in Options or the
    // browser this job names. An isolated copy never reads a live browser.
    let installed = surreal_installed_profile(paths);
    let browser = if installed && session.is_none() {
        surreal_youtube_saved_auth(paths)?.browser_for(
            params["use_browser_cookies"] == true, params["browser_cookie_source"].as_str(),
        )?
    } else {
        None
    };
    if requires_session && session.is_none() && browser.is_none() {
        if installed {
            return Err(EngineError::InstallFailed(
                "This download needs a YouTube sign-in. Open Options > YouTube sign-in, connect and test, then retry.".into(),
            ));
        }
        if copied_recurring {
            return Err(EngineError::InstallFailed("An isolated saved YouTube session is required for this copied job".into()));
        }
    }
    let params = surreal_desktop_youtube_params(
        params.clone(), id, is_replacement || has_copied_destination, copied_recurring, installed,
    )?;
    let saved = params.preset_id.is_some().then_some((&params, track));
    trial_ytdlp_video_download(
        paths, url, id, output,
        TrialYtDlpProvider::Youtube { store, saved, session, browser: browser.as_deref(), isolated }, canceled,
    )
}

/// `installed` is true only for a profile that is not an isolated copy; it admits the browser
/// cookie settings a migrated SQLite job carries, for single and recurring downloads alike.
pub(crate) fn validate_surreal_desktop_youtube_params(
    params: &str, id: &str, has_copied_destination: bool, copied_recurring: bool, installed: bool,
) -> Result<()> {
    surreal_desktop_youtube_params(
        serde_json::from_str(params)?, id, has_copied_destination, copied_recurring, installed,
    ).map(|_| ())
}

fn surreal_desktop_youtube_params(
    params: serde_json::Value, id: &str, has_verified_output_route: bool, copied_recurring: bool,
    installed: bool,
) -> Result<DownloadDirectUrlParams> {
    let params: DownloadDirectUrlParams = serde_json::from_value(params)?;
    let browser_refused = !installed && !copied_recurring
        && (params.use_browser_cookies || params.browser_cookie_source.is_some());
    if browser_refused || params.auth_cookie.is_some()
        || (params.output_dir.is_some() && !has_verified_output_route) || params.output_subdir.is_some()
    {
        return Err(EngineError::InstallFailed("Copied download requires an external destination or credential".into()));
    }
    if (copied_recurring || installed) && params.use_browser_cookies {
        browser_cookie_source_for_request(true, params.browser_cookie_source.as_deref())?;
    }
    build_yt_dlp_output_template(id, params.output_path_template.as_deref(), params.filename_template.as_deref())?;
    Ok(params)
}

/// WP-0353 installed profiles: the folder, preset and browser settings the SQLite desktop
/// resolves for a new Video Archiver download (`enqueue_download_direct_url_batch_with_restore`
/// and its `make_params`), frozen into each new YouTube job like a SQLite job row.
pub(crate) struct SurrealInstalledSingleSettings {
    output_dir: Option<String>,
    use_browser_cookies: bool,
    browser_cookie_source: Option<String>,
    preset: config::DownloadPreset,
    default_preset: bool,
    transfer: config::ProviderTransferSettings,
}

impl SurrealInstalledSingleSettings {
    pub(crate) fn resolve(
        paths: &AppPaths, output_dir: Option<String>, use_browser_cookies: Option<bool>,
        browser_cookie_source: Option<String>, preset_id: Option<String>,
    ) -> Result<Self> {
        let output_dir = normalize_output_dir(output_dir)
            .map(|folder| surreal_installed_download_folder(paths, &folder)).transpose()?;
        let use_browser_cookies = use_browser_cookies.unwrap_or(false);
        let browser_cookie_source =
            browser_cookie_source_for_request(use_browser_cookies, browser_cookie_source.as_deref())?;
        let preset = resolve_download_preset(paths, preset_id.as_deref())?;
        let default_preset = resolve_download_preset(paths, None)?.id == preset.id;
        Ok(Self {
            output_dir, use_browser_cookies, browser_cookie_source, preset, default_preset,
            transfer: config::load_provider_transfer_settings(paths)?,
        })
    }

    pub(crate) fn output_dir(&self) -> Option<&str> {
        self.output_dir.as_deref()
    }

    /// The first setting only the YouTube worker honours. Other links run on workers without
    /// saved folders, presets or browser sign-in, so they refuse it rather than ignore it.
    pub(crate) fn youtube_only_setting(&self) -> Option<&'static str> {
        if self.output_dir.is_some() {
            Some("The saved download folder applies only to YouTube videos in this build. Clear the folder to download other links into the video library.")
        } else if self.use_browser_cookies {
            Some("Browser sign-in applies only to YouTube videos in this build.")
        } else if !self.default_preset {
            Some("Download presets apply only to YouTube videos in this build. Choose the default preset to download other links.")
        } else {
            None
        }
    }

    /// Parameters of one new YouTube single download: the SQLite job parameters for the same
    /// request, keyed by the canonical watch URL the SurrealDB queue identifies the video by.
    pub(crate) fn youtube_params(&self, canonical_url: &str, job_id: &str) -> Result<String> {
        let mut preset = self.preset.clone();
        if let Some(policy) = self.transfer.policy_for_track(JobTrack::YoutubeSingle.as_str()) {
            preset.yt_dlp_concurrent_fragments = policy.concurrent_fragments;
            preset.yt_dlp_limit_rate = policy.limit_rate.clone();
            preset.yt_dlp_sleep_interval = policy.sleep_interval_secs;
            preset.yt_dlp_sleep_requests = policy.sleep_requests_secs;
        }
        let params = serde_json::to_string(&DownloadDirectUrlParams {
            url: canonical_url.to_owned(),
            canonical_source_url: Some(canonical_url.to_owned()),
            provider_url_resolved_at_ms: None,
            provider: DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP.to_owned(),
            auth_cookie: None,
            output_subdir: None,
            output_dir: self.output_dir.clone(),
            use_browser_cookies: self.use_browser_cookies,
            browser_cookie_source: self.browser_cookie_source.clone(),
            subscription_id: None,
            subscription_order: None,
            subscription_batch_created_at_ms: None,
            source_display_name: None,
            source_page_url: None,
            preset_id: Some(preset.id),
            output_path_template: Some(preset.path_template),
            filename_template: Some(preset.filename_template),
            format_preference: preset.format_preference,
            quality_preference: preset.quality_preference,
            yt_dlp_retries: preset.yt_dlp_retries,
            yt_dlp_fragment_retries: preset.yt_dlp_fragment_retries,
            yt_dlp_concurrent_fragments: preset.yt_dlp_concurrent_fragments,
            yt_dlp_limit_rate: preset.yt_dlp_limit_rate,
            yt_dlp_throttled_rate: preset.yt_dlp_throttled_rate,
            yt_dlp_file_access_retries: preset.yt_dlp_file_access_retries,
            yt_dlp_sleep_interval: preset.yt_dlp_sleep_interval,
            yt_dlp_sleep_requests: preset.yt_dlp_sleep_requests,
            subtitle_mode: preset.subtitle_mode,
        })?;
        // The worker validates the same way before it runs; refuse here instead of queueing it.
        validate_surreal_desktop_youtube_params(&params, job_id, self.output_dir.is_some(), false, true)?;
        Ok(params)
    }
}

/// A requested download folder as the SQLite desktop resolves it: absolute folders as given,
/// relative folders below Host Downloads.
pub(crate) fn surreal_installed_download_folder(paths: &AppPaths, folder: &str) -> Result<String> {
    if folder.contains('\0') {
        return Err(EngineError::InstallFailed("output folder path is invalid".into()));
    }
    let requested = Path::new(folder);
    if requested.is_absolute() {
        return Ok(folder.to_owned());
    }
    if requested.components().any(|part| matches!(part, std::path::Component::ParentDir | std::path::Component::Prefix(_))) {
        return Err(EngineError::InstallFailed("relative output folder must stay within Host Downloads".into()));
    }
    Ok(paths.host_download_dir().join(requested).to_string_lossy().into_owned())
}

fn trial_ytdlp_video_download(
    paths: &AppPaths,
    url: &str,
    id: &str,
    output: &Path,
    provider: TrialYtDlpProvider<'_>,
    canceled: &dyn Fn() -> bool,
) -> Result<PathBuf> {
    let (provider, youtube, cookie_file, saved, session, browser, isolated) = match provider {
        TrialYtDlpProvider::Youtube { store, saved, session, browser, isolated } => {
            ("youtube", Some(store), None, saved, session, browser, isolated)
        }
        TrialYtDlpProvider::Tiktok(cookie_file) => ("tiktok", None, cookie_file, None, None, None, true),
    };
    let requested = Url::parse(url)
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https") && url.username().is_empty()
                && url.password().is_none() && url.port().is_none()
        })
        .ok_or_else(|| EngineError::InstallFailed(format!("Invalid {provider} single video URL")))?;
    let source = library::canonical_media_source(url)
        .filter(|source| source.service == provider && match provider {
            "youtube" => {
                source.media_id.len() == 11 && source.media_id.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')
                }) && (requested.host_str() == Some("youtu.be") || requested.path() == "/watch"
                    || requested.path().starts_with("/shorts/") || requested.path().starts_with("/live/"))
            }
            "tiktok" => source.media_id.strip_prefix("video:").is_some_and(|id| {
                !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
            }),
            _ => false,
        })
        .ok_or_else(|| EngineError::InstallFailed(format!("Invalid {provider} single video URL")))?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return Err(EngineError::InstallFailed("Invalid trial provider job ID".into()));
    }
    if let Some((params, track)) = saved {
        let settings = config::load_provider_transfer_settings(paths)?;
        let jitter = settings.policy_for_track(track).map_or(0, |policy| policy.sleep_jitter_secs);
        return download_yt_dlp_url_to_library(
            paths, &source.canonical_url, id, provider, session,
            YtDlpDestination::Trial { output_dir: output, canceled, youtube, cookie_file, isolated },
            browser.is_some(), browser, params.output_path_template.as_deref(), params.filename_template.as_deref(),
            params.format_preference.as_deref(), params.quality_preference.as_deref(),
            params.yt_dlp_retries, params.yt_dlp_fragment_retries, params.yt_dlp_concurrent_fragments,
            params.yt_dlp_limit_rate.as_deref(), params.yt_dlp_throttled_rate.as_deref(),
            params.yt_dlp_file_access_retries, params.yt_dlp_sleep_interval,
            params.yt_dlp_sleep_interval.saturating_add(jitter), params.yt_dlp_sleep_requests,
            params.subtitle_mode.as_deref(),
        );
    }
    let preset = resolve_download_preset(paths, None)?;
    let lane = config::load_provider_transfer_settings(paths)?;
    let lane = lane.policy_for_track(if provider == "youtube" { "youtube_single" } else { "tiktok_single" });
    let sleep_interval = lane.map(|lane| lane.sleep_interval_secs).unwrap_or(preset.yt_dlp_sleep_interval);
    download_yt_dlp_url_to_library(
        paths, &source.canonical_url, id, provider, session,
        YtDlpDestination::Trial { output_dir: output, canceled, youtube, cookie_file, isolated },
        browser.is_some(), browser, Some(&preset.path_template), Some(&preset.filename_template),
        None, None, preset.yt_dlp_retries, preset.yt_dlp_fragment_retries,
        lane.map(|lane| lane.concurrent_fragments).unwrap_or(preset.yt_dlp_concurrent_fragments),
        lane.and_then(|lane| lane.limit_rate.as_deref()).or(preset.yt_dlp_limit_rate.as_deref()),
        preset.yt_dlp_throttled_rate.as_deref(), preset.yt_dlp_file_access_retries,
        sleep_interval,
        sleep_interval.saturating_add(lane.map_or(0, |lane| lane.sleep_jitter_secs)),
        lane.map(|lane| lane.sleep_requests_secs).unwrap_or(preset.yt_dlp_sleep_requests),
        None,
    )
}

pub(crate) fn download_yt_dlp_url_to_library(
    paths: &AppPaths,
    url: &str,
    job_id: &str,
    publication_provider: &str,
    auth_cookie: Option<&str>,
    destination: YtDlpDestination<'_>,
    use_browser_cookies: bool,
    browser_cookie_source: Option<&str>,
    output_path_template: Option<&str>,
    filename_template: Option<&str>,
    format_preference: Option<&str>,
    quality_preference: Option<&str>,
    yt_dlp_retries: u32,
    yt_dlp_fragment_retries: u32,
    yt_dlp_concurrent_fragments: u32,
    yt_dlp_limit_rate: Option<&str>,
    yt_dlp_throttled_rate: Option<&str>,
    yt_dlp_file_access_retries: u32,
    yt_dlp_sleep_interval: u32,
    yt_dlp_max_sleep_interval: u32,
    yt_dlp_sleep_requests: u32,
    subtitle_mode: Option<&str>,
) -> Result<PathBuf> {
    let yt_dlp_retries = normalize_positive_u32(yt_dlp_retries, YT_DLP_RETRIES);
    let yt_dlp_fragment_retries =
        normalize_positive_u32(yt_dlp_fragment_retries, YT_DLP_FRAGMENT_RETRIES);
    let yt_dlp_concurrent_fragments = normalize_positive_u32(
        yt_dlp_concurrent_fragments,
        YT_DLP_ARCHIVE_CONCURRENT_FRAGMENTS_U32,
    );
    let yt_dlp_file_access_retries = normalize_positive_u32(
        yt_dlp_file_access_retries,
        YT_DLP_ARCHIVE_FILE_ACCESS_RETRIES_U32,
    );
    let yt_dlp_throttled_rate = normalize_non_empty(yt_dlp_throttled_rate)
        .unwrap_or_else(|| YT_DLP_ARCHIVE_THROTTLED_RATE.to_string());
    let yt_dlp_limit_rate = normalize_non_empty(yt_dlp_limit_rate);

    let (downloads_dir, trial_canceled, trial_youtube, trial_cookie_file, trial_isolated) = match destination {
        #[cfg(not(feature = "surreal_only"))]
        YtDlpDestination::Sqlite { output_dir, output_subdir } => {
            (resolve_downloads_dir_for_job(paths, job_id, output_dir, output_subdir)?, None, None, None, false)
        }
        YtDlpDestination::Trial { output_dir, canceled, youtube, cookie_file, isolated } => {
            if canceled() {
                return Err(yt_dlp_cancellation_error(job_runner_shutdown_requested()));
            }
            (output_dir.to_path_buf(), Some(canceled), youtube, cookie_file, isolated)
        }
    };
    let (publication_identity, publication_source_fingerprint) =
        managed_publication_identity(publication_provider, url);
    let publication_receipt_path = managed_publication_receipt_path(paths, &publication_identity)?;
    // Serialize downloads of the same canonical provider target. The durable receipt below
    // bridges validated publication and transactional library import, so a crash/retry reuses
    // the already-published artifact instead of creating another attempt-named final file.
    let _publication_guard = ManagedOutputGuard::acquire_for_profile(&publication_receipt_path, trial_canceled.is_some())?;
    if let Some(recovered) = recover_managed_publication(
        paths, publication_provider, url,
        trial_canceled.map(|canceled| (trial_isolated.then_some(downloads_dir.as_path()), canceled)),
    )? {
        return Ok(recovered);
    }
    // A fresh, unpredictable marker makes every invocation's yt-dlp outputs uniquely owned.
    // Cleanup later requires this exact marker, so a same-stem sidecar left by any prior job or
    // retry can never be mistaken for current-attempt scratch output.
    let attempt_marker = Uuid::new_v4().simple().to_string();
    let mut attempt_guard = if trial_canceled.is_some() {
        AttemptDirectoryGuard::acquire(&downloads_dir, &attempt_marker)?
    } else {
        AttemptDirectoryGuard::acquire_for_yt_dlp(&downloads_dir, &attempt_marker, paths, job_id)?
    };
    let attempt_output_dir = attempt_guard.path().to_path_buf();
    let template = build_yt_dlp_output_template_for_attempt(
        job_id,
        output_path_template,
        filename_template,
        Some(&attempt_marker),
    )?;

    let mut args = vec![
        "--socket-timeout".to_string(),
        "30".to_string(),
        "--retries".to_string(),
        yt_dlp_retries.to_string(),
        "--fragment-retries".to_string(),
        yt_dlp_fragment_retries.to_string(),
        "--abort-on-error".to_string(),
        "--restrict-filenames".to_string(),
        "--newline".to_string(),
        "--progress".to_string(),
        "--progress-template".to_string(),
        "download:VV_ACTIVITY:{\"title\":%(info.title)j,\"progress\":%(progress)j}".to_string(),
        "--progress-template".to_string(),
        "postprocess:VV_POSTPROCESS:%(progress)j".to_string(),
        "--print".to_string(),
        "before_dl:VV_MEDIA_PRE:%()j".to_string(),
        "--print".to_string(),
        "after_move:VV_MEDIA_POST:%()j".to_string(),
        "--print".to_string(),
        "after_move:filepath".to_string(),
        "-P".to_string(),
        attempt_output_dir.to_string_lossy().to_string(),
        "-o".to_string(),
        template,
        url.to_string(),
    ];

    // Archive policy supersedes legacy queued format/quality/subtitle preferences.
    let _ = (format_preference, quality_preference, subtitle_mode);
    let subtitle_mode = Some("auto");
    args.extend(["-f", "bv*+ba/b", "-S", "res,fps,hdr:12,quality"].map(str::to_string));
    let policy_plugin = crate::archive_quality::install_plugin(&attempt_output_dir)?;
    args.extend(["--plugin-dirs".to_string(), policy_plugin.to_string_lossy().to_string(),
        "--use-postprocessor".to_string(), "VoxVulgiArchivePolicy:when=pre_process".to_string(),
        "--use-postprocessor".to_string(), "VoxVulgiArchiveMetadata:when=after_move".to_string()]);

    append_yt_dlp_archive_download_options(
        &mut args,
        subtitle_mode,
        yt_dlp_concurrent_fragments,
        &yt_dlp_throttled_rate,
        yt_dlp_file_access_retries,
        yt_dlp_sleep_interval,
        yt_dlp_max_sleep_interval,
        yt_dlp_sleep_requests,
    );
    append_yt_dlp_limit_rate_option(&mut args, yt_dlp_limit_rate.as_deref());

    if !is_playlist_candidate_url(url) {
        args.insert(0, "--no-playlist".to_string());
    }

    let ffmpeg_cmd = paths.ffmpeg_cmd();
    if ffmpeg_cmd.exists() {
        args.push("--ffmpeg-location".to_string());
        args.push(ffmpeg_cmd.to_string_lossy().to_string());
    }

    let mut using_cookie_file = false;
    let mut cookie_file_path: Option<PathBuf> = None;
    if let Some(cookie_file) = trial_cookie_file {
        args.push("--cookies".to_string());
        args.push(cookie_file.to_string_lossy().to_string());
        using_cookie_file = true;
    } else if let Some(cookie) = auth_cookie {
        let trimmed = cookie.trim();
        if !trimmed.is_empty() {
            let cookie_file = write_auth_cookie_as_netscape_file(paths, job_id, url, trimmed)?;
            args.push("--cookies".to_string());
            args.push(cookie_file.to_string_lossy().to_string());
            cookie_file_path = Some(cookie_file);
            using_cookie_file = true;
        }
    }
    let auth_cookie_present = using_cookie_file;

    let mut using_browser_cookies = false;
    if use_browser_cookies_for_url(url, use_browser_cookies) && !using_cookie_file {
        args.push("--cookies-from-browser".to_string());
        args.push(
            browser_cookie_source_for_request(true, browser_cookie_source)?
                .expect("browser source checked"),
        );
        using_browser_cookies = true;
    }
    let js_runtime_available =
        match append_yt_dlp_runtime_args_with(paths, &mut args, url, auth_cookie_present, trial_youtube) {
            Ok(value) => value,
            Err(error) => {
                if let Some(path) = cookie_file_path.as_ref() {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
        };
    // Keep this after every caller-/preset-derived option. Retries clone this already-sanitized
    // command, preserving the same non-bypassable policy.
    enforce_managed_video_yt_dlp_options(&mut args);

    let output_res = if let Some(canceled) = trial_canceled {
        run_yt_dlp_output_mode(
            paths, &args, Some(job_id), YT_DLP_DOWNLOAD_TIMEOUT_SECS, Some(&attempt_output_dir),
            false, Some(canceled), trial_youtube,
        )
    } else {
        let output_res = run_yt_dlp_with_browser_cookie_retry(
            paths, &args, Some(job_id), YT_DLP_DOWNLOAD_TIMEOUT_SECS,
            using_browser_cookies, Some(&attempt_output_dir),
        );
        let output_res = run_yt_dlp_with_dependency_refresh_retry(
            paths, &args, Some(job_id), YT_DLP_DOWNLOAD_TIMEOUT_SECS, url, output_res,
        );
        run_yt_dlp_with_rate_limit_retry(
            paths, &args, Some(job_id), YT_DLP_DOWNLOAD_TIMEOUT_SECS,
            using_browser_cookies, Some(&attempt_output_dir), url, output_res,
        )
    };
    if let Some(path) = cookie_file_path {
        let _ = std::fs::remove_file(path);
    }
    let output = output_res.map_err(|err| {
        augment_yt_dlp_error(
            url,
            err,
            using_browser_cookies,
            auth_cookie_present,
            js_runtime_available,
        )
    })?;
    if trial_canceled.is_none() {
        ingest_ytdlp_download_metadata(paths, &output.stdout, job_id, url)?;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let media_expectations =
        yt_dlp_managed_media_expectations(&stdout, subtitle_mode).map_err(|error| {
            let _ = log_line(
                paths,
                job_id,
                "error",
                "managed_video_track_selection_miss",
                serde_json::json!({
                    "url": redact_url_for_log(url),
                    "error": error.to_string(),
                    "subtitle_mode": subtitle_mode,
                }),
            );
            error
        })?;
    let downloaded = yt_dlp_reported_output_path(&stdout)?;

    let downloaded = if downloaded.is_absolute() {
        downloaded
    } else {
        attempt_output_dir.join(downloaded)
    };
    let meta = std::fs::metadata(&downloaded).map_err(|_| {
        EngineError::InstallFailed(format!(
            "yt-dlp reported a missing file for {}",
            redact_url_for_log(url)
        ))
    })?;
    if meta.len() == 0 {
        return Err(EngineError::InstallFailed(format!(
            "yt-dlp downloaded an empty file for {}",
            redact_url_for_log(url)
        )));
    }

    let probe = validate_managed_mkv_output_with_cancel(
        paths, &downloaded, &media_expectations.validation,
        || trial_canceled.map_or_else(external_command_cancel_requested, |canceled| canceled()), true,
    )
        .map_err(|error| {
            let _ = log_line(
                paths,
                job_id,
                "error",
                "managed_video_track_selection_miss",
                serde_json::json!({
                    "path": &downloaded,
                    "error": error.to_string(),
                    "expected_audio_streams": media_expectations.validation.min_audio_streams,
                    "expected_subtitle_tracks": media_expectations.validation.subtitle_tracks,
                }),
            );
            error
        })?;
    let quality_receipt = crate::archive_quality::validate_output(&output.stdout, &probe)?;
    crate::archive_quality::save(paths, job_id, &quality_receipt)?;
    let removed_sidecars = remove_proven_embedded_subtitle_sidecars(
        paths,
        &downloaded,
        &probe,
        Some(&attempt_marker),
        Some(&attempt_output_dir),
    )?;
    let relative_output = downloaded.strip_prefix(&attempt_output_dir).map_err(|_| {
        EngineError::InstallFailed(format!(
            "yt-dlp output escaped its owned attempt staging root: {}",
            downloaded.to_string_lossy()
        ))
    })?;
    let stable_relative_output =
        stable_yt_dlp_relative_output(relative_output, job_id, &attempt_marker)?;
    let published = downloads_dir.join(stable_relative_output);
    if trial_canceled.is_some_and(|canceled| canceled()) {
        return Err(yt_dlp_cancellation_error(job_runner_shutdown_requested()));
    }
    if let Some(parent) = published.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let publication_now = now_ms();
    let mut publication_receipt = ManagedPublicationReceipt {
        schema_version: MANAGED_PUBLICATION_RECEIPT_SCHEMA_VERSION,
        identity: publication_identity,
        provider: publication_provider.to_string(),
        source_fingerprint: publication_source_fingerprint,
        source_job_id: job_id.to_string(),
        path: published.to_string_lossy().to_string(),
        state: "publishing".to_string(),
        expectations: media_expectations.validation.clone(),
        created_at_ms: publication_now,
        updated_at_ms: publication_now,
    };
    write_managed_publication_receipt(paths, &publication_receipt)?;
    let output_guard = ManagedOutputGuard::acquire_for_profile(
        &published, trial_canceled.is_some() && trial_isolated,
    )?;
    output_guard.publish(&downloaded)?;
    publication_receipt.state = "published".to_string();
    publication_receipt.updated_at_ms = now_ms();
    write_managed_publication_receipt(paths, &publication_receipt)?;
    attempt_guard.cleanup_after_success();
    let subtitle_receipt = if media_expectations.subtitle_selection_state == "selected" {
        "embedded_selected_subtitles"
    } else {
        media_expectations.subtitle_selection_state.as_str()
    };
    // The validated artifact is already atomically published. Keep receipt logging best-effort
    // so a diagnostics write failure cannot turn a successful finalization into a false retry.
    let _ = log_line(
        paths,
        job_id,
        "info",
        "managed_video_output_validated",
        serde_json::json!({
            "path": &published,
            "container": probe.container,
            "video_stream_count": probe.video_stream_count,
            "audio_stream_count": probe.audio_stream_count,
            "subtitle_stream_count": probe.subtitle_streams.len(),
            "subtitle_tracks": probe.subtitle_streams,
            "subtitle_selection_receipt": subtitle_receipt,
            "selected_subtitle_tracks": media_expectations.validation.subtitle_tracks,
            "removed_embedded_subtitle_sidecars": removed_sidecars,
        }),
    );

    Ok(published)
}

pub(crate) fn write_auth_cookie_secret_path(path: &Path, cookie_input: &str) -> Result<()> {
    let cookie_header = normalize_auth_cookie(Some(cookie_input.to_string()))?;
    let Some(cookie_header) = cookie_header.as_deref() else {
        remove_auth_cookie_secret_path(path);
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let text = format!("{cookie_header}\n");
    persistence::atomic_write_text(&path, &text)?;
    Ok(())
}

pub(crate) fn read_auth_cookie_secret_path(path: &Path) -> Option<String> {
    let contents = std::fs::read_to_string(path).ok()?;
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(crate) fn remove_auth_cookie_secret_path(path: &Path) {
    let _ = std::fs::remove_file(path);
}

pub(crate) fn write_job_cookie_secret(paths: &AppPaths, job_id: &str, cookie_header: &str) -> Result<()> {
    paths.ensure_dirs()?;
    write_auth_cookie_secret_path(&paths.job_cookie_secret_path(job_id), cookie_header)
}

fn read_job_cookie_secret(paths: &AppPaths, job_id: &str) -> Option<String> {
    read_auth_cookie_secret_path(&paths.job_cookie_secret_path(job_id))
}

pub(crate) fn remove_job_cookie_secret(paths: &AppPaths, job_id: &str) {
    remove_auth_cookie_secret_path(&paths.job_cookie_secret_path(job_id));
}

/// Resolve a YouTube auth cookie from the global `YoutubeAuthConfig` in Options.
/// Returns `None` if no global config is set or the stored JSON is empty/invalid.
fn resolve_global_youtube_auth_cookie(paths: &AppPaths) -> Option<String> {
    let auth_config = config::load_youtube_auth_config(paths).ok()?;
    let raw_json = auth_config.netscape_cookie_json?;
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return None;
    }
    // The stored value is the raw JSON array from a browser extension.
    // normalize_auth_cookie already handles JSON cookie arrays.
    normalize_auth_cookie(Some(trimmed.to_string()))
        .ok()
        .flatten()
}

fn resolve_global_youtube_browser_source(paths: &AppPaths) -> Option<String> {
    let auth_config = config::load_youtube_auth_config(paths).ok()?;
    normalize_browser_cookie_source(auth_config.browser_cookie_source.as_deref())
        .ok()
        .flatten()
}

fn effective_youtube_browser_source(
    paths: &AppPaths,
    auth_cookie_present: bool,
    requested: bool,
    requested_source: Option<&str>,
) -> Result<Option<String>> {
    if auth_cookie_present {
        return Ok(None);
    }
    if let Some(global_source) = resolve_global_youtube_browser_source(paths) {
        return Ok(Some(global_source));
    }
    browser_cookie_source_for_request(requested, requested_source)
}

fn resolve_youtube_auth_cookie_for_job(
    paths: &AppPaths,
    job_id: &str,
    inline_auth_cookie: Option<String>,
) -> Result<Option<String>> {
    if let Some(global) = resolve_global_youtube_auth_cookie(paths) {
        return Ok(Some(global));
    }
    // A newly connected global browser session supersedes auth material stamped onto
    // older queued jobs. Otherwise a stale per-job cookie can fail after a successful
    // browser preflight and immediately re-arm the shared auth circuit.
    if resolve_global_youtube_browser_source(paths).is_some() {
        return Ok(None);
    }
    if let Some(secret) = read_job_cookie_secret(paths, job_id) {
        return Ok(Some(secret));
    }
    normalize_auth_cookie(inline_auth_cookie)
}

// ----- WP-0263: global Instagram auth (Options-pasted, used for every Instagram op) -----

#[derive(Debug, Clone, Serialize, Deserialize)]
struct InstagramAuthDiskConfig {
    #[serde(default)]
    cookie: Option<String>,
    #[serde(default)]
    browser_cookie_source: Option<String>,
    #[serde(default)]
    credential_generation: u64,
    #[serde(default)]
    credential_fingerprint: String,
    #[serde(default)]
    hold_cleanup_pending: bool,
    #[serde(default)]
    cleanup_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstagramAuthRevision {
    pub configured: bool,
    pub manual_cookie_configured: bool,
    pub browser_cookie_source: Option<String>,
    pub credential_generation: u64,
    pub credential_fingerprint: String,
    pub cleanup_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstagramAuthMutationReceipt {
    pub configured: bool,
    pub manual_cookie_configured: bool,
    pub browser_cookie_source: Option<String>,
    pub credential_generation: u64,
    pub credential_fingerprint: String,
    pub cleanup_warning: Option<String>,
}

static INSTAGRAM_AUTH_WRITER_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
const INSTAGRAM_AUTH_INTERPROCESS_LOCK_TIMEOUT_MS: u32 = 5_000;

fn instagram_auth_writer_lock() -> &'static Mutex<()> {
    INSTAGRAM_AUTH_WRITER_LOCK.get_or_init(|| Mutex::new(()))
}

#[cfg(windows)]
struct InstagramAuthInterprocessGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl Drop for InstagramAuthInterprocessGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows_sys::Win32::System::Threading::ReleaseMutex(self.handle);
            let _ = windows_sys::Win32::Foundation::CloseHandle(self.handle);
        }
    }
}

#[cfg(windows)]
fn acquire_instagram_auth_interprocess_lock(
    paths: &AppPaths,
    timeout_ms: u32,
) -> Result<InstagramAuthInterprocessGuard> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

    let lock_identity = instagram_auth_credential_fingerprint(
        Some(
            &paths
                .instagram_global_auth_cookie_secret_path()
                .to_string_lossy()
                .to_ascii_lowercase(),
        ),
        None,
    );
    let lock_name = std::ffi::OsStr::new(&format!(
        "Local\\VoxVulgiInstagramAuth-{}",
        &lock_identity[..32]
    ))
    .encode_wide()
    .chain(std::iter::once(0))
    .collect::<Vec<_>>();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, lock_name.as_ptr()) };
    if handle.is_null() {
        return Err(EngineError::InstallFailed(format!(
            "could not create the Instagram credential mutation lock: {}",
            std::io::Error::last_os_error()
        )));
    }
    let wait = unsafe { WaitForSingleObject(handle, timeout_ms) };
    if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
        return Ok(InstagramAuthInterprocessGuard { handle });
    }
    unsafe {
        let _ = windows_sys::Win32::Foundation::CloseHandle(handle);
    }
    if wait == WAIT_TIMEOUT {
        return Err(EngineError::InstallFailed(
            "another VoxVulgi process is updating Instagram credentials; retry after it finishes"
                .to_string(),
        ));
    }
    Err(EngineError::InstallFailed(format!(
        "could not acquire the Instagram credential mutation lock: {}",
        std::io::Error::last_os_error()
    )))
}

#[cfg(unix)]
struct InstagramAuthInterprocessGuard {
    file: std::fs::File,
}

#[cfg(unix)]
impl Drop for InstagramAuthInterprocessGuard {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn flock(
                fd: std::os::raw::c_int,
                operation: std::os::raw::c_int,
            ) -> std::os::raw::c_int;
        }
        const LOCK_UN: std::os::raw::c_int = 8;
        unsafe {
            let _ = flock(self.file.as_raw_fd(), LOCK_UN);
        }
    }
}

#[cfg(unix)]
fn acquire_instagram_auth_interprocess_lock(
    paths: &AppPaths,
    timeout_ms: u32,
) -> Result<InstagramAuthInterprocessGuard> {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn flock(fd: std::os::raw::c_int, operation: std::os::raw::c_int) -> std::os::raw::c_int;
    }
    const LOCK_EX: std::os::raw::c_int = 2;
    const LOCK_NB: std::os::raw::c_int = 4;
    let lock_path = paths.config_dir().join("instagram_auth.lock");
    if let Some(parent) = lock_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(lock_path)?;
    let started = std::time::Instant::now();
    while unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) } != 0 {
        if started.elapsed() >= Duration::from_millis(u64::from(timeout_ms)) {
            return Err(EngineError::InstallFailed(
                "another VoxVulgi process is updating Instagram credentials; retry after it finishes"
                    .to_string(),
            ));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(InstagramAuthInterprocessGuard { file })
}

#[cfg(not(any(unix, windows)))]
struct InstagramAuthInterprocessGuard;

#[cfg(not(any(unix, windows)))]
fn acquire_instagram_auth_interprocess_lock(
    _paths: &AppPaths,
    _timeout_ms: u32,
) -> Result<InstagramAuthInterprocessGuard> {
    Err(EngineError::InstallFailed(
        "Instagram credential mutation is unavailable because this platform has no governed interprocess lock"
            .to_string(),
    ))
}

fn instagram_auth_credential_fingerprint(
    cookie: Option<&str>,
    browser_source: Option<&str>,
) -> String {
    let mut hasher = Sha256::new();
    let mut has_any = false;
    if let Some(value) = cookie.map(str::trim).filter(|value| !value.is_empty()) {
        hasher.update(b"instagram-cookie\0");
        hasher.update(value.as_bytes());
        has_any = true;
    }
    if let Some(value) = browser_source
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        hasher.update(b"instagram-browser\0");
        hasher.update(value.as_bytes());
        has_any = true;
    }
    if !has_any {
        hasher.update(b"instagram-disconnected\0");
    }
    hex::encode(hasher.finalize())
}

fn load_instagram_auth_disk_unlocked(paths: &AppPaths) -> Result<InstagramAuthDiskConfig> {
    let path = paths.instagram_global_auth_cookie_secret_path();
    if !path.exists() {
        return Ok(InstagramAuthDiskConfig {
            cookie: None,
            browser_cookie_source: None,
            credential_generation: 0,
            credential_fingerprint: instagram_auth_credential_fingerprint(None, None),
            hold_cleanup_pending: false,
            cleanup_warning: None,
        });
    }
    let contents = std::fs::read_to_string(&path)?;
    if let Ok(mut disk) = serde_json::from_str::<InstagramAuthDiskConfig>(&contents) {
        disk.cookie = normalize_auth_cookie(disk.cookie)?;
        disk.browser_cookie_source =
            normalize_browser_cookie_source(disk.browser_cookie_source.as_deref())?;
        disk.credential_fingerprint = instagram_auth_credential_fingerprint(
            disk.cookie.as_deref(),
            disk.browser_cookie_source.as_deref(),
        );
        return Ok(disk);
    }
    // Backward compatibility: older builds stored the normalized cookie header as plain text.
    let cookie = normalize_auth_cookie(Some(contents))?;
    Ok(InstagramAuthDiskConfig {
        credential_fingerprint: instagram_auth_credential_fingerprint(cookie.as_deref(), None),
        credential_generation: 0,
        cookie,
        browser_cookie_source: None,
        hold_cleanup_pending: false,
        cleanup_warning: None,
    })
}

fn save_instagram_auth_disk_unlocked(
    paths: &AppPaths,
    disk: &InstagramAuthDiskConfig,
) -> Result<()> {
    let path = paths.instagram_global_auth_cookie_secret_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(disk)?;
    persistence::atomic_write_text(&path, &format!("{json}\n"))?;
    Ok(())
}

#[derive(Debug)]
struct InstagramAuthHoldReconcileOutcome {
    disk: InstagramAuthDiskConfig,
    cleanup_warning: Option<String>,
}

fn instagram_auth_revision_from_reconcile_outcome(
    outcome: InstagramAuthHoldReconcileOutcome,
) -> InstagramAuthRevision {
    let manual = outcome.disk.cookie.is_some();
    let browser = outcome.disk.browser_cookie_source.clone();
    InstagramAuthRevision {
        configured: manual || browser.is_some(),
        manual_cookie_configured: manual,
        browser_cookie_source: browser,
        credential_generation: outcome.disk.credential_generation,
        credential_fingerprint: outcome.disk.credential_fingerprint,
        cleanup_warning: outcome
            .cleanup_warning
            .filter(|_| outcome.disk.hold_cleanup_pending),
    }
}

fn reconcile_instagram_auth_hold_unlocked_with<C, S>(
    persisted: InstagramAuthDiskConfig,
    clear_hold: C,
    save: S,
) -> InstagramAuthHoldReconcileOutcome
where
    C: FnOnce() -> Result<()>,
    S: FnOnce(&InstagramAuthDiskConfig) -> Result<()>,
{
    if !persisted.hold_cleanup_pending {
        return InstagramAuthHoldReconcileOutcome {
            disk: persisted,
            cleanup_warning: None,
        };
    }

    match clear_hold() {
        Ok(()) => {
            let mut cleared = persisted.clone();
            cleared.hold_cleanup_pending = false;
            cleared.cleanup_warning = None;
            match save(&cleared) {
                Ok(()) => InstagramAuthHoldReconcileOutcome {
                    disk: cleared,
                    cleanup_warning: None,
                },
                Err(error) => InstagramAuthHoldReconcileOutcome {
                    // Persisted truth remains pending. A later hydration will retry the bounded
                    // cleanup and status write rather than claiming the warning was cleared.
                    disk: persisted,
                    cleanup_warning: Some(format!(
                        "Instagram authentication-hold cleanup succeeded, but its cleared status could not be persisted and will be verified again: {}",
                        redact_auth_credential_locators(&error.to_string())
                    )),
                },
            }
        }
        Err(clear_error) => {
            let warning = format!(
                "Instagram credentials were committed, but the previous authentication hold could not be cleared: {}",
                redact_auth_credential_locators(&clear_error.to_string())
            );
            let mut pending = persisted.clone();
            pending.hold_cleanup_pending = true;
            pending.cleanup_warning = Some(warning.clone());
            match save(&pending) {
                Ok(()) => InstagramAuthHoldReconcileOutcome {
                    disk: pending,
                    cleanup_warning: Some(warning),
                },
                Err(save_error) => InstagramAuthHoldReconcileOutcome {
                    disk: persisted,
                    cleanup_warning: Some(format!(
                        "{warning} Updated cleanup status could not be persisted and will be retried: {}",
                        redact_auth_credential_locators(&save_error.to_string())
                    )),
                },
            }
        }
    }
}

fn reconcile_instagram_auth_hold(
    paths: &AppPaths,
    persisted: InstagramAuthDiskConfig,
    clear: impl FnOnce(&AppPaths) -> Result<()>,
) -> InstagramAuthHoldReconcileOutcome {
    reconcile_instagram_auth_hold_unlocked_with(
        persisted,
        || clear(paths),
        |disk| save_instagram_auth_disk_unlocked(paths, disk),
    )
}

/// Resolve the app-global Instagram auth cookie pasted once in Options.
/// Returns `None` if unset or empty. Stored as a normalized cookie-header secret file
/// (mirrors the per-subscription Instagram cookie storage) rather than a JSON config struct,
/// because the Instagram auth material is a session cookie header, not a browser-extension
/// cookie JSON array.
pub(crate) fn resolve_global_instagram_auth_cookie(paths: &AppPaths) -> Option<String> {
    let _guard = instagram_auth_writer_lock().lock().ok()?;
    load_instagram_auth_disk_unlocked(paths).ok()?.cookie
}

pub(crate) fn resolve_global_instagram_browser_source(paths: &AppPaths) -> Option<String> {
    let _guard = instagram_auth_writer_lock().lock().ok()?;
    normalize_browser_cookie_source(
        load_instagram_auth_disk_unlocked(paths)
            .ok()?
            .browser_cookie_source
            .as_deref(),
    )
    .ok()
    .flatten()
}

pub(crate) fn effective_instagram_browser_source(
    paths: &AppPaths,
    auth_cookie_present: bool,
    requested: bool,
    requested_source: Option<&str>,
) -> Result<Option<String>> {
    if auth_cookie_present {
        return Ok(None);
    }
    if let Some(explicit) = normalize_browser_cookie_source(requested_source)? {
        if requested {
            return Ok(Some(explicit));
        }
    }
    if let Some(global_source) = resolve_global_instagram_browser_source(paths) {
        return Ok(Some(global_source));
    }
    browser_cookie_source_for_request(requested, requested_source)
}

pub(crate) fn instagram_auth_snapshot_with(
    paths: &AppPaths,
    clear: impl FnOnce(&AppPaths) -> Result<()>,
) -> Result<(InstagramAuthRevision, Option<String>, Option<String>)> {
    let _guard = instagram_auth_writer_lock().lock().map_err(|_| {
        EngineError::InstallFailed("instagram auth writer lock is poisoned".to_string())
    })?;
    let _interprocess_guard = acquire_instagram_auth_interprocess_lock(
        paths,
        INSTAGRAM_AUTH_INTERPROCESS_LOCK_TIMEOUT_MS,
    )?;
    let disk = load_instagram_auth_disk_unlocked(paths)?;
    let outcome = reconcile_instagram_auth_hold(paths, disk, clear);
    let cookie = outcome.disk.cookie.clone();
    let browser = outcome.disk.browser_cookie_source.clone();
    Ok((
        instagram_auth_revision_from_reconcile_outcome(outcome),
        cookie,
        browser,
    ))
}

pub(crate) fn replace_global_instagram_auth_cookie_with(
    paths: &AppPaths,
    cookie: Option<String>,
    browser_cookie_source: Option<String>,
    expected_generation: Option<u64>,
    expected_fingerprint: Option<&str>,
    clear: impl FnOnce(&AppPaths) -> Result<()>,
) -> Result<InstagramAuthMutationReceipt> {
    paths.ensure_dirs()?;
    let _guard = instagram_auth_writer_lock().lock().map_err(|_| {
        EngineError::InstallFailed("instagram auth writer lock is poisoned".to_string())
    })?;
    let _interprocess_guard = acquire_instagram_auth_interprocess_lock(
        paths,
        INSTAGRAM_AUTH_INTERPROCESS_LOCK_TIMEOUT_MS,
    )?;
    let current = load_instagram_auth_disk_unlocked(paths)?;
    if expected_generation.is_none() || expected_fingerprint.is_none() {
        return Err(EngineError::InstallFailed(
            "instagram credential revision is unavailable; reload canonical auth status before mutating credentials"
                .to_string(),
        ));
    }
    if expected_generation.is_some_and(|expected| expected != current.credential_generation)
        || expected_fingerprint.is_some_and(|expected| expected != current.credential_fingerprint)
    {
        return Err(EngineError::InstallFailed(
            "instagram credentials changed concurrently; reload the saved credential status before retrying"
                .to_string(),
        ));
    }
    let cookie = normalize_auth_cookie(cookie)?;
    let browser_cookie_source = normalize_browser_cookie_source(browser_cookie_source.as_deref())?;
    let generic_cleanup_warning = "Instagram credentials were committed, but the previous authentication hold still needs cleanup.".to_string();
    let next = InstagramAuthDiskConfig {
        credential_generation: current.credential_generation.saturating_add(1),
        credential_fingerprint: instagram_auth_credential_fingerprint(
            cookie.as_deref(),
            browser_cookie_source.as_deref(),
        ),
        cookie,
        browser_cookie_source,
        hold_cleanup_pending: true,
        cleanup_warning: Some(generic_cleanup_warning.clone()),
    };
    save_instagram_auth_disk_unlocked(paths, &next)?;
    let outcome = reconcile_instagram_auth_hold(paths, next, clear);
    let rev = instagram_auth_revision_from_reconcile_outcome(outcome);
    Ok(InstagramAuthMutationReceipt {
        configured: rev.configured,
        manual_cookie_configured: rev.manual_cookie_configured,
        browser_cookie_source: rev.browser_cookie_source,
        credential_generation: rev.credential_generation,
        credential_fingerprint: rev.credential_fingerprint,
        cleanup_warning: rev.cleanup_warning,
    })
}

/// WP-0263 auth precedence for every Instagram operation:
/// explicit per-job / per-subscription cookie -> global Instagram cookie (Options) ->
/// browser-cookie fallback (handled downstream by yt-dlp when no cookie header resolves).
/// Returns the resolved cookie header, or `None` to signal "fall back to browser cookies".
pub(crate) fn resolve_instagram_auth_cookie(
    paths: &AppPaths,
    explicit_auth_cookie: Option<&str>,
) -> Result<Option<String>> {
    if let Some(explicit) = normalize_auth_cookie(explicit_auth_cookie.map(str::to_string))? {
        return Ok(Some(explicit));
    }
    if let Some(global) = resolve_global_instagram_auth_cookie(paths) {
        return Ok(Some(global));
    }
    Ok(None)
}

fn instagram_auth_block_path(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join("instagram_auth_block.json")
}

fn clear_instagram_auth_block_file(paths: &AppPaths) -> Result<()> {
    let path = instagram_auth_block_path(paths);
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

impl crate::surreal_trial::SurrealTrial {
    pub(crate) fn clear_desktop_instagram_auth_block(&self, paths: &AppPaths) -> Result<()> {
        let _guard = self.lock_trial_work().map_err(EngineError::InstallFailed)?;
        self.query(
            "UPDATE instagram_subscription SET hold_reason=NULL, next_allowed_refresh_at_ms=NULL, updated_at_ms=$now
             WHERE last_failure_class IN ['authentication','challenge_checkpoint'] RETURN NONE;",
            serde_json::json!({"now":now_ms()}),
        ).map_err(EngineError::InstallFailed)?;
        clear_instagram_auth_block_file(paths)
    }

    pub fn desktop_instagram_auth_revision(&self, paths: &AppPaths) -> Result<InstagramAuthRevision> {
        Ok(instagram_auth_snapshot_with(paths, |paths| self.clear_desktop_instagram_auth_block(paths))?.0)
    }

    pub fn desktop_replace_instagram_auth(
        &self,
        paths: &AppPaths,
        cookie: Option<String>,
        expected_generation: Option<u64>,
        expected_fingerprint: Option<&str>,
    ) -> Result<InstagramAuthMutationReceipt> {
        replace_global_instagram_auth_cookie_with(
            paths, cookie, None, expected_generation, expected_fingerprint,
            |paths| self.clear_desktop_instagram_auth_block(paths),
        )
    }

    pub fn desktop_instagram_auth_preflight(
        &self, paths: &AppPaths, url: Option<String>,
    ) -> Result<InstagramAuthPreflightResult> {
        let url = normalize_direct_url(url.as_deref().unwrap_or(DEFAULT_INSTAGRAM_AUTH_PREFLIGHT_URL))?;
        let (revision, cookie, _) = instagram_auth_snapshot_with(
            paths, |paths| self.clear_desktop_instagram_auth_block(paths),
        )?;
        let (ok, message) = if cookie.is_none() {
            (false, "No saved Instagram session was found. Import an isolated session in Options first.".into())
        } else {
            match surreal_instagram::verify_saved_session(paths, &url) {
                Ok(()) => (true, "Instagram accepted the saved session.".into()),
                Err(error) => (false, redact_auth_credential_locators(&error.to_string())),
            }
        };
        if self.desktop_instagram_auth_revision(paths)? != revision {
            return Err(EngineError::InstallFailed(
                "Instagram credential preflight became stale because the saved credentials changed".into(),
            ));
        }
        Ok(InstagramAuthPreflightResult {
            ok, url, title: None, message, checked_at_ms: now_ms(),
            credential_generation: revision.credential_generation,
            credential_fingerprint: revision.credential_fingerprint,
        })
    }
}

fn is_non_media_response(content_type: &str, sniff_prefix: &[u8]) -> bool {
    let ctype = content_type.trim().to_ascii_lowercase();
    if !ctype.is_empty() {
        if is_probable_media_content_type(&ctype) {
            return false;
        }
        if ctype.starts_with("text/")
            || ctype.contains("html")
            || ctype.contains("json")
            || ctype.contains("xml")
            || ctype.contains("javascript")
            || ctype.contains("x-mpegurl")
            || ctype.contains("vnd.apple.mpegurl")
        {
            return true;
        }
    }
    looks_like_textual_error_payload(sniff_prefix)
}

fn is_probable_media_content_type(content_type: &str) -> bool {
    let ctype = content_type.to_ascii_lowercase();
    ctype.starts_with("video/")
        || ctype.starts_with("audio/")
        || ctype.starts_with("image/")
        || ctype.contains("application/octet-stream")
        || ctype.contains("application/mp4")
        || ctype.contains("application/x-matroska")
        || ctype.contains("application/ogg")
}

fn detected_image_extension(content_type: &str, bytes: &[u8]) -> Option<&'static str> {
    let content_type = content_type.to_ascii_lowercase();
    if bytes.starts_with(&[0xff, 0xd8, 0xff])
        && (content_type.is_empty()
            || content_type.contains("jpeg")
            || content_type.contains("jpg"))
    {
        return Some("jpg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && (content_type.is_empty() || content_type.contains("png"))
    {
        return Some("png");
    }
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"))
        && (content_type.is_empty() || content_type.contains("gif"))
    {
        return Some("gif");
    }
    if bytes.len() >= 12
        && &bytes[..4] == b"RIFF"
        && &bytes[8..12] == b"WEBP"
        && (content_type.is_empty() || content_type.contains("webp"))
    {
        return Some("webp");
    }
    if bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && matches!(&bytes[8..12], b"avif" | b"avis")
        && (content_type.is_empty() || content_type.contains("avif"))
    {
        return Some("avif");
    }
    None
}

/// WP-0322 B2: one audio stream that needs its language (and, when yt-dlp reported one, its
/// title) written back into an already-muxed managed MKV output.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AudioLanguageRetag {
    /// `ffmpeg`'s per-type stream index (`s:a:<stream_index>`), i.e. the position within
    /// `probe.audio_streams`, not the absolute container stream index.
    stream_index: usize,
    language: String,
    title: Option<String>,
}

/// WP-0322 B2: decides whether an audio-track validation failure is retaggable in place or a
/// real mismatch that must still fail the download. Reuses the same greedy positional-match
/// rule as [`validate_stream_expectations`] (language + title) to first pair off every expected
/// track that already fully matches; any expected track left over is retaggable only when it
/// wants a language, and exactly one still-unmatched observed track has no language tag but a
/// matching title (yt-dlp reported the language; the app's own mux just failed to write it).
/// Any other kind of leftover (title mismatch, wrong count, or an observed track that already
/// carries a different language) is a real mismatch and returns `None`.
fn plan_audio_language_retag(
    expected: &[StreamExpectation],
    actual: &[StreamExpectation],
) -> Option<Vec<AudioLanguageRetag>> {
    if expected.len() != actual.len() {
        return None;
    }
    let mut consumed = vec![false; actual.len()];
    let mut plan = Vec::new();
    for wanted in expected {
        let exact = actual.iter().enumerate().position(|(index, observed)| {
            !consumed[index]
                && managed_mkv_language_matches(
                    wanted.language.as_deref(),
                    observed.language.as_deref(),
                )
                && metadata_value_matches(&wanted.title, &observed.title)
        });
        if let Some(index) = exact {
            consumed[index] = true;
            continue;
        }
        let language = wanted
            .language
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())?;
        let retag_candidate = actual.iter().enumerate().position(|(index, observed)| {
            !consumed[index]
                && observed.language.is_none()
                && metadata_value_matches(&wanted.title, &observed.title)
        });
        let index = retag_candidate?;
        consumed[index] = true;
        plan.push(AudioLanguageRetag {
            stream_index: index,
            language: language.to_string(),
            title: wanted.title.clone(),
        });
    }
    (!plan.is_empty()).then_some(plan)
}

/// WP-0322 B2: stream-copy remux that only writes `-metadata:s:a:<i>` language/title tags for
/// the planned audio streams, then atomically replaces `output_path` (temp file in the same
/// directory + rename, so the replace is atomic on the same volume on both Windows and POSIX).
fn retag_audio_language_in_place(
    paths: &AppPaths,
    output_path: &Path,
    plan: &[AudioLanguageRetag],
    should_cancel: impl Fn() -> bool,
) -> Result<()> {
    let parent = output_path.parent().ok_or_else(|| {
        EngineError::InstallFailed(format!(
            "managed MKV output has no parent directory to retag: {}",
            output_path.to_string_lossy()
        ))
    })?;
    let file_name = output_path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("output.mkv");
    let temp_path = parent.join(format!(
        "{file_name}.retag-{}.mkv",
        Uuid::new_v4().simple()
    ));

    let mut ff = cmd::command(paths.ffmpeg_cmd());
    ff.args(["-nostdin", "-y"])
        .arg("-i")
        .arg(output_path)
        .args(["-map", "0", "-c", "copy"]);
    for retag in plan {
        ff.arg(format!("-metadata:s:a:{}", retag.stream_index))
            .arg(format!("language={}", retag.language));
        if let Some(title) = retag
            .title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            ff.arg(format!("-metadata:s:a:{}", retag.stream_index))
                .arg(format!("title={title}"));
        }
    }
    ff.arg(&temp_path);
    let output = ffmpeg::run_output_with_cancel(&mut ff, "ffmpeg", should_cancel)?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&temp_path);
        return Err(EngineError::ExternalToolFailed {
            tool: "ffmpeg".to_string(),
            code: output.status.code(),
            stderr: format!(
                "managed MKV audio-language retag remux failed; original retained at {}: {}",
                output_path.to_string_lossy(),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    std::fs::rename(&temp_path, output_path)?;
    Ok(())
}

fn validate_managed_mkv_output(
    paths: &AppPaths,
    output_path: &Path,
    expectations: &ManagedMkvExpectations,
) -> Result<ffmpeg::MediaProbe> {
    validate_managed_mkv_output_with_cancel(
        paths,
        output_path,
        expectations,
        external_command_cancel_requested,
        true,
    )
}

fn validate_managed_mkv_output_with_cancel(
    paths: &AppPaths,
    output_path: &Path,
    expectations: &ManagedMkvExpectations,
    should_cancel: impl Fn() -> bool,
    allow_audio_retag: bool,
) -> Result<ffmpeg::MediaProbe> {
    let extension_is_mkv = output_path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(MANAGED_VIDEO_EXTENSION));
    if !extension_is_mkv {
        return Err(EngineError::InstallFailed(format!(
            "managed video output did not finalize as .mkv: {}",
            output_path.to_string_lossy()
        )));
    }
    let metadata = std::fs::metadata(output_path)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(EngineError::InstallFailed(format!(
            "managed MKV output is missing or empty: {}",
            output_path.to_string_lossy()
        )));
    }
    let mut probe = ffmpeg::probe_with_cancel(paths, output_path, &should_cancel)?;
    if probe.container.as_deref() != Some("matroska") {
        return Err(EngineError::InstallFailed(format!(
            "managed .mkv output has non-Matroska container {:?}: {}",
            probe.container,
            output_path.to_string_lossy()
        )));
    }
    if probe.video_stream_count == 0 {
        return Err(EngineError::InstallFailed(format!(
            "managed MKV output has no video stream: {}",
            output_path.to_string_lossy()
        )));
    }
    if probe.audio_stream_count < expectations.min_audio_streams {
        return Err(EngineError::InstallFailed(format!(
            "managed MKV output lost audio streams (expected at least {}, found {}): {}",
            expectations.min_audio_streams,
            probe.audio_stream_count,
            output_path.to_string_lossy()
        )));
    }
    let observed_audio = |probe: &ffmpeg::MediaProbe| {
        probe
            .audio_streams
            .iter()
            .map(|stream| StreamExpectation {
                language: stream.language.clone(),
                title: stream.title.clone(),
            })
            .collect::<Vec<_>>()
    };
    if let Err(audio_error) = validate_stream_expectations(
        "audio",
        &expectations.audio_tracks,
        &observed_audio(&probe),
        output_path,
    ) {
        // WP-0322 B2: yt-dlp reported a language for a selected audio track but the app's own
        // mux dropped it (no language tag on the muxed stream). Fix the file with a
        // stream-copy remux instead of failing the whole download for a tag the app itself
        // failed to write; only surface the original diagnostic if the retag doesn't actually
        // resolve it.
        match plan_audio_language_retag(&expectations.audio_tracks, &observed_audio(&probe)) {
            Some(plan) if allow_audio_retag => {
                retag_audio_language_in_place(paths, output_path, &plan, &should_cancel)?;
                probe = ffmpeg::probe_with_cancel(paths, output_path, &should_cancel)?;
                validate_stream_expectations(
                    "audio",
                    &expectations.audio_tracks,
                    &observed_audio(&probe),
                    output_path,
                )
                .map_err(|_| audio_error)?;
            }
            _ => return Err(audio_error),
        }
    }
    if probe.subtitle_streams.len() < expectations.subtitle_tracks.len() {
        return Err(EngineError::InstallFailed(format!(
            "managed MKV output lost subtitle streams (expected at least {}, found {}): {}",
            expectations.subtitle_tracks.len(),
            probe.subtitle_streams.len(),
            output_path.to_string_lossy()
        )));
    }
    validate_stream_expectations(
        "subtitle",
        &expectations.subtitle_tracks,
        &probe
            .subtitle_streams
            .iter()
            .map(|stream| StreamExpectation {
                language: stream.language.clone(),
                title: stream.title.clone(),
            })
            .collect::<Vec<_>>(),
        output_path,
    )?;
    Ok(probe)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct StreamExpectation {
    language: Option<String>,
    title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ManagedMkvExpectations {
    min_audio_streams: usize,
    audio_tracks: Vec<StreamExpectation>,
    subtitle_tracks: Vec<StreamExpectation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MuxSubtitleInputFingerprint {
    track_id: String,
    track_version: i64,
    kind: String,
    language: String,
    content_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MuxInputFingerprint {
    schema_version: u32,
    source_media_path: String,
    source_media_bytes: u64,
    source_media_modified_ns: Option<u128>,
    source_media_sha256: String,
    dub_audio_sha256: String,
    keep_original_audio: bool,
    dubbed_audio_language: String,
    original_audio_language: String,
    subtitles: Vec<MuxSubtitleInputFingerprint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PublishedFileIdentity {
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrustedFileStamp {
    bytes: u64,
    file_id: Vec<u8>,
    change_time: i128,
}

#[derive(Debug, Clone)]
struct ActiveArtifactVerification {
    stamp: TrustedFileStamp,
    expected_sha256: String,
}

const ACTIVE_ARTIFACT_VERIFICATION_CACHE_LIMIT: usize = 128;
static ACTIVE_ARTIFACT_VERIFICATION_CACHE: OnceLock<
    Mutex<HashMap<PathBuf, ActiveArtifactVerification>>,
> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct LocalizationPreviewContinuationIntent {
    job_id: String,
    job_type: String,
    params_json: String,
    batch_id: Option<String>,
}

#[derive(Debug, Clone)]
struct LocalizationPreviewPublication {
    generation_id: String,
    item_id: String,
    variant_key: String,
    input_fingerprint_sha256: String,
    input_fingerprint_json: String,
    artifact_path: PathBuf,
    artifact: PublishedFileIdentity,
    staging_path: PathBuf,
    source_job_id: String,
    phase: String,
    qc_intent: Option<LocalizationPreviewContinuationIntent>,
    export_intent: Option<LocalizationPreviewContinuationIntent>,
    qc_job_id: Option<String>,
    export_job_id: Option<String>,
}

fn published_file_identity(path: &Path) -> Result<PublishedFileIdentity> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(EngineError::InstallFailed(format!(
            "managed localization preview is not a file: {}",
            path.to_string_lossy()
        )));
    }
    Ok(PublishedFileIdentity {
        bytes: metadata.len(),
        sha256: sha256_file_hex(path)?,
    })
}

#[cfg(windows)]
fn trusted_file_stamp(path: &Path) -> Result<Option<TrustedFileStamp>> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_ID_INFO,
    };

    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    let handle = file.as_raw_handle();
    let mut basic = std::mem::MaybeUninit::<FILE_BASIC_INFO>::zeroed();
    let basic_ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            basic.as_mut_ptr().cast(),
            std::mem::size_of::<FILE_BASIC_INFO>() as u32,
        )
    } != 0;
    let mut id = std::mem::MaybeUninit::<FILE_ID_INFO>::zeroed();
    let id_ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            id.as_mut_ptr().cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } != 0;
    if !basic_ok || !id_ok {
        // Some remote filesystems do not expose a stable change-time/file ID. They remain
        // supported, but cannot use the cache and are fully hashed on each trust boundary.
        return Ok(None);
    }
    let basic = unsafe { basic.assume_init() };
    let id = unsafe { id.assume_init() };
    let mut file_id = id.VolumeSerialNumber.to_le_bytes().to_vec();
    file_id.extend_from_slice(&id.FileId.Identifier);
    Ok(Some(TrustedFileStamp {
        bytes: metadata.len(),
        file_id,
        change_time: i128::from(basic.ChangeTime),
    }))
}

#[cfg(unix)]
fn trusted_file_stamp(path: &Path) -> Result<Option<TrustedFileStamp>> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path)?;
    let mut file_id = metadata.dev().to_le_bytes().to_vec();
    file_id.extend_from_slice(&metadata.ino().to_le_bytes());
    Ok(Some(TrustedFileStamp {
        bytes: metadata.len(),
        file_id,
        change_time: i128::from(metadata.ctime()) * 1_000_000_000
            + i128::from(metadata.ctime_nsec()),
    }))
}

#[cfg(not(any(windows, unix)))]
fn trusted_file_stamp(_path: &Path) -> Result<Option<TrustedFileStamp>> {
    Ok(None)
}

fn verify_active_localization_artifact(
    artifact_path: &Path,
    expected_bytes: u64,
    expected_sha256: &str,
) -> Result<()> {
    if !artifact_path.is_file() {
        return Err(EngineError::InstallFailed(
            "trusted localization active artifact is missing".to_string(),
        ));
    }
    let before = trusted_file_stamp(artifact_path)?;
    if before
        .as_ref()
        .is_some_and(|stamp| stamp.bytes != expected_bytes)
        || before.is_none() && std::fs::metadata(artifact_path)?.len() != expected_bytes
    {
        return Err(EngineError::InstallFailed(
            "trusted localization active artifact has changed size".to_string(),
        ));
    }
    if let Some(stamp) = before.as_ref() {
        let cache = ACTIVE_ARTIFACT_VERIFICATION_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        if cache
            .lock()
            .map_err(|_| {
                EngineError::InstallFailed(
                    "localization artifact verification cache lock was poisoned".to_string(),
                )
            })?
            .get(artifact_path)
            .is_some_and(|entry| entry.stamp == *stamp && entry.expected_sha256 == expected_sha256)
        {
            return Ok(());
        }
    }

    let actual = published_file_identity(artifact_path)?;
    let after = trusted_file_stamp(artifact_path)?;
    if before != after {
        return Err(EngineError::InstallFailed(
            "trusted localization active artifact changed during verification".to_string(),
        ));
    }
    if actual.bytes != expected_bytes || actual.sha256 != expected_sha256 {
        return Err(EngineError::InstallFailed(
            "trusted localization active artifact content hash no longer matches its committed lineage"
                .to_string(),
        ));
    }
    if let Some(stamp) = after {
        let mut cache = ACTIVE_ARTIFACT_VERIFICATION_CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .map_err(|_| {
                EngineError::InstallFailed(
                    "localization artifact verification cache lock was poisoned".to_string(),
                )
            })?;
        if cache.len() >= ACTIVE_ARTIFACT_VERIFICATION_CACHE_LIMIT
            && !cache.contains_key(artifact_path)
        {
            cache.clear();
        }
        cache.insert(
            artifact_path.to_path_buf(),
            ActiveArtifactVerification {
                stamp,
                expected_sha256: expected_sha256.to_string(),
            },
        );
    }
    Ok(())
}

fn localization_preview_variant_key(variant_label: Option<&str>) -> String {
    normalize_variant_label(variant_label).unwrap_or_default()
}

fn localization_preview_generation(
    item_id: &str,
    variant_key: &str,
    fingerprint: &MuxInputFingerprint,
) -> Result<(String, String, String)> {
    let input_json = serde_json::to_string(fingerprint)?;
    let input_sha256 = sha256_bytes_hex(input_json.as_bytes());
    let generation_hash =
        sha256_bytes_hex(format!("{item_id}\0{variant_key}\0{input_sha256}").as_bytes());
    Ok((
        format!("localization-preview-{generation_hash}"),
        input_sha256,
        input_json,
    ))
}

fn localization_preview_artifact_path(out_dir: &Path, generation_id: &str) -> Result<PathBuf> {
    let hash = generation_id
        .strip_prefix("localization-preview-")
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or_else(|| {
            EngineError::InstallFailed("invalid localization preview generation id".to_string())
        })?;
    Ok(out_dir.join(format!("mux_dub_preview_v1.gen-{hash}.mkv")))
}

fn validate_localization_preview_staging_path(out_dir: &Path, staging_path: &Path) -> Result<()> {
    let Some(attempt_dir) = staging_path.parent() else {
        return Err(EngineError::InstallFailed(
            "localization staging path has no attempt directory".to_string(),
        ));
    };
    let attempt_name = attempt_dir
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    let marker = attempt_name
        .strip_prefix(".vv-attempt-")
        .unwrap_or_default();
    if attempt_dir.parent() != Some(out_dir)
        || marker.len() != 32
        || !marker.bytes().all(|byte| byte.is_ascii_hexdigit())
        || staging_path.file_name().and_then(|value| value.to_str())
            != Some("mux_dub_preview_v1.muxing.mkv")
    {
        return Err(EngineError::InstallFailed(
            "localization staging path escaped its owned attempt directory".to_string(),
        ));
    }
    Ok(())
}

const LOCALIZATION_STAGING_MARKER: &str = "localization_preview_staging.json";
const LOCALIZATION_STAGING_RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
const LOCALIZATION_STAGING_SCAN_LIMIT: usize = 256;
const LOCALIZATION_STAGING_DELETE_LIMIT: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LocalizationPreviewStagingMarker {
    schema_version: u32,
    generation_id: String,
    item_id: String,
    variant_key: String,
    created_at_ms: i64,
}

fn write_localization_preview_staging_marker(
    attempt_dir: &Path,
    marker: &LocalizationPreviewStagingMarker,
) -> Result<()> {
    persistence::atomic_write_text(
        &attempt_dir.join(LOCALIZATION_STAGING_MARKER),
        &serde_json::to_string(marker)?,
    )?;
    Ok(())
}

fn continuation_intent_json(
    value: Option<&LocalizationPreviewContinuationIntent>,
) -> Result<Option<String>> {
    value
        .map(serde_json::to_string)
        .transpose()
        .map_err(EngineError::Json)
}

fn decode_continuation_intent(
    value: Option<String>,
) -> Result<Option<LocalizationPreviewContinuationIntent>> {
    value
        .map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(EngineError::Json)
}

fn validate_localization_preview_publication_lineage(
    row: &LocalizationPreviewPublication,
    item_id: &str,
    variant_key: &str,
    input_sha256: &str,
    input_json: &str,
    artifact_path: &Path,
    qc_intent: Option<&LocalizationPreviewContinuationIntent>,
    export_intent: Option<&LocalizationPreviewContinuationIntent>,
) -> Result<()> {
    let expected_dir = artifact_path.parent().ok_or_else(|| {
        EngineError::InstallFailed(
            "localization artifact path has no derived directory".to_string(),
        )
    })?;
    validate_localization_preview_staging_path(expected_dir, &row.staging_path)?;
    if row.item_id != item_id
        || row.variant_key != variant_key
        || row.input_fingerprint_sha256 != input_sha256
        || row.input_fingerprint_json != input_json
        || row.artifact_path != artifact_path
        || row.qc_intent.as_ref() != qc_intent
        || row.export_intent.as_ref() != export_intent
        || !matches!(row.phase.as_str(), "prepared" | "published" | "committed")
    {
        return Err(EngineError::InstallFailed(
            "trusted localization publication lineage did not match the requested generation"
                .to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn verify_localization_preview_artifact_for_consumer(
    paths: &AppPaths,
    item_id: &str,
    variant_label: Option<&str>,
    generation_id: &str,
    artifact_path: &Path,
    artifact_bytes: u64,
    artifact_sha256: &str,
) -> Result<()> {
    let expected_dir = dub_variant_dir(
        &paths.derived_item_dir(item_id),
        normalize_variant_label(variant_label).as_deref(),
    );
    if localization_preview_artifact_path(&expected_dir, generation_id)?.as_path() != artifact_path {
        return Err(EngineError::InstallFailed(
            "trusted localization active path escaped its derived directory".to_string(),
        ));
    }
    verify_active_localization_artifact(artifact_path, artifact_bytes, artifact_sha256)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalizationPreviewConsumerOutcome {
    Active(PathBuf),
    CanonicalAbsence,
    LineageFailure(String),
}

fn run_post_publication_best_effort<Progress, Log>(
    mut progress: Progress,
    mut log: Log,
) -> (Option<String>, Option<String>)
where
    Progress: FnMut() -> Result<()>,
    Log: FnMut() -> Result<()>,
{
    let progress_error = progress().err().map(|error| error.to_string());
    let log_error = log().err().map(|error| error.to_string());
    (progress_error, log_error)
}

fn sha256_file_hex(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn sha256_bytes_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn full_file_identity(path: &Path) -> Result<(u64, Option<u128>, String)> {
    let metadata = std::fs::metadata(path)?;
    let bytes = metadata.len();
    let modified_ns = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|value| value.as_nanos());
    Ok((bytes, modified_ns, sha256_file_hex(path)?))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct YtDlpManagedMediaExpectations {
    validation: ManagedMkvExpectations,
    subtitles_requested: bool,
    subtitle_selection_state: String,
}

fn yt_dlp_subtitles_requested(subtitle_mode: Option<&str>) -> bool {
    matches!(
        normalize_non_empty(subtitle_mode)
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("auto")
            | Some("embed")
            | Some("auto_srt")
            | Some("auto-srt")
            | Some("manual")
            | Some("subs")
            | Some("srt")
            | Some("sidecar")
    )
}

fn yt_dlp_reported_output_path(stdout: &str) -> Result<PathBuf> {
    // Plain --print filepath sanitizes non-ASCII directories under --restrict-filenames.
    // The JSON receipt retains the actual filesystem path.
    let post = stdout.lines().filter_map(|line| line.strip_prefix("VV_MEDIA_POST:")).last()
        .ok_or_else(|| EngineError::InstallFailed("Missing structured download output path".into()))?;
    let value: serde_json::Value = serde_json::from_str(post)?;
    let path = value.get("filepath").and_then(serde_json::Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .ok_or_else(|| EngineError::InstallFailed("Missing structured download output path".into()))?;
    Ok(PathBuf::from(path))
}

fn yt_dlp_managed_media_expectations(
    stdout: &str,
    subtitle_mode: Option<&str>,
) -> Result<YtDlpManagedMediaExpectations> {
    let parse_last = |marker: &str| -> Result<Option<serde_json::Value>> {
        let Some(info) = stdout
            .lines()
            .filter_map(|line| line.trim().strip_prefix(marker))
            .last()
        else {
            return Ok(None);
        };
        serde_json::from_str(info).map(Some).map_err(|error| {
            EngineError::InstallFailed(format!(
                "yt-dlp selected-track metadata receipt was invalid JSON ({marker}): {error}"
            ))
        })
    };
    // Current yt-dlp releases do not promise identical field placement before download and
    // after post-processing. Keep both receipts: PRE proves the extractor selection and POST
    // proves the postprocessor's final view. VV_MEDIA_INFO remains accepted for queued jobs
    // produced by the immediately preceding build.
    let legacy = parse_last("VV_MEDIA_INFO:")?;
    let pre = parse_last("VV_MEDIA_PRE:")?.or_else(|| legacy.clone());
    let post = parse_last("VV_MEDIA_POST:")?.or_else(|| legacy.clone());
    if pre.is_none() && post.is_none() {
        return Err(EngineError::InstallFailed(
            "yt-dlp did not emit the required pre/post selected-track metadata receipts"
                .to_string(),
        ));
    }
    // PRE is selection intent. Only an explicit video-only PRE selection/source waives audio;
    // missing codec fields remain unknown and therefore retain the normal audio requirement.
    // The final ffprobe is still authoritative for what the MKV actually contains.
    // PRE is the authoritative selection receipt. Prefer its most-specific shape instead of
    // concatenating requested_downloads and requested_formats, because current yt-dlp versions
    // may expose the same formats at both levels. Within the selected array, however, preserve
    // every entry: two audio tracks with identical/missing language metadata are still two
    // selected streams and must not collapse into one validation expectation.
    let pre_selected_formats = pre
        .iter()
        .flat_map(|value| {
            if let Some(downloads) = value
                .get("requested_downloads")
                .and_then(|entry| entry.as_array())
                .filter(|entries| !entries.is_empty())
            {
                return downloads
                    .iter()
                    .flat_map(|download| {
                        download
                            .get("requested_formats")
                            .and_then(|entry| entry.as_array())
                            .filter(|entries| !entries.is_empty())
                            .map(|entries| entries.iter().collect::<Vec<_>>())
                            .unwrap_or_else(|| vec![download])
                    })
                    .collect::<Vec<_>>();
            }
            if let Some(requested) = value
                .get("requested_formats")
                .and_then(|entry| entry.as_array())
                .filter(|entries| !entries.is_empty())
            {
                return requested.iter().collect::<Vec<_>>();
            }
            vec![value]
        })
        .collect::<Vec<_>>();
    let pre_explicitly_video_only = !pre_selected_formats.is_empty()
        && pre_selected_formats.iter().all(|format| {
            let codec_says_none = format
                .get("acodec")
                .and_then(|entry| entry.as_str())
                .is_some_and(|codec| codec.eq_ignore_ascii_case("none"));
            let source_audio_extension_says_none = format.get("acodec").is_none()
                && format
                    .get("audio_ext")
                    .and_then(|entry| entry.as_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("none"))
                && format
                    .get("vcodec")
                    .and_then(|entry| entry.as_str())
                    .is_some_and(|codec| !codec.eq_ignore_ascii_case("none"));
            codec_says_none || source_audio_extension_says_none
        });
    let mut audio_tracks = Vec::new();
    for format in pre_selected_formats.iter().filter(|format| {
        format
            .get("acodec")
            .and_then(|entry| entry.as_str())
            .is_some_and(|codec| !codec.eq_ignore_ascii_case("none"))
    }) {
        let expectation = StreamExpectation {
            language: format
                .get("language")
                .and_then(|entry| entry.as_str())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            title: None,
        };
        audio_tracks.push(expectation);
    }

    let subtitles_requested = yt_dlp_subtitles_requested(subtitle_mode);
    let mut subtitle_tracks = Vec::new();
    let requested_subtitle_values = [
        post.as_ref()
            .and_then(|value| value.get("requested_subtitles")),
        pre.as_ref()
            .and_then(|value| value.get("requested_subtitles")),
    ];
    let selected_subtitles = requested_subtitle_values.iter().flatten().find(|value| {
        value
            .as_object()
            .is_some_and(|selected| !selected.is_empty())
    });
    let saw_explicit_empty_selection = requested_subtitle_values.iter().flatten().any(|value| {
        value.is_null()
            || value
                .as_object()
                .is_some_and(|selected| selected.is_empty())
    });
    if requested_subtitle_values
        .iter()
        .flatten()
        .any(|value| !value.is_null() && !value.is_object())
    {
        return Err(EngineError::InstallFailed(
            "yt-dlp requested_subtitles receipt had an unsupported shape".to_string(),
        ));
    }
    let subtitle_selection_state = if selected_subtitles.is_some() {
        "selected"
    } else if saw_explicit_empty_selection {
        "no_selected_subtitle_available"
    } else if subtitles_requested {
        return Err(EngineError::InstallFailed(
            "yt-dlp selected-track receipt did not state the requested subtitle selection result"
                .to_string(),
        ));
    } else {
        "not_requested"
    };
    if let Some(selected) = selected_subtitles.and_then(|entry| entry.as_object()) {
        let mut languages = selected.keys().cloned().collect::<Vec<_>>();
        languages.sort();
        for language in languages {
            let metadata = selected.get(&language).and_then(|entry| entry.as_object());
            subtitle_tracks.push(StreamExpectation {
                language: Some(language),
                title: metadata
                    .and_then(|entry| entry.get("name"))
                    .and_then(|entry| entry.as_str())
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(str::to_string),
            });
        }
    }

    Ok(YtDlpManagedMediaExpectations {
        validation: ManagedMkvExpectations {
            min_audio_streams: if pre_explicitly_video_only {
                0
            } else {
                audio_tracks.len().max(1)
            },
            audio_tracks,
            subtitle_tracks,
        },
        subtitles_requested,
        subtitle_selection_state: subtitle_selection_state.to_string(),
    })
}

fn metadata_value_matches(expected: &Option<String>, actual: &Option<String>) -> bool {
    let Some(expected) = expected.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return true;
    };
    let Some(actual) = actual.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return false;
    };
    expected
        .replace('_', "-")
        .eq_ignore_ascii_case(&actual.replace('_', "-"))
}

// FFmpeg's Matroska demuxer deliberately omits the language metadata tag for `und`.
// This applies to its probe projection, not Matroska's absent-element default (`eng`).
fn managed_mkv_language_matches(expected: Option<&str>, actual: Option<&str>) -> bool {
    match (expected, actual) {
        (Some(expected), Some(actual)) => subtitle_languages_match(expected, actual),
        (Some(expected), None) => expected.trim().eq_ignore_ascii_case("und"),
        (None, _) => true,
    }
}

fn validate_stream_expectations(
    kind: &str,
    expected: &[StreamExpectation],
    actual: &[StreamExpectation],
    output_path: &Path,
) -> Result<()> {
    let mut consumed = vec![false; actual.len()];
    for wanted in expected {
        let matched = actual.iter().enumerate().position(|(index, observed)| {
            !consumed[index]
                && managed_mkv_language_matches(
                    wanted.language.as_deref(),
                    observed.language.as_deref(),
                )
                && metadata_value_matches(&wanted.title, &observed.title)
        });
        let Some(index) = matched else {
            return Err(EngineError::InstallFailed(format!(
                "managed MKV output is missing expected {kind} track metadata language={:?} title={:?}: {}",
                wanted.language,
                wanted.title,
                output_path.to_string_lossy()
            )));
        };
        consumed[index] = true;
    }
    Ok(())
}

fn expectations_from_probe(probe: &ffmpeg::MediaProbe) -> ManagedMkvExpectations {
    let meaningful_language = |language: &Option<String>| {
        language
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("und"))
            .map(str::to_string)
    };
    ManagedMkvExpectations {
        min_audio_streams: probe.audio_stream_count,
        audio_tracks: probe
            .audio_streams
            .iter()
            .map(|stream| StreamExpectation {
                language: meaningful_language(&stream.language),
                title: stream.title.clone(),
            })
            .collect(),
        subtitle_tracks: probe
            .subtitle_streams
            .iter()
            .map(|stream| StreamExpectation {
                language: meaningful_language(&stream.language),
                title: stream.title.clone(),
            })
            .collect(),
    }
}

/// Remux any playable historical/new video source into a newly managed MKV export.
/// The source is probed rather than trusted by extension, every source stream is mapped, and
/// the destination is not replaced until the staged MKV passes the same stream/metadata proof.
pub fn export_managed_video_as_mkv(
    paths: &AppPaths,
    source_path: &Path,
    destination_path: &Path,
) -> Result<ffmpeg::MediaProbe> {
    export_managed_video_as_mkv_with_scope(paths, source_path, destination_path, false)
}

pub(crate) fn export_isolated_managed_video_as_mkv(
    paths: &AppPaths,
    source_path: &Path,
    destination_path: &Path,
) -> Result<ffmpeg::MediaProbe> {
    export_managed_video_as_mkv_with_scope(paths, source_path, destination_path, true)
}

fn export_managed_video_as_mkv_with_scope(
    paths: &AppPaths,
    source_path: &Path,
    destination_path: &Path,
    isolated_input: bool,
) -> Result<ffmpeg::MediaProbe> {
    if destination_path
        .extension()
        .and_then(|value| value.to_str())
        .is_none_or(|value| !value.eq_ignore_ascii_case(MANAGED_VIDEO_EXTENSION))
    {
        return Err(EngineError::InstallFailed(format!(
            "managed video export destination must end in .mkv: {}",
            destination_path.to_string_lossy()
        )));
    }
    let source_probe = if isolated_input {
        ffmpeg::probe_isolated_import(paths, source_path)?
    } else {
        ffmpeg::probe(paths, source_path)?
    };
    if source_probe.video_stream_count == 0 {
        return Err(EngineError::InstallFailed(format!(
            "managed video export source has no video stream: {}",
            source_path.to_string_lossy()
        )));
    }
    if let Some(parent) = destination_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let output_guard = ManagedOutputGuard::acquire(destination_path)?;
    let file_name = destination_path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("managed_export.mkv");
    let attempt_marker = Uuid::new_v4().simple().to_string();
    let staging_parent = destination_path.parent().ok_or_else(|| {
        EngineError::InstallFailed(format!(
            "managed video export destination has no parent: {}",
            destination_path.to_string_lossy()
        ))
    })?;
    let attempt_guard = AttemptDirectoryGuard::acquire(staging_parent, &attempt_marker)?;
    let staging_path = attempt_guard
        .path()
        .join(format!("{file_name}.exporting.mkv"));

    let mut ff = cmd::command(paths.ffmpeg_cmd());
    ff.args(["-nostdin", "-y"]);
    if isolated_input {
        ff.args(ffmpeg::ISOLATED_IMPORT_INPUT_OPTIONS);
    }
    ff.arg("-i")
        .arg(source_path)
        .args([
            "-map",
            "0",
            "-map_metadata",
            "0",
            "-map_chapters",
            "0",
            "-c",
            "copy",
        ])
        .arg(&staging_path);
    let output = ffmpeg::run_output(&mut ff, "ffmpeg")?;
    if !output.status.success() {
        return Err(EngineError::ExternalToolFailed {
            tool: "ffmpeg".to_string(),
            code: output.status.code(),
            stderr: format!(
                "managed MKV export remux failed; source retained at {}: {}",
                source_path.to_string_lossy(),
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    let validated = validate_managed_mkv_output(
        paths,
        &staging_path,
        &expectations_from_probe(&source_probe),
    )?;

    output_guard.publish(&staging_path)?;
    Ok(validated)
}

fn is_generated_embedded_subtitle_sidecar(path: &Path, video_stem: &str) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    let Some(suffix) = name.strip_prefix(video_stem) else {
        return false;
    };
    if !suffix.starts_with('.') {
        return false;
    }
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "srt" | "vtt" | "ass" | "lrc"
            )
        })
}

fn subtitle_sidecar_language(path: &Path, video_stem: &str) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let suffix = name.strip_prefix(video_stem)?.strip_prefix('.')?;
    let mut language = suffix.rsplit_once('.')?.0.trim().to_string();
    loop {
        let lower = language.to_ascii_lowercase();
        let matched = [
            ".forced",
            "-forced",
            "_forced",
            " (forced)",
            "[forced]",
            ".sdh",
            "-sdh",
            "_sdh",
            " (sdh)",
            "[sdh]",
            ".cc",
            "-cc",
            "_cc",
        ]
        .into_iter()
        .find(|qualifier| lower.ends_with(qualifier));
        let Some(qualifier) = matched else {
            break;
        };
        language.truncate(language.len().saturating_sub(qualifier.len()));
        language = language.trim_end_matches(['.', '-', '_', ' ']).to_string();
    }
    (!language.is_empty()).then_some(language)
}

fn canonical_language_key(raw: &str) -> String {
    let normalized = raw.trim().replace('_', "-").to_ascii_lowercase();
    let mut parts = normalized.split('-').filter(|part| !part.is_empty());
    let primary = parts.next().unwrap_or("");
    let primary = match primary {
        "ar" | "ara" => "ara",
        "bg" | "bul" => "bul",
        "cs" | "ces" | "cze" => "ces",
        "da" | "dan" => "dan",
        "de" | "deu" | "ger" => "deu",
        "el" | "ell" | "gre" => "ell",
        "en" | "eng" => "eng",
        "es" | "spa" => "spa",
        "et" | "est" => "est",
        "fa" | "fas" | "per" => "fas",
        "fi" | "fin" => "fin",
        "fr" | "fra" | "fre" => "fra",
        "he" | "heb" => "heb",
        "hi" | "hin" => "hin",
        "hr" | "hrv" => "hrv",
        "hu" | "hun" => "hun",
        "id" | "ind" => "ind",
        "it" | "ita" => "ita",
        "ja" | "jpn" => "jpn",
        "ko" | "kor" => "kor",
        "lt" | "lit" => "lit",
        "lv" | "lav" => "lav",
        "ms" | "msa" | "may" => "msa",
        "nl" | "nld" | "dut" => "nld",
        "no" | "nor" => "nor",
        "pl" | "pol" => "pol",
        "pt" | "por" => "por",
        "ro" | "ron" | "rum" => "ron",
        "ru" | "rus" => "rus",
        "sk" | "slk" | "slo" => "slk",
        "sl" | "slv" => "slv",
        "sr" | "srp" => "srp",
        "sv" | "swe" => "swe",
        "th" | "tha" => "tha",
        "tr" | "tur" => "tur",
        "uk" | "ukr" => "ukr",
        "vi" | "vie" => "vie",
        "zh" | "zho" | "chi" => "zho",
        "und" | "unknown" => "und",
        other => other,
    };
    std::iter::once(primary)
        .chain(parts)
        .collect::<Vec<_>>()
        .join("-")
}

fn subtitle_languages_match(expected: &str, actual: &str) -> bool {
    canonical_language_key(expected) == canonical_language_key(actual)
}

fn normalized_subtitle_payload(
    paths: &AppPaths,
    input: &Path,
    stream_map: &str,
    output: &Path,
) -> Result<String> {
    let mut ff = cmd::command(paths.ffmpeg_cmd());
    ff.args(["-nostdin", "-y"])
        .arg("-i")
        .arg(input)
        .args(["-map", stream_map, "-c:s", "srt"])
        .arg(output);
    let result = ffmpeg::run_output(&mut ff, "ffmpeg")?;
    if !result.status.success() {
        return Err(EngineError::ExternalToolFailed {
            tool: "ffmpeg".to_string(),
            code: result.status.code(),
            stderr: String::from_utf8_lossy(&result.stderr).trim().to_string(),
        });
    }
    let raw = std::fs::read_to_string(output);
    let _ = std::fs::remove_file(output);
    let raw = raw?;
    Ok(raw
        .replace("\r\n", "\n")
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string())
}

fn remove_proven_embedded_subtitle_sidecars(
    paths: &AppPaths,
    video_path: &Path,
    probe: &ffmpeg::MediaProbe,
    attempt_marker: Option<&str>,
    attempt_root: Option<&Path>,
) -> Result<usize> {
    let Some(parent) = video_path.parent() else {
        return Ok(0);
    };
    let Some(stem) = video_path.file_stem().and_then(|value| value.to_str()) else {
        return Ok(0);
    };
    let Some(attempt_marker) = attempt_marker
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        // Historical or caller-supplied files have no current-attempt ownership proof. Even an
        // exact embedded-content match does not authorize deleting an arbitrary neighboring file.
        return Ok(0);
    };
    let ownership_suffix = format!("_vvattempt-{attempt_marker}");
    let Some(attempt_root) = attempt_root else {
        return Ok(0);
    };
    let nested_yt_dlp_attempt = attempt_root.file_name().and_then(|value| value.to_str())
        == Some(attempt_marker)
        && attempt_root
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|value| value.to_str())
            == Some(".vv-attempts");
    let legacy_attempt_root_name = format!(".vv-attempt-{attempt_marker}");
    let direct_owned_attempt = attempt_root.file_name().and_then(|value| value.to_str())
        == Some(&legacy_attempt_root_name);
    if (!nested_yt_dlp_attempt && !direct_owned_attempt)
        || video_path.strip_prefix(attempt_root).is_err()
        || !stem.ends_with(&ownership_suffix)
    {
        return Ok(0);
    }
    let mut proven_paths = Vec::new();
    for entry in std::fs::read_dir(parent)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() || !is_generated_embedded_subtitle_sidecar(&path, stem) {
            continue;
        }
        let language = subtitle_sidecar_language(&path, stem).ok_or_else(|| {
            EngineError::InstallFailed(format!(
                "subtitle sidecar language could not be identified; file retained: {}",
                path.to_string_lossy()
            ))
        })?;
        let comparison_id = Uuid::new_v4();
        let sidecar_comparison = parent.join(format!(".subtitle-sidecar-{comparison_id}.srt"));
        let sidecar_payload = normalized_subtitle_payload(
            paths,
            &path,
            "0:0",
            &sidecar_comparison,
        )
        .map_err(|error| {
            let _ = std::fs::remove_file(&sidecar_comparison);
            EngineError::InstallFailed(format!(
                "subtitle sidecar could not be normalized for exact embedding proof; file retained: {} ({error})",
                path.to_string_lossy()
            ))
        })?;
        let mut proven = false;
        for stream in probe.subtitle_streams.iter().filter(|stream| {
            stream
                .language
                .as_deref()
                .is_some_and(|embedded| subtitle_languages_match(&language, embedded))
        }) {
            let Some(index) = stream.index else {
                continue;
            };
            let embedded_comparison =
                parent.join(format!(".subtitle-embedded-{comparison_id}-{index}.srt"));
            let embedded_payload = normalized_subtitle_payload(
                paths,
                video_path,
                &format!("0:{index}"),
                &embedded_comparison,
            );
            let _ = std::fs::remove_file(&embedded_comparison);
            if embedded_payload.is_ok_and(|payload| payload == sidecar_payload) {
                proven = true;
                break;
            }
        }
        if !proven {
            return Err(EngineError::InstallFailed(format!(
                "subtitle sidecar has no exact content-matching embedded stream; all sidecars retained: {} (language={language})",
                path.to_string_lossy()
            )));
        }
        proven_paths.push(path);
    }
    for path in &proven_paths {
        std::fs::remove_file(path)?;
    }
    Ok(proven_paths.len())
}

fn looks_like_textual_error_payload(sniff_prefix: &[u8]) -> bool {
    if sniff_prefix.is_empty() {
        return false;
    }
    let head = String::from_utf8_lossy(sniff_prefix);
    let trimmed = head.trim_start().to_ascii_lowercase();
    trimmed.starts_with("<!doctype html")
        || trimmed.starts_with("<html")
        || trimmed.starts_with("<?xml")
        || trimmed.starts_with("{\"")
        || trimmed.starts_with("{")
        || trimmed.starts_with("[")
}

fn suggested_download_filename(url: &str, job_id: &str) -> String {
    let raw_name = url
        .parse::<ureq::http::Uri>()
        .ok()
        .and_then(|uri| {
            uri.path()
                .rsplit('/')
                .next()
                .map(|segment| segment.to_string())
        })
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| format!("download.{MANAGED_VIDEO_EXTENSION}"));

    let mut safe_name = sanitize_filename_component(&raw_name);
    if safe_name.is_empty() {
        safe_name = format!("download.{MANAGED_VIDEO_EXTENSION}");
    }

    let mut path = PathBuf::from(&safe_name);
    path.set_extension(MANAGED_VIDEO_EXTENSION);

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("download");
    let stem = bounded_direct_filename_stem(stem);
    let suffix = &job_id[..job_id.len().min(8)];
    format!("{stem}_{suffix}.{MANAGED_VIDEO_EXTENSION}")
}

fn suggested_image_download_filename(url: &str, job_id: &str, extension: &str) -> String {
    let raw_name = url
        .parse::<ureq::http::Uri>()
        .ok()
        .and_then(|uri| uri.path().rsplit('/').next().map(str::to_string))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "image".to_string());
    let safe_name = sanitize_filename_component(&raw_name);
    let path = PathBuf::from(if safe_name.is_empty() {
        "image".to_string()
    } else {
        safe_name
    });
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("image");
    let stem = bounded_direct_filename_stem(stem);
    let suffix = &job_id[..job_id.len().min(8)];
    format!("{stem}_{suffix}.{extension}")
}

fn bounded_direct_filename_stem(stem: &str) -> &str {
    const MAX_DIRECT_STEM_BYTES: usize = 72;
    &stem[..stem.len().min(MAX_DIRECT_STEM_BYTES)]
}

fn sanitize_filename_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }

    let trimmed = out.trim_matches(|ch| ch == '.' || ch == '_').to_string();
    if trimmed.is_empty() {
        return String::new();
    }

    let mut limited = trimmed;
    if limited.len() > 80 {
        limited.truncate(80);
    }
    limited
}

fn atempo_chain_for_factor(factor: f32) -> String {
    let mut remaining = factor.max(0.0001) as f64;
    let mut parts: Vec<f64> = Vec::new();

    // FFmpeg atempo supports [0.5, 2.0]. Chain filters if needed.
    while remaining > 2.0 {
        parts.push(2.0);
        remaining /= 2.0;
    }
    while remaining < 0.5 {
        parts.push(0.5);
        remaining /= 0.5;
    }
    parts.push(remaining);

    parts
        .into_iter()
        .map(|v| format!("atempo={:.6}", v))
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn normalize_lang_tag(raw: Option<&str>) -> Option<String> {
    let v = raw?.trim().to_lowercase();
    if v.is_empty() {
        return None;
    }
    let named = match v.as_str() {
        "english" => "eng",
        "japanese" => "jpn",
        "korean" => "kor",
        "french" => "fra",
        "german" => "deu",
        "spanish" => "spa",
        "portuguese" => "por",
        "italian" => "ita",
        "dutch" => "nld",
        "chinese" => "zho",
        "unknown" => "und",
        _ => return Some(canonical_language_key(&v)),
    };
    Some(named.to_string())
}

pub(crate) fn normalize_variant_label(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut prev_underscore = false;
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '_'
        };
        if mapped == '_' {
            if prev_underscore {
                continue;
            }
            prev_underscore = true;
        } else {
            prev_underscore = false;
        }
        out.push(mapped);
    }
    let out = out.trim_matches('_');
    if out.is_empty() {
        None
    } else {
        Some(out.to_string())
    }
}

pub(crate) fn normalize_separation_backend(raw: Option<&str>) -> Option<String> {
    match raw.map(|value| value.trim().to_ascii_lowercase()) {
        Some(value) if value == "demucs" || value == "demucs_two_stems_v1" => {
            Some("demucs".to_string())
        }
        Some(value) if value == "spleeter" || value == "spleeter_2stems" => {
            Some("spleeter".to_string())
        }
        Some(_) => Some("spleeter".to_string()),
        None => None,
    }
}

pub(crate) fn tts_variant_dir(item_dir: &Path, backend_dir: &str, variant_label: Option<&str>) -> PathBuf {
    let mut dir = item_dir.join("tts_preview").join(backend_dir);
    if let Some(label) = normalize_variant_label(variant_label) {
        dir = dir.join("variants").join(label);
    }
    dir
}

fn dub_variant_dir(item_dir: &Path, variant_label: Option<&str>) -> PathBuf {
    let mut dir = item_dir.join("dub_preview");
    if let Some(label) = normalize_variant_label(variant_label) {
        dir = dir.join("alternates").join(label);
    }
    dir
}

fn tts_manifest_path(item_dir: &Path, backend_dir: &str, variant_label: Option<&str>) -> PathBuf {
    tts_variant_dir(item_dir, backend_dir, variant_label).join("manifest.json")
}

#[derive(Debug, Clone)]
struct TtsManifestCandidateRef {
    backend_id: String,
    variant_label: Option<String>,
    manifest_path: PathBuf,
}

#[derive(Debug, Clone)]
struct LoadedTtsManifestCandidate {
    backend_id: String,
    variant_label: Option<String>,
    manifest_path: PathBuf,
    meta: TtsManifestMeta,
}

pub(crate) fn canonical_tts_backend_id(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "openvoice_v2" | "voice_preserving_local_v1" | "dub_voice_preserving_v1" => {
            "openvoice_v2".to_string()
        }
        "tts_neural_local_v1" | "kokoro" => "tts_neural_local_v1".to_string(),
        "pyttsx3_v1" | "tts_preview_pyttsx3_v1" => "pyttsx3_v1".to_string(),
        "cosyvoice" | "cosyvoice2" | "cosyvoice_2" => "cosyvoice".to_string(),
        other => other.to_string(),
    }
}

pub(crate) fn tts_backend_dir_name(raw: &str) -> String {
    match canonical_tts_backend_id(raw).as_str() {
        "openvoice_v2" => "dub_voice_preserving_v1".to_string(),
        "tts_neural_local_v1" => "tts_neural_local_v1".to_string(),
        "pyttsx3_v1" => "pyttsx3_v1".to_string(),
        _ => raw.trim().to_ascii_lowercase(),
    }
}

fn tts_backend_ids_match(left: &str, right: &str) -> bool {
    canonical_tts_backend_id(left) == canonical_tts_backend_id(right)
}

/// Neural TTS script arguments naming the product-pinned Kokoro snapshot files (config, weights
/// and the voices directory) for the pinned revision, so the script never resolves the Hugging
/// Face `refs/main` file. Managed runtimes ship that ref with a trailing newline, which
/// huggingface_hub keeps, so an offline revision lookup through it finds nothing.
pub(crate) fn kokoro_pinned_snapshot_args(paths: &AppPaths) -> Result<Vec<std::ffi::OsString>> {
    let pin = &crate::pinned_dependency_manifest::manifest().tts_neural_local_v1.kokoro_model;
    let snapshot = paths
        .huggingface_cache_dir()
        .join("hub")
        .join(format!("models--{}", pin.repo_id.replace('/', "--")))
        .join("snapshots")
        .join(&pin.revision);
    let pinned = |matches: &dyn Fn(&str) -> bool| -> Result<PathBuf> {
        let file = pin.files.iter().find(|file| matches(&file.filename)).ok_or_else(|| {
            EngineError::InstallFailed("the Kokoro pin does not name a required snapshot file".to_string())
        })?;
        let path = snapshot.join(&file.filename);
        if !path.is_file() {
            return Err(EngineError::InstallFailed(format!(
                "Neural TTS local pack is missing the pinned Kokoro file {}. Open Diagnostics -> Tools -> Install Neural TTS local pack.",
                path.display()
            )));
        }
        Ok(path)
    };
    let config = pinned(&|name| name == "config.json")?;
    let model = pinned(&|name| name.ends_with(".pth"))?;
    let voice = pinned(&|name| name.starts_with("voices/"))?;
    let voices = voice.parent().map(Path::to_path_buf).unwrap_or_else(|| snapshot.join("voices"));
    Ok(vec![
        "--kokoro-config".into(), config.into_os_string(),
        "--kokoro-model".into(), model.into_os_string(),
        "--kokoro-voices".into(), voices.into_os_string(),
    ])
}

pub(crate) fn tts_backend_priority(backend_id: &str) -> i32 {
    match canonical_tts_backend_id(backend_id).as_str() {
        "openvoice_v2" => 300,
        "tts_neural_local_v1" => 200,
        "pyttsx3_v1" => 100,
        _ => 50,
    }
}

fn normalize_backend_id(raw: Option<&str>) -> Option<String> {
    raw.map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(canonical_tts_backend_id)
}

fn canonical_managed_dub_backend_id(raw: &str) -> Option<String> {
    match canonical_tts_backend_id(raw).as_str() {
        "openvoice_v2" => Some("openvoice_v2".to_string()),
        "cosyvoice" => Some("cosyvoice".to_string()),
        _ => None,
    }
}

#[cfg(not(feature = "surreal_only"))]
fn resolve_managed_dub_backend_id(
    paths: &AppPaths,
    item_id: &str,
    pipeline: Option<&LocalizationPipelineOptions>,
) -> Result<String> {
    if let Some(raw) = pipeline.and_then(|value| value.tts_backend_id.as_deref()) {
        return canonical_managed_dub_backend_id(raw).ok_or_else(|| {
            EngineError::InstallFailed(format!(
                "unsupported managed dub backend `{}`; choose openvoice_v2 or cosyvoice",
                raw.trim()
            ))
        });
    }

    if let Some(plan) = voice_plans::get_item_voice_plan(paths, item_id)? {
        if let Some(id) = plan
            .preferred_backend_id
            .as_deref()
            .and_then(canonical_managed_dub_backend_id)
        {
            return Ok(id);
        }
        if let Some(id) = plan
            .fallback_backend_id
            .as_deref()
            .and_then(canonical_managed_dub_backend_id)
        {
            return Ok(id);
        }
    }

    Ok(voice_backends::managed_default_backend_id(paths))
}

fn list_tts_manifest_candidate_refs(item_dir: &Path) -> Vec<TtsManifestCandidateRef> {
    let tts_root = item_dir.join("tts_preview");
    let mut out: Vec<TtsManifestCandidateRef> = Vec::new();
    let Ok(entries) = std::fs::read_dir(&tts_root) else {
        return out;
    };

    for entry in entries.flatten() {
        let backend_dir = entry.path();
        if !backend_dir.is_dir() {
            continue;
        }
        let Some(backend_id) = backend_dir.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        out.push(TtsManifestCandidateRef {
            backend_id: backend_id.to_string(),
            variant_label: None,
            manifest_path: backend_dir.join("manifest.json"),
        });

        let variants_dir = backend_dir.join("variants");
        let Ok(variant_entries) = std::fs::read_dir(&variants_dir) else {
            continue;
        };
        for variant_entry in variant_entries.flatten() {
            let variant_dir = variant_entry.path();
            if !variant_dir.is_dir() {
                continue;
            }
            let Some(label) = variant_dir.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            out.push(TtsManifestCandidateRef {
                backend_id: backend_id.to_string(),
                variant_label: normalize_variant_label(Some(label)),
                manifest_path: variant_dir.join("manifest.json"),
            });
        }
    }

    out.sort_by(|a, b| {
        a.backend_id
            .cmp(&b.backend_id)
            .then_with(|| a.variant_label.cmp(&b.variant_label))
    });
    out
}

fn load_tts_manifest_candidate(
    candidate: &TtsManifestCandidateRef,
) -> Option<LoadedTtsManifestCandidate> {
    if !candidate.manifest_path.exists() {
        return None;
    }
    let bytes = std::fs::read(&candidate.manifest_path).ok()?;
    let mut meta = serde_json::from_slice::<TtsManifestMeta>(&bytes).ok()?;
    if meta
        .backend
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
    {
        meta.backend = Some(candidate.backend_id.clone());
    }
    Some(LoadedTtsManifestCandidate {
        backend_id: meta
            .backend
            .as_deref()
            .map(canonical_tts_backend_id)
            .unwrap_or_else(|| canonical_tts_backend_id(&candidate.backend_id)),
        variant_label: candidate.variant_label.clone(),
        manifest_path: candidate.manifest_path.clone(),
        meta,
    })
}

fn select_tts_manifest_candidate(
    paths: &AppPaths,
    item_id: &str,
    track_id: Option<&str>,
    variant_label: Option<&str>,
    preferred_backend_id: Option<&str>,
) -> Result<Option<LoadedTtsManifestCandidate>> {
    let item_dir = paths.derived_item_dir(item_id);
    let requested_track_id = normalize_non_empty(track_id).map(|value| value.to_string());
    let requested_variant = normalize_variant_label(variant_label);
    let preferred_backend_id = normalize_backend_id(preferred_backend_id);
    let mut best: Option<(i32, LoadedTtsManifestCandidate)> = None;

    for candidate_ref in list_tts_manifest_candidate_refs(&item_dir) {
        if requested_variant.is_some()
            && candidate_ref.variant_label.is_some()
            && candidate_ref.variant_label != requested_variant
        {
            continue;
        }
        let Some(candidate) = load_tts_manifest_candidate(&candidate_ref) else {
            continue;
        };
        if candidate
            .meta
            .item_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .is_some_and(|value| value != item_id)
        {
            continue;
        }
        if let Some(track_id) = requested_track_id.as_deref() {
            let Some(meta_track_id) = candidate
                .meta
                .track_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            if meta_track_id != track_id {
                continue;
            }
        }

        let mut score = if requested_variant.is_some() {
            if candidate.variant_label == requested_variant {
                200
            } else if candidate.variant_label.is_none() {
                60
            } else {
                0
            }
        } else if candidate.variant_label.is_none() {
            120
        } else {
            20
        };
        if let Some(preferred_backend_id) = preferred_backend_id.as_deref() {
            if tts_backend_ids_match(&candidate.backend_id, preferred_backend_id) {
                score += 1000;
            } else {
                score -= 100;
            }
        } else {
            score += tts_backend_priority(&candidate.backend_id);
        }

        match &best {
            Some((best_score, best_candidate))
                if *best_score > score
                    || (*best_score == score
                        && best_candidate.manifest_path <= candidate.manifest_path) => {}
            _ => best = Some((score, candidate)),
        }
    }

    Ok(best.map(|(_, candidate)| candidate))
}

pub(crate) fn normalize_localization_batch_item_ids(item_ids: Vec<String>) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for item_id in item_ids {
        let item_id = item_id.trim().to_string();
        if item_id.is_empty() || !seen.insert(item_id.clone()) {
            continue;
        }
        out.push(item_id);
    }
    if out.len() > 500 {
        return Err(EngineError::InstallFailed(
            "batch dubbing supports at most 500 items per submission".to_string(),
        ));
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub(crate) struct ExperimentalBatchBackendTarget {
    pub(crate) backend_id: String,
    pub(crate) variant_label: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ExperimentalBatchBackendTargets {
    pub(crate) backends: Vec<ExperimentalBatchBackendTarget>,
    pub(crate) warnings: Vec<String>,
}

pub(crate) fn normalize_experimental_backend_batch_backend_ids(
    backend_ids: Vec<String>,
) -> Result<Vec<String>> {
    const MAX_EXPERIMENTAL_BATCH_BACKENDS: usize = 8;
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for backend_id in backend_ids {
        let Some(normalized) = normalize_backend_id(Some(&backend_id)) else {
            continue;
        };
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    if out.len() > MAX_EXPERIMENTAL_BATCH_BACKENDS {
        return Err(EngineError::InstallFailed(format!(
            "experimental backend batch supports at most {MAX_EXPERIMENTAL_BATCH_BACKENDS} backends per submission"
        )));
    }
    Ok(out)
}

pub(crate) fn resolve_experimental_backend_batch_targets(
    paths: &AppPaths,
    backend_ids: &[String],
    variant_label: Option<&str>,
    batch_id: &str,
) -> Result<ExperimentalBatchBackendTargets> {
    let mut backends: Vec<ExperimentalBatchBackendTarget> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let variant_label = experimental_batch_variant_label(variant_label, batch_id);
    for backend_id in backend_ids {
        let detail = voice_backend_adapters::get_voice_backend_adapter_detail(paths, backend_id)?;
        let backend_id = detail.template.backend_id.clone();
        let render_ready = detail
            .config
            .as_ref()
            .map(|value| value.enabled)
            .unwrap_or(false)
            && detail
                .config
                .as_ref()
                .map(|value| !value.render_command.is_empty())
                .unwrap_or(false)
            && detail
                .last_probe
                .as_ref()
                .map(|value| value.ready)
                .unwrap_or(false);
        if !render_ready {
            let summary = detail
                .last_probe
                .as_ref()
                .map(|value| value.summary.clone())
                .unwrap_or_else(|| "No successful probe recorded yet.".to_string());
            warnings.push(format!(
                "Skipped backend {} because it is not render-ready. {}",
                detail.template.display_name, summary
            ));
            continue;
        }
        backends.push(ExperimentalBatchBackendTarget {
            backend_id,
            variant_label: variant_label.clone(),
        });
    }
    Ok(ExperimentalBatchBackendTargets { backends, warnings })
}

fn experimental_batch_variant_label(raw: Option<&str>, batch_id: &str) -> Option<String> {
    normalize_variant_label(raw).or_else(|| {
        let short_batch = batch_id.chars().take(8).collect::<String>();
        normalize_variant_label(Some(&format!("batch_{short_batch}")))
    })
}

#[cfg(not(feature = "surreal_only"))]
fn apply_item_pipeline_preset_voice_defaults(
    paths: &AppPaths,
    item_id: &str,
    track_doc: &subtitles::SubtitleDocument,
) -> Result<Vec<String>> {
    let Some(applied) = config::load_item_localization_pipeline_preset(paths, item_id)? else {
        return Ok(Vec::new());
    };
    if applied.voice_defaults_applied
        || (applied.preset.default_voice_template_id.is_none()
            && applied.preset.default_voice_cast_pack_id.is_none())
    {
        return Ok(Vec::new());
    }
    let current_speakers = track_doc
        .segments
        .iter()
        .filter_map(|segment| segment.speaker.as_deref())
        .map(str::trim)
        .filter(|speaker| !speaker.is_empty())
        .map(str::to_string)
        .collect::<HashSet<_>>();
    if current_speakers.is_empty() {
        return Ok(Vec::new());
    }

    let mut notes = Vec::new();
    if let Some(template_id) = applied.preset.default_voice_template_id.as_deref() {
        let mappings =
            auto_match_template_speakers(paths, template_id, item_id, &current_speakers)?;
        if mappings.is_empty() {
            notes.push(format!(
                "Pipeline preset '{}' selected voice template {template_id}, but no speakers auto-matched.",
                applied.preset.name
            ));
        } else {
            let count = mappings.len();
            voice_templates::apply_voice_template_to_item(
                paths,
                item_id,
                template_id,
                &mappings,
                applied.preset.default_voice_cast_pack_id.is_none(),
            )?;
            notes.push(format!(
                "Pipeline preset '{}' applied voice template {template_id} to {count} speaker(s).",
                applied.preset.name
            ));
        }
    }
    if let Some(pack_id) = applied.preset.default_voice_cast_pack_id.as_deref() {
        let mappings = auto_match_cast_pack_roles(paths, pack_id, item_id, &current_speakers)?;
        if mappings.is_empty() {
            notes.push(format!(
                "Pipeline preset '{}' selected voice cast pack {pack_id}, but no roles auto-matched.",
                applied.preset.name
            ));
        } else {
            let count = mappings.len();
            voice_cast_packs::apply_voice_cast_pack_to_item(
                paths, item_id, pack_id, &mappings, true,
            )?;
            notes.push(format!(
                "Pipeline preset '{}' applied voice cast pack {pack_id} to {count} speaker(s).",
                applied.preset.name
            ));
        }
    }
    config::mark_item_localization_pipeline_voice_defaults_applied(paths, item_id)?;
    Ok(notes)
}

#[cfg(not(feature = "surreal_only"))]
fn latest_source_track(
    paths: &AppPaths,
    item_id: &str,
) -> Result<Option<subtitle_tracks::SubtitleTrackRow>> {
    let tracks = subtitle_tracks::list_tracks(paths, item_id)?;
    Ok(tracks
        .into_iter()
        .filter(|track| track.kind == "source")
        .max_by_key(|track| track.version))
}

#[cfg(not(feature = "surreal_only"))]
fn latest_translated_english_track(
    paths: &AppPaths,
    item_id: &str,
) -> Result<Option<subtitle_tracks::SubtitleTrackRow>> {
    let tracks = subtitle_tracks::list_tracks(paths, item_id)?;
    Ok(tracks
        .into_iter()
        .filter(|track| {
            track.kind == "translated"
                && normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng")
        })
        .max_by_key(|track| track.version))
}

#[cfg(not(feature = "surreal_only"))]
fn auto_match_template_speakers(
    paths: &AppPaths,
    template_id: &str,
    item_id: &str,
    current_speakers: &HashSet<String>,
) -> Result<Vec<voice_templates::VoiceTemplateApplyMapping>> {
    let detail = voice_templates::get_voice_template(paths, template_id)?;
    let existing_by_key: HashMap<String, speakers::ItemSpeakerSetting> =
        speakers::list_item_speaker_settings(paths, item_id)?
            .into_iter()
            .map(|setting| (setting.speaker_key.clone(), setting))
            .collect();
    let mut template_display_map: HashMap<String, String> = HashMap::new();
    for speaker in &detail.speakers {
        let key = speaker
            .display_name
            .as_deref()
            .map(normalize_match_token)
            .filter(|value| !value.is_empty())
            .unwrap_or_default();
        if !key.is_empty() {
            template_display_map
                .entry(key)
                .or_insert_with(|| speaker.speaker_key.clone());
        }
    }
    let mut used_template_keys: HashSet<String> = HashSet::new();
    let mut mappings: Vec<voice_templates::VoiceTemplateApplyMapping> = Vec::new();
    let only_template_key = if detail.speakers.len() == 1 {
        detail
            .speakers
            .first()
            .map(|speaker| speaker.speaker_key.clone())
    } else {
        None
    };

    let mut current = current_speakers.iter().cloned().collect::<Vec<_>>();
    current.sort();
    for item_speaker_key in current {
        let current_label = existing_by_key
            .get(&item_speaker_key)
            .and_then(|setting| setting.display_name.clone())
            .unwrap_or_else(|| item_speaker_key.clone());
        let direct = detail
            .speakers
            .iter()
            .find(|speaker| speaker.speaker_key == item_speaker_key)
            .map(|speaker| speaker.speaker_key.clone());
        let by_name = template_display_map
            .get(&normalize_match_token(&current_label))
            .cloned();
        let mapped = direct.or(by_name).or_else(|| {
            if current_speakers.len() == 1 {
                only_template_key.clone()
            } else {
                None
            }
        });
        let Some(template_speaker_key) = mapped else {
            continue;
        };
        if !used_template_keys.insert(template_speaker_key.clone()) {
            continue;
        }
        mappings.push(voice_templates::VoiceTemplateApplyMapping {
            item_speaker_key,
            template_speaker_key,
        });
    }
    Ok(mappings)
}

#[cfg(not(feature = "surreal_only"))]
fn auto_match_cast_pack_roles(
    paths: &AppPaths,
    pack_id: &str,
    item_id: &str,
    current_speakers: &HashSet<String>,
) -> Result<Vec<voice_cast_packs::VoiceCastPackApplyMapping>> {
    let detail = voice_cast_packs::get_voice_cast_pack(paths, pack_id)?;
    let existing_by_key: HashMap<String, speakers::ItemSpeakerSetting> =
        speakers::list_item_speaker_settings(paths, item_id)?
            .into_iter()
            .map(|setting| (setting.speaker_key.clone(), setting))
            .collect();
    let mut role_display_map: HashMap<String, String> = HashMap::new();
    for role in &detail.roles {
        let key = role
            .display_name
            .as_deref()
            .map(normalize_match_token)
            .filter(|value| !value.is_empty())
            .unwrap_or_default();
        if !key.is_empty() {
            role_display_map
                .entry(key)
                .or_insert_with(|| role.role_key.clone());
        }
    }
    let only_role_key = if detail.roles.len() == 1 {
        detail.roles.first().map(|role| role.role_key.clone())
    } else {
        None
    };
    let mut used_roles: HashSet<String> = HashSet::new();
    let mut current = current_speakers.iter().cloned().collect::<Vec<_>>();
    current.sort();
    let mut mappings: Vec<voice_cast_packs::VoiceCastPackApplyMapping> = Vec::new();
    for item_speaker_key in current {
        let current_label = existing_by_key
            .get(&item_speaker_key)
            .and_then(|setting| setting.display_name.clone())
            .unwrap_or_else(|| item_speaker_key.clone());
        let direct = detail
            .roles
            .iter()
            .find(|role| role.role_key == item_speaker_key)
            .map(|role| role.role_key.clone());
        let by_name = role_display_map
            .get(&normalize_match_token(&current_label))
            .cloned();
        let mapped = direct.or(by_name).or_else(|| {
            if current_speakers.len() == 1 {
                only_role_key.clone()
            } else {
                None
            }
        });
        let Some(pack_role_key) = mapped else {
            continue;
        };
        if !used_roles.insert(pack_role_key.clone()) {
            continue;
        }
        mappings.push(voice_cast_packs::VoiceCastPackApplyMapping {
            item_speaker_key,
            pack_role_key,
        });
    }
    Ok(mappings)
}

pub(crate) fn normalize_match_token(value: &str) -> String {
    let mut out = String::new();
    for ch in value.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SpeakerRenderSettings {
    pub(crate) voice_id: Option<String>,
    pub(crate) primary_profile_path: Option<String>,
    pub(crate) profile_paths: Vec<String>,
    pub(crate) style_preset: Option<String>,
    pub(crate) prosody_preset: Option<String>,
    pub(crate) pronunciation_overrides: Option<String>,
    pub(crate) render_mode: Option<String>,
    pub(crate) subtitle_prosody_mode: Option<String>,
}

#[cfg(not(feature = "surreal_only"))]
fn speaker_render_settings_by_key(
    paths: &AppPaths,
    item_id: &str,
) -> Result<HashMap<String, SpeakerRenderSettings>> {
    let mut map = HashMap::new();
    for setting in speakers::list_item_speaker_settings(paths, item_id)? {
        map.insert(
            setting.speaker_key,
            SpeakerRenderSettings {
                voice_id: setting.tts_voice_id,
                primary_profile_path: setting.tts_voice_profile_path,
                profile_paths: setting.tts_voice_profile_paths,
                style_preset: setting.style_preset,
                prosody_preset: setting.prosody_preset,
                pronunciation_overrides: setting.pronunciation_overrides,
                render_mode: setting.render_mode,
                subtitle_prosody_mode: setting.subtitle_prosody_mode,
            },
        );
    }
    Ok(map)
}

pub(crate) fn apply_speaker_overrides(
    settings_by_key: &mut HashMap<String, SpeakerRenderSettings>,
    overrides: &[SpeakerRenderOverride],
) {
    for override_value in overrides {
        let speaker_key = override_value.speaker_key.trim();
        if speaker_key.is_empty() {
            continue;
        }
        let entry = settings_by_key.entry(speaker_key.to_string()).or_default();
        if let Some(tts_voice_id) = normalize_non_empty(override_value.tts_voice_id.as_deref()) {
            entry.voice_id = Some(tts_voice_id.to_string());
        }
        let profile_paths = normalize_profile_override_paths(
            override_value.tts_voice_profile_path.as_deref(),
            &override_value.tts_voice_profile_paths,
        );
        if !profile_paths.is_empty() {
            entry.primary_profile_path = profile_paths.first().cloned();
            entry.profile_paths = profile_paths;
        }
        if let Some(value) = normalize_non_empty(override_value.style_preset.as_deref()) {
            entry.style_preset = Some(value.to_string());
        }
        if let Some(value) = normalize_non_empty(override_value.prosody_preset.as_deref()) {
            entry.prosody_preset = Some(value.to_string());
        }
        if let Some(value) = normalize_non_empty(override_value.pronunciation_overrides.as_deref())
        {
            entry.pronunciation_overrides = Some(value.to_string());
        }
        if let Some(value) = normalize_non_empty(override_value.render_mode.as_deref()) {
            entry.render_mode = Some(value.to_string());
        }
        if let Some(value) = normalize_non_empty(override_value.subtitle_prosody_mode.as_deref()) {
            entry.subtitle_prosody_mode = Some(value.to_string());
        }
    }
}

fn normalize_profile_override_paths(
    single_path: Option<&str>,
    profile_paths: &[String],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for path in profile_paths {
        let trimmed = path.trim();
        if trimmed.is_empty() || out.iter().any(|existing| existing == trimmed) {
            continue;
        }
        out.push(trimmed.to_string());
    }
    if out.is_empty() {
        if let Some(single_path) = normalize_non_empty(single_path) {
            out.push(single_path.to_string());
        }
    }
    out
}

fn subtitle_prosody_enabled(settings: &SpeakerRenderSettings) -> bool {
    settings.subtitle_prosody_mode.as_deref() != Some("off")
}

fn apply_pronunciation_overrides(text: &str, overrides: Option<&str>) -> String {
    let Some(overrides) = overrides.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }) else {
        return text.to_string();
    };

    let mut rules: Vec<(String, String)> = Vec::new();
    for raw_line in overrides.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let separator = if let Some(index) = line.find("=>") {
            Some((index, 2_usize))
        } else if let Some(index) = line.find("->") {
            Some((index, 2_usize))
        } else if let Some(index) = line.find('=') {
            Some((index, 1_usize))
        } else {
            None
        };
        let Some((index, separator_len)) = separator else {
            continue;
        };
        let from = line[..index].trim();
        let to = line[index + separator_len..].trim();
        if from.is_empty() || to.is_empty() {
            continue;
        }
        rules.push((from.to_string(), to.to_string()));
    }
    rules.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));

    let mut out = text.to_string();
    for (from, to) in rules {
        out = out.replace(&from, &to);
    }
    out
}

pub(crate) fn prepare_tts_text(text: &str, settings: &SpeakerRenderSettings) -> String {
    let mut out = apply_pronunciation_overrides(text, settings.pronunciation_overrides.as_deref());
    if subtitle_prosody_enabled(settings) {
        let lines: Vec<&str> = out
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if !lines.is_empty() {
            let joiner = match settings.prosody_preset.as_deref() {
                Some("slower") | Some("warmer") => ", ",
                Some("more_excited") => "! ",
                Some("less_robotic") => "; ",
                Some("tighter_timing") => " ",
                _ => ". ",
            };
            out = lines.join(joiner);
        }

        if matches!(settings.prosody_preset.as_deref(), Some("slower")) {
            out = out.replace(';', ".").replace(" - ", ", ");
        } else if matches!(settings.prosody_preset.as_deref(), Some("less_robotic")) {
            out = out.replace(" - ", ", ");
        } else if matches!(settings.prosody_preset.as_deref(), Some("tighter_timing")) {
            out = out
                .replace(" - ", " ")
                .replace(", ", " ")
                .replace("; ", " ");
        }
    } else {
        out = out.replace('\n', " ");
    }

    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() {
        return out;
    }

    let desired_terminal = match (
        settings.style_preset.as_deref(),
        settings.prosody_preset.as_deref(),
    ) {
        (_, Some("more_excited")) | (Some("game_show_energy"), _) => Some("!"),
        (_, Some("tighter_timing")) => None,
        (Some("soft"), _) => Some("..."),
        (Some("documentary_narrator"), _) | (Some("authoritative"), _) => Some("."),
        _ => Some("."),
    };

    match desired_terminal {
        Some("!") if out.ends_with('.') => {
            out.pop();
            out.push('!');
        }
        Some(terminal) if !matches!(out.chars().last(), Some('.' | '!' | '?' | '…')) => {
            out.push_str(terminal);
        }
        _ => {}
    }

    out
}

pub(crate) fn analyze_audio_for_qc(
    paths: &AppPaths,
    input_path: &Path,
    temp_dir: &Path,
    slug: &str,
) -> Result<VoiceAudioStats> {
    std::fs::create_dir_all(temp_dir)?;
    let temp_path = temp_dir.join(format!("{slug}.wav"));
    ffmpeg::extract_audio_wav_16k_mono(paths, input_path, &temp_path)?;
    analyze_wav_stats(&temp_path)
}

pub(crate) fn analyze_wav_stats(path: &Path) -> Result<VoiceAudioStats> {
    let mut reader = hound::WavReader::open(path).map_err(|e| {
        EngineError::InstallFailed(format!(
            "open wav for QC failed ({}): {e}",
            path.to_string_lossy()
        ))
    })?;
    let spec = reader.spec();
    let sample_rate = spec.sample_rate.max(1);
    let samples = if spec.sample_format == hound::SampleFormat::Float {
        reader.samples::<f32>().flatten().collect::<Vec<_>>()
    } else {
        let scale = if spec.bits_per_sample <= 1 {
            1.0_f32
        } else {
            ((1_u64 << (spec.bits_per_sample - 1)) - 1) as f32
        };
        reader
            .samples::<i32>()
            .flatten()
            .map(|sample| (sample as f32) / scale.max(1.0))
            .collect::<Vec<_>>()
    };
    if samples.is_empty() {
        return Ok(VoiceAudioStats::default());
    }

    let mut peak_abs = 0.0_f32;
    let mut sum_sq = 0.0_f64;
    let mut clipped = 0usize;
    let mut silent = 0usize;
    let mut zero_cross = 0usize;
    let mut prev_sign = 0i8;

    for sample in &samples {
        let abs = sample.abs();
        peak_abs = peak_abs.max(abs);
        sum_sq += (abs as f64) * (abs as f64);
        if abs >= 0.995 {
            clipped += 1;
        }
        if abs <= 0.0015 {
            silent += 1;
        }
        let sign = if *sample > 0.0 {
            1
        } else if *sample < 0.0 {
            -1
        } else {
            0
        };
        if prev_sign != 0 && sign != 0 && sign != prev_sign {
            zero_cross += 1;
        }
        if sign != 0 {
            prev_sign = sign;
        }
    }

    let duration_ms = ((samples.len() as f64) * 1000.0 / (sample_rate as f64)).round() as i64;
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    Ok(VoiceAudioStats {
        duration_ms,
        sample_rate,
        peak_abs,
        rms,
        clipped_ratio: clipped as f32 / samples.len() as f32,
        silence_ratio: silent as f32 / samples.len() as f32,
        zero_cross_ratio: zero_cross as f32 / samples.len() as f32,
        pitch_hz: estimate_pitch_hz(&samples, sample_rate),
    })
}

fn estimate_pitch_hz(samples: &[f32], sample_rate: u32) -> Option<f32> {
    if samples.len() < 800 {
        return None;
    }
    let window = samples.len().min((sample_rate as usize) * 2);
    let slice = &samples[..window];
    let mean = slice.iter().copied().sum::<f32>() / slice.len() as f32;
    let centered = slice.iter().map(|sample| sample - mean).collect::<Vec<_>>();
    let energy = centered.iter().map(|sample| sample * sample).sum::<f32>() / centered.len() as f32;
    if energy < 0.00002 {
        return None;
    }
    let min_lag = ((sample_rate as f32) / 320.0).round() as usize;
    let max_lag = ((sample_rate as f32) / 70.0).round() as usize;
    let mut best_lag = 0usize;
    let mut best_score = 0.0_f32;
    for lag in min_lag.max(1)..max_lag.min(centered.len().saturating_sub(1)) {
        let mut score = 0.0_f32;
        for i in 0..(centered.len() - lag) {
            score += centered[i] * centered[i + lag];
        }
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }
    if best_lag == 0 || best_score <= 0.0 {
        return None;
    }
    let normalized = best_score / centered.len() as f32;
    if normalized < 0.01 {
        return None;
    }
    Some(sample_rate as f32 / best_lag as f32)
}

fn median_pitch_hz(values: &[f32]) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    let mut ordered = values.to_vec();
    ordered.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(ordered[ordered.len() / 2])
}

pub(crate) struct LocalizationQcInput<'a> {
    pub(crate) item_id: &'a str,
    pub(crate) track_id: &'a str,
    pub(crate) document: &'a subtitles::SubtitleDocument,
    pub(crate) variant_label: Option<&'a str>,
    pub(crate) manifest: Option<(&'a Path, &'a TtsManifestMeta)>,
    pub(crate) speaker_settings: &'a [speakers::ItemSpeakerSetting],
    pub(crate) temp_dir: &'a Path,
}

pub(crate) fn load_isolated_qc_manifest(paths: &AppPaths, path: &Path) -> Result<TtsManifestMeta> {
    let mut manifest: TtsManifestMeta = serde_json::from_slice(&std::fs::read(path)?)?;
    for segment in &mut manifest.segments {
        if let Some(audio_path) = &mut segment.audio_path {
            *audio_path = dub_render::owned_file(paths, Path::new(audio_path))?.to_string_lossy().into_owned();
        }
    }
    Ok(manifest)
}

pub(crate) fn build_localization_qc_report(
    paths: &AppPaths,
    input: LocalizationQcInput<'_>,
    mark_progress: impl FnOnce() -> Result<()>,
) -> Result<QcReportV1> {
    let doc = input.document;
    fn wav_duration_ms_best_effort(path: &Path) -> Option<i64> {
        let reader = hound::WavReader::open(path).ok()?;
        let spec = reader.spec();
        if spec.sample_rate == 0 {
            return None;
        }
        let frames = reader.duration() as f64;
        let seconds = frames / (spec.sample_rate as f64);
        Some((seconds * 1000.0).round() as i64)
    }

    let mut tts_backend: Option<String> = None;
    let mut tts_manifest_file_path: Option<String> = None;
    let mut tts_duration_by_index: HashMap<u32, i64> = HashMap::new();
    let mut manifest_segments: Vec<TtsPreviewManifestSegment> = Vec::new();

    if let Some((path, manifest)) = input.manifest {
        tts_backend = manifest.backend.clone();
        tts_manifest_file_path = Some(path.to_string_lossy().into_owned());
        manifest_segments = manifest.segments.clone();

        for seg in &manifest.segments {
            if !seg.audio_exists {
                continue;
            }
            let audio_path = seg
                .audio_path
                .as_deref()
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            let Some(audio_path) = audio_path else {
                continue;
            };
            if !audio_path.exists() {
                continue;
            }

            if let Some(ms) = wav_duration_ms_best_effort(&audio_path) {
                tts_duration_by_index.insert(seg.index, ms);
            } else if let Ok(probe) = ffmpeg::probe(paths, &audio_path) {
                if let Some(ms) = probe.duration_ms {
                    tts_duration_by_index.insert(seg.index, ms);
                }
            }
        }
    }

    let thresholds = QcThresholds {
        cps_warn: 17.0,
        cps_fail: 23.0,
        line_chars_warn: 42,
        line_chars_fail: 55,
        overlap_warn_ms: 40,
    };

    let mut issues: Vec<QcIssueRecord> = Vec::new();
    let mut prev_end_ms: Option<i64> = None;

    for seg in &doc.segments {
        let window_ms = (seg.end_ms - seg.start_ms).max(0);
        let seconds = (window_ms as f64) / 1000.0;
        let text = seg.text.trim();
        let char_count = text.chars().filter(|c| !c.is_whitespace()).count();

        if text.is_empty() {
            issues.push(QcIssueRecord {
                kind: "empty_text".to_string(),
                severity: "warn".to_string(),
                segment_index: seg.index,
                start_ms: seg.start_ms,
                end_ms: seg.end_ms,
                message: "Segment text is empty.".to_string(),
                value: None,
                speaker_key: seg.speaker.clone(),
                artifact_path: None,
            });
        }

        for line in seg.text.replace('\r', "").split('\n') {
            let len = line.chars().count();
            if len >= thresholds.line_chars_fail {
                issues.push(QcIssueRecord {
                    kind: "line_length".to_string(),
                    severity: "fail".to_string(),
                    segment_index: seg.index,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    message: format!(
                        "Line exceeds {} chars (got {}).",
                        thresholds.line_chars_fail, len
                    ),
                    value: Some(len as f64),
                    speaker_key: seg.speaker.clone(),
                    artifact_path: None,
                });
            } else if len >= thresholds.line_chars_warn {
                issues.push(QcIssueRecord {
                    kind: "line_length".to_string(),
                    severity: "warn".to_string(),
                    segment_index: seg.index,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    message: format!(
                        "Line exceeds {} chars (got {}).",
                        thresholds.line_chars_warn, len
                    ),
                    value: Some(len as f64),
                    speaker_key: seg.speaker.clone(),
                    artifact_path: None,
                });
            }
        }

        if seconds > 0.05 && char_count > 0 {
            let cps = (char_count as f64) / seconds;
            if cps >= thresholds.cps_fail as f64 {
                issues.push(QcIssueRecord {
                    kind: "cps".to_string(),
                    severity: "fail".to_string(),
                    segment_index: seg.index,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    message: format!("High reading speed: {:.1} CPS.", cps),
                    value: Some(cps),
                    speaker_key: seg.speaker.clone(),
                    artifact_path: None,
                });
            } else if cps >= thresholds.cps_warn as f64 {
                issues.push(QcIssueRecord {
                    kind: "cps".to_string(),
                    severity: "warn".to_string(),
                    segment_index: seg.index,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    message: format!("Reading speed: {:.1} CPS.", cps),
                    value: Some(cps),
                    speaker_key: seg.speaker.clone(),
                    artifact_path: None,
                });
            }
        }

        if let Some(prev_end) = prev_end_ms {
            if seg.start_ms < prev_end - thresholds.overlap_warn_ms {
                issues.push(QcIssueRecord {
                    kind: "overlap".to_string(),
                    severity: "warn".to_string(),
                    segment_index: seg.index,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    message: format!(
                        "Segment overlaps previous by {} ms.",
                        (prev_end - seg.start_ms).max(0)
                    ),
                    value: Some(((prev_end - seg.start_ms).max(0)) as f64),
                    speaker_key: seg.speaker.clone(),
                    artifact_path: None,
                });
            }
        }
        prev_end_ms = Some(seg.end_ms);

        if let Some(tts_ms) = tts_duration_by_index.get(&seg.index).copied() {
            if window_ms > 0 && tts_ms > window_ms + 120 {
                issues.push(QcIssueRecord {
                    kind: "tts_timing".to_string(),
                    severity: "fail".to_string(),
                    segment_index: seg.index,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    message: format!(
                        "Dub audio longer than window (tts={}ms window={}ms).",
                        tts_ms, window_ms
                    ),
                    value: Some(((tts_ms - window_ms) as f64).max(0.0)),
                    speaker_key: seg.speaker.clone(),
                    artifact_path: None,
                });
            } else if window_ms > 0 && tts_ms < (window_ms / 2).saturating_sub(200) {
                issues.push(QcIssueRecord {
                    kind: "tts_timing".to_string(),
                    severity: "warn".to_string(),
                    segment_index: seg.index,
                    start_ms: seg.start_ms,
                    end_ms: seg.end_ms,
                    message: format!(
                        "Dub audio much shorter than window (tts={}ms window={}ms).",
                        tts_ms, window_ms
                    ),
                    value: Some(((window_ms - tts_ms) as f64).max(0.0)),
                    speaker_key: seg.speaker.clone(),
                    artifact_path: None,
                });
            }
        }
    }

    mark_progress()?;
    std::fs::create_dir_all(input.temp_dir)?;
    let (voice_report, voice_issues) =
        collect_voice_qc_with_settings(paths, input.speaker_settings, &manifest_segments, input.temp_dir)?;
    issues.extend(voice_issues);

    let mut by_kind: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    for issue in &issues {
        *by_kind.entry(issue.kind.clone()).or_insert(0) += 1;
    }

    let issues_total = issues.len();
    Ok(QcReportV1 {
        schema_version: 1,
        generated_at_ms: now_ms(),
        item_id: input.item_id.to_owned(),
        track_id: input.track_id.to_owned(),
        lang: doc.lang.clone(),
        variant_label: input.variant_label.map(str::to_owned),
        thresholds,
        tts_backend,
        tts_manifest_path: tts_manifest_file_path,
        issues,
        voice: voice_report,
        summary: QcSummary {
            total_segments: doc.segments.len(),
            issues_total,
            issues_by_kind: by_kind,
        },
    })
}

pub(crate) fn collect_voice_qc_with_settings(
    paths: &AppPaths,
    speaker_settings: &[speakers::ItemSpeakerSetting],
    manifest_segments: &[TtsPreviewManifestSegment],
    temp_dir: &Path,
) -> Result<(VoiceQcReportSection, Vec<QcIssueRecord>)> {
    let mut report = VoiceQcReportSection::default();
    let mut issues: Vec<QcIssueRecord> = Vec::new();
    let mut reference_pitch_by_speaker: HashMap<String, Vec<f32>> = HashMap::new();

    for setting in speaker_settings {
        for (index, path) in setting.tts_voice_profile_paths.iter().enumerate() {
            let path = PathBuf::from(path);
            if !path.exists() {
                issues.push(QcIssueRecord {
                    kind: "voice_reference_missing".to_string(),
                    severity: "fail".to_string(),
                    segment_index: 0,
                    start_ms: 0,
                    end_ms: 0,
                    message: format!(
                        "Speaker {} reference file is missing: {}",
                        setting.speaker_key,
                        path.to_string_lossy()
                    ),
                    value: None,
                    speaker_key: Some(setting.speaker_key.clone()),
                    artifact_path: Some(path.to_string_lossy().to_string()),
                });
                continue;
            }
            let stats = analyze_audio_for_qc(
                paths,
                &path,
                temp_dir,
                &format!(
                    "ref_{}_{}",
                    normalize_match_token(&setting.speaker_key),
                    index
                ),
            )?;
            if let Some(pitch_hz) = stats.pitch_hz {
                reference_pitch_by_speaker
                    .entry(setting.speaker_key.clone())
                    .or_default()
                    .push(pitch_hz);
            }
            let warnings = voice_qc_messages(&stats, true, None, Some(&setting.speaker_key));
            for (kind, severity, message, value) in &warnings {
                issues.push(QcIssueRecord {
                    kind: kind.clone(),
                    severity: severity.clone(),
                    segment_index: 0,
                    start_ms: 0,
                    end_ms: 0,
                    message: message.clone(),
                    value: *value,
                    speaker_key: Some(setting.speaker_key.clone()),
                    artifact_path: Some(path.to_string_lossy().to_string()),
                });
            }
            report.references.push(VoiceReferenceQcRecord {
                speaker_key: setting.speaker_key.clone(),
                path: path.to_string_lossy().to_string(),
                label: Some(
                    path.file_name()
                        .and_then(|value| value.to_str())
                        .unwrap_or_default()
                        .to_string(),
                ),
                stats,
                warnings: warnings
                    .into_iter()
                    .map(|(_, _, message, _)| message)
                    .collect(),
            });
        }
    }

    for (speaker_key, pitches) in &reference_pitch_by_speaker {
        if pitches.len() > 1 {
            let min_pitch = pitches
                .iter()
                .copied()
                .fold(f32::INFINITY, |acc, value| acc.min(value));
            let max_pitch = pitches
                .iter()
                .copied()
                .fold(0.0_f32, |acc, value| acc.max(value));
            if min_pitch > 0.0 && max_pitch / min_pitch > 1.6 {
                issues.push(QcIssueRecord {
                    kind: "voice_reference_inconsistent".to_string(),
                    severity: "warn".to_string(),
                    segment_index: 0,
                    start_ms: 0,
                    end_ms: 0,
                    message: format!(
                        "Speaker {} references vary strongly in pitch; cloning may sound unstable.",
                        speaker_key
                    ),
                    value: Some((max_pitch / min_pitch) as f64),
                    speaker_key: Some(speaker_key.clone()),
                    artifact_path: None,
                });
            }
        }
    }

    let reference_medians: HashMap<String, f32> = reference_pitch_by_speaker
        .into_iter()
        .filter_map(|(speaker_key, values)| {
            median_pitch_hz(&values).map(|pitch| (speaker_key, pitch))
        })
        .collect();

    for segment in manifest_segments {
        if !segment.audio_exists {
            continue;
        }
        let Some(audio_path) = segment
            .audio_path
            .as_deref()
            .map(PathBuf::from)
            .filter(|path| path.exists())
        else {
            continue;
        };
        let stats = analyze_audio_for_qc(
            paths,
            &audio_path,
            temp_dir,
            &format!("out_{:04}", segment.index),
        )?;
        let warnings = voice_qc_messages(
            &stats,
            false,
            segment
                .speaker
                .as_ref()
                .and_then(|speaker_key| reference_medians.get(speaker_key))
                .copied(),
            segment.speaker.as_deref(),
        );
        for (kind, severity, message, value) in &warnings {
            issues.push(QcIssueRecord {
                kind: kind.clone(),
                severity: severity.clone(),
                segment_index: segment.index,
                start_ms: segment.start_ms,
                end_ms: segment.end_ms,
                message: message.clone(),
                value: *value,
                speaker_key: segment.speaker.clone(),
                artifact_path: Some(audio_path.to_string_lossy().to_string()),
            });
        }
        report.outputs.push(VoiceOutputQcRecord {
            speaker_key: segment.speaker.clone(),
            segment_index: segment.index,
            path: audio_path.to_string_lossy().to_string(),
            stats,
            warnings: warnings
                .into_iter()
                .map(|(_, _, message, _)| message)
                .collect(),
        });
    }

    Ok((report, issues))
}

pub(crate) fn voice_qc_messages(
    stats: &VoiceAudioStats,
    is_reference: bool,
    reference_pitch_hz: Option<f32>,
    speaker_key: Option<&str>,
) -> Vec<(String, String, String, Option<f64>)> {
    let subject = if is_reference {
        "Reference clip"
    } else {
        "Dub output"
    };
    let speaker_prefix = speaker_key
        .map(|value| format!("Speaker {value}: "))
        .unwrap_or_default();
    let mut out: Vec<(String, String, String, Option<f64>)> = Vec::new();
    if stats.duration_ms <= 0 {
        out.push((
            if is_reference {
                "voice_reference_missing".to_string()
            } else {
                "voice_output_missing".to_string()
            },
            "fail".to_string(),
            format!("{speaker_prefix}{subject} has no decodable audio."),
            None,
        ));
        return out;
    }
    if is_reference && stats.duration_ms < 1000 {
        out.push((
            "voice_reference_too_short".to_string(),
            "fail".to_string(),
            format!("{speaker_prefix}{subject} is shorter than 1 second."),
            Some(stats.duration_ms as f64),
        ));
    } else if is_reference && stats.duration_ms < 2500 {
        out.push((
            "voice_reference_too_short".to_string(),
            "warn".to_string(),
            format!("{speaker_prefix}{subject} is short; 3-10 seconds is safer."),
            Some(stats.duration_ms as f64),
        ));
    }
    if stats.rms < 0.008 || stats.silence_ratio > 0.90 {
        out.push((
            if is_reference {
                "voice_reference_silence".to_string()
            } else {
                "voice_output_silence".to_string()
            },
            "fail".to_string(),
            format!("{speaker_prefix}{subject} is mostly silent."),
            Some(stats.silence_ratio as f64),
        ));
    } else if stats.rms < 0.02 || stats.silence_ratio > 0.65 {
        out.push((
            if is_reference {
                "voice_reference_low_level".to_string()
            } else {
                "voice_output_low_level".to_string()
            },
            "warn".to_string(),
            format!("{speaker_prefix}{subject} is very quiet or sparse."),
            Some(stats.rms as f64),
        ));
    }
    if stats.clipped_ratio > 0.02 {
        out.push((
            if is_reference {
                "voice_reference_clipping".to_string()
            } else {
                "voice_output_clipping".to_string()
            },
            "fail".to_string(),
            format!("{speaker_prefix}{subject} appears clipped."),
            Some(stats.clipped_ratio as f64),
        ));
    } else if stats.clipped_ratio > 0.003 {
        out.push((
            if is_reference {
                "voice_reference_clipping".to_string()
            } else {
                "voice_output_clipping".to_string()
            },
            "warn".to_string(),
            format!("{speaker_prefix}{subject} has some clipping."),
            Some(stats.clipped_ratio as f64),
        ));
    }
    if stats.zero_cross_ratio > 0.22 && stats.rms > 0.015 {
        out.push((
            if is_reference {
                "voice_reference_noise".to_string()
            } else {
                "voice_output_noise".to_string()
            },
            "warn".to_string(),
            format!("{speaker_prefix}{subject} may contain hiss or broadband noise."),
            Some(stats.zero_cross_ratio as f64),
        ));
    }
    if !is_reference {
        if let (Some(pitch_hz), Some(reference_pitch_hz)) = (stats.pitch_hz, reference_pitch_hz) {
            let ratio = if pitch_hz > reference_pitch_hz {
                pitch_hz / reference_pitch_hz
            } else {
                reference_pitch_hz / pitch_hz.max(1.0)
            };
            if ratio > 1.9 {
                out.push((
                    "voice_similarity_weak".to_string(),
                    "warn".to_string(),
                    format!("{speaker_prefix}{subject} pitch is far from the reference; clone similarity may be weak."),
                    Some(ratio as f64),
                ));
            } else if ratio > 1.5 {
                out.push((
                    "voice_impression_mismatch".to_string(),
                    "warn".to_string(),
                    format!("{speaker_prefix}{subject} sounds noticeably higher or lower than the reference."),
                    Some(ratio as f64),
                ));
            }
        }
    }
    out
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitles::{SubtitleDocument, SubtitleSegment, SUBTITLE_JSON_SCHEMA_VERSION};
    use std::path::Path;



    #[cfg(windows)]
    #[test]
    fn wp0229_caught_capture_failure_refuses_retry_and_persists_production_failed_journal() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().to_path_buf());
        let log = dir.path().join("step.log"); let retry_marker = dir.path().join("retry_spawned.txt");
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0)); let observed = calls.clone(); let exact_log = log.clone();
        let guard = InstallProofDispatchGuard {
            check: Arc::new(|_,_|Ok(())), enter: Arc::new(|_,_|Ok(Box::new(()))),
            targets: Arc::new(move |_,targets| {
                if targets == &[exact_log.clone()] && observed.fetch_add(1,Ordering::SeqCst) == 0 {
                    Err(EngineError::InstallFailed("one-shot exact log ownership refusal".into()))
                } else { Ok(()) }
            }),
        };
        let result = run_phase2_logged_install(phase2_pip_output_sink(paths.clone(),Some(guard.clone()),log.clone()), || {
            let mut first = cmd::command("cmd.exe");
            first.args(["/D","/C","echo genuine stdout & echo genuine stderr 1>&2 & rem","-m","pip"]);
            assert!(cmd::run_owned_output(&mut first,Duration::from_secs(10),||false).is_err());
            // Original retry/catch shape: a later handler result would otherwise claim success.
            let mut retry = cmd::command("cmd.exe");
            retry.args(["/D","/C",&format!("echo spawned > \"{}\" & rem",retry_marker.display()),"-m","pip"]);
            assert!(cmd::run_owned_output(&mut retry,Duration::from_secs(10),||false).is_err());
            Ok(())
        });
        let error = result.unwrap_err();
        assert!(error.to_string().contains("one-shot exact log ownership refusal"));
        assert_eq!(calls.load(Ordering::SeqCst),1); assert!(!retry_marker.exists());
        let state_path=dir.path().join("state.json"); let latest=dir.path().join("latest.json");
        let mut state=Phase2InstallState {schema_version:1,job_id:"original-job".into(),started_at_ms:1,updated_at_ms:1,
            steps:vec![Phase2InstallStep {id:"spleeter".into(),title:"Spleeter".into(),status:"running".into(),started_at_ms:Some(1),finished_at_ms:None,
                estimated_bytes:None,delta_bytes:None,error:None,log_path:log.to_string_lossy().into_owned()}]};
        fail_phase2_install_journal(&paths,Some(&guard),&state_path,&latest,&mut state,0,0,2,&error).unwrap();
        for file in [state_path,latest] {
            let actual:Phase2InstallState=serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            assert_eq!(actual.job_id,"original-job"); assert_eq!(actual.steps[0].status,"failed");
            assert_eq!(actual.steps[0].finished_at_ms,Some(2));
            assert!(actual.steps[0].error.as_ref().unwrap().contains("one-shot exact log ownership refusal"));
        }
    }

    #[test] fn wp0230b_hf_raw_sink_retains_separate_channels_scope_and_guard_refusal() {
        let dir=tempfile::tempdir().unwrap();let paths=AppPaths::new(dir.path().to_path_buf());
        let record=crate::phase2_transfer_live::HfRawArchive {job_id:"original".into(),attempt_no:2,step_id:"cosy".into(),command_id:uuid::Uuid::new_v4().to_string(),child_pid:123,outcome:"canceled".into(),stdout:b"source stdout\n".to_vec(),stderr:b"source stderr\n".to_vec(),omitted_frames:0,complete:true};
        let sink=phase2_hf_archive_sink(paths.clone(),None,dir.path().join("cosy.log"));sink(&record).unwrap();
        let stem=format!("hf_attempt_{}_{}",record.attempt_no,record.command_id);
        assert_eq!(std::fs::read(dir.path().join(format!("{stem}.stdout.log"))).unwrap(),record.stdout);
        assert_eq!(std::fs::read(dir.path().join(format!("{stem}.stderr.log"))).unwrap(),record.stderr);
        let receipt:serde_json::Value=serde_json::from_slice(&std::fs::read(dir.path().join(format!("{stem}.receipt.json"))).unwrap()).unwrap();
        assert_eq!(receipt["job_id"],"original");assert_eq!(receipt["attempt_no"],2);assert_eq!(receipt["outcome"],"canceled");assert_eq!(receipt["stderr_sha256"],hex::encode(Sha256::digest(&record.stderr)));
        assert!(sink(&record).is_err(),"Never overwrite authentic prior raw evidence");
        let guard=InstallProofDispatchGuard {check:Arc::new(|_,_|Ok(())),enter:Arc::new(|_,_|Ok(Box::new(()))),targets:Arc::new(|_,_|Err(EngineError::InstallFailed("exact archive target refused".into())))};
        let sub=dir.path().join("refused");std::fs::create_dir(&sub).unwrap();
        assert!(phase2_hf_archive_sink(paths,Some(guard),sub.join("cosy.log"))(&record).is_err());assert_eq!(std::fs::read_dir(sub).unwrap().count(),0);
    }
    #[test]
    fn wp0229_pip_log_sink_preserves_channel_bytes_and_rechecks_exact_target() {
        let dir=tempfile::tempdir().unwrap();let paths=AppPaths::new(dir.path().to_path_buf());let log=dir.path().join("exact_step.log");
        let count=Arc::new(std::sync::atomic::AtomicUsize::new(0));let observed=count.clone();let expected=log.clone();let expected_paths=paths.clone();
        let guard=InstallProofDispatchGuard {
            check:Arc::new(|_,_|Ok(())),enter:Arc::new(|_,_|Ok(Box::new(()))),
            targets:Arc::new(move|actual,targets|{assert_eq!(actual.base_dir,expected_paths.base_dir);assert_eq!(targets,&[expected.clone()]);observed.fetch_add(1,Ordering::SeqCst);Ok(())}),
        };
        let sink=phase2_pip_output_sink(paths,Some(guard),log.clone());
        sink(cmd::PipOutputChannel::Stdout,b"actual stdout\xff\r\n").unwrap();
        sink(cmd::PipOutputChannel::Stderr,b"actual stderr\r\n").unwrap();
        assert_eq!(std::fs::read(&log).unwrap(),b"\n[pip stdout]\nactual stdout\xff\r\n\n\n[pip stderr]\nactual stderr\r\n\n");
        assert_eq!(count.load(Ordering::SeqCst),8,"initial ownership plus every actual write for both channels");
    }
    #[test]
    fn wp0229_pip_log_sink_guard_refusal_precedes_creation_and_each_payload_write() {
        for refuse_at in [1,3] {
            let dir=tempfile::tempdir().unwrap();let paths=AppPaths::new(dir.path().to_path_buf());let log=dir.path().join("refused_step.log");
            let count=Arc::new(std::sync::atomic::AtomicUsize::new(0));let observed=count.clone();let expected=log.clone();
            let guard=InstallProofDispatchGuard {
                check:Arc::new(|_,_|Ok(())),enter:Arc::new(|_,_|Ok(Box::new(()))),
                targets:Arc::new(move|_,targets|{assert_eq!(targets,&[expected.clone()]);if observed.fetch_add(1,Ordering::SeqCst)+1==refuse_at {Err(EngineError::InstallFailed("actual target guard refused".into()))} else {Ok(())}}),
            };
            let sink=phase2_pip_output_sink(paths,Some(guard),log.clone());
            assert!(sink(cmd::PipOutputChannel::Stdout,b"authentic bytes refused").is_err());
            assert_eq!(count.load(Ordering::SeqCst),refuse_at);
            if refuse_at==1 {assert!(!log.exists());} else {assert_eq!(std::fs::read(log).unwrap(),b"\n[pip stdout]\n");}
        }
    }

    #[test]
    fn structured_download_path_preserves_unicode_and_ignores_plain_output() {
        let path = r"Z:\Video\휴지필름\test.mkv";
        let stdout = format!("sanitized-path.mkv\nVV_MEDIA_POST:{}\npostprocessor finished\n", serde_json::json!({"filepath":path}));
        assert_eq!(yt_dlp_reported_output_path(&stdout).unwrap(), PathBuf::from(path));
        assert!(yt_dlp_reported_output_path("sanitized-path.mkv").is_err());
        assert!(yt_dlp_reported_output_path("VV_MEDIA_POST:{}").is_err());
        assert!(yt_dlp_reported_output_path("VV_MEDIA_POST:invalid").is_err());
    }

    #[test]
    fn ytdlp_launch_receipt_redacts_separated_and_equals_credentials_and_locators() {
        let raw = vec![
            "--proxy=http://user:pass@proxy.local".to_string(),
            "--username".to_string(),
            "operator@example.test".to_string(),
            "--password=secret-password".to_string(),
            "--video-password".to_string(),
            "video-secret".to_string(),
            "--add-header=Authorization: Bearer top-secret".to_string(),
            "--http-header".to_string(),
            "Cookie: SID=secret".to_string(),
            "--cookies=C:\\secret\\youtube.cookies".to_string(),
            "--cookies-from-browser".to_string(),
            "chrome:Default".to_string(),
            "--extractor-args=youtube:po_token=secret".to_string(),
            "--output".to_string(),
            "Z:\\private\\%(title)s.mkv".to_string(),
            "https://www.youtube.com/watch?v=secret&id=credential".to_string(),
        ];
        let receipt = redacted_ytdlp_argv(&raw);
        let serialized = serde_json::to_string(&receipt).unwrap();
        for forbidden in [
            "user:pass",
            "operator@example",
            "secret-password",
            "video-secret",
            "top-secret",
            "SID=secret",
            "youtube.cookies",
            "chrome:Default",
            "po_token=secret",
            "Z:\\\\private",
            "watch?v=secret",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "leaked {forbidden}: {serialized}"
            );
        }
        assert!(serialized.contains("<source-url:"));
        assert!(serialized.contains("<credential>"));
        assert!(serialized.contains("<local-path>"));
    }

    #[test]
    fn managed_command_policy_rejects_all_ytdlp_link_output_flags() {
        for flag in [
            "--write-link",
            "--write-url-link",
            "--write-desktop-link",
            "--write-link=true",
            "--write-url-link=1",
            "--write-desktop-link=yes",
        ] {
            assert!(reject_forbidden_ytdlp_output_flags(&[flag.to_string()]).is_err());
        }
        assert!(reject_forbidden_ytdlp_output_flags(&["--write-subs".to_string()]).is_ok());
    }

    #[test]
    fn managed_command_policy_rejects_every_output_escape_and_flag_syntax() {
        let malicious = [
            vec!["-o", "../../vv_escape/%(id)s.%(ext)s"],
            vec!["--output", r"..\..\vv_escape\%(id)s.%(ext)s"],
            vec!["-o=../vv_escape.%(ext)s"],
            vec![r"--output=\\server\share\%(id)s.%(ext)s"],
            vec![r"-oC:\vv_escape\%(id)s.%(ext)s"],
            vec![r"--output=\\?\C:\vv_escape\%(id)s.%(ext)s"],
            vec![r"--output=\\.\PIPE\vv_escape"],
            vec!["--output=/var/tmp/vv_escape.%(ext)s"],
            vec!["--output=video:%(id)s.%(ext)s"],
            vec!["-o", "C:drive-relative.%(ext)s"],
            vec!["-qo../../vv_escape/%(id)s.%(ext)s"],
            vec!["--output=.."],
            vec!["--output=."],
        ];
        for raw in malicious {
            let args = raw.into_iter().map(str::to_string).collect::<Vec<_>>();
            let error = validate_managed_ytdlp_output_arguments(&args, None).unwrap_err();
            assert!(
                error.to_string().contains("engine-owned attempt basename"),
                "unexpected rejection for {args:?}: {error}"
            );
        }
        assert!(validate_managed_ytdlp_output_arguments(
            &[
                "-o".to_string(),
                "%(channel)s_%(title).80B_%(id)s.%(ext)s".to_string(),
            ],
            None
        )
        .is_ok());
        assert!(validate_managed_ytdlp_output_arguments(
            &["--output=%(id)s.%(ext)s".to_string(),],
            None
        )
        .is_ok());
        assert!(validate_managed_ytdlp_output_arguments(&["--output".to_string()], None).is_err());
        for expansion in ["--alias", "--config-locations", "--config-location"] {
            assert!(
                validate_managed_ytdlp_output_arguments(&[expansion.to_string()], None).is_err()
            );
        }
    }

    #[test]
    fn managed_command_policy_binds_every_paths_form_to_one_owned_attempt_root() {
        let dir = tempfile::tempdir().unwrap();
        let owned = dir.path().join("owned_attempt");
        let escaped = dir.path().join("escaped_attempt");
        std::fs::create_dir(&owned).unwrap();
        std::fs::create_dir(&escaped).unwrap();
        let owned_text = owned.to_string_lossy().to_string();
        let escaped_text = escaped.to_string_lossy().to_string();
        let valid_forms = [
            vec!["-P".to_string(), owned_text.clone()],
            vec!["--paths".to_string(), owned_text.clone()],
            vec!["--path".to_string(), owned_text.clone()],
            vec!["--pat".to_string(), owned_text.clone()],
            vec![format!("--paths={owned_text}")],
            vec![format!("--path={owned_text}")],
            vec![format!("--pat={owned_text}")],
            vec![format!("-P={owned_text}")],
            vec![format!("-P{owned_text}")],
        ];
        for mut args in valid_forms {
            args.extend(["-o".to_string(), "%(id)s.%(ext)s".to_string()]);
            assert!(
                validate_managed_ytdlp_output_arguments(&args, Some(&owned)).is_ok(),
                "owned form rejected: {args:?}"
            );
        }
        for args in [
            vec!["-P".to_string(), escaped_text.clone()],
            vec!["--paths".to_string(), escaped_text.clone()],
            vec!["--path".to_string(), escaped_text.clone()],
            vec!["--pat".to_string(), escaped_text.clone()],
            vec![format!("--paths={escaped_text}")],
            vec![format!("--path={escaped_text}")],
            vec![format!("--pat={escaped_text}")],
            vec![format!("-P={escaped_text}")],
            vec![format!("-P{escaped_text}")],
            vec![format!("--paths=home:{owned_text}")],
            vec![format!("--paths=temp:{owned_text}")],
            vec![format!("-qP{owned_text}")],
            vec!["--paths".to_string()],
            vec![
                "-P".to_string(),
                owned_text.clone(),
                "--paths".to_string(),
                owned_text.clone(),
            ],
            vec![
                "-P".to_string(),
                owned_text.clone(),
                format!("--paths={escaped_text}"),
            ],
        ] {
            assert!(
                validate_managed_ytdlp_output_arguments(&args, Some(&owned)).is_err(),
                "unsafe/conflicting path form accepted: {args:?}"
            );
        }
        assert!(
            validate_managed_ytdlp_output_arguments(&["-P".to_string(), owned_text], None,)
                .is_err()
        );
        assert!(validate_managed_ytdlp_output_arguments(&[], Some(&owned)).is_err());
    }

    #[test]
    fn unsafe_output_is_rejected_before_runtime_bootstrap_or_process_launch() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let owned_attempt = dir.path().join("owned_attempt");
        std::fs::create_dir(&owned_attempt).unwrap();
        let error = run_yt_dlp(
            &paths,
            &[
                "-P".to_string(),
                owned_attempt.to_string_lossy().to_string(),
                "-o".to_string(),
                "../../vv_escape/%(id)s.%(ext)s".to_string(),
                "https://example.invalid/video".to_string(),
            ],
            None,
            1,
            Some(&owned_attempt),
        )
        .unwrap_err();
        assert!(error.to_string().contains("engine-owned attempt basename"));
        assert!(
            !paths.tools_dir().exists(),
            "validation must happen before yt-dlp bootstrap or launch side effects"
        );
        assert!(!dir.path().join("vv_escape").exists());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "mutates PATH only for an exact protected-runtime fallback counterexample"]
    fn protected_youtube_never_invokes_a_successful_fake_path_ytdlp() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let fake_dir = dir.path().join("fake_path");
        std::fs::create_dir_all(&fake_dir).unwrap();
        let marker = dir.path().join("fake_path_invoked.txt");
        std::fs::write(
            fake_dir.join("yt-dlp.cmd"),
            format!("@echo invoked>\"{}\"\r\n@exit /b 0\r\n", marker.display()),
        )
        .unwrap();
        let original_path = std::env::var_os("PATH");
        let joined = std::env::join_paths(
            std::iter::once(fake_dir.clone()).chain(
                original_path
                    .as_ref()
                    .into_iter()
                    .flat_map(std::env::split_paths),
            ),
        )
        .unwrap();
        unsafe { std::env::set_var("PATH", joined) };
        let result = run_yt_dlp(
            &paths,
            &["https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_string()],
            None,
            5,
            None,
        );
        match original_path {
            Some(value) => unsafe { std::env::set_var("PATH", value) },
            None => unsafe { std::env::remove_var("PATH") },
        }
        assert!(result.is_err());
        assert!(!marker.exists(), "unverified PATH yt-dlp was invoked");
    }

    #[test]
    fn healthy_runtime_403_and_generic_rate_words_do_not_trigger_hidden_retries() {
        for false_positive in [
            "HTTP 429 bytes were present in a local filename",
            "decoder rate limit was configured by the operator",
            "rate limited metadata field without a remote response status",
        ] {
            assert!(!yt_dlp_is_rate_limit_error(false_positive));
        }
        assert!(yt_dlp_is_rate_limit_error(
            "ERROR: HTTP Error 429: Too Many Requests"
        ));
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        paths.ensure_dirs().unwrap();
        let error = EngineError::InstallFailed("HTTP Error 403: Forbidden".to_string());
        let returned = run_yt_dlp_with_dependency_refresh_retry(
            &paths,
            &[],
            None,
            5,
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            Err(error),
        )
        .unwrap_err();
        assert!(returned.to_string().contains("HTTP Error 403"));
        assert!(!paths.tools_dir().join("yt-dlp").exists());
    }

    pub(super) fn run_fixture_ffmpeg(paths: &AppPaths, args: &[&str]) {
        let output = crate::cmd::command(paths.ffmpeg_cmd())
            .args(["-nostdin", "-loglevel", "error", "-y"])
            .args(args)
            .output()
            .expect("run fixture ffmpeg");
        assert!(
            output.status.success(),
            "fixture ffmpeg failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    pub(super) fn save_test_global_youtube_cookie(paths: &AppPaths, value: &str) -> String {
        config::save_youtube_auth_config(
            paths,
            &config::YoutubeAuthConfig {
                netscape_cookie_json: Some(format!(
                    r#"[{{"domain":".youtube.com","name":"SID","value":"{value}"}}]"#
                )),
                browser_cookie_source: None,
                ..Default::default()
            },
        )
        .expect("save global auth");
        resolve_global_youtube_auth_cookie(paths).expect("resolved global auth")
    }

    #[test]
    fn subtitle_document_segment_stats_counts_usable_text_only() {
        let doc = SubtitleDocument {
            schema_version: SUBTITLE_JSON_SCHEMA_VERSION,
            kind: "source".to_string(),
            lang: "ja".to_string(),
            segments: vec![
                SubtitleSegment {
                    index: 0,
                    start_ms: 0,
                    end_ms: 500,
                    text: "   ".to_string(),
                    speaker: None,
                },
                SubtitleSegment {
                    index: 1,
                    start_ms: 500,
                    end_ms: 1000,
                    text: "hello".to_string(),
                    speaker: None,
                },
            ],
        };

        let stats = subtitle_document_segment_stats(&doc);
        assert_eq!(
            stats,
            SubtitleDocumentSegmentStats {
                raw_segment_count: 2,
                usable_segment_count: 1,
            }
        );
    }

    #[test]
    fn job_tracks_classify_types_and_direct_download_origins() {
        assert_eq!(
            JobTrack::for_type(&JobType::YoutubeSubscriptionRefreshV1),
            JobTrack::YoutubeRecurring
        );
        assert_eq!(
            JobTrack::for_type(&JobType::DownloadImageBatch),
            JobTrack::ImageArchive
        );
        assert_eq!(
            JobTrack::for_type(&JobType::ImportLocal),
            JobTrack::OtherVideo
        );
        assert_eq!(
            JobTrack::for_type(&JobType::DubVoicePreservingV1),
            JobTrack::Localization
        );
        assert_eq!(
            JobTrack::for_direct_download("https://www.youtube.com/playlist?list=PLtest123", None),
            JobTrack::YoutubeSingle
        );
        assert_eq!(
            JobTrack::for_direct_download(
                "https://www.youtube.com/watch?v=test12345",
                Some("subscription-1"),
            ),
            JobTrack::YoutubeRecurring
        );
        assert_eq!(
            JobTrack::for_direct_download("https://www.instagram.com/reel/example/", None),
            JobTrack::InstagramSingle
        );
    }


    #[test]
    fn youtube_gate_trace_deduplicates_repeated_state_and_emits_state_changes() {
        let mut gate = YoutubeGateTraceGate::default();
        assert!(gate.should_emit("held", Some("youtube_auth_circuit_open")));
        assert!(!gate.should_emit("held", Some("youtube_auth_circuit_open")));
        assert!(gate.should_emit("waiting", Some("paced_after_youtube_start")));
        gate.last_trace = Some(
            std::time::Instant::now()
                .checked_sub(Duration::from_secs(30))
                .expect("clock supports interval"),
        );
        assert!(gate.should_emit("waiting", Some("paced_after_youtube_start")));
    }

    #[test]
    fn wp0329_cosy_failed_report_retains_bounded_child_stderr_only_for_failed_segments() {
        let failed: VoiceCloneReport = serde_json::from_value(serde_json::json!({
            "segments": [{"index": 7, "voice_clone_outcome": "failed", "error": "clone_failed: shape", "failure_diagnostics": {"traceback": "original frame"}}]
        })).unwrap();
        let stderr = format!("{}Traceback: original failure", "é".repeat(20_000));
        let details = cosyvoice_failed_segment_diagnostics(&failed, stderr.as_bytes()).unwrap();
        assert_eq!(details["failed_segment_indices"], serde_json::json!([7]));
        assert_eq!(details["stderr_truncated"], true);
        let tail = details["stderr_tail"].as_str().unwrap();
        assert_eq!(tail.chars().count(), 16_384);
        assert!(tail.ends_with("Traceback: original failure"));
        let successful: VoiceCloneReport = serde_json::from_value(serde_json::json!({
            "segments": [{"index": 7, "voice_clone_outcome": "converted"}]
        }))
        .unwrap();
        assert!(cosyvoice_failed_segment_diagnostics(&successful, stderr.as_bytes()).is_none());
        assert_eq!(
            cosyvoice_failed_segment_diagnostics(&failed, b"").unwrap()["stderr_tail"],
            ""
        );
    }

    #[test]
    fn wp0329_cosy_failure_evidence_keeps_real_traceback_and_reference_dimensions() {
        let source = include_str!("../resources/tooling/voxvulgi_cosyvoice_render.py");
        let code = format!(
            r#"import ast, traceback, tempfile, wave, os
source = {}
tree = ast.parse(source)
node = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == 'failed_segment_diagnostics')
exec(compile(ast.Module(body=[node], type_ignores=[]), 'actual_render_helper', 'exec'))
with tempfile.TemporaryDirectory() as root:
    path = os.path.join(root, 'reference.wav')
    with wave.open(path, 'wb') as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(16000); w.writeframes(bytes(640))
    try:
        raise RuntimeError('actual-shape-failure')
    except RuntimeError:
        evidence = failed_segment_diagnostics({{'text': 'private text', 'start_ms': 0, 'end_ms': 20}}, path, [])
    assert 'RuntimeError: actual-shape-failure' in evidence['traceback']
    assert len(evidence['traceback']) <= 16384
    assert evidence['reference'] == {{'frames': 320, 'sample_rate': 16000, 'channels': 1, 'sample_width_bytes': 2}}
    assert 'text' not in evidence and evidence['text_characters'] == 12
    try:
        raise RuntimeError('x' * 20000)
    except RuntimeError:
        missing = failed_segment_diagnostics({{}}, path + '.missing', [object()])
    assert len(missing['traceback']) == 16384 and len(missing['reference_probe_error']) <= 512
    assert 'chunk_probe_error' in missing
"#,
            serde_json::to_string(source).unwrap()
        );
        let python = std::env::var_os("VOXVULGI_TEST_PYTHON").unwrap_or_else(|| "python".into());
        let mut command = crate::cmd::command(python);
        let fixture = tempfile::tempdir().unwrap();
        let fixture_path = fixture.path().join("owning_render_regression.py");
        std::fs::write(&fixture_path, code.as_bytes()).unwrap();
        command.arg("-I").arg("-S").arg(&fixture_path);
        let output =
            crate::cmd::run_owned_output(&mut command, std::time::Duration::from_secs(15), || {
                false
            })
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn wp0329_cosy_renderer_prevents_bytecode_mutating_governed_model_tree() {
        let source = include_str!("../resources/tooling/voxvulgi_cosyvoice_render.py");
        let code = format!(
            r#"import ast, sys, tempfile, os, importlib
source = {}
tree = ast.parse(source)
setter = next(n for n in tree.body if isinstance(n, ast.Assign) and any(isinstance(t, ast.Attribute) and isinstance(t.value, ast.Name) and t.value.id == 'sys' and t.attr == 'dont_write_bytecode' for t in n.targets))
exec(compile(ast.Module(body=[setter], type_ignores=[]), 'actual_renderer_startup', 'exec'))
with tempfile.TemporaryDirectory() as root:
    path = os.path.join(root, 'owned_model_fixture.py')
    with open(path, 'w') as f: f.write('value = 42\n')
    sys.path.insert(0, root)
    assert importlib.import_module('owned_model_fixture').value == 42
    assert os.listdir(root) == ['owned_model_fixture.py'], 'model import created ungoverned bytecode'
"#,
            serde_json::to_string(source).unwrap()
        );
        let python = std::env::var_os("VOXVULGI_TEST_PYTHON").unwrap_or_else(|| "python".into());
        let mut command = crate::cmd::command(python);
        let fixture = tempfile::tempdir().unwrap();
        let fixture_path = fixture.path().join("owning_render_regression.py");
        std::fs::write(&fixture_path, code.as_bytes()).unwrap();
        command.arg("-I").arg("-S").arg(&fixture_path);
        let output =
            crate::cmd::run_owned_output(&mut command, std::time::Duration::from_secs(15), || {
                false
            })
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    #[ignore = "requires governed Cosy interpreter via VOXVULGI_TEST_COSY_PYTHON"]
    fn wp0329_cosy_cpu_llm_dtype_normalization_preserves_gpu_policy() {
        let source = include_str!("../resources/tooling/voxvulgi_cosyvoice_render.py");
        let code = format!(
            r#"import ast, types, torch
source = {}
tree = ast.parse(source)
node = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == 'normalize_cpu_llm_dtype')
exec(compile(ast.Module(body=[node], type_ignores=[]), 'actual_renderer_cpu_dtype', 'exec'))
class Llm(torch.nn.Module):
    def __init__(self):
        super().__init__()
        self.embedding = torch.nn.Embedding(4, 3)
        self.nested = torch.nn.Sequential(torch.nn.Linear(3, 2).to(dtype=torch.bfloat16), torch.nn.ReLU())
    def forward(self, tokens):
        return self.nested(self.embedding(tokens))
llm = Llm()
tokens = torch.tensor([0, 1], dtype=torch.long)
assert llm.embedding.weight.dtype == torch.float32
assert llm.nested[0].weight.dtype == torch.bfloat16
try:
    llm(tokens)
except RuntimeError as error:
    assert 'dtype' in str(error)
else:
    raise AssertionError('counterfactual mixed-dtype forward unexpectedly succeeded')
owned = types.SimpleNamespace(model=types.SimpleNamespace(device=torch.device('cpu'), llm=llm))
receipt = normalize_cpu_llm_dtype(owned)
assert receipt['cpu_float32_applied'] is True
assert len(receipt['floating_parameters_before']) == 2
assert all(parameter.dtype == torch.float32 for parameter in llm.parameters())
output = llm(tokens)
assert output.dtype == torch.float32 and tuple(output.shape) == (2, 2) and torch.isfinite(output).all()
class NoFloatLlm(Llm):
    def float(self):
        raise AssertionError('non-CPU guard must not cast the LLM')
# CUDA device metadata exercises the guard without requiring a CUDA allocation.
gpu_guard_llm = NoFloatLlm()
gpu_guard = types.SimpleNamespace(model=types.SimpleNamespace(device=torch.device('cuda'), llm=gpu_guard_llm))
gpu_receipt = normalize_cpu_llm_dtype(gpu_guard)
assert gpu_receipt['cpu_float32_applied'] is False
assert gpu_receipt['floating_parameters_before'] == gpu_receipt['floating_parameters_after']
assert gpu_guard_llm.nested[0].weight.dtype == torch.bfloat16
"#,
            serde_json::to_string(source).unwrap()
        );
        let python = std::env::var_os("VOXVULGI_TEST_COSY_PYTHON").expect(
            "owning real-Torch regression requires explicit governed VOXVULGI_TEST_COSY_PYTHON",
        );
        let fixture = tempfile::tempdir().unwrap();
        let fixture_path = fixture.path().join("cosy_cpu_dtype_regression.py");
        std::fs::write(&fixture_path, code.as_bytes()).unwrap();
        let mut command = crate::cmd::command(python);
        command.arg("-I").arg("-B").arg(&fixture_path);
        let output =
            crate::cmd::run_owned_output(&mut command, std::time::Duration::from_secs(60), || {
                false
            })
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    #[ignore = "requires governed Torch and SoundFile via VOXVULGI_TEST_COSY_PYTHON"]
    fn wp0329_cosy_generated_wav_preserves_channels_samples_and_rejects_invalid_audio() {
        let source = include_str!("../resources/tooling/voxvulgi_cosyvoice_render.py");
        let code = format!(
            r#"import ast, os, tempfile, torch, soundfile
source = {}
tree = ast.parse(source)
node = next(n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name == 'save_generated_wav')
exec(compile(ast.Module(body=[node], type_ignores=[]), 'actual_renderer_wave_writer', 'exec'))
with tempfile.TemporaryDirectory() as root:
    original = torch.tensor([[0.123, -0.25, 0.5, -0.375], [0.75, -0.5, 0.321, -0.125]], dtype=torch.float64)
    path = os.path.join(root, 'asymmetric_stereo.wav')
    save_generated_wav(path, original, 24000)
    info = soundfile.info(path)
    assert info.format == 'WAV' and info.subtype == 'PCM_16'
    assert info.frames == 4 and info.channels == 2 and info.samplerate == 24000
    actual, rate = soundfile.read(path, dtype='float32', always_2d=True)
    assert rate == 24000 and actual.shape == (4, 2)
    expected = original.to(dtype=torch.float32).transpose(0, 1)
    assert torch.max(torch.abs(torch.from_numpy(actual) - expected)).item() <= 1 / 32768 + 1e-7
    invalid = [torch.empty(1, 0), torch.empty(0, 4), torch.zeros(4), torch.tensor([[float('nan')]]), torch.tensor([[float('inf')]]), torch.tensor([[1.0]]), torch.tensor([[-1.1]])]
    for index, audio in enumerate(invalid):
        rejected = os.path.join(root, 'rejected_' + str(index) + '.wav')
        try:
            save_generated_wav(rejected, audio, 24000)
        except RuntimeError:
            pass
        else:
            raise AssertionError('invalid generated audio was published')
        assert not os.path.exists(rejected)
    rejected = os.path.join(root, 'invalid_rate.wav')
    try:
        save_generated_wav(rejected, original, 0)
    except RuntimeError:
        pass
    else:
        raise AssertionError('invalid sample rate was published')
    assert not os.path.exists(rejected)
"#,
            serde_json::to_string(source).unwrap()
        );
        let python = std::env::var_os("VOXVULGI_TEST_COSY_PYTHON").expect(
            "owning real-audio regression requires explicit governed VOXVULGI_TEST_COSY_PYTHON",
        );
        let fixture = tempfile::tempdir().unwrap();
        let fixture_path = fixture.path().join("cosy_wave_regression.py");
        std::fs::write(&fixture_path, code.as_bytes()).unwrap();
        let mut command = crate::cmd::command(python);
        command.arg("-I").arg("-B").arg(&fixture_path);
        let output =
            crate::cmd::run_owned_output(&mut command, std::time::Duration::from_secs(60), || {
                false
            })
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn summarize_voice_clone_report_detects_partial_fallback() {
        let report = VoiceCloneReport {
            segments_total: 3,
            segments_base_ok: 3,
            segments_converted_ok: 2,
            voice_clone_outcome: None,
            voice_clone_requested_segments: 0,
            voice_clone_converted_segments: 0,
            voice_clone_fallback_segments: 0,
            voice_clone_standard_tts_segments: 0,
            segments: vec![
                VoiceCloneReportSegment {
                    index: 0,
                    voice_clone_intent: Some(VoiceCloneIntent::Clone),
                    voice_clone_outcome: Some(VoiceCloneSegmentOutcome::Converted),
                    error: None,
                },
                VoiceCloneReportSegment {
                    index: 1,
                    voice_clone_intent: Some(VoiceCloneIntent::Clone),
                    voice_clone_outcome: Some(VoiceCloneSegmentOutcome::FallbackTts),
                    error: Some("convert_failed".to_string()),
                },
                VoiceCloneReportSegment {
                    index: 2,
                    voice_clone_intent: Some(VoiceCloneIntent::StandardTts),
                    voice_clone_outcome: Some(VoiceCloneSegmentOutcome::StandardTts),
                    error: None,
                },
            ],
        };

        let summary = summarize_voice_clone_report(&report);
        assert_eq!(summary.clone_requested_segments, 2);
        assert_eq!(summary.clone_converted_segments, 1);
        assert_eq!(summary.clone_fallback_segments, 1);
        assert_eq!(summary.standard_tts_segments, 1);
        assert_eq!(summary.outcome, Some(VoiceCloneRunOutcome::PartialFallback));
    }

    #[test]
    fn normalize_experimental_backend_batch_backend_ids_enforces_cap() {
        let backend_ids = (0..9)
            .map(|index| format!("backend_{index}"))
            .collect::<Vec<_>>();
        let err = normalize_experimental_backend_batch_backend_ids(backend_ids).expect_err("cap");
        assert!(
            err.to_string().contains("at most 8 backends"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn prepare_tts_text_applies_pronunciation_and_line_break_pacing() {
        let settings = SpeakerRenderSettings {
            pronunciation_overrides: Some("Seoul=>Soul".to_string()),
            prosody_preset: Some("slower".to_string()),
            ..Default::default()
        };
        let text = prepare_tts_text("Visit Seoul\nright now", &settings);
        assert_eq!(text, "Visit Soul, right now.");
    }

    #[test]
    fn prepare_tts_text_can_bias_excited_delivery() {
        let settings = SpeakerRenderSettings {
            style_preset: Some("game_show_energy".to_string()),
            prosody_preset: Some("more_excited".to_string()),
            ..Default::default()
        };
        let text = prepare_tts_text("Final round starts now", &settings);
        assert_eq!(text, "Final round starts now!");
    }

    #[test]
    fn direct_http_owned_child_abort_requires_shutdown_and_exact_cancellation() {
        for tool in ["ffmpeg", "ffprobe"] {
            let canceled = || EngineError::ExternalToolFailed { tool: tool.into(), code: None, stderr: format!("{tool} canceled") };
            assert!(matches!(direct_download_child_error(canceled(), true), EngineError::JobInterruptedByShutdown));
            assert!(matches!(direct_download_child_error(canceled(), false), EngineError::ExternalToolFailed { .. }));
            let nonzero = EngineError::ExternalToolFailed { tool: tool.into(), code: Some(1), stderr: format!("{tool} canceled") };
            assert!(matches!(direct_download_child_error(nonzero, true), EngineError::ExternalToolFailed { code: Some(1), .. }));
            let timeout = EngineError::ExternalToolFailed { tool: tool.into(), code: None, stderr: format!("{tool} timed out") };
            assert!(matches!(direct_download_child_error(timeout, true), EngineError::ExternalToolFailed { .. }));
        }
    }

    #[test]
    fn rotate_file_backups_shifts_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("job.jsonl");

        std::fs::write(&log, "main").expect("write main");
        std::fs::write(path_with_suffix(&log, ".1"), "b1").expect("write b1");
        std::fs::write(path_with_suffix(&log, ".2"), "b2").expect("write b2");

        rotate_file_backups(&log, 3).expect("rotate");

        assert!(!log.exists());
        assert_eq!(
            std::fs::read_to_string(path_with_suffix(&log, ".1")).expect("r1"),
            "main"
        );
        assert_eq!(
            std::fs::read_to_string(path_with_suffix(&log, ".2")).expect("r2"),
            "b1"
        );
        assert_eq!(
            std::fs::read_to_string(path_with_suffix(&log, ".3")).expect("r3"),
            "b2"
        );
    }

    #[test]
    fn prune_pre_purge_backups_keeps_newest_three_app_backups_and_ignores_unrelated_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        let backups_dir = dir.path().join("backups");
        std::fs::create_dir_all(&backups_dir).expect("mkdir backups");

        let stamps = [
            "20260101_010101",
            "20260102_020202",
            "20260103_030303",
            "20260104_040404",
            "20260105_050505",
        ];
        for stamp in stamps {
            std::fs::write(
                backups_dir.join(format!("pre_purge_{stamp}.sqlite")),
                "fake-backup",
            )
            .expect("write fake backup");
        }
        let unrelated = backups_dir.join("operator_manual_copy.sqlite");
        std::fs::write(&unrelated, "unrelated").expect("write unrelated");

        // Simulate the newest backup (the one "just written" by create_pre_purge_backup).
        let just_written = backups_dir.join("pre_purge_20260106_060606.sqlite");
        std::fs::write(&just_written, "newest").expect("write newest");

        prune_pre_purge_backups(&paths, &backups_dir, &just_written);

        let remaining: std::collections::BTreeSet<String> = std::fs::read_dir(&backups_dir)
            .expect("read backups dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();

        // Newest three app-created backups (just-written + two newest of the five pre-seeded)
        // survive; the two oldest app-created backups are pruned; the unrelated file is untouched.
        assert_eq!(
            remaining,
            std::collections::BTreeSet::from([
                "pre_purge_20260106_060606.sqlite".to_string(),
                "pre_purge_20260105_050505.sqlite".to_string(),
                "pre_purge_20260104_040404.sqlite".to_string(),
                "operator_manual_copy.sqlite".to_string(),
            ])
        );
    }

    #[test]
    fn normalize_direct_url_allows_http_https_only() {
        assert!(normalize_direct_url("https://example.com/video.mp4").is_ok());
        assert!(normalize_direct_url("http://example.com/video.mp4").is_ok());
        assert!(normalize_direct_url("ftp://example.com/video.mp4").is_err());
        assert!(normalize_direct_url("file:///tmp/video.mp4").is_err());
    }

    #[test]
    fn normalize_direct_urls_splits_and_dedupes() {
        let urls = vec![
            "https://example.com/a.mp4, https://example.com/b.mp4".to_string(),
            "https://example.com/a.mp4\nhttps://example.com/c.mp4".to_string(),
        ];
        let out = normalize_direct_urls(urls).expect("normalize");
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], "https://example.com/a.mp4");
        assert_eq!(out[1], "https://example.com/b.mp4");
        assert_eq!(out[2], "https://example.com/c.mp4");
    }

    #[test]
    fn youtube_url_detection_covers_common_hosts() {
        assert!(is_youtube_url("https://youtube.com/watch?v=abc"));
        assert!(is_youtube_url("https://www.youtube.com/watch?v=abc"));
        assert!(is_youtube_url("https://youtu.be/abc"));
        assert!(!is_youtube_url("https://vimeo.com/1234"));
    }

    #[test]
    fn likely_youtube_video_url_detects_watch_and_shorts() {
        assert!(is_likely_youtube_video_url(
            "https://www.youtube.com/watch?v=abc123"
        ));
        assert!(is_likely_youtube_video_url("https://youtu.be/abc123"));
        assert!(is_likely_youtube_video_url(
            "https://www.youtube.com/shorts/abc123"
        ));
        assert!(!is_likely_youtube_video_url(
            "https://www.youtube.com/@channel/videos"
        ));
    }

    #[test]
    fn effective_provider_prefers_youtube_for_youtube_urls() {
        let url = "https://www.youtube.com/watch?v=abc";
        assert_eq!(
            effective_download_provider(DOWNLOAD_PROVIDER_DIRECT_HTTP, url),
            DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP
        );
        assert_eq!(
            effective_download_provider(
                DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP,
                "https://example.com/a.mp4"
            ),
            DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP
        );
        assert_eq!(
            effective_download_provider(DOWNLOAD_PROVIDER_DIRECT_HTTP, "https://example.com/a.mp4"),
            DOWNLOAD_PROVIDER_DIRECT_HTTP
        );
    }

    #[test]
    fn surreal_copied_youtube_refresh_uses_only_exact_local_job_sidecars() {
        let scratch = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(scratch.path().canonicalize().unwrap());
        let job = Uuid::new_v4().to_string();
        let sibling = Uuid::new_v4().to_string();
        assert!(SurrealYoutubeJobCookies::open(&paths).unwrap().is_none());
        std::fs::create_dir_all(paths.job_secrets_dir()).unwrap();
        let cookie_file = paths.job_cookie_secret_path(&job);
        write_auth_cookie_secret_path(&cookie_file, "SID=synthetic-first").unwrap();
        let directory = SurrealYoutubeJobCookies::open(&paths).unwrap().unwrap();
        assert_eq!(directory.job_ids().unwrap(), vec![job.clone()]);
        assert!(directory.read(&sibling).unwrap().is_none());
        assert!(directory.read("../outside").unwrap().is_none());
        let selected = directory.read(&job).unwrap().unwrap();
        assert_eq!(selected, "SID=synthetic-first");
        assert_ne!(youtube_auth_material_key_from_cookie(&selected), youtube_protection::ANONYMOUS_AUTH_FINGERPRINT);

        let path_like = scratch.path().join("synthetic-external-cookie.txt");
        std::fs::write(&path_like, "SID=synthetic-external").unwrap();
        std::fs::write(paths.job_cookie_secret_path(&sibling), path_like.to_str().unwrap()).unwrap();
        assert!(directory.read(&sibling).unwrap().is_none());
        std::fs::remove_file(paths.job_cookie_secret_path(&sibling)).unwrap();
        std::fs::hard_link(&path_like, paths.job_cookie_secret_path(&sibling)).unwrap();
        assert!(directory.read(&sibling).unwrap().is_none());
        assert_eq!(directory.read(&job).unwrap().as_deref(), Some("SID=synthetic-first"));
    }

    #[test]
    fn surreal_copied_youtube_refresh_retains_exact_child_sign_in_by_parent_attempt() {
        let scratch = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(scratch.path().canonicalize().unwrap());
        let earlier = Uuid::new_v4().to_string();
        let later = Uuid::new_v4().to_string();
        let first_cookie = "SID=synthetic-first";
        let next_cookie = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t0\tSID\tsynthetic-later\n";
        let first = SurrealYoutubeJobCookies::retain_refresh(&paths, &earlier, 1, first_cookie).unwrap();
        let second = SurrealYoutubeJobCookies::retain_refresh(&paths, &later, 2, next_cookie).unwrap();
        assert_eq!(first, SurrealYoutubeJobCookies::retain_refresh(&paths, &earlier, 1, first_cookie).unwrap());
        let directory = SurrealYoutubeJobCookies::open(&paths).unwrap().unwrap();
        assert_eq!(directory.refresh_credentials().unwrap().len(), 2);
        assert_eq!(directory.read_refresh(&later, &second).unwrap().as_deref(), Some(next_cookie));
        assert!(directory.read_refresh(&earlier, &second).unwrap().is_none());
        let wrong_attempt = CopiedRefreshCredential { parent_attempt: 3, ..second.clone() };
        assert!(directory.read_refresh(&later, &wrong_attempt).unwrap().is_none());
        std::fs::write(directory.0.join(first.filename(&earlier).unwrap()), "SID=synthetic-replacement").unwrap();
        assert!(directory.read_refresh(&earlier, &first).unwrap().is_none());
        assert_eq!(directory.read_refresh(&later, &second).unwrap().as_deref(), Some(next_cookie));
    }

    #[test]
    fn surreal_copied_youtube_refresh_preserves_isolated_global_precedence() {
        let scratch = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(scratch.path().canonicalize().unwrap());
        std::fs::create_dir_all(paths.config_dir()).unwrap();
        let cookie = r#"[{"domain":".youtube.com","name":"SID","value":"synthetic-global"}]"#;
        let mut config = crate::config::YoutubeAuthConfig {
            netscape_cookie_json: Some(cookie.into()),
            browser_cookie_source: Some("chrome".into()),
            last_verified_at_ms: None,
            reconnect_required_at_ms: None,
        };
        crate::config::save_youtube_auth_config(&paths, &config).unwrap();
        let auth = surreal_youtube_saved_auth(&paths).unwrap();
        assert!(auth.browser_required);
        assert!(auth.cookie.as_deref().is_some_and(|cookie| cookie.contains("synthetic-global")));
        assert!(surreal_youtube_saved_session(&paths).unwrap().is_none());

        config.netscape_cookie_json = None;
        crate::config::save_youtube_auth_config(&paths, &config).unwrap();
        let auth = surreal_youtube_saved_auth(&paths).unwrap();
        assert!(auth.browser_required && auth.cookie.is_none());

        config.browser_cookie_source = None;
        config.reconnect_required_at_ms = Some(1);
        crate::config::save_youtube_auth_config(&paths, &config).unwrap();
        let auth = surreal_youtube_saved_auth(&paths).unwrap();
        assert!(auth.browser_required && auth.cookie.is_none());
    }

    #[test]
    fn surreal_installed_youtube_sign_in_follows_sqlite_precedence() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().canonicalize().unwrap();
        let installed = AppPaths::managed_for_test(
            root.join("profile"), root.join("runtime").join("generations").join("test-runtime"),
        );
        let copy = AppPaths::new(root.join("copy"));
        assert!(surreal_installed_profile(&installed) && !surreal_installed_profile(&copy));

        // Nothing saved: an installed job reads the browser it names; a copy never reads one.
        let auth = surreal_youtube_saved_auth(&installed).unwrap();
        assert!(auth.browser_fallback && !auth.browser_required && auth.cookie.is_none());
        assert_eq!(auth.browser_for(true, Some("Chrome")).unwrap().as_deref(), Some("chrome"));
        assert_eq!(auth.browser_for(true, None).unwrap().as_deref(), Some(DEFAULT_BROWSER_COOKIE_SOURCE));
        assert!(auth.browser_for(false, Some("chrome")).unwrap().is_none());
        assert!(auth.browser_for(true, Some("netscape")).is_err());
        let auth = surreal_youtube_saved_auth(&copy).unwrap();
        assert!(!auth.browser_fallback && auth.browser_for(true, Some("chrome")).unwrap().is_none());

        for paths in [&installed, &copy] {
            std::fs::create_dir_all(paths.config_dir()).unwrap();
        }
        let cookie = r#"[{"domain":".youtube.com","name":"SID","value":"synthetic-global"}]"#;
        let mut config = crate::config::YoutubeAuthConfig {
            netscape_cookie_json: Some(cookie.into()),
            browser_cookie_source: Some("chrome".into()),
            last_verified_at_ms: None,
            reconnect_required_at_ms: None,
        };
        // Imported cookie next to a saved browser: the cookie wins when installed.
        crate::config::save_youtube_auth_config(&installed, &config).unwrap();
        let auth = surreal_youtube_saved_auth(&installed).unwrap();
        assert!(!auth.browser_required && !auth.browser_fallback && auth.browser_source.is_none());
        assert!(surreal_youtube_saved_session(&installed).unwrap().is_some_and(|cookie| cookie.contains("synthetic-global")));
        assert!(auth.browser_for(true, Some("firefox")).unwrap().is_none());
        assert!(surreal_youtube_auth_fingerprint(&installed).unwrap().starts_with("cookie:"));

        // No cookie, browser saved in Options: every download uses that browser.
        config.netscape_cookie_json = None;
        crate::config::save_youtube_auth_config(&installed, &config).unwrap();
        let auth = surreal_youtube_saved_auth(&installed).unwrap();
        assert!(auth.browser_fallback && auth.browser_required && auth.cookie.is_none());
        assert_eq!(auth.browser_for(true, Some("firefox")).unwrap().as_deref(), Some("chrome"));
        assert_eq!(auth.browser_for(false, None).unwrap().as_deref(), Some("chrome"));
        assert_eq!(surreal_youtube_auth_fingerprint(&installed).unwrap(), "browser:chrome");

        // A sign-in that needs reconnecting holds session work in both kinds of profile.
        config.netscape_cookie_json = Some(cookie.into());
        config.browser_cookie_source = None;
        config.reconnect_required_at_ms = Some(1);
        for paths in [&installed, &copy] {
            crate::config::save_youtube_auth_config(paths, &config).unwrap();
            let auth = surreal_youtube_saved_auth(paths).unwrap();
            assert!(auth.browser_required && auth.cookie.is_none() && !auth.browser_fallback);
            assert!(auth.browser_for(true, Some("firefox")).unwrap().is_none());
        }
        assert_eq!(surreal_youtube_auth_fingerprint(&copy).unwrap(), youtube_protection::ANONYMOUS_AUTH_FINGERPRINT);
    }

    #[test]
    fn surreal_desktop_youtube_params_admit_browser_settings_only_when_installed() {
        let id = "00000000-0000-4000-8000-000000000001";
        let job = |settings: serde_json::Value| {
            let mut params = serde_json::json!({
                "url": "https://www.youtube.com/watch?v=abc123DEF45", "provider": "youtube_yt_dlp_v1",
                "preset_id": "default", "filename_template": "{title}_{id}", "output_path_template": "{channel}",
            });
            params.as_object_mut().unwrap().extend(settings.as_object().unwrap().clone());
            params
        };
        let browser = job(serde_json::json!({"use_browser_cookies": true, "browser_cookie_source": "firefox"}));
        // (has a verified output route, recurring ticket, installed profile)
        assert!(surreal_desktop_youtube_params(browser.clone(), id, false, false, false).is_err());
        assert!(surreal_desktop_youtube_params(browser.clone(), id, true, true, false).is_ok());
        let admitted = surreal_desktop_youtube_params(browser, id, false, false, true).unwrap();
        assert!(admitted.use_browser_cookies);
        let named_only = job(serde_json::json!({"browser_cookie_source": "firefox"}));
        assert!(surreal_desktop_youtube_params(named_only.clone(), id, false, false, false).is_err());
        assert!(surreal_desktop_youtube_params(named_only, id, false, false, true).is_ok());
        let unknown = job(serde_json::json!({"use_browser_cookies": true, "browser_cookie_source": "netscape"}));
        assert!(surreal_desktop_youtube_params(unknown, id, false, false, true).is_err());
        // Unchanged in both kinds of profile: inline cookies, subfolders and unverified folders.
        for installed in [false, true] {
            for settings in [
                serde_json::json!({"auth_cookie": "SID=synthetic"}),
                serde_json::json!({"output_subdir": "nested"}),
                serde_json::json!({"output_dir": "saved_folder"}),
            ] {
                assert!(surreal_desktop_youtube_params(job(settings), id, false, false, installed).is_err());
            }
            let saved = job(serde_json::json!({"output_dir": "saved_folder"}));
            assert!(surreal_desktop_youtube_params(saved, id, true, false, installed).is_ok());
        }
    }

    #[test]
    fn normalize_auth_cookie_accepts_json_cookie_arrays() {
        let cookie = normalize_auth_cookie(Some(
            r#"[{"name":"sessionid","value":"abc"},{"name":"csrftoken","value":"xyz"}]"#
                .to_string(),
        ))
        .expect("cookie")
        .expect("normalized cookie");
        assert_eq!(cookie, "sessionid=abc; csrftoken=xyz");
    }

    #[test]
    fn normalize_auth_cookie_preserves_browser_export_cookie_metadata() {
        let cookie = normalize_auth_cookie(Some(
            r#"[{"domain":".youtube.com","expirationDate":1810220022.284679,"hostOnly":false,"httpOnly":true,"name":"__Secure-3PSID","path":"/","secure":true,"session":false,"value":"abc123"}]"#
                .to_string(),
        ))
        .expect("cookie")
        .expect("normalized cookie");
        assert_eq!(
            cookie,
            "# Netscape HTTP Cookie File\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1810220022\t__Secure-3PSID\tabc123\n"
        );
    }

    #[test]
    fn normalize_auth_cookie_accepts_netscape_cookie_text() {
        let cookie = normalize_auth_cookie(Some(
            "# Netscape HTTP Cookie File\n.instagram.com\tTRUE\t/\tTRUE\t2147483647\tsessionid\tabc123\n"
                .to_string(),
        ))
        .expect("cookie")
        .expect("normalized cookie");
        assert_eq!(
            cookie,
            "# Netscape HTTP Cookie File\n.instagram.com\tTRUE\t/\tTRUE\t2147483647\tsessionid\tabc123\n"
        );
    }

    #[test]
    fn netscape_cookie_text_to_header_keeps_http_only_entries() {
        let header = netscape_cookie_text_to_header(
            "# Netscape HTTP Cookie File\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1810220022\tSID\tabc123\n",
        )
        .expect("cookie header");
        assert_eq!(header, "SID=abc123");
    }

    #[test]
    fn normalize_auth_cookie_rejects_missing_cookie_file_path() {
        let locator = "C:\\Users\\operator\\private auth\\cookies.json";
        let err = normalize_auth_cookie(Some(locator.to_string()))
            .expect_err("missing cookie path should fail");
        assert!(
            err.to_string().contains("cookie file path does not exist"),
            "unexpected error: {err}"
        );
        assert!(!err.to_string().contains(locator));

        let youtube_err = normalize_youtube_auth_cookie_for_storage(Some(locator.to_string()))
            .expect_err("missing YouTube cookie path should fail");
        assert!(youtube_err
            .to_string()
            .contains("cookie file path does not exist"));
        assert!(!youtube_err.to_string().contains(locator));
    }

    #[test]
    fn auth_error_redaction_removes_credential_locators_but_keeps_failure_context() {
        let message = r#"yt-dlp failed: --cookies "C:\Users\operator\private auth\cookies.txt" and /home/operator/private/session.json were unreadable"#;
        let redacted = redact_auth_credential_locators(message);
        assert!(redacted.contains("yt-dlp failed"));
        assert!(redacted.contains("were unreadable"));
        assert!(!redacted.contains("operator"));
        assert!(!redacted.contains("cookies.txt"));
        assert!(!redacted.contains("session.json"));
        assert!(redacted.contains("<credential_locator_redacted>"));
    }

    #[test]
    fn cookie_file_domain_for_url_uses_youtube_parent_domain() {
        let domain = cookie_file_domain_for_url("https://www.youtube.com/watch?v=abc123")
            .expect("cookie domain");
        assert_eq!(domain, ".youtube.com");
    }

    #[test]
    fn strip_yt_dlp_option_with_value_removes_flag_and_value() {
        let mut args = vec![
            "--no-warnings".to_string(),
            "-f".to_string(),
            "bv*+ba/b".to_string(),
            "https://www.youtube.com/watch?v=abc123".to_string(),
        ];
        assert!(strip_yt_dlp_option_with_value(&mut args, "-f"));
        assert!(!args.iter().any(|value| value == "-f"));
        assert!(!args.iter().any(|value| value == "bv*+ba/b"));
    }

    #[test]
    fn yt_dlp_retry_without_format_triggers_for_format_and_youtube_403_failures() {
        let format_err =
            EngineError::InstallFailed("ERROR: Requested format is not available".to_string());
        assert!(yt_dlp_should_retry_without_format(
            "https://www.youtube.com/watch?v=abc123",
            &format_err
        ));

        let youtube_err =
            EngineError::InstallFailed("ERROR: HTTP Error 403: Forbidden".to_string());
        assert!(yt_dlp_should_retry_without_format(
            "https://www.youtube.com/watch?v=abc123",
            &youtube_err
        ));
    }

    #[test]
    fn yt_dlp_http_403_error_detection() {
        assert!(yt_dlp_is_http_403_error(
            "ERROR: unable to download video data: HTTP Error 403: Forbidden"
        ));
        assert!(!yt_dlp_is_http_403_error(
            "ERROR: too many requests (HTTP Error 429: Too Many Requests)"
        ));
    }

    #[test]
    fn yt_dlp_failure_hint_includes_rate_limit_advice() {
        let hint = yt_dlp_failure_hint(
            "https://www.youtube.com/watch?v=abc123",
            "ERROR: [youtube] abc123: HTTP Error 429: Too Many Requests",
            false,
            false,
            false,
        )
        .expect("hint");

        assert!(hint.contains("rate-limiting"));
        assert!(hint.contains("sleep"));
    }

    #[test]
    fn youtube_player_clients_prefer_conservative_public_clients() {
        assert_eq!(
            yt_dlp_youtube_player_clients(false, false),
            Some("android_sdkless,web_safari,web")
        );
        assert_eq!(
            yt_dlp_youtube_player_clients(true, false),
            Some("tv_downgraded,web_safari,web")
        );
        assert_eq!(yt_dlp_youtube_player_clients(false, true), None);
    }

    #[test]
    fn yt_dlp_failure_hint_flags_locked_browser_cookie_db() {
        let hint = yt_dlp_failure_hint(
            "https://www.instagram.com/example/",
            "ERROR: Could not copy Chrome cookie database.",
            true,
            false,
            false,
        )
        .expect("hint");
        assert!(
            hint.contains("cookie database was locked"),
            "unexpected hint: {hint}"
        );
    }

    #[test]
    fn yt_dlp_failure_hint_flags_youtube_403() {
        let hint = yt_dlp_failure_hint(
            "https://www.youtube.com/watch?v=abc123",
            "ERROR: unable to download video data: HTTP Error 403: Forbidden",
            false,
            false,
            false,
        )
        .expect("hint");
        assert!(hint.contains("HTTP 403"), "unexpected hint: {hint}");
        assert!(
            hint.contains("conservative public YouTube clients"),
            "unexpected hint: {hint}"
        );
        assert!(
            hint.contains("Deno JavaScript runtime"),
            "unexpected hint: {hint}"
        );
    }

    #[test]
    fn yt_dlp_failure_hint_flags_youtube_reload_runtime_need() {
        let hint = yt_dlp_failure_hint(
            "https://www.youtube.com/watch?v=abc123",
            "ERROR: [youtube] abc123: The page needs to be reloaded.",
            false,
            false,
            false,
        )
        .expect("hint");
        assert!(
            hint.contains("Install the bundled Deno JavaScript runtime"),
            "unexpected hint: {hint}"
        );
    }

    #[test]
    fn summarize_yt_dlp_failures_drops_python_store_noise_and_duplicate_details() {
        let bundled = r"C:\Users\Example\AppData\Roaming\com.voxvulgi.voxvulgi\tools\yt-dlp\yt-dlp.exe failed (code=Some(1)): ERROR: unable to download video data: HTTP Error 403: Forbidden".to_string();
        let python = "python failed (code=Some(1)): ERROR: unable to download video data: HTTP Error 403: Forbidden".to_string();
        let python3 = "python3 failed (code=Some(9009)): Python was not found; run without arguments to install from the Microsoft Store, or disable this shortcut from Settings > Apps > Advanced app settings > App execution aliases.".to_string();
        let summary = summarize_yt_dlp_failures(&[python3, python, bundled.clone()]);
        assert_eq!(summary, bundled);
    }

    #[test]
    fn yt_dlp_failure_should_stop_allows_rate_limit_retry_path() {
        let message =
            "yt-dlp failed (code=Some(1)): ERROR: [youtube] abc: HTTP Error 429: Too Many Requests";
        assert!(!yt_dlp_failure_should_stop(message));
    }

    #[test]
    fn strip_range_query_params_removes_partial_download_keys() {
        let url = "https://cdn.example.com/video.mp4?token=abc&range=0-999999&start=0";
        let out = strip_range_query_params(url);
        assert_eq!(out, "https://cdn.example.com/video.mp4?token=abc");
    }

    #[test]
    fn instagram_auth_hold_reconcile_reports_status_persistence_failure_without_clearing_truth() {
        let persisted = InstagramAuthDiskConfig {
            cookie: Some("sessionid=never-logged".to_string()),
            browser_cookie_source: None,
            credential_generation: 9,
            credential_fingerprint: "fingerprint".to_string(),
            hold_cleanup_pending: true,
            cleanup_warning: Some("pending cleanup".to_string()),
        };
        let outcome = reconcile_instagram_auth_hold_unlocked_with(
            persisted,
            || Ok(()),
            |_| {
                Err(EngineError::InstallFailed(
                    "simulated status persistence failure".to_string(),
                ))
            },
        );
        assert!(
            outcome.disk.hold_cleanup_pending,
            "a failed status write must retain persisted pending truth"
        );
        let warning = outcome
            .cleanup_warning
            .expect("truthful persistence warning");
        assert!(warning.contains("cleanup succeeded"));
        assert!(warning.contains("could not be persisted"));
        assert!(warning.contains("simulated status persistence failure"));
        assert!(!warning.contains("never-logged"));
    }

    #[test]
    fn instagram_auth_interprocess_lock_is_exclusive() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("paths");
        let guard =
            acquire_instagram_auth_interprocess_lock(&paths, 500).expect("first interprocess lock");
        let worker_paths = paths.clone();
        let blocked = std::thread::spawn(move || {
            acquire_instagram_auth_interprocess_lock(&worker_paths, 100).map(|_guard| ())
        })
        .join()
        .expect("worker");
        assert!(
            blocked.is_err(),
            "second owner must not enter the mutation boundary"
        );
        drop(guard);
        acquire_instagram_auth_interprocess_lock(&paths, 500)
            .expect("lock must be reusable after release");
    }

    #[test]
    fn stale_youtube_auth_replacement_preserves_winning_credential_block() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("paths");

        let old_cookie = save_test_global_youtube_cookie(&paths, "old-session");
        let old_key = youtube_auth_material_key_from_cookie(&old_cookie);
        let old_revision = config::youtube_auth_revision(&paths).expect("old revision");
        record_youtube_auth_block(
            &paths,
            old_key.clone(),
            "old credential rejected".to_string(),
            None,
            None,
        )
        .expect("old block");

        let replacement = config::YoutubeAuthConfig {
            netscape_cookie_json: Some("SID=new-session".to_string()),
            browser_cookie_source: None,
            last_verified_at_ms: None,
            reconnect_required_at_ms: None,
        };
        replace_youtube_auth_config_and_clear_previous_block(
            &paths,
            replacement,
            Some(old_revision.credential_generation),
            Some(&old_revision.credential_fingerprint),
        )
        .expect("replacement");
        assert!(active_youtube_auth_block(&paths, Some(&old_key))
            .expect("old block state")
            .is_none());

        let winning_key = youtube_auth_material_key(&paths, None, false, None)
            .expect("winning key")
            .expect("configured key");
        record_youtube_auth_block(
            &paths,
            winning_key.clone(),
            "winning credential rejected".to_string(),
            None,
            None,
        )
        .expect("winning block");

        let stale = replace_youtube_auth_config_and_clear_previous_block(
            &paths,
            config::YoutubeAuthConfig::default(),
            Some(old_revision.credential_generation),
            Some(&old_revision.credential_fingerprint),
        );
        assert!(stale.is_err(), "stale credential CAS must fail");
        assert!(
            active_youtube_auth_block(&paths, Some(&winning_key))
                .expect("winning block state")
                .is_some(),
            "failed stale CAS must not clear the winning credential block"
        );
    }

    #[cfg(windows)]
    #[test]
    fn committed_youtube_auth_replacement_returns_redacted_cleanup_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().to_path_buf());
        paths.ensure_dirs().expect("paths");
        let old_cookie = save_test_global_youtube_cookie(&paths, "old-secret-session");
        let old_key = youtube_auth_material_key_from_cookie(&old_cookie);
        let old_revision = config::youtube_auth_revision(&paths).expect("old revision");
        record_youtube_auth_block(
            &paths,
            old_key,
            "old credential rejected".to_string(),
            None,
            None,
        )
        .expect("old block");
        let receipt = replace_youtube_auth_config_with_cleanup(
            &paths,
            config::YoutubeAuthConfig {
                netscape_cookie_json: Some("SID=new-secret-session".to_string()),
                browser_cookie_source: None,
                last_verified_at_ms: None,
                reconnect_required_at_ms: None,
            },
            Some(old_revision.credential_generation),
            Some(&old_revision.credential_fingerprint),
            |_paths, _previous_auth_key| {
                Err(EngineError::InstallFailed(
                    "permission denied opening C:\\Users\\Alice\\cookies.txt".to_string(),
                ))
            },
        )
        .expect("commit must not be reported as failed");
        let warning = receipt.cleanup_warning.expect("truthful cleanup warning");
        assert!(warning.contains("credentials were committed"));
        assert!(!warning.contains("old-secret-session"));
        assert!(!warning.contains("C:\\Users\\Alice\\cookies.txt"));
        assert!(warning.contains("<credential_locator_redacted>"));
        assert_eq!(
            receipt.config.netscape_cookie_json.as_deref(),
            Some("SID=new-secret-session")
        );
        let committed_revision = config::youtube_auth_revision(&paths).expect("committed revision");
        assert!(committed_revision.credential_generation > old_revision.credential_generation);
        clear_youtube_auth_block(&paths).expect("cleanup fixture");
    }

    #[test]
    fn configured_browser_session_error_is_preserved_without_anonymous_retry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("app"));
        let args = vec!["--write-link".into(), "--cookies-from-browser".into(), "firefox".into()];
        let error = run_yt_dlp_with_browser_cookie_retry(&paths, &args, None, 1, true, None).unwrap_err().to_string();
        assert!(error.contains("forbidden"), "{error}");
        assert!(!error.contains("retry without browser cookies"), "original error must not be replaced by anonymous fallback: {error}");
    }

    #[test]
    fn suggested_download_filename_has_suffix_and_extension() {
        let name = suggested_download_filename("https://example.com/video", "12345678-abcd");
        assert!(name.starts_with("video_12345678."));
        assert!(name.ends_with(".mkv"));

        let legacy_source =
            suggested_download_filename("https://example.com/already.mp4", "12345678-abcd");
        assert_eq!(legacy_source, "already_12345678.mkv");

        let long_cdn_name = "a".repeat(600);
        let bounded = suggested_download_filename(
            &format!("https://cdninstagram.example/{long_cdn_name}.mp4?signature=secret"),
            "12345678-abcd",
        );
        assert!(
            bounded.len() <= 86,
            "direct provider filenames must stay path-safe"
        );
    }

    #[test]
    fn direct_image_detection_requires_matching_image_bytes() {
        assert_eq!(
            detected_image_extension("image/jpeg", &[0xff, 0xd8, 0xff, 0xe0]),
            Some("jpg")
        );
        assert_eq!(
            detected_image_extension("image/png", b"\x89PNG\r\n\x1a\nrest"),
            Some("png")
        );
        assert_eq!(
            detected_image_extension("image/jpeg", b"<html>blocked"),
            None
        );
        assert!(suggested_image_download_filename(
            "https://cdninstagram.example/media/photo.webp?x=1",
            "12345678-abcd",
            "jpg"
        )
        .ends_with("_12345678.jpg"));
    }

    #[test]
    fn provider_failure_classes_and_holds_are_distinct_and_bounded() {
        let auth = classify_provider_failure("instagram", "HTTP 401 unauthorized", 1);
        assert_eq!(auth.class, "authentication");
        assert!(auth.hold_reason.is_some());
        assert!(auth.retry_delay_ms.is_none());

        let reels_auth = classify_provider_failure(
            "instagram", "Source incomplete: reels: LoginRequiredException: Reels require authentication", 1,
        );
        assert_eq!(reels_auth.class, "authentication");
        let incomplete = classify_provider_failure(
            "instagram", "Source incomplete: reels: Instagram returned a repeated cursor", 1,
        );
        assert_eq!(incomplete.class, "index_incomplete");

        let rate = classify_provider_failure("instagram", "429 Please wait", 1);
        assert_eq!(rate.class, "rate_limit");
        assert!(rate.hold_reason.is_none());
        assert_eq!(rate.retry_delay_ms, Some(60 * 60_000));

        let device = classify_provider_failure("tiktok", "invalid device_id", 1);
        assert_eq!(device.class, "device_app_api");
        assert!(device.hold_reason.is_some());

        let extractor = classify_provider_failure("instagram", "Unable to extract data", 3);
        assert_eq!(extractor.class, "extractor_regression");
        assert!(extractor.hold_reason.is_some());
        assert!(extractor.retry_delay_ms.is_none());
    }

    #[test]
    fn ytdlp_tiktok_metadata_uses_the_canonical_video_identity_namespace() {
        let value = serde_json::json!({
            "id": "7676134473112489247",
            "title": "Canonical TikTok title",
            "extractor": "TikTok",
            "webpage_url": "https://www.tiktok.com/@tiktok/video/7676134473112489247"
        });
        let observation = ytdlp_provider_metadata_observation(
            &value,
            "https://www.tiktok.com/@tiktok/video/7676134473112489247",
            Some("job-id"),
            Some("subscription-id"),
            "flat_enumeration",
        )
        .expect("metadata observation");
        assert_eq!(observation.service, "tiktok");
        assert_eq!(observation.media_id, "video:7676134473112489247");
    }

    #[test]
    fn convert_download_template_to_ytdlp_maps_known_variables() {
        let rendered = convert_download_template_to_ytdlp(
            "{provider}/{channel}/{playlist}/{upload_date}/{title}_{id}",
        );
        assert_eq!(
            rendered,
            "%(extractor)s/%(channel)s/%(playlist)s/%(upload_date)s/%(title).80B_%(id)s"
        );
    }

    #[test]
    fn build_yt_dlp_output_template_appends_id_when_missing() {
        let template = build_yt_dlp_output_template(
            "12345678-1234-1234-1234-123456789abc",
            Some("{provider}/{channel}"),
            Some("{title}"),
        )
        .unwrap();
        assert_eq!(
            template,
            "%(extractor)s_%(channel)s_%(title).80B_%(id)s_12345678.%(ext)s"
        );
    }

    #[test]
    fn yt_dlp_template_builder_flattens_legacy_grouping_and_rejects_traversal_or_prefixes() {
        let flattened = build_yt_dlp_output_template(
            "12345678-1234-1234-1234-123456789abc",
            Some("{provider}/{channel}"),
            Some("{playlist}\\{title}"),
        )
        .unwrap();
        assert!(!flattened.contains('/'));
        assert!(!flattened.contains('\\'));
        assert_eq!(
            flattened,
            "%(extractor)s_%(channel)s_%(playlist)s_%(title).80B_%(id)s_12345678.%(ext)s"
        );

        for dangerous in [
            "../{channel}",
            r"..\{channel}",
            r"C:\{channel}",
            r"\\server\share\{channel}",
            r"\\?\C:\{channel}",
            "/var/tmp/{channel}",
        ] {
            assert!(build_yt_dlp_output_template(
                "12345678-1234-1234-1234-123456789abc",
                Some(dangerous),
                Some("{title}"),
            )
            .is_err());
        }
    }

    #[test]
    fn yt_dlp_attempt_template_carries_unambiguous_sidecar_ownership_marker() {
        let template = build_yt_dlp_output_template_for_attempt(
            "12345678-1234-1234-1234-123456789abc",
            Some("{channel}"),
            Some("{title}"),
            Some("4f9c2e7a1b3d"),
        )
        .unwrap();
        assert_eq!(
            template,
            "%(channel)s_%(title).80B_%(id)s_12345678_vvattempt-4f9c2e7a1b3d.%(ext)s"
        );
    }

    #[test]
    fn yt_dlp_attempt_marker_is_removed_from_stable_final_identity() {
        let relative = Path::new("channel/clip_video123_job12345_vvattempt-4f9c2e7a1b3d.mkv");
        assert_eq!(
            stable_yt_dlp_relative_output(
                relative,
                "job12345-1234-1234-1234-123456789abc",
                "4f9c2e7a1b3d"
            )
            .unwrap(),
            PathBuf::from("channel/clip_video123.mkv")
        );
        assert!(stable_yt_dlp_relative_output(
            relative,
            "job12345-1234-1234-1234-123456789abc",
            "wrong-attempt"
        )
        .is_err());
    }

    #[test]
    fn normalize_youtube_auth_cookie_filters_json_to_youtube_domains() {
        let future = (now_ms() / 1000) + 60_000;
        let past = (now_ms() / 1000) - 60_000;
        let raw = serde_json::json!([
            {
                "domain": ".youtube.com",
                "path": "/",
                "secure": true,
                "expirationDate": future,
                "name": "SID",
                "value": "youtube-valid"
            },
            {
                "domain": ".example.com",
                "path": "/",
                "secure": true,
                "expirationDate": future,
                "name": "SID",
                "value": "example-noise"
            },
            {
                "domain": ".youtube.com",
                "path": "/",
                "secure": true,
                "expirationDate": past,
                "name": "EXPIRED",
                "value": "old"
            }
        ])
        .to_string();

        let normalized = normalize_youtube_auth_cookie_for_storage(Some(raw))
            .expect("normalize")
            .expect("cookie text");

        assert!(normalized.contains("# Netscape HTTP Cookie File"));
        assert!(normalized.contains(".youtube.com"));
        assert!(normalized.contains("youtube-valid"));
        assert!(!normalized.contains(".example.com"));
        assert!(!normalized.contains("example-noise"));
        assert!(!normalized.contains("EXPIRED"));
    }

    #[test]
    fn normalize_youtube_auth_cookie_rejects_exports_without_youtube_domains() {
        let raw = r#"[{"domain":".example.com","name":"SID","value":"noise"}]"#.to_string();
        let err = normalize_youtube_auth_cookie_for_storage(Some(raw))
            .expect_err("non-youtube export should be rejected");

        assert!(err
            .to_string()
            .contains("did not contain non-expired youtube.com cookies"));
    }

    #[test]
    fn normalize_youtube_auth_cookie_accepts_cookie_header_as_youtube_netscape() {
        let normalized =
            normalize_youtube_auth_cookie_for_storage(Some("SID=abc; SAPISID=def".to_string()))
                .expect("normalize")
                .expect("cookie text");

        assert!(normalized.contains(".youtube.com"));
        assert!(normalized.contains("SID\tabc"));
        assert!(normalized.contains("SAPISID\tdef"));
    }

    #[test]
    fn normalize_youtube_auth_cookie_accepts_cookie_editor_js_file_path() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cookie_path = dir.path().join("cookie.js");
        let future = (now_ms() / 1000) + 60_000;
        std::fs::write(
            &cookie_path,
            format!(
                r#"[
  {{
    "name": "SID",
    "value": "cookie-editor-value",
    "domain": ".youtube.com",
    "path": "/",
    "secure": true,
    "httpOnly": true,
    "hostOnly": false,
    "session": false,
    "expirationDate": {future}
  }}
]"#
            ),
        )
        .expect("write cookie export");

        let normalized = normalize_youtube_auth_cookie_for_storage(Some(
            cookie_path.to_string_lossy().to_string(),
        ))
        .expect("normalize")
        .expect("cookie text");

        assert!(normalized.contains("# Netscape HTTP Cookie File"));
        assert!(normalized.contains("#HttpOnly_.youtube.com"));
        assert!(normalized.contains("SID\tcookie-editor-value"));
    }

    #[test]
    fn convert_download_template_to_ytdlp_sanitizes_unsafe_literals() {
        let rendered = convert_download_template_to_ytdlp("{title}:*?");
        assert_eq!(rendered, "%(title).80B___");
    }

    #[test]
    fn non_media_response_detection_flags_html_and_json() {
        assert!(is_non_media_response(
            "text/html; charset=utf-8",
            b"<!doctype html><html></html>"
        ));
        assert!(is_non_media_response(
            "application/json",
            br#"{"error":"forbidden"}"#
        ));
    }

    #[test]
    fn non_media_response_detection_allows_video_and_audio_content_types() {
        assert!(!is_non_media_response("video/mp4", b"xxxx"));
        assert!(!is_non_media_response("audio/mpeg", b"ID3...."));
    }

    #[test]
    fn parse_cookie_header_pairs_parses_valid_entries() {
        let pairs = parse_cookie_header_pairs("sessionid=abc123; csrftoken=xyz; bad");
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].0, "sessionid");
        assert_eq!(pairs[0].1, "abc123");
        assert_eq!(pairs[1].0, "csrftoken");
        assert_eq!(pairs[1].1, "xyz");
    }

    #[test]
    fn strip_browser_cookie_args_removes_flag_and_value() {
        let mut args = vec![
            "--no-warnings".to_string(),
            "--cookies-from-browser".to_string(),
            "chrome".to_string(),
            "https://example.com".to_string(),
        ];
        assert!(strip_browser_cookie_args(&mut args));
        assert!(!args.iter().any(|value| value == "--cookies-from-browser"));
        assert!(!args.iter().any(|value| value == "chrome"));
    }

    #[test]
    fn browser_cookie_source_accepts_supported_browsers_and_defaults_to_firefox() {
        assert_eq!(DEFAULT_BROWSER_COOKIE_SOURCE, "firefox");
        assert_eq!(
            normalize_browser_cookie_source(Some("firefox")).expect("firefox"),
            Some("firefox".to_string())
        );
        assert_eq!(
            normalize_browser_cookie_source(Some("chrome")).expect("chrome"),
            Some("chrome".to_string())
        );
        assert_eq!(
            normalize_browser_cookie_source(Some("EDGE")).expect("edge"),
            Some("edge".to_string())
        );
        assert!(normalize_browser_cookie_source(Some("safari")).is_err());
        assert_eq!(
            browser_cookie_source_for_request(true, None).expect("default"),
            Some("firefox".to_string())
        );
        assert_eq!(
            browser_cookie_source_for_request(true, Some("chrome")).expect("chrome"),
            Some("chrome".to_string())
        );
        assert_eq!(
            browser_cookie_source_for_request(true, Some("opera")).expect("opera"),
            Some("opera".to_string())
        );
        assert_eq!(
            browser_cookie_source_for_request(false, None).expect("off"),
            None
        );
    }

    #[test]
    fn subscription_dot_template_is_consumable_without_permitting_traversal() {
        let output = build_yt_dlp_output_template("12345678-long", Some("."), Some("{title}_{id}")).unwrap();
        assert_eq!(output, "%(title).80B_%(id)s_12345678.%(ext)s");
        for invalid in ["..", "./nested", "nested/../file", "/root", r"C:\root", r"\\server\share"] {
            assert!(build_yt_dlp_output_template("12345678", Some(invalid), None).is_err(), "{invalid}");
        }
    }

    #[test]
    fn append_yt_dlp_archive_download_options_requests_manual_and_auto_subtitles() {
        let mut args = Vec::new();

        append_yt_dlp_archive_download_options(
            &mut args,
            Some("auto"),
            4,
            YT_DLP_ARCHIVE_THROTTLED_RATE,
            10,
            0,
            0,
            0,
        );

        assert!(args.windows(2).any(|pair| pair == ["-N", "4"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--throttled-rate", "100K"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--file-access-retries", "10"]));
        assert!(args.iter().any(|value| value == "--embed-subs"));
        assert!(args.iter().any(|value| value == "--write-subs"));
        assert!(args.iter().any(|value| value == "--write-auto-subs"));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--sub-langs", YT_DLP_ARCHIVE_SUB_LANGS]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--convert-subs", "srt"]));
    }

    #[test]
    fn append_yt_dlp_archive_download_options_adds_sleep_controls_when_set() {
        let mut args = Vec::new();

        append_yt_dlp_archive_download_options(
            &mut args,
            None,
            4,
            YT_DLP_ARCHIVE_THROTTLED_RATE,
            10,
            6,
            12,
            0,
        );

        assert!(args
            .windows(2)
            .any(|pair| pair == ["--sleep-interval", "6"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--max-sleep-interval", "12"]));
        assert!(!args
            .windows(2)
            .any(|pair| pair == ["--sleep-requests", "1"]));
    }

    #[test]
    fn append_yt_dlp_archive_download_options_adds_sleep_requests_with_value() {
        let mut args = Vec::new();

        append_yt_dlp_archive_download_options(
            &mut args,
            None,
            4,
            YT_DLP_ARCHIVE_THROTTLED_RATE,
            10,
            0,
            0,
            3,
        );

        assert!(args
            .windows(2)
            .any(|pair| pair == ["--sleep-requests", "3"]));
    }

    #[test]
    fn append_yt_dlp_archive_download_options_embeds_manual_subtitles_without_auto_subs() {
        let mut args = Vec::new();

        append_yt_dlp_archive_download_options(
            &mut args,
            Some("manual"),
            4,
            YT_DLP_ARCHIVE_THROTTLED_RATE,
            10,
            0,
            0,
            0,
        );

        assert!(args.iter().any(|value| value == "--embed-subs"));
        assert!(args.iter().any(|value| value == "--write-subs"));
        assert!(!args.iter().any(|value| value == "--write-auto-subs"));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--convert-subs", "srt"]));
    }

    #[test]
    fn append_yt_dlp_archive_download_options_uses_custom_presets() {
        let mut args = Vec::new();

        append_yt_dlp_archive_download_options(&mut args, Some("auto"), 8, "256K", 18, 0, 0, 0);

        assert!(args.windows(2).any(|pair| pair == ["-N", "8"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--throttled-rate", "256K"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--file-access-retries", "18"]));
    }

    #[test]
    fn maximum_bandwidth_and_slow_transfer_threshold_are_distinct_arguments() {
        let mut args = Vec::new();
        append_yt_dlp_archive_download_options(&mut args, Some("none"), 1, "100K", 10, 5, 9, 2);
        append_yt_dlp_limit_rate_option(&mut args, Some("4M"));
        assert!(args.windows(2).any(|pair| pair == ["--limit-rate", "4M"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--throttled-rate", "100K"]));
        assert_ne!(
            args.iter().position(|value| value == "--limit-rate"),
            args.iter().position(|value| value == "--throttled-rate")
        );
    }

    #[test]
    fn managed_video_policy_replaces_every_conflicting_finalizer_and_wins_last() {
        let mut args = vec![
            "--merge-output-format".to_string(),
            "mp4".to_string(),
            "--remux-video".to_string(),
            "webm".to_string(),
            "--keep-video".to_string(),
            "--merge-output-format".to_string(),
            "mov".to_string(),
        ];

        enforce_managed_video_yt_dlp_options(&mut args);

        assert!(!args.iter().any(|value| value == "mp4"));
        assert!(!args.iter().any(|value| value == "webm"));
        assert!(!args.iter().any(|value| value == "mov"));
        assert_eq!(
            &args[args.len() - 5..],
            [
                "--merge-output-format",
                "mkv",
                "--remux-video",
                "mkv",
                "--no-keep-video",
            ]
        );
    }

    #[test]
    fn managed_video_source_selector_removes_mp4_m4a_constraints_but_keeps_quality_logic() {
        for (saved, expected) in [
            (
                "bv*[ext=mp4]+ba[ext=m4a]/b[ext=mp4]/bv*+ba/b",
                "bv*+ba/b/bv*+ba/b",
            ),
            (
                "bestvideo[height<=1080][EXT=MP4]+bestaudio[EXT=M4A]/best",
                "bestvideo[height<=1080]+bestaudio/best",
            ),
            (
                "bestvideo[vcodec^=avc1]+bestaudio[abr<=160]/best",
                "bestvideo[vcodec^=avc1]+bestaudio[abr<=160]/best",
            ),
            (
                "bestvideo[height<=2160][container=MP4]+bestaudio[ext~=M4A]/best[height<=720]",
                "bestvideo[height<=2160]+bestaudio/best[height<=720]",
            ),
            ("bv[ext=mp4|container=m4a]+ba[acodec~=m4a]/b", "bv+ba/b"),
            (
                "bv[ext!=mp4][height<=1080]+ba[abr<=160]/b",
                "bv[ext!=mp4][height<=1080]+ba[abr<=160]/b",
            ),
            ("137+140", "bv*+ba/b"),
            ("137[height<=1080]+ba/b", "bv*+ba/b"),
        ] {
            let effective = neutralize_managed_video_format_selector(saved);
            assert_eq!(effective, expected);
            assert!(!effective.to_ascii_lowercase().contains("ext=mp4"));
            assert!(!effective.to_ascii_lowercase().contains("ext=m4a"));
        }
    }

    #[test]
    fn automatic_remix_preserves_historical_mp4_and_fixed_path_mkv_previews() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let item_id = "legacy-preview-item";
        let dub_dir = dub_variant_dir(&paths.derived_item_dir(item_id), None);
        std::fs::create_dir_all(&dub_dir).expect("dub dir");
        let legacy = dub_dir.join("mux_dub_preview_v1.mp4");
        let managed = dub_dir.join("mux_dub_preview_v1.mkv");
        std::fs::write(&legacy, b"legacy").expect("legacy preview");
        std::fs::write(&managed, b"managed").expect("managed preview");
        std::fs::write(dub_dir.join("mix_dub_preview_v1.wav"), b"mix").expect("mix");

        clear_generated_dub_preview_outputs_for_remix(&paths, item_id, None).expect("clear remix");

        assert!(
            legacy.is_file(),
            "automatic remix must preserve historical MP4"
        );
        assert!(
            managed.is_file(),
            "a fixed-path MKV may be an unknown legacy final and must not be overwritten or deleted"
        );
        assert!(!dub_dir.join("mix_dub_preview_v1.wav").exists());
    }

    #[test]
    fn embedded_sidecar_cleanup_retains_every_sidecar_without_exact_content_proof() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let marker = "noexactproof";
        let attempt_guard = AttemptDirectoryGuard::acquire_for_yt_dlp(
            dir.path(),
            marker,
            &paths,
            "no-exact-proof-job",
        )
        .expect("real nested attempt root");
        let attempt_root = attempt_guard.path().to_path_buf();
        let video = attempt_root.join(format!("clip_job1234_vvattempt-{marker}.mkv"));
        let generated_srt = attempt_root.join(format!("clip_job1234_vvattempt-{marker}.en.srt"));
        let generated_vtt = attempt_root.join(format!("clip_job1234_vvattempt-{marker}.ja.vtt"));
        let unrelated = dir.path().join("clip.en.srt");
        std::fs::write(&video, b"mkv").expect("video");
        std::fs::write(&generated_srt, b"srt").expect("srt");
        std::fs::write(&generated_vtt, b"vtt").expect("vtt");
        std::fs::write(&unrelated, b"keep").expect("unrelated");

        let probe = ffmpeg::MediaProbe {
            duration_ms: None,
            video_codec: Some("mpeg4".to_string()),
            audio_codec: Some("aac".to_string()),
            width: None,
            height: None,
            video_stream_count: 1,
            audio_stream_count: 1,
            audio_streams: vec![],
            subtitle_streams: vec![ffmpeg::SubtitleStreamProbe {
                index: Some(2),
                codec_name: Some("subrip".to_string()),
                language: Some("en".to_string()),
                title: None,
            }],
            container: Some("matroska".to_string()),
        };
        let result = remove_proven_embedded_subtitle_sidecars(
            &paths,
            &video,
            &probe,
            Some(marker),
            Some(&attempt_root),
        );

        assert!(result.is_err());
        assert!(generated_srt.exists());
        assert!(generated_vtt.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn embedded_sidecar_cleanup_deletes_only_after_exact_extracted_content_matches() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let marker = "currentattemptfixture";
        let attempt_root = dir.path().join(format!(".vv-attempt-{marker}"));
        std::fs::create_dir(&attempt_root).expect("exclusive attempt root");
        let video = attempt_root.join(format!("clip_exact_vvattempt-{marker}.mkv"));
        let sidecar = attempt_root.join(format!("clip_exact_vvattempt-{marker}.en.srt"));
        std::fs::write(&sidecar, "1\n00:00:00,000 --> 00:00:00,800\nproof text\n")
            .expect("subtitle fixture");
        let video_text = video.to_string_lossy().to_string();
        let sidecar_text = sidecar.to_string_lossy().to_string();
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-i",
                &sidecar_text,
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:s",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-c:s",
                "srt",
                "-metadata:s:s:0",
                "language=en",
                "-t",
                "1",
                &video_text,
            ],
        );
        let probe = ffmpeg::probe(&paths, &video).expect("probe fixture");

        let removed = remove_proven_embedded_subtitle_sidecars(
            &paths,
            &video,
            &probe,
            Some(marker),
            Some(&attempt_root),
        )
        .expect("exact embedding proof");

        assert_eq!(removed, 1);
        assert!(!sidecar.exists());
    }

    #[test]
    fn embedded_sidecar_cleanup_proves_real_nested_yt_dlp_attempt_layout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let marker = "nestedattemptfixture";
        let mut guard = AttemptDirectoryGuard::acquire_for_yt_dlp(
            dir.path(),
            marker,
            &paths,
            "nested-layout-job",
        )
        .expect("nested attempt root");
        let video = guard
            .path()
            .join(format!("clip_nested_vvattempt-{marker}.mkv"));
        let sidecar = guard
            .path()
            .join(format!("clip_nested_vvattempt-{marker}.en.srt"));
        std::fs::write(&sidecar, "1\n00:00:00,000 --> 00:00:00,800\nnested proof\n")
            .expect("subtitle fixture");
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=1",
                "-i",
                &sidecar.to_string_lossy(),
                "-map",
                "0:v",
                "-map",
                "1:s",
                "-c:v",
                "mpeg4",
                "-c:s",
                "srt",
                "-metadata:s:s:0",
                "language=en",
                "-t",
                "1",
                &video.to_string_lossy(),
            ],
        );
        let probe = ffmpeg::probe(&paths, &video).expect("probe fixture");
        let removed = remove_proven_embedded_subtitle_sidecars(
            &paths,
            &video,
            &probe,
            Some(marker),
            Some(guard.path()),
        )
        .expect("real nested layout must execute exact proof");
        assert_eq!(removed, 1);
        assert!(!sidecar.exists());
        guard.cleanup_after_success();
    }

    #[test]
    fn embedded_sidecar_cleanup_never_deletes_exact_matching_unowned_same_stem_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let video = dir.path().join("historical_same_stem.mkv");
        let sidecar = dir.path().join("historical_same_stem.en.srt");
        std::fs::write(&sidecar, "1\n00:00:00,000 --> 00:00:00,800\nkeep me\n")
            .expect("subtitle fixture");
        let video_text = video.to_string_lossy().to_string();
        let sidecar_text = sidecar.to_string_lossy().to_string();
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=1",
                "-i",
                &sidecar_text,
                "-map",
                "0:v",
                "-map",
                "1:s",
                "-c:v",
                "mpeg4",
                "-c:s",
                "srt",
                "-metadata:s:s:0",
                "language=en",
                "-t",
                "1",
                &video_text,
            ],
        );
        let probe = ffmpeg::probe(&paths, &video).expect("probe fixture");

        let fake_attempt_root = dir.path().join(".vv-attempt-currentattemptfixture");
        std::fs::create_dir(&fake_attempt_root).expect("unrelated attempt root");
        let removed = remove_proven_embedded_subtitle_sidecars(
            &paths,
            &video,
            &probe,
            Some("currentattemptfixture"),
            Some(&fake_attempt_root),
        )
        .expect("outside-attempt cleanup is a safe no-op");

        assert_eq!(removed, 0);
        assert!(
            sidecar.exists(),
            "arbitrary same-stem sidecar must be retained"
        );
    }

    #[test]
    fn yt_dlp_track_receipt_derives_audio_language_and_selected_subtitle_metadata() {
        let stdout = r#"VV_MEDIA_INFO:{"requested_downloads":[{"requested_formats":[{"vcodec":"avc1","acodec":"none"},{"vcodec":"none","acodec":"opus","language":"ja"}]}],"requested_subtitles":{"en":{"name":"English"},"ja":{"name":"Japanese"}}}
C:\archive\clip.mkv"#;

        let receipt = yt_dlp_managed_media_expectations(stdout, Some("auto"))
            .expect("selected track receipt");

        assert_eq!(receipt.validation.min_audio_streams, 1);
        assert_eq!(
            receipt.validation.audio_tracks,
            vec![StreamExpectation {
                language: Some("ja".to_string()),
                title: None,
            }]
        );
        assert_eq!(
            receipt.validation.subtitle_tracks,
            vec![
                StreamExpectation {
                    language: Some("en".to_string()),
                    title: Some("English".to_string()),
                },
                StreamExpectation {
                    language: Some("ja".to_string()),
                    title: Some("Japanese".to_string()),
                },
            ]
        );
    }

    #[test]
    fn yt_dlp_multi_audio_cardinality_survives_identical_missing_metadata() {
        let stdout = r#"VV_MEDIA_PRE:{"requested_formats":[{"format_id":"137","vcodec":"avc1","acodec":"none"},{"format_id":"140","vcodec":"none","acodec":"opus"},{"format_id":"141","vcodec":"none","acodec":"opus"}],"requested_subtitles":null}
VV_MEDIA_POST:{"requested_formats":[{"format_id":"137","vcodec":"avc1","acodec":"none"},{"format_id":"140","vcodec":"none","acodec":"opus"},{"format_id":"141","vcodec":"none","acodec":"opus"}],"requested_subtitles":null}"#;
        let receipt = yt_dlp_managed_media_expectations(stdout, Some("auto"))
            .expect("multi-audio selection receipt");
        assert_eq!(receipt.validation.min_audio_streams, 2);
        assert_eq!(receipt.validation.audio_tracks.len(), 2);
        assert_eq!(
            receipt.validation.audio_tracks[0],
            StreamExpectation::default()
        );
        assert_eq!(
            receipt.validation.audio_tracks[1],
            StreamExpectation::default()
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let one_audio = dir.path().join("lost_second_audio.mkv");
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=0.2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=0.2",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                &one_audio.to_string_lossy(),
            ],
        );
        let error = validate_managed_mkv_output(&paths, &one_audio, &receipt.validation)
            .expect_err("one surviving audio stream must not satisfy two selected tracks");
        assert!(error.to_string().contains("expected at least 2"));
    }

    #[test]
    fn yt_dlp_real_shape_receipts_allow_missing_codec_and_audio_ext_fields() {
        // Fixture shape captured from current yt-dlp JSON printing: extractor selection lives
        // under requested_downloads/requested_formats, while the postprocessed receipt can
        // clear requested_subtitles after embedding and omit a top-level acodec entirely.
        let stdout = r#"VV_MEDIA_PRE:{"id":"fixture","requested_downloads":[{"requested_formats":[{"format_id":"137"},{"format_id":"140","language":"fr-FR"}]}],"requested_subtitles":{"fr":{"name":"French"}}}
VV_MEDIA_POST:{"id":"fixture","requested_subtitles":null}
C:\archive\fixture.mkv"#;

        let receipt = yt_dlp_managed_media_expectations(stdout, Some("auto"))
            .expect("current split receipt shape");

        assert_eq!(receipt.validation.min_audio_streams, 1);
        assert_eq!(receipt.subtitle_selection_state, "selected");
        assert_eq!(receipt.validation.subtitle_tracks.len(), 1);
        assert_eq!(
            receipt.validation.subtitle_tracks[0].language.as_deref(),
            Some("fr")
        );
    }

    #[test]
    fn yt_dlp_current_null_selection_records_truthful_no_selected_state() {
        let stdout = r#"VV_MEDIA_PRE:{"id":"fixture","requested_formats":[{"vcodec":"avc1","acodec":"none"},{"vcodec":"none","acodec":"opus"}],"requested_subtitles":null}
VV_MEDIA_POST:{"id":"fixture","audio_ext":"webm","requested_subtitles":null}"#;
        let receipt = yt_dlp_managed_media_expectations(stdout, Some("auto"))
            .expect("explicit null means no selected subtitle was available");
        assert_eq!(
            receipt.subtitle_selection_state,
            "no_selected_subtitle_available"
        );
        assert!(receipt.validation.subtitle_tracks.is_empty());
    }

    #[test]
    fn yt_dlp_explicit_video_only_pre_selection_allows_video_only_mkv() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let video_only = dir.path().join("video_only.mkv");
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=0.2",
                "-c:v",
                "mpeg4",
                "-an",
                &video_only.to_string_lossy(),
            ],
        );
        let stdout = r#"VV_MEDIA_PRE:{"requested_formats":[{"vcodec":"avc1","acodec":"none"}],"requested_subtitles":null}
VV_MEDIA_POST:{"audio_ext":"none","requested_subtitles":null}"#;
        let receipt = yt_dlp_managed_media_expectations(stdout, Some("auto"))
            .expect("receipt is selection intent, not final stream truth");
        assert_eq!(receipt.validation.min_audio_streams, 0);
        validate_managed_mkv_output(&paths, &video_only, &receipt.validation)
            .expect("explicit video-only source remains a valid managed MKV");
    }

    #[test]
    fn yt_dlp_audio_bearing_pre_selection_rejects_video_only_mkv() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let video_only = dir.path().join("missing_selected_audio.mkv");
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=0.2",
                "-c:v",
                "mpeg4",
                "-an",
                &video_only.to_string_lossy(),
            ],
        );
        let stdout = r#"VV_MEDIA_PRE:{"requested_formats":[{"vcodec":"avc1","acodec":"none"},{"vcodec":"none","acodec":"opus"}],"requested_subtitles":null}
VV_MEDIA_POST:{"requested_subtitles":null}"#;
        let receipt = yt_dlp_managed_media_expectations(stdout, Some("auto"))
            .expect("audio-bearing selection receipt");
        assert_eq!(receipt.validation.min_audio_streams, 1);
        let error = validate_managed_mkv_output(&paths, &video_only, &receipt.validation)
            .expect_err("selected audio may not disappear from the final MKV");
        assert!(error.to_string().contains("lost audio streams"));
    }

    #[test]
    fn subtitle_language_equivalence_covers_bcp47_iso_aliases_and_sidecar_qualifiers() {
        assert!(subtitle_languages_match("fr", "fre"));
        assert!(subtitle_languages_match("de", "ger"));
        assert!(!subtitle_languages_match("fr-CA", "fre"));
        assert!(!subtitle_languages_match("de-DE", "ger"));
        assert!(!subtitle_languages_match("zh-Hant", "chi"));
        assert!(!subtitle_languages_match("pt-BR", "por"));
        assert!(subtitle_languages_match("zh-Hant", "zho-Hant"));
        assert!(!subtitle_languages_match("fr", "de"));
        assert_eq!(
            subtitle_sidecar_language(Path::new("clip.fr-CA.forced.srt"), "clip").as_deref(),
            Some("fr-CA")
        );
        assert_eq!(
            subtitle_sidecar_language(Path::new("clip.de.sdh.vtt"), "clip").as_deref(),
            Some("de")
        );
        assert_eq!(
            subtitle_sidecar_language(Path::new("clip.pt-BR_SDH-forced.srt"), "clip").as_deref(),
            Some("pt-BR")
        );
    }

    #[test]
    fn managed_output_guard_refuses_concurrent_finalizers_and_releases_cleanly() {
        let dir = tempfile::tempdir().expect("tempdir");
        let destination = dir.path().join("artifact.mkv");
        let first = ManagedOutputGuard::acquire(&destination).expect("first finalizer");
        let second = ManagedOutputGuard::acquire(&destination)
            .expect_err("concurrent finalizer must be refused");
        assert!(second.to_string().contains("already being finalized"));
        drop(first);
        ManagedOutputGuard::acquire(&destination).expect("lock released after attempt");
    }

    #[test]
    fn job_downloader_envelope_preserves_incident_span_and_raii_cleanup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        paths.ensure_dirs().expect("dirs");
        let trace_dir = paths.effective_diagnostics_trace_dir().expect("trace dir");
        std::fs::create_dir_all(&trace_dir).unwrap();
        std::fs::write(
            trace_dir.join("capture_state.json"),
            serde_json::json!({
                "mode": "normal",
                "armed_trigger": "job_start",
                "incident_id": "incident-envelope-fixture",
                "expires_at_ms": now_ms() + 60_000,
            })
            .to_string(),
        )
        .unwrap();
        let envelope = JobCausalEnvelope::for_job_start(&paths);
        assert_eq!(
            envelope.incident_id.as_deref(),
            Some("incident-envelope-fixture")
        );
        assert!(envelope.span_id.starts_with("job-span-"));

        let job_id = "job-envelope-fixture".to_string();
        job_causal_envelopes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(job_id.clone(), envelope.clone());
        {
            let _guard = JobCausalEnvelopeGuard::new(job_id.clone());
            assert_eq!(
                job_causal_envelopes()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .get(&job_id)
                    .and_then(|value| value.incident_id.as_deref()),
                Some("incident-envelope-fixture")
            );
            let outcome = downloader_causal_details(Some(&job_id), 2, Some("timed_out"), None)
                .expect("downloader outcome envelope");
            assert_eq!(
                outcome.get("incident_id").and_then(|value| value.as_str()),
                Some("incident-envelope-fixture")
            );
            assert_eq!(
                outcome.get("span_id").and_then(|value| value.as_str()),
                Some(envelope.span_id.as_str())
            );
            assert_eq!(
                outcome.get("outcome").and_then(|value| value.as_str()),
                Some("timed_out")
            );
            assert!(outcome.get("args").is_none());
            assert!(outcome.get("url").is_none());
        }
        assert!(!job_causal_envelopes()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains_key(&job_id));
    }

    #[test]
    fn managed_output_guard_recovers_only_old_dead_owner_locks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let destination = dir.path().join("crash-restart.mkv");
        let lock_path = ManagedOutputGuard::lock_path(&destination);
        let old_dead = ManagedOutputLockReceipt {
            pid: u32::MAX,
            created_at_ms: 1_000,
            destination: destination.to_string_lossy().to_string(),
        };
        std::fs::write(&lock_path, serde_json::to_vec(&old_dead).unwrap()).unwrap();
        let recovered =
            ManagedOutputGuard::acquire_at(&destination, 10_000, Duration::from_millis(100))
                .expect("crash restart must reclaim an old dead-owner lock");
        let staging = dir.path().join("crash-restart.staging.mkv");
        std::fs::write(&staging, b"validated restart output").unwrap();
        recovered
            .publish(&staging)
            .expect("recovered owner must atomically finish the staged output");
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"validated restart output"
        );
        assert!(!staging.exists());
        drop(recovered);

        std::fs::remove_file(&destination).unwrap();

        let live = ManagedOutputLockReceipt {
            pid: std::process::id(),
            created_at_ms: 1_000,
            destination: destination.to_string_lossy().to_string(),
        };
        std::fs::write(&lock_path, serde_json::to_vec(&live).unwrap()).unwrap();
        assert!(
            ManagedOutputGuard::acquire_at(&destination, 10_000, Duration::from_millis(100))
                .is_err(),
            "an old lock is not stale while its owning PID is alive"
        );
    }

    #[test]
    fn publishing_receipt_reconciles_crash_window_without_duplicate_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        paths.ensure_dirs().expect("app dirs");
        let published = dir.path().join("stable_video.mkv");
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=64x64:d=0.2",
                "-c:v",
                "mpeg4",
                "-an",
                &published.to_string_lossy(),
            ],
        );
        let probe = ffmpeg::probe(&paths, &published).expect("probe fixture");
        let provider = DOWNLOAD_PROVIDER_YOUTUBE_YT_DLP;
        let url = "https://www.youtube.com/watch?v=stable-publication";
        let (identity, source_fingerprint) = managed_publication_identity(provider, url);
        let receipt = ManagedPublicationReceipt {
            schema_version: MANAGED_PUBLICATION_RECEIPT_SCHEMA_VERSION,
            identity,
            provider: provider.to_string(),
            source_fingerprint,
            source_job_id: "first-attempt".to_string(),
            path: published.to_string_lossy().to_string(),
            state: "publishing".to_string(),
            expectations: expectations_from_probe(&probe),
            created_at_ms: 1,
            updated_at_ms: 1,
        };
        write_managed_publication_receipt(&paths, &receipt).expect("publishing receipt");

        assert_eq!(
            recover_managed_publication(&paths, provider, url, None)
                .expect("recover crash window")
                .as_deref(),
            Some(published.as_path())
        );
        mark_managed_publication_imported(&paths, provider, url, &published)
            .expect("mark imported");
        assert_eq!(
            load_managed_publication_receipt(&paths, provider, url)
                .unwrap()
                .unwrap()
                .state,
            "imported"
        );
        assert!(
            recover_managed_publication(&paths, provider, "https://example.invalid/other", None)
                .unwrap()
                .is_none(),
            "another source identity must never reuse this publication"
        );
    }

    #[test]
    fn stale_lock_recovery_allows_only_one_restart_owner() {
        let dir = tempfile::tempdir().expect("tempdir");
        let destination = dir.path().join("stale-race.mkv");
        let lock_path = ManagedOutputGuard::lock_path(&destination);
        let stale = ManagedOutputLockReceipt {
            pid: u32::MAX,
            created_at_ms: 1_000,
            destination: destination.to_string_lossy().to_string(),
        };
        std::fs::write(&lock_path, serde_json::to_vec(&stale).unwrap()).unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let spawn = || {
            let barrier = Arc::clone(&barrier);
            let destination = destination.clone();
            std::thread::spawn(move || {
                barrier.wait();
                ManagedOutputGuard::acquire_at(&destination, 10_000, Duration::from_millis(100))
            })
        };
        let first = spawn();
        let second = spawn();
        barrier.wait();
        let outcomes = [first.join().unwrap(), second.join().unwrap()];
        assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    }

    #[test]
    fn crash_recovery_refuses_fresh_malformed_lock_but_reclaims_it_after_threshold() {
        let dir = tempfile::tempdir().expect("tempdir");
        let destination = dir.path().join("interrupted-lock-write.mkv");
        let lock_path = ManagedOutputGuard::lock_path(&destination);
        std::fs::write(&lock_path, b"{\"pid\":").unwrap();

        assert!(
            ManagedOutputGuard::acquire_at(&destination, 10_000, Duration::from_secs(60)).is_err(),
            "a fresh unreadable lock may still have an active writer"
        );
        let recovered = ManagedOutputGuard::acquire_at(&destination, 10_000, Duration::ZERO)
            .expect("an aged unreadable lock is a recoverable crash remnant");
        drop(recovered);
        assert!(!lock_path.exists());
    }

    #[test]
    fn atomic_no_replace_publish_allows_exactly_one_concurrent_finalizer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let destination = dir.path().join("winner.mkv");
        let first = dir.path().join("first.staging");
        let second = dir.path().join("second.staging");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let spawn = |staging: PathBuf| {
            let destination = destination.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                atomic_publish_no_replace(&staging, &destination)
            })
        };
        let first_thread = spawn(first.clone());
        let second_thread = spawn(second.clone());
        barrier.wait();
        let outcomes = [first_thread.join().unwrap(), second_thread.join().unwrap()];
        assert_eq!(
            outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
            1,
            "concurrent publish outcomes: {outcomes:?}"
        );
        assert!(destination.is_file());
        assert_eq!(
            usize::from(first.exists()) + usize::from(second.exists()),
            1
        );

        let preserved = std::fs::read(&destination).unwrap();
        let later = dir.path().join("later.staging");
        std::fs::write(&later, b"must-not-replace").unwrap();
        assert!(atomic_publish_no_replace(&later, &destination).is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), preserved);
        assert_eq!(std::fs::read(&later).unwrap(), b"must-not-replace");
    }

    #[test]
    #[cfg(windows)]
    fn atomic_no_replace_publish_supports_long_staging_and_destination_paths() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("archive-subscription".repeat(5)).join("attempt-staging".repeat(6));
        std::fs::create_dir_all(&deep).unwrap();
        let staging = deep.join("source-".repeat(12) + ".mkv");
        let destination = deep.join("output-".repeat(12) + ".mkv");
        assert!(staging.as_os_str().len() > 260);
        std::fs::write(&staging, b"verified-media").unwrap();
        atomic_publish_no_replace(&staging, &destination).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"verified-media");
        std::fs::write(&staging, b"must-not-replace").unwrap();
        assert!(atomic_publish_no_replace(&staging, &destination).is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), b"verified-media");
        assert_eq!(std::fs::read(&staging).unwrap(), b"must-not-replace");
    }

    #[test]
    fn localization_mux_fingerprint_changes_for_dub_subtitle_identity_version_and_content() {
        let baseline = MuxInputFingerprint {
            schema_version: 3,
            source_media_path: r"C:\archive\historical.mp4".to_string(),
            source_media_bytes: 100,
            source_media_modified_ns: Some(1),
            source_media_sha256: sha256_bytes_hex(b"source-v1"),
            dub_audio_sha256: sha256_bytes_hex(b"dub-v1"),
            keep_original_audio: true,
            dubbed_audio_language: "eng".to_string(),
            original_audio_language: "fra".to_string(),
            subtitles: vec![MuxSubtitleInputFingerprint {
                track_id: "track-1".to_string(),
                track_version: 1,
                kind: "translated".to_string(),
                language: "eng".to_string(),
                content_sha256: sha256_bytes_hex(b"subtitle-v1"),
            }],
        };
        for changed in [
            MuxInputFingerprint {
                dub_audio_sha256: sha256_bytes_hex(b"dub-v2"),
                ..baseline.clone()
            },
            MuxInputFingerprint {
                source_media_sha256: sha256_bytes_hex(b"source-v2"),
                ..baseline.clone()
            },
            MuxInputFingerprint {
                subtitles: vec![MuxSubtitleInputFingerprint {
                    track_id: "track-2".to_string(),
                    ..baseline.subtitles[0].clone()
                }],
                ..baseline.clone()
            },
            MuxInputFingerprint {
                subtitles: vec![MuxSubtitleInputFingerprint {
                    track_version: 2,
                    content_sha256: sha256_bytes_hex(b"subtitle-v2"),
                    ..baseline.subtitles[0].clone()
                }],
                ..baseline.clone()
            },
        ] {
            assert_ne!(baseline, changed);
        }
    }

    #[test]
    fn localization_preview_post_publication_reporting_is_best_effort() {
        let mut progress_calls = 0;
        let mut log_calls = 0;
        let (progress_error, log_error) = run_post_publication_best_effort(
            || {
                progress_calls += 1;
                Err(EngineError::InstallFailed(
                    "injected progress failure".to_string(),
                ))
            },
            || {
                log_calls += 1;
                Err(EngineError::InstallFailed(
                    "injected log failure".to_string(),
                ))
            },
        );
        assert_eq!(progress_calls, 1);
        assert_eq!(
            log_calls, 1,
            "logging still runs when progress persistence fails"
        );
        assert!(progress_error.unwrap().contains("progress failure"));
        assert!(log_error.unwrap().contains("log failure"));
    }

    #[test]
    fn localization_source_identity_hashes_whole_file_with_restored_mtime() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("source.mp4");
        std::fs::write(&source, vec![b'a'; 512 * 1024]).expect("first source");
        let original_mtime = filetime::FileTime::from_last_modification_time(
            &std::fs::metadata(&source).expect("original metadata"),
        );
        let first = full_file_identity(&source).expect("first identity");
        let mut bytes = std::fs::read(&source).expect("source bytes");
        bytes[128 * 1024 + 1] = b'b';
        std::fs::write(&source, bytes).expect("same-size in-place replacement");
        filetime::set_file_mtime(&source, original_mtime).expect("restore mtime");
        let second = full_file_identity(&source).expect("replacement identity");
        assert_eq!(first.0, second.0, "counterexample preserves file size");
        assert_eq!(first.1, second.1, "counterexample restores modified time");
        assert_ne!(
            first.2, second.2,
            "whole-file content must invalidate resume"
        );
    }

    #[test]
    fn yt_dlp_requested_subtitle_receipt_distinguishes_none_available_from_selection_miss() {
        let none_available =
            r#"VV_MEDIA_INFO:{"requested_downloads":[{"acodec":"opus"}],"requested_subtitles":{}}"#;
        let receipt = yt_dlp_managed_media_expectations(none_available, Some("auto"))
            .expect("truthful empty selection receipt");
        assert!(receipt.subtitles_requested);
        assert_eq!(
            receipt.subtitle_selection_state,
            "no_selected_subtitle_available"
        );
        assert!(receipt.validation.subtitle_tracks.is_empty());

        let missing_state = r#"VV_MEDIA_INFO:{"requested_downloads":[{"acodec":"opus"}]}"#;
        let error = yt_dlp_managed_media_expectations(missing_state, Some("auto"))
            .expect_err("missing selection state must not succeed");
        assert!(error
            .to_string()
            .contains("did not state the requested subtitle selection result"));
    }

    #[test]
    fn exact_stream_metadata_validation_consumes_distinct_tracks() {
        let expected = vec![
            StreamExpectation {
                language: Some("en".to_string()),
                title: Some("English".to_string()),
            },
            StreamExpectation {
                language: Some("en".to_string()),
                title: Some("English SDH".to_string()),
            },
        ];
        let one_track = vec![StreamExpectation {
            language: Some("eng".to_string()),
            title: Some("English".to_string()),
        }];
        assert!(validate_stream_expectations(
            "subtitle",
            &expected,
            &one_track,
            Path::new("managed.mkv")
        )
        .is_err());
    }

    #[test]
    fn yt_dlp_failure_hint_explains_rejected_saved_youtube_cookies() {
        let hint = yt_dlp_failure_hint(
            "https://www.youtube.com/watch?v=Y1I5KHIMaEo",
            "ERROR: [youtube] Y1I5KHIMaEo: Sign in to confirm you're not a bot",
            false,
            true,
            true,
        )
        .expect("hint");

        assert!(hint.contains("saved YouTube cookies were supplied"));
        assert!(hint.contains("rejected them"));
    }

    #[test]
    fn build_youtube_auth_preflight_args_uses_metadata_only_cookie_probe() {
        let args = build_youtube_auth_preflight_args(
            "https://www.youtube.com/watch?v=Y1I5KHIMaEo",
            "C:\\temp\\cookies.txt",
        );

        assert!(args.iter().any(|value| value == "--skip-download"));
        assert!(args.windows(2).any(|pair| pair == ["--print", "title"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--cookies", "C:\\temp\\cookies.txt"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["--socket-timeout", "30"]));
        assert!(args
            .iter()
            .any(|value| value == "https://www.youtube.com/watch?v=Y1I5KHIMaEo"));
    }

    #[test]
    fn build_youtube_browser_auth_preflight_never_adds_guest_fallback() {
        let args = build_youtube_browser_auth_preflight_args(
            "https://www.youtube.com/watch?v=Y1I5KHIMaEo",
            "firefox",
        );

        assert!(args
            .windows(2)
            .any(|pair| pair == ["--cookies-from-browser", "firefox"]));
        assert!(!args.iter().any(|value| value == "--cookies"));
        assert!(args.iter().any(|value| value == "--skip-download"));
    }

    #[test]
    fn extract_instagram_item_media_urls_supports_photo_posts() {
        let item = serde_json::json!({
            "media_type": 1,
            "image_versions2": {
                "candidates": [
                    {"url": "https://cdn.example.com/img_small.jpg", "width": 320, "height": 320},
                    {"url": "https://cdn.example.com/img_large.jpg", "width": 1080, "height": 1080}
                ]
            }
        });
        let out = extract_instagram_item_media_urls(&item);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0], "https://cdn.example.com/img_large.jpg");
    }

    #[test]
    fn extract_instagram_item_media_urls_supports_carousel_posts() {
        let item = serde_json::json!({
            "media_type": 8,
            "carousel_media": [
                {
                    "media_type": 1,
                    "image_versions2": {
                        "candidates": [
                            {"url": "https://cdn.example.com/car_a.jpg", "width": 800, "height": 600}
                        ]
                    }
                },
                {
                    "media_type": 2,
                    "video_versions": [
                        {"url": "https://cdn.example.com/car_b.mp4", "width": 720, "height": 1280}
                    ]
                }
            ]
        });
        let out = extract_instagram_item_media_urls(&item);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], "https://cdn.example.com/car_a.jpg");
        assert_eq!(out[1], "https://cdn.example.com/car_b.mp4");
    }

    #[test]
    fn instagram_shortcode_to_media_id_decodes_known_value() {
        let media_id = instagram_shortcode_to_media_id("Cx4Qd9vIBTh").expect("decode");
        assert_eq!(media_id, "3204383562771993825");
    }

    #[test]
    fn instagram_shortcode_from_url_extracts_post_codes() {
        let code = instagram_shortcode_from_url(
            "https://www.instagram.com/p/Cx4Qd9vIBTh/?utm_source=test",
        )
        .expect("code");
        assert_eq!(code, "Cx4Qd9vIBTh");
    }

    #[test]
    fn yt_dlp_progress_parser_accepts_template_lines_and_clamps_values() {
        assert_eq!(
            yt_dlp_progress_fraction("VV_PROGRESS: 42.5%\n"),
            Some(0.425)
        );
        assert_eq!(
            yt_dlp_progress_fraction("prefix VV_PROGRESS:100%"),
            Some(1.0)
        );
        assert_eq!(yt_dlp_progress_fraction("VV_PROGRESS:120%"), Some(1.0));
        assert_eq!(yt_dlp_progress_fraction("[download] 20%"), None);
    }


    #[test]
    fn completed_worker_handle_registry_is_periodically_reaped_and_bounded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("worker-reap"));
        paths.ensure_dirs().expect("paths");
        let handles = (0..512).map(|_| thread::spawn(|| {})).collect::<Vec<_>>();
        let registry = Arc::new(Mutex::new(handles));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let all_finished = registry
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .all(thread::JoinHandle::is_finished);
            if all_finished {
                break;
            }
            assert!(Instant::now() < deadline, "fixture workers did not finish");
            thread::yield_now();
        }
        assert_eq!(reap_finished_worker_handles(&paths, &registry), 0);
        assert!(registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty());
    }

    // WP-0322 B1 tests.

    #[test]
    fn app_busy_classifier_matches_known_transient_errors_only() {
        assert!(is_app_busy_error("database runtime error: maintenance_unavailable"));
        assert!(is_app_busy_error("database runtime error: maintenance_backlog_limit"));
        assert!(is_app_busy_error(
            "database runtime error: writer_admission_timeout"
        ));
        assert!(is_app_busy_error(
            "database runtime error: read_admission_timeout"
        ));
        assert!(is_app_busy_error("database is locked"));
        assert!(is_app_busy_error(
            "some wrapper: database is locked (code 5)"
        ));
        assert!(!is_app_busy_error("yt-dlp: video unavailable"));
        assert!(!is_app_busy_error(
            "HTTP Error 429: Too Many Requests"
        ));
        assert!(!is_app_busy_error("playlist does not exist"));
    }

    #[test]
    fn destination_unreachable_classifier_matches_only_the_slow_storage_error() {
        let slow = format!(
            "model/tool install failed: {}: Z:\\Video (the NAS or drive did not answer within 3 s)",
            root_rebind::DESTINATION_NOT_RESPONDING
        );
        assert!(is_destination_unreachable_error(&slow));
        assert!(!is_app_busy_error(&slow));
        assert!(!is_destination_unreachable_error(
            "model/tool install failed: verified root alias target is currently unavailable: Z:\\Video"
        ));
        assert!(!is_destination_unreachable_error("download folder not found: Z:\\Video"));
    }

    #[test]
    fn wp0343_direct_media_retry_does_not_treat_provider_output_as_destination_failure() {
        let provider_error = format!("model/tool install failed: managed_yt_dlp failed: {}: provider message",
            root_rebind::DESTINATION_NOT_RESPONDING);
        assert!(!is_destination_unreachable_error(&provider_error));
    }

    // WP-0322 B2 tests: `plan_audio_language_retag` decision function.

    fn expectation(language: Option<&str>, title: Option<&str>) -> StreamExpectation {
        StreamExpectation {
            language: language.map(str::to_string),
            title: title.map(str::to_string),
        }
    }

    #[test]
    fn managed_mkv_und_probe_projection_keeps_known_languages_and_titles_strict() {
        let output = Path::new("owned_fixture.mkv");
        let actual = vec![expectation(None, Some("Original audio"))];
        let expected = vec![expectation(Some("und"), Some("Original audio"))];
        validate_stream_expectations("audio", &expected, &actual, output).unwrap();
        assert!(plan_audio_language_retag(&expected, &actual).is_none());
        let mixed_expected = vec![
            expectation(Some("und"), Some("Original audio")),
            expectation(Some("kor"), Some("Korean dub")),
        ];
        let mixed_actual = vec![
            expectation(None, Some("Original audio")),
            expectation(None, Some("Korean dub")),
        ];
        let plan = plan_audio_language_retag(&mixed_expected, &mixed_actual).unwrap();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].stream_index, 1);
        assert_eq!(plan[0].language, "kor");
        assert!(validate_stream_expectations(
            "audio",
            &[expected[0].clone(), expected[0].clone()],
            &actual,
            output,
        )
        .is_err(), "one stream cannot satisfy two und expectations");
        for language in ["eng", "kor"] {
            assert!(validate_stream_expectations(
                "audio",
                &[expectation(Some(language), Some("Original audio"))],
                &actual,
                output,
            )
            .is_err());
        }
        assert!(validate_stream_expectations(
            "audio",
            &expected,
            &[expectation(Some("eng"), Some("Original audio"))],
            output,
        )
        .is_err());
        assert!(validate_stream_expectations(
            "audio",
            &expected,
            &[expectation(None, Some("Wrong title"))],
            output,
        )
        .is_err());
        assert!(validate_stream_expectations("audio", &expected, &[], output).is_err());
    }

    #[test]
    fn managed_mkv_und_real_roundtrip_preserves_audio_and_subtitle_requirements() {
        let dir = tempfile::tempdir().expect("tempdir");
        let paths = AppPaths::new(dir.path().join("app"));
        let output = dir.path().join("dub_and_original.mkv");
        let subtitles = dir.path().join("english.srt");
        std::fs::write(&subtitles, "1\n00:00:00,000 --> 00:00:00,200\nfixture\n")
            .expect("subtitle fixture");
        let output_text = output.to_string_lossy().to_string();
        let subtitle_text = subtitles.to_string_lossy().to_string();
        run_fixture_ffmpeg(
            &paths,
            &[
                "-f", "lavfi", "-i", "color=c=black:s=64x64:d=0.2",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=0.2",
                "-i", &subtitle_text,
                "-map", "0:v", "-map", "1:a", "-map", "1:a", "-map", "2:s",
                "-c:v", "mpeg4", "-c:a", "aac", "-c:s", "srt",
                "-metadata:s:a:0", "language=eng",
                "-metadata:s:a:0", "title=English (AI dub - cloned voice)",
                "-metadata:s:a:1", "language=und",
                "-metadata:s:a:1", "title=Original audio",
                "-metadata:s:s:0", "language=eng",
                "-metadata:s:s:0", "title=English",
                &output_text,
            ],
        );
        let expectations = ManagedMkvExpectations {
            min_audio_streams: 2,
            audio_tracks: vec![
                expectation(Some("eng"), Some("English (AI dub - cloned voice)")),
                expectation(Some("und"), Some("Original audio")),
            ],
            subtitle_tracks: vec![expectation(Some("eng"), Some("English"))],
        };
        let before = ffmpeg::probe(&paths, &output).expect("real FFmpeg probe");
        assert_eq!(before.audio_streams.len(), 2);
        assert_eq!(before.audio_streams[1].language, None, "FFmpeg omits und");
        assert_eq!(before.audio_streams[1].title.as_deref(), Some("Original audio"));
        let bytes_before = std::fs::read(&output).unwrap();
        validate_managed_mkv_output(&paths, &output, &expectations).expect("valid managed MKV");
        assert_eq!(std::fs::read(&output).unwrap(), bytes_before, "no futile retag remux");
        let mut wrong_title = expectations.clone();
        wrong_title.audio_tracks[1].title = Some("Wrong title".into());
        assert!(validate_managed_mkv_output(&paths, &output, &wrong_title).is_err());
        let mut missing_audio = expectations.clone();
        missing_audio.min_audio_streams = 3;
        assert!(validate_managed_mkv_output(&paths, &output, &missing_audio).is_err());
        let mut wrong_subtitle = expectations.clone();
        wrong_subtitle.subtitle_tracks[0].language = Some("kor".into());
        assert!(validate_managed_mkv_output(&paths, &output, &wrong_subtitle).is_err());
        let mut missing_subtitle = expectations;
        missing_subtitle.subtitle_tracks.push(expectation(Some("eng"), Some("Second")));
        assert!(validate_managed_mkv_output(&paths, &output, &missing_subtitle).is_err());
    }

    #[test]
    fn retag_plan_fixes_missing_language_when_title_matches() {
        let expected = vec![expectation(Some("ko"), None)];
        let actual = vec![expectation(None, None)];
        let plan = plan_audio_language_retag(&expected, &actual).expect("should be retaggable");
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].stream_index, 0);
        assert_eq!(plan[0].language, "ko");
    }

    #[test]
    fn retag_plan_none_when_already_matches() {
        let expected = vec![expectation(Some("ko"), None)];
        let actual = vec![expectation(Some("ko"), None)];
        assert!(plan_audio_language_retag(&expected, &actual).is_none());
    }

    #[test]
    fn retag_plan_none_when_language_present_but_wrong() {
        // Observed has *a* language, just not the expected one: this is a real mismatch, not a
        // missing-tag case, so it must not be silently retagged over.
        let expected = vec![expectation(Some("ko"), None)];
        let actual = vec![expectation(Some("en"), None)];
        assert!(plan_audio_language_retag(&expected, &actual).is_none());
    }

    #[test]
    fn retag_plan_none_when_title_also_mismatches() {
        let expected = vec![expectation(Some("ko"), Some("Korean dub"))];
        let actual = vec![expectation(None, Some("Something else"))];
        assert!(plan_audio_language_retag(&expected, &actual).is_none());
    }

    #[test]
    fn retag_plan_none_when_track_counts_differ() {
        let expected = vec![
            expectation(Some("ko"), None),
            expectation(Some("en"), None),
        ];
        let actual = vec![expectation(None, None)];
        assert!(plan_audio_language_retag(&expected, &actual).is_none());
    }

    #[test]
    fn retag_plan_handles_multiple_tracks_independently() {
        let expected = vec![
            expectation(Some("ko"), None),
            expectation(Some("en"), None),
        ];
        let actual = vec![expectation(Some("en"), None), expectation(None, None)];
        let plan = plan_audio_language_retag(&expected, &actual).expect("retaggable");
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].stream_index, 1);
        assert_eq!(plan[0].language, "ko");
    }
}

