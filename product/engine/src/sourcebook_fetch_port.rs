//! WP-0367: the Sourcebook ports the host installs into the engine. The engine names no
//! Sourcebook crate but `voxvulgi_kernel`; the guarded HTTP client stays behind `FetchPort`.

use std::sync::{Arc, RwLock};
use voxvulgi_kernel::fetch::{
    CapturePort, FetchFailure, FetchPort, FetchReply, FetchStop, RequestKind, StopReason,
};

/// The owner mark a Sourcebook job carries in its params (`sb_owner`).
pub const SOURCEBOOK_OWNER: &str = "sourcebook";

/// The fetch port (gates) and the capture port (host) of a Sourcebook-owned job.
pub struct SourcebookPorts {
    pub fetch: Arc<dyn FetchPort>,
    pub capture: Arc<dyn CapturePort>,
}

static INSTALLED: RwLock<Option<Arc<SourcebookPorts>>> = RwLock::new(None);

/// Installs the ports; a later install replaces an earlier one.
pub fn install(ports: SourcebookPorts) {
    let mut slot = INSTALLED.write().unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = Some(Arc::new(ports));
}

/// The installed ports, if any.
pub fn installed() -> Option<Arc<SourcebookPorts>> {
    INSTALLED.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// The fetch port of a profile without installed ports: every Sourcebook job stops at its start
/// with nothing fetched (fail closed). Its other methods are never reached.
pub(crate) struct Unavailable;

const UNAVAILABLE: &str = "Sourcebook fetching is not available in this profile; the job fetched nothing.";

fn unavailable() -> FetchFailure {
    FetchFailure::Stop(FetchStop {
        reason: StopReason::Failed,
        host: String::new(),
        wake_at_ms: None,
        rule: None,
        sentence: UNAVAILABLE.to_owned(),
    })
}

impl FetchPort for Unavailable {
    fn client_name(&self) -> String {
        String::new()
    }
    fn job_start(&self, _: &str, _: &dyn Fn() -> bool) -> Result<(), FetchFailure> {
        Err(unavailable())
    }
    fn get(&self, _: &str, _: &str, _: RequestKind, _: &dyn Fn() -> bool) -> Result<FetchReply, FetchFailure> {
        Err(unavailable())
    }
    fn check_picture(&self, _: &FetchReply) -> Result<(), FetchFailure> {
        Err(unavailable())
    }
    fn page_seen(&self, _: &str, _: &str, _: usize, _: usize, _: bool, _: bool) -> Result<(), FetchFailure> {
        Err(unavailable())
    }
    fn job_end(&self, _: &str, _: Option<&FetchStop>) {}
}
