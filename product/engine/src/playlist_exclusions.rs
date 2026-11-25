use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(not(feature = "surreal_only"))]
#[path = "playlist_exclusions_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

const YOUTUBE: &str = "youtube";
const MAX_BATCH: usize = 500;

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaylistExclusionOutcome {
    Removed,
    AlreadyExcluded,
    Running,
    NotInSubscription,
    InvalidIdentity,
    LinkedLibraryItem,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistExclusionResult {
    pub media_id: String,
    pub outcome: PlaylistExclusionOutcome,
    pub queued_jobs_canceled: usize,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistExclusionReceipt {
    pub results: Vec<PlaylistExclusionResult>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlaylistExclusionItem {
    pub event_id: Option<i64>,
    pub media_id: String,
    pub source_url: String,
    pub title: Option<String>,
    pub library_item_id: Option<String>,
    pub removed_at_ms: Option<i64>,
    pub restored_at_ms: Option<i64>,
    pub removed_from_subscription_id: Option<String>,
    pub removed_from_title: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlaylistExclusionPage {
    pub items: Vec<PlaylistExclusionItem>,
    pub total: usize,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

const AVAILABLE_ROWS: &str = "
    SELECT NULL AS event_id, p.media_id, p.source_url, p.title,
           COALESCE(i.library_item_id, p.library_item_id) AS library_item_id,
           NULL AS removed_at_ms, NULL AS restored_at_ms,
           NULL AS removed_from_subscription_id, NULL AS removed_from_title,
           COALESCE(p.published_at_ms, p.discovered_at_ms) AS sort_at
    FROM provider_subscription_item p
    LEFT JOIN media_source_identity i ON i.service = p.service AND i.media_id = p.media_id
    WHERE p.service = 'youtube' AND p.subscription_id = ?1
    AND COALESCE(i.library_item_id, p.library_item_id) IS NULL
    AND NOT EXISTS(SELECT 1 FROM playlist_exclusion e WHERE e.service = p.service
                   AND e.media_id = p.media_id AND e.restored_at_ms IS NULL)";

const REMOVED_ROWS: &str = "
    SELECT e.id AS event_id, e.media_id, e.source_url, e.title, i.library_item_id,
           e.removed_at_ms, e.restored_at_ms, e.removed_from_subscription_id, e.removed_from_title,
           e.removed_at_ms AS sort_at
    FROM (
        SELECT id FROM playlist_exclusion WHERE removed_from_subscription_id = ?1
        UNION
        SELECT history.id FROM provider_subscription_item p
        JOIN playlist_exclusion history ON history.service = p.service AND history.media_id = p.media_id
        WHERE p.service = 'youtube' AND p.subscription_id = ?1
    ) events
    JOIN playlist_exclusion e ON e.id = events.id
    LEFT JOIN media_source_identity i ON i.service = e.service AND i.media_id = e.media_id
    WHERE e.service = 'youtube'";

const SEARCH: &str = "WHERE (?2 = '' OR instr(lower(COALESCE(title, '')), ?2) > 0
    OR instr(lower(source_url), ?2) > 0 OR instr(lower(media_id), ?2) > 0)";

fn query_rows(excluded: bool) -> &'static str {
    if excluded {
        REMOVED_ROWS
    } else {
        AVAILABLE_ROWS
    }
}
