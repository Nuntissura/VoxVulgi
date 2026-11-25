//! WP-0353 command parity (job_types): SurrealDB store operations for the desktop commands in
//! `product/desktop/src-tauri/src/surreal_desktop_commands_job_types.rs`.
//!
//! Queues the job kinds the SQLite runner executes in `jobs::execute_job_with_shutdown` (dummy,
//! vocal cleanup, TTS previews, experimental voice backends, Phase 2 pack install, and the
//! voice A/B preview dubs) as ordinary SurrealDB worker jobs. The localization worker lane claims
//! them (`surreal_trial_workers.rs`) and runs them through `execute.rs` / `phase2.rs`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::jobs::{
    self, ExperimentalBackendBatchItemResult, ExperimentalBackendBatchQueueSummary,
    ExperimentalBackendBatchRequest, JobRow, LocalizationPipelineOptions, LocalizationRunRequest,
    VoiceAbPreviewQueueSummary, VoiceAbPreviewRequest,
};
use crate::paths::AppPaths;
use crate::subtitle_tracks::SubtitleTrackRow;
use crate::surreal_desktop_asr::safe_item_directory_name;
use crate::surreal_desktop_localization::identifier_binding;
use crate::surreal_desktop_localization_run::{enqueue_localization_stage, LocalizationStageContext, VOICE_SETUP_STAGE};
use crate::surreal_trial::SurrealTrial;
use crate::surreal_trial_work_store::now_ms;

#[path = "surreal_parity_job_types/execute.rs"]
mod execute;
#[path = "surreal_parity_job_types/followups.rs"]
mod followups;
#[path = "surreal_parity_job_types/benchmark.rs"]
mod benchmark;
#[path = "surreal_parity_job_types/phase2.rs"]
mod phase2;

pub(crate) use execute::DesktopJobTypePublication;
pub use phase2::DesktopPhase2CanonicalInstall;

pub(crate) const DUMMY_JOB_KIND: &str = "dummy_sleep";
pub(crate) const TTS_PREVIEW_JOB_KIND: &str = "tts_preview_pyttsx3_v1";
pub(crate) const TTS_NEURAL_JOB_KIND: &str = "tts_neural_local_v1";
pub(crate) const CLEAN_VOCALS_JOB_KIND: &str = "clean_vocals_v1";
pub(crate) const EXPERIMENTAL_RENDER_JOB_KIND: &str = "experimental_voice_backend_render_v1";
pub(crate) const INSTALL_PHASE2_JOB_KIND: &str = "install_phase2_packs_v1";

/// Kinds the localization lane claims for this package. `dummy_sleep` runs on the
/// `other_video` lane with direct downloads, as SQLite schedules it.
pub(crate) const JOB_TYPE_KINDS: [&str; 5] = [
    TTS_PREVIEW_JOB_KIND, TTS_NEURAL_JOB_KIND, CLEAN_VOCALS_JOB_KIND,
    EXPERIMENTAL_RENDER_JOB_KIND, INSTALL_PHASE2_JOB_KIND,
];

// Parameter shapes serialize exactly like the SQLite `jobs.rs` params structs.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DummySleepParams {
    seconds: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TtsPreviewParams {
    item_id: String,
    source_track_id: String,
    #[serde(default)]
    batch_on_import: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CleanVocalsParams {
    item_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ExperimentalRenderParams {
    item_id: String,
    source_track_id: String,
    backend_id: String,
    #[serde(default)]
    variant_label: Option<String>,
    #[serde(default)]
    batch_on_import: bool,
    #[serde(default)]
    pipeline: Option<LocalizationPipelineOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct InstallPhase2Params {
    #[serde(default)]
    resume_localization_run: Option<LocalizationRunRequest>,
    #[serde(default)]
    force: bool,
}

const ENQUEUE: &str = r#"
BEGIN TRANSACTION;
LET $item_id = IF $has_item = false { NULL } ELSE IF $uuid_reference { $bound } ELSE { string::slice($bound, 1) };
LET $target = IF $has_item = false { NONE } ELSE { SELECT vv_id, title FROM ONLY type::record('library_item', $item_id) };
IF $has_item AND ($target = NONE OR $target = NULL) { THROW 'The library item changed before queue admission'; };
CREATE type::record('job', $id) CONTENT {
    vv_id:$id, item_id:$item_id, batch_id:$batch_id, type:$job_type, track:$track, lane:'single',
    status:'queued', progress:0.0, attempt_no:1, created_at_ms:$now, app_busy_attempts:0,
    params_json:string::slice($params, 1), target_title:$target.title,
    logs_path:string::slice($logs_path, 1)
} RETURN NONE;
CREATE type::record('trial_worker_ticket', $id)
    SET job_id=$id, attempt_no=1, enrolled_at_ms=$now RETURN NONE;
IF $followup != NULL {
    CREATE type::record('job_type_pipeline_followup', $id) CONTENT {
        job_id:$id, item_id:$item_id, stage:$followup.stage, batch_id:$batch_id,
        pipeline_json:string::slice($followup.pipeline_json, 1), created_at_ms:$now
    } RETURN NONE;
};
COMMIT TRANSACTION;
"#;

/// A queued job of this package, written with the same field set as the native localization
/// kinds (`surreal_desktop_asr.rs`, `surreal_desktop_dub.rs`).
struct QueuedJob<'a> {
    kind: &'a str,
    track: &'a str,
    item_id: Option<&'a str>,
    batch_id: Option<&'a str>,
    params: String,
    /// Auto-pipeline continuation recorded with the job (see `followups.rs`).
    followup: Option<(&'static str, &'a LocalizationPipelineOptions)>,
}

impl SurrealTrial {
    fn job_types_enqueue(&self, job: QueuedJob<'_>) -> Result<JobRow, String> {
        self.job_types_enqueue_stage(job, None)
    }

    /// `stage` admits the job as the named stage of a Localization run in the same transaction.
    fn job_types_enqueue_stage(
        &self, job: QueuedJob<'_>, stage: Option<(&str, &LocalizationStageContext)>,
    ) -> Result<JobRow, String> {
        if let Some(item_id) = job.item_id {
            self.job_types_item(item_id)?;
        }
        if job.followup.is_some() {
            self.prepare_job_type_followups()?;
        }
        let id = Uuid::new_v4().to_string();
        let mut vars = identifier_binding(job.item_id.unwrap_or_default());
        vars["has_item"] = json!(job.item_id.is_some());
        vars["id"] = json!(&id);
        vars["now"] = json!(now_ms());
        vars["job_type"] = json!(job.kind);
        vars["track"] = json!(job.track);
        vars["batch_id"] = json!(job.batch_id);
        vars["params"] = json!(format!("~{}", job.params));
        vars["logs_path"] = json!(format!("~logs/jobs/{id}.jsonl"));
        vars["followup"] = match job.followup {
            Some((stage, pipeline)) => json!({
                "stage": stage,
                "pipeline_json": format!("~{}", serde_json::to_string(pipeline).map_err(|e| e.to_string())?),
            }),
            None => Value::Null,
        };
        match stage {
            Some((stage, context)) => {
                let item_id = job.item_id.ok_or("A Localization stage needs its item")?;
                if job.batch_id != Some(context.batch_id.as_str()) {
                    return Err("A Localization stage must join its run's batch".into());
                }
                enqueue_localization_stage(self, ENQUEUE, vars, &id, item_id, stage, Some(context))?;
            }
            None => {
                let _writer = self.lock_trial_work()?;
                self.query(ENQUEUE, vars)?;
            }
        }
        self.desktop_jobs_by_exact_ids(std::iter::once(id.as_str()))?.pop()
            .ok_or_else(|| "Queued job could not be read back after queue admission".into())
    }

    /// SQLite `queue_voice_setup_for_localization`: the voice pack install as the `voice_setup`
    /// stage of a Localization run that reached dubbing without its voice pack. The job carries
    /// the request to restart, so the install finishes by continuing this item's run.
    pub(crate) fn desktop_enqueue_voice_setup_for_localization(
        &self, item_id: &str, resume: LocalizationRunRequest, context: &LocalizationStageContext,
    ) -> Result<JobRow, String> {
        let params = serde_json::to_string(&InstallPhase2Params { resume_localization_run: Some(resume), force: false })
            .map_err(|error| error.to_string())?;
        self.job_types_enqueue_stage(QueuedJob {
            kind: INSTALL_PHASE2_JOB_KIND, track: "localization", item_id: Some(item_id),
            batch_id: Some(context.batch_id.as_str()), params, followup: None,
        }, Some((VOICE_SETUP_STAGE, context)))
    }

    /// The library item a job is queued for; it must exist like the SQLite runner requires.
    fn job_types_item(&self, item_id: &str) -> Result<crate::library::LibraryItem, String> {
        safe_item_directory_name(item_id).map_err(|error| error.to_string())?;
        self.desktop_get_library_items(&[item_id.to_owned()])?.pop()
            .ok_or_else(|| format!("library item not found: {item_id}"))
    }

    /// SQLite `jobs_enqueue_dummy`: a 1-600 second sleep on the `other_video` track.
    pub fn desktop_enqueue_dummy(&self, seconds: u64) -> Result<JobRow, String> {
        let params = serde_json::to_string(&DummySleepParams { seconds: seconds.clamp(1, 600) })
            .map_err(|error| error.to_string())?;
        self.job_types_enqueue(QueuedJob {
            kind: DUMMY_JOB_KIND, track: "other_video", item_id: None, batch_id: None, params, followup: None,
        })
    }

    /// SQLite `jobs_enqueue_clean_vocals_v1`.
    pub fn desktop_enqueue_clean_vocals(&self, item_id: String) -> Result<JobRow, String> {
        let params = serde_json::to_string(&CleanVocalsParams { item_id: item_id.clone() })
            .map_err(|error| error.to_string())?;
        self.job_types_enqueue(QueuedJob {
            kind: CLEAN_VOCALS_JOB_KIND, track: "localization", item_id: Some(&item_id), batch_id: None,
            params, followup: None,
        })
    }

    /// SQLite `jobs_enqueue_tts_preview_pyttsx3_v1` (`neural = false`) and
    /// `jobs_enqueue_tts_neural_local_v1` (`neural = true`).
    pub fn desktop_enqueue_tts_preview(
        &self, item_id: String, source_track_id: String, neural: bool,
    ) -> Result<JobRow, String> {
        let params = serde_json::to_string(&TtsPreviewParams {
            item_id: item_id.clone(), source_track_id, batch_on_import: false,
        }).map_err(|error| error.to_string())?;
        self.job_types_enqueue(QueuedJob {
            kind: if neural { TTS_NEURAL_JOB_KIND } else { TTS_PREVIEW_JOB_KIND }, track: "localization",
            item_id: Some(&item_id), batch_id: None, params, followup: None,
        })
    }

    /// SQLite `jobs_enqueue_experimental_voice_backend_render_v1`.
    #[allow(clippy::too_many_arguments)]
    pub fn desktop_enqueue_experimental_voice_backend_render(
        &self, item_id: String, source_track_id: String, backend_id: String, variant_label: Option<String>,
        auto_pipeline: bool, separation_backend: Option<String>, queue_qc: bool, queue_export_pack: bool,
    ) -> Result<JobRow, String> {
        self.enqueue_experimental_render(
            item_id, source_track_id, backend_id, variant_label, auto_pipeline, separation_backend,
            queue_qc, queue_export_pack, None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_experimental_render(
        &self, item_id: String, source_track_id: String, backend_id: String, variant_label: Option<String>,
        auto_pipeline: bool, separation_backend: Option<String>, queue_qc: bool, queue_export_pack: bool,
        batch_id: Option<&str>,
    ) -> Result<JobRow, String> {
        let backend_id = backend_id.trim().to_string();
        if backend_id.is_empty() {
            return Err(crate::EngineError::InstallFailed(
                "backend_id is required for experimental render".to_string(),
            ).to_string());
        }
        let pipeline = LocalizationPipelineOptions {
            auto_pipeline,
            output_mode: Some("dub".to_string()),
            source_track_id: Some(source_track_id.clone()),
            separation_backend: jobs::normalize_separation_backend(separation_backend.as_deref()),
            queue_export_pack,
            queue_qc,
            variant_label: jobs::normalize_variant_label(variant_label.as_deref()),
            tts_backend_id: Some(backend_id.clone()),
            speaker_overrides: Vec::new(),
            speaker_count: jobs::DiarizationSpeakerCountRequest::default(),
        };
        let params = serde_json::to_string(&ExperimentalRenderParams {
            item_id: item_id.clone(),
            source_track_id,
            backend_id,
            variant_label: jobs::normalize_variant_label(variant_label.as_deref()),
            batch_on_import: false,
            pipeline: Some(pipeline.clone()),
        }).map_err(|error| error.to_string())?;
        self.job_types_enqueue(QueuedJob {
            kind: EXPERIMENTAL_RENDER_JOB_KIND, track: "localization", item_id: Some(&item_id), batch_id,
            params, followup: auto_pipeline.then_some((followups::STAGE_EXPERIMENTAL, &pipeline)),
        })
    }

    /// SQLite `jobs_enqueue_experimental_backend_batch_v1`.
    pub fn desktop_enqueue_experimental_backend_batch(
        &self, paths: &AppPaths, request: ExperimentalBackendBatchRequest,
    ) -> Result<ExperimentalBackendBatchQueueSummary, String> {
        let item_ids = jobs::normalize_localization_batch_item_ids(request.item_ids)
            .map_err(|error| error.to_string())?;
        if item_ids.is_empty() {
            return Err("model/tool install failed: choose at least one item for experimental backend batch runs".into());
        }
        let backend_ids = jobs::normalize_experimental_backend_batch_backend_ids(request.backend_ids)
            .map_err(|error| error.to_string())?;
        if backend_ids.is_empty() {
            return Err("model/tool install failed: choose at least one experimental backend".into());
        }
        let batch_id = Uuid::new_v4().to_string();
        let targets = jobs::resolve_experimental_backend_batch_targets(
            paths, &backend_ids, request.variant_label.as_deref(), &batch_id,
        ).map_err(|error| error.to_string())?;
        if targets.backends.is_empty() {
            return Err("model/tool install failed: none of the selected experimental backends are ready; configure and probe them in Diagnostics first".into());
        }
        let separation_backend = jobs::normalize_separation_backend(request.separation_backend.as_deref());
        let mut items = Vec::new();
        for item_id in item_ids {
            let item = self.job_types_item(&item_id)?;
            let Some(track) = self.job_types_batch_track(&item_id)? else {
                items.push(ExperimentalBackendBatchItemResult {
                    item_id: item_id.clone(), title: item.title.clone(), track_id: None,
                    queued_jobs: Vec::new(), warnings: vec!["No subtitle track found for this item.".to_string()],
                });
                continue;
            };
            let mut queued_jobs = Vec::new();
            for backend in &targets.backends {
                queued_jobs.push(self.enqueue_experimental_render(
                    item_id.clone(), track.id.clone(), backend.backend_id.clone(), backend.variant_label.clone(),
                    request.auto_pipeline, separation_backend.clone(), request.queue_qc,
                    request.queue_export_pack, Some(&batch_id),
                )?);
            }
            items.push(ExperimentalBackendBatchItemResult {
                item_id, title: item.title, track_id: Some(track.id), queued_jobs, warnings: Vec::new(),
            });
        }
        let queued_jobs_total = items.iter().map(|item| item.queued_jobs.len()).sum();
        Ok(ExperimentalBackendBatchQueueSummary {
            batch_id,
            backend_ids: targets.backends.iter().map(|value| value.backend_id.clone()).collect(),
            queued_jobs_total,
            warnings: targets.warnings,
            items,
        })
    }

    /// SQLite `select_localization_batch_track`: newest English translation, else newest source.
    fn job_types_batch_track(&self, item_id: &str) -> Result<Option<SubtitleTrackRow>, String> {
        let tracks = self.desktop_localization_tracks(item_id)?;
        let translated = tracks.iter()
            .filter(|track| track.kind == "translated"
                && jobs::normalize_lang_tag(Some(&track.lang)).as_deref() == Some("eng"))
            .max_by_key(|track| track.version).cloned();
        if translated.is_some() {
            return Ok(translated);
        }
        Ok(tracks.into_iter().filter(|track| track.kind == "source").max_by_key(|track| track.version))
    }

    /// SQLite `jobs_enqueue_voice_ab_preview_v1`: two voice-preserving dubs in one batch whose
    /// auto pipeline continues to separation, mix, mux and the requested reviews.
    pub fn desktop_enqueue_voice_ab_preview(
        &self, paths: &AppPaths, request: VoiceAbPreviewRequest,
    ) -> Result<VoiceAbPreviewQueueSummary, String> {
        let item_id = request.item_id.trim().to_string();
        let source_track_id = request.source_track_id.trim().to_string();
        let speaker_key = request.speaker_key.trim().to_string();
        if item_id.is_empty() || source_track_id.is_empty() || speaker_key.is_empty() {
            return Err("model/tool install failed: item_id, source_track_id, and speaker_key are required".into());
        }
        let mut variant_a_label = jobs::normalize_variant_label(request.variant_a_label.as_deref())
            .unwrap_or_else(|| "a".to_string());
        let mut variant_b_label = jobs::normalize_variant_label(request.variant_b_label.as_deref())
            .unwrap_or_else(|| "b".to_string());
        if variant_a_label == variant_b_label {
            variant_b_label = format!("{variant_b_label}_2");
        }
        if variant_a_label == variant_b_label {
            variant_a_label = "a".to_string();
            variant_b_label = "b".to_string();
        }
        let mut override_a = request.variant_a_override;
        let mut override_b = request.variant_b_override;
        override_a.speaker_key = speaker_key.clone();
        override_b.speaker_key = speaker_key;
        let batch_id = Uuid::new_v4().to_string();
        let separation_backend = jobs::normalize_separation_backend(request.separation_backend.as_deref());
        self.prepare_job_type_followups()?;
        let mut queued_jobs = Vec::new();
        for (variant_label, override_value) in [(variant_a_label.clone(), override_a), (variant_b_label.clone(), override_b)] {
            let pipeline = LocalizationPipelineOptions {
                auto_pipeline: true,
                output_mode: Some("dub".to_string()),
                source_track_id: Some(source_track_id.clone()),
                separation_backend: separation_backend.clone(),
                queue_export_pack: request.queue_export_pack,
                queue_qc: request.queue_qc,
                variant_label: Some(variant_label),
                tts_backend_id: None,
                speaker_overrides: vec![override_value],
                speaker_count: jobs::DiarizationSpeakerCountRequest::default(),
            };
            let job = self.desktop_enqueue_dub_voice_preserving_v1(
                paths, item_id.clone(), source_track_id.clone(), Some(pipeline.clone()), None,
            )?;
            self.attach_job_type_followup(&job.id, Some(&batch_id), followups::STAGE_RENDER, &pipeline)?;
            queued_jobs.push(self.desktop_jobs_by_exact_ids(std::iter::once(job.id.as_str()))?.pop().unwrap_or(job));
        }
        Ok(VoiceAbPreviewQueueSummary { batch_id, variant_a_label, variant_b_label, queued_jobs })
    }

    /// SQLite `jobs_enqueue_install_phase2_packs_v1` (ordinary, non-headless admission).
    pub fn desktop_enqueue_install_phase2_packs(&self, force: bool) -> Result<JobRow, String> {
        let params = serde_json::to_string(&InstallPhase2Params { force, ..Default::default() })
            .map_err(|error| error.to_string())?;
        self.job_types_enqueue(QueuedJob {
            kind: INSTALL_PHASE2_JOB_KIND, track: "localization", item_id: None, batch_id: None,
            params, followup: None,
        })
    }
}
