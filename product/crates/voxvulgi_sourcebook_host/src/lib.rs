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
mod gallery;
mod items;
mod journal_service;
mod port_ext;
mod proof;
mod register;
mod registry;
mod restore_host;
mod runs;
mod save;
mod schema;
mod subjects;
mod upkeep;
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

pub use voxvulgi_sourcebook::gallery_plans::{plan_statements, KIND_INDEX};
pub use journal_service::DataDirStatus;
pub use register::{register_by_hash, RegisterFile, RegisterOutcome};
pub use schema::{RepairReport, SchemaReport, REPAIR_BUDGET};
pub use voxvulgi_kernel::{
    lock_order, CancelFlag, CommandDescriptor, Effect, ErrorCode, SaveGate, SbError, StoreError, StorePort,
};
pub(crate) use voxvulgi_sourcebook::save::SavesState;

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

/// Operation ids of saves this process has seen, for `sourcebook.operation.cancel`.
#[derive(Default)]
pub(crate) struct Operations {
    table: Mutex<(BTreeMap<String, (&'static str, CancelFlag)>, std::collections::VecDeque<String>)>,
}

impl Operations {
    const KEEP: usize = 512;

    pub(crate) fn set(&self, op: &str, state: &'static str, cancel: &CancelFlag) {
        if let Ok(mut table) = self.table.lock() {
            let (map, order) = &mut *table;
            if map.insert(op.to_owned(), (state, cancel.clone())).is_none() {
                order.push_back(op.to_owned());
                while order.len() > Self::KEEP {
                    if let Some(old) = order.pop_front() {
                        map.remove(&old);
                    }
                }
            }
        }
    }

    pub(crate) fn cancel(&self, op: &str) -> (bool, &'static str) {
        let Ok(table) = self.table.lock() else { return (false, "unknown") };
        match table.0.get(op) {
            Some((state @ "waiting", flag)) => {
                flag.cancel();
                (true, state)
            }
            Some((state, _)) => (false, state),
            None => (false, "unknown"),
        }
    }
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
}

impl Host {
    pub(crate) fn port(&self) -> &dyn StorePort {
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

    pub fn serves(command: &str) -> bool {
        registry::descriptor(command).is_some()
    }

    /// Write and proof commands follow `actions_enabled`.
    pub fn mutates(command: &str) -> bool {
        registry::descriptor(command).is_some_and(|d| d.effect.mutates())
    }

    pub fn profile(&self) -> ProfileKind {
        self.profile
    }

    /// Descriptors this profile serves: proof commands only on the isolated `--agent-headless`
    /// copy; write and proof commands only while `actions_enabled`.
    pub fn listed_descriptors(&self, actions_enabled: bool) -> Vec<CommandDescriptor> {
        registry::listed(self.profile, actions_enabled)
    }

    /// The same list for a profile, without a running host (capabilities before readiness).
    pub fn descriptors_for(profile: ProfileKind, actions_enabled: bool) -> Vec<CommandDescriptor> {
        registry::listed(profile, actions_enabled)
    }

    pub fn dispatch(&self, request: CommandRequest) -> Result<Value, SbError> {
        registry::dispatch(self, request)
    }

    /// Cancels a save still waiting for the save gate.
    pub fn cancel(&self, operation_id: &str) -> bool {
        self.operations.cancel(operation_id.trim()).0
    }

    pub fn data_dir_status(&self) -> DataDirStatus {
        journal_service::data_dir_status(self)
    }

    pub fn data_dir_set(&self, path: &str, create_if_missing: bool) -> Result<DataDirStatus, SbError> {
        journal_service::data_dir_set(self, Some(path), create_if_missing)
    }

    pub fn data_dir_use_default(&self, create_if_missing: bool) -> Result<DataDirStatus, SbError> {
        journal_service::data_dir_set(self, None, create_if_missing)
    }

    /// Starts the mirror catch-up thread (reads the primary's files only; no database user).
    pub fn start_background(self: &Arc<Self>) {
        journal_service::start_mirror(self);
    }

    /// Starts the daily upkeep thread (removal check, then picture hashing; first run 10 minutes
    /// after start, then every 24 hours). Called from publish only where the queue runs, so never
    /// in Safe Mode.
    pub fn start_upkeep(self: &Arc<Self>) {
        self.queue_runs.store(true, Ordering::SeqCst);
        upkeep::start(self);
    }

    /// "Start new safety copy…": served only while the safety copy belongs to another library or
    /// is not available; the chosen folder must be absent or empty.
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

    pub(crate) fn enter_command(&self) -> Result<InFlight<'_>, SbError> {
        if self.closing.load(Ordering::SeqCst) {
            return Err(SbError::new(ErrorCode::NotReady, "VoxVulgi is closing; try again after it starts."));
        }
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        if self.closing.load(Ordering::SeqCst) {
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            return Err(SbError::new(ErrorCode::NotReady, "VoxVulgi is closing; try again after it starts."));
        }
        Ok(InFlight(self))
    }
}

pub(crate) struct InFlight<'a>(&'a Host);

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Lowercase hex SHA-256 of the canonical JSON of `value` (object keys sorted at every level).
pub(crate) fn canonical_sha256(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let ordered: BTreeMap<&String, Value> = map.iter().map(|(k, v)| (k, sorted(v))).collect();
                Value::Object(ordered.into_iter().map(|(k, v)| (k.clone(), v)).collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            other => other.clone(),
        }
    }
    hex::encode(Sha256::digest(serde_json::to_vec(&sorted(value)).unwrap_or_default()))
}

pub(crate) fn new_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_canonical_hash_ignores_key_order() {
        let a = serde_json::json!({"b": 1, "a": {"y": [1, {"d": 1, "c": 2}], "x": null}});
        let b = serde_json::json!({"a": {"x": null, "y": [1, {"c": 2, "d": 1}]}, "b": 1});
        assert_eq!(canonical_sha256(&a), canonical_sha256(&b));
        assert_ne!(canonical_sha256(&a), canonical_sha256(&serde_json::json!({"b": 2})));
        assert_eq!(canonical_sha256(&a).len(), 64);
    }

    #[test]
    fn wp0359_operations_cancel_only_waiting() {
        let ops = Operations::default();
        let flag = CancelFlag::new();
        ops.set("a", "waiting", &flag);
        assert_eq!(ops.cancel("a"), (true, "waiting"));
        assert!(flag.is_cancelled());
        ops.set("b", "running", &CancelFlag::new());
        assert_eq!(ops.cancel("b"), (false, "running"));
        assert_eq!(ops.cancel("zzz"), (false, "unknown"));
        for i in 0..600 {
            ops.set(&format!("op{i}"), "done", &CancelFlag::new());
        }
        assert_eq!(ops.cancel("a"), (false, "unknown"), "old operations are forgotten");
        assert_eq!(ops.cancel("op599"), (false, "done"));
    }
}
