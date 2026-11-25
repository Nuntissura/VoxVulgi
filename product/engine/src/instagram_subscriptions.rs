use crate::paths::AppPaths;
use crate::{jobs, EngineError, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use url::Url;

#[cfg(not(feature = "surreal_only"))]
#[path = "instagram_subscriptions_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

const DEFAULT_REFRESH_INTERVAL_MINUTES: i64 = 60;
const MIN_REFRESH_INTERVAL_MINUTES: i64 = 5;
const MAX_REFRESH_INTERVAL_MINUTES: i64 = 10080;
const DEFAULT_FOLDER_MAP: &str = "instagram";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstagramSubscriptionRow {
    pub id: String,
    pub title: String,
    pub source_url: String,
    pub canonical_profile_id: Option<String>,
    pub folder_map: String,
    pub output_dir_override: Option<String>,
    pub use_browser_cookies: bool,
    pub browser_cookie_source: Option<String>,
    pub auth_session_configured: bool,
    pub active: bool,
    pub refresh_interval_minutes: i64,
    pub max_items_per_refresh: i64,
    pub include_posts: bool,
    pub include_reels: bool,
    pub include_stories: bool,
    pub last_attempt_at_ms: Option<i64>,
    pub last_success_at_ms: Option<i64>,
    pub last_error_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub consecutive_failures: i64,
    pub next_allowed_refresh_at_ms: Option<i64>,
    pub provider_name: String,
    pub provider_version: Option<String>,
    pub capability_epoch: i64,
    pub last_failure_class: Option<String>,
    pub last_failure_message_hash: Option<String>,
    pub hold_reason: Option<String>,
    pub consecutive_successes: i64,
    pub last_canonical_discovery_count: i64,
    pub cursor_json: Option<String>,
    pub last_queued_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstagramSubscriptionUpsert {
    pub id: Option<String>,
    pub title: String,
    pub source_url: String,
    pub folder_map: Option<String>,
    pub output_dir_override: Option<String>,
    pub use_browser_cookies: bool,
    #[serde(default)]
    pub browser_cookie_source: Option<String>,
    #[serde(default)]
    pub auth_session_input: Option<String>,
    #[serde(default)]
    pub clear_auth_session: bool,
    pub active: bool,
    pub refresh_interval_minutes: Option<i64>,
    #[serde(default)]
    pub max_items_per_refresh: Option<i64>,
    #[serde(default = "default_true")]
    pub include_posts: bool,
    #[serde(default = "default_true")]
    pub include_reels: bool,
    #[serde(default)]
    pub include_stories: bool,
}

pub fn instagram_subscription_output_dir(
    paths: &AppPaths,
    sub: &InstagramSubscriptionRow,
) -> Result<PathBuf> {
    if let Some(override_dir) = normalize_output_dir(sub.output_dir_override.clone()) {
        let mut out = PathBuf::from(override_dir);
        if !out.is_absolute() {
            out = paths.host_download_dir().join(out);
        }
        return Ok(out);
    }

    let configured = crate::config::load_feature_storage_roots_config(paths)?;
    let base_dir = configured
        .instagram_root
        .map(PathBuf::from)
        .unwrap_or(paths.effective_download_dir()?.join("instagram"));
    Ok(base_dir
        .join("subscriptions")
        .join(sanitize_folder_map(&sub.folder_map)))
}

fn is_subscription_due(sub: &InstagramSubscriptionRow, now_ms_value: i64) -> bool {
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

fn hydrate_auth_session_flags(
    paths: &AppPaths,
    mut rows: Vec<InstagramSubscriptionRow>,
) -> Vec<InstagramSubscriptionRow> {
    for row in rows.iter_mut() {
        row.auth_session_configured = instagram_subscription_has_auth_session(paths, &row.id);
    }
    rows
}

fn instagram_subscription_has_auth_session(paths: &AppPaths, subscription_id: &str) -> bool {
    paths
        .instagram_subscription_cookie_secret_path(subscription_id)
        .exists()
}

fn sync_auth_session_secret(
    paths: &AppPaths,
    subscription_id: &str,
    auth_session_input: Option<&str>,
    clear_auth_session: bool,
) -> Result<()> {
    let secret_path = paths.instagram_subscription_cookie_secret_path(subscription_id);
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

fn normalize_upsert(
    req: InstagramSubscriptionUpsert,
) -> Result<NormalizedInstagramSubscriptionInput> {
    normalize_subscription_upsert(req, jobs::normalize_auth_cookie)
}

pub(crate) fn normalize_copied_upsert(
    req: InstagramSubscriptionUpsert,
) -> Result<NormalizedInstagramSubscriptionInput> {
    normalize_subscription_upsert(req, jobs::normalize_auth_cookie_inline)
}

fn normalize_subscription_upsert(
    req: InstagramSubscriptionUpsert,
    normalize_session: impl FnOnce(Option<String>) -> Result<Option<String>>,
) -> Result<NormalizedInstagramSubscriptionInput> {
    let title = normalize_title(req.title)?;
    let source_url = normalize_instagram_url(req.source_url)?;
    let folder_map = req
        .folder_map
        .as_deref()
        .map(sanitize_folder_map)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default_folder_map(&title, &source_url));

    Ok(NormalizedInstagramSubscriptionInput {
        id: req
            .id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty()),
        title,
        source_url,
        folder_map,
        output_dir_override: normalize_output_dir(req.output_dir_override),
        use_browser_cookies: req.use_browser_cookies,
        auth_session_input: normalize_session(req.auth_session_input)?,
        clear_auth_session: req.clear_auth_session,
        active: req.active,
        refresh_interval_minutes: normalize_refresh_interval_minutes(req.refresh_interval_minutes),
        max_items_per_refresh: req.max_items_per_refresh.unwrap_or(0).clamp(0, 500),
        include_posts: req.include_posts,
        include_reels: req.include_reels,
        include_stories: req.include_stories,
        browser_cookie_source: normalize_instagram_browser_cookie_source(
            req.use_browser_cookies,
            req.browser_cookie_source.as_deref(),
        )?,
    })
}

fn normalize_instagram_browser_cookie_source(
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

fn default_true() -> bool {
    true
}

fn normalize_title(raw: String) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed(
            "instagram subscription title cannot be empty".to_string(),
        ));
    }
    let mut out = trimmed.to_string();
    if out.len() > 200 {
        out.truncate(200);
    }
    Ok(out)
}

fn normalize_instagram_url(raw: String) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(EngineError::InstallFailed(
            "instagram subscription URL cannot be empty".to_string(),
        ));
    }
    let mut parsed = Url::parse(trimmed)
        .map_err(|_| EngineError::InstallFailed(format!("invalid URL: {trimmed}")))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(EngineError::InstallFailed(
            "instagram subscription URL must use http/https".to_string(),
        ));
    }
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let is_instagram =
        host == "instagram.com" || host == "www.instagram.com" || host.ends_with(".instagram.com");
    if !is_instagram {
        return Err(EngineError::InstallFailed(
            "instagram subscription URL must be an instagram.com URL".to_string(),
        ));
    }
    parsed.set_fragment(None);
    Ok(parsed.to_string())
}

pub(crate) fn sanitize_folder_map(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let mut trimmed = out.trim_matches(|ch| ch == '_' || ch == '.').to_string();
    if trimmed.len() > 80 {
        trimmed.truncate(80);
    }
    trimmed
}

fn default_folder_map(title: &str, source_url: &str) -> String {
    let by_title = sanitize_folder_map(title);
    if !by_title.is_empty() {
        return by_title;
    }
    if let Ok(parsed) = Url::parse(source_url) {
        let path = parsed
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .unwrap_or_default();
        let from_url = sanitize_folder_map(path);
        if !from_url.is_empty() {
            return from_url;
        }
    }
    DEFAULT_FOLDER_MAP.to_string()
}

fn normalize_output_dir(value: Option<String>) -> Option<String> {
    let raw = value.unwrap_or_default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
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
pub(crate) struct NormalizedInstagramSubscriptionInput {
    pub(crate) id: Option<String>,
    pub(crate) title: String,
    pub(crate) source_url: String,
    pub(crate) folder_map: String,
    pub(crate) output_dir_override: Option<String>,
    pub(crate) use_browser_cookies: bool,
    pub(crate) browser_cookie_source: Option<String>,
    pub(crate) auth_session_input: Option<String>,
    pub(crate) clear_auth_session: bool,
    pub(crate) active: bool,
    pub(crate) refresh_interval_minutes: i64,
    pub(crate) max_items_per_refresh: i64,
    pub(crate) include_posts: bool,
    pub(crate) include_reels: bool,
    pub(crate) include_stories: bool,
}
