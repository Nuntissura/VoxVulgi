//! Bounded Sourcebook membership reads for a persisted still-analysis manifest.

use serde::{Deserialize, Serialize};
use serde_json::json;
use voxvulgi_kernel::{text::text, ErrorCode, ItemId, SbError, StorePort};
use voxvulgi_sourcebook::gallery_plans::{media_kind, Kind, IMAGE_EXTENSIONS};

use crate::{face_review::is_digest, read_store_rows};

const MAX_PAGE_KEYS: u32 = 200;
const MAX_JOBS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StillScope {
    All,
    AcquisitionJobs { job_ids: Vec<ItemId> },
}

impl StillScope {
    fn normalize(&mut self) -> Result<(), SbError> {
        if let Self::AcquisitionJobs { job_ids } = self {
            if job_ids.is_empty() || job_ids.len() > MAX_JOBS {
                return Err(SbError::invalid_input(format!(
                    "Select between 1 and {MAX_JOBS} explicit Sourcebook acquisition jobs."
                )));
            }
            job_ids.sort_unstable();
            job_ids.dedup();
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StillKeyKind {
    String,
    Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StillCursor {
    pub item_id: ItemId,
    pub key_kind: StillKeyKind,
}

impl StillCursor {
    fn check(&self) -> Result<(), SbError> {
        if self.key_kind == StillKeyKind::Uuid
            && !uuid::Uuid::parse_str(self.item_id.as_str())
                .is_ok_and(|id| id.to_string() == self.item_id.as_str())
        {
            return Err(SbError::invalid_input(
                "The still membership cursor has an invalid record key.",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StillManifest {
    version: u8,
    workspace: ItemId,
    cutoff_ms: i64,
    upper: Option<StillCursor>,
    scope: StillScope,
}

impl StillManifest {
    pub fn workspace(&self) -> &str {
        self.workspace.as_str()
    }

    pub fn scope(&self) -> &StillScope {
        &self.scope
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StillDisposition {
    Ready,
    Unavailable,
    Changed,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillSourceStamp {
    pub content_sha256: String,
    pub source_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillMember {
    pub item_id: ItemId,
    pub source: Option<StillSourceStamp>,
    pub disposition: StillDisposition,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StillPage {
    pub members: Vec<StillMember>,
    /// Exclusive cursor. A page may advance even when it contains no members.
    pub next: Option<StillCursor>,
}

const FENCE_SQL: &str = "
SELECT <string>store_id AS workspace, time::millis(time::now()) AS cutoff_ms,
    (SELECT <string>record::id(id) AS item_id, type::of(record::id(id)) AS key_kind
     FROM sb_item ORDER BY id DESC LIMIT 1)[0] AS upper
FROM ONLY type::record('sb_meta', 'store') WHERE store_id != NONE;";

#[derive(Deserialize)]
struct Fence {
    workspace: ItemId,
    cutoff_ms: i64,
    upper: Option<StillCursor>,
}

/// A finite record and arrival fence. Mutable source facts are read while materializing
/// pages and checked again at analysis; the fence does not hold a database snapshot open.
pub fn freeze(port: &dyn StorePort, mut scope: StillScope) -> Result<StillManifest, SbError> {
    scope.normalize()?;
    let fence: Option<Fence> = read_store_rows(port, FENCE_SQL, json!({}))?;
    let fence = fence.ok_or_else(|| {
        SbError::new(
            ErrorCode::NotReady,
            "The Sourcebook workspace is not available.",
        )
    })?;
    Ok(StillManifest {
        version: 1,
        workspace: fence.workspace,
        cutoff_ms: fence.cutoff_ms,
        upper: fence.upper,
        scope,
    })
}

const PAGE_SQL: &str = r#"
LET $key = |$cursor| IF $cursor.key_kind = 'uuid' { <uuid>string::slice($cursor.value, 1) }
    ELSE { string::slice($cursor.value, 1) };
LET $jobs = $job_texts.map(|$value| string::slice($value, 1));
RETURN IF (SELECT VALUE <string>store_id FROM ONLY type::record('sb_meta', 'store')) != string::slice($workspace, 1) { NULL }
ELSE IF $upper = NULL OR $after = $upper { [] }
ELSE {
    LET $end = $key($upper);
    LET $rows = IF $after = NULL {
        (SELECT id, item_id, hash, rev, removed, created_at_ms, updated_at_ms
            FROM type::record('sb_item', ..=$end) LIMIT $limit);
    } ELSE {
        LET $start = $key($after);
        (SELECT id, item_id, hash, rev, removed, created_at_ms, updated_at_ms
            FROM type::record('sb_item', $start>..=$end) LIMIT $limit);
    };
    RETURN $rows.map(|$row| {
        LET $native = record::id($row.id);
        LET $item = <string>$native;
        LET $kind = type::of($native);
        LET $alternate = IF $kind = 'uuid' { $item }
            ELSE IF string::is_uuid($item) AND <string>(<uuid>$item) = $item { <uuid>$item }
            ELSE { $native };
        LET $keys = [$native, $alternate];
        LET $duplicate = IF $native != $alternate {
            (SELECT VALUE id FROM ONLY type::record('sb_item', $alternate)) != NONE
        } ELSE { false };
        LET $library = (SELECT file_status, media_path, video_codec, audio_codec FROM ONLY type::record('library_item', $native))
            ?? (IF $native != $alternate {
                (SELECT file_status, media_path, video_codec, audio_codec FROM ONLY type::record('library_item', $alternate));
            } ELSE { NONE });
        LET $original = IF $row.hash != NONE AND $row.hash != NULL {
            (SELECT `type` AS file_type, created_at_ms, updated_at_ms FROM sb_fetched WITH INDEX idx_sb_fetched_scrape
                WHERE scrape_id = $row.hash AND state = 'registered' AND how = 'stored'
                AND <string>item_id = $item ORDER BY id LIMIT 1)[0];
        } ELSE { NONE };
        LET $cohort = IF $jobs != [] {
            (SELECT scrape_id, `type` AS file_type, created_at_ms, updated_at_ms FROM sb_fetched WITH INDEX idx_sb_fetched_still_item
                WHERE item_id IN $keys AND <string>job_id IN $jobs
                AND ((state = 'registered' AND how = 'stored') OR (state = 'second_find' AND how = 'second_find'))
                AND (created_at_ms = NONE OR created_at_ms = NULL OR created_at_ms < $cutoff_ms)
                ORDER BY id LIMIT 1)[0];
        } ELSE { NONE };
        LET $lineage = IF ($row.hash = NONE OR $row.hash = NULL) AND $cohort = NONE {
            (SELECT `type` AS file_type, created_at_ms, updated_at_ms FROM sb_fetched WITH INDEX idx_sb_fetched_still_item
                WHERE item_id IN $keys
                AND ((state = 'registered' AND how = 'stored') OR (state = 'second_find' AND how = 'second_find'))
                AND (created_at_ms = NONE OR created_at_ms = NULL OR created_at_ms < $cutoff_ms)
                ORDER BY id LIMIT 1)[0];
        } ELSE { NONE };
        RETURN {
            cursor: { item_id: $item, key_kind: $kind }, duplicate: $duplicate,
            recorded_id: IF $row.item_id = NONE OR $row.item_id = NULL { NONE } ELSE { <string>$row.item_id },
            hash: $row.hash, rev: $row.rev, removed: $row.removed, created_at_ms: $row.created_at_ms,
            updated_at_ms: $row.updated_at_ms, library: $library, original: $original, cohort: $cohort, lineage: $lineage
        };
    });
};"#;

#[derive(Deserialize)]
struct RawRow {
    cursor: StillCursor,
    duplicate: bool,
    recorded_id: Option<String>,
    hash: Option<String>,
    rev: Option<u64>,
    removed: Option<bool>,
    created_at_ms: Option<i64>,
    updated_at_ms: Option<i64>,
    library: Option<LibraryFacts>,
    original: Option<CaptureFacts>,
    cohort: Option<CaptureFacts>,
    lineage: Option<CaptureFacts>,
}

#[derive(Deserialize)]
struct LibraryFacts {
    file_status: Option<String>,
    media_path: Option<String>,
    video_codec: Option<String>,
    audio_codec: Option<String>,
}

#[derive(Deserialize)]
struct CaptureFacts {
    scrape_id: Option<String>,
    file_type: Option<String>,
    created_at_ms: Option<i64>,
    updated_at_ms: Option<i64>,
}

impl CaptureFacts {
    fn is_still(&self) -> bool {
        self.file_type
            .as_deref()
            .is_some_and(|kind| IMAGE_EXTENSIONS.contains(&kind))
    }

    fn changed_after(&self, cutoff_ms: i64) -> bool {
        self.created_at_ms
            .is_some_and(|created| created >= cutoff_ms)
            || self
                .updated_at_ms
                .is_some_and(|updated| updated >= cutoff_ms)
    }

    fn has_timestamps(&self) -> bool {
        self.created_at_ms.is_some() && self.updated_at_ms.is_some()
    }
}

fn cursor_parameter(cursor: Option<&StillCursor>) -> serde_json::Value {
    cursor.map_or(
        serde_json::Value::Null,
        |cursor| json!({"value": text(cursor.item_id.as_str()), "key_kind": cursor.key_kind}),
    )
}

/// Reads at most `limit` candidate keys and one lookahead, including excluded candidates in
/// cursor advancement. Neither the gallery's availability filter nor a UI page is an input.
pub fn page(
    port: &dyn StorePort,
    manifest: &StillManifest,
    after: Option<&StillCursor>,
    limit: u32,
) -> Result<StillPage, SbError> {
    if manifest.version != 1 {
        return Err(SbError::invalid_input("This still manifest version cannot be resumed."));
    }
    if limit == 0 || limit > MAX_PAGE_KEYS {
        return Err(SbError::invalid_input(format!(
            "Read between 1 and {MAX_PAGE_KEYS} still membership keys at a time."
        )));
    }
    if let Some(cursor) = after {
        cursor.check()?;
    }
    if let Some(cursor) = &manifest.upper {
        cursor.check()?;
    }
    let mut scope = manifest.scope.clone();
    scope.normalize()?;
    let job_texts = match &scope {
        StillScope::All => Vec::new(),
        StillScope::AcquisitionJobs { job_ids } => {
            job_ids.iter().map(|id| text(id.as_str())).collect()
        }
    };
    let rows: Option<Vec<RawRow>> = read_store_rows(
        port,
        PAGE_SQL,
        json!({
            "workspace": text(manifest.workspace()), "upper": cursor_parameter(manifest.upper.as_ref()),
            "after": cursor_parameter(after), "limit": limit + 1, "cutoff_ms": manifest.cutoff_ms,
            "job_texts": job_texts,
        }),
    )?;
    let mut rows = rows.ok_or_else(|| {
        SbError::new(
            ErrorCode::RevConflict,
            "The still manifest belongs to a different Sourcebook workspace.",
        )
    })?;
    let page_len = limit as usize;
    let next = if rows.len() > page_len {
        rows.truncate(page_len);
        rows.last().map(|row| row.cursor.clone())
    } else {
        None
    };
    let mut members = Vec::new();
    for row in rows {
        if let Some(member) = member(row, manifest.cutoff_ms, !job_texts.is_empty())? {
            members.push(member);
        }
    }
    Ok(StillPage { members, next })
}

fn member(
    row: RawRow,
    cutoff_ms: i64,
    scope_is_cohort: bool,
) -> Result<Option<StillMember>, SbError> {
    if row.duplicate
        || row
            .recorded_id
            .as_deref()
            .is_some_and(|id| id != row.cursor.item_id.as_str())
    {
        return Err(SbError::new(
            ErrorCode::StoreRefused,
            "Sourcebook has conflicting records for one still item id.",
        ));
    }
    if row
        .created_at_ms
        .is_some_and(|created| created >= cutoff_ms)
        || (scope_is_cohort && row.cohort.is_none())
        || (row.hash.is_none() && row.cohort.is_none() && row.lineage.is_none())
    {
        return Ok(None);
    }
    let stored_still = row.original.as_ref().is_some_and(CaptureFacts::is_still);
    let cohort_still = row.cohort.as_ref().is_some_and(CaptureFacts::is_still);
    let lineage_still = row.lineage.as_ref().is_some_and(CaptureFacts::is_still);
    let kind = row.library.as_ref().map(|library| {
        media_kind(
            library.media_path.as_deref().unwrap_or_default(),
            false,
            library
                .video_codec
                .as_ref()
                .is_some_and(|codec| !codec.is_empty()),
            library
                .audio_codec
                .as_ref()
                .is_some_and(|codec| !codec.is_empty()),
        )
    });
    let library_non_still = matches!(kind, Some(Kind::Video | Kind::Audio));
    if library_non_still && !stored_still && !cohort_still && !lineage_still {
        return Ok(None);
    }
    let source = row.hash.filter(|hash| is_digest(hash)).zip(row.rev).map(
        |(content_sha256, source_revision)| StillSourceStamp {
            content_sha256,
            source_revision,
        },
    );
    let changed = row
        .updated_at_ms
        .is_some_and(|updated| updated >= cutoff_ms)
        || row
            .original
            .as_ref()
            .is_some_and(|capture| capture.changed_after(cutoff_ms))
        || row.cohort.as_ref().is_some_and(|capture| {
            capture.changed_after(cutoff_ms)
                || capture
                    .scrape_id
                    .as_ref()
                    .zip(source.as_ref())
                    .is_some_and(|(capture_hash, stamp)| *capture_hash != stamp.content_sha256)
        });
    let available = row
        .library
        .as_ref()
        .and_then(|library| library.file_status.as_deref())
        == Some("available");
    let has_times = row.created_at_ms.is_some()
        && row.updated_at_ms.is_some()
        && row
            .original
            .as_ref()
            .is_some_and(CaptureFacts::has_timestamps)
        && row.cohort.as_ref().is_none_or(CaptureFacts::has_timestamps);
    let disposition = if changed || (stored_still && library_non_still) {
        StillDisposition::Changed
    } else if row.removed == Some(true) || !available {
        StillDisposition::Unavailable
    } else if !stored_still || source.is_none() || !has_times {
        StillDisposition::Unverified
    } else {
        StillDisposition::Ready
    };
    Ok(Some(StillMember {
        item_id: row.cursor.item_id,
        source,
        disposition,
    }))
}
