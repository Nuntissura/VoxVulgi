//! Plain serde types of the library query contract. No SQLite: these build without the
//! `sqlite` feature and are what a non-SQLite host shares with the SQLite queries.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryQueryOptions {
    pub file_status: Option<String>,
    pub query: Option<String>,
    pub media_type: Option<String>,
    pub source: Option<String>,
    pub single_video_only: bool,
    pub sort_by: Option<String>,
    pub direction: Option<String>,
    /// None means unrestricted; Some(empty) means an empty favorite set.
    pub favorite_item_ids: Option<Vec<String>>,
    pub source_subscription_id: Option<String>,
    pub lineage_work_track: Option<String>,
    pub lineage_created_at_sort: bool,
    pub date_from_ms: Option<i64>,
    pub date_until_ms: Option<i64>,
    pub availability: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibrarySelectionSnapshot {
    pub item_ids: Vec<String>,
    pub filtered_total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i64)]
pub enum LibrarySearchMatchReason {
    Title = 1,
    TitleOverride,
    RemoteTitle,
    Uploader,
    SourceTitle,
    Tag,
    ProviderId,
    SourceUrl,
    FilePath,
    Codec,
}

impl LibrarySearchMatchReason {
    const ALL: [Self; 10] = [
        Self::Title, Self::TitleOverride, Self::RemoteTitle, Self::Uploader, Self::SourceTitle,
        Self::Tag, Self::ProviderId, Self::SourceUrl, Self::FilePath, Self::Codec,
    ];

    pub fn from_priority(priority: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| *reason as i64 == priority)
    }
}
