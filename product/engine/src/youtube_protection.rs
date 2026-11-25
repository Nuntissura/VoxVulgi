use crate::paths::AppPaths;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

pub const PROVIDER_YOUTUBE: &str = "youtube";
pub const OPERATION_DOWNLOAD: &str = "download";
pub const OPERATION_ENUMERATION: &str = "enumeration";
pub const ANONYMOUS_AUTH_FINGERPRINT: &str = "anonymous";

/// WP-0321 S4: a single durable policy-state row (keyed by `operation=POLICY_STATE_OPERATION`) is
/// shared between download and enumeration outcomes for the same (provider, auth_fingerprint,
/// runtime_epoch) identity — one YouTube block pauses both. Raw evidence (`downloader_outcome`)
/// and rollups still keep the caller's own `operation` for per-surface history/diagnostics.
pub const POLICY_STATE_OPERATION: &str = OPERATION_DOWNLOAD;

pub(crate) const COOLDOWN_META_KEY: &str = "youtube_cooldown_v1";

/// WP-0321 S4: replaces the five-tier tuning/ladder model. A YouTube block enters cooldown for
/// `base_wait_secs`; each further failed controlled canary doubles the wait, capped at
/// `max_wait_secs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct YoutubeCooldownSettings {
    pub base_wait_secs: u64,
    pub max_wait_secs: u64,
}

impl Default for YoutubeCooldownSettings {
    fn default() -> Self {
        Self {
            base_wait_secs: 3_600,
            max_wait_secs: 21_600,
        }
    }
}

impl YoutubeCooldownSettings {
    pub(crate) fn normalized(mut self) -> Self {
        self.base_wait_secs = self.base_wait_secs.clamp(600, 86_400);
        self.max_wait_secs = self
            .max_wait_secs
            .clamp(self.base_wait_secs, 1_209_600);
        self
    }

    pub(crate) fn base_wait_ms(&self) -> i64 {
        self.base_wait_secs.saturating_mul(1_000).min(i64::MAX as u64) as i64
    }

    pub(crate) fn max_wait_ms(&self) -> i64 {
        self.max_wait_secs.saturating_mul(1_000).min(i64::MAX as u64) as i64
    }

}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloaderOutcomeClass {
    RateLimited,
    PoTokenOrClientCapability,
    AuthenticationRequiredOrInvalid,
    ContentUnavailableOrPrivate,
    NetworkTransient,
    StorageOrLocalTool,
    Success,
    Unknown,
}

impl DownloaderOutcomeClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RateLimited => "rate_limited",
            Self::PoTokenOrClientCapability => "po_token_or_client_capability",
            Self::AuthenticationRequiredOrInvalid => "authentication_required_or_invalid",
            Self::ContentUnavailableOrPrivate => "content_unavailable_or_private",
            Self::NetworkTransient => "network_transient",
            Self::StorageOrLocalTool => "storage_or_local_tool",
            Self::Success => "success",
            Self::Unknown => "unknown",
        }
    }
}

/// WP-0321 S4: the five-mode ladder (normal/cautious/conservative/cooldown/hold) collapsed to two
/// live modes. `Legacy` is a deserialization-only landing spot for old persisted JSON/DB rows that
/// still say "cautious"/"conservative"/"hold" and must never be produced going forward; readers
/// treat it as `Normal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloaderPolicyMode {
    Normal,
    Cooldown,
    #[serde(other)]
    Legacy,
}

impl DownloaderPolicyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Cooldown => "cooldown",
            // Never produced; a defensive projection for a value that should not exist.
            Self::Legacy => "normal",
        }
    }

    fn normalized(self) -> Self {
        match self {
            Self::Legacy => Self::Normal,
            other => other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloaderBaselinePolicy {
    pub concurrent_fragments: u32,
    pub sleep_interval_secs: u32,
    /// WP-0321 S4: additional random jitter added on top of `sleep_interval_secs`. Defaulted so a
    /// baseline serialized before this field existed still loads.
    #[serde(default)]
    pub sleep_jitter_secs: u32,
    pub sleep_requests_secs: u32,
    pub update_tranche_size: u32,
    pub limit_rate: Option<String>,
    pub throttled_rate: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloaderEffectivePolicy {
    pub mode: DownloaderPolicyMode,
    pub concurrent_fragments: u32,
    pub sleep_interval_secs: u32,
    #[serde(default)]
    pub sleep_jitter_secs: u32,
    pub max_sleep_interval_secs: u32,
    pub sleep_requests_secs: u32,
    pub aggregate_start_interval_secs: u32,
    pub update_tranche_size: u32,
    pub limit_rate: Option<String>,
    pub throttled_rate: Option<String>,
    pub eligible: bool,
    pub canary_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderPolicySnapshot {
    pub provider: String,
    pub operation: String,
    pub auth_fingerprint: String,
    pub runtime_epoch: String,
    pub mode: DownloaderPolicyMode,
    /// Retained for schema/API stability; the corroboration mechanism that used to write this is
    /// removed. Always 0.
    pub corroboration_count: u32,
    /// Retained for schema/API stability; the sustained-recovery ladder that used to write this is
    /// removed. Always 0.
    pub success_streak: u32,
    pub entered_at_ms: i64,
    pub last_evidence_at_ms: Option<i64>,
    pub next_eligible_probe_at_ms: Option<i64>,
    /// WP-0320/S4: consecutive failed cooldown canaries since the current cooldown cycle began (or
    /// since the last `controlled_canary_success` / `return_to_baseline`). Drives the escalating
    /// retry wait; `mode != cooldown` implies this is stale/irrelevant.
    pub cooldown_failed_probe_count: u32,
    pub version: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderOutcomeSummary {
    pub id: String,
    pub target_fingerprint: String,
    pub occurred_at_ms: i64,
    pub outcome_class: String,
    pub error_signature: Option<String>,
    pub incident_id: Option<String>,
    pub duration_ms: Option<i64>,
    pub baseline_policy: DownloaderBaselinePolicy,
    pub effective_policy: DownloaderEffectivePolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderTransitionSummary {
    pub id: String,
    pub before_mode: String,
    pub after_mode: String,
    pub reason: String,
    pub evidence_ids: Vec<String>,
    pub evidence_snapshot: Vec<DownloaderTransitionEvidenceSnapshot>,
    pub occurred_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderTransitionEvidenceSnapshot {
    pub id: String,
    pub target_fingerprint: String,
    pub occurred_at_ms: i64,
    pub outcome_class: String,
    pub auth_fingerprint: String,
    pub runtime_epoch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderPolicyHistory {
    pub outcomes: Vec<DownloaderOutcomeSummary>,
    pub transitions: Vec<DownloaderTransitionSummary>,
    pub raw_total: u64,
    pub transition_total: u64,
    pub rollup_event_total: u64,
    pub unknown_total: u64,
    pub class_totals: Vec<DownloaderOutcomeClassTotal>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderOutcomeClassTotal {
    pub outcome_class: String,
    pub event_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderPolicyReplayReceipt {
    pub events_replayed: usize,
    pub unknown_events: usize,
    pub final_mode: DownloaderPolicyMode,
    pub mode_path: Vec<DownloaderPolicyMode>,
    pub mode_path_truncated: bool,
    pub transitions_replayed: u64,
    pub complete: bool,
    pub truncated: bool,
    pub retained_raw_total: u64,
    pub durable_rollup_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderHistoryCursor {
    pub occurred_at_ms: i64,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderOutcomePage {
    pub outcomes: Vec<DownloaderOutcomeSummary>,
    pub next_cursor: Option<DownloaderHistoryCursor>,
    pub has_more: bool,
    pub raw_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderTransitionPage {
    pub transitions: Vec<DownloaderTransitionSummary>,
    pub next_cursor: Option<DownloaderHistoryCursor>,
    pub has_more: bool,
    pub transition_total: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderRetentionReceipt {
    pub deleted: u64,
    pub has_more: bool,
    pub cutoff_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderRetentionDrainReceipt {
    pub batches: usize,
    pub deleted: u64,
    pub complete: bool,
    pub has_more: bool,
    pub cutoff_ms: i64,
    pub elapsed_ms: u64,
    pub budget_exhausted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DownloaderRetentionContinuation {
    pub pending: bool,
    pub consecutive_failures: u32,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderHistoryResetReceipt {
    pub reset_id: String,
    pub complete: bool,
    pub has_more: bool,
    pub outcomes_deleted: u64,
    pub transitions_deleted: u64,
    pub rollups_deleted: u64,
    pub states_deleted: u64,
    pub leases_deleted: u64,
}

#[derive(Debug, Clone)]
pub struct RecordDownloaderOutcome<'a> {
    pub provider: &'a str,
    pub operation: &'a str,
    pub canonical_target: &'a str,
    pub auth_fingerprint: &'a str,
    pub runtime_epoch: &'a str,
    pub baseline: &'a DownloaderBaselinePolicy,
    pub effective: &'a DownloaderEffectivePolicy,
    pub outcome: DownloaderOutcomeClass,
    pub error_text: Option<&'a str>,
    pub incident_id: Option<&'a str>,
    pub lease_owner_job_id: Option<&'a str>,
    pub duration_ms: Option<i64>,
    pub occurred_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderRuntimeCapabilities {
    pub epoch: String,
    pub yt_dlp_available: bool,
    pub yt_dlp_version: Option<String>,
    pub yt_dlp_sha256_hex: Option<String>,
    pub node_version: Option<String>,
    pub npm_version: Option<String>,
    pub node_exe_sha256_hex: Option<String>,
    pub npm_cmd_sha256_hex: Option<String>,
    pub provider_version: String,
    pub provider_installed: bool,
    pub provider_running: bool,
    pub provider_healthy: bool,
    pub provider_plugin_sha256_hex: Option<String>,
    pub provider_server_sha256_hex: Option<String>,
    pub provider_lock_sha256_hex: Option<String>,
    pub provider_node_modules_sha256_hex: Option<String>,
    pub provider_node_modules_verified_at_ms: Option<i64>,
    pub provider_node_modules_integrity_verifying: bool,
    pub provider_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderRuntimeIdentity {
    pub epoch: String,
    pub yt_dlp_available: bool,
    pub yt_dlp_version: Option<String>,
    pub yt_dlp_sha256_hex: Option<String>,
    pub node_version: Option<String>,
    pub npm_version: Option<String>,
    pub node_exe_sha256_hex: Option<String>,
    pub npm_cmd_sha256_hex: Option<String>,
    pub provider_version: String,
    pub provider_installed: bool,
    pub provider_plugin_sha256_hex: Option<String>,
    pub provider_server_sha256_hex: Option<String>,
    pub provider_lock_sha256_hex: Option<String>,
    pub provider_node_modules_sha256_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CapabilityFileStamp {
    path: PathBuf,
    len: Option<u64>,
    modified_ns: Option<u128>,
}

fn capability_file_stamp(path: PathBuf) -> CapabilityFileStamp {
    let metadata = std::fs::metadata(&path).ok();
    CapabilityFileStamp {
        path,
        len: metadata.as_ref().map(std::fs::Metadata::len),
        modified_ns: metadata
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos()),
    }
}

fn capability_file_stamps(paths: &AppPaths) -> Vec<CapabilityFileStamp> {
    let mut stamps = crate::download_engines::engine_identity_stamp_paths(paths)
        .into_iter()
        .map(capability_file_stamp)
        .collect::<Vec<_>>();
    stamps.extend([
        capability_file_stamp(paths.node_exe()),
        capability_file_stamp(paths.youtube_po_provider_entrypoint()),
        capability_file_stamp(
            paths
                .youtube_po_provider_server_dir()
                .join("package-lock.json"),
        ),
        capability_file_stamp(paths.youtube_po_provider_server_dir().join("package.json")),
        capability_file_stamp(
            paths
                .youtube_po_provider_server_dir()
                .join(".production_audit_zero"),
        ),
        capability_file_stamp(
            paths
                .youtube_po_provider_server_dir()
                .join(".node_modules_integrity.json"),
        ),
        capability_file_stamp(
            paths
                .youtube_po_provider_plugin_dir()
                .join(".plugin_archive_sha256"),
        ),
    ]);
    stamps
}

#[derive(Debug, Clone)]
struct CachedRuntimeIdentity {
    stamps: Vec<CapabilityFileStamp>,
    verified_at: std::time::Instant,
    epoch: String,
    yt_dlp_available: bool,
    yt_dlp_version: Option<String>,
    yt_dlp_sha256_hex: Option<String>,
    node_version: Option<String>,
    npm_version: Option<String>,
    node_exe_sha256_hex: Option<String>,
    npm_cmd_sha256_hex: Option<String>,
    provider_version: String,
    provider_installed: bool,
    provider_plugin_sha256_hex: Option<String>,
    provider_server_sha256_hex: Option<String>,
    provider_lock_sha256_hex: Option<String>,
    provider_node_modules_sha256_hex: Option<String>,
    provider_node_modules_verified_at_ms: Option<i64>,
    provider_node_modules_integrity_verifying: bool,
    provider_error: Option<String>,
}

fn runtime_identity_cache() -> &'static Mutex<HashMap<PathBuf, CachedRuntimeIdentity>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedRuntimeIdentity>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn immutable_runtime_epoch_payload(
    yt_dlp_available: bool,
    yt_dlp_version: Option<&str>,
    yt_dlp_sha256_hex: Option<&str>,
    node_version: Option<&str>,
    npm_version: Option<&str>,
    node_exe_sha256_hex: Option<&str>,
    npm_cmd_sha256_hex: Option<&str>,
    provider_version: &str,
    provider_installed: bool,
    provider_plugin_sha256_hex: Option<&str>,
    provider_server_sha256_hex: Option<&str>,
    provider_lock_sha256_hex: Option<&str>,
    provider_node_modules_sha256_hex: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "yt_dlp_available": yt_dlp_available,
        "yt_dlp_version": yt_dlp_version,
        "yt_dlp_sha256_hex": yt_dlp_sha256_hex,
        "node_version": node_version,
        "npm_version": npm_version,
        "node_exe_sha256_hex": node_exe_sha256_hex,
        "npm_cmd_sha256_hex": npm_cmd_sha256_hex,
        "provider_version": provider_version,
        "provider_installed": provider_installed,
        "provider_plugin_sha256_hex": provider_plugin_sha256_hex,
        "provider_server_sha256_hex": provider_server_sha256_hex,
        "provider_lock_sha256_hex": provider_lock_sha256_hex,
        "provider_node_modules_sha256_hex": provider_node_modules_sha256_hex,
    })
}

fn verified_bundled_ytdlp_identity(
    status: &crate::tools::YtDlpToolsStatus,
    bundled_sha256_hex: Option<String>,
    bundled_bytes: Option<u64>,
) -> (bool, Option<String>, Option<String>) {
    let pin = &crate::pinned_dependency_manifest::manifest().yt_dlp_windows;
    let verified = status.available
        && status.bundled_installed
        && status.ytdlp_path == status.bundled_path
        && status.ytdlp_version.as_deref() == Some(pin.version.as_str())
        && bundled_bytes == Some(pin.file_bytes)
        && bundled_sha256_hex
            .as_deref()
            .is_some_and(|actual| actual.eq_ignore_ascii_case(&pin.sha256_hex));
    if verified {
        (true, Some(pin.version.clone()), bundled_sha256_hex)
    } else {
        (false, None, None)
    }
}

fn load_runtime_identity(paths: &AppPaths) -> CachedRuntimeIdentity {
    let stamps = capability_file_stamps(paths);
    let key = paths.base_dir.clone();
    if let Some(cached) = runtime_identity_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&key)
        .filter(|cached| {
            cached.stamps == stamps
                && cached.verified_at.elapsed() < std::time::Duration::from_secs(5)
        })
        .cloned()
    {
        return cached;
    }

    #[cfg(test)]
    {
        let mut misses = runtime_identity_cache_misses()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *misses.entry(key.clone()).or_insert(0) += 1;
    }

    let download_engine = crate::download_engines::engine_status(paths);
    let (yt_dlp_available, yt_dlp_version, yt_dlp_sha256_hex) = if download_engine.verified {
        (true, download_engine.version, download_engine.sha256_hex)
    } else {
        (false, None, None)
    };
    let provider = crate::tools::youtube_po_provider_install_status(paths);
    let epoch_payload = immutable_runtime_epoch_payload(
        yt_dlp_available,
        yt_dlp_version.as_deref(),
        yt_dlp_sha256_hex.as_deref(),
        provider.node_version.as_deref(),
        provider.npm_version.as_deref(),
        provider.node_exe_sha256_hex.as_deref(),
        provider.npm_cmd_sha256_hex.as_deref(),
        &provider.provider_version,
        provider.installed,
        provider.plugin_tree_sha256_hex.as_deref(),
        provider.server_entrypoint_sha256_hex.as_deref(),
        provider.derived_lock_sha256_hex.as_deref(),
        provider.node_modules_tree_sha256_hex.as_deref(),
    );
    let identity = CachedRuntimeIdentity {
        stamps,
        verified_at: std::time::Instant::now(),
        epoch: fingerprint(&serde_json::to_string(&epoch_payload).unwrap_or_default()),
        yt_dlp_available,
        yt_dlp_version,
        yt_dlp_sha256_hex,
        node_version: provider.node_version,
        npm_version: provider.npm_version,
        node_exe_sha256_hex: provider.node_exe_sha256_hex,
        npm_cmd_sha256_hex: provider.npm_cmd_sha256_hex,
        provider_version: provider.provider_version,
        provider_installed: provider.installed,
        provider_plugin_sha256_hex: provider.plugin_tree_sha256_hex,
        provider_server_sha256_hex: provider.server_entrypoint_sha256_hex,
        provider_lock_sha256_hex: provider.derived_lock_sha256_hex,
        provider_node_modules_sha256_hex: provider.node_modules_tree_sha256_hex,
        provider_node_modules_verified_at_ms: provider.node_modules_verified_at_ms,
        provider_node_modules_integrity_verifying: provider.node_modules_integrity_verifying,
        provider_error: provider.readiness_error,
    };
    runtime_identity_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, identity.clone());
    identity
}

#[cfg(test)]
fn runtime_identity_cache_misses() -> &'static Mutex<HashMap<PathBuf, usize>> {
    static MISSES: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
    MISSES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn runtime_capabilities(paths: &AppPaths) -> DownloaderRuntimeCapabilities {
    let identity = load_runtime_identity(paths);
    let provider_runtime = crate::tools::youtube_po_provider_runtime_status(paths);
    DownloaderRuntimeCapabilities {
        epoch: identity.epoch,
        yt_dlp_available: identity.yt_dlp_available,
        yt_dlp_version: identity.yt_dlp_version,
        yt_dlp_sha256_hex: identity.yt_dlp_sha256_hex,
        node_version: identity.node_version,
        npm_version: identity.npm_version,
        node_exe_sha256_hex: identity.node_exe_sha256_hex,
        npm_cmd_sha256_hex: identity.npm_cmd_sha256_hex,
        provider_version: identity.provider_version,
        provider_installed: identity.provider_installed,
        provider_running: provider_runtime.running,
        provider_healthy: provider_runtime.healthy,
        provider_plugin_sha256_hex: identity.provider_plugin_sha256_hex,
        provider_server_sha256_hex: identity.provider_server_sha256_hex,
        provider_lock_sha256_hex: identity.provider_lock_sha256_hex,
        provider_node_modules_sha256_hex: identity.provider_node_modules_sha256_hex,
        provider_node_modules_verified_at_ms: identity.provider_node_modules_verified_at_ms,
        provider_node_modules_integrity_verifying: identity
            .provider_node_modules_integrity_verifying,
        provider_error: provider_runtime.error.or(identity.provider_error),
    }
}

pub fn runtime_epoch_for_paths(paths: &AppPaths) -> String {
    load_runtime_identity(paths).epoch
}

pub fn runtime_identity_for_paths(paths: &AppPaths) -> DownloaderRuntimeIdentity {
    let identity = load_runtime_identity(paths);
    DownloaderRuntimeIdentity {
        epoch: identity.epoch,
        yt_dlp_available: identity.yt_dlp_available,
        yt_dlp_version: identity.yt_dlp_version,
        yt_dlp_sha256_hex: identity.yt_dlp_sha256_hex,
        node_version: identity.node_version,
        npm_version: identity.npm_version,
        node_exe_sha256_hex: identity.node_exe_sha256_hex,
        npm_cmd_sha256_hex: identity.npm_cmd_sha256_hex,
        provider_version: identity.provider_version,
        provider_installed: identity.provider_installed,
        provider_plugin_sha256_hex: identity.provider_plugin_sha256_hex,
        provider_server_sha256_hex: identity.provider_server_sha256_hex,
        provider_lock_sha256_hex: identity.provider_lock_sha256_hex,
        provider_node_modules_sha256_hex: identity.provider_node_modules_sha256_hex,
    }
}

pub fn runtime_epoch() -> String {
    let manifest = crate::pinned_dependency_manifest::manifest();
    format!(
        "yt-dlp:{}|deno:{}|po-provider:none",
        manifest.yt_dlp_windows.version, manifest.deno_windows.version
    )
}

pub fn classify_youtube_outcome(error_text: Option<&str>) -> DownloaderOutcomeClass {
    classify_youtube_outcome_with_cookie_rejection(error_text, false)
}

/// WP-0321 S4: `is_saved_cookie_rejection` should be computed the same way jobs.rs's
/// `is_youtube_saved_cookie_rejection(url, message)` decides it (the target URL is a YouTube URL
/// and the bot-check message names a supplied/rejected cookie identity) — the identity itself is
/// rejected, which is an auth problem, not a pacing problem, and must not enter cooldown. Any
/// other "Sign in to confirm you're not a bot" occurrence (including anonymous/no-cookie
/// requests) is the anti-bot pacing block itself (operator direction 2026-09-23: "even if the
/// passive gets blocked, it should reattempt after a cooldown"), so it is classified as a
/// rate-limit block to drive the same cooldown machinery as an HTTP 429.
pub fn classify_youtube_outcome_with_cookie_rejection(
    error_text: Option<&str>,
    is_saved_cookie_rejection: bool,
) -> DownloaderOutcomeClass {
    let Some(raw) = error_text else {
        return DownloaderOutcomeClass::Success;
    };
    let lower = raw.to_ascii_lowercase();
    if lower.contains("po token")
        || lower.contains("potoken")
        || lower.contains("player client") && lower.contains("required")
    {
        return DownloaderOutcomeClass::PoTokenOrClientCapability;
    }
    if lower.contains("sign in to confirm") && lower.contains("not a bot") {
        return if is_saved_cookie_rejection {
            DownloaderOutcomeClass::AuthenticationRequiredOrInvalid
        } else {
            DownloaderOutcomeClass::RateLimited
        };
    }
    if lower.contains("sign in to confirm")
        || lower.contains("login required")
        || lower.contains("cookies") && lower.contains("rejected")
    {
        return DownloaderOutcomeClass::AuthenticationRequiredOrInvalid;
    }
    if lower.contains("private video")
        || lower.contains("video unavailable")
        || lower.contains("copyright")
        || lower.contains("members-only")
        || lower.contains("content isn't available")
    {
        return DownloaderOutcomeClass::ContentUnavailableOrPrivate;
    }
    if lower.contains("timed out")
        || lower.contains("connection reset")
        || lower.contains("temporary failure")
        || lower.contains("dns")
    {
        return DownloaderOutcomeClass::NetworkTransient;
    }
    if lower.contains("no space left")
        || lower.contains("access is denied")
        || lower.contains("permission denied")
        || lower.contains("ffmpeg")
        || lower.contains("ffprobe")
        || ["yt-dlp not found", "yt-dlp was not found", "yt-dlp executable"].iter().any(|text| lower.contains(text))
    {
        return DownloaderOutcomeClass::StorageOrLocalTool;
    }
    // Only explicit remote HTTP throttling signatures train pacing. Generic mentions such as a
    // local "rate limit setting" are intentionally unknown and cannot reduce throughput.
    if lower.contains("http error 429")
        || lower.contains("http status 429")
        || lower.contains("status code: 429")
        || lower.contains("status code 429")
        || lower.contains("too many requests")
            && (lower.contains("[youtube]")
                || lower.contains("http error")
                || lower.contains("server returned"))
    {
        return DownloaderOutcomeClass::RateLimited;
    }
    DownloaderOutcomeClass::Unknown
}

/// The lane's effective policy. Fragments/sleep/jitter/requests/limit/throttled-rate are always
/// the baseline verbatim in both modes (VV-0321-POLICY: adaptive protection never rewrites
/// operator bandwidth policy); only eligibility and the canary gate change.
pub fn effective_policy(
    baseline: &DownloaderBaselinePolicy,
    state: &DownloaderPolicySnapshot,
    now_ms: i64,
) -> DownloaderEffectivePolicy {
    let mode = state.mode.normalized();
    let (eligible, canary_only) = match mode {
        DownloaderPolicyMode::Normal => (true, false),
        DownloaderPolicyMode::Cooldown => {
            let probe_ready = state
                .next_eligible_probe_at_ms
                .map(|at| now_ms >= at)
                .unwrap_or(false);
            (probe_ready, probe_ready)
        }
        DownloaderPolicyMode::Legacy => unreachable!("DownloaderPolicyMode::normalized never returns Legacy"),
    };
    DownloaderEffectivePolicy {
        mode,
        concurrent_fragments: baseline.concurrent_fragments.max(1),
        sleep_interval_secs: baseline.sleep_interval_secs,
        sleep_jitter_secs: baseline.sleep_jitter_secs,
        max_sleep_interval_secs: baseline
            .sleep_interval_secs
            .saturating_add(baseline.sleep_jitter_secs),
        sleep_requests_secs: baseline.sleep_requests_secs,
        aggregate_start_interval_secs: baseline.sleep_interval_secs,
        update_tranche_size: baseline.update_tranche_size.max(1),
        limit_rate: baseline.limit_rate.clone(),
        throttled_rate: baseline.throttled_rate.clone(),
        eligible,
        canary_only,
    }
}

/// WP-0321 S4: offline replay of the two-mode machine over a `DownloaderPolicyHistory` snapshot
/// (used by the DiagnosticsPage receipt). `Normal` + a `RateLimited` block enters `Cooldown`; while
/// `Cooldown`, only an outcome tagged as the controlled canary (`effective_policy.canary_only`)
/// can change the mode, and only a `Success` canary returns to `Normal`. Everything else leaves
/// the mode unchanged.
pub fn replay_policy_history(history: &DownloaderPolicyHistory) -> DownloaderPolicyReplayReceipt {
    let mut ordered = history.outcomes.clone();
    ordered.sort_by_key(|event| event.occurred_at_ms);
    let mut mode = DownloaderPolicyMode::Normal;
    let mut mode_path = vec![mode];
    let mut unknown_events = 0_usize;
    for event in &ordered {
        let class = parse_outcome_class(&event.outcome_class);
        let before = mode;
        if class == DownloaderOutcomeClass::Unknown {
            unknown_events += 1;
        }
        match mode {
            DownloaderPolicyMode::Normal if class == DownloaderOutcomeClass::RateLimited => {
                mode = DownloaderPolicyMode::Cooldown;
            }
            DownloaderPolicyMode::Cooldown if event.effective_policy.canary_only => {
                if class == DownloaderOutcomeClass::Success {
                    mode = DownloaderPolicyMode::Normal;
                }
                // Any other canary outcome escalates the wait but leaves the mode at Cooldown.
            }
            _ => {}
        }
        if mode != before {
            mode_path.push(mode);
        }
    }
    DownloaderPolicyReplayReceipt {
        events_replayed: ordered.len(),
        unknown_events,
        final_mode: mode,
        mode_path,
        mode_path_truncated: false,
        transitions_replayed: history.transition_total,
        complete: history.outcomes.len() == history.raw_total as usize
            && history.raw_total == history.rollup_event_total,
        truncated: history.outcomes.len() < history.raw_total as usize
            || history.raw_total < history.rollup_event_total,
        retained_raw_total: history.raw_total,
        durable_rollup_total: history.rollup_event_total,
    }
}

fn parse_outcome_class(value: &str) -> DownloaderOutcomeClass {
    match value {
        "rate_limited" => DownloaderOutcomeClass::RateLimited,
        "po_token_or_client_capability" => DownloaderOutcomeClass::PoTokenOrClientCapability,
        "authentication_required_or_invalid" => {
            DownloaderOutcomeClass::AuthenticationRequiredOrInvalid
        }
        "content_unavailable_or_private" => DownloaderOutcomeClass::ContentUnavailableOrPrivate,
        "network_transient" => DownloaderOutcomeClass::NetworkTransient,
        "storage_or_local_tool" => DownloaderOutcomeClass::StorageOrLocalTool,
        "success" => DownloaderOutcomeClass::Success,
        _ => DownloaderOutcomeClass::Unknown,
    }
}

fn fingerprint(value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.trim().as_bytes());
    hex::encode(hasher.finalize())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PacingMigrationLaneReceipt {
    pub old: crate::config::ProviderTransferPolicy,
    pub new: crate::config::ProviderTransferPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PacingMigrationReceipt {
    pub youtube_single: PacingMigrationLaneReceipt,
    pub youtube_recurring: PacingMigrationLaneReceipt,
    pub cooldown: YoutubeCooldownSettings,
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn baseline() -> DownloaderBaselinePolicy {
        DownloaderBaselinePolicy {
            concurrent_fragments: 8,
            sleep_interval_secs: 5,
            sleep_jitter_secs: 10,
            sleep_requests_secs: 0,
            update_tranche_size: 25,
            limit_rate: Some("4M".to_string()),
            throttled_rate: Some("100K".to_string()),
        }
    }

    #[test]
    fn runtime_identity_rejects_unpinned_path_fallback_and_requires_exact_bundled_bytes() {
        let pin = &crate::pinned_dependency_manifest::manifest().yt_dlp_windows;
        let path_fallback = crate::tools::YtDlpToolsStatus {
            available: true,
            bundled_installed: false,
            bundled_path: "C:/isolated/tools/yt-dlp/yt-dlp.exe".to_string(),
            ytdlp_path: "yt-dlp".to_string(),
            ytdlp_version: Some("2026.05.16.233954".to_string()),
        };
        assert_eq!(
            verified_bundled_ytdlp_identity(&path_fallback, None, None),
            (false, None, None),
            "an executable found on PATH is never the protected bundled runtime",
        );

        let bundled = crate::tools::YtDlpToolsStatus {
            available: true,
            bundled_installed: true,
            bundled_path: "C:/isolated/tools/yt-dlp/yt-dlp.exe".to_string(),
            ytdlp_path: "C:/isolated/tools/yt-dlp/yt-dlp.exe".to_string(),
            ytdlp_version: Some(pin.version.clone()),
        };
        assert_eq!(
            verified_bundled_ytdlp_identity(
                &bundled,
                Some(pin.sha256_hex.to_ascii_lowercase()),
                Some(pin.file_bytes),
            ),
            (
                true,
                Some(pin.version.clone()),
                Some(pin.sha256_hex.to_ascii_lowercase())
            ),
        );
        assert!(!verified_bundled_ytdlp_identity(
            &bundled,
            Some("00".repeat(32)),
            Some(pin.file_bytes),
        )
        .0);
        assert!(
            !verified_bundled_ytdlp_identity(
                &bundled,
                Some(pin.sha256_hex.clone()),
                Some(pin.file_bytes.saturating_sub(1)),
            )
            .0
        );
    }

    #[test]
    fn classifier_keeps_failure_domains_distinct() {
        assert_eq!(
            classify_youtube_outcome(Some("HTTP Error 429: Too Many Requests")),
            DownloaderOutcomeClass::RateLimited
        );
        assert_eq!(
            classify_youtube_outcome(Some(
                "ERROR: Unable to download video subtitles for 'en': HTTP Error 429: Too Many Requests"
            )),
            DownloaderOutcomeClass::RateLimited
        );
        assert_eq!(
            classify_youtube_outcome(Some("PO Token is required for player client mweb")),
            DownloaderOutcomeClass::PoTokenOrClientCapability
        );
        assert_eq!(
            classify_youtube_outcome(Some("Private video")),
            DownloaderOutcomeClass::ContentUnavailableOrPrivate
        );
        assert_eq!(
            classify_youtube_outcome(Some("connection reset by peer")),
            DownloaderOutcomeClass::NetworkTransient
        );
        assert_eq!(
            classify_youtube_outcome(Some("ffmpeg not found")),
            DownloaderOutcomeClass::StorageOrLocalTool
        );
        assert_eq!(
            classify_youtube_outcome(Some("weird extractor failure")),
            DownloaderOutcomeClass::Unknown
        );
        assert_eq!(
            classify_youtube_outcome(Some("local proxy rate limit setting invalid")),
            DownloaderOutcomeClass::Unknown,
            "a generic local rate-limit phrase must never train remote pacing"
        );
        assert_eq!(
            classify_youtube_outcome(Some("This content isn't available, try again later")),
            DownloaderOutcomeClass::ContentUnavailableOrPrivate
        );
        assert_eq!(
            classify_youtube_outcome(Some("HTTP 500: Too Many Requests was quoted in help text")),
            DownloaderOutcomeClass::Unknown,
            "quoted text with a contradictory status must not train pacing"
        );
        assert_eq!(
            classify_youtube_outcome(Some("ERROR: [youtube] abc: Too Many Requests")),
            DownloaderOutcomeClass::RateLimited
        );
        assert_eq!(
            classify_youtube_outcome(Some("login required to view this content")),
            DownloaderOutcomeClass::AuthenticationRequiredOrInvalid
        );
    }

    /// WP-0321 S4: the anti-bot block message is a rate-limit block unless it is specifically a
    /// saved-cookie identity rejection (which is an auth problem, not a pacing problem).
    #[test]
    fn bot_check_without_cookie_rejection_classifies_as_block() {
        assert_eq!(
            classify_youtube_outcome_with_cookie_rejection(
                Some("Sign in to confirm you're not a bot"),
                false,
            ),
            DownloaderOutcomeClass::RateLimited
        );
        assert_eq!(
            classify_youtube_outcome_with_cookie_rejection(
                Some("Sign in to confirm you're not a bot"),
                true,
            ),
            DownloaderOutcomeClass::AuthenticationRequiredOrInvalid
        );
        assert_eq!(
            classify_youtube_outcome(Some("Sign in to confirm you're not a bot")),
            DownloaderOutcomeClass::RateLimited,
            "the plain classifier defaults to not-a-cookie-rejection"
        );
    }

    #[test]
    fn effective_policy_preserves_baseline_bandwidth_verbatim_in_both_modes() {
        let baseline = baseline();
        let normal_state = DownloaderPolicySnapshot {
            provider: PROVIDER_YOUTUBE.to_string(),
            operation: POLICY_STATE_OPERATION.to_string(),
            auth_fingerprint: "a".to_string(),
            runtime_epoch: "e".to_string(),
            mode: DownloaderPolicyMode::Normal,
            corroboration_count: 0,
            success_streak: 0,
            entered_at_ms: 0,
            last_evidence_at_ms: None,
            next_eligible_probe_at_ms: None,
            version: 1,
            cooldown_failed_probe_count: 0,
        };
        let normal_effective = effective_policy(&baseline, &normal_state, 10);
        assert_eq!(normal_effective.concurrent_fragments, baseline.concurrent_fragments);
        assert_eq!(normal_effective.sleep_interval_secs, baseline.sleep_interval_secs);
        assert_eq!(normal_effective.sleep_jitter_secs, baseline.sleep_jitter_secs);
        assert_eq!(normal_effective.limit_rate, baseline.limit_rate);
        assert_eq!(normal_effective.throttled_rate, baseline.throttled_rate);

        let cooldown_state = DownloaderPolicySnapshot {
            mode: DownloaderPolicyMode::Cooldown,
            next_eligible_probe_at_ms: Some(5),
            ..normal_state
        };
        let cooldown_effective = effective_policy(&baseline, &cooldown_state, 10);
        assert_eq!(cooldown_effective.concurrent_fragments, baseline.concurrent_fragments);
        assert_eq!(cooldown_effective.sleep_interval_secs, baseline.sleep_interval_secs);
        assert_eq!(cooldown_effective.limit_rate, baseline.limit_rate);
        assert!(cooldown_effective.eligible);
        assert!(cooldown_effective.canary_only);
    }

    #[test]
    fn legacy_mode_outcome_json_still_loads() {
        let baseline_json = serde_json::json!({
            "concurrent_fragments": 1,
            "sleep_interval_secs": 8,
            "sleep_requests_secs": 6,
            "update_tranche_size": 1,
            "limit_rate": null,
            "throttled_rate": null,
        });
        let baseline: DownloaderBaselinePolicy =
            serde_json::from_value(baseline_json).expect("legacy baseline loads");
        assert_eq!(baseline.sleep_jitter_secs, 0);

        let effective_json = serde_json::json!({
            "mode": "conservative",
            "concurrent_fragments": 1,
            "sleep_interval_secs": 20,
            "max_sleep_interval_secs": 40,
            "sleep_requests_secs": 2,
            "aggregate_start_interval_secs": 20,
            "update_tranche_size": 5,
            "limit_rate": null,
            "throttled_rate": null,
            "eligible": true,
            "canary_only": false,
        });
        let effective: DownloaderEffectivePolicy =
            serde_json::from_value(effective_json).expect("legacy effective loads");
        assert_eq!(effective.mode, DownloaderPolicyMode::Legacy);
        assert_eq!(effective.mode.normalized(), DownloaderPolicyMode::Normal);
        assert_eq!(effective.sleep_jitter_secs, 0);
    }

    #[test]
    fn provider_transfer_v1_without_jitter_loads() {
        // Covered directly in config.rs (owns ProviderTransferSettings); this asserts the
        // youtube_protection-side baseline built from such a policy still carries jitter 0.
        let baseline = DownloaderBaselinePolicy {
            concurrent_fragments: 1,
            sleep_interval_secs: 5,
            sleep_jitter_secs: 0,
            sleep_requests_secs: 2,
            update_tranche_size: 1,
            limit_rate: None,
            throttled_rate: None,
        };
        let state = DownloaderPolicySnapshot {
            provider: PROVIDER_YOUTUBE.to_string(),
            operation: POLICY_STATE_OPERATION.to_string(),
            auth_fingerprint: "a".to_string(),
            runtime_epoch: "e".to_string(),
            mode: DownloaderPolicyMode::Normal,
            corroboration_count: 0,
            success_streak: 0,
            entered_at_ms: 0,
            last_evidence_at_ms: None,
            next_eligible_probe_at_ms: None,
            version: 1,
            cooldown_failed_probe_count: 0,
        };
        let effective = effective_policy(&baseline, &state, 0);
        assert_eq!(effective.max_sleep_interval_secs, 5);
    }

    #[test]
    fn runtime_epoch_excludes_health_and_caches_hash_work_until_install_metadata_changes() {
        let payload = immutable_runtime_epoch_payload(
            true,
            Some("2026.07.04"),
            Some("YT_HASH"),
            Some("v24.19.0"),
            Some("11.17.0"),
            Some("NODE_HASH"),
            Some("NPM_HASH"),
            "1.3.1",
            true,
            Some("PLUGIN_HASH"),
            Some("SERVER_HASH"),
            Some("LOCK_HASH"),
            Some("NODE_MODULES_HASH"),
        );
        assert!(payload.get("provider_running").is_none());
        assert!(payload.get("provider_healthy").is_none());
        let restart_epoch = fingerprint(&serde_json::to_string(&payload).unwrap());
        let health_flap_epoch = fingerprint(&serde_json::to_string(&payload).unwrap());
        assert_eq!(restart_epoch, health_flap_epoch);

        // WP-0354: moved from the SQLite test module; the profile needs no database.
        let directory = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(directory.path().join("app_data"));
        let cache_misses = || {
            runtime_identity_cache_misses()
                .lock()
                .unwrap()
                .get(&paths.base_dir)
                .copied()
                .unwrap_or(0)
        };
        let before = cache_misses();
        let first = runtime_epoch_for_paths(&paths);
        let after_first = cache_misses();
        let second = runtime_epoch_for_paths(&paths);
        let after_second = cache_misses();
        assert_eq!(first, second);
        assert_eq!(after_first, before + 1);
        assert_eq!(
            after_second, after_first,
            "unchanged identity must not rehash"
        );

        let yt_dlp_dir = paths.tools_dir().join("yt-dlp");
        std::fs::create_dir_all(&yt_dlp_dir).unwrap();
        let mut yt_dlp = yt_dlp_dir.join("yt-dlp");
        if cfg!(windows) {
            yt_dlp.set_extension("exe");
        }
        std::fs::write(yt_dlp, b"changed install bytes").unwrap();
        let _ = runtime_epoch_for_paths(&paths);
        assert_eq!(
            cache_misses(),
            after_second + 1,
            "install metadata changes must invalidate the immutable identity cache"
        );

        // Simulate an attacker restoring the file length and mtime after a
        // same-size byte replacement: the cached metadata stamps appear
        // current, but the bounded integrity TTL has elapsed. The next read
        // must perform a fresh byte verification instead of trusting stamps
        // for the process lifetime.
        {
            let current_stamps = capability_file_stamps(&paths);
            let mut cache = runtime_identity_cache().lock().unwrap();
            let cached = cache.get_mut(&paths.base_dir).expect("cached identity");
            cached.stamps = current_stamps;
            cached.verified_at = std::time::Instant::now() - std::time::Duration::from_secs(6);
        }
        let after_metadata_change = cache_misses();
        let _ = runtime_epoch_for_paths(&paths);
        assert_eq!(
            cache_misses(),
            after_metadata_change + 1,
            "same-size/restored-mtime replacement must be reverified after the bounded TTL"
        );
    }
}
