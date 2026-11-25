//! Explicit disposable install proof; never selected implicitly by runtime mode.
use super::*;
use std::path::PathBuf;

#[cfg(windows)]
pub(super) struct InstallProof {
    root: PathBuf,
    nonce: String,
    directory: std::fs::File,
    identity: OfflineProofDirectoryIdentity,
    _exclusive_owner: std::fs::File,
    active_install: AtomicBool,
    phase2_submission: AtomicBool,
    original_owner_sha256: String,
    original_owner_pid: u32,
    reattached: bool,
    workflow: bool,
}
#[cfg(not(windows))]
#[derive(Debug)]
pub(super) struct InstallProof;

#[cfg(windows)]
impl std::fmt::Debug for InstallProof {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallProof").field("physical_identity", &self.identity)
            .field("nonce", &"<redacted>").finish_non_exhaustive()
    }
}

#[cfg(windows)]
impl InstallProof {
    pub(super) fn provenance(&self) -> serde_json::Value {
        serde_json::json!({"reattached":self.reattached,"workflow":self.workflow,
            "purpose":if self.workflow {"private original product workflows; installer bridge commands refused"} else {"original guarded installer proof"},"original_owner_pid":self.original_owner_pid,
            "current_owner_pid":std::process::id(),"original_owner_sha256":self.original_owner_sha256,
            "physical_root":self.root,"nonce":self.nonce,"volume_serial":self.identity.volume_serial,"file_id":self.identity.file_id,
            "configuration_only":true,
            "original_source_and_executable":"not recorded in owner marker; reconcile original launch and Update receipts independently"})
    }
}
#[cfg(not(windows))]
impl InstallProof {
    pub(super) fn interrupted_recovery_ready(&self,_:&AppPaths,_:&str,_:&str)->Result<u32,String>{Err("Install proof requires Windows".into())}
    pub(super) fn provenance(&self) -> serde_json::Value { serde_json::Value::Null }
    pub(super) fn start_explicit_runner(self:&Arc<Self>, _: &AppPaths, _: Arc<AtomicBool>) -> voxvulgi_engine::Result<jobs::JobRunnerHandle> {Err(voxvulgi_engine::EngineError::InstallFailed("Install proof requires Windows".into()))}
    pub(super) fn nonce_for_internal_admission(&self) -> String { String::new() }
    pub(super) fn acquire_phase2_submission(self: &Arc<Self>, _: &AppPaths, _: Option<&str>) -> Result<Phase2SubmissionPermit,String> { Err("Install proof requires Windows".into()) }
    pub(super) fn phase2_admission_ready(&self, _: &AppPaths, _: &str) -> Result<(),String> { Err("Install proof requires Windows".into()) }
    pub(super) fn revalidate(&self, _: &AppPaths, _: &str) -> Result<(), String> { Err("Install proof requires Windows".into()) }
    pub(super) fn revalidate_fast(&self, _: &AppPaths, _: &str) -> Result<(), String> { Err("Install proof requires Windows".into()) }
    pub(super) fn runner_guard(self: &Arc<Self>, _: Arc<AtomicBool>) -> jobs::InstallProofDispatchGuard {
        jobs::InstallProofDispatchGuard {
            check:Arc::new(|_,_|Err(voxvulgi_engine::EngineError::InstallFailed("Install proof requires Windows".into()))),
            targets:Arc::new(|_,_|Err(voxvulgi_engine::EngineError::InstallFailed("Install proof requires Windows".into()))),
            enter:Arc::new(|_,_|Err(voxvulgi_engine::EngineError::InstallFailed("Install proof requires Windows".into()))),
        }
    }
    pub(super) fn acquire(self: &Arc<Self>, _: &AppPaths, _: &str) -> Result<InstallProofPermit,String> { Err("Install proof requires Windows".into()) }
}
