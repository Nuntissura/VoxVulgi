use serde_json::{json, Value};
use voxvulgi_kernel::ids::ItemId;

use super::{now_ms, result_rows, SurrealTrial, TrialWork};
use crate::jobs::{JOB_ATTEMPT_HISTORY_LIMIT, SOURCEBOOK_STILL_ANALYSIS_JOB_KIND};
use crate::surreal_trial_workers::SourcebookStillStep;

pub fn sourcebook_still_job_id(run_id: &str) -> Result<String, String> {
    let job_id = format!("sourcebook-still-{run_id}");
    if !ItemId::is_valid(run_id) || !ItemId::is_valid(&job_id) {
        return Err("Invalid Sourcebook still analysis run ID".into());
    }
    Ok(job_id)
}

const READ_JOB: &str = r#"
    SELECT vv_id AS id, type AS job_type, status, progress, attempt_no,
        (trial_still_paused ?? false) AS paused,
        (meta:trial_worker_paused.value = '1' OR meta:jobs_queue_paused.value = '1'
            OR (meta:surreal_desktop_dispatch_allowed.value ?? '') != '1') AS queue_held
    FROM type::record('job', $id)
    WHERE type = $kind
        AND params_json = $params
        AND type::record('trial_worker_ticket', $id).job_id = $id
        AND type::record('trial_worker_ticket', $id).attempt_no = attempt_no;
"#;

impl SurrealTrial {
    /// Reads the exact enrollment even when desktop workers are unavailable (for example Safe Mode).
    pub fn sourcebook_still_analysis_status(&self, run_id: &str) -> Result<Option<Value>, String> {
        let id = sourcebook_still_job_id(run_id)?;
        let params = json!({"run_id": run_id}).to_string();
        self.sourcebook_still_job_result(&id, &params)
    }

    fn sourcebook_still_job_result(&self, id: &str, params: &str) -> Result<Option<Value>, String> {
        let rows = self.query(
            READ_JOB,
            json!({"id": id, "kind": SOURCEBOOK_STILL_ANALYSIS_JOB_KIND, "params": params}),
        )?;
        Ok(result_rows(&rows, 0)?.first().cloned())
    }

    pub(crate) fn enqueue_still_analysis_work(&self, run_id: &str) -> Result<Value, String> {
        let id = sourcebook_still_job_id(run_id)?;
        let params = json!({"run_id": run_id}).to_string();
        let now = now_ms();
        let job = json!({
            "vv_id": id, "type": SOURCEBOOK_STILL_ANALYSIS_JOB_KIND,
            "track": "image_archive", "lane": "single", "status": "queued",
            "progress": 0.0, "attempt_no": 1, "created_at_ms": now,
            "params_json": params, "target_title": "Sourcebook still analysis",
            "logs_path": format!("logs/jobs/{id}.jsonl"),
        });
        let _guard = self.lock_trial_work()?;
        self.query(r#"
            BEGIN TRANSACTION;
            LET $record = type::record('job', $id);
            LET $ticket = type::record('trial_worker_ticket', $id);
            IF $record.id = NONE AND $ticket.id = NONE {
                CREATE $record CONTENT $job RETURN NONE;
                CREATE $ticket SET job_id = $id, attempt_no = 1, enrolled_at_ms = $now,
                    dispatch_queue = 'standard' RETURN NONE;
            };
            COMMIT TRANSACTION;
        "#, json!({"id": id, "job": job, "now": now}))?;
        self.sourcebook_still_job_result(&id, &params)?
            .ok_or_else(|| "No enrolled Sourcebook still analysis job for this run".into())
    }

    pub(crate) fn set_still_analysis_held(
        &self, run_id: &str, paused: bool, revision: u64,
    ) -> Result<Value, String> {
        let id = sourcebook_still_job_id(run_id)?;
        let params = json!({"run_id": run_id}).to_string();
        let revision = i64::try_from(revision).map_err(|_| "Invalid Sourcebook run revision")?;
        let _guard = self.lock_trial_work()?;
        self.query(r#"
            BEGIN TRANSACTION;
            LET $record = type::record('job', $id);
            LET $ticket = type::record('trial_worker_ticket', $id);
            IF $record.type = $kind AND $record.params_json = $params
                AND $ticket.job_id = $id AND $ticket.attempt_no = $record.attempt_no
                AND ($record.trial_still_control_revision ?? 0) < $revision {
                IF $record.status IN ['queued', 'running'] {
                    UPDATE $record SET status = 'queued', trial_still_paused = $paused,
                        trial_still_control_revision = $revision,
                        trial_claim_nonce = NULL, started_at_ms = NULL RETURN NONE;
                    IF $paused = false {
                        UPDATE $ticket SET enrolled_at_ms = $now RETURN NONE;
                    };
                } ELSE IF !$paused AND $record.status = 'failed' AND $record.attempt_no < 4294967295 {
                    LET $attempt = $record.attempt_no;
                    CREATE type::record('job_attempt', string::concat($id, '__', <string>$attempt))
                        SET job_id = $id, attempt_no = $attempt, legacy_job_id = NULL,
                            batch_id = $record.batch_id, track = $record.track, status = 'failed',
                            error = $record.error, created_at_ms = $record.created_at_ms,
                            started_at_ms = $record.started_at_ms, finished_at_ms = $record.finished_at_ms,
                            logs_path = $record.logs_path RETURN NONE;
                    LET $old = SELECT id, attempt_no FROM job_attempt WHERE job_id = $id
                        ORDER BY attempt_no DESC START $history_limit;
                    DELETE $old.id RETURN NONE;
                    UPDATE $record SET status = 'queued', trial_still_paused = false,
                        trial_still_control_revision = $revision,
                        trial_claim_nonce = NULL, error = NULL, started_at_ms = NULL, finished_at_ms = NULL,
                        attempt_no = $attempt + 1 RETURN NONE;
                    UPDATE $ticket SET attempt_no = $attempt + 1, enrolled_at_ms = $now RETURN NONE;
                };
            };
            COMMIT TRANSACTION;
        "#, json!({
            "id": id, "kind": SOURCEBOOK_STILL_ANALYSIS_JOB_KIND, "params": params,
            "paused": paused, "revision": revision, "now": now_ms(),
            "history_limit": JOB_ATTEMPT_HISTORY_LIMIT,
        }))?;
        self.sourcebook_still_job_result(&id, &params)?
            .ok_or_else(|| "No enrolled Sourcebook still analysis job for this run".into())
    }

    pub(crate) fn still_analysis_queue_hold(&self, work: &TrialWork) -> Result<Option<bool>, String> {
        let rows = self.query(r#"
            SELECT (meta:trial_worker_paused.value = '1' OR meta:jobs_queue_paused.value = '1'
                OR (meta:surreal_desktop_dispatch_allowed.value ?? '') != '1') AS held
            FROM type::record('job', $id)
            WHERE type = $kind AND status = 'running' AND attempt_no = $attempt
                AND trial_claim_nonce = $nonce AND type::record('trial_worker_ticket', $id).job_id = $id
                AND type::record('trial_worker_ticket', $id).attempt_no = $attempt;
        "#, json!({
            "id": work.id, "kind": SOURCEBOOK_STILL_ANALYSIS_JOB_KIND,
            "attempt": work.attempt, "nonce": work.claim_nonce,
        }))?;
        Ok(result_rows(&rows, 0)?.first().map(|row| row["held"] == true))
    }

    /// Commits the scheduler projection for one bounded host step. The host can always read
    /// its own receipt after lost acknowledgements. Retrying this CAS never runs the step again.
    pub(crate) fn finish_still_analysis_step(
        &self, work: &TrialWork, result: Option<&Result<SourcebookStillStep, String>>,
    ) -> Result<bool, String> {
        let (status, paused, progress, error) = match result {
            None => ("queued", false, None, None),
            Some(Ok(SourcebookStillStep::Continue { progress })) => ("queued", false, Some(*progress), None),
            Some(Ok(SourcebookStillStep::Paused { progress })) => ("queued", true, Some(*progress), None),
            Some(Ok(SourcebookStillStep::Finished { progress })) => ("succeeded", false, Some(*progress), None),
            Some(Ok(SourcebookStillStep::Canceled { progress })) => ("canceled", false, Some(*progress), None),
            Some(Err(_)) => ("failed", false, None, Some("Still analysis could not checkpoint. Check the Sourcebook run status before retrying.")),
        };
        let _guard = self.lock_trial_work()?;
        let rows = self.query(r#"
            BEGIN TRANSACTION;
            LET $record = type::record('job', $id);
            LET $ticket = type::record('trial_worker_ticket', $id);
            LET $applied = IF $record.type = $kind AND $record.status = 'running'
                AND $record.attempt_no = $attempt AND $record.trial_claim_nonce = $nonce
                AND $ticket.job_id = $id AND $ticket.attempt_no = $attempt {
                UPDATE $record SET status = $status, trial_claim_nonce = NULL, trial_still_paused = $paused,
                    progress = $progress ?? progress, error = $error,
                    started_at_ms = IF $status = 'queued' { NULL } ELSE { started_at_ms },
                    finished_at_ms = IF $status = 'queued' { NULL } ELSE { $now } RETURN NONE;
                IF $status = 'queued' AND !$paused {
                    UPDATE $ticket SET enrolled_at_ms = $now + 1 RETURN NONE;
                };
                true
            } ELSE { false };
            COMMIT TRANSACTION;
            RETURN $applied;
        "#, json!({
            "id": work.id, "kind": SOURCEBOOK_STILL_ANALYSIS_JOB_KIND, "attempt": work.attempt,
            "nonce": work.claim_nonce, "status": status, "paused": paused,
            "progress": progress.filter(|value| (0.0..=1.0).contains(value)),
            "error": error, "now": now_ms(),
        }))?;
        rows.last().and_then(Value::as_bool).ok_or_else(|| "Missing still analysis step receipt".into())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::surreal_retry_rules_store_tests::{prepare_store, with_store};

    #[test]
    #[ignore = "requires the pinned SurrealDB test server"]
    fn wp0391_cancel_all_fences_running_and_held_still_jobs() {
        with_store(|store, paths, _| {
            prepare_store(store);
            store.enqueue_still_analysis_work("running").unwrap();
            let work = store.claim_trial_work(&[SOURCEBOOK_STILL_ANALYSIS_JOB_KIND], &["image_archive"], Some(paths))
                .unwrap().unwrap();
            store.enqueue_still_analysis_work("held").unwrap();
            store.set_still_analysis_held("held", true, 1).unwrap();
            assert_eq!(store.desktop_cancel_all_jobs(paths).unwrap(), 2);
            let late = Ok(SourcebookStillStep::Continue { progress: 0.5 });
            assert!(!store.finish_still_analysis_step(&work, Some(&late)).unwrap());
            assert_eq!(store.desktop_cancel_all_jobs(paths).unwrap(), 0);
            for id in ["running", "held"] {
                assert_eq!(store.sourcebook_still_analysis_status(id).unwrap().unwrap()["status"], "canceled");
                assert_eq!(store.set_still_analysis_held(id, false, 2).unwrap()["status"], "canceled");
            }
            assert!(store.claim_trial_work(&[SOURCEBOOK_STILL_ANALYSIS_JOB_KIND], &["image_archive"], Some(paths))
                .unwrap().is_none());
        });
    }

    #[test]
    #[ignore = "requires the pinned SurrealDB test server"]
    fn wp0391_still_worker_yields_recovers_and_fences_old_claims() {
        with_store(|store, paths, _| {
            prepare_store(store);
            let run_id = "run-a";
            let second_run_id = "run-b";
            let claim = || {
                store.claim_trial_work(&[SOURCEBOOK_STILL_ANALYSIS_JOB_KIND], &["image_archive"], Some(paths)).unwrap()
            };
            let status = |id| store.sourcebook_still_analysis_status(id).unwrap().unwrap();
            let finish = |work, step| store.finish_still_analysis_step(work, Some(&Ok(step))).unwrap();

            assert!(store.sourcebook_still_analysis_status(run_id).unwrap().is_none());
            let receipt = store.enqueue_still_analysis_work(run_id).unwrap();
            assert_eq!(receipt, store.enqueue_still_analysis_work(run_id).unwrap());
            let first = claim().unwrap();
            assert_eq!(receipt["id"], first.id);
            assert_eq!(first.claim_nonce.len(), 32);
            store.enqueue_still_analysis_work(second_run_id).unwrap();
            assert!(finish(&first, SourcebookStillStep::Continue { progress: 0.25 }));
            let second = claim().unwrap();
            assert_eq!(second.id, sourcebook_still_job_id(second_run_id).unwrap());
            assert!(finish(&second, SourcebookStillStep::Finished { progress: 1.0 }));

            let running = claim().unwrap();
            assert_eq!(running.attempt, first.attempt);
            assert_ne!(running.claim_nonce, first.claim_nonce);
            assert_eq!(store.still_analysis_queue_hold(&running).unwrap(), Some(false));
            store.desktop_set_queue_paused(true).unwrap();
            assert_eq!(store.still_analysis_queue_hold(&running).unwrap(), Some(true));
            assert_eq!(status(run_id)["queue_held"], true);
            assert!(store.finish_still_analysis_step(&running, None).unwrap());
            assert!(claim().is_none());
            assert_eq!(status(run_id)["progress"], 0.25);
            assert_eq!(status(run_id)["paused"], false);

            store.desktop_set_queue_paused(false).unwrap();
            assert_eq!(status(run_id)["queue_held"], false);
            let before_restart = claim().unwrap();
            store.recover().unwrap();
            let after_restart = claim().unwrap();
            assert_ne!(after_restart.claim_nonce, before_restart.claim_nonce);
            assert!(!finish(&before_restart, SourcebookStillStep::Finished { progress: 1.0 }));
            assert!(store.trial_attempt_running(&after_restart).unwrap());

            let paused = store.set_still_analysis_held(run_id, true, 3).unwrap();
            assert_eq!(paused["status"], "queued");
            assert_eq!(paused["paused"], true);
            assert!(claim().is_none());
            store.set_still_analysis_held(run_id, false, 4).unwrap();
            let resumed = claim().unwrap();
            store.set_still_analysis_held(run_id, false, 4).unwrap();
            store.set_still_analysis_held(run_id, true, 3).unwrap();
            assert!(!finish(&after_restart, SourcebookStillStep::Paused { progress: 0.5 }));
            assert!(store.trial_attempt_running(&resumed).unwrap());
            assert_eq!(status(run_id)["progress"], 0.25);

            let failed = Err("the checkpoint was interrupted".into());
            assert!(store.finish_still_analysis_step(&resumed, Some(&failed)).unwrap());
            assert_eq!(status(run_id)["status"], "failed");
            assert!(store.desktop_retry_job(paths, &resumed.id).is_err());
            let retried = store.set_still_analysis_held(run_id, false, 5).unwrap();
            assert_eq!(retried["attempt_no"], resumed.attempt + 1);
            assert_eq!(retried["progress"], 0.25);
            assert_eq!(retried, store.set_still_analysis_held(run_id, false, 5).unwrap());
            let history = store.inspect_job(&resumed.id).unwrap()["attempts"].clone();
            assert_eq!(history.as_array().unwrap().len(), 1);
            assert_eq!(history[0]["attempt_no"], resumed.attempt);
            assert_eq!(history[0]["status"], "failed");
            let replacement = claim().unwrap();
            assert_ne!(replacement.claim_nonce, resumed.claim_nonce);
            assert!(!finish(&resumed, SourcebookStillStep::Finished { progress: 1.0 }));
            assert!(store.trial_attempt_running(&replacement).unwrap());

            store.desktop_cancel_job(paths, &replacement.id).unwrap();
            assert!(!finish(&replacement, SourcebookStillStep::Finished { progress: 1.0 }));
            assert!(store.desktop_retry_job(paths, &replacement.id).is_err());
            assert_eq!(status(run_id)["status"], "canceled");
            assert_eq!(store.set_still_analysis_held(run_id, false, 6).unwrap()["status"], "canceled");
            assert_eq!(store.set_still_analysis_held(second_run_id, false, 6).unwrap()["status"], "succeeded");
        });
    }
}
