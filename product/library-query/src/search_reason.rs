use std::collections::HashMap;
use std::sync::OnceLock;

use rusqlite::{params, Connection};
use serde::Serialize;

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

use LibrarySearchMatchReason::*;

// Only a blank import can synthesize a display title outside the stored searchable fields.
const DERIVED_TITLE: &str = "vv_library_blank(li.title) AND EXISTS (
    SELECT 1 FROM media_source_identity i
    LEFT JOIN media_title_override o ON o.service=i.service AND o.media_id=i.media_id
    LEFT JOIN media_provider_metadata m ON m.service=i.service AND m.media_id=i.media_id
    WHERE i.rowid=(
      SELECT candidate.rowid FROM media_source_identity candidate
      LEFT JOIN library_download_lineage lineage ON lineage.item_id=candidate.library_item_id
      WHERE candidate.library_item_id=li.id
      ORDER BY CASE WHEN lineage.service IS NOT NULL AND candidate.service=lineage.service THEN 0 ELSE 1 END,
        CASE candidate.service WHEN 'youtube' THEN 0 WHEN 'instagram' THEN 1 WHEN 'tiktok' THEN 2 ELSE 3 END,
        candidate.media_id LIMIT 1
    ) AND vv_library_contains(vv_library_display_title(i.service,i.media_id,o.title,m.raw_title,li.title),?2)
)";

type Field = (LibrarySearchMatchReason, &'static str);

struct SearchSource {
    token: &'static str,
    bounded_from: &'static str,
    item_id: &'static str,
    fields: &'static [Field],
}

// The full query uses the same expressions as the page explanation, but keeps its
// existing scan plan and predicate order.
const SOURCES: &[SearchSource] = &[
    SearchSource {
        token: "{item}",
        bounded_from: "target CROSS JOIN library_item li ON li.id=target.id",
        item_id: "li.id",
        fields: &[
            (Title, "vv_library_contains(li.title,?2)"),
            (FilePath, "vv_library_contains(li.media_path,?2)"),
            (SourceUrl, "vv_library_contains(li.source_uri,?2)"),
            (Codec, "vv_library_contains(li.video_codec,?2) OR vv_library_contains(li.audio_codec,?2)"),
            (Title, DERIVED_TITLE),
        ],
    },
    SearchSource {
        token: "{identity}",
        bounded_from: "target_identity i",
        item_id: "i.library_item_id",
        fields: &[
            (ProviderId, "vv_library_contains(i.media_id,?2)"),
            (SourceUrl, "vv_library_contains(i.canonical_url,?2)"),
        ],
    },
    SearchSource {
        token: "{override}",
        bounded_from: "target_identity i CROSS JOIN media_title_override o ON o.service=i.service AND o.media_id=i.media_id",
        item_id: "i.library_item_id",
        fields: &[(TitleOverride, "vv_library_contains(o.title,?2)")],
    },
    SearchSource {
        token: "{metadata}",
        bounded_from: "target_identity i CROSS JOIN media_provider_metadata m ON m.service=i.service AND m.media_id=i.media_id",
        item_id: "i.library_item_id",
        fields: &[
            (RemoteTitle, "vv_library_contains(m.raw_title,?2)"),
            (Uploader, "vv_library_contains(m.uploader_id,?2) OR vv_library_contains(m.uploader_name,?2)"),
            (SourceUrl, "vv_library_contains(m.canonical_url,?2) OR vv_library_contains(m.source_url,?2)"),
        ],
    },
    SearchSource {
        token: "{membership}",
        bounded_from: "target_identity i CROSS JOIN media_source_membership s ON s.service=i.service AND s.media_id=i.media_id",
        item_id: "i.library_item_id",
        fields: &[
            (SourceTitle, "vv_library_contains(s.source_title_snapshot,?2)"),
            (SourceUrl, "vv_library_contains(s.source_url_snapshot,?2)"),
        ],
    },
    SearchSource {
        token: "{tag}",
        bounded_from: "target CROSS JOIN library_item_tag it ON it.item_id=target.id CROSS JOIN tag t ON t.id=it.tag_id",
        item_id: "it.item_id",
        fields: &[(Tag, "vv_library_contains(t.name,?2)")],
    },
    SearchSource {
        token: "{smart_tag}",
        bounded_from: "target CROSS JOIN library_item_smart_tag it ON it.item_id=target.id CROSS JOIN smart_tag t ON t.id=it.smart_tag_id",
        item_id: "it.item_id",
        fields: &[(Tag, "vv_library_contains(t.kind,?2) OR vv_library_contains(t.value,?2)")],
    },
];

pub(super) fn canonical_search_sql(template: &str) -> String {
    SOURCES.iter().fold(template.to_string(), |sql, source| {
        let predicate = source.fields.iter().map(|(_, expression)| format!("({expression})"))
            .collect::<Vec<_>>().join(" OR ");
        sql.replace(source.token, &predicate)
    })
}

fn bounded_match_sql() -> String {
    let branches = SOURCES.iter().map(|source| {
        let mut fields = source.fields.to_vec();
        fields.sort_by_key(|(reason, _)| *reason as i64);
        let cases = fields.iter().map(|(reason, expression)| format!("WHEN {expression} THEN {}", *reason as i64))
            .collect::<Vec<_>>().join(" ");
        format!("SELECT {} AS id, CASE {cases} END AS reason FROM {}", source.item_id, source.bounded_from)
    }).collect::<Vec<_>>().join(" UNION ALL ");
    format!("WITH target AS MATERIALIZED (SELECT DISTINCT value AS id FROM json_each(?1)),
        target_identity AS MATERIALIZED (
            SELECT i.library_item_id,i.service,i.media_id,i.canonical_url FROM target
            CROSS JOIN media_source_identity i ON i.library_item_id=target.id
        ), reasons AS ({branches})
        SELECT id,MIN(reason) FROM reasons WHERE reason IS NOT NULL GROUP BY id")
}

/// Explain only supplied item IDs against current canonical metadata. A changed
/// row may no longer match an earlier snapshot; in that case there is no reason.
pub fn query_match_reasons(
    conn: &Connection,
    ids: &[String],
    query: &str,
) -> rusqlite::Result<HashMap<String, LibrarySearchMatchReason>> {
    let query = query.trim().to_lowercase();
    if ids.is_empty() || query.is_empty() {
        return Ok(HashMap::new());
    }
    static SQL: OnceLock<String> = OnceLock::new();
    let ids = serde_json::to_string(ids).expect("strings serialize");
    let mut statement = conn.prepare_cached(SQL.get_or_init(bounded_match_sql))?;
    let rows = statement.query_map(params![ids, query], |row| {
        let priority = row.get::<_, i64>(1)?;
        let reason = LibrarySearchMatchReason::from_priority(priority)
            .ok_or(rusqlite::Error::IntegralValueOutOfRange(1, priority))?;
        Ok((row.get(0)?, reason))
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests;
