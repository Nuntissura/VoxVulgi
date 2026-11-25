use crate::{image_batch, EngineError, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[cfg(not(feature = "surreal_only"))]
#[path = "image_subscriptions_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageSubscriptionSourceKind {
    #[default]
    Web,
    Pinterest,
}

impl ImageSubscriptionSourceKind {
    fn database_value(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Pinterest => "pinterest",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageSubscriptionRow {
    pub id: String,
    pub title: String,
    pub source_url: String,
    pub source_kind: ImageSubscriptionSourceKind,
    pub output_dir_override: Option<String>,
    pub active: bool,
    pub refresh_interval_minutes: i64,
    pub max_pages: usize,
    pub delay_ms: u64,
    pub allow_cross_domain: bool,
    pub follow_content_links: bool,
    pub skip_url_keywords: Vec<String>,
    pub last_job_id: Option<String>,
    pub last_job_status: Option<String>,
    pub last_queued_at_ms: Option<i64>,
    pub last_attempt_at_ms: Option<i64>,
    pub last_success_at_ms: Option<i64>,
    pub last_error_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub next_allowed_refresh_at_ms: Option<i64>,
    pub consecutive_failures: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageSubscriptionUpsert {
    pub id: Option<String>,
    pub title: String,
    pub source_url: String,
    #[serde(default)]
    pub source_kind: ImageSubscriptionSourceKind,
    pub output_dir_override: Option<String>,
    pub active: bool,
    pub refresh_interval_minutes: Option<i64>,
    pub max_pages: Option<usize>,
    pub delay_ms: Option<u64>,
    pub allow_cross_domain: Option<bool>,
    pub follow_content_links: Option<bool>,
    #[serde(default)]
    pub skip_url_keywords: Vec<String>,
}

pub(crate) struct ValidatedImageSubscription {
    pub(crate) id: Option<String>,
    pub(crate) title: String,
    pub(crate) source_url: String,
    pub(crate) source_kind: ImageSubscriptionSourceKind,
    pub(crate) output_dir: Option<String>,
    pub(crate) active: bool,
    pub(crate) interval: i64,
    pub(crate) max_pages: usize,
    pub(crate) delay_ms: u64,
    pub(crate) allow_cross_domain: bool,
    pub(crate) follow_content_links: bool,
    pub(crate) keywords_json: String,
    explicit_title: bool,
}

const SELECT_FIELDS: &str = "s.id,s.title,s.source_url,s.source_kind,s.output_dir_override,s.active,s.refresh_interval_minutes,s.max_pages,s.delay_ms,s.allow_cross_domain,s.follow_content_links,s.skip_url_keywords_json,s.last_job_id,j.status,s.last_queued_at_ms,s.last_attempt_at_ms,s.last_success_at_ms,s.last_error_at_ms,s.last_error,s.next_allowed_refresh_at_ms,s.consecutive_failures,s.created_at_ms,s.updated_at_ms";

pub(crate) fn validate_image_subscription(req: ImageSubscriptionUpsert) -> Result<ValidatedImageSubscription> {
    let parsed = url::Url::parse(req.source_url.trim()).map_err(|_| EngineError::InstallFailed("Enter a valid HTTP or HTTPS image source URL".to_string()))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(EngineError::InstallFailed("Image subscription URLs cannot contain credentials".to_string()));
    }
    let pinterest = req.source_kind == ImageSubscriptionSourceKind::Pinterest;
    let request = image_batch::build_image_batch_request(
        vec![req.source_url], req.max_pages, req.delay_ms,
        req.allow_cross_domain.or(Some(pinterest)), req.follow_content_links.or(Some(pinterest)),
        req.skip_url_keywords, None, None,
    )?;
    let source_url = request.start_urls.into_iter().next().ok_or_else(|| EngineError::InstallFailed("Enter a valid image source URL".to_string()))?;
    let explicit_title = !req.title.trim().is_empty();
    let title = if explicit_title { req.title.trim() } else { source_url.as_str() }.chars().take(200).collect::<String>();
    let output_dir = req.output_dir_override.as_deref().map(str::trim).filter(|value| !value.is_empty());
    if let Some(path) = output_dir {
        if !Path::new(path).is_absolute() {
            return Err(EngineError::InstallFailed("Choose an absolute image subscription folder".to_string()));
        }
    }
    Ok(ValidatedImageSubscription {
        id: req.id.as_deref().map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned),
        title, source_url, source_kind: req.source_kind, output_dir: output_dir.map(str::to_owned),
        active: req.active, interval: req.refresh_interval_minutes.unwrap_or(360).clamp(5, 10_080),
        max_pages: request.max_pages, delay_ms: request.delay_ms, allow_cross_domain: request.allow_cross_domain,
        follow_content_links: request.follow_content_links, keywords_json: serde_json::to_string(&request.skip_url_keywords)?,
        explicit_title,
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|duration| duration.as_millis() as i64).unwrap_or(0)
}
