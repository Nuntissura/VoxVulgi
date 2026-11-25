

use crate::library::CanonicalMediaSource;
use crate::paths::AppPaths;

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
