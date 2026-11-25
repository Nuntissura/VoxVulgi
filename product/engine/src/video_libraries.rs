use crate::paths::AppPaths;
use crate::{config, library, subscriptions, EngineError, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) use crate::path_identity::normalize_library_root;

#[cfg(not(feature = "surreal_only"))]
#[path = "video_libraries_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

const ACTIVE_VIDEO_LIBRARY_META_KEY: &str = "active_video_library_id";
pub(crate) const VIDEO_LIBRARY_BUNDLE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoLibraryRow {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub exists: bool,
    pub active: bool,
    pub selected: bool,
    pub kind: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoLibraryUpsert {
    pub id: Option<String>,
    pub name: String,
    pub root_path: String,
    #[serde(default)]
    pub set_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoLibraryBundleFile {
    pub schema_version: u32,
    pub exported_at_ms: i64,
    pub app: String,
    pub active_video_library_id: Option<String>,
    pub libraries: Vec<VideoLibraryRow>,
    pub youtube_subscriptions: Vec<subscriptions::YoutubeSubscriptionRow>,
    pub library_items: Vec<library::LibraryItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoLibraryBundleSummary {
    pub path: String,
    pub libraries: usize,
    pub youtube_subscriptions: usize,
    pub library_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoLibraryMetadataTransferRequest {
    pub source_library_id: String,
    pub target_library_id: String,
    pub mode: String,
    #[serde(default)]
    pub include_items: bool,
    #[serde(default)]
    pub include_subscriptions: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoLibraryMetadataTransferSummary {
    pub source_library_id: String,
    pub target_library_id: String,
    pub mode: String,
    pub items_matched: usize,
    pub items_copied: usize,
    pub items_moved: usize,
    pub subscriptions_moved: usize,
}

pub(crate) fn default_video_library_root(paths: &AppPaths) -> Result<PathBuf> {
    let feature_roots = config::load_feature_storage_roots_config(paths)?;
    if let Some(root) = feature_roots
        .video_root
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        return Ok(PathBuf::from(root));
    }
    Ok(paths.effective_download_dir()?.join("video"))
}

pub(crate) fn normalize_library_name(raw: String) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(EngineError::InstallFailed(
            "video library name cannot be empty".to_string(),
        ));
    }
    Ok(name.chars().take(120).collect())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
