//! Download-lineage backfill on the SurrealDB worker loop (WP-0354 L2).
//!
//! A library item downloaded before lineage existed has a succeeded download job but no
//! `library_download_lineage` row, so the single-video history cannot classify it. The SQLite job
//! runner recovered those rows itself: every two seconds its maintenance service ran one bounded
//! step of at most 200 jobs until the step reported nothing left, then never again in that
//! process. The SurrealDB build kept the step (`desktop_backfill_download_lineage_batch`) but only
//! a Tauri command no page calls ran it, so the Library page kept polling `has_more` forever.
//!
//! This is the SQLite schedule on the SurrealDB maintenance thread. That thread exists only
//! while the queue workers run, so nothing here runs in Safe Mode or with the workers off.
use std::time::{Duration, Instant};

use serde_json::json;

use crate::paths::AppPaths;
use crate::surreal_trial::SurrealTrial;

/// Jobs one step reads, as in the SQLite runner.
pub(crate) const DOWNLOAD_LINEAGE_BACKFILL_BATCH: usize = 200;
/// Seconds between two steps, as in the SQLite runner.
pub(crate) const DOWNLOAD_LINEAGE_BACKFILL_INTERVAL_SECS: u64 = 2;
/// A step that fails is tried again later, doubling the wait up to this, instead of every two
/// seconds: the SQLite runner retried a failing step at the full cadence for as long as it ran.
const FAILED_STEP_RETRY_MAX: Duration = Duration::from_secs(60);

pub(crate) struct DownloadLineageBackfill {
    complete: bool,
    next_step: Instant,
    consecutive_failures: u32,
}

impl DownloadLineageBackfill {
    /// The first step is due at once, as in the SQLite runner.
    pub(crate) fn starting_at(now: Instant) -> Self {
        Self { complete: false, next_step: now, consecutive_failures: 0 }
    }

    pub(crate) fn is_complete(&self) -> bool {
        self.complete
    }

    /// How long the maintenance thread may sleep before the next step; `None` once complete.
    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        (!self.complete).then(|| self.next_step.saturating_duration_since(now))
    }

    fn retry_delay(consecutive_failures: u32) -> Duration {
        let step = Duration::from_secs(DOWNLOAD_LINEAGE_BACKFILL_INTERVAL_SECS);
        step.saturating_mul(1_u32 << consecutive_failures.min(6)).min(FAILED_STEP_RETRY_MAX)
    }

    /// One scheduler tick: `None` when the backfill is complete or no step is due. `Some(Ok)`
    /// says whether the backfill is complete now.
    ///
    /// What remains is counted only when a step found fewer jobs than it may read, which is the
    /// only step that can be the last: the count reads every remaining job, so counting after
    /// every step would cost more than the steps themselves on a large backlog.
    pub(crate) fn tick(
        &mut self, store: &SurrealTrial, paths: &AppPaths, now: Instant,
    ) -> Option<Result<bool, String>> {
        if self.complete || now < self.next_step {
            return None;
        }
        let started = Instant::now();
        let result = store.desktop_backfill_download_lineage_step(DOWNLOAD_LINEAGE_BACKFILL_BATCH, false);
        let elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        match &result {
            Ok(step) => {
                self.complete = step.state.as_ref().is_some_and(|state| state.complete);
                self.consecutive_failures = 0;
                self.next_step = now + Duration::from_secs(DOWNLOAD_LINEAGE_BACKFILL_INTERVAL_SECS);
                crate::diagnostics::emit_trace_event(
                    paths,
                    if self.complete {
                        "library_download_lineage_backfill_complete"
                    } else {
                        "library_download_lineage_backfill_progress"
                    },
                    "info",
                    json!({
                        "cursor_job_rowid": step.cursor_job_rowid,
                        "jobs_read": step.candidate_count,
                        "lineage_rows_offered": step.recorded_rows,
                        // Absent while full pages keep coming: the count is taken at the end.
                        "remaining_candidates": step.state.as_ref().map(|state| state.remaining_candidates),
                        "batch_limit": DOWNLOAD_LINEAGE_BACKFILL_BATCH,
                        "elapsed_ms": elapsed_ms,
                    }),
                );
            }
            Err(_) => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                let delay = Self::retry_delay(self.consecutive_failures);
                self.next_step = now + delay;
                // The error text of a store request names no user data, but it is not needed to
                // act on this row either: the count and the wait say what is happening.
                crate::diagnostics::emit_trace_event(
                    paths, "library_download_lineage_backfill_failed", "warn",
                    json!({
                        "consecutive_failures": self.consecutive_failures,
                        "retry_after_ms": delay.as_millis() as u64,
                        "elapsed_ms": elapsed_ms,
                    }),
                );
            }
        }
        Some(result.map(|_| self.complete))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0354_the_schedule_is_the_sqlite_runner_schedule() {
        assert_eq!((DOWNLOAD_LINEAGE_BACKFILL_BATCH, DOWNLOAD_LINEAGE_BACKFILL_INTERVAL_SECS), (200, 2));
        let now = Instant::now();
        let backfill = DownloadLineageBackfill::starting_at(now);
        assert!(!backfill.is_complete());
        assert_eq!(backfill.wait(now), Some(Duration::ZERO), "the first step is due at once");
        let done = DownloadLineageBackfill { complete: true, next_step: now, consecutive_failures: 0 };
        assert_eq!(done.wait(now), None, "a complete backfill never wakes the thread again");
    }

    #[test]
    fn wp0354_a_failing_step_backs_off_and_stays_bounded() {
        let delays: Vec<u64> = (1..=8).map(|failures| DownloadLineageBackfill::retry_delay(failures).as_secs()).collect();
        assert_eq!(delays, [4, 8, 16, 32, 60, 60, 60, 60]);
    }
}

#[cfg(all(test, windows))]
mod store_tests {
    use super::*;
    use crate::surreal_lost_behaviour_store_tests::with_native_store;
    use serde_json::Value;

    fn lineage_count(store: &SurrealTrial) -> i64 {
        store.query("RETURN (SELECT count() AS total FROM library_download_lineage GROUP ALL)[0].total ?? 0;", json!({}))
            .unwrap()[0].as_i64().unwrap()
    }

    /// A migrated succeeded download: a job with a SQLite row number and its library item, but
    /// no lineage row.
    fn insert_migrated_download(store: &SurrealTrial, rowid: i64, with_item: bool) {
        let job_id = format!("00000000-0000-4000-8000-{rowid:012}");
        let item_id = format!("11111111-1111-4111-8111-{rowid:012}");
        let params = json!({"url": format!("https://www.youtube.com/watch?v=vid{rowid:08}"), "subscription_id": Value::Null});
        store.query(
            "CREATE type::record('job', $job) CONTENT {
                 vv_id: $job, vv_sqlite_rowid: $rowid, type: 'download_direct_url', status: 'succeeded',
                 item_id: $item, batch_id: NULL, params_json: string::slice($params, 1), created_at_ms: $rowid,
                 attempt_no: 1, progress: 1.0
             } RETURN NONE;
             IF $with_item {
                 CREATE type::record('library_item', $item) CONTENT {
                     vv_id: $item, created_at_ms: $rowid, source_type: 'url_direct', source_uri: 'https://example.test/v',
                     title: 'Migrated', media_path: 'C:/media/migrated.mkv', file_status: 'available'
                 } RETURN NONE;
             };",
            json!({"job": job_id, "item": item_id, "rowid": rowid, "params": format!("~{params}"), "with_item": with_item}),
        ).unwrap();
    }

    #[test]
    #[ignore = "starts the pinned SurrealDB server"]
    fn wp0354_l2_lineage_backfill_runs_to_completion_on_the_worker_schedule() {
        with_native_store(|store, paths, _| {
            // A new profile has nothing to recover: the first step reports complete.
            let now = Instant::now();
            let mut empty = DownloadLineageBackfill::starting_at(now);
            assert!(empty.tick(store, paths, now).expect("the first step is due").unwrap(), "nothing to recover is complete");
            assert!(empty.is_complete() && empty.wait(now).is_none());
            assert!(empty.tick(store, paths, now + Duration::from_secs(3600)).is_none(), "complete means never again");

            // 450 migrated downloads without lineage, and 3 whose library item is gone.
            for rowid in 1..=450 {
                insert_migrated_download(store, rowid, true);
            }
            for rowid in 451..=453 {
                insert_migrated_download(store, rowid, false);
            }
            assert_eq!(lineage_count(store), 0);
            let mut backfill = DownloadLineageBackfill::starting_at(now);
            let mut at = now;
            let mut steps = Vec::new();
            while !backfill.is_complete() {
                assert!(steps.len() < 10, "the backfill must end: {steps:?}");
                // Not due before the interval has passed.
                if !steps.is_empty() {
                    assert!(backfill.tick(store, paths, at + Duration::from_secs(1)).is_none());
                    assert_eq!(backfill.wait(at), Some(Duration::from_secs(DOWNLOAD_LINEAGE_BACKFILL_INTERVAL_SECS)));
                    at += Duration::from_secs(DOWNLOAD_LINEAGE_BACKFILL_INTERVAL_SECS);
                }
                let complete = backfill.tick(store, paths, at).expect("a step is due").unwrap();
                let cursor = store.query("RETURN meta:library_download_lineage_backfill_v1_last_job_rowid.value;", json!({}))
                    .unwrap().remove(0);
                steps.push((lineage_count(store), complete, cursor.as_str().unwrap_or_default().to_owned()));
            }
            eprintln!("lineage backfill steps (lineage rows, complete, stored cursor): {steps:?}");
            assert_eq!(steps, [(200, false, "200".to_owned()), (400, false, "400".to_owned()), (450, true, "450".to_owned())]);
            assert!(backfill.wait(at).is_none());
            // The command's step still counts what remains every time.
            let counted = store.desktop_backfill_download_lineage_batch(200).unwrap();
            assert!(counted.complete && !counted.has_more && counted.remaining_candidates == 0 && counted.cursor_job_rowid == 450);
            // The Library page reads the same state from its history read: `has_more` is over.
            let page = store.desktop_youtube_single_history(10, 0, None, None).unwrap();
            assert!(page.backfill.complete && !page.backfill.has_more, "{:?}", page.backfill);
            // Every recovered row is a single YouTube download of its own item.
            let rows = store.query(
                "SELECT service, origin_kind, work_track, <string> item_id AS item_id, <string> source_job_id AS job_id \
                 FROM library_download_lineage;", json!({}),
            ).unwrap().remove(0);
            let rows = rows.as_array().unwrap();
            assert_eq!(rows.len(), 450);
            assert!(rows.iter().all(|row| row["service"] == "youtube" && row["origin_kind"] == "single"
                && row["work_track"] == "youtube_single"
                && row["item_id"].as_str().unwrap()[24..] == row["job_id"].as_str().unwrap()[24..]), "{:?}", rows.first());
        });
    }
}
