use std::collections::HashSet;
use std::io::Read;
use std::time::Instant;

use crate::paths::AppPaths;
use crate::{EngineError, Result};
use serde::Serialize;

#[cfg(not(feature = "surreal_only"))]
#[path = "subscription_thumbnails_sqlite.rs"]
mod sqlite;
#[cfg(not(feature = "surreal_only"))]
pub use sqlite::*;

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
