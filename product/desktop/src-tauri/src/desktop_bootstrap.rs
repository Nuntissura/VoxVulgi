use serde::Serialize;
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DesktopBootstrapPhase {
    VerifyingRuntime,
    InitializingDatabase,
    Ready,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct DesktopBootstrapStatus {
    pub phase: DesktopBootstrapPhase,
    pub error: Option<String>,
}

pub(super) struct DesktopBootstrap {
    status: Mutex<DesktopBootstrapStatus>,
}

impl DesktopBootstrap {
    pub fn new() -> Self {
        Self { status: Mutex::new(DesktopBootstrapStatus { phase: DesktopBootstrapPhase::VerifyingRuntime, error: None }) }
    }

    pub fn snapshot(&self) -> DesktopBootstrapStatus {
        self.status.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    // WP-0354 MT-04: only the SQLite startup asks this; the state-machine tests below use it in both flavours.
    #[cfg(any(test, not(feature = "surreal_desktop_build")))]
    pub fn may_continue(&self) -> bool {
        self.snapshot().phase == DesktopBootstrapPhase::VerifyingRuntime
    }

    pub fn begin_database_initialization(&self) -> bool {
        let mut status = self.status.lock().unwrap_or_else(|p| p.into_inner());
        if status.phase != DesktopBootstrapPhase::VerifyingRuntime { return false; }
        status.phase = DesktopBootstrapPhase::InitializingDatabase;
        true
    }

    pub fn mark_ready(&self) -> bool {
        let mut status = self.status.lock().unwrap_or_else(|p| p.into_inner());
        if status.phase != DesktopBootstrapPhase::InitializingDatabase { return false; }
        status.phase = DesktopBootstrapPhase::Ready;
        true
    }

    pub fn fail(&self, error: String) {
        let mut status = self.status.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(status.phase, DesktopBootstrapPhase::Cancelled | DesktopBootstrapPhase::Ready) { return; }
        status.phase = DesktopBootstrapPhase::Failed;
        status.error = Some(error);
    }

    pub fn cancel(&self) {
        let mut status = self.status.lock().unwrap_or_else(|p| p.into_inner());
        status.phase = DesktopBootstrapPhase::Cancelled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_bootstrap_requires_verification_then_database_before_ready() {
        let state = DesktopBootstrap::new();
        assert_eq!(state.snapshot().phase, DesktopBootstrapPhase::VerifyingRuntime);
        assert!(!state.mark_ready());
        assert!(state.may_continue());
        assert!(state.begin_database_initialization());
        assert!(!state.begin_database_initialization());
        assert!(!state.may_continue());
        assert!(state.mark_ready());
        assert_eq!(state.snapshot().phase, DesktopBootstrapPhase::Ready);
    }

    #[test]
    fn desktop_bootstrap_cancelled_worker_cannot_publish_or_restart() {
        for initializing in [false, true] {
            let state = DesktopBootstrap::new();
            if initializing { assert!(state.begin_database_initialization()); }
            state.cancel();
            assert!(!state.may_continue());
            assert!(!state.begin_database_initialization());
            assert!(!state.mark_ready());
            state.fail("late worker result".to_string());
            assert_eq!(state.snapshot().phase, DesktopBootstrapPhase::Cancelled);
        }
    }

    #[test]
    fn desktop_bootstrap_failure_is_terminal_and_typed() {
        let state = DesktopBootstrap::new();
        state.fail("Required runtime file hash mismatch".to_string());
        assert_eq!(state.snapshot().phase, DesktopBootstrapPhase::Failed);
        assert_eq!(state.snapshot().error.as_deref(), Some("Required runtime file hash mismatch"));
        assert!(!state.may_continue());
        assert!(!state.begin_database_initialization());
        assert!(!state.mark_ready());
    }
}
