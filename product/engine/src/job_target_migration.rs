//! WP-0321 S6: collapses `download_direct_url` job history from one row per attempt to one
//! durable row per video (`job.target_key`) with a bounded (`JOB_ATTEMPT_HISTORY_LIMIT`) archived
//! attempt history in `job_attempt`. Schema DDL and the pre-migration backup hook live in
//! `db.rs`'s `apply_schema_v58` (consistent with every other versioned migration); this module
//! holds the key derivation and the dedupe/repoint/archive logic that both the migration and,
//! eventually, the group-B enqueue path (`jobs.rs`) share.
//!
//! Design: `governance/workflow/work_packets/WP-0321_SIMPLIFICATION_PASS_v1_REFINEMENT.md`
//! topic `s6-design`.


#[path = "job_target_migration_sqlite.rs"]
mod sqlite;
pub use sqlite::*;

/// `download_direct_url` job-target identity key: `"download_direct_url:<service>:<media_id>"`,
/// 1:1 with `media_source_identity(service, media_id)`. Prefers `canonical_source_url` (the
/// stable provider page/asset identity) over `url` (which may be an expiring signed CDN URL);
/// falls back to `url` when no canonical URL is recorded. Returns `None` when neither string
/// resolves to a canonical media identity (e.g. an unrecognized host or unparseable URL) — such
/// rows keep a `NULL` target_key and are left out of the one-row-per-video collapse.
pub fn download_target_key(url: &str, canonical_source_url: Option<&str>) -> Option<String> {
    let source = canonical_source_url
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(url);
    let canonical = crate::library::canonical_media_source(source)?;
    Some(format!(
        "download_direct_url:{}:{}",
        canonical.service, canonical.media_id
    ))
}

/// Minimal local mirror of `jobs.rs::DownloadDirectUrlParams` — only the two fields the target
/// key derivation needs. `jobs.rs` is owned by S6 group B for this work packet, so this struct is
/// deliberately independent rather than importing a `pub(crate)` type from it; unknown fields in
/// the real params JSON are ignored by default (no `deny_unknown_fields`).
#[derive(Debug, Clone, serde::Deserialize)]
struct DownloadDirectUrlParamsKeyFields {
    url: String,
    #[serde(default)]
    canonical_source_url: Option<String>,
}

struct CandidateRow {
    id: String,
    status: String,
    created_at_ms: i64,
    finished_at_ms: Option<i64>,
}

/// Survivor precedence: the identity's recorded active job if it is still queued/running, else
/// any running row, else the oldest queued row, else the newest terminal row (by
/// `COALESCE(finished_at_ms, created_at_ms)`).
fn pick_survivor<'a>(rows: &'a [CandidateRow], active_job_id: Option<&str>) -> &'a str {
    if let Some(active_id) = active_job_id {
        if let Some(row) = rows
            .iter()
            .find(|row| row.id == active_id && (row.status == "queued" || row.status == "running"))
        {
            return &row.id;
        }
    }
    if let Some(row) = rows.iter().find(|row| row.status == "running") {
        return &row.id;
    }
    if let Some(row) = rows
        .iter()
        .filter(|row| row.status == "queued")
        .min_by_key(|row| row.created_at_ms)
    {
        return &row.id;
    }
    rows.iter()
        .max_by_key(|row| row.finished_at_ms.unwrap_or(row.created_at_ms))
        .map(|row| row.id.as_str())
        .unwrap_or(rows[0].id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_target_key_matches_media_source_identity() {
        assert_eq!(
            download_target_key("https://www.youtube.com/watch?v=abc123DEF45", None),
            Some("download_direct_url:youtube:abc123DEF45".to_string())
        );
        assert_eq!(
            download_target_key(
                "https://rr1---sn-abc.googlevideo.com/videoplayback?expire=1",
                Some("https://www.youtube.com/watch?v=abc123DEF45"),
            ),
            Some("download_direct_url:youtube:abc123DEF45".to_string())
        );
        assert_eq!(
            download_target_key("not a url at all", None),
            None,
            "unparseable input must yield no key"
        );
    }

}
