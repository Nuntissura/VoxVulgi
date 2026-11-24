use std::collections::HashSet;
use std::io::Read;
use std::time::Instant;

use crate::{db, paths::AppPaths, EngineError, Result};
use serde::Serialize;

pub const MAX_PROJECTION_IDS: usize = 100;
pub const MAX_THUMBNAIL_BYTES: usize = 256 * 1024;
pub const MAX_BATCH_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThumbnailStatus {
    Cached,
    Missing,
    Busy,
    TooLarge,
    Unavailable,
    TimedOut,
}

#[derive(Debug)]
pub struct CachedThumbnail {
    pub subscription_id: String,
    pub item_id: Option<String>,
    pub status: ThumbnailStatus,
    pub bytes: Option<Vec<u8>>,
}

pub fn normalized_ids(ids: &[String], maximum: usize) -> Result<Vec<String>> {
    if ids.len() > maximum {
        return Err(EngineError::InstallFailed(format!(
            "At most {maximum} subscription thumbnails may be requested."
        )));
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for id in ids {
        let id = id.trim();
        if id.is_empty() || id.len() > 128 {
            return Err(EngineError::InstallFailed(
                "Invalid subscription identifier.".into(),
            ));
        }
        if seen.insert(id.to_owned()) {
            result.push(id.to_owned());
        }
    }
    Ok(result)
}

// Only canonical membership determines ownership; stored thumbnail paths are eligibility
// metadata, never filesystem read targets. The read permit ends before cache I/O.
pub fn project(paths: &AppPaths, ids: &[String]) -> Result<Vec<(String, Option<String>)>> {
    let ids = normalized_ids(ids, MAX_PROJECTION_IDS)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let conn = db::open_readonly(paths)?;
    let requested = (0..ids.len()).map(|_| "(?)").collect::<Vec<_>>().join(",");
    let sql = format!(
        r#"
WITH requested(id) AS (VALUES {requested}), ranked AS (
 SELECT m.source_subscription_id, l.id,
 ROW_NUMBER() OVER (PARTITION BY m.source_subscription_id ORDER BY l.created_at_ms DESC,l.id ASC) AS position
 FROM requested r
 CROSS JOIN youtube_subscription s ON s.id=r.id
 CROSS JOIN media_source_membership m INDEXED BY idx_media_source_membership_subscription_service_media
   ON m.source_subscription_id=s.id AND m.service='youtube'
 JOIN media_source_identity i ON i.service=m.service AND i.media_id=m.media_id
 JOIN library_item l ON l.id=i.library_item_id
 WHERE l.file_status='available' AND l.thumbnail_path IS NOT NULL AND TRIM(l.thumbnail_path)<>''
)
SELECT r.id, ranked.id FROM requested r LEFT JOIN ranked
 ON ranked.source_subscription_id=r.id AND ranked.position=1
"#
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(ids.iter()), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn canonical_item_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id)
        .map(|parsed| parsed.hyphenated().to_string().eq_ignore_ascii_case(id))
        .unwrap_or(false)
}

pub fn read_cached(
    paths: &AppPaths,
    projection: Vec<(String, Option<String>)>,
    deadline: Instant,
) -> Vec<CachedThumbnail> {
    let mut total = 0;
    projection
        .into_iter()
        .map(|(subscription_id, item_id)| {
            let mut output = CachedThumbnail {
                subscription_id,
                item_id,
                status: ThumbnailStatus::Missing,
                bytes: None,
            };
            if Instant::now() >= deadline {
                output.status = ThumbnailStatus::TimedOut;
                return output;
            }
            let Some(id) = output.item_id.as_deref() else {
                return output;
            };
            if !canonical_item_id(id) {
                output.status = ThumbnailStatus::Unavailable;
                return output;
            }
            let path = paths.thumbnail_cache_dir().join(format!("{id}.jpg"));
            let mut file = match std::fs::File::open(path) {
                Ok(file) => file.take((MAX_THUMBNAIL_BYTES + 1) as u64),
                Err(error) => {
                    output.status = if error.kind() == std::io::ErrorKind::NotFound {
                        ThumbnailStatus::Missing
                    } else {
                        ThumbnailStatus::Unavailable
                    };
                    return output;
                }
            };
            let mut bytes = Vec::new();
            let read = file.read_to_end(&mut bytes);
            if Instant::now() >= deadline {
                output.status = ThumbnailStatus::TimedOut;
                return output;
            }
            if read.is_err() {
                output.status = ThumbnailStatus::Unavailable;
                return output;
            }
            if bytes.len() > MAX_THUMBNAIL_BYTES || total + bytes.len() > MAX_BATCH_BYTES {
                output.status = ThumbnailStatus::TooLarge;
                return output;
            }
            if !bytes.starts_with(&[0xff, 0xd8, 0xff]) || !bytes.ends_with(&[0xff, 0xd9]) {
                output.status = ThumbnailStatus::Unavailable;
                return output;
            }
            total += bytes.len();
            output.status = ThumbnailStatus::Cached;
            output.bytes = Some(bytes);
            output
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn projection_uses_canonical_membership_and_available_newest_item() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(temp.path().join("app"));
        db::ensure_schema(&paths).unwrap();
        {
            let conn = db::write_context(&paths).unwrap();
            conn.execute_batch("INSERT INTO youtube_subscription(id,title,source_url,folder_map,created_at_ms,updated_at_ms) VALUES('source','source','https://example.test/source','source',1,1);
INSERT INTO library_item(id,created_at_ms,source_type,source_uri,title,media_path,thumbnail_path,file_status) VALUES
('old',1,'url','a','a','unreachable-media','unreachable-cache','available'),
('new',2,'url','b','b','unreachable-media','unreachable-cache','available'),
('deleted',3,'url','c','c','unreachable-media','unreachable-cache','deleted'),
('wrong-provider',4,'url','d','d','unreachable-media','unreachable-cache','available');").unwrap();
            for (id, service) in [
                ("old", "youtube"),
                ("new", "youtube"),
                ("deleted", "youtube"),
                ("wrong-provider", "instagram"),
            ] {
                conn.execute("INSERT INTO media_source_identity(service,media_id,canonical_url,library_item_id,created_at_ms,updated_at_ms) VALUES(?1,?2,?2,?2,1,1)",rusqlite::params![service,id]).unwrap();
                conn.execute("INSERT INTO media_source_membership(service,media_id,source_subscription_id,source_kind,source_url_snapshot,source_title_snapshot,evidence_kind,created_at_ms,updated_at_ms) VALUES(?1,?2,'source','channel','','','test',1,1)",rusqlite::params![service,id]).unwrap();
            }
        }
        let rows = project(&paths, &["source".into(), "unknown".into()]).unwrap();
        assert_eq!(
            rows,
            vec![
                ("source".into(), Some("new".into())),
                ("unknown".into(), None)
            ]
        );
        assert!(project(&paths, &vec!["a".into(); 101]).is_err());
    }
    #[test]
    fn cached_reads_are_bounded_and_never_follow_metadata_paths() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(temp.path().join("app"));
        std::fs::create_dir_all(paths.thumbnail_cache_dir()).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let path = paths.thumbnail_cache_dir().join(format!("{id}.jpg"));
        let run = || {
            read_cached(
                &paths,
                vec![("source".into(), Some(id.clone()))],
                Instant::now() + Duration::from_secs(1),
            )
            .remove(0)
        };
        assert_eq!(run().status, ThumbnailStatus::Missing);
        std::fs::write(&path, [0xff, 0xd8, 0xff, 0, 0xff, 0xd9]).unwrap();
        assert_eq!(run().status, ThumbnailStatus::Cached);
        std::fs::write(&path, vec![0; MAX_THUMBNAIL_BYTES + 1]).unwrap();
        assert_eq!(run().status, ThumbnailStatus::TooLarge);
        std::fs::write(&path, b"not an image").unwrap();
        assert_eq!(run().status, ThumbnailStatus::Unavailable);
        assert_eq!(
            read_cached(
                &paths,
                vec![("s".into(), Some("../foreign".into()))],
                Instant::now() + Duration::from_secs(1)
            )[0]
            .status,
            ThumbnailStatus::Unavailable
        );
        assert_eq!(
            read_cached(&paths, vec![("s".into(), Some(id))], Instant::now())[0].status,
            ThumbnailStatus::TimedOut
        );
    }
    #[test]
    fn total_payload_cap_is_enforced() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(temp.path().join("app"));
        std::fs::create_dir_all(paths.thumbnail_cache_dir()).unwrap();
        let mut bytes = vec![0; MAX_THUMBNAIL_BYTES];
        bytes[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
        bytes[MAX_THUMBNAIL_BYTES - 2..].copy_from_slice(&[0xff, 0xd9]);
        let ids = (0..9)
            .map(|_| {
                let id = uuid::Uuid::new_v4().to_string();
                std::fs::write(
                    paths.thumbnail_cache_dir().join(format!("{id}.jpg")),
                    &bytes,
                )
                .unwrap();
                (id.clone(), Some(id))
            })
            .collect();
        let rows = read_cached(&paths, ids, Instant::now() + Duration::from_secs(2));
        assert_eq!(
            rows.iter()
                .filter(|r| r.status == ThumbnailStatus::Cached)
                .count(),
            8
        );
        assert_eq!(rows[8].status, ThumbnailStatus::TooLarge);
    }
}
