//! A restore the operator asked for is tried again when it failed, by Jobs > Retry and by itself.
//! It is the same restore again: the same checks, the same job, and only while the removal or
//! deletion it undoes still belongs to it. A restore replaces nothing: the file is published beside
//! what is there, and the removal ends only when the download was published.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{JobRow, PlaylistRestoreSelection};
use crate::library::canonical_media_source;
use crate::paths::AppPaths;
use crate::surreal_desktop_jobs::exact_id_binding;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::result_rows;

pub(crate) fn is_restore(params: &Value) -> bool {
    params["playlist_restore_event_id"].is_number() || params["operator_deleted_replacement_item_id"].is_string()
}

/// What became of the removal or deletion a failed restore belongs to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RestoreState {
    /// Still to be undone by this job.
    Pending,
    /// The operator allowed the video again: it is an ordinary download now.
    Lifted,
    /// Not this job's to undo any more: the reason its retries end with.
    Ended(&'static str),
}

impl SurrealTrial {
    /// `None` for a job that is no restore.
    pub(crate) fn restore_state(&self, id: &str, params: &Value) -> Result<Option<RestoreState>, String> {
        if let Some(item) = params["operator_deleted_replacement_item_id"].as_str() {
            let (bound, uuid) = exact_id_binding(item);
            let rows = self.query(
                "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
                 RETURN { found: type::record('library_item', $key).vv_id != NONE, status: type::record('library_item', $key).file_status ?? NULL };",
                json!({"bound":bound,"uuid":uuid}),
            )?;
            let item = rows.last().ok_or("Missing deleted record state")?;
            return Ok(Some(if item["found"] != true {
                RestoreState::Ended("removed")
            } else if matches!(item["status"].as_str(), Some("operator_deleted" | "delete_pending")) {
                RestoreState::Pending
            } else {
                RestoreState::Ended("library_record")
            }));
        }
        let Some(event) = params["playlist_restore_event_id"].as_i64() else { return Ok(None) };
        let Some(source) = params["canonical_source_url"].as_str().or_else(|| params["url"].as_str())
            .and_then(canonical_media_source) else { return Ok(Some(RestoreState::Ended("missing_url"))) };
        let rows = self.query(
            "SELECT vv_id, <string>restore_job_id AS job FROM playlist_exclusion WITH INDEX idx_vv_playlist_exclusion
                WHERE service = $service AND media_id = string::slice($media, 1) AND (restored_at_ms = NONE OR restored_at_ms = NULL);",
            json!({"service":source.service,"media":format!("~{}", source.media_id)}),
        )?;
        let active = result_rows(&rows, 0)?;
        Ok(Some(if active.is_empty() {
            RestoreState::Lifted
        } else if active.iter().any(|row| row["vv_id"].as_i64() == Some(event) && row["job"] == id) {
            RestoreState::Pending
        } else {
            RestoreState::Ended("removed")
        }))
    }

    /// Asks for the restore of a failed or canceled restore job again; `None` when the job is no
    /// restore that is still to be done. `automatic` is the number of automatic tries.
    pub(crate) fn retry_restore(&self, paths: &AppPaths, job: &Value, automatic: Option<i64>) -> Result<Option<JobRow>, String> {
        let id = job["vv_id"].as_str().ok_or("Download has no stable job ID")?;
        let params: Value = job["params_json"].as_str().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or(Value::Null);
        if !matches!(job["status"].as_str(), Some("failed" | "canceled"))
            || self.restore_state(id, &params)? != Some(RestoreState::Pending)
        {
            return Ok(None);
        }
        let batch = job["batch_id"].as_str().map_or_else(|| Uuid::new_v4().to_string(), str::to_owned);
        let subscription = params["subscription_id"].as_str();
        if let Some(item) = params["operator_deleted_replacement_item_id"].as_str() {
            let queued = self.enqueue_deleted_replacement(paths, item, subscription, &batch, &mut None)?;
            if queued != id {
                return Err("The deleted video is downloaded again by another job".into());
            }
        } else {
            let source = params["canonical_source_url"].as_str().or_else(|| params["url"].as_str())
                .and_then(canonical_media_source).ok_or("The removed video no longer has a valid canonical source.")?;
            let selection = PlaylistRestoreSelection {
                media_id: source.media_id,
                event_id: params["playlist_restore_event_id"].as_i64().ok_or("The restore has no removal record")?,
            };
            let installed = !crate::surreal_desktop_localization::self_contained_profile(paths);
            self.enqueue_playlist_restore_in(Some(paths),
                crate::surreal_trial_providers::Provider::parse(&source.service)?.name(),
                subscription.ok_or("The restore has no subscription")?, &batch, &selection, installed,
            )?;
        }
        if let Some(retries) = automatic {
            let (bound, uuid) = exact_id_binding(id);
            let _guard = self.lock_trial_work()?;
            self.query(
                "LET $key = IF $uuid { $bound } ELSE { string::slice($bound, 1) };
                 UPDATE type::record('job', $key) SET auto_retry_count = $retries WHERE status = 'queued' RETURN NONE;",
                json!({"bound":bound,"uuid":uuid,"retries":retries}),
            )?;
        }
        self.desktop_jobs_by_exact_ids(std::iter::once(id))?.pop().map(Some).ok_or_else(|| "Job not found".into())
    }
}
