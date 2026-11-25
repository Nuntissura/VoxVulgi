use serde::{Deserialize, Serialize};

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
