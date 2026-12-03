//! The run table (VV-0364-TD-013, TD-028): background runs of restore, preview, the Facial folder,
//! the removal check and picture hashing. One restore, preview or Facial run at a time per process
//! (a second start answers BUSY naming the running run); the removal check and hashing never start
//! while a restore runs. The last 20 finished runs stay in memory. A running run counts as in
//! flight, so shutdown waits for it after cancelling it.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Instant;

use serde_json::{json, Value};
use voxvulgi_kernel::{now_ms, CancelFlag, ErrorCode, SbError};
use voxvulgi_restore::Progress;

use crate::Host;

pub(crate) const KEEP_FINISHED: usize = 20;
/// Kinds of which only one runs at a time, together.
const EXCLUSIVE: [&str; 3] = ["restore", "restore_preview", "facial"];

#[derive(Debug, Clone)]
pub(crate) struct RunRecord {
    pub run_id: String,
    pub kind: &'static str,
    pub state: &'static str,
    pub phase: &'static str,
    pub progress: Value,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub report: Value,
    pub error: Option<Value>,
    pub input_hash: String,
    pub cancel: CancelFlag,
}

impl RunRecord {
    fn json(&self) -> Value {
        json!({
            "run_id": self.run_id, "kind": self.kind, "state": self.state, "phase": self.phase, "progress": self.progress,
            "started_at_ms": self.started_at_ms, "ended_at_ms": self.ended_at_ms, "report": self.report, "error": self.error,
        })
    }
}

/// What a run's work hands back: its report and the counts of its trace row.
pub(crate) struct Finished {
    pub report: Value,
    pub counts: Value,
}

/// Handed to a run's work: its id, cancel flag and progress reporting.
pub(crate) struct RunCtx<'a> {
    pub run_id: String,
    pub cancel: CancelFlag,
    table: &'a RunTable,
}

impl RunCtx<'_> {
    pub(crate) fn progress(&self, progress: Progress) {
        self.table.update(&self.run_id, |r| {
            r.phase = progress.phase;
            r.progress = json!(progress);
        });
    }
}

#[derive(Default)]
pub(crate) struct RunTable {
    runs: Mutex<VecDeque<RunRecord>>,
}

impl RunTable {
    fn update(&self, run_id: &str, change: impl FnOnce(&mut RunRecord)) {
        if let Ok(mut runs) = self.runs.lock() {
            if let Some(run) = runs.iter_mut().find(|r| r.run_id == run_id) {
                change(run);
            }
        }
    }

    pub(crate) fn restore_running(&self) -> bool {
        self.runs.lock().is_ok_and(|runs| runs.iter().any(|r| r.state == "running" && r.kind == "restore"))
    }

    /// Registers a run, or answers the existing run of the same id and input (operation reuse).
    fn admit(&self, run_id: &str, kind: &'static str, input_hash: &str) -> Result<Option<CancelFlag>, SbError> {
        let mut runs = self.runs.lock().map_err(|_| SbError::new(ErrorCode::NotReady, "The run table is not available; restart VoxVulgi."))?;
        if let Some(existing) = runs.iter().find(|r| r.run_id == run_id) {
            if existing.kind == kind && existing.input_hash == input_hash {
                return Ok(None);
            }
            return Err(SbError::new(ErrorCode::OperationReused, "This operation_id was already used for a different run; send a new operation_id."));
        }
        let running = |kinds: &[&str]| runs.iter().find(|r| r.state == "running" && kinds.contains(&r.kind)).map(|r| r.run_id.clone());
        let busy = if EXCLUSIVE.contains(&kind) {
            running(&EXCLUSIVE)
        } else {
            running(&["restore", kind])
        };
        if let Some(other) = busy {
            return Err(SbError::new(ErrorCode::Busy, format!(
                "Another run is going on (run {other}); wait for it to finish or cancel it, then start again.",
            )).with_retry_after(1_000));
        }
        let cancel = CancelFlag::new();
        runs.push_back(RunRecord {
            run_id: run_id.to_owned(), kind, state: "running", phase: "start", progress: Value::Null,
            started_at_ms: now_ms(), ended_at_ms: None, report: Value::Null, error: None,
            input_hash: input_hash.to_owned(), cancel: cancel.clone(),
        });
        Ok(Some(cancel))
    }

    /// Keeps the last 20 finished runs (running runs always stay).
    fn prune(&self) {
        if let Ok(mut runs) = self.runs.lock() {
            let finished: Vec<usize> = runs.iter().enumerate().filter(|(_, r)| r.state != "running").map(|(i, _)| i).collect();
            if finished.len() > KEEP_FINISHED {
                for index in finished[..finished.len() - KEEP_FINISHED].iter().rev() {
                    runs.remove(*index);
                }
            }
        }
    }

    fn finish(&self, run_id: &str, result: Result<Finished, (SbError, Value)>) -> (&'static str, Value) {
        let mut outcome = ("failed", Value::Null);
        self.update(run_id, |r| {
            r.ended_at_ms = Some(now_ms());
            match result {
                Ok(finished) => {
                    r.state = if r.cancel.is_cancelled() { "cancelled" } else { "done" };
                    r.report = finished.report;
                    outcome = (r.state, finished.counts);
                }
                Err((error, report)) => {
                    r.state = if error.code == ErrorCode::Cancelled { "cancelled" } else { "failed" };
                    r.report = report;
                    r.error = Some(json!(error));
                    outcome = (r.state, json!({"error": error.code.as_str()}));
                }
            }
        });
        self.prune();
        outcome
    }

    pub(crate) fn status(&self, run_id: Option<&str>) -> Result<Value, SbError> {
        let runs = self.runs.lock().map_err(|_| SbError::new(ErrorCode::NotReady, "The run table is not available; restart VoxVulgi."))?;
        match run_id {
            Some(id) => runs.iter().find(|r| r.run_id == id).map(RunRecord::json)
                .ok_or_else(|| SbError::new(ErrorCode::NotFound, format!("No run {id} is known; the last 20 runs are kept."))),
            None => Ok(json!({"runs": runs.iter().rev().map(RunRecord::json).collect::<Vec<_>>()})),
        }
    }

    pub(crate) fn cancel(&self, run_id: &str) -> Value {
        let Ok(runs) = self.runs.lock() else { return json!({"cancelled": false, "state": "unknown"}) };
        match runs.iter().find(|r| r.run_id == run_id) {
            Some(run) if run.state == "running" => {
                run.cancel.cancel();
                json!({"cancelled": true, "state": run.state})
            }
            Some(run) => json!({"cancelled": false, "state": run.state}),
            None => json!({"cancelled": false, "state": "unknown"}),
        }
    }

    pub(crate) fn cancel_all(&self) {
        if let Ok(runs) = self.runs.lock() {
            runs.iter().filter(|r| r.state == "running").for_each(|r| r.cancel.cancel());
        }
    }
}

/// Starts `work` as a background run; answers `{run_id}` at once (also for a reused operation id).
pub(crate) fn start(
    host: &Host, run_id: String, kind: &'static str, input_hash: String,
    work: impl FnOnce(&Host, &RunCtx) -> Result<Finished, (SbError, Value)> + Send + 'static,
) -> Result<Value, SbError> {
    let arc = host.arc().ok_or_else(|| SbError::new(ErrorCode::NotReady, "VoxVulgi is still starting; try again in a moment."))?;
    let Some(cancel) = host.runs.admit(&run_id, kind, &input_hash)? else {
        return Ok(json!({"run_id": run_id}));
    };
    host.in_flight.fetch_add(1, Ordering::SeqCst);
    let id = run_id.clone();
    let spawned = std::thread::Builder::new().name("vv-sourcebook-run".into()).spawn(move || {
        let started = Instant::now();
        let ctx = RunCtx { run_id: id.clone(), cancel, table: &arc.runs };
        let result = work(&arc, &ctx);
        let (state, counts) = arc.runs.finish(&id, result);
        let phase = arc.runs.status(Some(&id)).ok().and_then(|v| v["phase"].as_str().map(str::to_owned));
        arc.emit("sourcebook_run", json!({
            "run_id": id, "kind": kind, "state": state, "phase": phase, "counts": counts, "elapsed_ms": started.elapsed().as_millis() as u64,
        }), if state == "failed" { "warn" } else { "info" });
        arc.in_flight.fetch_sub(1, Ordering::SeqCst);
    });
    if let Err(error) = spawned {
        host.in_flight.fetch_sub(1, Ordering::SeqCst);
        host.runs.finish(&run_id, Err((SbError::new(ErrorCode::StoreUnavailable, format!("The run could not start ({error}).")), Value::Null)));
        return Err(SbError::new(ErrorCode::StoreUnavailable, format!("The run could not start ({error}).")));
    }
    Ok(json!({"run_id": run_id}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0364_runs_one_at_a_time() {
        let table = RunTable::default();
        assert!(table.admit("r1", "restore_preview", "h").unwrap().is_some());
        // A second restore, preview or Facial start answers BUSY naming the running run.
        for kind in ["restore", "facial", "restore_preview"] {
            let error = table.admit("r2", kind, "h").unwrap_err();
            assert_eq!(error.code, ErrorCode::Busy);
            assert!(error.message.contains("r1"), "{}", error.message);
        }
        // Upkeep may run beside a preview, never beside a restore.
        assert!(table.admit("u1", "removed_check", "h").unwrap().is_some());
        assert_eq!(table.admit("u2", "removed_check", "h").unwrap_err().code, ErrorCode::Busy, "one of a kind");
        table.finish("r1", Ok(Finished { report: json!({"ok": 1}), counts: json!({}) }));
        table.finish("u1", Ok(Finished { report: json!({}), counts: json!({}) }));
        assert!(table.admit("r3", "restore", "h").unwrap().is_some());
        assert!(table.restore_running());
        assert_eq!(table.admit("u3", "pictures_hash", "h").unwrap_err().code, ErrorCode::Busy);
        // The same operation id with the same input is the same run; another input is refused.
        assert!(table.admit("r3", "restore", "h").unwrap().is_none());
        assert_eq!(table.admit("r3", "restore", "other").unwrap_err().code, ErrorCode::OperationReused);
        // Cancel marks the run; finishing it then is "cancelled".
        assert_eq!(table.cancel("r3"), json!({"cancelled": true, "state": "running"}));
        assert_eq!(table.finish("r3", Ok(Finished { report: json!({}), counts: json!({}) })).0, "cancelled");
        assert_eq!(table.cancel("r3")["cancelled"], false);
        assert_eq!(table.status(Some("r1")).unwrap()["report"], json!({"ok": 1}));
        assert_eq!(table.status(Some("nope")).unwrap_err().code, ErrorCode::NotFound);
        // Only the last 20 finished runs stay.
        for i in 0..30 {
            let id = format!("p{i}");
            table.admit(&id, "restore_preview", "h").unwrap();
            table.finish(&id, Err((SbError::new(ErrorCode::InvalidInput, "x."), json!({"source": {"damage": {"seq": 6}}}))));
        }
        let all = table.status(None).unwrap();
        assert_eq!(all["runs"].as_array().unwrap().len(), KEEP_FINISHED);
        assert_eq!(all["runs"][0]["run_id"], "p29", "newest first");
        assert_eq!(all["runs"][0]["state"], "failed");
        assert_eq!(all["runs"][0]["report"]["source"]["damage"]["seq"], 6, "a failed run keeps its report");
    }
}
