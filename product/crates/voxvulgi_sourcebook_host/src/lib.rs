//! Sourcebook host (WP-0359): the only crate that names the engine. It runs the schema step after
//! database readiness, the startup repair of the safety copy, the save sequence, the one command
//! registry behind `/agent/command` and the window command `sourcebook_invoke`, the gallery's
//! index-backed page and count queries, register-by-hash and the proof lock hold.
//!
//! Every store request goes through `voxvulgi_kernel::StorePort` (implemented for the engine's
//! store client in `product/engine/src/sourcebook_port.rs`); the engine's own library calls are
//! used only to hydrate gallery rows exactly as the gallery shows them today, for Find, and to
//! import a file in register-by-hash.
//!
//! WP-0364 adds the store binding of the safety copy (`binding`), the run table of restore,
//! preview, Facial and upkeep runs (`runs`), the restore crate's host side (`restore_host`), the
//! Facial folder (`facial`) and the daily upkeep with its shutdown window (`upkeep`).
//!
//! WP-0360 adds tags and albums (`collections`) and moves the engine-free gallery plans and the
//! repair planner to `voxvulgi_sourcebook`; the host keeps the engine calls and the wiring.
//!
//! WP-0361 adds subjects, linked subscriptions and books (`subjects`): the records live in
//! `voxvulgi_subjects`; the host reads the operator's subscriptions only through the engine's four
//! public subscription read functions and never writes an archiver row.

mod adopt;
mod binding;
mod calendar;
mod collections;
mod facial;
mod fetch;
mod search;
mod gallery;
mod items;
mod journal_service;
mod storage;
mod port_ext;
mod proof;
mod register;
mod registry;
mod restore_host;
mod runs;
mod save;
mod schema;
pub mod still_membership;
mod subjects;
mod upkeep;
mod walks;
mod videos;
#[cfg(test)]
mod store_tests;

#[cfg(test)]
extern crate self as voxvulgi_sourcebook_host;

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock, Weak};
use std::thread::JoinHandle;

use serde::Serialize;
use serde_json::Value;
use voxvulgi_engine::paths::AppPaths;
use voxvulgi_engine::surreal_trial::SurrealTrial;
use voxvulgi_journal::Journal;

pub use voxvulgi_sourcebook::{face_review, face_stills, gallery_plans::{plan_statements, KIND_INDEX}};
pub use voxvulgi_kernel::ItemId;
pub use voxvulgi_annotations::facial_tag;
pub use journal_service::DataDirStatus;
pub use voxvulgi_adopt::filing;
pub use voxvulgi_kernel::store_ext::read_last as read_store_rows;
pub use voxvulgi_subjects::book_key;
pub use voxvulgi_calendar::placement::default_offset as calendar_default_offset;
pub use voxvulgi_kernel::{now_ms, when::{add_days, day_of, days_between}};
pub use voxvulgi_calendar_io::video_evidence;
pub use register::{register_by_hash, RegisterFile, RegisterOutcome};
pub use schema::{RepairReport, SchemaReport, REPAIR_BUDGET};
pub use fetch::{parse_fixture_origins, FetchSetup};
pub use voxvulgi_kernel::{
    fetch::CaptureStep, lock_order, CancelFlag, CommandDescriptor, Effect, ErrorCode, SaveGate, SbError, StoreError, StorePort,
};
pub(crate) use voxvulgi_sourcebook::save::SavesState;
pub(crate) use voxvulgi_annotations::Operations;
pub(crate) use voxvulgi_journal::canonical_sha256;

/// Which profile the app runs: the operator's installed profile, the hidden installed-layout
/// proof copy, or the isolated `--agent-headless` copy (the only one serving proof commands).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    Installed,
    InstalledProof,
    Headless,
}

impl ProfileKind {
    /// Isolated proof profiles keep every folder inside the profile.
    pub fn isolated(self) -> bool {
        self != ProfileKind::Installed
    }
}

/// `(event, details, level)` into the diagnostics trace; the shell writes it. Never note text,
/// media paths or tokens.
pub type TraceSink = Arc<dyn Fn(&str, Value, &str) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Window,
    Bridge,
}

pub struct CommandRequest {
    pub command: String,
    pub input: Value,
    pub operation_id: Option<String>,
    pub actor: String,
    pub actor_verified: bool,
    pub surface: Surface,
    pub cancel: CancelFlag,
}

pub struct Host {
    pub(crate) store: Arc<SurrealTrial>,
    pub(crate) paths: AppPaths,
    pub(crate) profile: ProfileKind,
    pub(crate) trace: TraceSink,
    pub(crate) gate: &'static SaveGate,
    pub(crate) journal: RwLock<Option<Arc<Journal>>>,
    pub(crate) saves: SavesState,
    pub(crate) operations: Operations,
    pub(crate) closing: AtomicBool,
    pub(crate) moving: AtomicBool,
    pub(crate) in_flight: AtomicUsize,
    pub(crate) mirror_stop: Arc<AtomicBool>,
    pub(crate) mirror_thread: Mutex<Option<JoinHandle<()>>>,
    pub(crate) row_counts: Mutex<BTreeMap<String, u64>>,
    pub(crate) census: gallery::CensusCache,
    pub(crate) flights: (Mutex<HashSet<String>>, Condvar),
    /// WP-0364: this host as a weak handle (runs and upkeep threads hold it).
    pub(crate) me: OnceLock<Weak<Host>>,
    pub(crate) binding: Mutex<binding::Binding>,
    pub(crate) runs: runs::RunTable,
    pub(crate) upkeep_stop: Arc<AtomicBool>,
    pub(crate) upkeep_cancel: voxvulgi_kernel::CancelFlag,
    pub(crate) upkeep_thread: Mutex<Option<JoinHandle<()>>>,
    pub(crate) started_ms: i64,
    /// WP-0361: when each subject's book last started a book-open sync (at most once per 10 minutes).
    pub(crate) book_opens: Mutex<BTreeMap<String, std::time::Instant>>,
    /// WP-0361: set by `start_upkeep` (called only where the queue runs): book-open syncs start
    /// only then, so never in Safe Mode (VV-0361-TD-015).
    pub(crate) queue_runs: AtomicBool,
    pub(crate) video_workers: OnceLock<Weak<voxvulgi_engine::surreal_trial_workers::SurrealTrialWorkers>>,
    /// WP-0367: the installed Fetcher, the capture check's unfinished flag and per-job capture counts.
    pub(crate) fetch: fetch::FetchState,
}

impl Host {
    pub fn facial_gallery_ids(&self, view: &Value, cap: usize, cancel: &CancelFlag) -> Result<(Vec<String>, bool), SbError> { gallery::view_ids(self, view, cap, cancel) }
    pub fn save_facial_tag(&self, request: &facial_tag::Change, operation: &str, actor: &str, actor_verified: bool, cancel: &CancelFlag) -> Result<facial_tag::Receipt, SbError> {
        let op = voxvulgi_kernel::OperationId::try_from(operation)?;
        let ctx = face_review::save_context(request, &op, actor, actor_verified, new_uuid());
        let plan = || facial_tag::plan(self.port(), request, &ctx, |tag| collections::link_items(self.port(), self, tag, std::slice::from_ref(&request.source.source.asset), request.linked, &Value::Null));
        match items::host_save(self, "sourcebook.facial.tag", op.as_str(), actor, 1, cancel, plan, save::OnStale::Conflict)? {
            save::SaveResult::Stored(value) => facial_tag::decode_receipt(value),
            save::SaveResult::Applied { .. } => facial_tag::read_receipt(self.port(), &ctx.op_id, actor)?.ok_or_else(|| SbError::new(ErrorCode::StoreRefused, "The Facial tag acknowledgement is unavailable; retry the same operation.")),
        }
    }
    pub fn save_face_review(&self, request: &face_review::ReviewRequest, operation: &str, actor: &str, actor_verified: bool, cancel: &CancelFlag) -> Result<face_review::Receipt, SbError> {
        let op = voxvulgi_kernel::OperationId::try_from(operation)?;
        let ctx = face_review::save_context(request, &op, actor, actor_verified, new_uuid());
        let result = items::host_save(self, "sourcebook.facial.review", op.as_str(), actor, request.cost(), cancel, || face_review::plan(self.port(), request, &ctx), save::OnStale::Conflict);
        let stored = face_review::reconcile(self.port(), request.workspace(), &ctx);
        if let Ok(Some(ref receipt)) = stored { return Ok(receipt.clone()); }
        result?;
        stored?.ok_or_else(|| SbError::new(ErrorCode::StoreRefused, "The Facial acknowledgement is unavailable; retry the same operation."))
    }
    pub fn sorter_paths(&self) -> (std::path::PathBuf, std::path::PathBuf, bool) {
        (journal_service::data_root(&self.paths), self.paths.base_dir.join("sourcebook").join("sorter"), self.profile.isolated())
    }
    pub fn frame_paths(&self) -> &AppPaths { &self.paths }
    pub fn register_frame(&self, file: &RegisterFile) -> Result<RegisterOutcome, SbError> {
        register::register_one(self, &self.store, &self.paths, file, true)
    }
    pub fn check_bucket_subject(&self, id: &str) -> Result<(), SbError> {
        let rows: Vec<String> = voxvulgi_kernel::store_ext::read_last(self.port(), "SELECT VALUE subject_id FROM type::record('sb_subject', $key) WHERE sb_state = 'active';", serde_json::json!({"key":id}))?;
        if rows.is_empty() { return Err(SbError::invalid_input("Choose an existing subject.")); }
        Ok(())
    }
    pub fn accepted_originals(&self) -> Result<Vec<serde_json::Value>, SbError> {
        voxvulgi_kernel::store_ext::read_last(self.port(), "SELECT scrape_id, book_key, job_id FROM sb_picture_review WHERE decision = 'accepted';", serde_json::json!({}))
    }
    pub fn port(&self) -> &dyn StorePort {
        self.store.as_ref()
    }

    /// The open safety copy (None while its folder is unavailable).
    pub fn journal(&self) -> Option<Arc<Journal>> {
        self.journal.read().ok().and_then(|j| j.clone())
    }

    pub(crate) fn emit(&self, event: &str, details: Value, level: &str) {
        (self.trace)(event, details, level);
    }

    /// The registry's command descriptors (names, effects, input limits, summaries).
    pub fn descriptors() -> &'static [CommandDescriptor] {
        static ALL: OnceLock<Vec<CommandDescriptor>> = OnceLock::new();
        ALL.get_or_init(|| registry::all().copied().collect())
    }

    pub fn serves(command: &str) -> bool { registry::descriptor(command).is_some() }

    /// Write and proof commands follow `actions_enabled`.
    pub fn mutates(command: &str) -> bool {
        registry::descriptor(command).is_some_and(|d| d.effect.mutates())
    }

    pub fn profile(&self) -> ProfileKind { self.profile }

    /// Descriptors this profile serves: proof commands only on the isolated `--agent-headless`
    /// copy; write and proof commands only while `actions_enabled`.
    pub fn listed_descriptors(&self, actions_enabled: bool) -> Vec<CommandDescriptor> {
        registry::listed(self.profile, actions_enabled)
    }

    /// The same list for a profile, without a running host (capabilities before readiness).
    pub fn descriptors_for(profile: ProfileKind, actions_enabled: bool) -> Vec<CommandDescriptor> {
        registry::listed(profile, actions_enabled)
    }

    pub fn dispatch(&self, request: CommandRequest) -> Result<Value, SbError> { registry::dispatch(self, request) }

    /// Cancels a save still waiting for the save gate.
    pub fn cancel(&self, operation_id: &str) -> bool { self.operations.cancel(operation_id.trim()).0 }

    pub fn storage_usage(&self) -> Result<Value, SbError> { storage::usage(self) }

    pub fn data_dir_status(&self) -> DataDirStatus { journal_service::data_dir_status(self) }

    pub fn data_dir_set(&self, path: &str, create_if_missing: bool) -> Result<DataDirStatus, SbError> {
        journal_service::data_dir_set(self, Some(path), create_if_missing)
    }

    pub fn data_dir_use_default(&self, create_if_missing: bool) -> Result<DataDirStatus, SbError> { journal_service::data_dir_set(self, None, create_if_missing) }

    /// Starts the mirror catch-up thread (reads the primary's files only; no database user).
    pub fn start_background(self: &Arc<Self>) { journal_service::start_mirror(self); }

    /// With workers only: removal check then picture hashing after 10 minutes, then every 24 hours.
    pub fn start_upkeep(self: &Arc<Self>) {
        self.queue_runs.store(true, Ordering::SeqCst);
        upkeep::start(self);
    }

    /// WP-0367: builds and installs the Sourcebook fetch ports (never fails the start); answers the Fetcher's info.
    pub fn install_fetch(self: &Arc<Self>, setup: FetchSetup) -> Result<Value, String> { fetch::install(self, setup) }
    /// WP-0373: whether the operator paused Sourcebook fetching (None: the store did not answer).
    pub fn fetch_paused(&self) -> Option<bool> { self.fetch.paused.get(self.port()) }
    pub fn fetch_live_enabled(&self) -> Option<bool> {
        (self.profile == ProfileKind::Installed).then(|| voxvulgi_kernel::fetch::live_enabled(self.port()).ok()).flatten()
    }
    pub fn prepare_public_job(&self, provision: impl FnOnce() -> Result<(), SbError>) -> Result<(), SbError> {
        if self.profile != ProfileKind::Installed || !self.fetch_saves_ready() { return Err(SbError::new(ErrorCode::NotPermitted, "Public jobs require the installed profile with saves enabled.")); }
        voxvulgi_toolbox::prepare_public_job(self.port(), provision)
    }
    pub fn fetch_saves_ready(&self) -> bool { self.saves.get().0 }

    /// New copy in an empty/absent folder, only if the existing copy is unavailable or belongs to another library.
    pub fn data_dir_start_new(&self, path: &str, create_if_missing: bool) -> Result<DataDirStatus, SbError> {
        binding::start_new(self, path, create_if_missing)
    }

    pub(crate) fn arc(&self) -> Option<Arc<Host>> {
        self.me.get().and_then(Weak::upgrade)
    }

    /// Refuses new commands (NOT_READY), cancels runs, waits up to `wait` for in-flight commands
    /// and runs, runs the removal window, writes the checkpoint (with the store id), catches the
    /// mirror up and joins the threads (VV-0364-TD-030).
    pub fn shutdown(&self, wait: std::time::Duration) {
        journal_service::shutdown(self, wait);
    }

    pub fn enter_command(&self) -> Result<InFlight<'_>, SbError> {
        enter(&self.closing, &self.moving, &self.in_flight)
    }
}

/// Counts itself first, then reads the flags: a move sets its flag, then reads the count, so one of them always refuses.
fn enter<'a>(closing: &AtomicBool, moving: &AtomicBool, in_flight: &'a AtomicUsize) -> Result<InFlight<'a>, SbError> {
    if let Some(refused) = entry_refusal(closing.load(Ordering::SeqCst), false) {
        return Err(refused);
    }
    in_flight.fetch_add(1, Ordering::SeqCst);
    let entered = InFlight(in_flight);
    match entry_refusal(closing.load(Ordering::SeqCst), moving.load(Ordering::SeqCst)) {
        Some(refused) => Err(refused),
        None => Ok(entered),
    }
}

/// Closing wins over moving: a retry only helps once the app has started again.
fn entry_refusal(closing: bool, moving: bool) -> Option<SbError> {
    let message = match (closing, moving) {
        (true, _) => "VoxVulgi is closing; try again after it starts.",
        (false, true) => "The Sourcebook folder is moving; try again when it finishes.",
        (false, false) => return None,
    };
    Some(SbError::new(ErrorCode::NotReady, message))
}

#[cfg(test)]
#[test]
fn entry_refusal_names_the_move_and_closing_wins() {
    assert!(entry_refusal(false, false).is_none());
    for (closing, moving, text) in [(false, true, "folder is moving"), (true, false, "is closing"), (true, true, "is closing")] {
        let refused = entry_refusal(closing, moving).unwrap();
        assert_eq!(refused.code, ErrorCode::NotReady);
        assert!(refused.message.contains(text), "{}", refused.message);
    }
}

#[cfg(test)]
#[test]
fn enter_refuses_during_a_move_or_closing_and_leaves_no_count() {
    let (closing, moving, in_flight) = (AtomicBool::new(false), AtomicBool::new(true), AtomicUsize::new(0));
    assert!(enter(&closing, &moving, &in_flight).is_err_and(|refused| refused.message.contains("folder is moving")));
    assert_eq!(in_flight.load(Ordering::SeqCst), 0);
    moving.store(false, Ordering::SeqCst);
    let entered = enter(&closing, &moving, &in_flight);
    assert!(entered.is_ok());
    assert_eq!(in_flight.load(Ordering::SeqCst), 1);
    drop(entered);
    assert_eq!(in_flight.load(Ordering::SeqCst), 0);
    closing.store(true, Ordering::SeqCst);
    assert!(enter(&closing, &moving, &in_flight).is_err_and(|refused| refused.message.contains("is closing")));
    assert_eq!(in_flight.load(Ordering::SeqCst), 0);
}

pub struct InFlight<'a>(&'a AtomicUsize);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
