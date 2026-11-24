//! Auto-pipeline continuation for the jobs this package queues with `auto_pipeline` (voice A/B
//! preview dubs, experimental backend renders).
//!
//! The SQLite runner queues the next stage from inside each finished job
//! (`queue_post_voice_preserving_dub_followup`, `queue_experimental_pipeline_followups`, the mix
//! and mux continuations). The native SurrealDB dub kinds only continue inside a Localization run,
//! whose saved request has no variant label, backend or speaker override. Each job queued here
//! therefore carries a `job_type_pipeline_followup` row with its pipeline; the localization lane
//! advances finished rows into the same next stages, with the same pipeline and batch.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::jobs::{self, dub_media, JobRow, LocalizationPipelineOptions};
use crate::paths::AppPaths;
use crate::surreal_desktop_dub::{DesktopDubMixOptions, DesktopDubMuxOptions, DEMUCS_JOB_KIND,
    MIX_JOB_KIND, MUX_JOB_KIND, SPLEETER_JOB_KIND};
use crate::surreal_desktop_localization::identifier_binding;
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::{now_ms, result_rows};

pub(super) const STAGE_RENDER: &str = "render";
pub(super) const STAGE_EXPERIMENTAL: &str = "experimental";
const STAGE_SEPARATION: &str = "separation";
const STAGE_MIX: &str = "mix";
const STAGE_MUX: &str = "mux";

static FOLLOWUPS_DEFINED: AtomicBool = AtomicBool::new(false);

const READY: &str = r#"
RETURN meta:surreal_desktop_dispatch_allowed.value = '1' AND meta:jobs_queue_paused.value != '1';
SELECT job_id, stage, pipeline_json, batch_id, item_id, created_at_ms,
    type::record('job', job_id).status AS status
FROM job_type_pipeline_followup
WHERE type::record('job', job_id).status IN ['succeeded', 'failed', 'canceled']
ORDER BY created_at_ms LIMIT 8;
"#;

const ATTACH: &str = r#"
BEGIN TRANSACTION;
LET $job = SELECT item_id FROM ONLY type::record('job', $id);
IF $job = NONE OR $job = NULL { THROW 'The queued job is missing'; };
IF $batch_id != NULL {
    UPDATE type::record('job', $id) SET batch_id=$batch_id RETURN NONE;
};
CREATE type::record('job_type_pipeline_followup', $id) CONTENT {
    job_id:$id, item_id:$job.item_id, stage:$stage, batch_id:$batch_id,
    pipeline_json:string::slice($pipeline_json, 1), created_at_ms:$now
} RETURN NONE;
COMMIT TRANSACTION;
"#;

const FAIL_FINISHED: &str = r#"
UPDATE type::record('job', $id) SET status='failed', error=string::slice($error, 1), finished_at_ms=$now
    WHERE status='succeeded' RETURN NONE;
"#;

const ACTIVE_KINDS: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE vv_id FROM job WHERE item_id=$item_id AND type IN $kinds
    AND status IN ['queued', 'running'] ORDER BY created_at_ms DESC LIMIT 1;
"#;

const BACKGROUND: &str = r#"
LET $item_id = IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
SELECT VALUE vv_id FROM job WHERE item_id=$item_id AND status='succeeded'
    AND dub_artifact.kind='background' ORDER BY created_at_ms DESC LIMIT 1;
"#;

#[derive(Deserialize)]
struct ReadyFollowup {
    job_id: String,
    stage: String,
    pipeline_json: String,
    batch_id: Option<String>,
    item_id: Option<String>,
    status: String,
}

impl SurrealTrial {
    pub(super) fn prepare_job_type_followups(&self) -> Result<(), String> {
        if FOLLOWUPS_DEFINED.load(Ordering::Acquire) {
            return Ok(());
        }
        let _writer = self.lock_trial_work()?;
        self.query("DEFINE TABLE IF NOT EXISTS job_type_pipeline_followup SCHEMALESS;", json!({}))?;
        FOLLOWUPS_DEFINED.store(true, Ordering::Release);
        Ok(())
    }

    /// Records the continuation of an already queued job and moves it into `batch_id`.
    pub(super) fn attach_job_type_followup(
        &self, job_id: &str, batch_id: Option<&str>, stage: &str, pipeline: &LocalizationPipelineOptions,
    ) -> Result<(), String> {
        self.prepare_job_type_followups()?;
        let pipeline = serde_json::to_string(pipeline).map_err(|error| error.to_string())?;
        let _writer = self.lock_trial_work()?;
        self.query(ATTACH, json!({
            "id":job_id, "batch_id":batch_id, "stage":stage, "now":now_ms(),
            "pipeline_json":format!("~{pipeline}"),
        }))?;
        Ok(())
    }

    /// Queues the next auto-pipeline stage for every finished job that carries a continuation.
    /// Called by the localization worker lane; held while the queue is paused, like Localization runs.
    pub(crate) fn advance_desktop_job_type_followups(&self, paths: &AppPaths) -> Result<(), String> {
        self.prepare_job_type_followups()?;
        let values = self.query(READY, json!({}))?;
        if values.first().and_then(Value::as_bool) != Some(true) {
            return Ok(());
        }
        for value in result_rows(&values, 1)? {
            let ready: ReadyFollowup = serde_json::from_value(value.clone())
                .map_err(|_| "Invalid auto-pipeline continuation row")?;
            if ready.status == "succeeded" {
                match self.queue_job_type_followup(paths, &ready) {
                    Err(error) if error.starts_with("SurrealDB request failed") => return Err(error),
                    Err(error) => {
                        // SQLite queues the next stage inside the job, so a refused follow-up fails it.
                        let _ = jobs::log_line(paths, &ready.job_id, "warn", "auto_pipeline_followup_failed",
                            json!({"stage": ready.stage, "error": error}));
                        let _writer = self.lock_trial_work()?;
                        self.query(FAIL_FINISHED, json!({
                            "id": ready.job_id, "now": now_ms(),
                            "error": format!("~{}", crate::surreal_trial_work_store::bounded_reason(&error)),
                        }))?;
                    }
                    Ok(()) => {}
                }
            }
            let _writer = self.lock_trial_work()?;
            self.query("DELETE type::record('job_type_pipeline_followup', $id) RETURN NONE;",
                json!({"id": ready.job_id}))?;
        }
        Ok(())
    }

    fn queue_job_type_followup(&self, paths: &AppPaths, ready: &ReadyFollowup) -> Result<(), String> {
        let pipeline: LocalizationPipelineOptions = serde_json::from_str(&ready.pipeline_json)
            .map_err(|error| format!("Saved auto-pipeline options are invalid: {error}"))?;
        let item_id = ready.item_id.clone().ok_or("The finished job has no library item")?;
        let batch = ready.batch_id.as_deref();
        match ready.stage.as_str() {
            // queue_post_voice_preserving_dub_followup
            STAGE_RENDER => {
                if self.job_types_background_exists(&item_id)? {
                    self.job_types_queue_mix(paths, &item_id, &pipeline, batch)
                } else if dub_media::clean_dub_requested(&pipeline) {
                    if self.job_types_item_has_active(&item_id, &[SPLEETER_JOB_KIND, DEMUCS_JOB_KIND])? {
                        return Ok(());
                    }
                    let backend = jobs::normalize_separation_backend(pipeline.separation_backend.as_deref())
                        .unwrap_or_else(|| "spleeter".to_string());
                    let job = self.desktop_enqueue_dub_separation(paths, item_id, Some(backend), None)?;
                    self.attach_job_type_followup(&job.id, batch, STAGE_SEPARATION, &pipeline)
                } else {
                    self.job_types_queue_mix(paths, &item_id, &pipeline, batch)
                }
            }
            // queue_experimental_pipeline_followups
            STAGE_EXPERIMENTAL => {
                let has_source = self.job_types_background_exists(&item_id)?
                    || self.desktop_localization_media_path(&item_id).ok()
                        .is_some_and(|path| crate::surreal_desktop_localization::localization_media_input(paths, &path).is_ok());
                if has_source {
                    return self.job_types_queue_mix(paths, &item_id, &pipeline, batch);
                }
                let _ = jobs::log_line(paths, &ready.job_id, "info", "experimental_backend_render_waiting_for_separation", json!({
                    "item_id": item_id, "source_track_id": pipeline.source_track_id,
                    "variant_label": pipeline.variant_label,
                    "reason": "background stem and source audio not found; mix/mux cannot continue",
                }));
                Ok(())
            }
            // queue_mix_after_successful_separation
            STAGE_SEPARATION => self.job_types_queue_mix(paths, &item_id, &pipeline, batch),
            // Mix continuation: mux for video items, as the native Localization run does.
            STAGE_MIX => {
                let video = self.desktop_get_library_items(&[item_id.clone()])?.pop()
                    .is_some_and(|item| item.video_codec.is_some());
                if !video {
                    return self.job_types_queue_reviews(paths, &item_id, &pipeline, batch);
                }
                if self.job_types_item_has_active(&item_id, &[MUX_JOB_KIND])? {
                    return Ok(());
                }
                let job = self.desktop_enqueue_mux_dub_preview_v1(
                    paths, item_id, DesktopDubMuxOptions::default(), Some(pipeline.clone()), None,
                )?;
                self.attach_job_type_followup(&job.id, batch, STAGE_MUX, &pipeline)
            }
            // Mux publication continuation intents: quality report, then export pack.
            STAGE_MUX => self.job_types_queue_reviews(paths, &item_id, &pipeline, batch),
            _ => Err("Unknown auto-pipeline stage".into()),
        }
    }

    fn job_types_queue_mix(
        &self, paths: &AppPaths, item_id: &str, pipeline: &LocalizationPipelineOptions, batch: Option<&str>,
    ) -> Result<(), String> {
        if self.job_types_item_has_active(item_id, &[MIX_JOB_KIND])? {
            return Ok(());
        }
        let job = self.desktop_enqueue_mix_dub_preview_v1(
            paths, item_id.to_owned(), DesktopDubMixOptions::default(), Some(pipeline.clone()), None,
        )?;
        self.attach_job_type_followup(&job.id, batch, STAGE_MIX, pipeline)
    }

    fn job_types_queue_reviews(
        &self, paths: &AppPaths, item_id: &str, pipeline: &LocalizationPipelineOptions, batch: Option<&str>,
    ) -> Result<(), String> {
        let mut queued: Vec<JobRow> = Vec::new();
        if pipeline.auto_pipeline && pipeline.queue_qc {
            if let Some(track_id) = pipeline.source_track_id.clone() {
                queued.push(self.desktop_enqueue_localization_qc(
                    paths, item_id.to_owned(), track_id, pipeline.variant_label.clone(), None,
                )?);
            }
        }
        if pipeline.auto_pipeline && pipeline.queue_export_pack {
            queued.push(self.desktop_enqueue_localization_export_pack(paths, item_id.to_owned(), None)?);
        }
        if let Some(batch) = batch {
            let _writer = self.lock_trial_work()?;
            for job in queued {
                self.query("UPDATE type::record('job', $id) SET batch_id=$batch_id RETURN NONE;",
                    json!({"id": job.id, "batch_id": batch}))?;
            }
        }
        Ok(())
    }

    fn job_types_item_has_active(&self, item_id: &str, kinds: &[&str]) -> Result<bool, String> {
        let mut vars = identifier_binding(item_id);
        vars["kinds"] = json!(kinds);
        let rows = self.query(ACTIVE_KINDS, vars)?;
        Ok(rows.last().and_then(Value::as_array).is_some_and(|rows| !rows.is_empty()))
    }

    fn job_types_background_exists(&self, item_id: &str) -> Result<bool, String> {
        let rows = self.query(BACKGROUND, identifier_binding(item_id))?;
        Ok(rows.last().and_then(Value::as_array).is_some_and(|rows| !rows.is_empty()))
    }
}
