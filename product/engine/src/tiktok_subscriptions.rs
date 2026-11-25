use crate::paths::AppPaths;
use crate::{jobs, EngineError, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use url::Url;

#[cfg(not(feature = "surreal_only"))]
#[path = "tiktok_subscriptions_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

const DEFAULT_REFRESH_INTERVAL_MINUTES: i64 = 60;
const MIN_REFRESH_INTERVAL_MINUTES: i64 = 5;
const MAX_REFRESH_INTERVAL_MINUTES: i64 = 10080;
const DEFAULT_MAX_ITEMS: i64 = 0;
const MAX_ITEMS: i64 = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TiktokSubscriptionRow {
    pub id: String,
    pub title: String,
    pub source_url: String,
    pub canonical_profile_id: Option<String>,
    pub folder_map: String,
    pub output_dir_override: Option<String>,
    pub use_browser_cookies: bool,
    pub browser_cookie_source: Option<String>,
    pub active: bool,
    pub refresh_interval_minutes: i64,
    pub max_items_per_refresh: i64,
    pub last_queued_at_ms: Option<i64>,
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
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TiktokSubscriptionUpsert {
    pub id: Option<String>,
    pub title: String,
    pub source_url: String,
    pub folder_map: Option<String>,
    pub output_dir_override: Option<String>,
    #[serde(default)]
    pub use_browser_cookies: bool,
    #[serde(default)]
    pub browser_cookie_source: Option<String>,
    pub active: bool,
    pub refresh_interval_minutes: Option<i64>,
    pub max_items_per_refresh: Option<i64>,
}

const SELECT_FIELDS: &str = "id,title,source_url,canonical_profile_id,folder_map,output_dir_override,use_browser_cookies,browser_cookie_source,active,refresh_interval_minutes,max_items_per_refresh,last_queued_at_ms,last_attempt_at_ms,last_success_at_ms,last_error_at_ms,last_error,consecutive_failures,next_allowed_refresh_at_ms,provider_name,provider_version,capability_epoch,last_failure_class,last_failure_message_hash,hold_reason,consecutive_successes,last_canonical_discovery_count,cursor_json,created_at_ms,updated_at_ms";

pub fn tiktok_subscription_output_dir(
    paths: &AppPaths,
    row: &TiktokSubscriptionRow,
) -> Result<PathBuf> {
    if let Some(value) = row.output_dir_override.as_deref() {
        let path = PathBuf::from(value);
        return Ok(if path.is_absolute() {
            path
        } else {
            paths.host_download_dir().join(path)
        });
    }
    let configured = crate::config::load_feature_storage_roots_config(paths)?;
    let base_dir = configured
        .tiktok_root
        .map(PathBuf::from)
        .unwrap_or(paths.effective_download_dir()?.join("tiktok"));
    Ok(base_dir.join("subscriptions").join(&row.folder_map))
}

fn is_due(row: &TiktokSubscriptionRow, now: i64) -> bool {
    row.last_queued_at_ms.is_none_or(|last| {
        now.saturating_sub(last) >= row.refresh_interval_minutes.saturating_mul(60_000)
    })
}

pub(crate) struct NormalizedTiktokSubscriptionInput {
    pub(crate) id: Option<String>,
    pub(crate) title: String,
    pub(crate) source_url: String,
    pub(crate) folder_map: String,
    pub(crate) output_dir_override: Option<String>,
    pub(crate) use_browser_cookies: bool,
    pub(crate) browser_cookie_source: Option<String>,
    pub(crate) active: bool,
    pub(crate) interval: i64,
    pub(crate) max_items: i64,
}

pub(crate) fn normalize_upsert(req: TiktokSubscriptionUpsert) -> Result<NormalizedTiktokSubscriptionInput> {
    let title = normalize_title(&req.title)?;
    let source_url = normalize_profile_url(&req.source_url)?;
    let folder_map = sanitize_folder_map(
        req.folder_map
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(&title),
    );
    let output_dir_override = req
        .output_dir_override
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let browser_cookie_source = if req.use_browser_cookies {
        Some(
            jobs::normalize_browser_cookie_source(req.browser_cookie_source.as_deref())?
                .ok_or_else(|| {
                    EngineError::InstallFailed("choose a browser for TikTok cookies".to_string())
                })?,
        )
    } else {
        None
    };
    let interval = req
        .refresh_interval_minutes
        .unwrap_or(DEFAULT_REFRESH_INTERVAL_MINUTES)
        .clamp(MIN_REFRESH_INTERVAL_MINUTES, MAX_REFRESH_INTERVAL_MINUTES);
    let max_items = req
        .max_items_per_refresh
        .unwrap_or(DEFAULT_MAX_ITEMS)
        .clamp(0, MAX_ITEMS);
    Ok(NormalizedTiktokSubscriptionInput {
        id: req.id.filter(|value| !value.trim().is_empty()),
        title,
        source_url,
        folder_map,
        output_dir_override,
        use_browser_cookies: req.use_browser_cookies,
        browser_cookie_source,
        active: req.active,
        interval,
        max_items,
    })
}

fn normalize_title(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty() {
        return Err(EngineError::InstallFailed(
            "TikTok subscription title cannot be empty".to_string(),
        ));
    }
    Ok(value.chars().take(200).collect())
}

fn normalize_profile_url(value: &str) -> Result<String> {
    let mut url = Url::parse(value.trim())
        .map_err(|_| EngineError::InstallFailed("invalid TikTok profile URL".to_string()))?;
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    if !(host == "tiktok.com" || host.ends_with(".tiktok.com")) || !url.path().starts_with("/@") {
        return Err(EngineError::InstallFailed(
            "TikTok subscriptions require a tiktok.com/@profile URL".to_string(),
        ));
    }
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

fn sanitize_folder_map(value: &str) -> String {
    let value: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    value.trim_matches(['_', '.']).chars().take(80).collect()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
