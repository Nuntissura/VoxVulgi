use std::time::{SystemTime, UNIX_EPOCH};


use crate::library::CanonicalMediaSource;
use crate::paths::AppPaths;

#[cfg(not(feature = "surreal_only"))]
#[path = "image_library_sqlite.rs"]
mod sqlite;

struct ActiveCandidate {
    source: CanonicalMediaSource,
}

pub struct ImageLibraryAcquisition {
    paths: AppPaths,
    job_id: String,
    batch_id: Option<String>,
    subscription_id: Option<String>,
    active: Option<ActiveCandidate>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}
