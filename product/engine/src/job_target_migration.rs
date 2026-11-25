//! WP-0321 S6: collapses `download_direct_url` job history from one row per attempt to one
//! durable row per video (`job.target_key`) with a bounded (`JOB_ATTEMPT_HISTORY_LIMIT`) archived
//! attempt history in `job_attempt`. Schema DDL and the pre-migration backup hook live in
//! `db.rs`'s `apply_schema_v58` (consistent with every other versioned migration); this module
//! holds the key derivation and the dedupe/repoint/archive logic that both the migration and,
//! eventually, the group-B enqueue path (`jobs.rs`) share.
//!
//! Design: `governance/workflow/work_packets/WP-0321_SIMPLIFICATION_PASS_v1_REFINEMENT.md`
//! topic `s6-design`.


pub use crate::jobs::download_target_key;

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
