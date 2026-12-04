//! The save sequence (decision save-sequence, VV-0356-TD-018): reads and planning outside any
//! lock; then, under the process-wide save gate, only the journal append of the plan's lines and
//! the one conditional commit; void lines when the commit did not apply. Runs on a blocking
//! worker (the registry is called from `spawn_blocking` or the bridge connection thread).
//!
//! WP-0361 split (VV-0361-TD-001): moved from the host's save.rs, with `SavesState` from the
//! host's lib.rs; the host re-exports this module.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use voxvulgi_annotations::{commit_outcome, CommitOutcome, PlanOutcome, WritePlan};
use voxvulgi_journal::{Appended, Journal, JournalError};
use voxvulgi_kernel::{now_ms, CancelFlag, EntryDraft, ErrorCode, SaveGate, SbError, StorePort};

/// Whether saves may run, and why not.
#[derive(Default)]
pub struct SavesState {
    state: Mutex<(bool, Option<String>)>,
}

impl SavesState {
    pub fn new(enabled: bool, reason: Option<String>) -> Self {
        SavesState { state: Mutex::new((enabled, reason)) }
    }
    pub fn get(&self) -> (bool, Option<String>) {
        self.state.lock().map(|s| s.clone()).unwrap_or((false, Some("Sourcebook state is unavailable; restart VoxVulgi.".into())))
    }
    pub fn disable(&self, reason: &str) {
        if let Ok(mut state) = self.state.lock() {
            *state = (false, Some(reason.to_owned()));
        }
    }
    pub fn set(&self, enabled: bool, reason: Option<String>) {
        if let Ok(mut state) = self.state.lock() {
            *state = (enabled, reason);
        }
    }
}

/// How long a save waits for the gate before BUSY.
pub const GATE_TIMEOUT: Duration = Duration::from_secs(30);
/// Stale hide chunks are planned again at most this many times.
pub const STALE_RETRIES: u32 = 3;
pub const RETRY_PAUSE: Duration = Duration::from_millis(50);
pub const SLOW_HOLD_MS: u64 = 250;
pub const VOID_FAILED_REASON: &str = "Safety copy needs repair; restart VoxVulgi.";

/// The two journal calls a save makes; the journal crate implements them, tests record them.
pub trait SaveJournal: Send + Sync {
    fn append(&self, drafts: &[EntryDraft]) -> Result<Vec<Appended>, JournalError>;
    fn append_void(&self, of: &[u64], actor: &str, at_ms: i64) -> Result<Vec<Appended>, JournalError>;
}

impl SaveJournal for Journal {
    fn append(&self, drafts: &[EntryDraft]) -> Result<Vec<Appended>, JournalError> {
        Journal::append(self, drafts)
    }
    fn append_void(&self, of: &[u64], actor: &str, at_ms: i64) -> Result<Vec<Appended>, JournalError> {
        Journal::append_void(self, of, actor, at_ms)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnStale {
    /// Plan again from fresh reads (hide), at most STALE_RETRIES times, then STORE_CONFLICT.
    Retry,
    /// The client's expected rev was stale (note): REV_CONFLICT with the current rev.
    Conflict,
}

pub struct SaveEnv<'a> {
    pub gate: &'a SaveGate,
    pub port: &'a dyn StorePort,
    pub journal: Option<&'a dyn SaveJournal>,
    pub saves: &'a SavesState,
    pub trace: &'a dyn Fn(&str, Value, &str),
    /// Called with "waiting", "running" and "done" for `sourcebook.operation.cancel`.
    pub on_state: &'a dyn Fn(&'static str),
    pub actor: &'a str,
}

#[derive(Debug)]
pub enum SaveResult {
    /// Already applied (same operation) or nothing differs: the outcome, no journal line.
    Stored(Value),
    Applied { seqs: Vec<u64>, plan: WritePlan, retries: u32, saved_at_ms: i64 },
}

#[derive(Debug, Default, Clone, Copy)]
struct Timings {
    wait_ms: u64,
    hold_ms: u64,
    journal_ms: u64,
    commit_ms: u64,
}

enum Committed {
    Applied(Vec<u64>),
    Stale(Vec<(String, u64)>),
}

struct Failure {
    error: SbError,
    void_failed: bool,
}

fn elapsed_ms(since: Instant) -> u64 {
    since.elapsed().as_millis() as u64
}

/// Gate, append, commit, (void), release. Nothing else runs while the gate is held.
fn commit_once(env: &SaveEnv<'_>, journal: &dyn SaveJournal, plan: &WritePlan, cancel: &CancelFlag) -> (Result<Committed, Failure>, Timings) {
    let mut timings = Timings::default();
    (env.on_state)("waiting");
    let guard = match env.gate.enter(cancel, GATE_TIMEOUT) {
        Ok(guard) => guard,
        Err(error) => return (Err(Failure { error, void_failed: false }), timings),
    };
    (env.on_state)("running");
    timings.wait_ms = guard.wait_ms();
    let started = Instant::now();
    let appended = match journal.append(&plan.entries) {
        Ok(appended) => appended,
        Err(error) => {
            timings.journal_ms = elapsed_ms(started);
            timings.hold_ms = guard.held_ms();
            drop(guard);
            let mut error = SbError::from(error);
            if error.code != ErrorCode::JournalUnavailable && error.code != ErrorCode::TooLarge {
                error.code = ErrorCode::JournalFailed;
            }
            return (Err(Failure { error, void_failed: false }), timings);
        }
    };
    timings.journal_ms = elapsed_ms(started);
    let seqs: Vec<u64> = appended.iter().map(|a| a.seq).collect();
    let started = Instant::now();
    let outcome = env.port.commit(plan.commit_sql, plan.params.clone())
        .map_err(SbError::from)
        .and_then(|results| commit_outcome(plan, &results));
    timings.commit_ms = elapsed_ms(started);
    let result = match outcome {
        Ok(CommitOutcome::Applied) => Ok(Committed::Applied(seqs)),
        Ok(CommitOutcome::Stale { current }) => match journal.append_void(&seqs, env.actor, now_ms()) {
            Ok(_) => Ok(Committed::Stale(current)),
            Err(void_error) => Err(Failure {
                error: SbError::new(ErrorCode::JournalFailed, format!("{VOID_FAILED_REASON} ({void_error})")),
                void_failed: true,
            }),
        },
        Err(error) => {
            let void_failed = journal.append_void(&seqs, env.actor, now_ms()).is_err();
            Err(Failure { error, void_failed })
        }
    };
    timings.hold_ms = guard.held_ms();
    drop(guard);
    (result, timings)
}

/// One Sourcebook write: plan (fresh reads each try), commit under the gate, retry or conflict on
/// a stale rev, trace rows. `plan_fn` runs without any lock.
#[allow(clippy::too_many_arguments)]
pub fn run_save(
    env: &SaveEnv<'_>, command: &str, op_id: &str, items: usize, cancel: &CancelFlag,
    mut plan_fn: impl FnMut() -> Result<PlanOutcome, SbError>, on_stale: OnStale,
) -> Result<SaveResult, SbError> {
    let started = Instant::now();
    let mut total = Timings::default();
    let mut retries = 0u32;
    let trace = |outcome: &str, total: &Timings, retries: u32| {
        let details = json!({
            "command": command, "op_id": op_id, "items": items, "wait_ms": total.wait_ms,
            "hold_ms": total.hold_ms, "journal_ms": total.journal_ms, "commit_ms": total.commit_ms,
            "total_ms": elapsed_ms(started), "retries": retries, "outcome": outcome,
        });
        (env.trace)("sourcebook_save", details.clone(), if outcome == "applied" || outcome == "stored" { "info" } else { "warn" });
        if total.hold_ms > SLOW_HOLD_MS {
            (env.trace)("sourcebook_save_slow", details, "warn");
        }
    };
    let error: SbError = loop {
        let (enabled, reason) = env.saves.get();
        let Some(journal) = env.journal.filter(|_| enabled) else {
            break SbError::new(
                ErrorCode::JournalUnavailable,
                reason.unwrap_or_else(|| "The Sourcebook safety copy is not available; check the folder in Options.".into()),
            );
        };
        let plan = match plan_fn() {
            Ok(PlanOutcome::Planned(plan)) => plan,
            Ok(PlanOutcome::AlreadyApplied(value) | PlanOutcome::NothingToDo(value)) => {
                trace("stored", &total, retries);
                (env.on_state)("done");
                return Ok(SaveResult::Stored(value));
            }
            Err(error) => break error,
        };
        let (committed, timings) = commit_once(env, journal, &plan, cancel);
        total.wait_ms += timings.wait_ms;
        total.hold_ms = total.hold_ms.max(timings.hold_ms);
        total.journal_ms += timings.journal_ms;
        total.commit_ms += timings.commit_ms;
        match committed {
            Ok(Committed::Applied(seqs)) => {
                trace("applied", &total, retries);
                (env.on_state)("done");
                return Ok(SaveResult::Applied { seqs, plan, retries, saved_at_ms: now_ms() });
            }
            Ok(Committed::Stale(current)) => match on_stale {
                OnStale::Conflict => {
                    let rev = current.first().map(|(_, rev)| *rev).unwrap_or(0);
                    break SbError::new(
                        ErrorCode::RevConflict,
                        format!("This changed elsewhere (current rev {rev}); reload it before saving."),
                    );
                }
                OnStale::Retry if retries < STALE_RETRIES => {
                    retries += 1;
                    std::thread::sleep(RETRY_PAUSE);
                }
                OnStale::Retry => {
                    break SbError::new(
                        ErrorCode::StoreConflict,
                        "Other changes kept reaching these items at the same time; try again.",
                    );
                }
            },
            Err(Failure { error, void_failed }) => {
                if void_failed {
                    env.saves.disable(VOID_FAILED_REASON);
                }
                break error;
            }
        }
    };
    trace(error.code.as_str(), &total, retries);
    (env.on_state)("done");
    Err(error)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use voxvulgi_annotations::{plan_hidden_set, ItemIdentity, ItemRow, SaveContext};
    use voxvulgi_kernel::lock_order::{self, LockLevel};
    use voxvulgi_kernel::StoreError;

    pub(crate) type Log = Arc<Mutex<Vec<String>>>;

    fn under_gate() -> &'static str {
        if lock_order::held().contains(&LockLevel::SaveLock) { "gated" } else { "free" }
    }

    /// A port that records each call and whether the save gate was held, answering the commits
    /// from a script (`Some(revs)` = the current revs, `None` = a store failure).
    pub(crate) struct FakePort {
        pub log: Log,
        pub commits: Mutex<Vec<Option<Value>>>,
    }

    impl StorePort for FakePort {
        fn read(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
            self.log.lock().unwrap().push(format!("read:{}", under_gate()));
            Ok(vec![])
        }
        fn commit(&self, _: &str, _: Value) -> Result<Vec<Value>, StoreError> {
            self.log.lock().unwrap().push(format!("commit:{}", under_gate()));
            match self.commits.lock().unwrap().remove(0) {
                Some(revs) => Ok(vec![Value::Null, Value::Null, revs]),
                None => Err(StoreError::Slow("storage is slow".into())),
            }
        }
        fn define(&self, _: &[&str]) -> Result<(), StoreError> {
            self.log.lock().unwrap().push("define".into());
            Ok(())
        }
        fn with_engine_write_lock(&self, work: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> {
            self.log.lock().unwrap().push("engine_lock".into());
            work()
        }
    }

    pub(crate) struct FakeJournal {
        pub log: Log,
        pub fail_append: bool,
        pub fail_void: bool,
        pub next: Mutex<u64>,
    }

    impl SaveJournal for FakeJournal {
        fn append(&self, drafts: &[EntryDraft]) -> Result<Vec<Appended>, JournalError> {
            self.log.lock().unwrap().push(format!("append:{}:{}", drafts.len(), under_gate()));
            if self.fail_append {
                return Err(JournalError::WriteFailed("disk full".into()));
            }
            let mut next = self.next.lock().unwrap();
            Ok(drafts.iter().map(|_| { *next += 1; Appended { seq: *next, sha256: "0".repeat(64) } }).collect())
        }
        fn append_void(&self, of: &[u64], _: &str, _: i64) -> Result<Vec<Appended>, JournalError> {
            self.log.lock().unwrap().push(format!("void:{}:{}", of.len(), under_gate()));
            if self.fail_void {
                return Err(JournalError::WriteFailed("disk gone".into()));
            }
            Ok(vec![])
        }
    }

    fn identity(id: &str) -> ItemIdentity {
        ItemIdentity { item_id: id.into(), media_path: None, service: None, media_id: None, hash: None, created_at_ms: 1 }
    }

    fn ctx() -> SaveContext {
        SaveContext {
            save_id: "6f1c1a52-8c33-4d47-9a2b-0c5e0e7d9f10".into(), op_id: "0b7c9d2e-1f3a-4c5b-8d6e-7f8091a2b3c4".into(),
            op_hash: "a".repeat(64), actor: "operator".into(), actor_verified: true, at_ms: 5,
        }
    }

    struct Rig {
        log: Log,
        port: FakePort,
        journal: FakeJournal,
        gate: SaveGate,
        saves: SavesState,
        traces: Mutex<Vec<(String, Value)>>,
    }

    fn rig(commits: Vec<Option<Value>>, fail_append: bool, fail_void: bool) -> Rig {
        let log: Log = Arc::default();
        Rig {
            port: FakePort { log: log.clone(), commits: Mutex::new(commits) },
            journal: FakeJournal { log: log.clone(), fail_append, fail_void, next: Mutex::new(0) },
            log,
            gate: SaveGate::new_for_test(),
            saves: SavesState::new(true, None),
            traces: Mutex::default(),
        }
    }

    fn save(rig: &Rig, on_stale: OnStale, items: usize) -> Result<SaveResult, SbError> {
        let trace = |event: &str, details: Value, _: &str| rig.traces.lock().unwrap().push((event.to_owned(), details));
        let states = Mutex::new(Vec::new());
        let on_state = |state: &'static str| states.lock().unwrap().push(state);
        let env = SaveEnv {
            gate: &rig.gate, port: &rig.port, journal: Some(&rig.journal), saves: &rig.saves,
            trace: &trace, on_state: &on_state, actor: "operator",
        };
        let log = rig.log.clone();
        let plan = || {
            log.lock().unwrap().push(format!("plan:{}", under_gate()));
            let rows: Vec<(ItemIdentity, Option<ItemRow>)> = (0..items).map(|i| (identity(&format!("i{i}")), None)).collect();
            plan_hidden_set(&rows, true, &ctx())
        };
        let result = run_save(&env, "sourcebook.item.hidden.set", "op", items, &CancelFlag::new(), plan, on_stale);
        assert_eq!(states.lock().unwrap().last(), Some(&"done"));
        result
    }

    fn zeros(n: usize) -> Value {
        json!(vec![0; n])
    }

    #[test]
    fn wp0359_save_sequence_order_with_fakes() {
        let rig = rig(vec![Some(zeros(2))], false, false);
        match save(&rig, OnStale::Retry, 2).unwrap() {
            SaveResult::Applied { seqs, retries, .. } => assert_eq!((seqs, retries), (vec![1, 2], 0)),
            other => panic!("{other:?}"),
        }
        assert_eq!(*rig.log.lock().unwrap(), ["plan:free", "append:2:gated", "commit:gated"]);
        let traces = rig.traces.lock().unwrap();
        assert_eq!(traces.len(), 1);
        assert_eq!(traces[0].0, "sourcebook_save");
        for field in ["command", "op_id", "items", "wait_ms", "hold_ms", "journal_ms", "commit_ms", "total_ms", "retries", "outcome"] {
            assert!(traces[0].1.get(field).is_some(), "{field}");
        }
        assert_eq!(traces[0].1["outcome"], "applied");
        assert!(lock_order::held().is_empty());
    }

    #[test]
    fn wp0359_nothing_under_gate_but_append_and_commit() {
        // A stale chunk: plan, gate, append, commit, void, release, then plan again freely.
        let rig = rig(vec![Some(json!([0, 7])), Some(zeros(2))], false, false);
        let result = save(&rig, OnStale::Retry, 2).unwrap();
        assert!(matches!(result, SaveResult::Applied { retries: 1, .. }));
        let log = rig.log.lock().unwrap().clone();
        assert_eq!(log, ["plan:free", "append:2:gated", "commit:gated", "void:2:gated", "plan:free", "append:2:gated", "commit:gated"]);
        // No read, mirror write or other port call happened while the gate was held.
        assert!(log.iter().filter(|entry| entry.ends_with(":gated"))
            .all(|entry| entry.starts_with("append:") || entry.starts_with("commit:") || entry.starts_with("void:")));
    }

    #[test]
    fn wp0359_primary_failure_commits_nothing() {
        let rig = rig(vec![Some(zeros(1))], true, false);
        let error = save(&rig, OnStale::Retry, 1).unwrap_err();
        assert_eq!(error.code, ErrorCode::JournalFailed);
        assert_eq!(*rig.log.lock().unwrap(), ["plan:free", "append:1:gated"], "no commit after a failed append");
        assert!(rig.saves.get().0, "a failed append keeps saves on");
    }

    #[test]
    fn wp0359_void_on_stale_and_retry_three_times() {
        let stale = || Some(json!([4]));
        let rig = rig(vec![stale(), stale(), stale(), stale()], false, false);
        let error = save(&rig, OnStale::Retry, 1).unwrap_err();
        assert_eq!(error.code, ErrorCode::StoreConflict);
        let log = rig.log.lock().unwrap();
        assert_eq!(log.iter().filter(|e| e.starts_with("commit")).count(), 4, "first try plus 3 retries");
        assert_eq!(log.iter().filter(|e| e.starts_with("void:1")).count(), 4, "every stale commit voids its line");
        drop(log);
        // A note answers REV_CONFLICT at once with the current rev.
        let rig = self::rig(vec![stale()], false, false);
        let error = save(&rig, OnStale::Conflict, 1).unwrap_err();
        assert_eq!(error.code, ErrorCode::RevConflict);
        assert!(error.message.contains("current rev 4"), "{}", error.message);
        // A failed commit (unknown outcome) voids its lines and answers the store error.
        let rig = self::rig(vec![None], false, false);
        assert_eq!(save(&rig, OnStale::Retry, 1).unwrap_err().code, ErrorCode::StoreSlow);
        assert_eq!(rig.log.lock().unwrap().last().unwrap(), "void:1:gated");
    }

    #[test]
    fn wp0359_void_failure_disables_saves() {
        let rig = rig(vec![None], false, true);
        assert_eq!(save(&rig, OnStale::Retry, 1).unwrap_err().code, ErrorCode::StoreSlow);
        assert_eq!(rig.saves.get(), (false, Some(VOID_FAILED_REASON.to_owned())));
        // The next save is refused before planning.
        let before = rig.log.lock().unwrap().len();
        assert_eq!(save(&rig, OnStale::Retry, 1).unwrap_err().code, ErrorCode::JournalUnavailable);
        assert_eq!(rig.log.lock().unwrap().len(), before);
    }

    #[test]
    fn wp0359_slow_hold_writes_one_slow_row() {
        struct SlowPort(FakePort);
        impl StorePort for SlowPort {
            fn read(&self, s: &str, p: Value) -> Result<Vec<Value>, StoreError> { self.0.read(s, p) }
            fn commit(&self, s: &str, p: Value) -> Result<Vec<Value>, StoreError> {
                std::thread::sleep(Duration::from_millis(300));
                self.0.commit(s, p)
            }
            fn define(&self, s: &[&str]) -> Result<(), StoreError> { self.0.define(s) }
            fn with_engine_write_lock(&self, w: &mut dyn FnMut() -> Result<(), StoreError>) -> Result<(), StoreError> { self.0.with_engine_write_lock(w) }
        }
        let rig = rig(vec![], false, false);
        let port = SlowPort(FakePort { log: rig.log.clone(), commits: Mutex::new(vec![Some(zeros(1))]) });
        let traces = Mutex::new(Vec::new());
        let trace = |event: &str, _: Value, _: &str| traces.lock().unwrap().push(event.to_owned());
        let env = SaveEnv { gate: &rig.gate, port: &port, journal: Some(&rig.journal), saves: &rig.saves, trace: &trace, on_state: &|_| {}, actor: "operator" };
        run_save(&env, "c", "op", 1, &CancelFlag::new(), || plan_hidden_set(&[(identity("a"), None)], true, &ctx()), OnStale::Retry).unwrap();
        assert_eq!(*traces.lock().unwrap(), ["sourcebook_save", "sourcebook_save_slow"]);
    }
}
